// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-cache.h"
#include "mods.h"
#include "pacing.h"
#include "replay-audio.h"
#include "replay-graphics.h"
#include "replay-pack.h"
#include "replay-saves.h"
#include "replay.h"
#include "snapshot.h"
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>

enum { PAGE = 4096, UNIT = 16, ZERO_PAGE = 1, FIRST = 4, LARGEST = 8 << 20 };

// --- What a moment consists of --------------------------------------------------------------------

typedef struct {
    BYTE *ptr;
    unsigned size;
} Range;
// In addition to snapshot.c's simulation ranges keep the room's material lists,
// texture animation and loader globals. Leave the device, window, CRT, stream
// thread, DirectSound manager and physical inputs where they are. In between, at 2ee21ac,
// are the targets to go back to after drawing to a texture, which are only of use while that lasts.
#define RANGE(a, b) {(BYTE *)(a), (b) - (a)}
static const Range extra[] = {
    RANGE(0x77c000, 0x77c2a8), RANGE(0x2c006c0, 0x2c1b588),
    RANGE(0x2ee1838, 0x2ee21ac), RANGE(0x2ee21bc, 0x2f519e8), RANGE(0x2f53d00, 0x2fcbb00),
    RANGE(0x3312700, 0x331f830),
};

// The arena's pages, then the game's globals up to `globals`, then what the mods and the graphics keep, and the
// save files.
static Range *layout;
static unsigned count, arena, globals;

static BOOL make_layout(void) {
    unsigned local, graphics, objects, saved;
    BYTE *own = mods_local(&local), *shown = replay_graphics_memory(&graphics, &objects), *saves = replay_saves(&saved);
    arena = snapshot_arena_pages();
    unsigned fixed = snapshot_fixed_pages(), room = fixed + (local + graphics + saved) / PAGE + 3;
    for (unsigned i = 0; i < ARRAYSIZE(extra); ++i)
        room += extra[i].size / PAGE + 1;
    if (!arena || !shown || !(layout = malloc(room * sizeof(*layout))))
        return FALSE;
    for (count = 0; count < fixed; ++count)
        layout[count].ptr = snapshot_place(count, &layout[count].size);
    const Range others[] = {{own, local}, {shown, graphics}, {saves, saved}};
    for (unsigned i = 0; i < ARRAYSIZE(extra) + ARRAYSIZE(others); ++i) {
        Range r = i < ARRAYSIZE(extra) ? extra[i] : others[i - ARRAYSIZE(extra)];
        if (i == ARRAYSIZE(extra))
            globals = count;
        for (unsigned j = 0; j < r.size; j += PAGE)
            layout[count++] = (Range){r.ptr + j, min(PAGE, r.size - j)};
    }
    return TRUE;
}

// --- The file -------------------------------------------------------------------------------------

// Places in it are in units of 16 bytes. It only ever grows, and `end` is written last.
typedef struct {
    char magic[8];
    uint32_t version, base, arena_at, graphics_at, pages, frames;
    volatile uint32_t end, complete;
    uint32_t reserved[6];
} Header;
_Static_assert(sizeof(Header) == FIRST * UNIT, "The first part follows the header");
static const char magic[] = "PODRSEEK";
enum { VERSION = 1, PART = 0x54524150 };
extern IMAGE_DOS_HEADER __ImageBase;

typedef struct {
    uint32_t base; // Another one that this is the difference from, or 0.
    WORD packed, size;
    uint64_t hash;
} Blob; // Then its data.
typedef struct {
    uint64_t key;
    uint32_t packed, size;
} Content; // Then its data.
typedef struct {
    uint32_t magic, units, state, reserved;
} Part; // Then everything new, and a State.
typedef struct {
    uint32_t frame, pages, assets;
    int32_t flag;
    ReplayAudio audio;
} State; // Then a Change for each page, and one for each asset.
typedef struct {
    uint32_t what, at;
} Change;

typedef struct {
    uint32_t state, blob;
} Version;
typedef struct {
    Version *list;
    uint32_t count, room;
} Versions;
typedef struct {
    uint32_t frame;
    int32_t flag;
    ReplayAudio audio;
} Moment;

// A run is one recording for each time the game was started, and each has a file of its own. This game
// started as the one at `home` did.
typedef struct {
    WCHAR *path;
    uint32_t total_frames;
    HANDLE file;
    const volatile Header *header;
    uint32_t end; // Up to where it has been read, or written.
    BOOL given_up;
    enum { WAITING, FITS, DIFFERS } fit;
    // Its index, which every reader builds.
    Versions *versions; // Of each page, by the state that brought it.
    Moment *moments;
    uint32_t *asset_at; // Where each asset's contents are.
    uint32_t *there;    // What it has in place of each of `owns`.
    unsigned moment_count, moment_room, asset_room, there_room;
} Store;
static Store *stores, *store, *home; // store: the one in use.
static unsigned store_count;
static BOOL writing, preparing, own_file;
static BOOL checking; // Only compares, never goes to a moment.

typedef struct {
    const BYTE *data;
    const Store *of;
    uint32_t first, size, used;
} View;
enum { VIEW = 16 << 20, VIEWS = 10 };
static View views[VIEWS];

static void close_views(void) {
    for (unsigned i = 0; i < VIEWS; ++i)
        if (views[i].data && views[i].of == store) {
            UnmapViewOfFile(views[i].data);
            views[i] = (View){0};
        }
}

