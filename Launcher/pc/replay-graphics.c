// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-graphics.h"
#include "code.h"
#include "present.h"
#include "replay-pack.h"
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { PAGE = 4096, PROXIES = 8192, WORKSPACE = 0x1d000 };
enum { TEXTURE, VERTICES, INDICES, KINDS };
enum { BUSY_LOCKS = 64 }; // Refilled this often, a buffer only lasts a frame and isn't worth keeping.

typedef struct Proxy {
    void **methods;
    unsigned refs, asset;
    BYTE kind, pool, levels, locks;
    union {
        struct {
            WORD width, height;
        };
        unsigned bytes;
    };
    DWORD usage, format, vertex;
} Proxy;
_Static_assert(sizeof(Proxy) == 32, "Proxies keep their addresses");

// All of this is part of the game's state, except the methods and the collision workspaces' padding.
typedef struct {
    unsigned next_asset, top;
    DWORD used[PROXIES / 32];
    BYTE pad[PAGE - 8 - PROXIES / 8];
    Proxy proxies[PROXIES];
    BYTE workspace[WORKSPACE];
} Region;
typedef struct {
    Region saved;
    void *methods[KINDS][32];
    Proxy renderer[8];
} Fixed;

static Fixed *fixed;
#define R (&fixed->saved)

// The real objects, which stay in this process.
typedef struct {
    IUnknown *object; // Made or written by the game here. Those from kept contents are in `shared`.
    unsigned bytes, stamp, moved, from; // from: one past its place in `shared`.
    BYTE own, kept, video;
} Asset;
static Asset *assets;
static unsigned asset_room;
static IDirect3DDevice9Vtbl real;
static IDirect3DDevice9 *device;
static GraphicsFind source;
static unsigned missing, stamp;
static BOOL resetting;
static unsigned started_with; // The assets before the first moment.
static unsigned parked[256], parked_count;

// Objects made from what was kept, once for all that hold the same.
typedef struct {
    uint64_t key;
    IUnknown *object;
    unsigned bytes, stamp;
} Shared;
static Shared *shared;
static unsigned shared_count, shared_room;
static uint64_t shared_bytes;
enum { SHARED_LIMIT = 384 << 20 };

static BOOL from_game(const void *caller) { return (DWORD)caller >= 0x401000 && (DWORD)caller < 0x74f000; }
// D3DX's effects also hold what was last set on them, in memory of their own that isn't part of any state.
// The game keeps its own hold on what it draws with, so theirs isn't needed.
static BOOL counted(const void *caller) {
    return from_game(caller) && ((DWORD)caller < 0x560000 || (DWORD)caller >= 0x5b0000);
}

// The renderer also makes a few buffers as it first draws with them, and keeps those in globals that no
// moment includes. They last as long as this process, each with a stand-in at a place for that global.
static const DWORD renderer_slots[] = {0x2c006a4, 0x2f519f4, 0x2fcdd8c, 0x300a4d4, 0x303aaf0, 0x303ab88, 0x3286120};
static IUnknown *renderer_objects[ARRAYSIZE(renderer_slots)];

static Proxy *proxy_of(const void *object) {
    DWORD at = (DWORD)object - (DWORD)(fixed ? R->proxies : 0), end = sizeof(R->proxies);
    if (fixed && (at < end || (DWORD)object - (DWORD)fixed->renderer < sizeof(fixed->renderer)))
        return (Proxy *)object;
    return NULL;
}

static IUnknown **renderer_object(const Proxy *p) {
    return p >= fixed->renderer ? &renderer_objects[p - fixed->renderer] : NULL;
}

static Asset *asset(unsigned id) {
    if (id >= asset_room) {
        unsigned room = asset_room ? asset_room : 4096;
        while (room <= id)
            room *= 2;
        Asset *grown = realloc(assets, room * sizeof(*assets));
        if (!grown)
            abort();
        memset(grown + asset_room, 0, (room - asset_room) * sizeof(*assets));
        assets = grown;
        asset_room = room;
    }
    return &assets[id];
}

