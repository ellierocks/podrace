// SPDX-License-Identifier: GPL-2.0-or-later
#include "ahead.h"
#include "asset-cache.h"
#include "code.h"
#include "pacing.h"
#include "replay.h"

#include <d3d9.h>

enum {
    ROOMS = 3, // ready at a time
    FILES = 96,
    TEXTURES = 512,
    SCENES = 8,
    ROOM_BYTES = 24 << 20,
    OTHERS = 64, // files from outside their room's folder
    SETTLED = 4, // frames in the same rooms, as a correction in co-op can go back to the one before
};

typedef struct {
    char path[120]; // in lower case, with backslashes
    uint32_t hash;
    DWORD size;
    BOOL there, wanted;
    const BYTE *data; // NULL when only its name is known
    const BYTE *at;   // where the game has it during a load
} File;

typedef struct {
    const File *file;
    DWORD start, size; // within the file
    IDirect3DTexture9 *made;
} Texture;

typedef struct {
    const File *file;
    DWORD size;
    IDirect3DVertexBuffer9 *made;
    BOOL tried;
} Vertices;

enum { EMPTY, ASKED, READ };
typedef struct {
    volatile LONG state;  // ASKED is for the reader, and the rest for the game's thread
    volatile LONG leave;  // the reader can stop, as the game has gone elsewhere
    int number;
    char folder[100], name[40];
    BYTE *memory;
    DWORD capacity;
    File files[FILES];
    unsigned count;
    BOOL whole; // everything in the folder is in the list
    Texture textures[TEXTURES];
    unsigned texture_count, next_texture, given;
    Vertices scenes[SCENES];
    unsigned scene_count;
} Room;

static Room rooms[ROOMS];
static BOOL hooked;
static HANDLE wake;

// What a load opened that isn't in its room's folder, such as a character. Ready from the second time on.
static struct {
    int room;
    char path[120];
} others[OTHERS];
static unsigned other_count;

// --- The reader -----------------------------------------------------------------------------------

static DWORD word(const File *f, DWORD at) {
    DWORD value = 0;
    if (f->size >= sizeof(value) && at <= f->size - sizeof(value))
        memcpy(&value, f->data + at, sizeof(value));
    return value;
}

static BOOL within(const File *f, DWORD start, DWORD size) { return start <= f->size && size <= f->size - start; }

// As the game's own loader (0x53b7b0) finds them. Anything odd is left to it.
enum { SCENE_BODY = 0x40, SCENE_TEXTURES = 0x08, SCENE_VERTICES = 0x14 };
static void find_textures(Room *r, const File *f) {
    DWORD list = SCENE_BODY + word(f, SCENE_TEXTURES), data = list + word(f, list) + 0xc;
    DWORD total = word(f, list + 4), count = word(f, list + 8);
    if (!within(f, data, total) || count > TEXTURES - r->texture_count)
        return;
    Texture *t = r->textures + r->texture_count;
    for (DWORD i = 0; i < count; ++i) {
        DWORD entry = list + 0x1c + i * 0x14;
        DWORD start = word(f, entry), end = i + 1 < count ? word(f, entry + 0x14) : total;
        if (start >= end || end > total)
            return;
        t[i] = (Texture){f, data + start, end - start, NULL};
    }
    r->texture_count += count;
}

static void find_vertices(Room *r, const File *f) {
    DWORD list = SCENE_BODY + word(f, SCENE_VERTICES), count = word(f, list), total = 0;
    if (!count || count > f->size / 0xc || r->scene_count == SCENES)
        return;
    for (DWORD i = 0; i < count; ++i) {
        DWORD size = word(f, list + 0x10 + i * 0xc);
        if (!within(f, list + word(f, list + 0x18 + i * 0xc), size) || size > f->size - total)
            return;
        total += size;
    }
    r->scenes[r->scene_count++] = (Vertices){f, total, NULL, FALSE};
}

