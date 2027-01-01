// SPDX-License-Identifier: GPL-2.0-or-later
// Gets the rooms beside this one ready before the game asks for them. Walking past a line in a room loads the one
// before or after it, whole and in a single step, so that it's the same step in every replay and on both sides of
// co-op. Most of that step went on opening files and on making textures, which can both be done long before.
#pragma once
#include <windows.h>

// Only for a game whose loads run on its own thread. FALSE changes nothing but how long a load takes.
BOOL ahead_install(void);
// The game's thread has nothing to do for this long. Uses `most_ms` of it, or a little more.
void ahead_idle(double left_ms, double most_ms);
// Whether the next step is likely to load a room.
BOOL ahead_crossing(void);
// Around a load, and what the recording does for it.
void ahead_load_began(void);
void ahead_load_ended(void);
