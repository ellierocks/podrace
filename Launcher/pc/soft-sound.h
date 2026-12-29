// SPDX-License-Identifier: GPL-2.0-or-later
// A DirectSound that plays nothing. It mixes what the game plays when video.c asks for it, so that a video's
// sound follows the recording's clock and not how fast this PC draws.
#pragma once
#include <stdint.h>
#include <windows.h>

enum { SOFT_RATE = 48000 };

// In place of the game's DirectSound and of the thread that feeds its music.
BOOL soft_sound_install(void);
// The next `count` pairs of samples, at most SOFT_BLOCK of them.
enum { SOFT_BLOCK = 480 };
void soft_sound_mix(int16_t *out, unsigned count);
// What starts during a load is heard from its end, as the recording only says how long the load took.
void soft_sound_loading(BOOL now);
// A movie's sound, 16-bit, to go on after what came before. Without samples it ends.
void soft_sound_movie(const int16_t *samples, unsigned count, unsigned channels, unsigned rate);
