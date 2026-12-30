// SPDX-License-Identifier: GPL-2.0-or-later
// How loud this game is on this computer, whatever the game's own options say. It's the level that Windows'
// volume mixer has for the game, so it covers effects, music and movies, and never touches the game's state.
#pragma once

// Uses the launcher's level, if the player has chosen one.
void volume_init(void);
// From 0 to 100. Returns at once: another thread sets it.
void volume_set(unsigned level);
