// SPDX-License-Identifier: GPL-2.0-or-later
// A picture that the graphics card makes NV12 is the one that the processor makes, and what the game had set on
// its device is as it was.
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include "nv12.h"
#include "nv12-card.h"

#define OK(call) assert(SUCCEEDED(call))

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

// Something that differs from what drawing the picture sets, in everything that it sets.
static struct {
    DWORD render, filter, fvf;
    IDirect3DBaseTexture9 *texture;
    IDirect3DPixelShader9 *pixel;
    IDirect3DVertexBuffer9 *stream;
    IDirect3DSurface9 *target, *depth;
    D3DVIEWPORT9 view;
    RECT scissor;
    UINT offset, stride;
} before, after;

static void note(IDirect3DDevice9 *d, __typeof__(&before) to) {
    memset(to, 0, sizeof(*to));
    OK(d->lpVtbl->GetRenderState(d, D3DRS_CULLMODE, &to->render));
    OK(d->lpVtbl->GetSamplerState(d, 0, D3DSAMP_MAGFILTER, &to->filter));
    OK(d->lpVtbl->GetFVF(d, &to->fvf));
    OK(d->lpVtbl->GetTexture(d, 0, &to->texture));
    OK(d->lpVtbl->GetPixelShader(d, &to->pixel));
    OK(d->lpVtbl->GetStreamSource(d, 0, &to->stream, &to->offset, &to->stride));
    OK(d->lpVtbl->GetRenderTarget(d, 0, &to->target));
    OK(d->lpVtbl->GetDepthStencilSurface(d, &to->depth));
    OK(d->lpVtbl->GetViewport(d, &to->view));
    OK(d->lpVtbl->GetScissorRect(d, &to->scissor));
}

static void check(IDirect3DDevice9 *d, const IDirect3DDevice9Vtbl *own, int width, int height) {
    Nv12Card card = {0};
    IDirect3DSurface9 *level, *from, *back;
    D3DLOCKED_RECT bits;
    size_t size = (size_t)width * height * 3 / 2;
    uint8_t *wanted = malloc(size), *made = malloc(size);
    assert(wanted && made && nv12_card_open(&card, d, own, width, height));
    OK(card.picture->lpVtbl->GetSurfaceLevel(card.picture, 0, &level));
    OK(d->lpVtbl->CreateOffscreenPlainSurface(d, width, height, D3DFMT_X8R8G8B8, D3DPOOL_SYSTEMMEM, &from, NULL));
    OK(d->lpVtbl->CreateOffscreenPlainSurface(d, (width + 3) / 4, height * 3 / 2, D3DFMT_A8R8G8B8, D3DPOOL_SYSTEMMEM,
                                              &back, NULL));
    OK(from->lpVtbl->LockRect(from, &bits, NULL, 0));
    for (int y = 0; y < height; ++y)
        for (int x = 0; x < width; ++x) {
            uint8_t *pixel = (uint8_t *)bits.pBits + y * bits.Pitch + x * 4;
            // Every colour at its strongest, slopes, and noise.
            for (int i = 0; i < 4; ++i)
                pixel[i] = y < 8 ? ((x / 8 + y / 4) >> i & 1) * 255 : y & 8 ? (uint8_t)(x * (i + 1) + y) : (uint8_t)(rand() >> 4);
        }
    nv12_from(bits.pBits, bits.Pitch, width, height, 2, 0, FALSE, wanted);
    OK(from->lpVtbl->UnlockRect(from));
    OK(d->lpVtbl->UpdateSurface(d, from, NULL, level, NULL));
    note(d, &before);
    OK(nv12_card_draw(&card, d, own, width, height));
    note(d, &after);
    assert(!memcmp(&before, &after, sizeof(before)));
    OK(d->lpVtbl->GetRenderTargetData(d, card.target, back));
    OK(back->lpVtbl->LockRect(back, &bits, NULL, D3DLOCK_READONLY));
    nv12_card_copy(bits.pBits, bits.Pitch, width, height, made);
    OK(back->lpVtbl->UnlockRect(back));
    int worst = 0;
    size_t apart = 0;
    for (size_t i = 0; i < size; ++i) {
        int off = abs(wanted[i] - made[i]);
        worst = max(worst, off);
        apart += off > 0;
    }
    printf("%dx%d: %.2f%% of it is not the same, by %d at most\n", width, height, 100.0 * apart / size, worst);
    assert(worst <= 1);
    level->lpVtbl->Release(level);
    from->lpVtbl->Release(from);
    back->lpVtbl->Release(back);
    nv12_card_close(&card);
    free(wanted);
    free(made);
}

