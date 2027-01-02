// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-cache.h"
#include "memory-file.h"
#include "mods.h"
#include "pacing.h"
#include "replay-audio.h"
#include "replay-graphics.h"
#include "replay-pack.h"
#include "replay-saves.h"
#include "replay.h"
#include "snapshot.h"
#include "soft-sound.h"
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>

enum { PAGE = 4096, UNIT = 16, ZERO_PAGE = 1, FIRST = 4, LARGEST = 8 << 20, MOST_CONTENT = 128 << 20 };

// --- What a moment consists of --------------------------------------------------------------------

typedef struct {
    BYTE *ptr;
    unsigned size;
} Range;
// In addition to snapshot.c's simulation ranges keep the room's material lists,
// texture animation and loader globals. Leave the device, window, CRT, stream
// thread, DirectSound manager and physical inputs where they are. In between, at 2ee21ac,
// are the targets to go back to after drawing to a texture, which are only of use while that lasts. At 300a020,
// 300a060 and 300a508 is what a room's reflections, lights and other effects go by.
// The camera is the one thing that steps hand on to each other outside all of these, on the game's own heap:
// each draws only as far as the step before it said.
#define RANGE(a, b) {(BYTE *)(a), (b) - (a)}
static Range camera(void) { return (Range){*(BYTE **)0x32b74a0, 0x68}; }
static const Range extra[] = {
    RANGE(0x77c000, 0x77c2a8), RANGE(0x2c006c0, 0x2c1b588),
    RANGE(0x2ee1838, 0x2ee21ac), RANGE(0x2ee21bc, 0x2f519e8), RANGE(0x2f53d00, 0x2fcbb00),
    RANGE(0x300a020, 0x300a024), RANGE(0x300a060, 0x300a0c4), RANGE(0x300a508, 0x300a50c),
    RANGE(0x3312700, 0x331f830),
};

unsigned replay_cache_rest(BYTE *kept, BOOL put_back) {
    unsigned at = 0;
    for (unsigned i = 0; i <= ARRAYSIZE(extra); ++i) {
        Range r = i < ARRAYSIZE(extra) ? extra[i] : camera();
        if (kept)
            memcpy(put_back ? r.ptr : kept + at, put_back ? kept + at : r.ptr, r.size);
        at += r.size;
    }
    return at;
}

// The arena's pages, then the game's globals up to `globals`, then what the mods and the graphics keep, the
// save files, and the camera.
static Range *layout;
static unsigned count, arena, globals;

static BOOL make_layout(void) {
    unsigned local, graphics, objects, saved;
    BYTE *own = mods_local(&local), *shown = replay_graphics_memory(&graphics, &objects), *saves = replay_saves(&saved);
    arena = snapshot_arena_pages();
    const Range others[] = {{own, local}, {shown, graphics}, {saves, saved}, camera()};
    unsigned fixed = snapshot_fixed_pages(), room = fixed + (local + graphics + saved) / PAGE + ARRAYSIZE(others);
    for (unsigned i = 0; i < ARRAYSIZE(extra); ++i)
        room += extra[i].size / PAGE + 1;
    if (!arena || !shown || !(layout = malloc(room * sizeof(*layout))))
        return FALSE;
    for (count = 0; count < fixed; ++count)
        layout[count].ptr = snapshot_place(count, &layout[count].size);
    for (unsigned i = 0; i < ARRAYSIZE(extra) + ARRAYSIZE(others); ++i) {
        Range r = i < ARRAYSIZE(extra) ? extra[i] : others[i - ARRAYSIZE(extra)];
        if (i == ARRAYSIZE(extra))
            globals = count;
        for (unsigned j = 0; j < r.size; j += PAGE)
            layout[count++] = (Range){r.ptr + j, min(PAGE, r.size - j)};
    }
    return TRUE;
}

// --- Several threads at once ----------------------------------------------------------------------

// Going to a moment is mostly unpacking its pages, which these share with the game's own thread.
enum { MOST_THREADS = 7 };
static struct {
    SRWLOCK lock;
    CONDITION_VARIABLE begun, done;
    void (*work)(unsigned from, unsigned to);
    unsigned count, chunk, job, busy;
    volatile LONG next;
} crew;

static void help(void) {
    unsigned from;
    while ((from = InterlockedExchangeAdd(&crew.next, crew.chunk)) < crew.count)
        crew.work(from, min(from + crew.chunk, crew.count));
}

static DWORD WINAPI crew_thread(void *unused) {
    (void)unused;
    AcquireSRWLockExclusive(&crew.lock);
    for (unsigned job = 0;;) {
        while (crew.job == job)
            SleepConditionVariableSRW(&crew.begun, &crew.lock, INFINITE, 0);
        job = crew.job;
        ++crew.busy;
        ReleaseSRWLockExclusive(&crew.lock);
        help();
        AcquireSRWLockExclusive(&crew.lock);
        if (!--crew.busy)
            WakeConditionVariable(&crew.done);
    }
}

static void crew_install(void) {
    SYSTEM_INFO system;
    GetSystemInfo(&system);
    for (unsigned i = 1; i < system.dwNumberOfProcessors && i <= MOST_THREADS; ++i) {
        HANDLE thread = CreateThread(NULL, 128 * 1024, crew_thread, NULL, 0, NULL);
        if (thread)
            CloseHandle(thread);
    }
}

static void crew_rest(void) {
    while (crew.busy)
        SleepConditionVariableSRW(&crew.done, &crew.lock, INFINITE, 0);
}

// Has everything from 0 to `count` worked on, `chunk` at a time. This thread joins in once it gets to crew_finish().
static void crew_begin(void (*work)(unsigned from, unsigned to), unsigned count, unsigned chunk) {
    AcquireSRWLockExclusive(&crew.lock);
    crew_rest(); // One that woke up late may still be looking for something to do.
    crew.work = work;
    crew.count = count;
    crew.chunk = chunk;
    crew.next = 0;
    ++crew.job;
    ReleaseSRWLockExclusive(&crew.lock);
    WakeAllConditionVariable(&crew.begun);
}

