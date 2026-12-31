// SPDX-License-Identifier: GPL-2.0-or-later
// Part of present.c. The game's window, and the size, refresh rate and mode it is shown at.
#pragma once

// Exclusive fullscreen on Windows only: a window has the desktop's rate, and Wine its own modes.
static void set_refresh(D3DPRESENT_PARAMETERS *display) {
    if (!cfg_pick_refresh || display->Windowed || !display->BackBufferWidth || !display->BackBufferHeight)
        return;
    MONITORINFOEXW info;
    memset(&info, 0, sizeof(info));
    info.cbSize = sizeof(info);
    // Exclusive fullscreen always uses the first adapter, which is the primary monitor.
    if (!GetMonitorInfoW(MonitorFromPoint((POINT){0, 0}, MONITOR_DEFAULTTOPRIMARY), (LPMONITORINFO)&info))
        return;
    unsigned rates[64];
    size_t count = 0;
    DEVMODEW mode;
    memset(&mode, 0, sizeof(mode));
    mode.dmSize = sizeof(mode);
    for (DWORD i = 0; EnumDisplaySettingsW(info.szDevice, i, &mode); ++i) {
        if (mode.dmPelsWidth != display->BackBufferWidth || mode.dmPelsHeight != display->BackBufferHeight ||
            mode.dmBitsPerPel != 32 || (mode.dmDisplayFlags & DM_INTERLACED))
            continue;
        size_t j = 0;
        while (j < count && rates[j] != mode.dmDisplayFrequency)
            ++j;
        if (j == count && count < ARRAYSIZE(rates))
            rates[count++] = mode.dmDisplayFrequency;
    }
    UINT rate = pick_refresh(rates, count, cfg_refresh);
    if (vrr != 0 && !cfg_refresh && !pacing_observed_fixed())
        rate = pick_variable(rates, count, vrr);
    if (rate && !refresh_fits_steps(rate) && (vrr == 0 || pacing_observed_fixed()))
        fprintf(stderr, "Podrace PC: fixed %u Hz: uneven frame holds (%s)\n",
                rate, cfg_refresh ? "player selection" : "least hold-time variance at desktop resolution");
    if (rate && rate != display->FullScreen_RefreshRateInHz) {
        fprintf(stderr, "Podrace PC: display: %ux%u at %u Hz (the game asked for %u)\n", display->BackBufferWidth,
                display->BackBufferHeight, rate, display->FullScreen_RefreshRateInHz);
        display->FullScreen_RefreshRateInHz = rate;
    }
}

// The game makes its window white, and shows it at a size of its own long before there is a picture.
// In Wine it stays hidden until configure or cover_monitor has given it its real place.
HWND WINAPI present_create_window(DWORD ex, LPCSTR class, LPCSTR title, DWORD style, int x, int y, int w, int h,
                                  HWND parent, HMENU menu, HINSTANCE instance, void *param) {
    if (replay_unseen())
        style &= ~WS_VISIBLE;
    HWND window = CreateWindowExA(ex, class, title, style, x, y, w, h, parent, menu, instance, param);
    if (window)
        SetClassLongPtrW(window, GCLP_HBRBACKGROUND, (LONG_PTR)GetStockObject(BLACK_BRUSH));
    return window;
}

BOOL WINAPI present_show_window(HWND window, int how) {
    return replay_unseen() || (!display_window && wine_runtime) ? FALSE : ShowWindow(window, how);
}

// Wine hears from the desktop, such as that the window got another size, only while a program reads its
// messages. It keeps that in messages of its own above 0x7fffffff, which no program sends or receives.
// So this takes none of the game's.
static void hear_desktop(void) {
    MSG msg;
    // The first look may only bring in what the desktop said. The next one acts on it.
    for (int i = 0; i < 2; ++i)
        PeekMessageW(&msg, display_window, 0x80000000, 0xffffffff, PM_REMOVE);
}