static const void *map(uint32_t offset, uint32_t size) {
    HANDLE mapping = CreateFileMappingW(store->file, NULL, PAGE_READONLY, 0, 0, NULL);
    if (!mapping)
        return NULL;
    void *data = MapViewOfFile(mapping, FILE_MAP_READ, 0, offset, size);
    CloseHandle(mapping);
    return data;
}

// Part of the file, valid until a few more have been looked at. NULL if it isn't all there.
static const void *look(uint32_t at, uint32_t size) {
    static uint32_t clock;
    if (at < FIRST || at >= store->end || size > (uint64_t)(store->end - at) * UNIT || size > LARGEST)
        return NULL;
    // 2^28 units is 4 GiB, past which nothing is added.
    uint32_t byte = at * UNIT, first = byte / VIEW * VIEW, last = store->end * UNIT;
    View *oldest = views;
    for (unsigned i = 0; i < VIEWS; ++i) {
        View *v = &views[i];
        BOOL same = v->data && v->of == store && v->first == first;
        if (same && byte - first + size <= v->size) {
            v->used = ++clock;
            return v->data + (byte - first);
        }
        if (same)
            v->used = 0; // It has grown since.
        if (v->used < oldest->used)
            oldest = v;
    }
    if (oldest->data)
        UnmapViewOfFile(oldest->data);
    uint32_t length = min(last - first, VIEW + LARGEST);
    *oldest = (View){map(first, length), store, first, length, ++clock};
    if (!oldest->data) {
        *oldest = (View){0};
        return NULL;
    }
    return oldest->data + (byte - first);
}

static BOOL more(void *array, unsigned *room, unsigned need, size_t size) {
    if (need <= *room)
        return TRUE;
    unsigned next = *room ? *room : 4;
    while (next < need)
        next *= 2;
    void *grown = realloc(*(void **)array, next * size);
    if (!grown)
        return FALSE;
    memset((BYTE *)grown + *room * size, 0, (next - *room) * size);
    *(void **)array = grown;
    *room = next;
    return TRUE;
}

static uint32_t version_at(unsigned page, unsigned state) {
    const Versions *v = &store->versions[page];
    unsigned low = 0, high = v->count;
    while (low < high) {
        unsigned mid = (low + high) / 2;
        if (v->list[mid].state <= state)
            low = mid + 1;
        else
            high = mid;
    }
    return low ? v->list[low - 1].blob : ZERO_PAGE;
}

static uint32_t latest(unsigned page) {
    const Versions *v = &store->versions[page];
    return v->count ? v->list[v->count - 1].blob : ZERO_PAGE;
}

static BOOL add_state(const State *s, uint32_t size) {
    const Change *change = (const Change *)(s + 1);
    if (size < sizeof(*s) || s->pages > count || (size - sizeof(*s)) / sizeof(*change) < (uint64_t)s->pages + s->assets ||
        (store->moment_count && s->frame <= store->moments[store->moment_count - 1].frame) ||
        !more(&store->moments, &store->moment_room, store->moment_count + 1, sizeof(*store->moments)))
        return FALSE;
    for (unsigned i = 0; i < s->pages; ++i, ++change) {
        Versions *v = change->what < count ? &store->versions[change->what] : NULL;
        if (!v || !more(&v->list, &v->room, v->count + 1, sizeof(*v->list)))
            return FALSE;
        v->list[v->count++] = (Version){store->moment_count, change->at};
    }
    for (unsigned i = 0; i < s->assets; ++i, ++change) {
        if (change->what >= 1 << 24 || !more(&store->asset_at, &store->asset_room, change->what + 1, sizeof(*store->asset_at)))
            return FALSE;
        store->asset_at[change->what] = change->at;
    }
    store->moments[store->moment_count++] = (Moment){s->frame, s->flag, s->audio};
    return TRUE;
}

static BOOL find_asset(unsigned asset, GraphicsContent *out, BOOL data) {
    static BYTE *block;
    static unsigned room;
    if (asset >= store->asset_room || !store->asset_at[asset])
        return FALSE;
    const Content *c = look(store->asset_at[asset], sizeof(*c));
    if (!c)
        return FALSE;
    Content about = *c;
    *out = (GraphicsContent){NULL, about.size, about.key};
    if (!data)
        return TRUE;
    if (!more(&block, &room, about.size, 1) ||
        !(c = look(store->asset_at[asset], sizeof(*c) + about.packed)) ||
        !unpack((const BYTE *)(c + 1), about.packed, block, about.size))
        return FALSE;
    out->data = block;
    return TRUE;
}

// --- Pages ----------------------------------------------------------------------------------------

static const BYTE zero[PAGE];
static uint64_t zero_hash[PAGE / 4 + 1]; // Of that many words. Almost every page is whole.

static uint64_t hash_zero(unsigned size) {
    if (size % 4)
        return pack_hash(zero, size).low;
    if (!zero_hash[size / 4])
        zero_hash[size / 4] = pack_hash(zero, size).low;
    return zero_hash[size / 4];
}

static uint64_t blob_hash(uint32_t at, unsigned size) {
    const Blob *b = at == ZERO_PAGE ? NULL : look(at, sizeof(*b));
    return at == ZERO_PAGE ? hash_zero(size) : b ? b->hash : 0;
}

