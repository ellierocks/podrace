// SPDX-License-Identifier: GPL-2.0-or-later
// The Nvidia movie at the game's start. The game plays it by the clock and reads the keyboard for a skip. In co-op,
// recorded runs and replays it takes steps of the game instead, 60 a second, each with both players' inputs. So it
// ends at the same step for everyone, and a replay has all of it.
#pragma once
#include <d3d9.h>

void opening_movie(const char *path, BOOL linked); // In place of the game's.
BOOL movie_on(void);
void movie_draw(IDirect3DDevice9 *device, IDirect3DSurface9 *to, const RECT *at); // Over the game's picture.
// For replay.c, outside of the game's own: this picture of it, with its sound if it goes on from the last one.
BOOL movie_picture(IDirect3DDevice9 *device, IDirect3DSurface9 *to, const RECT *at, double ms, BOOL sound);
void movie_quiet(void);
void movie_close(void);
void movie_lost(void); // Before the device is reset.
