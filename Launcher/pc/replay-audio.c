// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-audio.h"
#include "code.h"
#include "effects.h"
#include "replay.h"
#include "soft-sound.h"
#include <dsound.h>
#include <stddef.h>
#include <string.h>

ReplayAudio replay_audio;
static BOOL silent;

// The game's table of everything else that is playing.
typedef struct {
    IDirectSoundBuffer *buffer;
    const void *sample;
    BOOL looping;
    DWORD rest[6];
} Voice;
enum { VOICES = 200, STREAMS = ARRAYSIZE(replay_audio.slots) };
static Voice *const voices = (Voice *)0x2e14cfc;

// The streams. A thread of the game's fills their buffers, and starts one as soon as it has.
typedef struct { // As the DirectX SDK's CWaveFile has it.
    const WAVEFORMATEX *format;
    HMMIO file;
    DWORD id, left;
} Track;
typedef struct {
    DWORD part[STREAMS]; // How much of a buffer is refilled at once: a third.
    Track *track[STREAMS];
    IDirectSoundBuffer *buffer[STREAMS];
    char name[STREAMS][0x400];
    float seconds[STREAMS];
    DSBUFFERDESC about[STREAMS];
    DWORD at[STREAMS], read[STREAMS], since[STREAMS]; // Where the next part goes, and how much has been read.
    BYTE unknown[3], starts[STREAMS], more[7];
    DWORD volume[STREAMS], flags;
    float opened[STREAMS]; // When.
    BYTE loops[STREAMS], rest[6];
} Streams;
_Static_assert(sizeof(Streams) == 0x8a8, "As the game has it");
static Streams *const streams = (Streams *)0x2ee0e9c;
static CRITICAL_SECTION *const streaming = (CRITICAL_SECTION *)0x2c1c028;

static struct {
    BOOL on, voices[VOICES], streams[STREAMS]; // Which were playing.
    unsigned step;
    ReplayAudio audio;
} paused;

static void open_track(const DWORD *a) {
    typedef void (*Open)(DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD);
    Track *last = a[1] < STREAMS ? streams->track[a[1]] : NULL;
    EnterCriticalSection(streaming);
    if (last && last->file) { // The game leaves it open.
        mmioClose(last->file, 0);
        last->file = NULL;
    }
    ((Open)0x4e6420)(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9], a[10]);
    LeaveCriticalSection(streaming);
}

// A track can be opened ahead, to wait until it is played. That is one of its options, in the last of them.
enum { NOTHING = 0, OFFSET = 10, WAITS = 12 };
static DWORD *last_option(DWORD *args) { return &args[args[6] == OFFSET ? 9 : 6]; }

static void start(ReplayStream s) {
    DWORD id = s.args[1];
    s.stopped = *last_option(s.args) == WAITS;
    s.since = replay_current();
    if (id < STREAMS)
        replay_audio.slots[id] = s;
    if (!silent)
        open_track(s.args);
}

// All three callers pass (2, slot, 3, track, 6, volume, ...). Two specify
// an additional double as well. Copy only arguments the caller actually passed.
static void open_long(DWORD a, DWORD b, DWORD c, DWORD d, DWORD e, DWORD f, DWORD g, DWORD h,
                      DWORD i, DWORD j, DWORD k) {
    start((ReplayStream){.args = {a, b, c, d, e, f, g, h, i, j, k}});
}

static void open_short(DWORD a, DWORD b, DWORD c, DWORD d, DWORD e, DWORD f, DWORD g, DWORD h) {
    start((ReplayStream){.args = {a, b, c, d, e, f, g, h}});
}

static void close_track(DWORD id) {
    if (id < STREAMS)
        replay_audio.slots[id] = (ReplayStream){0};
    if (!silent)
        ((void (*)(DWORD))0x4e6300)(id);
}

static void play(DWORD id) {
    if (id < STREAMS && replay_audio.slots[id].stopped) {
        replay_audio.slots[id].stopped = FALSE;
        replay_audio.slots[id].since = replay_current();
    }
    if (!silent)
        ((void (*)(DWORD))0x4e6340)(id);
}

