// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-audio.h"
#include "code.h"
#include "effects.h"
#include "replay.h"
#include <dsound.h>

ReplayAudio replay_audio;
static BOOL silent, never;

// The game's table of everything else that is playing.
typedef struct {
    IDirectSoundBuffer *buffer;
    const void *sample;
    BOOL looping;
    DWORD rest[6];
} Voice;
enum { VOICES = 200 };
static Voice *const voices = (Voice *)0x2e14cfc;
static BOOL paused, held[VOICES];

static void open_track(const DWORD *a) {
    typedef void (*Open)(DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD);
    ((Open)0x4e6420)(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9], a[10]);
}

// A track can be opened ahead, to wait until it is played. That is one of its options, in the last of them.
enum { NOTHING = 0, OFFSET = 10, WAITS = 12 };
static DWORD *last_option(DWORD *args) { return &args[args[6] == OFFSET ? 9 : 6]; }

static void start(ReplayStream s) {
    DWORD id = s.args[1];
    s.stopped = *last_option(s.args) == WAITS;
    s.since = replay_current();
    if (id < ARRAYSIZE(replay_audio.slots))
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
    if (id < ARRAYSIZE(replay_audio.slots))
        replay_audio.slots[id] = (ReplayStream){0};
    if (!silent)
        ((void (*)(DWORD))0x4e6300)(id);
}

static void play(DWORD id) {
    if (id < ARRAYSIZE(replay_audio.slots) && replay_audio.slots[id].stopped) {
        replay_audio.slots[id].stopped = FALSE;
        replay_audio.slots[id].since = replay_current();
    }
    if (!silent)
        ((void (*)(DWORD))0x4e6340)(id);
}

static void stop(DWORD id) {
    if (id < ARRAYSIZE(replay_audio.slots) && !replay_audio.slots[id].stopped) {
        replay_audio.slots[id].stopped = TRUE;
        replay_audio.slots[id].played += replay_current() - replay_audio.slots[id].since;
    }
    if (!silent)
        ((void (*)(DWORD))0x4e6380)(id);
}

static void volume(DWORD id, DWORD value) {
    if (id < ARRAYSIZE(replay_audio.slots)) {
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

void replay_audio_silence(void) {
    if ((!silent || paused) && *(DWORD *)0x775aa0) {
        // This also drops looping voices with source pointers into the old arena.
        ((void (*)(void))0x4e7120)();
        pin_fpu();
    }
    silent = TRUE;
    paused = FALSE;
}

void replay_audio_pause(void) {
    if (silent || !*(DWORD *)0x775aa0)
        return;
    for (unsigned i = 0; i < VOICES; ++i) {
        DWORD status = 0;
        held[i] = voices[i].buffer && SUCCEEDED(IDirectSoundBuffer_GetStatus(voices[i].buffer, &status)) &&
                  status & DSBSTATUS_PLAYING;
        if (held[i])
            IDirectSoundBuffer_Stop(voices[i].buffer);
    }
    for (DWORD id = 0; id < ARRAYSIZE(replay_audio.slots); ++id)
        ((void (*)(DWORD))0x4e6300)(id);
    pin_fpu();
    silent = paused = TRUE;
}

// Each stream's file, as the DirectX SDK's CWaveFile has it.
typedef struct {
    const WAVEFORMATEX *format;
    HMMIO file;
    DWORD id, left;
} Track;
static Track **const tracks = (Track **)0x2ee0ea4;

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
    for (unsigned i = 0; paused && i < VOICES; ++i)
        if (held[i] && voices[i].buffer)
            IDirectSoundBuffer_Play(voices[i].buffer, 0, 0, voices[i].looping ? DSBPLAY_LOOPING : 0);
    paused = FALSE;
    CRITICAL_SECTION *streams = (CRITICAL_SECTION *)0x2c1c028;
    for (DWORD id = 0; id < ARRAYSIZE(replay_audio.slots); ++id) {
        ReplayStream *s = &replay_audio.slots[id];
        if (!s->args[0])
            continue;
        *last_option(s->args) = s->stopped ? WAITS : NOTHING;
        EnterCriticalSection(streams);
        if (tracks[id] && tracks[id]->file) { // The game leaves it open.
            mmioClose(tracks[id]->file, 0);
            tracks[id]->file = NULL;
        }
        open_track(s->args);
        skip(id, s->played + (s->stopped ? 0 : replay_current() - s->since));
        if (s->adjusted)
            volume(id, s->volume);
        LeaveCriticalSection(streams);
    }
    pin_fpu();
}
