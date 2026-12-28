// SPDX-License-Identifier: GPL-2.0-or-later
// Local to one interactive JP playback. Never serialized or populated from a replay file.
#include "replay-cache.h"
#include "replay-audio.h"
#include "code.h"
#include "mods.h"
#include "snapshot.h"
#include <d3d9.h>
#include <stdint.h>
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
    unsigned refs, count;
    IUnknown *textures[TEXTURES * 2];
    Buffer buffers[];
} Assets;
static uint64_t asset_bytes;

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

// Rooms share many of their textures, so each object counts once however many sets hold it.
typedef struct {
    IUnknown *object;
    unsigned sets, bytes;
} Held;
static Held *held;
static unsigned held_count, held_room;

static unsigned held_slot(const Held *table, unsigned room, IUnknown *object) {
    unsigned i = ((uintptr_t)object >> 4) * 2654435761u & (room - 1);
    while (table[i].object && table[i].object != object)
        i = (i + 1) & (room - 1);
    return i;
}

static BOOL held_grow(unsigned more) {
    unsigned room = held_room ? held_room : 1 << 14;
    while (room < (held_count + more) * 2)
        room *= 2;
    if (room == held_room)
        return TRUE;
    Held *table = calloc(room, sizeof(*table));
    if (!table)
        return FALSE;
    for (unsigned i = 0; i < held_room; ++i)
        if (held[i].object)
            table[held_slot(table, room, held[i].object)] = held[i];
    free(held);
    held = table;
    held_room = room;
    return TRUE;
}

static unsigned texture_bytes(IDirect3DTexture9 *t) {
    unsigned bytes = 0;
    D3DSURFACE_DESC d;
    for (unsigned level = 0; level < t->lpVtbl->GetLevelCount(t); ++level) {
        if (FAILED(t->lpVtbl->GetLevelDesc(t, level, &d)))
            break;
        unsigned blocks = ((d.Width + 3) / 4) * ((d.Height + 3) / 4);
        switch (d.Format) {
        case D3DFMT_DXT1:
            bytes += blocks * 8;
            break;
        case D3DFMT_DXT2:
        case D3DFMT_DXT3:
        case D3DFMT_DXT4:
        case D3DFMT_DXT5:
            bytes += blocks * 16;
            break;
        default:
            bytes += d.Width * d.Height * 4;
        }
    }
    return bytes;
}

static void hold(IUnknown *object, unsigned bytes, BOOL is_texture) {
    Held *h = &held[held_slot(held, held_room, object)];
    if (!h->object) {
        *h = (Held){object, 0, is_texture ? texture_bytes((IDirect3DTexture9 *)object) : bytes};
        asset_bytes += h->bytes;
        ++held_count;
    }
    ++h->sets;
}

static void let_go(IUnknown *object) {
    unsigned i = held_slot(held, held_room, object);
    if (--held[i].sets)
        return;
    asset_bytes -= held[i].bytes;
    --held_count;
    held[i].object = NULL;
    // Close the gap in the ones that were put after it.
    for (unsigned k = i; held[k = (k + 1) & (held_room - 1)].object;) {
        Held moved = held[k];
        held[k].object = NULL;
        held[held_slot(held, held_room, moved.object)] = moved;
    }
}

static BOOL count_assets(const Assets *a, BOOL add) {
    if (add && !held_grow(ARRAYSIZE(a->textures) + a->count))
        return FALSE;
    for (unsigned i = 0; i < ARRAYSIZE(a->textures) + a->count; ++i) {
        BOOL is_texture = i < ARRAYSIZE(a->textures);
        const Buffer *b = &a->buffers[is_texture ? 0 : i - ARRAYSIZE(a->textures)];
        IUnknown *object = is_texture ? a->textures[i] : b->object;
        if (object && add)
            hold(object, is_texture ? 0 : b->size, is_texture);
        else if (object)
            let_go(object);
    }
    return TRUE;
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
    unsigned first;
    uintptr_t base = (uintptr_t)snapshot_place(0, &first);
    for (unsigned i = 0; i < active_count; ++i)
        if ((uintptr_t)active[i].slot - base > snapshot_arena_pages() * first - sizeof(void *) ||
            *active[i].slot != active[i].object)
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
    if (!count_assets(a, TRUE)) {
        free(a);
        return NULL;
    }
    references(a, TRUE);
    return a;
}

