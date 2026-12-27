// SPDX-License-Identifier: GPL-2.0-or-later
// Local to one interactive JP playback. Never serialized or populated from a replay file.
#include "replay-cache.h"
#include "code.h"
#include "mods.h"
#include "snapshot.h"
#include <d3d9.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// A room owns managed textures in JP's table (519ff0), and managed mesh buffers
// in the arena. Keep a COM reference for the cache, separate from the one the
// game releases when it leaves. A jump transfers the game's references too.
enum { TEXTURES = 3000, BUFFERS = 4096 };
typedef struct {
    IUnknown **slot;
    IUnknown *object;
    unsigned size;
} Buffer;
static Buffer active[BUFFERS];
static unsigned active_count;
static BOOL disabled;

static void created(IUnknown **slot, unsigned bytes) {
    if (!*slot)
        return;
    if (active_count == BUFFERS) {
        disabled = TRUE;
        replay_cache_clear();
        return;
    }
    active[active_count++] = (Buffer){slot, *slot, bytes};
}

static void texture(const BYTE *data, unsigned size, IUnknown **out) {
    ((void (*)(const BYTE *, unsigned, IUnknown **))0x527950)(data, size, out);
    created(out, size);
}

static void vertices(unsigned bytes, DWORD usage, DWORD format, DWORD pool, IUnknown **out) {
    ((void (*)(unsigned, DWORD, DWORD, DWORD, IUnknown **))0x5260e0)(bytes, usage, format, pool, out);
    created(out, bytes);
}

static void indices(unsigned bytes, DWORD usage, DWORD format, DWORD pool, IUnknown **out, void *shared) {
    ((void (*)(unsigned, DWORD, DWORD, DWORD, IUnknown **, void *))0x525ed0)(
        bytes, usage, format, pool, out, shared);
    created(out, bytes);
}

static void release_buffer(IUnknown **slot) {
    for (unsigned i = 0; *slot && i < active_count; ++i)
        if (active[i].object == *slot) {
            active[i] = active[--active_count];
            ((void (*)(IUnknown **))0x527a30)(slot);
            return;
        }
    if (*slot) {
        // No matching creation. We cannot account for all the room's references.
        disabled = TRUE;
        replay_cache_clear();
    }
    ((void (*)(IUnknown **))0x527a30)(slot);
}

BOOL replay_cache_install(void) {
    static const DWORD frees[] = {0x4e7f4e, 0x4e7f5a, 0x4e7f7a, 0x51b590, 0x51b5ba, 0x51b5d4};
    for (unsigned i = 0; i < ARRAYSIZE(frees); ++i)
        if (!redirect((BYTE *)frees[i], 0x527a30, release_buffer))
            return FALSE;
    return redirect((BYTE *)0x53bf14, 0x527950, texture) &&
           redirect((BYTE *)0x53bf64, 0x527950, texture) &&
           redirect((BYTE *)0x53c89d, 0x527950, texture) &&
           redirect((BYTE *)0x53c8e5, 0x527950, texture) &&
           redirect((BYTE *)0x53b93e, 0x5260e0, vertices) &&
           redirect((BYTE *)0x53c55d, 0x5260e0, vertices) &&
           redirect((BYTE *)0x53c1a1, 0x525ed0, indices) &&
           redirect((BYTE *)0x53c948, 0x525ed0, indices) &&
           redirect((BYTE *)0x4e8889, 0x527950, texture) &&
           redirect((BYTE *)0x4e88d5, 0x527950, texture) &&
           redirect((BYTE *)0x51b818, 0x527950, texture) &&
           redirect((BYTE *)0x51b861, 0x527950, texture) &&
           redirect((BYTE *)0x4e923a, 0x5260e0, vertices) &&
           redirect((BYTE *)0x51b9b0, 0x5260e0, vertices) &&
           redirect((BYTE *)0x4e92cc, 0x525ed0, indices) &&
           redirect((BYTE *)0x51ba69, 0x525ed0, indices);
}

typedef struct {
    unsigned refs, count, bytes;
    IUnknown *textures[TEXTURES * 2];
    Buffer buffers[];
} Assets;
static size_t asset_bytes;

