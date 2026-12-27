// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <windows.h>

BOOL replay_cache_install(void);
void replay_cache_clear(void);
void replay_cache_save(unsigned frame, int flag);
unsigned replay_cache_nearest(unsigned target);
BOOL replay_cache_load(unsigned frame, int *flag);
void replay_cache_undo(void);
unsigned replay_cache_last(void);
