// SPDX-License-Identifier: GPL-2.0-or-later
// PODRACE_VIDEO=<port>:<width>x<height>, beside a replay: plays it unseen and unheard, as fast as it goes, and
// sends every picture and all sound to the launcher, which makes the video. Each has its time on the recording's
// clock. The format is the emulator's too: see Source/Core/Core/Rollback/VideoExport.h.
#pragma once
#include <d3d9.h>
#include <stdint.h>
#include <windows.h>

BOOL video_init(void); // FALSE if it's asked for and can't be made.
BOOL video_on(void);
// Another game films the recording until the step at `ms`, and this one from there. It plays what comes before
// all the same, for the sound to be where it would be.
void video_from(uint32_t ms);
// The step that begins at `ms`, and the one after it at `next`. The first one starts the video. Without one, only the
// sound goes on, for a game that keeps what is playing (replay-audio.c).
void video_step(uint32_t ms, uint32_t next);
void video_loading(BOOL now);
// What a step or a loading screen shows. `from` is a surface of any size without samples, and `own` are the device's
// own functions, which what the game sets doesn't go through.
void video_picture(IDirect3DDevice9 *device, const IDirect3DDevice9Vtbl *own, IDirect3DSurface9 *from, BOOL main);
void video_lost(void); // Before the device is reset.
// `whole`: the replay played to its end as it was recorded.
void video_finish(uint32_t ms, BOOL whole);