// The pages others are the difference from are few, and most of the work of unpacking.
static const BYTE *unpack_base(uint32_t at, unsigned size) {
    static struct {
        const Store *of;
        uint32_t at;
        BYTE data[PAGE];
    } *bases;
    enum { BASES = 4096 };
    if (!bases && !(bases = calloc(BASES, sizeof(*bases))))
        return NULL;
    unsigned slot = at * 2654435761u >> 20;
    if (bases[slot].at == at && bases[slot].of == store)
        return bases[slot].data;
    const Blob *b = look(at, sizeof(*b) + PAGE);
    if (!b && !(b = look(at, sizeof(*b))))
        return NULL;
    uint32_t packed = b->packed;
    if (b->base || b->size != size || !(b = look(at, sizeof(*b) + packed)))
        return NULL;
    bases[slot].at = 0;
    if (!unpack((const BYTE *)(b + 1), packed, bases[slot].data, size))
        return NULL;
    bases[slot].of = store;
    bases[slot].at = at;
    return bases[slot].data;
}

static BOOL unpack_page(uint32_t at, BYTE *out, unsigned size) {
    if (at == ZERO_PAGE) {
        memset(out, 0, size);
        return TRUE;
    }
    const Blob *b = look(at, sizeof(*b));
    if (!b || b->size != size)
        return FALSE;
    uint32_t base = b->base, packed = b->packed;
    if (!(b = look(at, sizeof(*b) + packed)) || !unpack((const BYTE *)(b + 1), packed, out, size))
        return FALSE;
    if (!base)
        return TRUE;
    const BYTE *from = unpack_base(base, size);
    if (from)
        pack_difference(out, out, from, size);
    return from != NULL;
}

// --- What only one process has --------------------------------------------------------------------

// A few of the globals hold addresses of the system's objects, which stay the same for as long as the game
// runs. The first moment of the file shows which: there everything else is the same in both games.
typedef struct {
    WORD page, word;
    uint32_t here;
} Own;
static Own *owns;
static unsigned own_count, own_room, *own_from; // own_from: the first of each page.
static BOOL owns_known;
static struct {
    unsigned frame;
    uint64_t *hashes;
    BYTE *globals; // As they were here.
} opening;

static BOOL note_opening(unsigned frame) {
    opening.hashes = malloc(count * sizeof(*opening.hashes));
    opening.globals = malloc((globals - arena) * PAGE);
    BYTE *changes = snapshot_changes();
    if (!opening.hashes || !opening.globals || !changes)
        return FALSE;
    for (unsigned i = 0; i < count; ++i)
        opening.hashes[i] = i < arena && !changes[i] ? hash_zero(PAGE) : pack_hash(layout[i].ptr, layout[i].size).low;
    for (unsigned i = arena; i < globals; ++i)
        memcpy(opening.globals + (i - arena) * PAGE, layout[i].ptr, layout[i].size);
    opening.frame = frame;
    replay_graphics_started();
    return TRUE;
}

// Compares this game's opening with the file's.
static BOOL compare_opening(void) {
    unsigned different = 0;
    own_count = 0;
    if (!own_from && !(own_from = calloc(count + 1, sizeof(*own_from))))
        return FALSE;
    for (unsigned i = 0; i < count; ++i) {
        own_from[i] = own_count;
        uint32_t blob = version_at(i, 0), there[PAGE / 4];
        if (blob_hash(blob, layout[i].size) == opening.hashes[i])
            continue;
        if (i < arena || i >= globals || !unpack_page(blob, (BYTE *)there, layout[i].size)) {
            if (!different++)
                fprintf(stderr, "Podrace PC: replay cache: %p isn't the same here\n", layout[i].ptr);
            continue;
        }
        const uint32_t *here = (const uint32_t *)(opening.globals + (i - arena) * PAGE);
        for (unsigned w = 0; w < layout[i].size / 4; ++w)
            if (here[w] != there[w] && more(&owns, &own_room, own_count + 1, sizeof(*owns)) &&
                more(&store->there, &store->there_room, own_count + 1, sizeof(*store->there))) {
                store->there[own_count] = there[w];
                owns[own_count++] = (Own){i, w, here[w]};
            }
    }
    own_from[count] = own_count;
    owns_known = !different;
    fprintf(stderr, "Podrace PC: replay cache: %s (%u pages differ, %u addresses are this game's)\n",
            different ? "made by a game unlike this one" : "fits this game", different, own_count);
    return !different;
}

// The other parts of the run were made by games like the one that made the first, so theirs are at the same
// places.
static BOOL learn_owns(void) {
    if (!more(&store->there, &store->there_room, own_count + 1, sizeof(*store->there)))
        return FALSE;
    for (unsigned i = 0; i < own_count; ++i) {
        uint32_t page[PAGE / 4];
        unsigned size = layout[owns[i].page].size;
        if (!unpack_page(version_at(owns[i].page, 0), (BYTE *)page, size))
            return FALSE;
        store->there[i] = page[owns[i].word];
    }
    return TRUE;
}

static void swap_own(unsigned page, BYTE *data, BOOL to_file) {
    for (unsigned i = own_from ? own_from[page] : 0; own_from && i < own_from[page + 1]; ++i) {
        uint32_t *word = (uint32_t *)data + owns[i].word;
        if (*word == (to_file ? owns[i].here : store->there[i]))
            *word = to_file ? store->there[i] : owns[i].here;
    }
}

static void settle(void);