static void drop_object(Asset *a) {
    if (a->object)
        a->object->lpVtbl->Release(a->object);
    a->object = NULL;
    a->own = a->video = FALSE;
}

static IUnknown *blank(const Proxy *p) {
    IUnknown *object = NULL;
    void **out = (void **)&object;
    if (p->kind == TEXTURE)
        real.CreateTexture(device, p->width, p->height, p->levels, p->usage, p->format, p->pool, (void *)out, NULL);
    else if (p->kind == VERTICES)
        real.CreateVertexBuffer(device, p->bytes, p->usage, p->vertex, p->pool, (void *)out, NULL);
    else
        real.CreateIndexBuffer(device, p->bytes, p->usage, p->format, p->pool, (void *)out, NULL);
    if (!object)
        fprintf(stderr, "Podrace PC: replay graphics: %p can't be made (asset %u kind %u, %u, usage %#lx format %#lx pool %u refs %u)\n",
                p, p->asset, p->kind, p->bytes, p->usage, p->format, p->pool, p->refs);
    return object;
}

// Whether its contents outlast the frame, and can be read back.
static BOOL lasting(const Proxy *p) {
    return p->pool != D3DPOOL_DEFAULT && !(p->usage & (D3DUSAGE_DYNAMIC | D3DUSAGE_RENDERTARGET)) &&
           p->locks != BUSY_LOCKS;
}

static unsigned pixel_bits(DWORD format) {
    switch (format) {
    case D3DFMT_A8R8G8B8: case D3DFMT_X8R8G8B8: case D3DFMT_A8B8G8R8: case D3DFMT_X8B8G8R8: case D3DFMT_G16R16:
    case D3DFMT_Q8W8V8U8: case D3DFMT_V16U16: case D3DFMT_R32F: case D3DFMT_G16R16F: case D3DFMT_A2B10G10R10:
    case D3DFMT_A2R10G10B10: case D3DFMT_X8L8V8U8:
        return 32;
    case D3DFMT_R5G6B5: case D3DFMT_X1R5G5B5: case D3DFMT_A1R5G5B5: case D3DFMT_A4R4G4B4: case D3DFMT_X4R4G4B4:
    case D3DFMT_A8L8: case D3DFMT_L16: case D3DFMT_V8U8: case D3DFMT_L6V5U5: case D3DFMT_R16F:
        return 16;
    case D3DFMT_R8G8B8:
        return 24;
    case D3DFMT_A8: case D3DFMT_L8: case D3DFMT_A4L4:
        return 8;
    case D3DFMT_A16B16G16R16: case D3DFMT_A16B16G16R16F: case D3DFMT_G32R32F:
        return 64;
    default:
        return 0;
    }
}

static BOOL level_size(DWORD format, UINT width, UINT height, unsigned *row, unsigned *rows) {
    unsigned bits = pixel_bits(format);
    unsigned block = format == D3DFMT_DXT1 ? 8
                     : format == D3DFMT_DXT2 || format == D3DFMT_DXT3 || format == D3DFMT_DXT4 || format == D3DFMT_DXT5
                         ? 16
                         : 0;
    *row = block ? (width + 3) / 4 * block : (width * bits + 7) / 8;
    *rows = block ? (height + 3) / 4 : height;
    return bits || block;
}