static void list_files(Room *r, const char *below) {
    char path[MAX_PATH];
    WIN32_FIND_DATAA found;
    snprintf(path, sizeof(path), "%s%s*", r->folder, below);
    HANDLE search = FindFirstFileA(path, &found);
    if (search == INVALID_HANDLE_VALUE) {
        DWORD error = GetLastError();
        if (!below[0] || (error != ERROR_FILE_NOT_FOUND && error != ERROR_PATH_NOT_FOUND))
            r->whole = FALSE; // but not every room has scripts
        return;
    }
    do {
        if (found.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY)
            continue;
        File f = {.size = found.nFileSizeLow, .there = TRUE};
        snprintf(path, sizeof(path), "%s%s%s", r->folder, below, found.cFileName);
        if (r->count == FILES || !asset_normalize_path(path, f.path, sizeof(f.path), &f.hash)) {
            r->whole = FALSE;
            FindClose(search);
            return;
        }
        // Some folders also have the files of other rooms.
        f.wanted = below[0] || asset_path_has_prefix(found.cFileName, r->name);
        r->files[r->count++] = f;
    } while (FindNextFileA(search, &found));
    if (GetLastError() != ERROR_NO_MORE_FILES)
        r->whole = FALSE;
    FindClose(search);
}

// As the game does, to write as well. Then a file that it can't open isn't handed to it either.
static HANDLE open_as_game(const char *path) {
    return CreateFileA(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING,
                       FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN, NULL);
}