void replay_cache_device_reset(BOOL done) {
    static BYTE *before;
    settle();
    if (!opening.frame || (!before && !(before = malloc((globals - arena) * PAGE))))
        return;
    for (unsigned i = arena; i < globals; ++i) {
        uint32_t *was = (uint32_t *)(before + (i - arena) * PAGE);
        if (!done) {
            memcpy(was, layout[i].ptr, layout[i].size);
            continue;
        }
        const uint32_t *is = (const uint32_t *)layout[i].ptr;
        uint32_t *first = (uint32_t *)(opening.globals + (i - arena) * PAGE);
        for (unsigned w = 0; w < layout[i].size / 4; ++w)
            if (is[w] != was[w] && first[w] == was[w])
                first[w] = is[w];
        opening.hashes[i] = pack_hash(first, layout[i].size).low;
    }
    if (!done || home->fit != FITS || own_file)
        return;
    Store *was = store;
    store = home;
    compare_opening();
    for (store = stores; store < stores + store_count; ++store)
        if (store != home && store->fit == FITS && !learn_owns())
            store->fit = DIFFERS;
    store = was;
}

// --- Writing --------------------------------------------------------------------------------------

static uint32_t *known; // The page of the file that each page of the game is, until it's written to.
static uint32_t *full;  // The last whole one of each page.
static BYTE *part;
static unsigned part_size, part_room;

typedef struct {
    uint64_t key;
    uint32_t at;
} Place;
typedef struct {
    Place *list;
    unsigned count, room;
} Places;
static Places blobs, contents;

static Place *place_of(Places *p, uint64_t key) {
    if ((p->count + 1) * 2 > p->room) {
        Places grown = {calloc(p->room ? p->room * 2 : 1 << 16, sizeof(Place)), p->count, p->room ? p->room * 2 : 1 << 16};
        if (!grown.list)
            return NULL;
        for (unsigned i = 0; i < p->room; ++i)
            if (p->list[i].at) {
                unsigned k = (unsigned)p->list[i].key & (grown.room - 1);
                while (grown.list[k].at)
                    k = (k + 1) & (grown.room - 1);
                grown.list[k] = p->list[i];
            }
        free(p->list);
        *p = grown;
    }
    unsigned k = (unsigned)key & (p->room - 1);
    while (p->list[k].at && p->list[k].key != key)
        k = (k + 1) & (p->room - 1);
    return &p->list[k];
}

static void remember(Places *p, uint64_t key, uint32_t at) {
    Place *place = place_of(p, key);
    if (place && !place->at) {
        *place = (Place){key, at};
        ++p->count;
    }
}

// Room at the end of the part, on a unit of its own.
static BYTE *extend(unsigned size, uint32_t *at) {
    unsigned from = (part_size + UNIT - 1) & ~(UNIT - 1u);
    if (!more(&part, &part_room, from + size, 1))
        return NULL;
    memset(part + part_size, 0, from - part_size);
    *at = store->end + from / UNIT;
    part_size = from + size;
    return part + from;
}

static uint32_t keep_page(unsigned page, const BYTE *data, unsigned size) {
    uint64_t hash = pack_hash(data, size).low;
    if (hash == hash_zero(size))
        return ZERO_PAGE;
    // A page of another size never has the same number.
    uint64_t key = hash + size;
    Place *place = place_of(&blobs, key);
    if (place && place->at)
        return place->at;
    BYTE whole[PAGE + 64], change[PAGE + 64], different[PAGE];
    uint32_t base = full[page], at;
    unsigned best = UINT_MAX;
    const BYTE *from = base ? unpack_base(base, size) : NULL;
    if (from) {
        pack_difference(different, data, from, size);
        best = pack(different, size, change);
    }
    if (best > PAGE / 4) {
        unsigned alone = pack(data, size, whole);
        if (alone <= best + best / 4) {
            best = alone;
            base = 0;
        }
    }
    Blob *b = (Blob *)extend(sizeof(*b) + best, &at);
    if (!b)
        return 0;
    *b = (Blob){base, best, size, hash};
    memcpy(b + 1, base ? change : whole, best);
    if (!base)
        full[page] = at;
    remember(&blobs, key, at);
    return at;
}

static Change *asset_changes;
static unsigned asset_change_count, asset_change_room;

// A moment, as copied from the game. Packing and writing it takes a tenth of a hidden game's time, so another
// thread does that while the game goes on.
typedef struct {
    unsigned asset;
    GraphicsContent content;
} Kept;
typedef struct {
    unsigned frame;
    int flag;
    ReplayAudio audio;
    unsigned page_count, page_room, data_size, data_room, asset_count, asset_room;
    unsigned *pages; // In order, with their contents in `data`.
    BYTE *data;
    Kept *assets;
} Copy;
static Copy *copying;

static BOOL copy_asset(unsigned asset, const GraphicsContent *c) {
    BYTE *data = malloc(c->size ? c->size : 1);
    if (!data || !more(&copying->assets, &copying->asset_room, copying->asset_count + 1, sizeof(*copying->assets))) {
        free(data);
        return FALSE;
    }
    memcpy(data, c->data, c->size);
    copying->assets[copying->asset_count++] = (Kept){asset, {data, c->size, c->key}};
    return TRUE;
}

static void empty(Copy *c) {
    for (unsigned i = 0; i < c->asset_count; ++i)
        free((void *)c->assets[i].content.data);
    c->page_count = c->data_size = c->asset_count = 0;
}