static void crew_finish(void) {
    help();
    AcquireSRWLockExclusive(&crew.lock);
    crew_rest();
    ReleaseSRWLockExclusive(&crew.lock);
}

// --- The store ------------------------------------------------------------------------------------

// Memory that the launcher has for the run while it's open (memory-file.h). Places in it are in units of 16 bytes. It
// only ever grows, and `end` is written last.
typedef struct {
    char magic[8];
    uint32_t version, base, arena_at, graphics_at, pages, frames;
    volatile uint32_t end, complete;
    uint32_t reserved[6];
} Header;
_Static_assert(sizeof(Header) == FIRST * UNIT, "The first part follows the header");
static const char magic[] = "PODRSEEK";
enum { VERSION = 9, PART = 0x54524150 };
enum { KNOWN = 128 }; // Before how many steps what was in view is known. More than from one moment to the next.
extern IMAGE_DOS_HEADER __ImageBase;

typedef struct {
    uint32_t base; // Another one that this is the difference from, or 0.
    WORD packed, size;
    uint64_t hash;
} Blob; // Then its data.
typedef struct {
    uint64_t key;
    uint32_t packed, size, about[5], unused;
} Content; // Then its data.
typedef struct {
    uint32_t magic, units, state, size;
} Part; // Then everything new, and a State.
typedef struct {
    uint32_t lane, frame, hash, pages, assets, pictures; // hash: the game's state, as a recording has it.
    uint32_t mirrored, mirror, exposures, sound; // The step that the mirror is for, and where the contents are, or 0.
    uint32_t why;                                // See below.
    uint32_t in_view[KNOWN / 32];                // One bit for this step and each before it, from the lowest: see below.
    int32_t flag;
    ReplayAudio audio;
    ReplayText text;
} State; // Then a Change for each page and asset, and the steps at which the game froze a picture.
// The moment is there for more than quicker jumps, as where a room starts.
enum { WHY_NEEDED = 1 };
// A step's bit is set if the game may show something that it froze then. It can show that again long after.
typedef struct {
    uint32_t what, at;
} Change;
// In place of an asset's contents: it's what the game froze at this step, and that has to be made again.
enum { FROZEN = 1u << 31 };

typedef struct {
    uint32_t state, blob;
} Version;
typedef struct {
    Version *list;
    uint32_t count, room;
} Versions;
typedef struct {
    uint32_t frame, hash, mirrored, mirror, exposures, sound, why, in_view[KNOWN / 32];
    int32_t flag;
    ReplayAudio audio;
    ReplayText text;
} Moment;

// Part of it, and the start of the next part, so that nothing is in two halves. They stay open until
// others need the room, as going far takes something from most of them.
typedef struct {
    const BYTE *volatile data;
    uint32_t size;
    unsigned used;
} View;
enum { VIEW = 16 << 20, VIEWS = 256 };

// What a game added as it went along. Two do so in turn: one goes from room to room by the recording's own states, and has
// the start of each, and the other plays every step. The contents and pages they refer to are the same ones. This is the
// index, which every reader builds.
typedef struct {
    Versions *versions; // Of each page, by the state that brought it.
    Moment *moments;
    uint32_t *pictures; // The steps at which the game froze one.
    uint32_t *asset_at; // Where each asset's contents are.
    unsigned moment_count, moment_room, picture_count, picture_room, asset_room;
} Lane;

// A run is one recording for each time the game was started, and each has memory of its own. This game
// started as the one at `home` did.
typedef struct {
    WCHAR *path;
    uint32_t total_frames;
    MemoryFile file;
    const volatile Header *header;
    uint32_t end; // Up to where it has been read, or written.
    BOOL given_up;
    enum { WAITING, FITS, DIFFERS } fit;
    Lane lanes[LANES];
    uint32_t *there; // What it has in place of each of `owns`.
    unsigned there_room;
    View views[VIEWS];
} Store;
static Store *stores, *store, *home; // store: the one in use.
static Lane *lane;                   // Of that.
static unsigned store_count;
static BOOL writing, own_file;
static CacheUse use;

static unsigned visits, most_views;
static BOOL sharing; // Several threads are looking, so none can be closed.

static void close_view(View *v) {
    if (v->data)
        memory_file_unmap(v->data);
    *v = (View){0};
}

static void close_views(Store *of) {
    for (unsigned i = 0; i < VIEWS; ++i)
        close_view(&of->views[i]);
}

// Closes what was looked at longest ago until there is room for one more.
static void make_room(void) {
    for (;;) {
        View *oldest = NULL;
        unsigned open = 0;
        for (Store *s = stores; s < stores + store_count; ++s)
            for (View *v = s->views; v < s->views + VIEWS; ++v)
                if (v->data) {
                    ++open;
                    if (!oldest || v->used < oldest->used)
                        oldest = v;
                }
        if (open < most_views)
            return;
        close_view(oldest);
    }
}

static uint32_t view_size(const View *v) {
    return min(store->end * UNIT - (uint32_t)(v - store->views) * VIEW, VIEW + LARGEST);
}

static BOOL open_view(View *v) {
    if (!sharing) {
        make_room();
        v->used = ++visits;
    }
    uint32_t size = view_size(v);
    const BYTE *data = memory_file_map(&store->file, (uint32_t)(v - store->views) * VIEW, size);
    if (!data)
        return FALSE;
    v->size = size; // The same from every thread.
    if (InterlockedCompareExchangePointer((void *volatile *)&v->data, (void *)data, NULL))
        memory_file_unmap(data);
    return TRUE;
}

// Part of the file, valid until a few more have been looked at. NULL if it isn't all there.
static const void *look(uint32_t at, uint32_t size) {
    if (at < FIRST || at >= store->end || size > (uint64_t)(store->end - at) * UNIT || size > LARGEST)
        return NULL;
    // 2^28 units is 4 GiB, past which nothing is added.
    uint32_t byte = at * UNIT, within = byte % VIEW;
    View *v = &store->views[byte / VIEW];
    if (v->data && within + size > v->size)
        close_view(v); // The file has grown since. share_views() sees to that for other threads.
    if (!v->data && !open_view(v))
        return NULL;
    if (v->used != visits)
        v->used = visits;
    return v->data + within;
}