// Between an object and one block of its contents without gaps. Reading makes the block, which lasts until
// the next call.
static BOOL copy_contents(const Proxy *p, IUnknown *object, GraphicsContent *c, BOOL write) {
    static BYTE *block;
    static unsigned room;
    unsigned size = 0, levels = 0, row, rows;
    IDirect3DTexture9 *texture = (void *)object;
    IDirect3DVertexBuffer9 *buffer = (void *)object; // An index buffer's methods are the same.
    if (p->kind == TEXTURE) {
        levels = texture->lpVtbl->GetLevelCount(texture);
        for (unsigned i = 0; i < levels; ++i) {
            if (!level_size(p->format, max(p->width >> i, 1), max(p->height >> i, 1), &row, &rows))
                return FALSE;
            size += row * rows;
        }
    } else {
        size = p->bytes;
    }
    if (write && c->size != size)
        return FALSE;
    if (!write && size > room) {
        free(block);
        if (!(block = malloc(room = size + size / 4)))
            return room = 0;
    }
    BYTE *at = write ? (BYTE *)c->data : block;
    if (p->kind == TEXTURE) {
        for (unsigned i = 0; i < levels; ++i) {
            D3DLOCKED_RECT rect;
            level_size(p->format, max(p->width >> i, 1), max(p->height >> i, 1), &row, &rows);
            if (FAILED(texture->lpVtbl->LockRect(texture, i, &rect, NULL, write ? 0 : D3DLOCK_READONLY)))
                return FALSE;
            for (unsigned y = 0; y < rows; ++y, at += row)
                memcpy(write ? (BYTE *)rect.pBits + y * rect.Pitch : at,
                       write ? at : (BYTE *)rect.pBits + y * rect.Pitch, row);
            texture->lpVtbl->UnlockRect(texture, i);
        }
    } else {
        void *data;
        if (FAILED(buffer->lpVtbl->Lock(buffer, 0, 0, &data, write ? 0 : D3DLOCK_READONLY)))
            return FALSE;
        memcpy(write ? data : at, write ? at : data, size);
        buffer->lpVtbl->Unlock(buffer);
    }
    if (!write) {
        const DWORD about[] = {p->kind | p->pool << 8 | p->levels << 16, p->bytes, p->usage, p->format, p->vertex};
        PackHash hash = pack_hash(block, size), more = pack_hash(about, sizeof(about));
        *c = (GraphicsContent){block, size, pack_mix(hash.low ^ pack_mix(more.low)) | 1};
    }
    return TRUE;
}

static unsigned shared_place(uint64_t key) {
    unsigned i = (unsigned)key & (shared_room - 1);
    while (shared[i].key && shared[i].key != key)
        i = (i + 1) & (shared_room - 1);
    return i;
}

static IUnknown *from_kept(const Proxy *p, Asset *a) {
    if (a->from) {
        shared[a->from - 1].stamp = stamp;
        if (shared[a->from - 1].object)
            return shared[a->from - 1].object;
    }
    GraphicsContent c = {0};
    if (!source || !source(p->asset, &c, FALSE))
        return NULL;
    if (shared_count * 2 >= shared_room) {
        Shared *old = shared;
        unsigned count = shared_room;
        Shared *grown = calloc(count ? count * 2 : 8192, sizeof(*grown));
        if (!grown)
            return NULL;
        shared = grown;
        shared_room = count ? count * 2 : 8192;
        for (unsigned i = 0; i < count; ++i)
            if (old[i].key)
                shared[shared_place(old[i].key)] = old[i];
        free(old);
        for (unsigned i = 0; i < asset_room; ++i)
            assets[i].from = 0;
    }
    unsigned at = shared_place(c.key);
    Shared *s = &shared[at];
    if (!s->object) {
        IUnknown *object;
        if (!source(p->asset, &c, TRUE) || !(object = blank(p)))
            return NULL;
        if (!copy_contents(p, object, &c, TRUE)) {
            object->lpVtbl->Release(object);
            return NULL;
        }
        shared_count += !s->key;
        *s = (Shared){.key = c.key, .object = object, .bytes = c.size};
        shared_bytes += c.size;
    }
    s->stamp = stamp;
    a->from = at + 1;
    return s->object;
}

// Over the limit, what was shown longest ago goes. It comes back from what is kept.
static void trim(void) {
    for (unsigned i = 0; i < asset_room; ++i) {
        Asset *a = &assets[i];
        if (a->object && a->own && !a->video && a->stamp != stamp && source &&
            source(i, &(GraphicsContent){0}, FALSE))
            drop_object(a);
    }
    while (shared_bytes > SHARED_LIMIT) {
        Shared *oldest = NULL;
        for (unsigned i = 0; i < shared_room; ++i)
            if (shared[i].object && shared[i].stamp + 1 < stamp && (!oldest || shared[i].stamp < oldest->stamp))
                oldest = &shared[i];
        if (!oldest)
            break;
        // A whole visit's worth at once, as finding each one takes a while.
        unsigned gone = oldest->stamp;
        for (unsigned i = 0; i < shared_room; ++i)
            if (shared[i].object && shared[i].stamp == gone) {
                shared[i].object->lpVtbl->Release(shared[i].object);
                shared[i].object = NULL;
                shared_bytes -= shared[i].bytes;
            }
    }
}

