// SPDX-License-Identifier: GPL-2.0-or-later
// What Podrace puts in a device's table of functions is still there after an overlay has recorded a block of settings, and
// the block is what it would have been.
#include <string.h>
#include "device-table.h"
#include "test-device.h"

static IDirect3DDevice9Vtbl own; // The device's functions that the ones below are in the place of.
static unsigned presents, sets;

static HRESULT WINAPI present(IDirect3DDevice9 *d, const RECT *from, const RECT *to, HWND window, const RGNDATA *dirty) {
    ++presents;
    return own.Present(d, from, to, window, dirty);
}

static HRESULT WINAPI set_state(IDirect3DDevice9 *d, D3DRENDERSTATETYPE state, DWORD value) {
    ++sets;
    return own.SetRenderState(d, state, value);
}

static HRESULT WINAPI end_block(IDirect3DDevice9 *d, IDirect3DStateBlock9 **block) {
    return table_end_block(d, own.EndStateBlock, block);
}

static HRESULT WINAPI begin_block(IDirect3DDevice9 *d) {
    return table_begin_block(d, own.BeginStateBlock, own.EndStateBlock, end_block);
}

static DWORD culling(IDirect3DDevice9 *d) {
    DWORD value = 0;
    OK(d->lpVtbl->GetRenderState(d, D3DRS_CULLMODE, &value));
    return value;
}

// As an overlay does it: through the device's table.
static IDirect3DStateBlock9 *record(IDirect3DDevice9 *d, DWORD value) {
    IDirect3DStateBlock9 *block = NULL;
    OK(d->lpVtbl->BeginStateBlock(d));
    OK(d->lpVtbl->SetRenderState(d, D3DRS_CULLMODE, value));
    OK(d->lpVtbl->EndStateBlock(d, &block));
    return block;
}

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    IDirect3DDevice9 *d = open_device();
    if (!d)
        return 0;
    IDirect3DDevice9Vtbl *table = (IDirect3DDevice9Vtbl *)d->lpVtbl;
    own = *table;
    table_put((void **)&table->Present, present);
    table_put((void **)&table->SetRenderState, set_state);
    IDirect3DStateBlock9 *block = record(d, D3DCULL_CW);
    block->lpVtbl->Release(block);
    printf("one block without it: Present is %s, SetRenderState is %s\n", table->Present == present ? "ours" : "gone",
           table->SetRenderState == set_state ? "ours" : "gone");
    table_put((void **)&table->Present, present);
    table_put((void **)&table->SetRenderState, set_state);
    table_put((void **)&table->BeginStateBlock, begin_block);
    table_put((void **)&table->EndStateBlock, end_block);
    const IDirect3DDevice9Vtbl kept = *table;
    for (int i = 0; i < 3; ++i) {
        const DWORD before = i % 2 ? D3DCULL_CW : D3DCULL_NONE, after = i % 2 ? D3DCULL_NONE : D3DCULL_CW;
        OK(d->lpVtbl->SetRenderState(d, D3DRS_CULLMODE, before));
        block = record(d, after);
        assert(!memcmp(&kept, d->lpVtbl, sizeof(kept)));
        assert(culling(d) == before); // It went to the block.
        OK(block->lpVtbl->Apply(block));
        assert(culling(d) == after);
        block->lpVtbl->Release(block);
    }
    // What fails leaves it alone too.
    assert(FAILED(d->lpVtbl->EndStateBlock(d, &block)));
    assert(!memcmp(&kept, d->lpVtbl, sizeof(kept)));
    OK(d->lpVtbl->BeginStateBlock(d));
    assert(FAILED(d->lpVtbl->BeginStateBlock(d)));
    OK(d->lpVtbl->EndStateBlock(d, &block));
    assert(!memcmp(&kept, d->lpVtbl, sizeof(kept)));
    presents = sets = 0;
    OK(d->lpVtbl->SetRenderState(d, D3DRS_CULLMODE, D3DCULL_NONE));
    OK(d->lpVtbl->Present(d, NULL, NULL, NULL, NULL));
    assert(presents == 1 && sets == 1);
    puts("ok");
    return 0;
}