static void stop(DWORD id) {
    if (id < STREAMS && !replay_audio.slots[id].stopped) {
        replay_audio.slots[id].stopped = TRUE;
        replay_audio.slots[id].played += replay_current() - replay_audio.slots[id].since;
    }
    if (!silent)
        ((void (*)(DWORD))0x4e6380)(id);
}

static void volume(DWORD id, DWORD value) {
    if (id < STREAMS) {
        replay_audio.slots[id].volume = value;
        replay_audio.slots[id].adjusted = TRUE;
    }
    if (!silent)
        ((void (*)(DWORD, DWORD))0x4e63b0)(id, value);
}

static void close_all(void) {
    replay_audio = (ReplayAudio){0};
    if (!silent)
        ((void (*)(void))0x4e7120)();
}

// JP has already selected the sample (including its RNG draw) at these calls.
static void one_shot(DWORD sample, DWORD gain) {
    if (!silent)
        ((void (*)(DWORD, DWORD))0x4e7190)(sample, gain);
}

static void positioned(float *source, DWORD sample, DWORD gain) {
    if (!silent)
        ((void (*)(float *, DWORD, DWORD))0x4e71c0)(source, sample, gain);
}

static void loop(float *source, DWORD sample, DWORD gain) {
    if (!silent)
        ((void (*)(float *, DWORD, DWORD))0x4e72a0)(source, sample, gain);
}

// Share the list of call sites with co-op. Leave its hooks and mixer out of playback.
static BOOL playback_output(BYTE *site, DWORD target, void *coop) {
    (void)coop;
    void *hook;
    switch (target) {
    case 0x4e6420: hook = (DWORD)site == 0x4bee0c ? (void *)open_short : (void *)open_long; break;
    case 0x4e6300: hook = close_track; break;
    case 0x4e6340: hook = play; break;
    case 0x4e6380: hook = stop; break;
    case 0x4e63b0: hook = volume; break;
    case 0x4e7120: hook = close_all; break;
    case 0x4e7190: hook = one_shot; break;
    case 0x4e71c0:
    case 0x4e7450: hook = positioned; break;
    case 0x4e72a0: hook = loop; break;
    default: return FALSE;
    }
    return redirect(site, target, hook);
}

static void __attribute__((fastcall)) refill(Streams *s, void *edx, DWORD id);
BOOL replay_audio_install(void) {
    return effects_install_output(playback_output) && (!soft_sound_on() || redirect((BYTE *)0x4e681e, 0x4e5b00, refill));
}

static void close_streams(void) {
    for (DWORD id = 0; id < STREAMS; ++id)
        ((void (*)(DWORD))0x4e6300)(id);
}

void replay_audio_silence(void) {
    if ((!silent || paused.on) && *(DWORD *)0x775aa0) {
        // This also drops looping voices with source pointers into the old arena.
        ((void (*)(void))0x4e7120)();
        close_streams();
        pin_fpu();
    }
    silent = TRUE;
    paused.on = FALSE;
}

static BOOL stop_playing(IDirectSoundBuffer *buffer) {
    DWORD status = 0;
    return buffer && SUCCEEDED(IDirectSoundBuffer_GetStatus(buffer, &status)) && status & DSBSTATUS_PLAYING &&
           SUCCEEDED(IDirectSoundBuffer_Stop(buffer));
}

void replay_audio_pause(void) {
    if (silent || !*(DWORD *)0x775aa0)
        return;
    for (unsigned i = 0; i < VOICES; ++i)
        paused.voices[i] = stop_playing(voices[i].buffer);
    EnterCriticalSection(streaming);
    for (DWORD id = 0; id < STREAMS; ++id) {
        paused.streams[id] = stop_playing(streams->buffer[id]) || (streams->buffer[id] && streams->starts[id]);
        streams->starts[id] = FALSE;
    }
    LeaveCriticalSection(streaming);
    pin_fpu();
    paused.step = replay_current();
    paused.audio = replay_audio;
    silent = paused.on = TRUE;
}

