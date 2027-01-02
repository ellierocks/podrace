// SPDX-License-Identifier: GPL-2.0-or-later
// Makes a picture NV12 (nv12.h) on the graphics card, so that only three eighths of its bytes are read back and the
// processor only has to pass them on. The target is a quarter of the picture's width in pixels of four bytes, so each
// pixel is four bytes of NV12: the rows of light, then below them the rows of colour.
#pragma once
#include <d3d9.h>
#include <emmintrin.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

// Direct3D 9's shader code, as its assembler writes it for what is in the comments.
#define SHADER_REG(type, number) (0x80000000u | (((type) & 7u) << 28) | (((type) & 0x18u) << 8) | (number))
#define SHADER_TO(type, number, mask) (SHADER_REG(type, number) | (mask) << 16)
#define SHADER_FROM(type, number) (SHADER_REG(type, number) | 0xe4u << 16)   // .xyzw
#define SHADER_W_OF(type, number) (SHADER_REG(type, number) | 0xffu << 16)   // .wwww
enum { REG_R, REG_C = 2, REG_T, REG_OUT = 8, REG_S = 10 };                   // r#, c#, t#, oC#, s#
enum { TO_RED = 1, TO_GREEN = 2, TO_BLUE = 4, TO_ALPHA = 8, TO_XY = 3, TO_ALL = 15 };
enum { PS_2_0 = 0xffff0200, OP_MOV = 0x02000001, OP_ADD = 0x03000002, OP_DP3 = 0x03000008, OP_DCL = 0x0200001f,
       OP_TEXLD = 0x03000042, OP_DEF = 0x05000051, OP_END = 0x0000ffff, IS_COORDINATE = 0x80000000, IS_2D = 0x90000000 };
#define SHADER_DP3(mask, texel, factors) OP_DP3, SHADER_TO(REG_R, 4, mask), SHADER_FROM(REG_R, texel), SHADER_FROM(REG_C, factors)
#define SHADER_DCL(t) OP_DCL, IS_COORDINATE, SHADER_TO(REG_T, t, TO_XY)
#define SHADER_TEXLD(r, t) OP_TEXLD, SHADER_TO(REG_R, r, TO_ALL), SHADER_FROM(REG_T, t), SHADER_FROM(REG_S, 0)

// Four pixels beside each other, each as its light. In memory blue comes first, then green, red and alpha.
static const DWORD nv12_light_shader[] = {
    PS_2_0,
    OP_DEF, SHADER_TO(REG_C, 0, TO_ALL), 0x3e3af7cb, 0x3f1d3e37, 0x3d7dfb1d, 0x3d808081, // 0.182586, 0.614231, 0.062007, 16/255
    SHADER_DCL(0), SHADER_DCL(1), SHADER_DCL(2), SHADER_DCL(3), OP_DCL, IS_2D, SHADER_TO(REG_S, 0, TO_ALL),
    SHADER_TEXLD(0, 0), SHADER_TEXLD(1, 1), SHADER_TEXLD(2, 2), SHADER_TEXLD(3, 3),
    SHADER_DP3(TO_BLUE, 0, 0), SHADER_DP3(TO_GREEN, 1, 0), SHADER_DP3(TO_RED, 2, 0), SHADER_DP3(TO_ALPHA, 3, 0),
    OP_ADD, SHADER_TO(REG_R, 4, TO_ALL), SHADER_FROM(REG_R, 4), SHADER_W_OF(REG_C, 0),
    OP_MOV, SHADER_TO(REG_OUT, 0, TO_ALL), SHADER_FROM(REG_R, 4),
    OP_END,
};
// Two squares of four pixels beside each other, each as its U and its V. Read from where a square's pixels meet,
// the card gives their mean.
static const DWORD nv12_colour_shader[] = {
    PS_2_0,
    OP_DEF, SHADER_TO(REG_C, 0, TO_ALL), 0xbdce1e4d, 0xbead594e, 0x3ee0e0e1, 0x3f008081, // -0.100644, -0.338572, 0.439216, 128/255
    OP_DEF, SHADER_TO(REG_C, 1, TO_ALL), 0x3ee0e0e1, 0xbecc4226, 0xbd24f5da, 0x00000000, // 0.439216, -0.398942, -0.040274
    SHADER_DCL(0), SHADER_DCL(1), OP_DCL, IS_2D, SHADER_TO(REG_S, 0, TO_ALL),
    SHADER_TEXLD(0, 0), SHADER_TEXLD(1, 1),
    SHADER_DP3(TO_BLUE, 0, 0), SHADER_DP3(TO_GREEN, 0, 1), SHADER_DP3(TO_RED, 1, 0), SHADER_DP3(TO_ALPHA, 1, 1),
    OP_ADD, SHADER_TO(REG_R, 4, TO_ALL), SHADER_FROM(REG_R, 4), SHADER_W_OF(REG_C, 0),
    OP_MOV, SHADER_TO(REG_OUT, 0, TO_ALL), SHADER_FROM(REG_R, 4),
    OP_END,
};

