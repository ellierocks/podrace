// SPDX-License-Identifier: GPL-2.0-or-later
// A Direct3D 9 device for the tests that need one.
#pragma once
#include <assert.h>
#include <d3d9.h>
#include <stdio.h>

#define OK(call) assert(SUCCEEDED(call))

// NULL where there is no Direct3D 9.
static IDirect3DDevice9 *open_device(void) {
    HWND window = CreateWindowW(L"STATIC", L"", WS_POPUP, 0, 0, 64, 64, NULL, NULL, NULL, NULL);
    HMODULE library = LoadLibraryW(L"d3d9.dll");
    __typeof__(&Direct3DCreate9) create = library ? (void *)GetProcAddress(library, "Direct3DCreate9") : NULL;
    IDirect3D9 *api = create ? create(D3D_SDK_VERSION) : NULL;
    D3DPRESENT_PARAMETERS wanted = {
        .BackBufferWidth = 64, .BackBufferHeight = 64, .BackBufferFormat = D3DFMT_X8R8G8B8, .BackBufferCount = 1,
        .SwapEffect = D3DSWAPEFFECT_DISCARD, .hDeviceWindow = window, .Windowed = TRUE,
        .EnableAutoDepthStencil = TRUE, .AutoDepthStencilFormat = D3DFMT_D24S8,
    };
    D3DADAPTER_IDENTIFIER9 card;
    IDirect3DDevice9 *device = NULL;
    HRESULT result = api ? api->lpVtbl->CreateDevice(api, 0, D3DDEVTYPE_HAL, window, D3DCREATE_HARDWARE_VERTEXPROCESSING,
                                                     &wanted, &device) : E_FAIL;
    if (FAILED(result) && api)
        result = api->lpVtbl->CreateDevice(api, 0, D3DDEVTYPE_HAL, window, D3DCREATE_SOFTWARE_VERTEXPROCESSING, &wanted,
                                           &device);
    if (FAILED(result)) {
        printf("no Direct3D 9 here (%#lx)\n", (unsigned long)result);
        return NULL;
    }
    if (SUCCEEDED(api->lpVtbl->GetAdapterIdentifier(api, 0, 0, &card)))
        printf("on %s\n", card.Description);
    return device;
}
