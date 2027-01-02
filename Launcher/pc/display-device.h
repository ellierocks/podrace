// SPDX-License-Identifier: GPL-2.0-or-later
// Part of present.c. Makes the Direct3D device, resets it, and waits for it when it is lost.
#pragma once

static HRESULT(WINAPI *device_level)(IDirect3DDevice9 *);
static HRESULT(WINAPI *reset_original)(IDirect3DDevice9 *, D3DPRESENT_PARAMETERS *);
static BOOL recovering;

// Testing only: PODRACE_PC_TEST_LOSE=every loses the device every that many frames of a linked game or a replay,
// as Windows does while the game is out of fullscreen. Each time it is lost twice more while the
// game recovers: before the Reset and during it.
static unsigned test_lose;
static BOOL test_fail_reset;

static HRESULT get_level(IDirect3DDevice9 *device) {
    static unsigned last, left;
    static BOOL lost_again;
    if (!test_lose)
        return device_level(device);
    if (left)
        return --left ? D3DERR_DEVICELOST : D3DERR_DEVICENOTRESET;
    unsigned turn = (replay_playing() ? replay_current() : link_current()) / test_lose;
    if (recovering && !lost_again) {
        lost_again = test_fail_reset = TRUE;
        left = 6;
        return D3DERR_DEVICELOST;
    }
    if (!recovering && turn != last && !link_replaying()) {
        last = turn;
        lost_again = FALSE;
        left = 6;
        return D3DERR_DEVICELOST;
    }
    return device_level(device);
}

// Returns once the device can be reset. The window needs its messages to get the focus back.
static HRESULT wait_for_device(IDirect3DDevice9 *device) {
    HRESULT level;
    double last_stats = pacing_now_ms();
    while ((level = get_level(device)) == D3DERR_DEVICELOST) {
        MSG msg;
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) {
                replay_close(); // Only the game's own ExitProcess is hooked.
                ExitProcess((UINT)msg.wParam);
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        double now = pacing_now_ms();
        if (now - last_stats >= 100.0) {
            last_stats = now;
            stats_maybe_report(now);
        }
        Sleep(20);
    }
    return level;
}

// The game's recovery frees its surfaces before the Reset and draws without them if the
// device is lost again by then, which crashes. So it waits there instead.
static HRESULT WINAPI hooked_level(IDirect3DDevice9 *device) {
    return recovering ? wait_for_device(device) : get_level(device);
}

static HRESULT WINAPI reset_device(IDirect3DDevice9 *device, D3DPRESENT_PARAMETERS *display) {
    for (;;) {
        D3DPRESENT_PARAMETERS attempt = *display;
        HRESULT result = test_fail_reset ? D3DERR_DEVICELOST : reset_original(device, &attempt);
        test_fail_reset = FALSE;
        if (!recovering || (result != D3DERR_DEVICELOST && result != D3DERR_DEVICENOTRESET)) {
            *display = attempt;
            return result;
        }
        fputs("Podrace PC: display lost again during its reset, retrying\n", stderr);
        Sleep(20);
        wait_for_device(device);
    }
}

void present_recovering(BOOL now) {
    recovering = now;
    filter_set_recovering(now);
    if (now) {
        release_frame_queries();
        gpu_close();
    }
    stats.has_present = FALSE;
    stats.has_sample = FALSE;
    stats_invalidate();
}

BOOL present_is_recovering(void) { return recovering; }

// Takes back a refresh rate the driver lists but won't set.
static BOOL refused_refresh(HRESULT result, D3DPRESENT_PARAMETERS *display, UINT original) {
    if ((result != D3DERR_INVALIDCALL && result != D3DERR_NOTAVAILABLE) || !cfg_pick_refresh || display->Windowed || display->FullScreen_RefreshRateInHz == original)
        return FALSE;
    fprintf(stderr, "Podrace PC: display: %u Hz refused, using the game's choice\n",
            display->FullScreen_RefreshRateInHz);
    cfg_pick_refresh = FALSE;
    display->FullScreen_RefreshRateInHz = original;
    return TRUE;
}

// What the game reads back. With its own picture that's what it asked for.
static void tell_game(D3DPRESENT_PARAMETERS *game, const D3DPRESENT_PARAMETERS *real, BOOL output) {
    if (!output) {
        *game = *real;
        return;
    }
    game->FullScreen_RefreshRateInHz = real->FullScreen_RefreshRateInHz;
    // A window asks for the desktop's format as "unknown". The game makes its own textures with it.
    game->BackBufferFormat = real->BackBufferFormat;
}