static BOOL copy_moment(Copy *c, unsigned frame, int flag) {
    BYTE *changes = snapshot_changes();
    if (!changes)
        return FALSE;
    c->frame = frame;
    c->flag = flag;
    c->audio = replay_audio;
    unsigned pages = 0, size = 0;
    for (unsigned i = 0; i < count; ++i)
        if (i >= arena || changes[i] == 1)
            ++pages, size += layout[i].size;
    copying = c;
    if (!more(&c->pages, &c->page_room, pages, sizeof(*c->pages)) || !more(&c->data, &c->data_room, size, 1) ||
        !replay_graphics_keep(copy_asset))
        return FALSE;
    for (unsigned i = 0; i < count; ++i) {
        if (i < arena && changes[i] != 1)
            continue;
        memcpy(c->data + c->data_size, layout[i].ptr, layout[i].size);
        c->data_size += layout[i].size;
        c->pages[c->page_count++] = i;
        if (i < arena)
            changes[i] = 2;
    }
    return TRUE;
}

static BOOL keep_asset(unsigned asset, const GraphicsContent *c) {
    if ((asset < store->asset_room && store->asset_at[asset]) || pack_bound(c->size) > LARGEST - sizeof(Content))
        return TRUE;
    Place *place = place_of(&contents, c->key);
    uint32_t at = place ? place->at : 0;
    if (!at) {
        unsigned was = part_size;
        Content *to = (Content *)extend(sizeof(*to) + pack_bound(c->size), &at);
        if (!to)
            return FALSE;
        *to = (Content){c->key, pack(c->data, c->size, (BYTE *)(to + 1)), c->size};
        part_size = max(was, (at - store->end) * UNIT + sizeof(*to) + to->packed);
        remember(&contents, c->key, at);
    }
    if (!more(&asset_changes, &asset_change_room, asset_change_count + 1, sizeof(*asset_changes)))
        return FALSE;
    asset_changes[asset_change_count++] = (Change){asset, at};
    return TRUE;
}

static BOOL write_at(uint32_t at, const void *data, unsigned size) {
    uint64_t offset = (uint64_t)at * UNIT;
    OVERLAPPED where = {.Offset = (DWORD)offset, .OffsetHigh = (DWORD)(offset >> 32)};
    DWORD done;
    return WriteFile(store->file, data, size, &done, &where) && done == size;
}

static void stop_writing(const char *why) {
    if (writing)
        fprintf(stderr, "Podrace PC: replay cache: nothing more is added (%s)\n", why);
    writing = FALSE;
    store->given_up = TRUE;
}

// Leaves some of the disk for the player.
static BOOL disk_is_full(void) {
    static unsigned saved;
    WCHAR folder[MAX_PATH];
    ULARGE_INTEGER left;
    if (saved++ % 64)
        return FALSE;
    wcscpy_s(folder, ARRAYSIZE(folder), store->path && wcslen(store->path) < MAX_PATH ? store->path : L".\\x");
    WCHAR *name = wcsrchr(folder, L'\\');
    if (name)
        name[1] = 0;
    return GetDiskFreeSpaceExW(folder, &left, NULL, NULL) && left.QuadPart < 2ull << 30;
}

static void write_moment(Copy *c) {
    static Change *changed;
    if (store->given_up || (!changed && !(changed = malloc(count * sizeof(*changed)))))
        return;
    if (store->end > (4000u << 20) / UNIT) {
        stop_writing("it's full");
        return;
    }
    if (disk_is_full()) {
        stop_writing("the disk is almost full");
        return;
    }
    uint32_t at;
    part_size = 0;
    asset_change_count = 0;
    Part *head = (Part *)extend(sizeof(*head), &at);
    unsigned n = 0, next = 0;
    BOOL good = head != NULL;
    for (unsigned i = 0; good && i < c->asset_count; ++i)
        good = keep_asset(c->assets[i].asset, &c->assets[i].content);
    BYTE *data = c->data;
    for (unsigned i = 0; good && i < count; ++i) {
        if (next < c->page_count && c->pages[next] == i) {
            ++next;
            if (i >= arena && i < globals)
                swap_own(i, data, TRUE);
            known[i] = keep_page(i, data, layout[i].size);
            data += layout[i].size;
            good = known[i] != 0;
        }
        if (known[i] != latest(i))
            changed[n++] = (Change){i, known[i]};
    }
    State *s = good ? (State *)extend(sizeof(*s) + (n + asset_change_count) * sizeof(Change), &at) : NULL;
    if (!s) {
        stop_writing("out of memory");
        return;
    }
    *s = (State){c->frame, n, asset_change_count, c->flag, c->audio};
    memcpy(s + 1, changed, n * sizeof(Change));
    memcpy((Change *)(s + 1) + n, asset_changes, asset_change_count * sizeof(Change));
    unsigned state = at, state_size = part_size - (at - store->end) * UNIT;
    extend(0, &at); // Fills up the last unit.
    head = (Part *)part;
    *head = (Part){PART, part_size / UNIT, state - store->end, state_size};
    if (!write_at(store->end, part, part_size)) {
        stop_writing("the disk is full");
        return;
    }
    add_state((const State *)(part + (state - store->end) * UNIT), state_size);
    store->end += part_size / UNIT;
    write_at(offsetof(Header, end) / UNIT, &(uint32_t[4]){store->end}, UNIT);
}

// The game that prepares only ever adds, so from its first moment on the file and its index are the other
// thread's until `settle`. A game that someone watches also reads its own file, and writes it at once.
enum { COPIES = 3 };
static Copy copies[COPIES];
static HANDLE writer, room_left, to_write;
static unsigned copied_to; // The last frame handed over, if any was.

static DWORD WINAPI write_moments(void *unused) {
    (void)unused;
    for (unsigned i = 0;; i = (i + 1) % COPIES) {
        WaitForSingleObject(to_write, INFINITE);
        write_moment(&copies[i]);
        empty(&copies[i]);
        ReleaseSemaphore(room_left, 1, NULL);
    }
}