// The game plays a track from its start. This goes to where it would be by now, before the game's thread reads any.
static void skip(DWORD id, uint32_t steps) {
    Track *t = streams->track[id];
    if (!t || !t->format || !t->file || !t->left || !t->format->nBlockAlign)
        return;
    uint64_t at = (uint64_t)steps * t->format->nAvgBytesPerSec / 60;
    at = streams->loops[id] ? at % t->left : min(at, t->left);
    at -= at % t->format->nBlockAlign;
    if (mmioSeek(t->file, (LONG)at, SEEK_CUR) != -1)
        t->left -= (DWORD)at;
}

void replay_audio_resume(void) {
    if (!silent)
        return;
    silent = FALSE;
    for (unsigned i = 0; paused.on && i < VOICES; ++i)
        if (paused.voices[i] && voices[i].buffer)
            IDirectSoundBuffer_Play(voices[i].buffer, 0, 0, voices[i].looping ? DSBPLAY_LOOPING : 0);
    // Unless it stepped on since, the streams go on from where they were. At another speed that isn't where the
    // steps are, as their own speed stays.
    BOOL same = paused.on && paused.step == replay_current() && !memcmp(&paused.audio, &replay_audio, sizeof(replay_audio));
    paused.on = FALSE;
    if (!same)
        close_streams();
    for (DWORD id = 0; id < STREAMS; ++id) {
        ReplayStream *s = &replay_audio.slots[id];
        if (same && paused.streams[id] && streams->buffer[id])
            IDirectSoundBuffer_Play(streams->buffer[id], 0, 0, DSBPLAY_LOOPING);
        if (same || !s->args[0])
            continue;
        *last_option(s->args) = s->stopped ? WAITS : NOTHING;
        EnterCriticalSection(streaming);
        open_track(s->args);
        skip(id, s->played + (s->stopped ? 0 : replay_current() - s->since));
        if (s->adjusted)
            volume(id, s->volume);
        LeaveCriticalSection(streaming);
    }
    pin_fpu();
}

// --- To go on in another game ---------------------------------------------------------------------

// The game's table of sounds. Each voice says which of them it is a copy of. One that a room had loaded can still be
// heard many rooms later, until the game drops all of them at once.
typedef struct {
    IDirectSoundBuffer *buffer;
    BYTE unknown[0x404], loaded, rest[3];
} Sample;
enum { SAMPLES = 800, BITS = 16 };
_Static_assert(sizeof(Sample) == 0x40c, "As the game has it");
static Sample *const samples = (Sample *)0x2e1691c;

// What a part of a stream's buffer was filled from.
typedef struct {
    LONG place; // In its file, or 0 if there is none.
    DWORD left, read, at;
} Filled;
enum { PARTS = 3 }; // So many fill it, or one that is twice as long and one more.
static Filled filled[STREAMS][PARTS];

typedef struct {
    DWORD at;
    Voice voice;
    SoftPlaying playing;
} KeptVoice;
typedef struct {
    SoftClock clock;
    Streams streams; // Without what only one process has, but for whether there is a buffer.
    SoftPlaying playing[STREAMS];
    Filled filled[STREAMS][PARTS], next[STREAMS];
    WORD loaded[SAMPLES / BITS];
    DWORD count;
    KeptVoice voices[VOICES];
} Kept;

static Filled place_of(DWORD id) {
    const Track *t = streams->track[id];
    return (Filled){t && t->file ? mmioSeek(t->file, 0, SEEK_CUR) : 0, t ? t->left : 0, streams->read[id], streams->at[id]};
}

static void go_to_place(DWORD id, const Filled *to) {
    Track *t = streams->track[id];
    if (t && t->file)
        mmioSeek(t->file, to->place, SEEK_SET);
    if (t)
        t->left = to->left;
    streams->read[id] = to->read;
    streams->at[id] = to->at;
}

static void __attribute__((fastcall)) refill(Streams *s, void *edx, DWORD id) {
    if (!s->read[id])
        memset(filled[id], 0, sizeof(filled[id]));
    memmove(filled[id], filled[id] + 1, sizeof(filled[id]) - sizeof(filled[id][0]));
    filled[id][PARTS - 1] = place_of(id);
    ((void(__attribute__((fastcall)) *)(Streams *, void *, DWORD))0x4e5b00)(s, edx, id);
}

