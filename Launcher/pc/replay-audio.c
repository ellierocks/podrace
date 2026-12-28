// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-audio.h"
#include "code.h"
#include "effects.h"

ReplayAudio replay_audio;
static BOOL silent;

static void open_track(const DWORD *a) {
    typedef void (*Open)(DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD, DWORD);
    ((Open)0x4e6420)(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9], a[10]);
}

static void start(ReplayStream s) {
    DWORD id = s.args[1];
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
    if (id < ARRAYSIZE(replay_audio.slots))
        replay_audio.slots[id].stopped = FALSE;
    if (!silent)
        ((void (*)(DWORD))0x4e6340)(id);
}

static void stop(DWORD id) {
    if (id < ARRAYSIZE(replay_audio.slots))
        replay_audio.slots[id].stopped = TRUE;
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

void replay_audio_never(void) { silent = TRUE; }

void replay_audio_silence(void) {
    if (!silent && *(DWORD *)0x775aa0) {
        // This also drops looping voices with source pointers into the old arena.
        ((void (*)(void))0x4e7120)();
        pin_fpu();
    }
    silent = TRUE;
}

void replay_audio_resume(void) {
    if (!silent)
        return;
    silent = FALSE;
    for (DWORD id = 0; id < ARRAYSIZE(replay_audio.slots); ++id) {
        ReplayStream *s = &replay_audio.slots[id];
        if (!s->args[0])
            continue;
        open_track(s->args);
        if (s->adjusted)
            volume(id, s->volume);
        if (s->stopped)
            stop(id);
    }
    pin_fpu();
}