static BOOL start_writer(void) {
    if (!writer && (room_left || (room_left = CreateSemaphoreW(NULL, COPIES, COPIES, NULL))) &&
        (to_write || (to_write = CreateSemaphoreW(NULL, 0, COPIES, NULL))))
        writer = CreateThread(NULL, 256 * 1024, write_moments, NULL, 0, NULL);
    return writer != NULL;
}

// Waits until all that was handed over is in the file.
static void settle(void) {
    for (unsigned i = 0; writer && i < COPIES; ++i)
        WaitForSingleObject(room_left, INFINITE);
    if (writer)
        ReleaseSemaphore(room_left, COPIES, NULL);
}

static void save(unsigned frame, int flag) {
    static unsigned next;
    BOOL ahead = preparing && start_writer();
    if (ahead)
        WaitForSingleObject(room_left, INFINITE);
    Copy *c = &copies[ahead ? next : 0];
    BOOL good = copy_moment(c, frame, flag);
    if (!good)
        empty(c);
    if (ahead && good) {
        next = (next + 1) % COPIES;
        copied_to = frame;
        ReleaseSemaphore(to_write, 1, NULL);
        return;
    }
    if (ahead)
        ReleaseSemaphore(room_left, 1, NULL);
    if (!good) {
        settle();
        stop_writing("out of memory");
        return;
    }
    write_moment(c);
    empty(c);
}

// --- Reading along --------------------------------------------------------------------------------

static void forget_index(void) {
    for (unsigned i = 0; store->versions && i < count; ++i)
        store->versions[i].count = 0;
    store->moment_count = 0;
    if (store->asset_at)
        memset(store->asset_at, 0, store->asset_room * sizeof(*store->asset_at));
    store->end = FIRST;
}

static Header expected(void) {
    unsigned size, objects;
    Header h = {.version = VERSION, .base = (DWORD)&__ImageBase, .arena_at = (DWORD)layout[0].ptr,
                .graphics_at = (DWORD)replay_graphics_memory(&size, &objects), .pages = count, .frames = store->total_frames};
    memcpy(h.magic, magic, sizeof(h.magic));
    return h;
}

static void close_file(void) {
    close_views();
    if (store->header)
        UnmapViewOfFile((const void *)store->header);
    if (store->file != INVALID_HANDLE_VALUE)
        CloseHandle(store->file);
    store->header = NULL;
    store->file = INVALID_HANDLE_VALUE;
}

static BOOL open_file(const WCHAR *name, BOOL write, DWORD flags) {
    store->file = CreateFileW(name, GENERIC_READ | (write ? GENERIC_WRITE : 0), FILE_SHARE_READ | (write ? 0 : FILE_SHARE_WRITE) | FILE_SHARE_DELETE,
                       NULL, write ? OPEN_ALWAYS : OPEN_EXISTING, flags, NULL);
    if (store->file == INVALID_HANDLE_VALUE)
        return FALSE;
    Header want = expected(), have = {0};
    DWORD got;
    BOOL same = ReadFile(store->file, &have, sizeof(have), &got, NULL) && got == sizeof(have) &&
                !memcmp(&have, &want, offsetof(Header, end)) && have.end >= FIRST;
    if (!same && write) {
        want.end = FIRST;
        SetFilePointer(store->file, 0, NULL, FILE_BEGIN);
        same = SetEndOfFile(store->file) && WriteFile(store->file, &want, sizeof(want), &got, NULL) && got == sizeof(want);
    }
    if (!same || !(store->header = map(0, sizeof(*store->header)))) {
        close_file();
        return FALSE;
    }
    writing = write;
    forget_index();
    return TRUE;
}

// With no one to read along with, this game keeps its own.
static void open_own(void) {
    WCHAR folder[MAX_PATH], name[MAX_PATH];
    close_file();
    own_file = TRUE;
    owns_known = FALSE;
    store->fit = FITS; // There is no other game's in it.
    if (own_from)
        memset(own_from, 0, (count + 1) * sizeof(*own_from));
    own_count = 0;
    BYTE *changes = snapshot_changes();
    for (unsigned i = 0; changes && i < arena; ++i) {
        known[i] = ZERO_PAGE;
        changes[i] = changes[i] != 0; // Whatever was written has to be kept from here on.
    }
    if (!changes || !GetTempPathW(ARRAYSIZE(folder), folder) || !GetTempFileNameW(folder, L"pod", 0, name) ||
        !open_file(name, TRUE, FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE))
        store->given_up = TRUE;
}

static void read_on(void) {
    uint32_t until = store->header ? store->header->end : 0;
    while (store->end < until) {
        uint32_t from = store->end;
        // look() goes by what has been read, so let it see this part.
        store->end = until;
        const Part *p = look(from, sizeof(*p));
        Part head = p ? *p : (Part){0};
        const State *s = head.magic == PART && head.units && head.units <= until - from && head.state < head.units
                             ? look(from + head.state, head.reserved)
                             : NULL;
        if (!s || !add_state(s, head.reserved)) {
            fprintf(stderr, "Podrace PC: replay cache: damaged after frame %u\n", replay_cache_last());
            store->end = from;
            store->given_up = TRUE;
            return;
        }
        store->end = from + head.units;
    }
}