// Shows the hidden window over the whole monitor, so it never starts as an ordinary one that a tiling
// desktop places first. Hyprland ignores a window that is fullscreen before it appears and gives it a
// tile, usually within 30 ms, so then ask again. Other desktops leave it as it is, so don't wait long.
static void cover_monitor(void) {
    RECT r = monitor_rect(), now;
    if (!wine_runtime || IsWindowVisible(display_window) || IsRectEmpty(&r))
        return;
    SetWindowLongW(display_window, GWL_STYLE, WS_POPUP);
    SetWindowPos(display_window, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top,
                 SWP_FRAMECHANGED | SWP_SHOWWINDOW);
    double shown = pacing_now_ms();
    do {
        Sleep(1);
        hear_desktop();
        GetWindowRect(display_window, &now);
    } while (EqualRect(&now, &r) && pacing_now_ms() - shown < 50.0);
    if (cfg_trace)
        fprintf(stderr, "Podrace PC: display: window %ldx%ld on a %ldx%ld monitor after %.1f ms\n",
                now.right - now.left, now.bottom - now.top, r.right - r.left, r.bottom - r.top,
                pacing_now_ms() - shown);
    if (!EqualRect(&now, &r))
        SetWindowPos(display_window, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
}

static double last_pumped;

void present_pumped(void) { last_pumped = pacing_now_ms(); }

// The game reads no messages from its start until the opening movie, and would draw at a size the
// window no longer has until then.
static void learn_size(double now) {
    if (wine_runtime && now - last_pumped >= 100.0)
        hear_desktop();
    // Nor would the replay's controls do anything.
    if (now - last_pumped >= 100.0)
        replay_pump_seek();
}

static void configure(D3DPRESENT_PARAMETERS *display) {
    if (cfg_width && cfg_height) {
        display->BackBufferWidth = cfg_width;
        display->BackBufferHeight = cfg_height;
        display->FullScreen_RefreshRateInHz = 0;
    }
    if (display->BackBufferWidth && display->BackBufferHeight)
        picture_size(&display->BackBufferWidth, &display->BackBufferHeight);
    // Keep the same interval if Wine has to fall back to a borderless window.
    BOOL sync = cfg_fullscreen_vsync && !cfg_use_window && (cfg_borderless || !display->Windowed);
    display->PresentationInterval = sync ? D3DPRESENT_INTERVAL_ONE : D3DPRESENT_INTERVAL_IMMEDIATE;
    if (!cfg_use_window && !cfg_borderless) {
        cover_monitor();
        return;
    }
    display->Windowed = TRUE;
    display->FullScreen_RefreshRateInHz = 0;
    display->BackBufferFormat = D3DFMT_UNKNOWN;
    // Wine may leave an exclusive mode at the top left of a larger desktop.
    // Keep the requested render size and let D3D scale it to the monitor.
    if (cfg_borderless) {
        cover_monitor();
        RECT r = monitor_rect();
        SetWindowLongW(display_window, GWL_STYLE, WS_POPUP | WS_VISIBLE);
        SetWindowPos(display_window, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top,
                     SWP_FRAMECHANGED | SWP_SHOWWINDOW);
        RedrawWindow(display_window, NULL, NULL, RDW_INVALIDATE | RDW_ERASE | RDW_UPDATENOW);
        return;
    }
    // Wine leaves a popup to the desktop, as with any other window, only if it has a system menu.
    DWORD style = (cfg_window_frameless ? WS_POPUP : WS_OVERLAPPED | WS_CAPTION) | WS_SYSMENU | WS_MINIMIZEBOX;
    // The picture fits a window of any size there, and a tiling desktop floats one of a fixed size,
    // which it has to do for the window to get the place the player chose.
    if (wine_runtime && !cfg_window_frameless && !cfg_window_place)
        style |= WS_THICKFRAME;
    RECT area = work_rect(), frame = {0};
    AdjustWindowRect(&frame, style, FALSE);
    LONG frame_w = frame.right - frame.left, frame_h = frame.bottom - frame.top;
    UINT width = display->BackBufferWidth, height = display->BackBufferHeight;
    if (cfg_window_fill && area.right - area.left > frame_w && area.bottom - area.top > frame_h) {
        width = area.right - area.left - frame_w;
        height = area.bottom - area.top - frame_h;
        picture_size(&width, &height);
    }
    LONG outer_w = (LONG)width + frame_w, outer_h = (LONG)height + frame_h;
    POINT at = {80, 80};
    if (cfg_window_place && !IsRectEmpty(&area))
        at = window_at(&area, outer_w, outer_h, cfg_window_place);
    // A hidden window appears only with its place, not with its style.
    SetWindowLongW(display_window, GWL_STYLE, style | (IsWindowVisible(display_window) ? WS_VISIBLE : 0));
    SetWindowPos(display_window, HWND_NOTOPMOST, at.x, at.y, outer_w, outer_h,
                 SWP_FRAMECHANGED | (replay_unseen() ? SWP_HIDEWINDOW | SWP_NOACTIVATE : SWP_SHOWWINDOW));
}

static BOOL wine_exclusive(void) {
    return wine_runtime && !cfg_use_window && !cfg_borderless;
}

static void use_borderless(D3DPRESENT_PARAMETERS *display, HRESULT result) {
    fprintf(stderr, "Podrace PC: display: exclusive fullscreen refused (%#lx), trying borderless\n",
            (unsigned long)result);
    cfg_borderless = cfg_fit_window = TRUE;
    configure(display);
}

// Out of fullscreen the game stops until it's back. That time is no gameplay frame.
static LRESULT CALLBACK watch_focus(int code, WPARAM sent, LPARAM data) {
    const CWPSTRUCT *msg = (const CWPSTRUCT *)data;
    if (code == HC_ACTION && msg->message == WM_ACTIVATE && msg->hwnd == display_window)
        stats_record_focus(LOWORD(msg->wParam) != WA_INACTIVE);
    return CallNextHookEx(NULL, code, sent, data);
}

static void hook_focus(void) {
    static HHOOK hook;
    if (!hook)
        hook = SetWindowsHookExW(WH_CALLWNDPROC, watch_focus, NULL, GetCurrentThreadId());
}
