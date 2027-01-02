// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-audio.h"
#include "code.h"
#include "effects.h"
#include "replay.h"
#include <dsound.h>
#include <string.h>

ReplayAudio replay_audio;
static BOOL silent, never;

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
static Track **const tracks = (Track **)0x2ee0ea4;
static IDirectSoundBuffer **const streams = (IDirectSoundBuffer **)0x2ee0eac;
static BYTE *const starts = (BYTE *)0x2ee171f;
static CRITICAL_SECTION *const streaming = (CRITICAL_SECTION *)0x2c1c028;

static struct {
    BOOL on, voices[VOICES], streams[STREAMS]; // Which were playing.
    unsigned step;
    ReplayAudio audio;
} paused;

static void open_track(const DWORD *a) {
    typedef void (*Open)(DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD);
    Track *last = a[1] < STREAMS ? tracks[a[1]] : NULL;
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

BOOL replay_audio_install(void) { return effects_install_output(playback_output); }

void replay_audio_never(void) { silent = never = TRUE; }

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
        paused.streams[id] = stop_playing(streams[id]) || (streams[id] && starts[id]);
        starts[id] = FALSE;
    }
    LeaveCriticalSection(streaming);
    pin_fpu();
    paused.step = replay_current();
    paused.audio = replay_audio;
    silent = paused.on = TRUE;
}

// The game plays a track from its start. This goes to where it would be by now, before the game's thread reads any.
static void skip(DWORD id, uint32_t steps) {
    Track *t = tracks[id];
    if (!t || !t->format || !t->file || !t->left || !t->format->nBlockAlign)
        return;
    BOOL loops = *(const BYTE *)(0x2ee173c + id);
    uint64_t at = (uint64_t)steps * t->format->nAvgBytesPerSec / 60;
    at = loops ? at % t->left : min(at, t->left);
    at -= at % t->format->nBlockAlign;
    if (mmioSeek(t->file, (LONG)at, SEEK_CUR) != -1)
        t->left -= (DWORD)at;
}

void replay_audio_resume(void) {
    if (!silent || never)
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
        if (same && paused.streams[id] && streams[id])
            IDirectSoundBuffer_Play(streams[id], 0, 0, DSBPLAY_LOOPING);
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