BOOL replay_cache_add(const WCHAR *path, unsigned frames) {
    Store *grown = realloc(stores, (store_count + 1) * sizeof(*stores));
    if (!grown)
        return FALSE;
    stores = grown;
    stores[store_count++] = (Store){.path = path && *path ? _wcsdup(path) : NULL, .total_frames = frames,
                                    .file = INVALID_HANDLE_VALUE};
    return TRUE;
}

BOOL replay_cache_install(unsigned part, BOOL prepare) {
    if (part >= store_count)
        return FALSE;
    store = home = &stores[part];
    preparing = prepare;
    checking = GetEnvironmentVariableW(L"PODRACE_PC_TEST_STATES", NULL, 0) != 0;
    replay_graphics_source(find_asset);
    return replay_graphics_install();
}

static BOOL start(void) {
    if (layout)
        return !store->given_up || store->moment_count;
    BOOL good = make_layout() && (known = malloc(count * sizeof(*known))) && (full = calloc(count, sizeof(*full)));
    for (unsigned i = 0; good && i < store_count; ++i)
        good = (stores[i].versions = calloc(count, sizeof(*stores[i].versions))) != NULL;
    if (!good) {
        for (unsigned i = 0; i < store_count; ++i)
            stores[i].given_up = TRUE;
        return FALSE;
    }
    for (unsigned i = 0; i < count; ++i)
        known[i] = i < arena ? ZERO_PAGE : 0;
    if (!home->path)
        open_own();
    return !store->given_up;
}

// What a later part may refer to, for a game that goes on with a file.
static void learn_places(void) {
    for (unsigned i = 0; i < count; ++i)
        for (unsigned k = 0; k < store->versions[i].count; ++k) {
            uint32_t at = store->versions[i].list[k].blob;
            const Blob *b = at == ZERO_PAGE ? NULL : look(at, sizeof(*b));
            if (!b)
                continue;
            if (!b->base)
                full[i] = at;
            remember(&blobs, b->hash + b->size, at);
        }
    for (unsigned i = 0; i < store->asset_room; ++i) {
        const Content *c = store->asset_at[i] ? look(store->asset_at[i], sizeof(*c)) : NULL;
        if (c)
            remember(&contents, c->key, store->asset_at[i]);
    }
}

static double fit_since; // When this game was found to fit.

static void follow(void) {
    static double alone_since;
    if (store->given_up || !store->path || (store == home && (own_file || (writing && store->fit == FITS))) ||
        (store != home && !owns_known))
        return;
    if (store->file == INVALID_HANDLE_VALUE && !open_file(store->path, FALSE, 0)) {
        double now = pacing_now_ms();
        if (!alone_since)
            alone_since = now;
        // The one that prepares opens it first, unless there is none.
        if (store == home && now - alone_since > 5000) {
            fprintf(stderr, "Podrace PC: replay cache: no other game is preparing it\n");
            open_own();
        }
        return;
    }
    read_on();
    if (store->fit != WAITING || !store->moment_count)
        return;
    if (store != home) {
        store->fit = learn_owns() ? FITS : DIFFERS;
    } else if (opening.frame) {
        store->fit = store->moments[0].frame == opening.frame && compare_opening() ? FITS : DIFFERS;
        fit_since = pacing_now_ms();
        if (store->fit == DIFFERS) {
            // Unless a game is adding to it, it's from other graphics or an accident, and would never fit.
            if (store->header->complete)
                DeleteFileW(store->path);
            open_own();
        }
    }
}

void replay_cache_poll(void) {
    static double next;
    static unsigned other;
    double now = pacing_now_ms();
    if (!layout || now < next)
        return;
    next = now + 15;
    follow();
    // The run's other parts take turns.
    other = (other + 1) % store_count;
    if (&stores[other] == store)
        return;
    Store *was = store;
    store = &stores[other];
    follow();
    store = was;
}

BOOL replay_cache_part(unsigned part) {
    if (part >= store_count || stores[part].fit != FITS || !stores[part].moment_count || checking)
        return FALSE;
    if (store == &stores[part])
        return TRUE;
    // Nothing that is in place now is known to be in that file.
    store = &stores[part];
    memset(known, 0, count * sizeof(*known));
    replay_graphics_forget();
    return TRUE;
}

BOOL replay_cache_waiting(unsigned part) {
    const Store *other = part < store_count ? &stores[part] : NULL;
    return other && other->path && other->fit == WAITING && !other->given_up && !checking && !own_file &&
           (home->fit == WAITING || pacing_now_ms() < fit_since + 500);
}

BOOL replay_cache_has(unsigned part) {
    return part < store_count && stores[part].fit == FITS && stores[part].moment_count && !checking;
}

BOOL replay_cache_complete(void) { return store->header && store->header->complete && store->fit == FITS && store->end == store->header->end; }

void replay_cache_finish(void) {
    settle();
    if (writing && store->moment_count)
        write_at(offsetof(Header, end) / UNIT, &(uint32_t[4]){store->end, TRUE}, UNIT);
}

static unsigned nearest(const Store *store, unsigned target) {
    // The index can move while the other thread adds to it. Nothing asks for it in a game that prepares, apart
    // from messages.
    if (writer && store == home)
        settle();
    unsigned low = 0, high = store && store->fit == FITS && !checking ? store->moment_count : 0;
    while (low < high) {
        unsigned mid = (low + high) / 2;
        if (store->moments[mid].frame <= target)
            low = mid + 1;
        else
            high = mid;
    }
    return low ? store->moments[low - 1].frame : 0;
}