// TEMPORARY: which of the device's functions are others after each step.
static IDirect3DDevice9Vtbl was;
static void look(IDirect3DDevice9 *d, const char *step) {
    void **now = (void **)d->lpVtbl, **then = (void **)&was;
    printf("TABLE %s (table at %p):", step, (void *)d->lpVtbl);
    for (unsigned i = 0; i < sizeof(was) / sizeof(void *); ++i)
        if (now[i] != then[i])
            printf(" %u", i);
    printf("\n");
    was = *d->lpVtbl;
}
static void explore(IDirect3DDevice9 *d) {
    IDirect3DStateBlock9 *block = NULL;
    DWORD value = 0;
    was = *d->lpVtbl;
    look(d, "start");
    void(STDMETHODCALLTYPE * volatile old)(void) = (void *)d->lpVtbl->SetRenderState;
    d->lpVtbl->SetRenderState(d, D3DRS_CULLMODE, D3DCULL_CCW);
    look(d, "set");
    d->lpVtbl->BeginStateBlock(d);
    look(d, "begin");
    ((HRESULT(STDMETHODCALLTYPE *)(IDirect3DDevice9 *, D3DRENDERSTATETYPE, DWORD))old)(d, D3DRS_CULLMODE, D3DCULL_NONE);
    d->lpVtbl->SetRenderState(d, D3DRS_ZENABLE, D3DZB_FALSE);
    d->lpVtbl->EndStateBlock(d, &block);
    look(d, "end");
    d->lpVtbl->GetRenderState(d, D3DRS_CULLMODE, &value);
    printf("TABLE a setting through the old function while recording: %s\n", value == D3DCULL_NONE ? "at once" : "recorded");
    block->lpVtbl->Capture(block);
    look(d, "capture");
    block->lpVtbl->Apply(block);
    look(d, "apply");
    block->lpVtbl->Release(block);
    d->lpVtbl->CreateStateBlock(d, D3DSBT_ALL, &block);
    look(d, "create all");
    block->lpVtbl->Capture(block);
    look(d, "capture all");
    block->lpVtbl->Apply(block);
    look(d, "apply all");
    block->lpVtbl->Release(block);
    d->lpVtbl->SetFVF(d, D3DFVF_XYZRHW | D3DFVF_TEX4);
    d->lpVtbl->SetVertexShader(d, NULL);
    look(d, "format");
    d->lpVtbl->SetFVF(d, D3DFVF_XYZ);
}

int main(void) {
    static const int sizes[][2] = {{640, 480}, {854, 480}, {960, 720}, {1920, 1440}, {2560, 1440}, {18, 16}};
    setvbuf(stdout, NULL, _IONBF, 0);
    IDirect3DDevice9 *d = open_device();
    IDirect3DTexture9 *texture;
    IDirect3DVertexBuffer9 *stream;
    if (!d)
        return 0;
    explore(d);
    // As in the game, where only what presentation.h has hooks for is there.
    static IDirect3DDevice9Vtbl own;
#define OWN(name) own.name = d->lpVtbl->name
    OWN(BeginScene), OWN(EndScene), OWN(CreateStateBlock), OWN(DrawPrimitiveUP), OWN(SetFVF);
    OWN(GetRenderTarget), OWN(SetRenderTarget), OWN(GetDepthStencilSurface), OWN(SetDepthStencilSurface), OWN(SetViewport);
    OWN(SetRenderState), OWN(SetSamplerState), OWN(SetTexture), OWN(SetStreamSource), OWN(SetPixelShader), OWN(SetVertexShader);
    OK(d->lpVtbl->CreateTexture(d, 16, 16, 1, 0, D3DFMT_A8R8G8B8, D3DPOOL_MANAGED, &texture, NULL));
    OK(d->lpVtbl->CreateVertexBuffer(d, 4096, 0, D3DFVF_XYZ, D3DPOOL_MANAGED, &stream, NULL));
    OK(d->lpVtbl->SetTexture(d, 0, (IDirect3DBaseTexture9 *)texture));
    OK(d->lpVtbl->SetStreamSource(d, 0, stream, 24, 12));
    OK(d->lpVtbl->SetFVF(d, D3DFVF_XYZ));
    OK(d->lpVtbl->SetRenderState(d, D3DRS_CULLMODE, D3DCULL_CW));
    OK(d->lpVtbl->SetSamplerState(d, 0, D3DSAMP_MAGFILTER, D3DTEXF_ANISOTROPIC));
    OK(d->lpVtbl->SetViewport(d, &(D3DVIEWPORT9){3, 4, 21, 22, 0.25f, 0.75f}));
    OK(d->lpVtbl->SetScissorRect(d, &(RECT){5, 6, 27, 28}));
    for (unsigned i = 0; i < ARRAYSIZE(sizes); ++i)
        check(d, &own, sizes[i][0], sizes[i][1]);
    puts("ok");
    return 0;
}