typedef struct {
    IDirect3DTexture9 *picture;
    IDirect3DSurface9 *target;
    IDirect3DPixelShader9 *light, *colour;
    IDirect3DStateBlock9 *theirs; // What the game has set while a picture is drawn.
} Nv12Card;

static void nv12_card_close(Nv12Card *c) {
    IUnknown *all[] = {(IUnknown *)c->picture, (IUnknown *)c->target, (IUnknown *)c->light, (IUnknown *)c->colour,
                       (IUnknown *)c->theirs};
    for (unsigned i = 0; i < ARRAYSIZE(all); ++i)
        if (all[i])
            all[i]->lpVtbl->Release(all[i]);
    memset(c, 0, sizeof(*c));
}

// Makes `picture`, which pictures this large are put in, and what draws them into `target`. FALSE if this card can't.
// `own`: the device's own functions, for those that the game calls through others, which remember what it set
// (presentation.h). The rest aren't in it.
static BOOL nv12_card_open(Nv12Card *c, IDirect3DDevice9 *device, const IDirect3DDevice9Vtbl *own, UINT width, UINT height) {
    D3DCAPS9 caps;
    if (c->theirs)
        return TRUE;
    if (FAILED(device->lpVtbl->GetDeviceCaps(device, &caps)) || (caps.PixelShaderVersion & 0xffff) < 0x0200 ||
        caps.MaxTextureWidth < width || caps.MaxTextureHeight < height * 3 / 2 ||
        FAILED(device->lpVtbl->CreateTexture(device, width, height, 1, D3DUSAGE_RENDERTARGET, D3DFMT_X8R8G8B8,
                                             D3DPOOL_DEFAULT, &c->picture, NULL)) ||
        FAILED(device->lpVtbl->CreateRenderTarget(device, (width + 3) / 4, height * 3 / 2, D3DFMT_A8R8G8B8,
                                                  D3DMULTISAMPLE_NONE, 0, FALSE, &c->target, NULL)) ||
        FAILED(device->lpVtbl->CreatePixelShader(device, nv12_light_shader, &c->light)) ||
        FAILED(device->lpVtbl->CreatePixelShader(device, nv12_colour_shader, &c->colour)) ||
        FAILED(own->CreateStateBlock(device, D3DSBT_ALL, &c->theirs))) {
        nv12_card_close(c);
        return FALSE;
    }
    return TRUE;
}

// Sets what drawing it needs. Not through a block that remembers these: Windows has other functions in the device's
// table while one is recorded, so `own` would set them at once, and what the game calls through would be lost.
static void nv12_card_set(const Nv12Card *c, IDirect3DDevice9 *device, const IDirect3DDevice9Vtbl *own, UINT width, UINT height) {
    static const DWORD render[][2] = {
        {D3DRS_ZENABLE, D3DZB_FALSE},      {D3DRS_FILLMODE, D3DFILL_SOLID},        {D3DRS_CULLMODE, D3DCULL_NONE},
        {D3DRS_ALPHABLENDENABLE, FALSE},   {D3DRS_ALPHATESTENABLE, FALSE},         {D3DRS_STENCILENABLE, FALSE},
        {D3DRS_SCISSORTESTENABLE, FALSE},  {D3DRS_FOGENABLE, FALSE},               {D3DRS_COLORWRITEENABLE, 15},
        {D3DRS_SRGBWRITEENABLE, FALSE},    {D3DRS_CLIPPLANEENABLE, 0},             {D3DRS_WRAP0, 0},
        {D3DRS_WRAP1, 0},                  {D3DRS_WRAP2, 0},                       {D3DRS_WRAP3, 0},
        {D3DRS_MULTISAMPLEMASK, 0xffffffff},
    };
    static const DWORD sampler[][2] = {
        {D3DSAMP_ADDRESSU, D3DTADDRESS_CLAMP}, {D3DSAMP_ADDRESSV, D3DTADDRESS_CLAMP}, {D3DSAMP_MINFILTER, D3DTEXF_POINT},
        {D3DSAMP_MAGFILTER, D3DTEXF_POINT},    {D3DSAMP_MIPFILTER, D3DTEXF_NONE},     {D3DSAMP_MAXMIPLEVEL, 0},
        {D3DSAMP_SRGBTEXTURE, FALSE},
    };
    for (unsigned i = 0; i < ARRAYSIZE(render); ++i)
        own->SetRenderState(device, render[i][0], render[i][1]);
    for (unsigned i = 0; i < ARRAYSIZE(sampler); ++i)
        own->SetSamplerState(device, 0, sampler[i][0], sampler[i][1]);
    // Without a vertex shader, these say which of a corner's places in the picture a pixel shader gets, and how.
    for (DWORD n = 0; n < 4; ++n) {
        own->SetTextureStageState(device, n, D3DTSS_TEXCOORDINDEX, n);
        own->SetTextureStageState(device, n, D3DTSS_TEXTURETRANSFORMFLAGS, D3DTTFF_DISABLE);
    }
    own->SetTexture(device, 0, (IDirect3DBaseTexture9 *)c->picture);
    own->SetVertexShader(device, NULL);
    own->SetPixelShader(device, c->light);
    own->SetFVF(device, D3DFVF_XYZRHW | D3DFVF_TEX4);
    own->SetViewport(device, &(D3DVIEWPORT9){0, 0, (width + 3) / 4, height * 3 / 2, 0.0f, 1.0f});
}