static IUnknown *real_of(Proxy *p) {
    if (renderer_object(p))
        return *renderer_object(p);
    Asset *a = asset(p->asset);
    if (a->object)
        return a->object;
    IUnknown *object = lasting(p) ? from_kept(p, a) : NULL;
    if (object)
        return object;
    for (unsigned next = a->moved, i = 0; next && i < BUSY_LOCKS; next = assets[next].moved, ++i)
        if (asset(next)->object)
            return assets[next].object;
    if (lasting(p) && !missing++)
        fprintf(stderr, "Podrace PC: replay graphics %u aren't kept\n", p->asset);
    a = asset(p->asset);
    a->own = TRUE;
    a->video = p->pool == D3DPOOL_DEFAULT;
    return a->object = blank(p);
}

static IUnknown *unwrap(void *object) {
    Proxy *p = proxy_of(object);
    return !p ? object : p->refs ? real_of(p) : NULL;
}

static void free_proxy(unsigned at) {
    // D3DX's effects may still let go of it later.
    R->proxies[at] = (Proxy){.methods = fixed->methods[TEXTURE]};
    R->used[at / 32] &= ~(1u << at % 32);
}

static HRESULT adopt(HRESULT result, void **out, Proxy like, const void *caller) {
    if (FAILED(result) || !fixed || !from_game(caller))
        return result;
    for (unsigned i = 0; like.kind != TEXTURE && i < ARRAYSIZE(renderer_slots); ++i)
        if ((DWORD)out == renderer_slots[i]) {
            like.methods = fixed->methods[like.kind];
            like.refs = 1;
            fixed->renderer[i] = like;
            renderer_objects[i] = *out;
            *out = &fixed->renderer[i];
            present_forget_state();
            return result;
        }
    for (unsigned i = 0; resetting && i < parked_count; ++i) {
        Proxy *p = &R->proxies[parked[i]];
        if (p->refs || p->kind != like.kind || p->pool != like.pool || p->usage != like.usage ||
            p->format != like.format)
            continue;
        like.methods = p->methods;
        like.asset = p->asset;
        like.refs = 1;
        *p = like;
        drop_object(asset(p->asset));
        *asset(p->asset) = (Asset){.object = *out, .own = TRUE, .video = like.pool == D3DPOOL_DEFAULT};
        *out = p;
        present_forget_state();
        return result;
    }
    unsigned at = 0;
    while (at < PROXIES / 32 && R->used[at] == ~0u)
        ++at;
    if (at == PROXIES / 32) {
        fprintf(stderr, "Podrace PC: too many replay graphics\n");
        return result;
    }
    at = at * 32 + __builtin_ctz(~R->used[at]);
    R->used[at / 32] |= 1u << at % 32;
    R->top = max(R->top, at + 1);
    like.methods = fixed->methods[like.kind];
    like.refs = 1;
    like.asset = R->next_asset++;
    drop_object(asset(like.asset));
    *asset(like.asset) = (Asset){.object = *out, .own = TRUE, .video = like.pool == D3DPOOL_DEFAULT, .stamp = stamp};
    R->proxies[at] = like;
    *out = &R->proxies[at];
    present_forget_state();
    return result;
}

static HRESULT WINAPI create_texture(IDirect3DDevice9 *d, UINT width, UINT height, UINT levels, DWORD usage,
                                     D3DFORMAT format, D3DPOOL pool, IDirect3DTexture9 **out, HANDLE *shared) {
    HRESULT result = real.CreateTexture(d, width, height, levels, usage, format, pool, out, shared);
    return adopt(result, (void **)out,
                 (Proxy){.kind = TEXTURE, .pool = pool, .levels = levels, .width = width, .height = height,
                         .usage = usage, .format = format},
                 __builtin_return_address(0));
}

