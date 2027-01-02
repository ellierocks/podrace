// SPDX-License-Identifier: GPL-2.0-or-later
// Pictures of the game for pair.py --shots: PODRACE_PC_TEST_SHOTS lists the frames, with commas between, or is
// "landings" for one of each place that a replay goes to.
#pragma once
#include <d3d9.h>

// Just before the picture is shown. The first one shown from each of those frames on is saved in the
// current folder, as shot-FRAME.bmp, and the second time that a replay goes there as shot-FRAME-2.bmp.
void shot_take(IDirect3DDevice9 *device, IDirect3DSurface9 *shown, unsigned frame);