// Draws what is in `picture` into `target`. The game's device is as it was afterwards.
static HRESULT nv12_card_draw(const Nv12Card *c, IDirect3DDevice9 *device, const IDirect3DDevice9Vtbl *own, UINT width, UINT height) {
    typedef struct {
        float x, y, z, rhw, at[4][2];
    } Corner;
    const float wide = (float)((width + 3) / 4), pixel = 1.0f / (float)width;
    Corner light[4], colour[4];
    for (int i = 0; i < 4; ++i) {
        const float right = (float)(i & 1), low = (float)(i >> 1);
        // Direct3D 9 has the middle of a pixel at its whole number.
        light[i] = (Corner){right * wide - 0.5f, low * (float)height - 0.5f, 0.0f, 1.0f, {{0}}};
        colour[i] = (Corner){right * wide - 0.5f, (1.0f + low / 2.0f) * (float)height - 0.5f, 0.0f, 1.0f, {{0}}};
        // Across, the middle of a target's pixel is the middle of the four that go into it.
        const float across = right * wide * 4.0f * pixel;
        for (int n = 0; n < 4; ++n) {
            light[i].at[n][0] = across + ((float)n - 1.5f) * pixel;
            colour[i].at[n][0] = across + (n ? pixel : -pixel);
            light[i].at[n][1] = colour[i].at[n][1] = low;
        }
    }
    IDirect3DSurface9 *target = NULL, *depth = NULL;
    IDirect3DVertexBuffer9 *stream = NULL;
    UINT offset = 0, stride = 0;
    HRESULT result = own->GetRenderTarget(device, 0, &target);
    if (FAILED(result))
        return result;
    if (FAILED(own->GetDepthStencilSurface(device, &depth)))
        depth = NULL;
    // Drawing from memory lets go of the first stream, and a state block leaves out where in it the game was.
    device->lpVtbl->GetStreamSource(device, 0, &stream, &offset, &stride);
    c->theirs->lpVtbl->Capture(c->theirs);
    own->SetDepthStencilSurface(device, NULL);
    result = own->SetRenderTarget(device, 0, c->target);
    nv12_card_set(c, device, own, width, height);
    if (SUCCEEDED(result) && SUCCEEDED(result = own->BeginScene(device))) {
        result = own->DrawPrimitiveUP(device, D3DPT_TRIANGLESTRIP, 2, light, sizeof(Corner));
        own->SetPixelShader(device, c->colour);
        own->SetSamplerState(device, 0, D3DSAMP_MINFILTER, D3DTEXF_LINEAR);
        own->SetSamplerState(device, 0, D3DSAMP_MAGFILTER, D3DTEXF_LINEAR);
        if (SUCCEEDED(result))
            result = own->DrawPrimitiveUP(device, D3DPT_TRIANGLESTRIP, 2, colour, sizeof(Corner));
        own->EndScene(device);
    }
    own->SetRenderTarget(device, 0, target);
    own->SetDepthStencilSurface(device, depth);
    // Also the viewport, which a new target resets.
    c->theirs->lpVtbl->Apply(c->theirs);
    own->SetStreamSource(device, 0, stream, offset, stride);
    target->lpVtbl->Release(target);
    if (depth)
        depth->lpVtbl->Release(depth);
    if (stream)
        stream->lpVtbl->Release(stream);
    return result;
}

// Copies past the processor's cache, which a picture doesn't fit in. It takes half as long: what was at `to` isn't
// read first.
static void nv12_card_pass(const uint8_t *from, size_t size, uint8_t *to) {
    size_t i = min(size, -(uintptr_t)to & 15);
    memcpy(to, from, i);
    for (; i + 16 <= size; i += 16)
        _mm_stream_si128((__m128i *)(to + i), _mm_loadu_si128((const __m128i *)(from + i)));
    memcpy(to + i, from + i, size - i);
}

// What the card made, as NV12: rows of exactly `width` bytes.
static void nv12_card_copy(const uint8_t *from, int stride, int width, int height, uint8_t *to) {
    if (stride == width)
        nv12_card_pass(from, (size_t)width * height * 3 / 2, to);
    else
        for (int y = 0; y < height * 3 / 2; ++y)
            nv12_card_pass(from + (ptrdiff_t)y * stride, width, to + (size_t)y * width);
    _mm_sfence(); // All of it is there before anyone hears of it.
}