static HRESULT WINAPI create_vertices(IDirect3DDevice9 *d, UINT bytes, DWORD usage, DWORD fvf, D3DPOOL pool,
                                      IDirect3DVertexBuffer9 **out, HANDLE *shared) {
    HRESULT result = real.CreateVertexBuffer(d, bytes, usage, fvf, pool, out, shared);
    return adopt(result, (void **)out,
                 (Proxy){.kind = VERTICES, .pool = pool, .bytes = bytes, .usage = usage, .vertex = fvf},
                 __builtin_return_address(0));
}

static HRESULT WINAPI create_indices(IDirect3DDevice9 *d, UINT bytes, DWORD usage, D3DFORMAT format, D3DPOOL pool,
                                     IDirect3DIndexBuffer9 **out, HANDLE *shared) {
    HRESULT result = real.CreateIndexBuffer(d, bytes, usage, format, pool, out, shared);
    return adopt(result, (void **)out,
                 (Proxy){.kind = INDICES, .pool = pool, .bytes = bytes, .usage = usage, .format = format},
                 __builtin_return_address(0));
}

static HRESULT WINAPI set_texture_real(IDirect3DDevice9 *d, DWORD stage, IDirect3DBaseTexture9 *texture) {
    return real.SetTexture(d, stage, (void *)unwrap(texture));
}

static HRESULT WINAPI set_stream_real(IDirect3DDevice9 *d, UINT stream, IDirect3DVertexBuffer9 *buffer, UINT offset,
                                      UINT stride) {
    return real.SetStreamSource(d, stream, (void *)unwrap(buffer), offset, stride);
}

static HRESULT WINAPI set_indices_real(IDirect3DDevice9 *d, IDirect3DIndexBuffer9 *indices) {
    return real.SetIndices(d, (void *)unwrap(indices));
}

static HRESULT WINAPI update_texture(IDirect3DDevice9 *d, IDirect3DBaseTexture9 *from, IDirect3DBaseTexture9 *to) {
    return real.UpdateTexture(d, (void *)unwrap(from), (void *)unwrap(to));
}

// --- The stand-ins' own methods -------------------------------------------------------------------

static ULONG WINAPI add_ref(Proxy *p) {
    // Only what the game itself holds is part of its state.
    return counted(__builtin_return_address(0)) ? ++p->refs : p->refs;
}

static ULONG WINAPI let_go(Proxy *p) {
    if (!counted(__builtin_return_address(0)) || !p->refs)
        return p->refs;
    if (--p->refs)
        return p->refs;
    if (renderer_object(p)) {
        IUnknown *object = *renderer_object(p);
        *renderer_object(p) = NULL;
        return object ? object->lpVtbl->Release(object) : 0;
    }
    unsigned at = p - R->proxies;
    if (p->pool == D3DPOOL_DEFAULT)
        drop_object(asset(p->asset));
    if (resetting && p->pool == D3DPOOL_DEFAULT && parked_count < ARRAYSIZE(parked))
        parked[parked_count++] = at;
    else
        free_proxy(at);
    return 0;
}

static HRESULT WINAPI query(Proxy *p, const GUID *id, void **out) {
    IUnknown *object = real_of(p);
    HRESULT result = object->lpVtbl->QueryInterface(object, id, out);
    if (SUCCEEDED(result) && *out == object) {
        object->lpVtbl->Release(object);
        *out = p;
        ++p->refs;
    }
    return result;
}

// Each write makes it another asset, so that what an earlier state shows stays as it was.
static IUnknown *writable(Proxy *p, DWORD flags) {
    IUnknown *object = real_of(p);
    if (renderer_object(p) || flags & D3DLOCK_READONLY || !lasting(p) || ++p->locks == BUSY_LOCKS)
        return object;
    unsigned old = p->asset, next = R->next_asset++;
    asset(next);
    if (assets[old].object != object) { // Others show the same one.
        GraphicsContent c = {0};
        IUnknown *copy = blank(p);
        if (copy && source && source(old, &c, TRUE))
            copy_contents(p, copy, &c, TRUE);
        object = copy;
    }
    assets[old].object = NULL;
    assets[old].own = FALSE;
    assets[old].moved = next;
    drop_object(&assets[next]);
    assets[next] = (Asset){.object = object, .own = TRUE, .stamp = stamp};
    p->asset = next;
    return object;
}

