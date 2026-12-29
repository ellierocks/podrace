// SPDX-License-Identifier: GPL-2.0-or-later
// Unified auto-hiding replay controls overlay (D3D9) and keyboard/mouse/gamepad input for PC replays.
#pragma once
#include <d3d9.h>
#include <windows.h>

void replay_ui_attach(HWND hwnd);
void replay_ui_lost(void);
BOOL replay_ui_dragging(void);
void replay_ui_draw(IDirect3DDevice9 *device, IDirect3DSurface9 *source, IDirect3DSurface9 *real,
                    UINT width, UINT height);
void replay_ui_touch(void);
BOOL replay_ui_hidden(void);
void replay_ui_hide(BOOL hidden); // For recording the picture: nothing shows until they are brought back.
BOOL replay_ui_take_dirty(void);
void replay_ui_poll_pad(void);
void replay_ui_poll_drag(void);