static void references(const Assets *assets, BOOL add) {
    for (unsigned i = 0; i < ARRAYSIZE(assets->textures) + assets->count; ++i) {
        IUnknown *obj = i < ARRAYSIZE(assets->textures) ? assets->textures[i]
                            : assets->buffers[i - ARRAYSIZE(assets->textures)].object;
        if (!obj)
            continue;
        if (add)
            obj->lpVtbl->AddRef(obj);
        else
            obj->lpVtbl->Release(obj);
    }
}

static Assets *retain(Assets *previous) {
    IUnknown *textures[TEXTURES * 2];
    for (unsigned i = 0; i < TEXTURES; ++i) {
        IUnknown **slot = (IUnknown **)(0x32ee1a0 + 48 * i);
        if (slot[4]) // A texture with a separate NuMemAlloc backing store.
            return NULL;
        textures[i * 2] = slot[8];
        textures[i * 2 + 1] = slot[9];
    }
    for (unsigned i = 0; i < active_count; ++i)
        if (*active[i].slot != active[i].object)
            return NULL;
    size_t bytes = active_count * sizeof(Buffer);
    if (previous && previous->count == active_count && !memcmp(previous->buffers, active, bytes) &&
        !memcmp(previous->textures, textures, sizeof(textures))) {
        ++previous->refs;
        return previous;
    }
    Assets *a = malloc(sizeof(*a) + bytes);
    if (!a)
        return NULL;
    a->refs = 1;
    a->count = active_count;
    memcpy(a->textures, textures, sizeof(textures));
    memcpy(a->buffers, active, bytes);
    // Charge each set in full even where two rooms share textures. Include mipmaps.
    a->bytes = sizeof(*a) + bytes;
    for (unsigned i = 0; i < active_count; ++i)
        a->bytes += active[i].size;
    for (unsigned i = 0; i < ARRAYSIZE(textures); ++i) {
        IDirect3DTexture9 *t = (IDirect3DTexture9 *)textures[i];
        D3DSURFACE_DESC desc;
        if (t && SUCCEEDED(t->lpVtbl->GetLevelDesc(t, 0, &desc)))
            a->bytes += desc.Width * desc.Height * 6;
    }
    references(a, TRUE);
    asset_bytes += a->bytes;
    return a;
}

static void drop(Assets *a) {
    if (a && !--a->refs) {
        references(a, FALSE);
        asset_bytes -= a->bytes;
        free(a);
    }
}

// In addition to snapshot.c's simulation ranges keep the room's material lists,
// texture animation and loader globals. Leave the device, window, CRT, stream
// thread, DirectSound manager and physical inputs where they are.
typedef struct {
    BYTE *ptr;
    unsigned size;
} Range;
#define RANGE(a,b) {(BYTE *)(a), (b)-(a)}
static const Range extra[] = {
    RANGE(0x77c000, 0x77c2a8), RANGE(0x2c006c0, 0x2c1b588),
    RANGE(0x2ee1838, 0x2f519e8), RANGE(0x2f53d00, 0x2fcbb00),
    RANGE(0x3015070, 0x3017560), RANGE(0x3312700, 0x331f830),
};

enum { PAGE = 4096, RAM = 384 << 20, GRAPHICS = 512 << 20 };
typedef struct {
    unsigned refs;
    BYTE data[PAGE];
} Page;
typedef struct Image {
    struct Image *older;
    unsigned frame, count, bytes;
    int flag;
    Assets *assets;
    Page *pages[];
} Image;
static Image *newest;
static size_t used;
static BOOL rescan;

// Terrain blocks are not in the arena. Never write through a past layout.
static Range *layout;
static unsigned blocks, count;

static BOOL same_layout(void) {
    if (!layout || blocks != snapshot_pages())
        return FALSE;
    for (unsigned i = snapshot_arena_pages(); i < blocks; ++i) {
        unsigned n;
        if (snapshot_place(i, &n) != layout[i].ptr || n != layout[i].size)
            return FALSE;
    }
    return TRUE;
}

static BOOL make_layout(void) {
    unsigned local;
    BYTE *own = mods_local(&local);
    blocks = count = snapshot_pages();
    for (unsigned i = 0; i < ARRAYSIZE(extra); ++i)
        count += (extra[i].size + PAGE - 1) / PAGE;
    count += (local + PAGE - 1) / PAGE;
    layout = malloc(count * sizeof(*layout));
    if (!layout)
        return FALSE;
    for (unsigned i = 0; i < blocks; ++i)
        layout[i].ptr = snapshot_place(i, &layout[i].size);
    unsigned k = blocks;
    for (unsigned i = 0; i <= ARRAYSIZE(extra); ++i) {
        Range r = i == ARRAYSIZE(extra) ? (Range){own, local} : extra[i];
        for (unsigned j = 0; j < r.size; j += PAGE)
            layout[k++] = (Range){r.ptr + j, min(PAGE, r.size - j)};
    }
    return TRUE;
}