const void *replay_audio_keep(unsigned *size) {
    static Kept k;
    k = (Kept){.clock = soft_sound_clock(), .streams = *streams};
    for (DWORD id = 0; id < STREAMS; ++id) {
        if (streams->buffer[id]) {
            k.playing[id] = soft_sound_playing(streams->buffer[id]);
            if (streams->read[id])
                memcpy(k.filled[id], filled[id], sizeof(filled[id]));
            k.next[id] = place_of(id);
            k.streams.buffer[id] = (void *)TRUE;
        }
        k.streams.track[id] = NULL;
        k.streams.about[id].lpwfxFormat = NULL;
        k.streams.opened[id] = 0;
        memset(k.streams.name[id], 0, sizeof(k.streams.name[id]));
    }
    for (unsigned i = 0; i < SAMPLES; ++i)
        k.loaded[i / BITS] |= (samples[i].loaded != 0) << i % BITS;
    for (unsigned i = 0; i < VOICES; ++i) {
        if (!voices[i].buffer)
            continue;
        KeptVoice *v = &k.voices[k.count++];
        *v = (KeptVoice){i, voices[i], soft_sound_playing(voices[i].buffer)};
        v->voice.buffer = NULL;
    }
    *size = offsetof(Kept, voices) + k.count * sizeof(k.voices[0]);
    return &k;
}

// Loads these and no others, as if they were what the room asks for.
static void load_samples(const WORD wanted[SAMPLES / BITS]) {
    WORD *const room = *(WORD **)0x2e14cd4, own[SAMPLES / BITS];
    const unsigned size = min(*(const DWORD *)0x2e14cd0 + BITS - 1, SAMPLES) / BITS * sizeof(*own);
    memcpy(own, room, size);
    memcpy(room, wanted, size);
    ((void(__attribute__((thiscall)) *)(void *))0x4e6180)((void *)0x2e14cf0); // Drops all.
    ((void (*)(void))0x4e7110)();
    memcpy(room, own, size);
}

// The game makes a copy of a sample each time that it plays it.
static IDirectSoundBuffer *copy_sample(const Sample *sample) {
    IDirectSoundBuffer *copy = NULL;
    IDirectSound *sound = *(IDirectSound **)0x2ee1750;
    return sample->buffer && SUCCEEDED(IDirectSound_DuplicateSoundBuffer(sound, sample->buffer, &copy)) ? copy : NULL;
}

BOOL replay_audio_go_on(const void *kept, unsigned size) {
    const Kept *k = kept;
    if (size < offsetof(Kept, voices) || k->count > VOICES || size != offsetof(Kept, voices) + k->count * sizeof(k->voices[0]))
        return FALSE;
    BOOL good = TRUE;
    ((void (*)(void))0x4e7120)();
    close_streams();
    load_samples(k->loaded);
    for (const KeptVoice *v = k->voices; v < k->voices + k->count; ++v) {
        IDirectSoundBuffer *buffer = v->at < VOICES ? copy_sample(v->voice.sample) : NULL;
        if (!buffer) {
            good = FALSE;
            continue;
        }
        voices[v->at] = v->voice;
        voices[v->at].buffer = buffer;
        soft_sound_play_on(buffer, v->playing);
        ++*(DWORD *)0x2ee1744; // How many there are.
    }
    for (DWORD id = 0; id < STREAMS; ++id) {
        if (!k->streams.buffer[id])
            continue;
        open_track(replay_audio.slots[id].args);
        if (!streams->buffer[id]) {
            good = FALSE;
            continue;
        }
        for (unsigned i = 0; i < PARTS; ++i)
            if (k->filled[id][i].place) {
                go_to_place(id, &k->filled[id][i]);
                refill(streams, NULL, id);
            }
        go_to_place(id, &k->next[id]);
        soft_sound_play_on(streams->buffer[id], k->playing[id]);
    }
    const Streams own = *streams;
    *streams = k->streams;
    for (DWORD id = 0; id < STREAMS; ++id) {
        streams->track[id] = own.track[id];
        streams->buffer[id] = own.buffer[id];
        streams->about[id].lpwfxFormat = own.about[id].lpwfxFormat;
        streams->opened[id] = own.opened[id];
        memcpy(streams->name[id], own.name[id], sizeof(own.name[id]));
    }
    soft_sound_set_clock(k->clock);
    pin_fpu();
    return good;
}