// From here on several threads can look at once.
static void share_views(void) {
    ++visits;
    make_room();
    for (View *v = store->views; v < store->views + VIEWS; ++v)
        if (v->data && v->size < view_size(v))
            close_view(v);
    sharing = TRUE;
}

static BOOL more(void *array, unsigned *room, unsigned need, size_t size) {
    if (need <= *room)
        return TRUE;
    unsigned next = *room ? *room : 4;
    while (next < need)
        next = next > UINT_MAX / 2 ? need : next * 2;
    void *grown = realloc(*(void **)array, next * size);
    if (!grown)
        return FALSE;
    memset((BYTE *)grown + *room * size, 0, (next - *room) * size);
    *(void **)array = grown;
    *room = next;
    return TRUE;
}

static uint32_t version_at(const Lane *of, unsigned page, unsigned state) {
    const Versions *v = &of->versions[page];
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
    const Versions *v = &lane->versions[page];
    return v->count ? v->list[v->count - 1].blob : ZERO_PAGE;
}

static Moment moment_of(const State *s) {
    Moment m = {s->frame, s->hash, s->mirrored, s->mirror, s->exposures, s->sound, s->why, {0}, s->flag, s->audio, s->text};
    memcpy(m.in_view, s->in_view, sizeof(m.in_view));
    return m;
}

static BOOL add_state(Lane *lane, const State *s, uint32_t size) {
    const Change *change = (const Change *)(s + 1);
    if (size < sizeof(*s) || s->pages > count ||
        (size - sizeof(*s)) / sizeof(*change) < (uint64_t)s->pages + s->assets + s->pictures ||
        !more(&lane->pictures, &lane->picture_room, lane->picture_count + s->pictures, sizeof(*lane->pictures)) ||
        (lane->moment_count && s->frame <= lane->moments[lane->moment_count - 1].frame) ||
        !more(&lane->moments, &lane->moment_room, lane->moment_count + 1, sizeof(*lane->moments)))
        return FALSE;
    for (unsigned i = 0; i < s->pages; ++i, ++change) {
        Versions *v = change->what < count ? &lane->versions[change->what] : NULL;
        if (!v || !more(&v->list, &v->room, v->count + 1, sizeof(*v->list)))
            return FALSE;
        v->list[v->count++] = (Version){lane->moment_count, change->at};
    }
    for (unsigned i = 0; i < s->assets; ++i, ++change) {
        if (change->what >= 1 << 24 || !more(&lane->asset_at, &lane->asset_room, change->what + 1, sizeof(*lane->asset_at)))
            return FALSE;
        lane->asset_at[change->what] = change->at;
    }
    for (unsigned i = 0; i < s->pictures; ++i, ++change)
        lane->pictures[lane->picture_count++] = change->what;
    lane->moments[lane->moment_count++] = moment_of(s);
    return TRUE;
}

// Of a part that this game can go to, or NULL.
static const Lane *lane_of(unsigned part, unsigned which) {
    const Store *of = part < store_count ? &stores[part] : NULL;
    return of && of->fit == FITS && of->lanes[FILL].moment_count ? &of->lanes[which] : NULL;
}

static unsigned last_of(const Lane *of) { return of->moment_count ? of->moments[of->moment_count - 1].frame : 0; }

// A few are larger than a view has room for. Those are read, and last until the next one.
static const void *look_content(uint32_t at, uint32_t size) {
    static BYTE *block;
    static unsigned room;
    if (size <= LARGEST)
        return look(at, size);
    return at + (uint64_t)size / UNIT <= store->end && more(&block, &room, size, 1) &&
                   memory_file_read(&store->file, (uint64_t)at * UNIT, block, size)
               ? block
               : NULL;
}

static BOOL find_content(uint32_t at, GraphicsContent *out, BOOL data) {
    static BYTE *block;
    static unsigned room;
    const Content *c = look(at, sizeof(*c));
    if (!c || c->size > MOST_CONTENT || c->packed > pack_bound(c->size))
        return FALSE;
    const Content about = *c;
    *out = (GraphicsContent){NULL, about.size, about.key, {0}};
    memcpy(out->about, about.about, sizeof(out->about));
    if (!data)
        return TRUE;
    if (!more(&block, &room, about.size, 1) || !(c = look_content(at, sizeof(*c) + about.packed)) ||
        !unpack((const BYTE *)(c + 1), about.packed, block, about.size))
        return FALSE;
    out->data = block;
    return TRUE;
}

// Pictures that the game froze, which it has made again on the way to a place that shows them. Each is a megabyte or more,
// and only needed until the next one that it's in.
typedef struct {
    const Store *of;
    unsigned step;           // 0 for none.
    GraphicsContent content; // Without data if it couldn't be made.
} Again;
static Again again[8];

static const Again *made_again(const Store *of, unsigned step) {
    for (unsigned i = 0; i < ARRAYSIZE(again); ++i)
        if (again[i].step == step && again[i].of == of)
            return &again[i];
    return NULL;
}

void replay_cache_made(unsigned step, const GraphicsContent *c) {
    static unsigned next;
    if (made_again(store, step))
        return;
    BYTE *copy = c ? malloc(c->size) : NULL;
    Again *a = &again[next++ % ARRAYSIZE(again)];
    free((void *)a->content.data);
    *a = (Again){store, step, copy ? *c : (GraphicsContent){0}};
    a->content.data = copy ? memcpy(copy, c->data, c->size) : NULL;
}

// FALSE if it hasn't been. Without data if it can't be.
BOOL replay_cache_frozen(unsigned part, unsigned step, GraphicsContent *c) {
    const Again *a = made_again(&stores[part], step);
    if (a)
        *c = a->content;
    return a != NULL;
}

static uint32_t where_asset(unsigned asset) {
    uint32_t at = lane && asset < lane->asset_room ? lane->asset_at[asset] : 0;
    // A game that keeps its own numbers all it ever makes, so both lanes have the same ones.
    for (const Lane *l = store->lanes; own_file && !at && l < store->lanes + LANES; ++l)
        at = asset < l->asset_room ? l->asset_at[asset] : 0;
    return at;
}