static HRESULT reset_to(IDirect3DDevice9 *device, D3DPRESENT_PARAMETERS *real) {
    UINT refresh = real->FullScreen_RefreshRateInHz;
    set_refresh(real);
    UINT buffers = real->BackBufferCount;
    if (buffers > 1)
        real->BackBufferCount = 1;
    HRESULT result = reset_device(device, real);
    if (refused_refresh(result, real, refresh))
        result = reset_device(device, real);
    if (FAILED(result) && buffers > 1 && real->BackBufferCount == 1) {
        real->BackBufferCount = buffers;
        result = reset_device(device, real);
    }
    return result;
}

static BOOL lost(HRESULT result) { return result == D3DERR_DEVICELOST || result == D3DERR_DEVICENOTRESET; }

// Resets with the picture on the desktop's mode, or in a mode of its own size if that fails.
static HRESULT reset_game(IDirect3DDevice9 *device, D3DPRESENT_PARAMETERS *display) {
    // Direct3D may clear some of what it's given.
    D3DPRESENT_PARAMETERS real, wanted;
    BOOL output = output_mode(display, &wanted);
    real = wanted;
    HRESULT result = reset_to(device, &real);
    while (SUCCEEDED(result) && output) {
        result = output_open(device, display);
        // Lost again right after its reset. See wait_for_device.
        if (!recovering || !lost(result))
            break;
        wait_for_device(device);
        real = wanted;
        result = reset_to(device, &real);
    }
    if (FAILED(result) && wine_exclusive() && !lost(result)) {
        use_borderless(display, result);
        return reset_game(device, display);
    }
    if (FAILED(result) && output && !lost(result)) {
        fprintf(stderr, "Podrace PC: display: no picture on the desktop's mode (%#lx)\n", (unsigned long)result);
        cfg_output = output = FALSE;
        real = *display;
        result = reset_to(device, &real);
    }
    if (SUCCEEDED(result))
        tell_game(display, &real, output);
    return result;
}

static HRESULT WINAPI hooked_reset(IDirect3DDevice9 *device, D3DPRESENT_PARAMETERS *display) {
    if (device != display_device)
        return reset_original(device, display);
    release_frame_queries();
    gpu_close();
    filter_forget();
    stats_invalidate();
    if (replay_playing())
        replay_device_reset();
    output_close(device);
    configure(display);
    HRESULT result = reset_game(device, display);
    if (SUCCEEDED(result)) {
        log_display(device, display, "Reset");
        init_frame_queries(device);
        if (!wine_runtime)
            gpu_open(device);
        watch_vblanks(device, display_window, display);
    }
    pin_fpu();
    return result;
}

typedef HRESULT(WINAPI *CreateDevice)(IDirect3D9 *, UINT, D3DDEVTYPE, HWND, DWORD, D3DPRESENT_PARAMETERS *,
                                      IDirect3DDevice9 **);

static HRESULT create_with(CreateDevice create, IDirect3D9 *api, UINT adapter, D3DDEVTYPE type, HWND focus,
                           DWORD flags, D3DPRESENT_PARAMETERS *display, IDirect3DDevice9 **out) {
    UINT orig_buffers = display->BackBufferCount;
    if (orig_buffers > 1)
        display->BackBufferCount = 1;
    HRESULT result = create(api, adapter, type, focus, flags, display, out);
    if (FAILED(result) && orig_buffers > 1 && display->BackBufferCount == 1) {
        display->BackBufferCount = orig_buffers;
        result = create(api, adapter, type, focus, flags, display, out);
    }
    return result;
}

// A GPU DXVK accepts can still fail to make a device. The game must start anyway.
static HRESULT create_any(IDirect3D9 *api, UINT adapter, D3DDEVTYPE type, HWND focus, DWORD flags,
                          D3DPRESENT_PARAMETERS *display, IDirect3DDevice9 **out) {
    static IDirect3D9 *native; // after DXVK failed once, for good
    if (native)
        return create_with(native->lpVtbl->CreateDevice, native, adapter, type, focus, flags, display, out);
    D3DPRESENT_PARAMETERS wanted = *display;
    // DXVK minimizes on focus loss. On XWayland that can leave the restored picture
    // in a tiny corner even after a successful fullscreen Reset. Let the desktop
    // switch windows while keeping the game's fullscreen surface intact.
    if (using_dxvk && wine_exclusive())
        flags |= D3DCREATE_NOWINDOWCHANGES;
    HRESULT result = create_with(create_device, api, adapter, type, focus, flags, display, out);
    // Try the same renderer in a window before switching to Wine's Direct3D.
    if (wine_exclusive())
        return result;
    IDirect3D9 *fallback = FAILED(result) && using_dxvk ? factory(D3D_SDK_VERSION) : NULL;
    if (fallback) {
        fprintf(stderr, "Podrace PC: DXVK failed to start (0x%08lx), using system Direct3D\n", result);
        *display = wanted;
        result = create_with(fallback->lpVtbl->CreateDevice, fallback, adapter, type, focus, flags, display, out);
        if (SUCCEEDED(result)) {
            native = fallback;
            using_dxvk = FALSE;
        } else {
            fallback->lpVtbl->Release(fallback);
        }
    }
    return result;
}

