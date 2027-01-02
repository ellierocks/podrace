// SPDX-License-Identifier: GPL-2.0-or-later
// A DirectSound that plays nothing. It mixes what the game plays on the recording's clock, and not by how fast this PC
// draws. A video's sound comes from it, and each moment of a replay (replay-cache.c) has what was playing in it then.
#pragma once
#include <dsound.h>
#include <stdint.h>
#include <windows.h>

enum { SOFT_RATE = 48000, SOFT_BLOCK = 480, SOFT_STEP = 1000000000 / 60 };

// In place of the game's DirectSound and of the thread that feeds its music.
BOOL soft_sound_install(void);
BOOL soft_sound_on(void);
// Takes `count` pairs of samples, at most SOFT_BLOCK of them, which begin at `ns` on the recording's clock.
typedef void (*SoftSound)(const int16_t *samples, unsigned count, uint64_t ns);
// All sound until `ns`. The first time only says when it begins. Without `to` nobody hears it, and it goes on all the same.
void soft_sound_until(uint64_t ns, SoftSound to);
// The same for a step that begins at `ns`, with the one after it at `next`.
void soft_sound_step(uint64_t ns, uint64_t next, SoftSound to);
uint64_t soft_sound_now(void);
uint64_t soft_sound_next(void);
// What starts during a load is heard from its end, as the recording only says how long the load took. Whatever time is
// left until the next step went to it.
void soft_sound_loading(BOOL now, SoftSound to);
// A movie's sound, 16-bit, to go on after what came before. Without samples it ends.
void soft_sound_movie(const int16_t *samples, unsigned count, unsigned channels, unsigned rate);

// How far all of it is, to go on from there in another game.
typedef struct {
    uint64_t now, samples; // In ns on the recording's clock, and how many have been mixed.
} SoftClock;
typedef struct {
    DWORD at, part, rate;
    LONG volume, pan;
    BOOL playing, looping, waiting;
} SoftPlaying;
SoftClock soft_sound_clock(void);
void soft_sound_set_clock(SoftClock clock);
SoftPlaying soft_sound_playing(IDirectSoundBuffer *buffer);
void soft_sound_play_on(IDirectSoundBuffer *buffer, SoftPlaying from);