static HRESULT WINAPI lock_buffer(Proxy *p, UINT offset, UINT size, void **data, DWORD flags) {
    IDirect3DVertexBuffer9 *object = (void *)writable(p, flags); // An index buffer's methods are the same.
    return object->lpVtbl->Lock(object, offset, size, data, flags);
}

static HRESULT WINAPI lock_rect(Proxy *p, UINT level, D3DLOCKED_RECT *out, const RECT *rect, DWORD flags) {
    IDirect3DTexture9 *object = (void *)writable(p, flags);
    return object->lpVtbl->LockRect(object, level, out, rect, flags);
}

static IUnknown *__cdecl __attribute__((used)) forward_to(Proxy *p) { return real_of(p); }

// Passes method N on to the real object with the same arguments.
#define FORWARD(n)                                                                                             \
    static void __attribute__((naked)) forward_##n(void) {                                                     \
        __asm__("pushl 4(%esp)\n\tcall _forward_to\n\taddl $4, %esp\n\tmovl %eax, 4(%esp)\n\t"                 \
                "movl (%eax), %eax\n\tjmp *4*" #n "(%eax)");                                                   \
    }
FORWARD(3) FORWARD(4) FORWARD(5) FORWARD(6) FORWARD(7) FORWARD(8) FORWARD(9) FORWARD(10) FORWARD(11) FORWARD(12)
FORWARD(13) FORWARD(14) FORWARD(15) FORWARD(16) FORWARD(17) FORWARD(18) FORWARD(19) FORWARD(20) FORWARD(21)

static void fill_methods(void) {
    void *all[22] = {query,      add_ref,    let_go,     forward_3,  forward_4,  forward_5,  forward_6,  forward_7,
                     forward_8,  forward_9,  forward_10, forward_11, forward_12, forward_13, forward_14, forward_15,
                     forward_16, forward_17, forward_18, forward_19, forward_20, forward_21};
    for (unsigned kind = 0; kind < KINDS; ++kind) {
        memcpy(fixed->methods[kind], all, sizeof(all));
        fixed->methods[kind][kind == TEXTURE ? 19 : 11] = kind == TEXTURE ? (void *)lock_rect : (void *)lock_buffer;
    }
}

// --- The collision workspaces ---------------------------------------------------------------------

// JP allocates four of these as they are first needed and never frees them, and rooms point into them. Here
// they are at the same place each time, so a state from before or after that fits.
static const struct {
    int line; // In terrain.c, which tells them apart.
    unsigned size, at;
} workspaces[] = {{0x65f, 0xc800, 0}, {0x661, 0xc800, 0xd000}, {0x663, 0x2000, 0x1a000}, {0x665, 0x600, 0x1c000}};
_Static_assert(WORKSPACE == 0x1d000, "They fit");

static void *workspace(unsigned size, const char *file, int line) {
    for (unsigned i = 0; i < ARRAYSIZE(workspaces); ++i)
        if (workspaces[i].line == line && workspaces[i].size == size)
            return memset(R->workspace + workspaces[i].at, 0, size);
    return ((void *(*)(unsigned, const char *, int))0x528920)(size, file, line);
}

BYTE *replay_graphics_workspace(unsigned i, unsigned *size) {
    // The last is made last, all of them at once.
    if (!fixed || i >= ARRAYSIZE(workspaces) || !*(DWORD *)0x79b780)
        return NULL;
    *size = workspaces[i].size;
    return R->workspace + workspaces[i].at;
}

// --- What the rest of playback uses ---------------------------------------------------------------

