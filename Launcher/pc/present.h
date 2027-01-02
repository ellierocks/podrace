// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <windows.h>

size_t present_format(char *line, size_t cap, BOOL reset);
void present_report(void);
BOOL present_fast_pair(void);
int present_fps(void); // Frames shown in the last second, or -1 in the first. Main thread.
BOOL present_hook_stock(void);
BOOL present_hook_display(BOOL use_window, UINT width, UINT height, BOOL trace);
void present_note_sample(void);
void present_begin_render(void);
void present_end_render(void);
void present_clear_sample(void);
// The display mode for the resolution the game wants, in place of 0x539f30.
void *__attribute__((thiscall)) present_find_mode(void *device, UINT width, UINT height);
// While the game resets a lost device.
void present_recovering(BOOL now);
BOOL present_is_recovering(void);
// Redraws the frozen last game frame + live replay controls while paused.
BOOL present_replay_redraw(void); // FALSE if the device is lost.
// The game's first screens again, as they were at that frame of its start. Black at 0.
void present_start(unsigned frame);
void present_start_movie(double ms, BOOL sound); // Of the Nvidia movie among them.
BOOL present_has_start(void); // This game has shown some.
// What the game last set on the device may mean something else now.
void present_forget_state(void);
// In place of the game's own calls, so that its window first shows black and at its real size.
HWND WINAPI present_create_window(DWORD ex, LPCSTR class, LPCSTR title, DWORD style, int x, int y, int w, int h,
                                  HWND parent, HMENU menu, HINSTANCE instance, void *param);
BOOL WINAPI present_show_window(HWND window, int how);
// The game has just read its window's messages itself.
void present_pumped(void);