static BOOL find_asset(unsigned asset, GraphicsContent *out, BOOL data) {
    const uint32_t at = where_asset(asset);
    if (!at)
        return FALSE;
    return at & FROZEN ? replay_cache_frozen(store - stores, at & ~FROZEN, out) && out->data : find_content(at, out, data);
}

unsigned replay_cache_asset_froze(unsigned asset) {
    const uint32_t at = lane ? where_asset(asset) : 0;
    return at & FROZEN ? at & ~FROZEN : 0;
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

// Sets *base to what it's the difference from, or 0.
static BOOL unpack_blob(uint32_t at, BYTE *out, unsigned size, uint32_t *base) {
    const Blob *b = look(at, sizeof(*b));
    if (!b || b->size != size)
        return FALSE;
    uint32_t packed = b->packed;
    *base = b->base;
    return (b = look(at, sizeof(*b) + packed)) != NULL && unpack((const BYTE *)(b + 1), packed, out, size);
}

static BOOL unpack_page(uint32_t at, BYTE *out, unsigned size) {
    if (at == ZERO_PAGE) {
        memset(out, 0, size);
        return TRUE;
    }
    BYTE whole[PAGE];
    uint32_t base, none;
    if (!unpack_blob(at, out, size, &base))
        return FALSE;
    if (base) {
        if (!unpack_blob(base, whole, size, &none) || none)
            return FALSE;
        pack_difference(out, out, whole, size);
    }
    return pack_hash(out, size).low == blob_hash(at, size);
}

// --- What only one process has --------------------------------------------------------------------

// A few of the globals hold addresses of the system's objects, which stay the same for as long as the game
// runs. The first moment of the store shows which: there everything else is the same in both games.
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
    replay_graphics_started(use == CACHE_PREPARE);
    return TRUE;
}

// Where every game so far has had its own. One can happen to be the same here as in the first store, and still
// not be in those of the run's other parts.
static const DWORD usual[][2] = {
    {0x2c1b5e8, 0x2c1b694}, {0x2ee21c0, 0x2ee21c4}, {0x2ee2234, 0x2ee2238}, {0x3295680, 0x32956b4},
    {0x32b74a0, 0x32b74a4}, {0x32ee274, 0x32ee280}, {0x3318760, 0x3318764}, {0x331f7b0, 0x331f804},
};

static BOOL usually_own(const void *at, unsigned size) {
    for (unsigned i = 0; i < ARRAYSIZE(usual); ++i)
        if ((DWORD)at < usual[i][1] && (DWORD)at + size > usual[i][0])
            return TRUE;
    return FALSE;
}