// At the rate that suits the game, if the display takes it.
static HRESULT create_shown(IDirect3D9 *api, UINT adapter, D3DDEVTYPE type, HWND focus, DWORD flags,
                            D3DPRESENT_PARAMETERS *real, IDirect3DDevice9 **out) {
    *out = NULL;
    UINT refresh = real->FullScreen_RefreshRateInHz;
    set_refresh(real);
    HRESULT result = create_any(api, adapter, type, focus, flags, real, out);
    if (refused_refresh(result, real, refresh))
        result = create_any(api, adapter, type, focus, flags, real, out);
    return result;
}

static HRESULT WINAPI hooked_create(IDirect3D9 *api, UINT adapter, D3DDEVTYPE type, HWND focus,
                                    DWORD flags, D3DPRESENT_PARAMETERS *display, IDirect3DDevice9 **out) {
    main_thread_id = GetCurrentThreadId();
    vrr = display_vrr(api->lpVtbl->GetAdapterMonitor(api, adapter));
    if (!wine_runtime)
        flags |= D3DCREATE_MULTITHREADED;
    // Queries keep their device alive, and fullscreen allows only one.
    release_frame_queries();
    gpu_close();
    filter_forget();
    display_window = display->hDeviceWindow ? display->hDeviceWindow : focus;
    output_close(NULL);
    D3DPRESENT_PARAMETERS original = *display, real;
    configure(display);
    BOOL output = output_mode(display, &real);
    HRESULT result = create_shown(api, adapter, type, focus, flags, &real, out);
    if (FAILED(result) && wine_exclusive()) {
        use_borderless(display, result);
        output = output_mode(display, &real);
        result = create_shown(api, adapter, type, focus, flags, &real, out);
    }
    if (FAILED(result) && output) {
        fprintf(stderr, "Podrace PC: display: the desktop's mode failed (%#lx)\n", (unsigned long)result);
        cfg_output = output = FALSE;
        real = *display;
        result = create_shown(api, adapter, type, focus, flags, &real, out);
    }
    if (FAILED(result) && cfg_width && !cfg_use_window) {
        fprintf(stderr, "Podrace PC: fullscreen %ux%u failed, trying game default\n", cfg_width, cfg_height);
        cfg_width = cfg_height = 0;
        cfg_borderless = cfg_fit_window = FALSE;
        *display = original;
        configure(display);
        real = *display;
        result = create_shown(api, adapter, type, focus, flags, &real, out);
    }
    if (SUCCEEDED(result) && *out) {
        replay_graphics_device(*out);
        replace((void **)&(*out)->lpVtbl->Present, hooked_present, (void **)&present_device);
        filter_install(*out);
        replace((void **)&(*out)->lpVtbl->Reset, hooked_reset, (void **)&reset_original);
        replace((void **)&(*out)->lpVtbl->TestCooperativeLevel, hooked_level, (void **)&device_level);
        replace((void **)&(*out)->lpVtbl->GetBackBuffer, hooked_back_buffer, (void **)&stock_back_buffer);
        HRESULT opened = output ? output_open(*out, display) : D3D_OK;
        if (SUCCEEDED(opened)) {
            tell_game(display, &real, output);
        } else {
            fprintf(stderr, "Podrace PC: display: no picture on the desktop's mode (%#lx)\n", (unsigned long)opened);
            cfg_output = FALSE;
            real = *display;
            if (SUCCEEDED(result = reset_to(*out, &real)))
                tell_game(display, &real, FALSE);
        }
    }
    if (FAILED(result) && *out) {
        (*out)->lpVtbl->Release(*out);
        *out = NULL;
    }
    if (SUCCEEDED(result) && *out) {
        log_display(*out, display, "CreateDevice");
        init_frame_queries(*out);
        if (!wine_runtime)
            gpu_open(*out);
        vrr = display_vrr(api->lpVtbl->GetAdapterMonitor(api, adapter));
        watch_vblanks(*out, display_window, &real);
        hook_focus();
        if (replay_playing())
            replay_ui_attach(display_window);
        log_startup(api, adapter, *out, &real);
        if (wine_runtime)
            hear_desktop();
    }
    pin_fpu();
    return result;
}