static void read_room(Room *r) {
    HANDLE open[FILES];
    unsigned first = r->count; // what it's known to need from elsewhere
    DWORD total = 0;
    r->whole = TRUE;
    list_files(r, "");
    list_files(r, "ai\\");
    for (unsigned i = 0; i < r->count; ++i) {
        File *f = &r->files[i];
        open[i] = INVALID_HANDLE_VALUE;
        if (!f->wanted || r->leave)
            continue;
        open[i] = open_as_game(f->path);
        if (i < first && open[i] != INVALID_HANDLE_VALUE) {
            f->there = TRUE;
            f->size = GetFileSize(open[i], NULL);
        }
        f->wanted = open[i] != INVALID_HANDLE_VALUE && f->size <= ROOM_BYTES - total;
        if (f->wanted)
            total += (f->size + 63) & ~63u;
    }
    if (total > r->capacity) {
        if (r->memory)
            VirtualFree(r->memory, 0, MEM_RELEASE);
        r->memory = VirtualAlloc(NULL, total, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        r->capacity = r->memory ? total : 0;
    }
    BYTE *to = r->memory;
    for (unsigned i = 0; i < r->count; ++i) {
        File *f = &r->files[i];
        DWORD got = 0;
        if (f->wanted && to && !r->leave) {
            if (ReadFile(open[i], to, f->size, &got, NULL) && got == f->size && GetFileSize(open[i], NULL) == got)
                f->data = to;
            to += (f->size + 63) & ~63u;
        }
        if (open[i] != INVALID_HANDLE_VALUE)
            CloseHandle(open[i]);
        if (f->data && asset_path_has_suffix(f->path, ".nup")) {
            find_textures(r, f);
            find_vertices(r, f);
        }
    }
}

static DWORD WINAPI reader(void *event) {
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    for (;;) {
        WaitForSingleObject(event, INFINITE);
        for (unsigned i = 0; i < ROOMS; ++i)
            if (InterlockedCompareExchange(&rooms[i].state, ASKED, ASKED) == ASKED) {
                read_room(&rooms[i]);
                InterlockedExchange(&rooms[i].state, READ);
            }
    }
}

// Not while this DLL is still being loaded: if that fails, Windows takes the thread's code away again.
static BOOL start_reader(void) {
    static BOOL tried;
    if (!hooked || tried)
        return wake != NULL;
    tried = TRUE;
    HANDLE event = CreateEventW(NULL, FALSE, FALSE, NULL);
    HANDLE thread = event ? CreateThread(NULL, 0, reader, event, 0, NULL) : NULL;
    if (thread) {
        CloseHandle(thread);
        wake = event;
    } else if (event) {
        CloseHandle(event);
    }
    return wake != NULL;
}

// --- Which rooms ----------------------------------------------------------------------------------

static const BYTE *room_entry(int room) { return (const BYTE *)0x76d0d8 + room * 0xa8; }

// The rooms that ask for another as the players move, in the functions at 0x24 of the game's room table, and which
// ones. The last of a level asks for its ending, or for its results in Free Play.
static const BYTE asks[][1 + ROOMS] = {
    {2, 3, 4},        {4, 5, 6, 2},     {9, 10, 8},       {10, 11, 9},      {11, 12, 13, 10}, {18, 19, 17},
    {19, 20, 18},     {20, 21, 22, 19}, {29, 30, 27},     {37, 38, 36},     {38, 39, 37},     {39, 40, 38},
    {40, 41, 39},     {41, 42, 43, 40}, {46, 47, 45},     {47, 48, 46},     {48, 49, 47},     {55, 56, 58},
    {56, 55, 54},     {57, 59, 61, 58}, {58, 57, 55},     {66, 67, 65},     {67, 68, 66},     {68, 69, 67},
    {69, 70, 68},     {70, 71, 69},     {73, 74, 75},     {81, 82, 83},     {89, 90, 94},     {90, 91, 89},
    {91, 92, 90},     {92, 93, 91},     {93, 95, 97, 92}, {94, 89, 88},     {101, 102, 100},  {102, 103, 101},
    {103, 104, 102},  {108, 109, 107},  {109, 110, 108},  {114, 115},       {120, 121, 122}};

// Those of them that aren't there yet.
static unsigned rooms_beside(const BYTE *world, int here, int loaded, int beside[ROOMS]) {
    const BYTE *level = *(const BYTE *const *)(world + 0x1ac);
    unsigned row = 0, found = 0;
    while (row < ARRAYSIZE(asks) && asks[row][0] != here)
        ++row;
    if (row == ARRAYSIZE(asks) || (level && level[0x32] & 8))
        return 0;
    for (unsigned i = 1; i <= ROOMS && asks[row][i]; ++i)
        if (asks[row][i] != loaded && (signed char)room_entry(asks[row][i])[0x44] == *(const int *)(world + 0x19c))
            beside[found++] = asks[row][i];
    return found;
}

// A file that the game keeps open would lose what's in it.
static BOOL in_use(const Room *r);

static void forget(Room *r) {
    for (unsigned i = 0; i < r->texture_count; ++i)
        if (r->textures[i].made)
            IDirect3DTexture9_Release(r->textures[i].made);
    for (unsigned i = 0; i < r->scene_count; ++i)
        if (r->scenes[i].made)
            IDirect3DVertexBuffer9_Release(r->scenes[i].made);
    r->texture_count = r->scene_count = r->next_texture = 0;
    r->state = EMPTY;
}

static void ask(Room *r, int room) {
    const char *const *text = (const char *const *)(room_entry(room) + 8);
    char folder[sizeof(r->folder)];
    int length = text[0] && text[1] ? snprintf(folder, sizeof(folder), "lego_data\\levels\\%s\\", text[0]) : 0;
    r->number = room;
    r->count = r->given = 0;
    r->leave = FALSE;
    if (length <= 0 || length >= (int)sizeof(folder) || strlen(text[1]) >= sizeof(r->name) ||
        !asset_normalize_path(folder, r->folder, sizeof(r->folder), NULL)) {
        r->whole = FALSE;
        r->state = READ; // with nothing in it, so that it isn't asked for again
        return;
    }
    strcpy(r->name, text[1]);
    for (unsigned i = 0; i < other_count && r->count < FILES / 2; ++i)
        if (others[i].room == room) {
            File f = {.wanted = TRUE};
            asset_normalize_path(others[i].path, f.path, sizeof(f.path), &f.hash);
            r->files[r->count++] = f;
        }
    InterlockedExchange(&r->state, ASKED);
    SetEvent(wake);
}

static void choose_rooms(void) {
    static int was_here = -1, was_loaded = -1;
    static unsigned same;
    const BYTE *world = *(const BYTE *const *)0x7731fc;
    if (!world)
        return;
    int here = *(const int *)(world + 0x190) ? *(const int *)(world + 0x198) : -1;
    int loaded = ((int (*)(const void *))0x451b60)(world), beside[ROOMS];
    same = here == was_here && loaded == was_loaded ? same + 1 : 0;
    was_here = here;
    was_loaded = loaded;
    if (same < SETTLED)
        return;
    unsigned count = rooms_beside(world, here, loaded, beside);
    for (unsigned i = 0; i < ROOMS; ++i) {
        Room *r = &rooms[i];
        unsigned at = 0;
        while (at < count && beside[at] != r->number)
            ++at;
        LONG state = InterlockedCompareExchange(&r->state, EMPTY, EMPTY);
        if (state == EMPTY)
            continue;
        if (at == count || r->leave) {
            r->leave = TRUE;
            if (state == READ && !in_use(r))
                forget(r);
        } else {
            beside[at] = -1;
        }
    }
    for (unsigned at = 0, i = 0; at < count; ++at) {
        while (beside[at] >= 0 && i < ROOMS && rooms[i].state != EMPTY)
            ++i;
        if (beside[at] >= 0 && i < ROOMS)
            ask(&rooms[i], beside[at]);
    }
}

// The game asks for a room on the step that takes the players past a line, which is between the first two points of
// a path in the room, or into another part of it. It looks at the place between them (0x418140).
static BOOL between_players(float place[3], BOOL joined) {
    float players = 0.0f;
    memset(place, 0, 3 * sizeof(*place));
    for (unsigned i = 0; i < 2; ++i) {
        const BYTE *player = ((const BYTE *const *)0x78b294)[i];
        if (!player || !(joined || player[0x204] & 0x80))
            continue;
        for (unsigned axis = 0; axis < 3; ++axis)
            place[axis] += ((const float *)(player + 0x68))[axis];
        ++players;
    }
    for (unsigned axis = 0; axis < 3 && players; ++axis)
        place[axis] /= players;
    return players != 0.0f;
}

// As 0x443ee0.
static BOOL past_line(const BYTE *world, const float place[3]) {
    const BYTE *path = *(const BYTE *const *)(world + 0x1974);
    const float *a = path ? *(const float *const *)(path + 8) : NULL;
    return a && (place[0] - a[0]) * (a[5] - a[2]) + (place[2] - a[2]) * (a[0] - a[3]) < 0.0f;
}

// The rooms that go by parts, and which of those are on one side: these, and one more of them below or above a place
// along it.
static const struct {
    BYTE room, split;
    WORD parts;
    float below, above;
} by_part[] = {{2, 255, 1 << 3 | 3 << 7, 0.0f, 0.0f}, {89, 2, 0xf << 5, 8.125f, 0.0f},
               {90, 6, 1 << 5, 0.0f, 2.5f},           {92, 2, 0, 5.25f, 0.0f},
               {109, 255, 0xf << 10, 0.0f, 0.0f},     {120, 255, 1 << 3, 0.0f, 0.0f}};

static BOOL in_part(const BYTE *world, const float place[3]) {
    const int here = *(const int *)(world + 0x198);
    unsigned i = 0;
    while (i < ARRAYSIZE(by_part) && by_part[i].room != here)
        ++i;
    const void *parts = *(const void *const *)(world + 0x2dc);
    if (i == ARRAYSIZE(by_part) || !parts)
        return FALSE;
    // The game's own search also writes here, which no step may notice.
    static const struct {
        void *at;
        DWORD size;
    } written[] = {{(void *)0x775fb4, 4}, {(void *)0x79bac0, 0x18}, {(void *)0x338fb00, 0x110}};
    BYTE kept[0x12c], *to = kept, found[0x38];
    for (unsigned w = 0; w < ARRAYSIZE(written); to += written[w++].size)
        memcpy(to, written[w].at, written[w].size);
    ((void (*)(const void *, const float *, int, int, BYTE *))0x4a9a40)(parts, place, -1, -1, found);
    to = kept;
    for (unsigned w = 0; w < ARRAYSIZE(written); to += written[w++].size)
        memcpy(written[w].at, to, written[w].size);
    if (found[1] == 0xff) // outside all of them
        return FALSE;
    float along;
    memcpy(&along, found + 0x2c, sizeof(along));
    if (found[1] == by_part[i].split)
        return by_part[i].below ? along < by_part[i].below : along > by_part[i].above;
    return found[1] < 16 && by_part[i].parts >> found[1] & 1 && (here != 120 || found[0x2a] == 1);
}

static int side(const BYTE *world, const float place[3]) {
    return past_line(world, place) | in_part(world, place) << 1;
}

BOOL ahead_crossing(void) {
    static const BYTE *was_in;
    static int was_room, was_side;
    static float was[3];
    const BYTE *world = *(const BYTE *const *)0x7731fc;
    float now[3], next[3];
    if (!wake || !world || *(const int *)0x772438 != -1 || !between_players(now, FALSE)) { // or it's leaving the level
        was_in = NULL;
        return FALSE;
    }
    int room = *(const int *)(world + 0x198), now_side = side(world, now);
    // Half a step further, for someone who is speeding up.
    for (unsigned axis = 0; axis < 3; ++axis)
        next[axis] = now[axis] + (now[axis] - was[axis]) * 1.5f;
    BOOL crossing = world == was_in && room == was_room && (now_side != was_side || side(world, next) != now_side);
    // After START, a player joins once their character is in sight, or when this runs out. That moves the middle at once.
    if (*(const float *)0x792be4 > 0.0f && between_players(next, TRUE) && side(world, next) != now_side)
        crossing = TRUE;
    was_in = world;
    was_room = room;
    was_side = now_side;
    memcpy(was, now, sizeof(was));
    return crossing;
}

// --- Textures and vertices ------------------------------------------------------------------------

typedef void (*MakeTexture)(const BYTE *, DWORD, IDirect3DTexture9 **);
typedef void (*MakeVertices)(DWORD size, DWORD usage, DWORD fvf, DWORD pool, IDirect3DVertexBuffer9 **);
#define game_texture ((MakeTexture)0x527950)
#define game_vertices ((MakeVertices)0x5260e0)

static void make_vertices(Vertices *v) {
    DWORD list = SCENE_BODY + word(v->file, SCENE_VERTICES);
    BYTE *to;
    v->tried = TRUE;
    game_vertices(v->size, 0, 0, D3DPOOL_MANAGED, &v->made);
    // The game writes the same again. By then the driver has the memory.
    if (!v->made || IDirect3DVertexBuffer9_Lock(v->made, 0, 0, (void **)&to, 0) < 0)
        return;
    for (DWORD i = 0, count = word(v->file, list); i < count; ++i) {
        DWORD entry = list + 0x10 + i * 0xc, size = word(v->file, entry);
        memcpy(to, v->file->data + list + word(v->file, entry + 8), size);
        to += size;
    }
    IDirect3DVertexBuffer9_Unlock(v->made);
}

static BOOL make_next(Room *r) {
    for (unsigned i = 0; i < r->scene_count; ++i)
        if (!r->scenes[i].tried) {
            make_vertices(&r->scenes[i]);
            return TRUE;
        }
    if (r->next_texture == r->texture_count)
        return FALSE;
    Texture *t = &r->textures[r->next_texture++];
    game_texture(t->file->data + t->start, t->size, &t->made);
    if (t->made)
        IDirect3DTexture9_PreLoad(t->made); // otherwise it's sent when it's first drawn
    return TRUE;
}

static char report[160];
void ahead_idle(double left_ms, double most_ms) {
    const double spare = 2.0;
    static double longest = 1.0;
    if (!start_reader())
        return;
    if (report[0] && left_ms > 5.0) {
        fputs(report, stderr);
        fflush(stderr);
        report[0] = '\0';
        return;
    }
    choose_rooms();
    if (replay_playing()) // it has textures of its own
        return;
    // A big texture from a mod can take longer than this has. Then only go on with that much time, or after a while.
    longest *= 0.99;
    double start = pacing_now_ms(), now = start;
    for (unsigned i = 0; i < ROOMS; ++i) {
        if (InterlockedCompareExchange(&rooms[i].state, READ, READ) != READ)
            continue;
        while (now - start < most_ms && left_ms - (now - start) > spare + longest) {
            double before = now;
            if (!make_next(&rooms[i]))
                break;
            now = pacing_now_ms();
            longest = fmax(longest, now - before);
        }
    }
}

// --- Loads ----------------------------------------------------------------------------------------

static int asked_for = -1; // the room that's being loaded
static Room *loading;      // and what's ready of it
static DWORD load_thread;
static unsigned textures_asked, files_asked, files_given;
static double load_began;

void ahead_load_began(void) {
    load_began = pacing_now_ms();
    load_thread = GetCurrentThreadId();
    asked_for = wake ? *(const int *)0x3295bd0 : -1;
    textures_asked = files_asked = files_given = 0;
    for (unsigned i = 0; i < ROOMS && asked_for >= 0; ++i)
        if (rooms[i].number == asked_for && InterlockedCompareExchange(&rooms[i].state, READ, READ) == READ)
            loading = &rooms[i];
}

void ahead_load_ended(void) {
    if (asked_for >= 0)
        snprintf(report, sizeof(report), "Podrace PC: streamed room=%d ms=%.2f files=%u/%u textures=%u/%u\n", asked_for,
                 pacing_now_ms() - load_began, files_given, files_asked, loading ? loading->given : 0, textures_asked);
    if (loading)
        loading->leave = TRUE; // the game has it now
    asked_for = -1;
    loading = NULL;
}

static BOOL in_load(void) { return asked_for >= 0 && GetCurrentThreadId() == load_thread; }

static void take_texture(const BYTE *data, DWORD size, IDirect3DTexture9 **out) {
    Room *r = loading;
    textures_asked += asked_for >= 0;
    for (unsigned i = 0; r && i < r->texture_count; ++i) {
        Texture *t = &r->textures[(r->given + i) % r->texture_count];
        if (t->made && t->file->at && data == t->file->at + t->start && size == t->size) {
            *out = t->made;
            t->made = NULL;
            ++r->given;
            return;
        }
    }
    game_texture(data, size, out);
}

static void take_vertices(DWORD size, DWORD usage, DWORD fvf, DWORD pool, IDirect3DVertexBuffer9 **out) {
    for (unsigned i = 0; loading && i < loading->scene_count; ++i) {
        Vertices *v = &loading->scenes[i];
        if (v->made && v->file->at && size == v->size) {
            *out = v->made;
            v->made = NULL;
            return;
        }
    }
    game_vertices(size, usage, fvf, pool, out);
}

// The game's files are places in a table of 64. It takes the size of one past the 17th in another way.
enum { GAME_FILES = 17 };
#define game_files ((void **)0x2f53a10)
typedef struct {
    File *file;
    DWORD at;
} Open;
static Open opened[GAME_FILES];

static int (*open_stock)(const char *, int);
static int (*close_stock)(int);
static int (*read_stock)(int, void *, int);
static int (*seek_stock)(int, int, int);

static Open *ours(int file) {
    Open *o = game_files[file];
    return o >= opened && o < opened + GAME_FILES ? o : NULL;
}

static BOOL in_use(const Room *r) {
    for (int i = 0; i < GAME_FILES; ++i)
        if (game_files[i] == &opened[i] && opened[i].file >= r->files && opened[i].file < r->files + FILES)
            return TRUE;
    return FALSE;
}

static File *find(const char *path, char *name, size_t size) {
    uint32_t hash;
    if (!asset_normalize_path(path, name, size, &hash)) {
        name[0] = '\0';
        return NULL;
    }
    for (unsigned i = 0; loading && i < loading->count; ++i)
        if (loading->files[i].hash == hash && !strcmp(loading->files[i].path, name))
            return &loading->files[i];
    return NULL;
}

// For the next time that this room is made ready.
static void remember(const char *name) {
    const char *const *text = (const char *const *)(room_entry(asked_for) + 8);
    char folder[sizeof(others->path)];
    if (strlen(name) >= sizeof(others->path) || other_count == OTHERS || !text[0])
        return;
    snprintf(folder, sizeof(folder), "lego_data\\levels\\%s\\", text[0]);
    if (asset_path_has_prefix(name, folder))
        return;
    for (unsigned i = 0; i < other_count; ++i)
        if (others[i].room == asked_for && !strcmp(others[i].path, name))
            return;
    others[other_count].room = asked_for;
    strcpy(others[other_count++].path, name);
}

static int open_file(const char *path, int mode) {
    char name[ASSET_CACHE_PATH_MAX];
    if (mode || !in_load())
        return open_stock(path, mode);
    File *f = find(path, name, sizeof(name));
    ++files_asked;
    for (int i = 0; f && f->data && i < GAME_FILES; ++i)
        if (!game_files[i]) {
            opened[i] = (Open){f, 0};
            game_files[i] = &opened[i];
            ++files_given;
            return i;
        }
    int file = open_stock(path, mode);
    if (file >= 0 && !f && name[0])
        remember(name);
    return file;
}

static int close_file(int file) {
    if (!ours(file))
        return close_stock(file);
    game_files[file] = NULL;
    return 0;
}

static int read_file(int file, void *to, int size) {
    Open *o = ours(file);
    if (!o)
        return read_stock(file, to, size);
    DWORD left = o->at < o->file->size ? o->file->size - o->at : 0, count = min((DWORD)size, left);
    if (!o->at && count == o->file->size)
        o->file->at = to;
    memcpy(to, o->file->data + o->at, count);
    o->at += count;
    return count;
}

static int seek_file(int file, int offset, int from) {
    Open *o = ours(file);
    if (!o)
        return seek_stock(file, offset, from);
    LONGLONG to = (LONGLONG)offset + (from == 1 ? o->at : from == 2 ? o->file->size : 0);
    if (to >= 0)
        o->at = (DWORD)to;
    return o->at;
}

// The game looks whether a file is there before it opens it.
static DWORD WINAPI attributes(const char *path) {
    char name[ASSET_CACHE_PATH_MAX];
    if (!in_load() || !loading)
        return GetFileAttributesA(path);
    const File *f = find(path, name, sizeof(name));
    if (f && f->there)
        return FILE_ATTRIBUTE_NORMAL;
    size_t folder = strlen(loading->folder);
    if (loading->whole && !strncmp(name, loading->folder, folder)) {
        const char *rest = name + folder;
        if (!strncmp(rest, "ai\\", 3))
            rest += 3;
        if (strchr(rest, '.') && !strchr(rest, '\\')) {
            SetLastError(ERROR_FILE_NOT_FOUND);
            return INVALID_FILE_ATTRIBUTES;
        }
    }
    return GetFileAttributesA(path);
}

BOOL ahead_install(void) {
    static const BYTE open_start[] = {0x55, 0x8b, 0xec, 0x83, 0xec, 0x0c};
    static const BYTE close_start[] = {0x55, 0x8b, 0xec, 0x51, 0x8b, 0x45, 0x08};
    static const BYTE seek_start[] = {0x55, 0x8b, 0xec, 0x51, 0x83, 0x7d, 0x10, 0x00};
    static const BYTE call[] = {0xff, 0x15, 0x98, 0x60, 0x64, 0x00};
    BYTE ours_instead[sizeof(call)] = {0xe8, [5] = 0x90};
    DWORD delta = (DWORD)attributes - (0x4fad68 + 5);
    memcpy(ours_instead + 1, &delta, sizeof(delta));
    if (!(open_stock = wrap(0x4fafe0, open_start, sizeof(open_start), open_file)) ||
        !(close_stock = wrap(0x4fb060, close_start, sizeof(close_start), close_file)) ||
        !(read_stock = wrap(0x4fb090, close_start, sizeof(close_start), read_file)) ||
        !(seek_stock = wrap(0x4fb0f0, seek_start, sizeof(seek_start), seek_file)) ||
        !patch(0x4fad68, call, ours_instead, sizeof(call)) || !redirect((BYTE *)0x53bf14, 0x527950, take_texture) ||
        !redirect((BYTE *)0x53bf64, 0x527950, take_texture) || !redirect((BYTE *)0x53b93e, 0x5260e0, take_vertices))
        return FALSE;
    return hooked = TRUE;
}