// Compares this game's opening with the one that the store was made from.
static BOOL compare_opening(void) {
    unsigned different = 0;
    own_count = 0;
    if (!own_from && !(own_from = calloc(count + 1, sizeof(*own_from))))
        return FALSE;
    for (unsigned i = 0; i < count; ++i) {
        own_from[i] = own_count;
        uint32_t blob = version_at(&store->lanes[FILL], i, 0), there[PAGE / 4];
        if (blob_hash(blob, layout[i].size) == opening.hashes[i] && !usually_own(layout[i].ptr, layout[i].size))
            continue;
        const uint32_t *here = (const uint32_t *)layout[i].ptr;
        // A video's pictures can be of another size, which is in a few more places. Its game is still at the opening.
        BOOL known_place = i >= arena && i < globals;
        if (known_place)
            here = (const uint32_t *)(opening.globals + (i - arena) * PAGE);
        if ((!known_place && use != CACHE_FILM) || !unpack_page(blob, (BYTE *)there, layout[i].size)) {
            if (!different++)
                fprintf(stderr, "Podrace PC: replay cache: %p isn't the same here\n", layout[i].ptr);
            continue;
        }
        for (unsigned w = 0; w < layout[i].size / 4; ++w)
            if ((here[w] != there[w] || usually_own(layout[i].ptr + w * 4, 4)) && more(&owns, &own_room, own_count + 1, sizeof(*owns)) &&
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
        if (!unpack_page(version_at(&store->lanes[FILL], owns[i].page, 0), (BYTE *)page, size))
            return FALSE;
        store->there[i] = page[owns[i].word];
    }
    return TRUE;
}

static void swap_own(unsigned page, BYTE *data, BOOL to_store) {
    for (unsigned i = own_from ? own_from[page] : 0; own_from && i < own_from[page + 1]; ++i) {
        uint32_t *word = (uint32_t *)data + owns[i].word;
        if (*word == (to_store ? owns[i].here : store->there[i]))
            *word = to_store ? store->there[i] : owns[i].here;
    }
}

// The moments in a store of this game's own have the addresses from before its first reset.
static void learn_own(unsigned page, unsigned word, uint32_t was, uint32_t is) {
    if (!own_from && !(own_from = calloc(count + 1, sizeof(*own_from))))
        return;
    unsigned i = own_from[page];
    while (i < own_from[page + 1] && owns[i].word != word)
        ++i;
    if (i == own_from[page + 1]) {
        if (!more(&owns, &own_room, own_count + 1, sizeof(*owns)) ||
            !more(&store->there, &store->there_room, own_count + 1, sizeof(*store->there)))
            return;
        memmove(owns + i + 1, owns + i, (own_count - i) * sizeof(*owns));
        memmove(store->there + i + 1, store->there + i, (own_count - i) * sizeof(*store->there));
        store->there[i] = was;
        ++own_count;
        for (unsigned p = page + 1; p <= count; ++p)
            ++own_from[p];
    }
    owns[i] = (Own){page, word, is};
}

void replay_cache_device_reset(BOOL done) {
    static BYTE *before;
    enum { ADDRESSES = 0x10000 }; // They start here.
    for (unsigned i = 0; i < ARRAYSIZE(again); ++i)
        if (!again[i].content.data)
            again[i].step = 0; // It may only have failed because the device was lost.
    if ((!opening.frame && !own_file) || (!before && !(before = malloc((globals - arena) * PAGE))))
        return;
    for (unsigned i = arena; i < globals; ++i) {
        uint32_t *was = (uint32_t *)(before + (i - arena) * PAGE);
        if (!done) {
            memcpy(was, layout[i].ptr, layout[i].size);
            continue;
        }
        const uint32_t *is = (const uint32_t *)layout[i].ptr;
        for (unsigned w = 0; own_file && w < layout[i].size / 4; ++w)
            if (is[w] != was[w] && is[w] >= ADDRESSES && was[w] >= ADDRESSES)
                learn_own(i, w, was[w], is[w]);
        if (own_file)
            continue;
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

static uint32_t *known; // The page of the store that each page of the game is, until it's written to.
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

// What a page was when it was last kept whole. The same ones are needed for every moment.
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
    uint32_t base;
    bases[slot].at = 0;
    if (!unpack_blob(at, bases[slot].data, size, &base) || base)
        return NULL;
    bases[slot].of = store;
    bases[slot].at = at;
    return bases[slot].data;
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

// Sets *at to where they are, or to 0 if they are too large to keep.
static BOOL keep_content(const GraphicsContent *c, uint32_t *at) {
    *at = 0;
    if (c->size > MOST_CONTENT)
        return TRUE;
    Place *place = place_of(&contents, c->key);
    if (place && place->at) {
        *at = place->at;
        return TRUE;
    }
    unsigned was = part_size;
    Content *to = (Content *)extend(sizeof(*to) + pack_bound(c->size), at);
    if (!to)
        return FALSE;
    *to = (Content){.key = c->key, .packed = pack(c->data, c->size, (BYTE *)(to + 1)), .size = c->size};
    memcpy(to->about, c->about, sizeof(to->about));
    part_size = max(was, (*at - store->end) * UNIT + sizeof(*to) + to->packed);
    remember(&contents, c->key, *at);
    return TRUE;
}

static Change *kept; // The new assets.
static unsigned kept_count, kept_room;

static BOOL keep_asset(unsigned asset, const GraphicsContent *c, unsigned froze) {
    if (asset < lane->asset_room && lane->asset_at[asset])
        return TRUE;
    uint32_t at = froze | FROZEN;
    if (c && !keep_content(c, &at))
        return FALSE;
    if (!at)
        return TRUE;
    if (!more(&kept, &kept_room, kept_count + 1, sizeof(*kept)))
        return FALSE;
    kept[kept_count++] = (Change){asset, at};
    return TRUE;
}

// The steps since the last moment at which the game froze something.
static uint32_t *frozen;
static unsigned frozen_count, frozen_room;

void replay_cache_freeze(unsigned step) {
    // A moment is from before its step, so the next one has what the game froze at that.
    if (writing && step >= last_of(lane) && more(&frozen, &frozen_room, frozen_count + 1, sizeof(*frozen)))
        frozen[frozen_count++] = step;
}

// The last of them before this step, or 0.
static unsigned frozen_before(const Lane *of, unsigned step) {
    unsigned last = 0;
    for (unsigned i = 0; i < of->picture_count; ++i)
        if (of->pictures[i] < step)
            last = max(last, of->pictures[i]);
    return last;
}

// Whether the game may show something that it froze at any of these steps.
static BOOL in_view(const Lane *of, unsigned from, unsigned until) {
    for (unsigned m = 0; from <= until; ++from) {
        while (m < of->moment_count && of->moments[m].frame < from)
            ++m;
        const unsigned ago = m < of->moment_count ? of->moments[m].frame - from : KNOWN;
        if (ago >= KNOWN || of->moments[m].in_view[ago / 32] >> ago % 32 & 1)
            return TRUE;
    }
    return FALSE;
}

// The first step from this one on at which the game froze something, or `last`.
static unsigned next_frozen(const Lane *of, unsigned step, unsigned last) {
    for (unsigned i = 0; i < of->picture_count; ++i)
        if (of->pictures[i] >= step)
            last = min(last, of->pictures[i]);
    return last;
}

unsigned replay_cache_shows(unsigned part, unsigned step) {
    const Lane *of = lane_of(part, FILL);
    const unsigned froze = of && last_of(of) >= step ? frozen_before(of, step) : 0;
    // The game may show it later on too, until it freezes something else.
    return froze && in_view(of, max(froze + 1, step - min(step, REPLAY_REFLECTED)), next_frozen(of, step, max(step + 1, last_of(of)))) ? froze : 0;
}

static void stop_writing(const char *why) {
    if (writing)
        fprintf(stderr, "Podrace PC: replay cache: nothing more is added (%s)\n", why);
    writing = FALSE;
    store->given_up = TRUE;
}

// How much it may use. The launcher goes by what the computer has free.
static uint64_t most_bytes = 1024ull << 20;

// Whether one that is only for quicker jumps still fits in what this much of the run may use.
static BOOL affordable(unsigned frame) {
    const uint64_t used = (uint64_t)store->end * UNIT;
    return used < most_bytes / 4 + most_bytes / 4 * 3 * min(frame, store->total_frames) / max(store->total_frames, 1);
}

static void note_end(BOOL complete) {
    memory_file_write(&store->file, offsetof(Header, end), &(uint32_t[2]){store->end, complete}, 8);
}

static uint32_t views[KNOWN / 32];

// Steps that this doesn't get to see count as if something was in view.
static void note_view(unsigned frame) {
    static unsigned last;
    if (frame < last)
        last = 0;
    for (last = max(last, frame - min(frame, KNOWN)); last < frame; ++last) {
        for (unsigned i = ARRAYSIZE(views); --i;)
            views[i] = views[i] << 1 | views[i - 1] >> 31;
        views[0] = views[0] << 1 | (last + 1 < frame || replay_graphics_frozen());
    }
}

static void save(unsigned frame, int flag, uint32_t hash, BOOL needed) {
    static Change *changed;
    BYTE *changes = snapshot_changes(), page[PAGE];
    if (!changes || (!changed && !(changed = malloc(count * sizeof(*changed)))))
        return;
    uint32_t at;
    part_size = 0;
    kept_count = 0;
    Part *head = (Part *)extend(sizeof(*head), &at);
    unsigned n = 0;
    // Most are as at the last moment.
    Moment last = lane->moment_count ? lane->moments[lane->moment_count - 1] : (Moment){0};
    uint32_t mirrored = replay_graphics_mirrored(), mirror = last.mirror, exposures = last.exposures, sound = 0;
    GraphicsContent c;
    BOOL good = head && replay_graphics_keep(keep_asset);
    if (last.mirrored != mirrored)
        mirror = 0; // So if this one can't be read, the next moment tries again.
    good = good && (mirror || !replay_graphics_mirror(&c) || keep_content(&c, &mirror)) &&
           (!replay_graphics_exposures(&c) || keep_content(&c, &exposures));
    if (good && soft_sound_on()) {
        c = (GraphicsContent){0};
        c.data = replay_audio_keep(&c.size);
        c.key = pack_hash(c.data, c.size).low | 1;
        good = keep_content(&c, &sound);
    }
    for (unsigned i = 0; good && i < count; ++i) {
        uint32_t blob = known[i];
        if (i >= arena || changes[i] == 1) {
            const BYTE *from = layout[i].ptr;
            if (i >= arena && i < globals && own_from && own_from[i] != own_from[i + 1]) {
                from = memcpy(page, from, layout[i].size);
                swap_own(i, page, TRUE);
            }
            blob = known[i] = keep_page(i, from, layout[i].size);
            good = blob != 0;
        }
        if (blob != latest(i))
            changed[n++] = (Change){i, blob};
    }
    State *s = good ? (State *)extend(sizeof(*s) + (n + kept_count + frozen_count) * sizeof(Change), &at) : NULL;
    if (!s) {
        stop_writing("out of memory");
        return;
    }
    *s = (State){lane - store->lanes, frame, hash, n, kept_count, frozen_count, mirrored, mirror, exposures, sound,
                 needed ? WHY_NEEDED : 0, {0}, flag, replay_audio, replay_text};
    memcpy(s->in_view, views, sizeof(views));
    Change *to = (Change *)(s + 1);
    memcpy(to, changed, n * sizeof(Change));
    memcpy(to += n, kept, kept_count * sizeof(Change));
    for (to += kept_count; frozen_count;)
        *to++ = (Change){frozen[--frozen_count], 0};
    unsigned state = at, state_size = part_size - (at - store->end) * UNIT;
    extend(0, &at); // Fills up the last unit.
    head = (Part *)part;
    *head = (Part){PART, part_size / UNIT, state - store->end, state_size};
    if ((uint64_t)store->end * UNIT + part_size > most_bytes || !memory_file_write(&store->file, (uint64_t)store->end * UNIT, part, part_size)) {
        stop_writing("it's full");
        return;
    }
    if (!add_state(lane, (const State *)(part + (state - store->end) * UNIT), state_size)) {
        stop_writing("out of memory");
        return;
    }
    store->end += part_size / UNIT;
    note_end(FALSE);
    for (unsigned i = 0; i < arena; ++i)
        if (changes[i])
            changes[i] = 2;
}

// --- Reading along --------------------------------------------------------------------------------

static void forget_index(void) {
    for (Lane *l = store->lanes; l < store->lanes + LANES; ++l) {
        for (unsigned i = 0; l->versions && i < count; ++i)
            l->versions[i].count = 0;
        l->moment_count = l->picture_count = 0;
        if (l->asset_at)
            memset(l->asset_at, 0, l->asset_room * sizeof(*l->asset_at));
    }
    store->end = FIRST;
}

static Header expected(void) {
    unsigned size, objects;
    Header h = {.version = VERSION, .base = (DWORD)&__ImageBase, .arena_at = (DWORD)layout[0].ptr,
                .graphics_at = (DWORD)replay_graphics_memory(&size, &objects), .pages = count, .frames = store->total_frames, .end = FIRST};
    memcpy(h.magic, magic, sizeof(h.magic));
    return h;
}

static void close_store(void) {
    close_views(store);
    if (store->header)
        memory_file_unmap((const void *)store->header);
    store->header = NULL;
    memory_file_close(&store->file);
}

// One game writes it, in memory that nothing is in yet, or in its own. The others can't until it has.
static BOOL open_store(const WCHAR *place, BOOL write) {
    Header want = expected(), have;
    BOOL good = place ? memory_file_open(&store->file, place, write) : memory_file_make(&store->file, most_bytes);
    if (good && write)
        good = !memory_file_length(&store->file) && memory_file_write(&store->file, 0, &want, sizeof(want));
    good = good && memory_file_read(&store->file, 0, &have, sizeof(have)) && !memcmp(&have, &want, offsetof(Header, end)) &&
           have.end >= FIRST && (store->header = memory_file_map(&store->file, 0, sizeof(*store->header)));
    if (!good) {
        close_store();
        return FALSE;
    }
    writing = write;
    forget_index();
    return TRUE;
}

// With no one to read along with, this game keeps its own.
static void open_own(void) {
    close_store();
    lane = &store->lanes[FILL];
    if (use == CACHE_FILM) {
        store->given_up = TRUE;
        return;
    }
    own_file = TRUE;
    owns_known = FALSE;
    most_bytes = min(most_bytes, 1024ull << 20);
    replay_graphics_started(FALSE);
    store->fit = FITS; // There is no other game's in it.
    if (own_from)
        memset(own_from, 0, (count + 1) * sizeof(*own_from));
    own_count = 0;
    BYTE *changes = snapshot_changes();
    for (unsigned i = 0; changes && i < arena; ++i) {
        known[i] = ZERO_PAGE;
        changes[i] = changes[i] != 0; // Whatever was written has to be kept from here on.
    }
    if (!changes || !open_store(NULL, TRUE))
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
        const State *s = head.magic == PART && head.units && head.units <= until - from && head.state < head.units &&
                                 head.size >= sizeof(*s)
                             ? look(from + head.state, head.size)
                             : NULL;
        if (!s || s->lane >= LANES || !add_state(&store->lanes[s->lane], s, head.size)) {
            fprintf(stderr, "Podrace PC: replay cache: nothing more can be read after frame %u\n", last_of(&store->lanes[FILL]));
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
    stores[store_count++] = (Store){.path = path && *path ? _wcsdup(path) : NULL, .total_frames = frames};
    return TRUE;
}

BOOL replay_cache_install(unsigned part, CacheUse how) {
    char most[16];
    if (part >= store_count)
        return FALSE;
    store = home = &stores[part];
    lane = &store->lanes[FILL];
    use = how;
    if (GetEnvironmentVariableA("PODRACE_PC_REPLAY_MEMORY", most, sizeof(most)))
        most_bytes = (uint64_t)min(max(strtoul(most, NULL, 10), 16ul), 4000ul) << 20; // 2^28 units are 4 GiB.
    replay_graphics_source(find_asset);
    return replay_graphics_install() && replay_saves_install();
}

static BOOL start(void) {
    if (layout)
        return !store->given_up || lane->moment_count;
    BOOL good = make_layout() && (known = malloc(count * sizeof(*known))) && (full = calloc(count, sizeof(*full)));
    for (unsigned i = 0; good && i < store_count * LANES; ++i) {
        Lane *l = &stores[i / LANES].lanes[i % LANES];
        good = (l->versions = calloc(count, sizeof(*l->versions))) != NULL;
    }
    if (!good) {
        for (unsigned i = 0; i < store_count; ++i)
            stores[i].given_up = TRUE;
        return FALSE;
    }
    for (unsigned i = 0; i < count; ++i)
        known[i] = i < arena ? ZERO_PAGE : 0;
    SYSTEM_INFO system;
    GetSystemInfo(&system);
    // A view takes 24 MiB of addresses, of which the game usually has 4 GiB, and 2 GiB if its file couldn't be
    // changed (game-start.c).
    most_views = use != CACHE_FILM && (DWORD)system.lpMaximumApplicationAddress >= 0xc0000000 ? 40 : 10;
    if (use != CACHE_PREPARE)
        crew_install();
    if (!home->path)
        open_own();
    return !store->given_up;
}

static double fit_since; // When this game was found to fit.

static void follow(void) {
    static double alone_since;
    if (store->given_up || !store->path || (store == home && (own_file || (writing && store->fit == FITS))) ||
        (store != home && !owns_known))
        return;
    if (!memory_file_is_open(&store->file) && !open_store(store->path, FALSE)) {
        double now = pacing_now_ms();
        if (!alone_since)
            alone_since = now;
        // The one that prepares opens it first, unless there is none.
        if (store == home && (now - alone_since > 10000 || use == CACHE_FILM)) {
            fprintf(stderr, "Podrace PC: replay cache: no other game is preparing it\n");
            open_own();
        }
        return;
    }
    read_on();
    const Lane *filled = &store->lanes[FILL];
    if (store->fit != WAITING || !filled->moment_count)
        return;
    if (store != home) {
        store->fit = learn_owns() ? FITS : DIFFERS;
    } else if (opening.frame) {
        store->fit = filled->moments[0].frame == opening.frame && compare_opening() ? FITS : DIFFERS;
        fit_since = pacing_now_ms();
        if (store->fit == DIFFERS)
            open_own();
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

BOOL replay_cache_go(unsigned part, unsigned which) {
    if (!replay_cache_has(part) || !stores[part].lanes[which].moment_count)
        return FALSE;
    if (store != &stores[part]) // Nothing that is in place now is known to be in that one.
        memset(known, 0, count * sizeof(*known));
    if (lane != &stores[part].lanes[which] && !own_file)
        replay_graphics_forget();
    store = &stores[part];
    lane = &store->lanes[which];
    return TRUE;
}

void replay_cache_scout(void) {
    lane = &store->lanes[ROOMS];
    replay_graphics_keep_again();
}

BOOL replay_cache_scouting(void) { return lane == &store->lanes[ROOMS]; }

BOOL replay_cache_waiting(unsigned part) {
    const Store *other = part < store_count ? &stores[part] : NULL;
    return other && other->path && other->fit == WAITING && !other->given_up && !own_file &&
           (home->fit == WAITING || pacing_now_ms() < fit_since + 500);
}

BOOL replay_cache_has(unsigned part) { return lane_of(part, FILL) != NULL; }
BOOL replay_cache_complete(unsigned part) {
    const Store *of = part < store_count ? &stores[part] : NULL;
    return of && of->header && of->header->complete && of->fit == FITS && of->end == of->header->end;
}

void replay_cache_finish(void) {
    if (writing && lane->moment_count)
        note_end(TRUE);
}

// The first moment from there on.
static unsigned moment_from(const Lane *of, unsigned frame) {
    unsigned low = 0, high = of ? of->moment_count : 0;
    while (low < high) {
        unsigned mid = (low + high) / 2;
        if (of->moments[mid].frame < frame)
            low = mid + 1;
        else
            high = mid;
    }
    return low;
}

unsigned replay_cache_nearest(unsigned part, unsigned which, unsigned target) {
    const Lane *of = lane_of(part, which);
    unsigned next = !of ? 0 : target == UINT_MAX ? of->moment_count : moment_from(of, target + 1);
    return next ? of->moments[next - 1].frame : 0;
}

BOOL replay_cache_alone(void) { return own_file; }
unsigned replay_cache_last(void) { return store && store->fit == FITS ? last_of(&store->lanes[FILL]) : 0; }
unsigned replay_cache_first(unsigned part) {
    const Lane *of = lane_of(part, FILL);
    return of ? of->moments[0].frame : 0;
}

void replay_cache_step(unsigned frame, int flag, uint32_t hash, BOOL needed, BOOL hopped) {
    note_view(frame);
    if (!start() || !(needed || frame % REPLAY_CACHE_EVERY == 0))
        return;
    if ((writing && !store->given_up) || !opening.frame || use == CACHE_PREPARE)
        replay_saves_read();
    if (!opening.frame && !own_file && !note_opening(frame)) {
        store->given_up = TRUE;
        return;
    }
    if (use == CACHE_PREPARE && !memory_file_is_open(&store->file) && !store->given_up && !own_file) {
        if (!open_store(store->path, TRUE)) {
            fprintf(stderr, "Podrace PC: replay cache: there is no room to prepare it\n");
            replay_stop_now();
            return;
        }
        store->fit = FITS;
    }
    replay_cache_poll();
    if (own_file)
        lane = &store->lanes[hopped ? ROOMS : FILL];
    if (writing && !store->given_up && frame > last_of(lane) && (needed || replay_cache_due(frame)))
        save(frame, flag, hash, needed);
}

// What the threads that go to a moment share.
static struct {
    unsigned state;
    BYTE *changes;
    BOOL only_read;
    volatile LONG copied, failed;
} trip;

// Whether the game has this one in place already, so that nobody has to look at it.
static BOOL in_place(unsigned page, uint32_t blob) { return page < arena && trip.changes[page] != 1 && known[page] == blob; }

static void place_page(unsigned i, uint32_t blob, BYTE *page) {
    swap_own(i, page, FALSE);
    known[i] = blob;
    if (memcmp(layout[i].ptr, page, layout[i].size)) {
        memcpy(layout[i].ptr, page, layout[i].size);
        InterlockedIncrement(&trip.copied);
    }
    if (i < arena) {
        memcpy(snapshot_kept(i), page, PAGE);
        trip.changes[i] = 2;
    }
}

static void put_back(unsigned from, unsigned to) {
    BYTE page[PAGE];
    for (unsigned i = from; i < to; ++i) {
        uint32_t blob = version_at(lane, i, trip.state);
        if (in_place(i, blob))
            continue;
        if (!unpack_page(blob, page, layout[i].size))
            trip.failed = TRUE;
        else if (!trip.only_read)
            place_page(i, blob, page);
    }
}

static void put_back_others(void) {
    replay_saves_restored();
    replay_graphics_restored(TRUE);
}

// FALSE if it isn't there. A device that won't take it is lost, and comes here again once it's back.
static BOOL put_back_mirror(void) {
    const Moment *m = &lane->moments[trip.state];
    GraphicsContent reflected;
    if (m->mirror && !find_content(m->mirror, &reflected, TRUE))
        return FALSE;
    if (!replay_graphics_put_mirror(m->mirror ? m->mirrored : 0, &reflected))
        fprintf(stderr, "Podrace PC: replay cache: can't show what frame %u reflects\n", m->frame);
    return TRUE;
}

BOOL replay_cache_starts(unsigned part, unsigned after, unsigned until) {
    const Lane *of = lane_of(part, FILL);
    for (unsigned m = moment_from(of, after + 1); of && m < of->moment_count && of->moments[m].frame <= until; ++m)
        if (of->moments[m].why & WHY_NEEDED)
            return TRUE;
    return FALSE;
}

BOOL replay_cache_exposures(unsigned frame, GraphicsContent *c) {
    const unsigned at = moment_from(lane, frame);
    return lane->moment_count && find_content(lane->moments[min(at, lane->moment_count - 1)].exposures, c, TRUE);
}

static BOOL shiny_at(const Lane *of, unsigned at) { return at < of->moment_count && of->moments[at].mirrored == of->moments[at].frame; }
void replay_cache_shiny(unsigned part, unsigned frame, BOOL *before, BOOL *after) {
    const Lane *of = lane_of(part, FILL);
    const unsigned at = moment_from(of, frame);
    // It says nothing of what comes after its last one.
    *before = of && at && at < of->moment_count && shiny_at(of, at - 1);
    *after = of && shiny_at(of, at);
}

BOOL replay_cache_sound(GraphicsContent *c) {
    const uint32_t at = lane->moments[trip.state].sound;
    return at && find_content(at, c, TRUE);
}

uint32_t replay_cache_hash(unsigned frame) {
    const Lane *of = store && store->fit == FITS ? &store->lanes[FILL] : NULL;
    const unsigned at = moment_from(of, frame);
    return of && at < of->moment_count && of->moments[at].frame == frame ? of->moments[at].hash : 0;
}

BOOL replay_cache_load(unsigned frame, int *flag) {
    unsigned state = moment_from(lane, frame);
    BYTE *changes = snapshot_changes();
    if (store->fit != FITS || state == lane->moment_count || lane->moments[state].frame != frame || !changes)
        return FALSE;
    double began = pacing_now_ms();
    trip.state = state;
    trip.changes = changes;
    trip.copied = trip.failed = 0;
    replay_saves_restoring();
    share_views();
    crew_begin(put_back, globals, 64);
    put_back(globals, count);
    BOOL others = !trip.failed, mirror = FALSE;
    if (others) {
        put_back_others();
        mirror = put_back_mirror();
    }
    crew_finish();
    sharing = FALSE;
    // There may not have been room for everything they looked at. One at a time needs little.
    for (unsigned i = 0; (trip.failed || !mirror) && i < store_count; ++i)
        close_views(&stores[i]);
    if (trip.failed) {
        trip.failed = FALSE;
        put_back(0, count);
    }
    if (!others && !trip.failed)
        put_back_others();
    if (trip.failed || (!mirror && !put_back_mirror())) {
        // Part of it is in place already, so there is no way back from here.
        fprintf(stderr, "Podrace PC: replay cache: can't read frame %u\n", frame);
        replay_start_again();
    }
    snapshot_put_back();
    *flag = lane->moments[state].flag;
    replay_audio = lane->moments[state].audio;
    replay_text = lane->moments[state].text;
    fprintf(stderr, "Podrace PC: restored frame %u (%ld pages in %.1f ms, %s, up to frame %u of %u is ready, %u MiB)\n", frame, trip.copied,
            pacing_now_ms() - began, lane == &store->lanes[ROOMS] ? "a room's start" : "played", replay_cache_last(), store->total_frames,
            store->end / (1048576 / UNIT));
    return TRUE;
}

BOOL replay_cache_due(unsigned frame) {
    return writing && !store->given_up && lane == &store->lanes[FILL] && frame % REPLAY_CACHE_EVERY == 0 && affordable(frame);
}

BOOL replay_cache_ahead(double ms) {
    return store && replay_graphics_ahead(store->fit == FITS && !writing ? lane->asset_room : 0, ms);
}

void replay_cache_undone(void) {
    BYTE *changes = writing ? snapshot_changes() : NULL;
    for (unsigned i = 0; changes && layout && i < arena; ++i)
        changes[i] = changes[i] != 0;
}
