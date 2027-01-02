// SPDX-License-Identifier: GPL-2.0-or-later
// The save files of the game that plays a replay, as part of its state: going to another moment also puts them
// back to how they were then. The launcher gives each of these games a folder of its own.
#pragma once
#include <windows.h>

BOOL replay_saves_install(void);
BYTE *replay_saves(unsigned *size); // As they were last read.
void replay_saves_read(void);
// Around putting another moment's in their place. The files follow once something looks at them.
void replay_saves_restoring(void);
void replay_saves_restored(void);
