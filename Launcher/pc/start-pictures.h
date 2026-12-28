// SPDX-License-Identifier: GPL-2.0-or-later
// Part of present.c. The game's first screens, from its start to where playback can first go. Every game shows the
// same ones, so where a run was restarted, replay.c shows these again for as long as the runner had them.
#pragma once
#include "replay-pack.h"

enum {
    START_FRAMES = 1500,
    START_PICTURES = 400,
    START_BYTES = 192 << 20,
    START_WIDTH = 1440, // At most. A larger picture is kept smaller.
};

typedef struct {
    uint8_t *data;
    uint32_t packed;
    PackHash hash;
} StartPicture;

static struct {
    StartPicture pictures[START_PICTURES];
    uint16_t of[START_FRAMES]; // Each frame's picture, from 1.
    unsigned count, last;      // The last frame that has one.
    uint32_t bytes, row, size;
    UINT width, height;
    D3DFORMAT format;
    uint8_t *scratch;
    IDirect3DSurface9 *small, *copy;
    BOOL full;
} start;

static void start_lost(void) {
    if (start.small)
        start.small->lpVtbl->Release(start.small);
    if (start.copy)
        start.copy->lpVtbl->Release(start.copy);
    start.small = start.copy = NULL;
}

static BOOL start_surfaces(IDirect3DDevice9 *device) {
    if (start.small && start.copy)
        return TRUE;
    start_lost();
    return SUCCEEDED(device->lpVtbl->CreateRenderTarget(device, start.width, start.height, start.format,
                                                        D3DMULTISAMPLE_NONE, 0, FALSE, &start.small, NULL)) &&
           SUCCEEDED(device->lpVtbl->CreateOffscreenPlainSurface(device, start.width, start.height, start.format,
                                                                 D3DPOOL_SYSTEMMEM, &start.copy, NULL));
}

// What `real` has is what the game shows at this frame.
static void start_keep(IDirect3DDevice9 *device, IDirect3DSurface9 *real, unsigned frame) {
    D3DSURFACE_DESC desc;
    D3DLOCKED_RECT bits;
    if (start.full || !frame || frame >= START_FRAMES || FAILED(real->lpVtbl->GetDesc(real, &desc)))
        return;
    if (!start.size) {
        if (desc.Format != D3DFMT_X8R8G8B8 && desc.Format != D3DFMT_A8R8G8B8) {
            start.full = TRUE;
            return;
        }
        start.width = min(desc.Width, (UINT)START_WIDTH);
        start.height = max(1, (UINT)((uint64_t)desc.Height * start.width / desc.Width));
        start.format = desc.Format;
        start.row = start.width * 4;
        start.size = start.row * start.height;
        start.scratch = malloc(start.size + pack_bound(start.size));
        start.full = !start.scratch;
    }
    if (start.full || !start_surfaces(device) ||
        FAILED(stock.StretchRect(device, real, NULL, start.small, NULL, D3DTEXF_LINEAR)) ||
        FAILED(device->lpVtbl->GetRenderTargetData(device, start.small, start.copy)) ||
        FAILED(start.copy->lpVtbl->LockRect(start.copy, &bits, NULL, D3DLOCK_READONLY)))
        return;
    for (UINT y = 0; y < start.height; ++y)
        memcpy(start.scratch + y * start.row, (const uint8_t *)bits.pBits + y * bits.Pitch, start.row);
    start.copy->lpVtbl->UnlockRect(start.copy);
    PackHash hash = pack_hash(start.scratch, start.size);
    unsigned is = 0;
    for (unsigned i = start.count; i && !is; --i)
        if (start.pictures[i - 1].hash.low == hash.low && start.pictures[i - 1].hash.high == hash.high)
            is = i;
    if (!is) {
        uint8_t *packed = start.scratch + start.size;
        uint32_t size = pack(start.scratch, start.size, packed);
        uint8_t *data = start.count < START_PICTURES && start.bytes + size <= START_BYTES ? malloc(size) : NULL;
        if (!data) {
            start.full = TRUE;
            return;
        }
        memcpy(data, packed, size);
        start.bytes += size;
        start.pictures[start.count++] = (StartPicture){.data = data, .packed = size, .hash = hash};
        is = start.count;
    }
    start.of[frame] = (uint16_t)is;
    start.last = max(start.last, frame);
}

// Black before the first frame.
static BOOL start_show(IDirect3DDevice9 *device, IDirect3DSurface9 *to, unsigned frame) {
    D3DLOCKED_RECT bits;
    frame = min(frame, start.last);
    while (frame && !start.of[frame])
        --frame;
    if (!frame)
        return SUCCEEDED(device->lpVtbl->ColorFill(device, to, NULL, 0xff000000));
    const StartPicture *picture = &start.pictures[start.of[frame] - 1];
    if (!start_surfaces(device) || !unpack(picture->data, picture->packed, start.scratch, start.size) ||
        FAILED(start.copy->lpVtbl->LockRect(start.copy, &bits, NULL, 0)))
        return FALSE;
    for (UINT y = 0; y < start.height; ++y)
        memcpy((uint8_t *)bits.pBits + y * bits.Pitch, start.scratch + y * start.row, start.row);
    start.copy->lpVtbl->UnlockRect(start.copy);
    return SUCCEEDED(device->lpVtbl->UpdateSurface(device, start.copy, NULL, start.small, NULL)) &&
           SUCCEEDED(stock.StretchRect(device, start.small, NULL, to, NULL, D3DTEXF_LINEAR));
}
