// SPDX-License-Identifier: GPL-2.0-or-later
#define COBJMACROS
#include <initguid.h>
#include <windows.h>
#include <audiopolicy.h>
#include <mmdeviceapi.h>
#include <stdlib.h>
#include <wchar.h>

#include "volume.h"

enum { NONE = -1, LOOK_MS = 3000 };
static volatile LONG wanted = NONE;
static HANDLE changed;

// Sets it on the default output, and says which that is, for the caller to free.
static WCHAR *apply(IMMDeviceEnumerator *devices, LONG level, const WCHAR *last) {
    IMMDevice *device = NULL;
    IAudioSessionManager *sessions = NULL;
    ISimpleAudioVolume *volume = NULL;
    WCHAR *id = NULL;
    if (FAILED(IMMDeviceEnumerator_GetDefaultAudioEndpoint(devices, eRender, eConsole, &device)))
        return NULL;
    if (FAILED(IMMDevice_GetId(device, &id)))
        id = NULL;
    // DirectSound plays in the process's own session, which has no name.
    if (id && (!last || wcscmp(id, last)) &&
        SUCCEEDED(IMMDevice_Activate(device, &IID_IAudioSessionManager, CLSCTX_ALL, NULL, (void **)&sessions)) &&
        SUCCEEDED(IAudioSessionManager_GetSimpleAudioVolume(sessions, NULL, 0, &volume)))
        ISimpleAudioVolume_SetMasterVolume(volume, level / 100.f, NULL);
    if (volume)
        ISimpleAudioVolume_Release(volume);
    if (sessions)
        IAudioSessionManager_Release(sessions);
    IMMDevice_Release(device);
    return id;
}

static DWORD WINAPI volume_thread(void *unused) {
    (void)unused;
    IMMDeviceEnumerator *devices = NULL;
    if (FAILED(CoInitializeEx(NULL, COINIT_MULTITHREADED)) ||
        FAILED(CoCreateInstance(&CLSID_MMDeviceEnumerator, NULL, CLSCTX_ALL, &IID_IMMDeviceEnumerator,
                                (void **)&devices)))
        return 1;
    WCHAR *last = NULL;
    for (;;) {
        // The game follows the default output when it changes, and each output has its own level. Otherwise
        // the level is left alone, so the mixer still works while the game runs.
        BOOL again = WaitForSingleObject(changed, LOOK_MS) == WAIT_OBJECT_0;
        WCHAR *now = apply(devices, wanted, again ? NULL : last);
        CoTaskMemFree(last);
        last = now;
    }
}

void volume_set(unsigned level) {
    if (level > 100 || InterlockedExchange(&wanted, (LONG)level) == (LONG)level)
        return;
    if (!changed) {
        changed = CreateEventW(NULL, FALSE, FALSE, NULL);
        HANDLE thread = changed ? CreateThread(NULL, 0, volume_thread, NULL, 0, NULL) : NULL;
        if (thread)
            CloseHandle(thread);
    }
    if (changed)
        SetEvent(changed);
}

void volume_init(void) {
    char text[8];
    DWORD length = GetEnvironmentVariableA("PODRACE_PC_VOLUME", text, sizeof(text));
    if (length && length < sizeof(text))
        volume_set(strtoul(text, NULL, 10));
}