BOOL replay_graphics_install(void) {
    // Next to where the arena goes. Elsewhere it still works, but nothing kept there fits another game.
    const DWORD type = MEM_COMMIT | MEM_RESERVE;
    fixed = VirtualAlloc((void *)0x28000000, sizeof(*fixed), type, PAGE_READWRITE);
    if (!fixed)
        fixed = VirtualAlloc(NULL, sizeof(*fixed), type, PAGE_READWRITE);
    if (!fixed)
        return FALSE;
    R->next_asset = 1;
    fill_methods();
    for (unsigned i = 0; i < PROXIES; ++i)
        free_proxy(i);
    static const DWORD sites[] = {0x49895b, 0x498980, 0x4989a5, 0x4989ca};
    for (unsigned i = 0; i < ARRAYSIZE(sites); ++i)
        if (!redirect((BYTE *)sites[i], 0x528920, workspace))
            return FALSE;
    return TRUE;
}

static void hook(void **slot, void *with, void **original) {
    DWORD old;
    if (*slot == with || !VirtualProtect(slot, sizeof(*slot), PAGE_READWRITE, &old))
        return;
    *original = *slot;
    *slot = with;
    VirtualProtect(slot, sizeof(*slot), old, &old);
}

void replay_graphics_device(IDirect3DDevice9 *d) {
    if (!fixed)
        return;
    device = d;
    IDirect3DDevice9Vtbl *v = d->lpVtbl;
#define HOOK(name, with) hook((void **)&v->name, with, (void **)&real.name)
    HOOK(CreateTexture, create_texture);
    HOOK(CreateVertexBuffer, create_vertices);
    HOOK(CreateIndexBuffer, create_indices);
    HOOK(SetTexture, set_texture_real);
    HOOK(SetStreamSource, set_stream_real);
    HOOK(SetIndices, set_indices_real);
    HOOK(UpdateTexture, update_texture);
#undef HOOK
}

BYTE *replay_graphics_memory(unsigned *size, unsigned *objects) {
    *size = fixed ? sizeof(*R) : 0;
    *objects = fixed ? offsetof(Region, workspace) : 0;
    return (BYTE *)fixed;
}

// A device reset takes what is in video memory away from the game, which makes the same things again. They
// keep their stand-ins, so nothing that was saved before changes.
void replay_graphics_reset(BOOL done) {
    resetting = !done;
    for (unsigned i = 0; done && i < parked_count; ++i)
        if (!R->proxies[parked[i]].refs)
            free_proxy(parked[i]);
    parked_count = 0;
}

void replay_graphics_source(GraphicsFind find) { source = find; }

void replay_graphics_started(void) { started_with = R->next_asset; }

// Another recording numbers its own. Only what the game made in video memory as it started is the same in each.
void replay_graphics_forget(void) {
    for (unsigned i = 0; i < asset_room; ++i)
        if (!assets[i].video || i >= started_with) {
            drop_object(&assets[i]);
            assets[i] = (Asset){0};
        }
}

void replay_graphics_restored(void) {
    ++stamp;
    for (unsigned i = 0; i < R->top; ++i)
        if (R->proxies[i].refs)
            asset(R->proxies[i].asset)->stamp = stamp;
    // What is in video memory can't stay past a reset, so only the game may hold any.
    for (unsigned i = 0; i < asset_room; ++i)
        if (assets[i].video && assets[i].stamp != stamp)
            drop_object(&assets[i]);
    trim();
    present_forget_state();
}

BOOL replay_graphics_keep(GraphicsKeep keep) {
    for (unsigned i = 0; i < R->top; ++i) {
        Proxy *p = &R->proxies[i];
        if (!p->refs || !lasting(p))
            continue;
        Asset *a = asset(p->asset);
        if (a->kept || !a->own || !a->object)
            continue;
        GraphicsContent content = {0};
        if (!copy_contents(p, a->object, &content, FALSE)) {
            fprintf(stderr, "Podrace PC: can't keep replay graphics of kind %u, format %#lx\n", p->kind, p->format);
            a->kept = TRUE;
            continue;
        }
        if (!keep(p->asset, &content))
            return FALSE;
        a->kept = TRUE;
        a->bytes = content.size;
    }
    return TRUE;
}