static void drop(Assets *a) {
    if (a && !--a->refs) {
        count_assets(a, FALSE); // Before the last reference may go.
        references(a, FALSE);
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
    RANGE(0x3312700, 0x331f830),
};

enum { PAGE = 4096, RAM = 384 << 20, GRAPHICS = 512 << 20 };
typedef struct {
    unsigned refs;
    BYTE data[PAGE];
} Page;
typedef struct Image {
    unsigned frame, count, bytes;
    int flag;
    Assets *assets;
    ReplayAudio audio;
    Page *pages[];
} Image;
// In order of their frames. The newest is the last one made, which shares its pages with the next.
static Image **images, *newest;
static unsigned image_count, image_room;
static size_t used;
static BOOL rescan;

// JP allocates these four collision workspaces lazily at 49895b..4989ca.
// They start out absent on the title screen. Keep their allocation across a
// return to the title, and never write through a pointer from an old layout.
static BYTE **const terrain[] = {
    (BYTE **)0x79b920, (BYTE **)0x79b924, (BYTE **)0x79b8d8, (BYTE **)0x79b780,
};
static const unsigned sizes[] = {0xc800, 0xc800, 0x2000, 0x600};
static Range *layout;
static unsigned count, fixed;

static BOOL update_layout(void) {
    unsigned n = fixed;
    for (unsigned i = 0; i < ARRAYSIZE(terrain); ++i) {
        BYTE *ptr = *terrain[i];
        if (!ptr && !i && count == fixed)
            return TRUE;
        if (!ptr)
            return FALSE;
        for (unsigned j = 0; j < sizes[i]; j += PAGE, ++n) {
            if (n < count && layout[n].ptr != ptr + j)
                return FALSE;
            layout[n] = (Range){ptr + j, min(PAGE, sizes[i] - j)};
        }
    }
    count = n;
    return TRUE;
}

static BOOL make_layout(void) {
    unsigned local;
    BYTE *own = mods_local(&local);
    unsigned blocks = snapshot_fixed_pages();
    fixed = blocks + (local + PAGE - 1) / PAGE;
    for (unsigned i = 0; i < ARRAYSIZE(extra); ++i)
        fixed += (extra[i].size + PAGE - 1) / PAGE;
    count = fixed;
    unsigned capacity = fixed;
    for (unsigned i = 0; i < ARRAYSIZE(sizes); ++i)
        capacity += (sizes[i] + PAGE - 1) / PAGE;
    layout = malloc(capacity * sizeof(*layout));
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

// The first image after a frame.
static unsigned after(unsigned frame) {
    unsigned low = 0, high = image_count;
    while (low < high) {
        unsigned mid = (low + high) / 2;
        if (images[mid]->frame <= frame)
            low = mid + 1;
        else
            high = mid;
    }
    return low;
}

void replay_cache_clear(void) {
    while (image_count)
        discard(images[--image_count]);
    newest = NULL;
    free(layout);
    layout = NULL;
}

unsigned replay_cache_nearest(unsigned target) {
    unsigned i = after(target);
    return i ? images[i - 1]->frame : 0;
}

unsigned replay_cache_last(void) { return replay_cache_nearest(UINT_MAX); }
void replay_cache_undo(void) { rescan = TRUE; }

static void drop_images(unsigned from, unsigned to) {
    for (unsigned i = from; i < to; ++i)
        discard(images[i]);
    memmove(images + from, images + to, (image_count - to) * sizeof(*images));
    image_count -= to - from;
}

// How far playback would have to go to reach what these images cover, from the one before them.
static unsigned reach(unsigned from, unsigned to) {
    unsigned start = from ? images[from - 1]->frame : 0;
    return (to < image_count ? images[to]->frame : images[to - 1]->frame + 1) - start;
}

// Over the limit, the images that are missed least go: every other one of the closest together, or, for
// graphics, those of the room that is quickest to play again. So a long run keeps some of all its parts.
static BOOL evict(BOOL graphics) {
    // A room's first image also saves a load, and the first of all saves starting the game again. They take
    // about as long as this many steps.
    enum { LOAD = 6000, START = 30000 };
    unsigned from = 0, to = 0, least = UINT_MAX;
    for (unsigned i = 0, next; i < image_count; i = next) {
        BOOL last = FALSE;
        for (next = i; next < image_count && (next == i || graphics) && images[next]->assets == images[i]->assets; ++next)
            last |= images[next] == newest;
        if (last)
            continue;
        unsigned cost = reach(i, next);
        if (!graphics && (!i || images[i - 1]->assets != images[i]->assets))
            cost += LOAD;
        if (!i)
            cost += START;
        if (cost < least) {
            least = cost;
            from = i;
            to = next;
        }
    }
    drop_images(from, to);
    return to > from;
}

static BOOL low_memory(void) {
    // Leave address space for the next room, its renderer and the undo ring.
    MEMORYSTATUSEX status = {.dwLength = sizeof(status)};
    return GlobalMemoryStatusEx(&status) && status.ullAvailVirtual < (512u << 20);
}

void replay_cache_save(unsigned frame, int flag) {
    if (disabled || replay_cache_nearest(frame) == frame)
        return;
    if ((!layout && !make_layout()) || !update_layout())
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
    s->audio = replay_audio;
    s->assets = retain(newest ? newest->assets : NULL);
    if (!s->assets) {
        discard(s);
        return;
    }
    unsigned arena = snapshot_arena_pages();
    static const BYTE zero[PAGE];
    for (unsigned i = 0; i < count; ++i) {
        Page *p = newest && i < newest->count ? newest->pages[i] : NULL;
        Range r = layout[i];
        if ((i >= arena || !newest || rescan || changes[i] == 1) &&
            memcmp(r.ptr, p ? p->data : zero, r.size)) {
            if (p && !memcmp(r.ptr, zero, r.size)) {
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
    if (image_count == image_room) {
        unsigned room = image_room ? image_room * 2 : 256;
        Image **grown = realloc(images, room * sizeof(*images));
        if (!grown) {
            discard(s);
            return;
        }
        images = grown;
        image_room = room;
    }
    for (unsigned i = 0; i < arena; ++i)
        if (changes[i])
            changes[i] = 2;
    rescan = FALSE;
    unsigned at = after(frame);
    memmove(images + at + 1, images + at, (image_count++ - at) * sizeof(*images));
    images[at] = newest = s;
    for (BOOL graphics; (graphics = asset_bytes > GRAPHICS) || used > RAM || low_memory();)
        if (!evict(graphics) && !evict(!graphics))
            break;
}

BOOL replay_cache_load(unsigned frame, int *flag) {
    unsigned at = after(frame);
    Image *s = at && images[at - 1]->frame == frame ? images[at - 1] : NULL;
    if (!s || !update_layout())
        return FALSE;
    Assets *live = retain(newest->assets);
    if (!live)
        return FALSE;
    references(s->assets, TRUE);
    references(live, FALSE);
    drop(live);
    active_count = s->assets->count;
    memcpy(active, s->assets->buffers, active_count * sizeof(Buffer));
    BYTE *keep[ARRAYSIZE(terrain)];
    for (unsigned i = 0; i < ARRAYSIZE(terrain); ++i)
        keep[i] = *terrain[i];
    static const BYTE zero[PAGE];
    for (unsigned i = 0; i < count; ++i) {
        Range r = layout[i];
        const BYTE *data = i < s->count && s->pages[i] ? s->pages[i]->data : zero;
        if (memcmp(r.ptr, data, r.size))
            memcpy(r.ptr, data, r.size);
    }
    for (unsigned i = 0; i < ARRAYSIZE(terrain); ++i)
        *terrain[i] = keep[i];
    *flag = s->flag;
    replay_audio = s->audio;
    rescan = TRUE;
    fprintf(stderr, "Podrace PC: restored frame %u (%u states, %u MiB and %u MiB of graphics)\n", frame,
            image_count, (unsigned)(used >> 20), (unsigned)(asset_bytes >> 20));
    return TRUE;
}