static void discard(Image *s) {
    drop(s->assets);
    for (unsigned i = 0; i < s->count; ++i)
        if (s->pages[i] && !--s->pages[i]->refs) {
            free(s->pages[i]);
            used -= sizeof(Page);
        }
    used -= s->bytes;
    free(s);
}

void replay_cache_clear(void) {
    while (newest) {
        Image *s = newest;
        newest = s->older;
        discard(s);
    }
    free(layout);
    layout = NULL;
}

unsigned replay_cache_nearest(unsigned target) {
    unsigned best = 0;
    for (Image *s = newest; s; s = s->older)
        if (s->frame <= target && s->frame > best)
            best = s->frame;
    return best;
}

unsigned replay_cache_last(void) { return replay_cache_nearest(UINT_MAX); }
void replay_cache_undo(void) { rescan = TRUE; }

void replay_cache_save(unsigned frame, int flag) {
    if (disabled || replay_cache_nearest(frame) == frame)
        return;
    if (layout && !same_layout())
        replay_cache_clear();
    if (!layout && !make_layout())
        return;
    BYTE *changes = snapshot_changes();
    if (!changes)
        return;
    size_t bytes = sizeof(Image) + count * sizeof(Page *);
    Image *s = calloc(1, bytes);
    if (!s)
        return;
    used += bytes;
    s->bytes = bytes;
    s->frame = frame;
    s->flag = flag;
    s->assets = retain(newest ? newest->assets : NULL);
    if (!s->assets) {
        discard(s);
        return;
    }
    unsigned arena = snapshot_arena_pages();
    static const BYTE zero[PAGE];
    for (unsigned i = 0; i < count; ++i) {
        Page *p = newest ? newest->pages[i] : NULL;
        Range r = layout[i];
        if (i >= arena || !newest || rescan || changes[i] == 1) {
            if (!memcmp(r.ptr, p ? p->data : zero, r.size)) {
                // Reuse the previous page.
            } else if (p && !memcmp(r.ptr, zero, r.size)) {
                p = NULL;
            } else {
                p = malloc(sizeof(*p));
                if (!p) {
                    discard(s);
                    return;
                }
                used += sizeof(*p);
                p->refs = 0;
                memcpy(p->data, r.ptr, r.size);
            }
        }
        if (p)
            ++p->refs;
        s->pages[s->count++] = p;
    }
    for (unsigned i = 0; i < arena; ++i)
        if (changes[i])
            changes[i] = 2;
    rescan = FALSE;
    s->older = newest;
    newest = s;
    while (newest && (used > RAM || asset_bytes > GRAPHICS)) {
        Image **oldest = &newest;
        while ((*oldest)->older)
            oldest = &(*oldest)->older;
        discard(*oldest);
        *oldest = NULL;
    }
}

BOOL replay_cache_load(unsigned frame, int *flag) {
    Image *s = newest;
    while (s && s->frame != frame)
        s = s->older;
    if (!s || !same_layout())
        return FALSE;
    Assets *live = retain(newest->assets);
    if (!live)
        return FALSE;
    references(s->assets, TRUE);
    references(live, FALSE);
    drop(live);
    active_count = s->assets->count;
    memcpy(active, s->assets->buffers, active_count * sizeof(Buffer));
    static const BYTE zero[PAGE];
    for (unsigned i = 0; i < count; ++i) {
        Range r = layout[i];
        const BYTE *data = s->pages[i] ? s->pages[i]->data : zero;
        if (memcmp(r.ptr, data, r.size))
            memcpy(r.ptr, data, r.size);
    }
    *flag = s->flag;
    rescan = TRUE;
    fprintf(stderr, "Podrace PC: restored frame %u (cache %u MiB, graphics estimate %u MiB)\n",
            frame, (unsigned)(used >> 20), (unsigned)(asset_bytes >> 20));
    return TRUE;
}