unsigned replay_cache_nearest(unsigned target) { return nearest(store, target); }
unsigned replay_cache_last(void) { return nearest(store, UINT_MAX); }
unsigned replay_cache_nearest_in(unsigned part, unsigned target) {
    if (!replay_cache_has(part))
        return 0;
    unsigned found = nearest(&stores[part], target);
    return found ? found : stores[part].moments[0].frame;
}

// Compares what this game has with what another kept of the same step.
static void check_moment(unsigned frame) {
    static BYTE there[PAGE], here[PAGE];
    static unsigned checked, wrong;
    unsigned state = 0;
    while (state < store->moment_count && store->moments[state].frame < frame)
        ++state;
    if (state == store->moment_count || store->moments[state].frame != frame)
        return;
    BYTE *changes = snapshot_changes();
    unsigned different = 0;
    for (unsigned i = 0; changes && i < count; ++i) {
        unsigned size = layout[i].size;
        memcpy(here, layout[i].ptr, size);
        if (i >= arena && i < globals)
            swap_own(i, here, TRUE);
        uint32_t blob = version_at(i, state);
        if (pack_hash(here, size).low == blob_hash(blob, size) || !unpack_page(blob, there, size))
            continue;
        for (unsigned w = 0; w < size; w += 4)
            if (*(uint32_t *)(here + w) != *(uint32_t *)(there + w) && different++ < 12)
                fprintf(stderr, "Podrace PC: replay cache: frame %u %p here %08x there %08x\n", frame,
                        layout[i].ptr + w, *(uint32_t *)(here + w), *(uint32_t *)(there + w));
    }
    ++checked;
    wrong += different != 0;
    if (different || checked % 100 == 0)
        fprintf(stderr, "Podrace PC: replay cache: checked %u moments, %u differ (%u words at frame %u)\n", checked,
                wrong, different, frame);
}

void replay_cache_step(unsigned frame, int flag, BOOL room) {
    if (!start() || !(room || frame % REPLAY_CACHE_EVERY == 0))
        return;
    if ((writing && !store->given_up) || !opening.frame || checking || preparing)
        replay_saves_read();
    if (!opening.frame && !own_file && !note_opening(frame)) {
        store->given_up = TRUE;
        return;
    }
    if (preparing && store->file == INVALID_HANDLE_VALUE && !store->given_up && !own_file) {
        if (!open_file(store->path, TRUE, 0)) {
            fprintf(stderr, "Podrace PC: replay cache: another game is preparing it\n");
            replay_stop_now();
        }
        read_on();
        if (!store->moment_count)
            store->fit = FITS;
        else if (store->moments[0].frame == frame && compare_opening()) {
            store->fit = FITS;
            learn_places();
        } else {
            // From another version, or damaged. Start over.
            close_file();
            DeleteFileW(store->path);
            if (!open_file(store->path, TRUE, 0)) {
                store->given_up = TRUE;
                return;
            }
            store->fit = FITS;
            own_count = 0;
            memset(own_from, 0, own_from ? (count + 1) * sizeof(*own_from) : 0);
        }
    }
    replay_cache_poll();
    if (checking && store->fit == FITS && !writing)
        check_moment(frame);
    if (writing && !store->given_up && frame > (copied_to ? copied_to : replay_cache_last()))
        save(frame, flag);
}

BOOL replay_cache_load(unsigned frame, int *flag) {
    static BYTE page[PAGE];
    unsigned state = 0, high = store->fit == FITS ? store->moment_count : 0;
    while (state < high) {
        unsigned mid = (state + high) / 2;
        if (store->moments[mid].frame < frame)
            state = mid + 1;
        else
            high = mid;
    }
    BYTE *changes = snapshot_changes();
    if (store->fit != FITS || state == store->moment_count || store->moments[state].frame != frame || !changes)
        return FALSE;
    double began = pacing_now_ms();
    unsigned copied = 0;
    for (unsigned i = 0; i < count; ++i) {
        uint32_t blob = version_at(i, state);
        if (i < arena && changes[i] != 1 && known[i] == blob)
            continue;
        if (!unpack_page(blob, page, layout[i].size)) {
            // Part of it is in place already, so there is no way back from here.
            fprintf(stderr, "Podrace PC: replay cache: can't read frame %u\n", frame);
            replay_stop_now();
        }
        if (i >= arena && i < globals)
            swap_own(i, page, FALSE);
        known[i] = blob;
        if (memcmp(layout[i].ptr, page, layout[i].size)) {
            memcpy(layout[i].ptr, page, layout[i].size);
            ++copied;
        }
    }
    *flag = store->moments[state].flag;
    replay_audio = store->moments[state].audio;
    replay_saves_write();
    replay_graphics_restored();
    fprintf(stderr, "Podrace PC: restored frame %u (%u pages in %.1f ms, up to frame %u of %u is ready, %u MiB)\n",
            frame, copied, pacing_now_ms() - began, replay_cache_last(), store->total_frames, store->end / (1048576 / UNIT));
    return TRUE;
}

void replay_cache_undone(void) {
    BYTE *changes = writing ? snapshot_changes() : NULL;
    for (unsigned i = 0; changes && layout && i < arena; ++i)
        changes[i] = changes[i] != 0;
}

unsigned replay_cache_first(void) { return store && store->fit == FITS && store->moment_count ? store->moments[0].frame : 0; }

void replay_cache_settled(void) {
    BYTE *changes = snapshot_changes();
    for (unsigned i = 0; changes && layout && i < arena; ++i)
        if (changes[i])
            changes[i] = 2;
}
