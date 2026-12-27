// SPDX-License-Identifier: GPL-2.0-or-later
// Output-only level music and ambience for co-op. The simulation never opens those streams.
#pragma once
#include <windows.h>

void music_install(void);
void music_open(const DWORD *args);
void music_close(DWORD id);
void music_play(DWORD id);
void music_stop(DWORD id);
void music_volume(DWORD id, DWORD volume);
void music_close_all(void);
void music_begin(unsigned frame, BOOL defer);
void music_commit(unsigned frame);
void music_shown(void);
void music_repair(void);
