// SPDX-License-Identifier: GPL-2.0-or-later
// Windows writes all of a device's table of functions anew when a block of settings is recorded, and again when it ends.
// What others put there is gone then: one block that an overlay records, as D3DX does for its text and sprites, would take
// every function of Podrace's out of the game. So the table is put back as it was. Wine and DXVK leave it alone.
#pragma once
#include <d3d9.h>

typedef HRESULT(WINAPI *BeginBlock)(IDirect3DDevice9 *);
typedef HRESULT(WINAPI *EndBlock)(IDirect3DDevice9 *, IDirect3DStateBlock9 **);

static struct {
    IDirect3DDevice9Vtbl before;
    EndBlock end; // What ends the block. NULL while none is recorded.
} table_kept;

static void table_put(void **slot, void *function) {
    DWORD old;
    if (*slot == function || !VirtualProtect(slot, sizeof(*slot), PAGE_READWRITE, &old))
        return;
    *slot = function;
    VirtualProtect(slot, sizeof(*slot), old, &old);
}

// Has `begin`, the device's own function, begin a block, and keeps the table for its end. `hook` stays in the table to hear
// of that, in the place of `end`, which is the device's own too.
static HRESULT table_begin_block(IDirect3DDevice9 *d, BeginBlock begin, EndBlock end, EndBlock hook) {
    IDirect3DDevice9Vtbl *table = (IDirect3DDevice9Vtbl *)d->lpVtbl;
    const IDirect3DDevice9Vtbl before = *table;
    HRESULT result = begin(d);
    if (SUCCEEDED(result)) {
        table_kept.before = before;
        table_kept.end = table->EndStateBlock == hook ? end : table->EndStateBlock;
        table_put((void **)&table->EndStateBlock, hook);
    }
    return result;
}

static HRESULT table_end_block(IDirect3DDevice9 *d, EndBlock end, IDirect3DStateBlock9 **block) {
    HRESULT result = (table_kept.end ? table_kept.end : end)(d, block);
    if (SUCCEEDED(result) && table_kept.end) {
        void **table = (void **)d->lpVtbl, *const *before = (void *const *)&table_kept.before;
        for (unsigned i = 0; i < sizeof(table_kept.before) / sizeof(void *); ++i)
            table_put(&table[i], before[i]);
        table_kept.end = NULL;
    }
    return result;
}
