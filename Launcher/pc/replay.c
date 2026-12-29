// SPDX-License-Identifier: GPL-2.0-or-later
// Plays a PC replay back with fast unseen seeking, cross-room jumps, local checkpoints, speed
// control, single-frame stepping, and strict hash verification when played unseeked.
#include "replay.h"
#include "crash.h"
#include "mods.h"
#include "movie.h"
#include "pacing.h"
#include "pad-word.h"
#include "present.h"
#include "repair.h"
#include "replay-ui.h"
#include "replay-cache.h"
#include "replay-graphics.h"
#include "replay-audio.h"
#include "snapshot.h"
#include "tour.h"
#include "video.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum {
    DESYNC_WORDS = 6,
    MAX_DESYNCS = 64,
    DRAG_STEPS = 120,
    STEP_PRECAPTURE = 16,         // Keep last 16 frames in snapshot ring for instant ',' step-back
    SPEED_COUNT = 6,
    DEFAULT_SPEED_INDEX = 2,      // 1.0x
};
enum { VERIFIED = 0, FAILED = 5, CORRECTED = 6 }; // Process exit codes.
enum { REPLAY_SEEK_MAGIC = 0x50000000u };         // Handled by runner.c to restart at an earlier room.

static const double replay_speeds[SPEED_COUNT] = {0.25, 0.5, 1.0, 2.0, 4.0, 8.0};

const uintptr_t replay_seeds[ROOM_SEEDS] = {0x76b024, 0x77a51c, 0x77a624, 0x789db0, 0x798d5c, 0x2c1b588};

static void say(const char *format, ...) {
    va_list args;
    va_start(args, format);
    fputs("Podrace PC: ", stderr);
    vfprintf(stderr, format, args);
    fputc('\n', stderr);
    fflush(stderr);
    va_end(args);
}

void tell_launcher(const char *status, const char *format, ...) {
    char detail[320], line[400];
    va_list args;
    va_start(args, format);
    vsnprintf(detail, sizeof(detail), format, args);
    va_end(args);
    snprintf(line, sizeof(line), "lk {\"status\":\"%s\",\"detail\":\"%s\"}\n", status, detail);
    HANDLE out = GetStdHandle(STD_OUTPUT_HANDLE);
    DWORD written;
    if (out && out != INVALID_HANDLE_VALUE)
        WriteFile(out, line, (DWORD)strlen(line), &written, NULL);
}

static BOOL env_flag(const WCHAR *var) {
    WCHAR buf[8] = {0};
    DWORD n = GetEnvironmentVariableW(var, buf, (DWORD)(sizeof(buf) / sizeof(buf[0])));
    return n > 0 && buf[0] != L'\0' && buf[0] != L'0';
}

static BOOL resolve_env_path(const WCHAR *var, WCHAR *out, DWORD cap) {
    WCHAR raw[4096];
    DWORD n = GetEnvironmentVariableW(var, raw, (DWORD)(sizeof(raw) / sizeof(raw[0])));
    if (!n || n >= (DWORD)(sizeof(raw) / sizeof(raw[0])))
        return FALSE;
    BOOL wine = GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "wine_get_version") != NULL;
    if (wine && raw[0] == L'/') {
        if (n + 3 > cap)
            return FALSE;
        out[0] = L'Z';
        out[1] = L':';
        for (DWORD i = 0; i <= n; ++i)
            out[2 + i] = raw[i] == L'/' ? L'\\' : raw[i];
        return TRUE;
    }
    if (n + 1 > cap)
        return FALSE;
    memcpy(out, raw, (n + 1) * sizeof(WCHAR));
    return TRUE;
}

const char *replay_level_name(int32_t level) {
    if (level >= 0 && level <= 6) return "Negotiations";
    if (level >= 7 && level <= 13) return "Invasion of Naboo";
    if (level >= 14 && level <= 22) return "Escape from Naboo";
    if (level >= 23 && level <= 32) return "Mos Espa Podrace";
    if (level >= 33 && level <= 43) return "Retake Theed Palace";
    if (level >= 44 && level <= 50) return "Darth Maul";
    if (level == 51) return "Episode I Ending";
    if (level >= 52 && level <= 61) return "Discovery on Kamino";
    if (level >= 62 && level <= 71) return "Droid Factory";
    if (level >= 72 && level <= 75) return "Jedi Battle";
    if (level >= 76 && level <= 78) return "Gunship Cavalry";
    if (level >= 79 && level <= 83) return "Count Dooku";
    if (level == 84 || level == 85) return "Episode II Ending";
    if (level >= 86 && level <= 87) return "Battle over Coruscant";
    if (level >= 88 && level <= 97) return "Chancellor in Peril";
    if (level >= 98 && level <= 99) return "General Grievous";
    if (level >= 100 && level <= 104) return "Defense of Kashyyyk";
    if (level >= 105 && level <= 110) return "Ruin of the Jedi";
    if (level >= 111 && level <= 115) return "Darth Vader";
    if (level >= 116 && level <= 118) return "Episode III Ending";
    if (level >= 119 && level <= 122) return "Bonus";
    if (level == 123) return "Dexter's Diner";
    if (level == 124) return "Title";
    if (level == 125) return "Credits";
    return NULL;
}

uint32_t game_state(uint32_t words[STATE_WORDS]) {
    struct {
        uint32_t level, cutscene, menu, paused, first_seed, nu_seed;
        struct {
            uint32_t flags, action, health;
            float position[3];
        } player[2];
    } state = {
        .level = (uint32_t)-1,
        .cutscene = *(DWORD *)0x32a02e8,
        .menu = *(DWORD *)0x77b248,
        .paused = *(DWORD *)0x78b348,
        .first_seed = *(DWORD *)0x76b024,
        .nu_seed = *(DWORD *)0x2c1b588,
    };
    _Static_assert(sizeof(state) == STATE_WORDS * 4, "The hash must not include padding");
    BYTE *level = *(BYTE **)0x7731fc;
    if (level)
        state.level = *(DWORD *)(level + 0x198);
    for (unsigned i = 0; i < 2; ++i) {
        BYTE *player = ((BYTE **)0x78b2b4)[i];
        if (level && player) {
            state.player[i].flags = *(DWORD *)(player + 0x204);
            state.player[i].action = *(DWORD *)(player + 0xf14);
            state.player[i].health = 0x10000u | *(WORD *)(player + 0x1070);
            memcpy(state.player[i].position, player + 0x68, sizeof(state.player[i].position));
        }
    }
    memcpy(words, &state, sizeof(state));
    uint32_t hash = 2166136261u;
    for (unsigned i = 0; i < sizeof(state); ++i)
        hash = (hash ^ ((const BYTE *)&state)[i]) * 16777619u; // FNV-1a.
    return mods_hash(hash);
}

// --- The file ------------------------------------------------------------------------------------

typedef struct {
    uint32_t frame, hash;
    const uint8_t *words; // The state it's the hash of, or NULL.
} Check;

typedef struct {
    StateHead head;
    const uint8_t *data; // Points into file_data.
} State;

// A run is one recording for each time the game was started.
typedef struct {
    WCHAR *path, *cache;
    uint32_t offset; // Of its frames in the whole run.
    uint8_t *file_data;
    PadWord (*pads)[2];
    Check *checks;
    State *states;
    const uint8_t **rooms;
    uint32_t frame_count, check_count, state_count, room_count;
    uint32_t pads_room, checks_room, states_room, rooms_room;
    uint32_t desyncs[MAX_DESYNCS][DESYNC_WORDS];
    unsigned desync_count;
    char note[200];
    BOOL loaded, empty;
    uint32_t movie, movie_end; // The frames that the Nvidia movie took, up to `movie_end`. 0 if it didn't play.
    uint32_t summarized;       // The checks that have what they are the hash of.
} Recording;
static Recording *parts, *rec; // rec: the one that is played now.
static unsigned part_count;

// A run that someone else is still playing (PODRACE_PC_REPLAY_LIVE). Its launcher adds to the file as the
// run comes in, and this game plays as close behind as it can without having to stop.
enum {
    LIVE_LATE = 30,        // What a recording says about a frame can come a little after its inputs.
    LIVE_BEHIND = 90,      // Inputs to have before playing on, so that one late message doesn't stop it.
    LIVE_TOO_FAR = 5 * 60, // This much more, and it skips ahead.
};
static struct {
    BOOL on, over;        // over: nothing is added any more.
    volatile LONG closed; // The launcher says so, as a run that was cut short has no FOOTER.
    HANDLE file;
    uint8_t *bytes; // What was read and not used yet.
    size_t room;
    PodpReader reader;
    uint32_t batch; // The frames before the last FRAMES chunk, which the chunks after it can still change.
    double next_look, waiting; // waiting: since when, or 0.
} live;

static ReplayMarker *markers;
static ReplayRoom *room_splits;
static uint32_t marker_count, room_split_count;
// When some of the run's frames began, in ms. Those between follow at 60 a second.
typedef struct {
    uint32_t frame, ms;
} Tick;
static Tick *clock_ticks;
static uint32_t tick_count, ticks_room;
static uint32_t markers_room, room_splits_room;

static BOOL grow(void *array, uint32_t *room, uint32_t need, size_t size) {
    if (need <= *room)
        return TRUE;
    uint32_t next = *room ? *room : 256;
    while (next < need)
        next *= 2;
    void *mem = realloc(*(void **)array, next * size);
    if (!mem)
        return FALSE;
    *(void **)array = mem;
    *room = next;
    return TRUE;
}

static uint32_t *marker_index;
static uint32_t marker_index_cap;

static uint32_t marker_hash(uint32_t frame_at, uint8_t kind, int32_t value) {
    uint32_t h = frame_at * 2654435761u ^ ((uint32_t)kind * 40503u) ^ ((uint32_t)value * 2246822519u);
    return h ^ (h >> 16);
}

static BOOL marker_index_grow(uint32_t need) {
    uint32_t cap = marker_index_cap ? marker_index_cap : 256;
    while (cap < need)
        cap *= 2;
    uint32_t *next = calloc(cap, sizeof(*next));
    if (!next)
        return FALSE;
    uint32_t mask = cap - 1;
    for (uint32_t i = 0; i < marker_count; ++i) {
        uint32_t slot = marker_hash(markers[i].frame, markers[i].kind, markers[i].value) & mask;
        while (next[slot])
            slot = (slot + 1) & mask;
        next[slot] = i + 1;
    }
    free(marker_index);
    marker_index = next;
    marker_index_cap = cap;
    return TRUE;
}

static void add_marker(uint32_t frame_at, uint8_t kind, int32_t value) {
    if ((marker_count + 1) * 2 > marker_index_cap && !marker_index_grow((marker_count + 1) * 2))
        return;
    uint32_t mask = marker_index_cap - 1;
    uint32_t slot = marker_hash(frame_at, kind, value) & mask;
    while (marker_index[slot]) {
        const ReplayMarker *m = &markers[marker_index[slot] - 1];
        if (m->frame == frame_at && m->kind == kind && m->value == value)
            return;
        slot = (slot + 1) & mask;
    }
    if (!grow(&markers, &markers_room, marker_count + 1, sizeof(*markers)))
        return;
    markers[marker_count++] = (ReplayMarker){frame_at, kind, value};
    marker_index[slot] = marker_count;
}

static int compare_markers(const void *a, const void *b) {
    const ReplayMarker *ma = a, *mb = b;
    if (ma->frame != mb->frame)
        return ma->frame < mb->frame ? -1 : 1;
    if (ma->kind != mb->kind)
        return (int)ma->kind - (int)mb->kind;
    return ma->value < mb->value ? -1 : ma->value > mb->value ? 1 : 0;
}

static BOOL load_frames(const PodpChunk *c) {
    if (c->size < 8)
        return FALSE;
    uint32_t first = get_u32(c->data), frames = get_u16(c->data + 4), hashes = get_u16(c->data + 6);
    if (c->size != 8 + frames * 4 + hashes * 8 || first != rec->frame_count + 1 ||
        !grow(&rec->pads, &rec->pads_room, rec->frame_count + frames, sizeof(*rec->pads)) ||
        !grow(&rec->checks, &rec->checks_room, rec->check_count + hashes, sizeof(*rec->checks)))
        return FALSE;
    const uint8_t *p = c->data + 8;
    for (uint32_t i = 0; i < frames; ++i, p += 4) {
        PadWord *pad = rec->pads[rec->frame_count + i];
        pad[0] = get_u16(p);
        pad[1] = get_u16(p + 2);
        if (!pad_valid(pad[0]) || !pad_valid(pad[1]))
            return FALSE;
    }
    rec->frame_count += frames;
    for (uint32_t i = 0; i < hashes; ++i, p += 8) {
        uint32_t f = get_u32(p);
        if (f >= first && f <= rec->frame_count &&
            (!rec->check_count || f > rec->checks[rec->check_count - 1].frame))
            rec->checks[rec->check_count++] = (Check){f, get_u32(p + 4), NULL};
    }
    return TRUE;
}

static BOOL load_switches(const PodpChunk *c) {
    for (uint32_t i = 0; i + 5 <= c->size; i += 5) {
        uint32_t f = get_u32(c->data + i), held = c->data[i + 4];
        if (!f || f > rec->frame_count || held > 15)
            return FALSE;
        rec->pads[f - 1][0] |= (held & 3) << 16;
        rec->pads[f - 1][1] |= held >> 2 << 16;
    }
    return TRUE;
}

// The exact stick positions for frames of the FRAMES chunk before, which only has the nearest cell.
static BOOL load_sticks(const PodpChunk *c) {
    if (c->size % 8)
        return FALSE;
    for (uint32_t i = 0; i < c->size; i += 8) {
        uint32_t f = get_u32(c->data + i);
        if (!f || f > rec->frame_count)
            return FALSE;
        for (unsigned p = 0; p < 2; ++p) {
            unsigned x = c->data[i + 4 + p * 2], y = c->data[i + 5 + p * 2];
            if (x == 128 && y == 128)
                continue;
            PadWord word = pad_bytes(x, y);
            if (!pad_valid(word))
                return FALSE;
            rec->pads[f - 1][p] = (rec->pads[f - 1][p] & PAD_BUTTONS) | word;
        }
    }
    return TRUE;
}

static void load_summary(const PodpChunk *c) {
    static uint32_t last_level = (uint32_t)-1;
    static BOOL last_paused = FALSE;
    uint32_t at = rec->summarized;
    for (uint32_t i = 0; i + SUMMARY_BYTES <= c->size; i += SUMMARY_BYTES) {
        uint32_t f = get_u32(c->data + i);
        uint32_t lvl = get_u32(c->data + i + 8);
        BOOL paused = get_u32(c->data + i + 20) != 0;
        if (lvl != (uint32_t)-1 && lvl != last_level) {
            last_level = lvl;
            add_marker(f, REPLAY_MARKER_LEVEL, (int32_t)lvl);
        }
        if (paused && !last_paused)
            add_marker(f, REPLAY_MARKER_PAUSE, 0);
        last_paused = paused;
        while (at < rec->check_count && rec->checks[at].frame < f)
            ++at;
        if (at < rec->check_count && rec->checks[at].frame == f)
            rec->checks[at].words = c->data + i + 8;
    }
    rec->summarized = at;
}

enum { WHOLE, STOPS_EARLY, DAMAGED };

static int load_chunks(PodpReader *r) {
    PodpChunk c;
    while (podp_next(r, &c)) {
        StateHead head;
        if (live.on && c.tag == PODP_STATE)
            continue; // Watchers don't get these.
        if (live.on && (c.tag == PODP_SUMMARY || c.tag == PODP_ROOM)) {
            // These are looked at later, and what was read makes room for more.
            uint8_t *kept = malloc(max(c.size, 1));
            if (!kept)
                return DAMAGED;
            c.data = memcpy(kept, c.data, c.size);
        }
        if (c.tag == PODP_FOOTER)
            return c.size >= 4 && get_u32(c.data) == rec->frame_count ? WHOLE : DAMAGED;
        if (c.tag == PODP_FRAMES) {
            live.batch = rec->frame_count;
            if (!load_frames(&c))
                return DAMAGED;
        } else if (c.tag == PODP_SWITCHES) {
            if (!load_switches(&c))
                return DAMAGED;
        } else if (c.tag == PODP_STICKS) {
            if (!load_sticks(&c))
                return DAMAGED;
        } else if (c.tag == PODP_SUMMARY) {
            load_summary(&c);
        } else if (c.tag == PODP_EVENT && c.size >= EVENT_WORDS * 4) {
            uint32_t kind = get_u32(c.data);
            uint32_t f = get_u32(c.data + 4);
            if (kind == EVENT_LOAD)
                add_marker(f, REPLAY_MARKER_LOAD, 0);
            else if (kind == EVENT_MOVIE)
                rec->movie = f, rec->movie_end = UINT32_MAX;
            else if (kind == EVENT_MOVIE_ENDED)
                rec->movie_end = f;
        } else if (c.tag == PODP_DESYNC && c.size >= DESYNC_WORDS * 4 && rec->desync_count < MAX_DESYNCS) {
            for (unsigned i = 0; i < DESYNC_WORDS; ++i)
                rec->desyncs[rec->desync_count][i] = get_u32(c.data + i * 4);
            if (rec->desyncs[rec->desync_count][0] == REPLAY_DESYNC || rec->desyncs[rec->desync_count][0] == REPLAY_GAVE_UP)
                add_marker(rec->desyncs[rec->desync_count][2], REPLAY_MARKER_DESYNC, 0);
            ++rec->desync_count;
        } else if (c.tag == PODP_ROOM && c.size >= ROOM_WORDS * 4) {
            if (!grow(&rec->rooms, &rec->rooms_room, rec->room_count + 1, sizeof(*rec->rooms)))
                return STOPS_EARLY;
            rec->rooms[rec->room_count++] = c.data;
        } else if (c.tag == PODP_ROOMS) {
            for (uint32_t off = 0; off + 16 <= c.size;) {
                uint8_t nlen = c.data[off + 14];
                if (off + 16 + nlen > c.size)
                    break;
                if (!grow(&room_splits, &room_splits_room, room_split_count + 1, sizeof(*room_splits)))
                    break;
                ReplayRoom *rr = &room_splits[room_split_count++];
                memset(rr, 0, sizeof(*rr));
                rr->start_frame = get_u32(c.data + off);
                rr->end_frame = get_u32(c.data + off + 4);
                rr->level = (int32_t)get_u32(c.data + off + 8);
                rr->kind = c.data[off + 12];
                rr->flags = c.data[off + 13];
                uint8_t copy = nlen < 63 ? nlen : 63;
                if (copy)
                    memcpy(rr->name, c.data + off + 16, copy);
                rr->name[copy] = '\0';
                off += 16 + nlen;
            }
        } else if (podp_state(&c, &head)) {
            if (!grow(&rec->states, &rec->states_room, rec->state_count + 1, sizeof(*rec->states)))
                return STOPS_EARLY;
            rec->states[rec->state_count++] = (State){head, c.data};
        }
    }
    return r->damaged ? DAMAGED : STOPS_EARLY;
}

static void settle_repairs(void) {
    for (unsigned i = 0; i < rec->desync_count; ++i) {
        uint32_t *d = rec->desyncs[i];
        for (uint32_t s = 0; d[0] == REPLAY_REPAIRED && s < rec->state_count; ++s)
            if (rec->states[s].head.reason == STATE_REPAIR && rec->states[s].head.frame > d[4]) {
                if (rec->states[s].head.frame - d[4] < 60)
                    d[4] = rec->states[s].head.frame - 1;
                break;
            }
    }
}

static BOOL repaired_at(uint32_t f) {
    for (unsigned i = 0; i < rec->desync_count; ++i) {
        const uint32_t *d = rec->desyncs[i];
        if (d[0] == REPLAY_REPAIRED && d[1] == 1 && f >= d[3] && f <= d[4] + 1)
            return TRUE;
    }
    return FALSE;
}

static BOOL replaced(uint32_t f) {
    for (unsigned i = 0; i < rec->desync_count; ++i) {
        const uint32_t *d = rec->desyncs[i];
        if (d[0] == REPLAY_REPAIRED && d[1] == 1 && f >= d[2] && f <= d[4])
            return TRUE;
    }
    return FALSE;
}

static void describe(const PodpReader *r, int end) {
    unsigned found = 0, repaired = 0;
    for (unsigned i = 0; i < rec->desync_count; ++i) {
        const uint32_t *d = rec->desyncs[i];
        found += d[0] == REPLAY_DESYNC;
        repaired += d[0] == REPLAY_REPAIRED;
        say("replay %s frame=%u at=%u through=%u cause=%08x",
            d[0] == REPLAY_DESYNC     ? "desync found"
            : d[0] == REPLAY_REPAIRED ? "desync repaired"
                                      : "desync not repaired",
            d[2], d[3], d[4], d[5]);
    }
    if (rec->desync_count || r->version == 3)
        snprintf(rec->note, sizeof(rec->note), "; NOT A CLEAN RUN: the games desynced %u time%s, %u repaired",
                 found, found == 1 ? "" : "s", repaired);
    size_t used = strlen(rec->note);
    if (end == STOPS_EARLY)
        snprintf(rec->note + used, sizeof(rec->note) - used, "; the recording stops early");
    if (end == DAMAGED)
        snprintf(rec->note + used, sizeof(rec->note) - used,
                 "; the file is damaged, so nothing after %u:%02u could be checked",
                 rec->frame_count / 3600, rec->frame_count / 60 % 60);
}

// --- Playback, seeking, local checkpoints & cross-room jumps -------------------------------------

static BOOL playing, fast, preparing, strict, trusted;
static uint32_t frame, next_check, next_state, next_base, next_room;
static uint32_t checked, skipped, differences, corrections;
// Simulation and verification always use local frame numbers. Only the controls
// and the launcher's position reports use the whole run's clock.
static uint32_t run_total;
static BOOL apart;
static uint32_t first_apart;
static char first_what[200];
static int *step_flag;

// Interactive playback & seek state.
static volatile LONG req_seek;       // 0 = none, else target frame (1..frame_count)
static volatile LONG req_step_fwd;   // >0 = advance N single frames while paused
static volatile LONG paused_flag;
static volatile LONG speed_idx = DEFAULT_SPEED_INDEX;
static BOOL seeked;                  // TRUE if any seek/jump or non-1 starting frame happened
static uint32_t seek_target;         // 0 when not actively seeking
static unsigned req_part, seek_part; // Whose frames those are.
static BOOL advancing;               // To the next part, as this one has ended.
static double next_progress_ms;
static BOOL just_loaded;
static double next_pump_ms;
static double seek_started;
static uint32_t undo_start, undo_end;
static ReplayAudio undo_audio[2 * WINDOW + 1];
static BOOL new_history = TRUE;
static BOOL skip_render;
// A long recording's video is made by several games at once, each with a part of it: the steps from
// `video_first` to before `video_end`. A game plays what comes before its part without drawing it, but for
// this many steps, so that its first picture has what the ones before it leave on the screen. The sound
// needs none of them (replayed.c).
enum { VIDEO_LEAD = 60 };
static uint32_t video_first = 1, video_end = UINT32_MAX;
static unsigned own_part; // The one this game started with.
static BOOL started; // Past its first screens, to where playback can go.
static uint32_t start_end; // The frame that was at.
static struct {
    BOOL on;
    unsigned part, frame; // Frame 0: the game before has closed, and this one shows nothing yet.
    double ms;            // On the run's clock.
} opening; // A part's first screens, being shown in place of this game's picture.
static char test_seeks[512], *test_next;

static DWORD WINAPI playback_commands(void *unused) {
    (void)unused;
    char buffer[256], chunk[256];
    DWORD size;
    unsigned used = 0;
    while (ReadFile(GetStdHandle(STD_INPUT_HANDLE), chunk, sizeof(chunk), &size, NULL) && size) {
        for (DWORD i = 0; i < size; ++i) {
            if (chunk[i] == '\r')
                continue;
            if (chunk[i] != '\n') {
                if (used < sizeof(buffer) - 1)
                    buffer[used++] = chunk[i];
                continue;
            }
            buffer[used] = 0;
            char quote;
            if (sscanf(buffer, "lk { \"stop\" : %c", &quote) == 1 && quote == '"') {
                tell_launcher("ended", "stopped");
                TerminateProcess(GetCurrentProcess(), 0);
            }
            if (sscanf(buffer, "lk { \"over\" : %c", &quote) == 1 && quote == 't')
                InterlockedExchange(&live.closed, 1);
            used = 0;
        }
    }
    // Podrace has gone, and nothing more of the run comes without it.
    if (live.on)
        replay_stop_now();
    return 0;
}

static BOOL refuse(const char *why) {
    say("%s", why);
    tell_launcher("ended", "Could not play: %s", why);
    return FALSE;
}

static WCHAR *copy_path(const char *utf8) {
    WCHAR wide[4096];
    // The launcher gives paths as the game's system has them.
    return MultiByteToWideChar(CP_UTF8, 0, utf8, -1, wide, ARRAYSIZE(wide)) ? _wcsdup(wide) : NULL;
}

static BOOL add_part(WCHAR *path, WCHAR *cache, uint32_t offset, uint32_t frames) {
    Recording *grown = path ? realloc(parts, (part_count + 1) * sizeof(*parts)) : NULL;
    if (!grown)
        return FALSE;
    parts = grown;
    parts[part_count++] = (Recording){.path = path, .cache = cache, .offset = offset, .frame_count = frames};
    return TRUE;
}

static unsigned part_at(uint32_t at) {
    unsigned part = 0;
    while (part + 1 < part_count && at > parts[part + 1].offset)
        ++part;
    return part;
}

// All of the run, from the launcher: each part's place, length and files, then the markers and rooms. These are
// only positions and labels, never the game's state.
static BOOL load_timeline(FILE *file) {
    static char line[9000];
    marker_count = room_split_count = tick_count = 0;
    while (fgets(line, sizeof(line), file)) {
        unsigned at, kind, end, flags;
        int level, name = 0;
        line[strcspn(line, "\r\n")] = 0;
        if (!strncmp(line, "part ", 5)) {
            char *path = strchr(line, '\t'), *cache = path ? strchr(path + 1, '\t') : NULL;
            if (!cache || sscanf(line, "part %u %u", &at, &end) != 2 || at != run_total || !end || end > INT32_MAX - at)
                return FALSE;
            *cache++ = 0;
            if (!add_part(copy_path(path + 1), *cache ? copy_path(cache) : NULL, at, end))
                return FALSE;
            run_total = at + end;
        } else if (sscanf(line, "movie %u %u", &at, &end) == 2) {
            if (!part_count || !at || at > run_total || end < at)
                return FALSE;
            Recording *part = &parts[part_at(at)];
            part->movie = at - part->offset;
            part->movie_end = end - part->offset;
        } else if (sscanf(line, "clock %u %u", &at, &end) == 2) {
            if (at > run_total || (tick_count && (at <= clock_ticks[tick_count - 1].frame || end < clock_ticks[tick_count - 1].ms)) ||
                !grow(&clock_ticks, &ticks_room, tick_count + 1, sizeof(*clock_ticks)))
                return FALSE;
            clock_ticks[tick_count++] = (Tick){at, end};
        } else if (sscanf(line, "room %u %u %d %u %u %n", &at, &end, &level, &kind, &flags, &name) == 5 && name) {
            if (!grow(&room_splits, &room_splits_room, room_split_count + 1, sizeof(*room_splits)))
                return FALSE;
            ReplayRoom *r = &room_splits[room_split_count++];
            *r = (ReplayRoom){.start_frame = at, .end_frame = end, .level = level, .kind = kind, .flags = flags};
            snprintf(r->name, sizeof(r->name), "%s", line + name);
        } else if (sscanf(line, "%u %u %d", &at, &kind, &level) == 3) {
            if (at && at <= run_total && kind >= REPLAY_MARKER_LEVEL && kind <= REPLAY_MARKER_RESTART)
                add_marker(at, (uint8_t)kind, level);
        } else {
            return FALSE;
        }
    }
    return part_count && !ferror(file);
}

static const char *read_recording(PodpReader *r) {
    HANDLE file = CreateFileW(rec->path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    if (file == INVALID_HANDLE_VALUE)
        return "Could not open the replay file";
    LARGE_INTEGER size;
    DWORD got = 0;
    BOOL good = GetFileSizeEx(file, &size) && size.QuadPart >= PODP_HEADER_SIZE && size.QuadPart <= 1 << 30 &&
                (rec->file_data = malloc((size_t)size.QuadPart)) &&
                ReadFile(file, rec->file_data, (DWORD)size.QuadPart, &got, NULL) && got == size.QuadPart;
    CloseHandle(file);
    if (!good)
        return "Replay file is invalid or empty";
    if (!memcmp(rec->file_data, "PODR", 4))
        return "This is a GameCube replay, not a PC replay";
    if (!podp_open(r, rec->file_data, got))
        return r->version > PODP_VERSION ? "This replay needs a newer Podrace" : "Unsupported PC replay format";
    return NULL;
}

// --- A run that goes on ---------------------------------------------------------------------------

// Takes in what was added to the file.
static void live_read(void) {
    if (live.over)
        return;
    BOOL closed = InterlockedCompareExchange(&live.closed, 0, 0) != 0; // Before looking, to get all of it.
    PodpReader *r = &live.reader;
    size_t used = r->size - r->at;
    memmove(live.bytes, live.bytes + r->at, used);
    const DWORD piece = 64 << 10;
    for (DWORD got = 1; got; used += got) {
        if (live.room - used < piece) {
            uint8_t *grown = realloc(live.bytes, live.room + max(live.room, piece));
            if (!grown)
                break;
            live.bytes = grown;
            live.room += max(live.room, piece);
        }
        got = 0;
        if (!ReadFile(live.file, live.bytes + used, piece, &got, NULL))
            break;
    }
    r->data = live.bytes;
    r->at = 0;
    r->size = used;
    if (!r->version) {
        if (used < PODP_HEADER_SIZE) {
            live.over = closed;
            return;
        }
        if (!podp_open(r, live.bytes, used)) {
            live.over = TRUE;
            return;
        }
    }
    r->cut = 0; // The rest of that chunk may be here by now.
    int end = load_chunks(r);
    run_total = rec->frame_count;
    if (end != STOPS_EARLY || closed) {
        live.over = TRUE;
        describe(r, end);
    }
}

// The last frame that is safe to play.
static uint32_t live_end(void) {
    if (live.over)
        return rec->frame_count;
    return min(live.batch, rec->frame_count > LIVE_LATE ? rec->frame_count - LIVE_LATE : 0);
}

static const char *live_open(void) {
    live.file = CreateFileW(rec->path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING,
                            FILE_ATTRIBUTE_NORMAL, NULL);
    if (live.file == INVALID_HANDLE_VALUE)
        return "Could not open the run";
    while (live_read(), !live.over && live_end() < LIVE_BEHIND)
        Sleep(50);
    return rec->frame_count ? NULL : "The run ended before its first frame";
}

// Before each step: takes in what's new, waits if there is nothing to play, and skips ahead if it has fallen
// behind, such as after its connection dropped. Skipping plays every step unseen, so it stays exact.
static void live_step(void) {
    double now = pacing_now_ms();
    if (now >= live.next_look) {
        live.next_look = now + 50;
        live_read();
    }
    if (!live.over && frame >= live_end()) {
        live.waiting = now;
        double last_draw = 0;
        movie_quiet();
        while (!live.over && live_end() < frame + LIVE_BEHIND) {
            replay_pump_seek();
            live_read();
            now = pacing_now_ms();
            if (!fast && now - last_draw >= 100) {
                last_draw = now;
                present_replay_redraw();
                crash_other_picture();
            }
            MsgWaitForMultipleObjects(0, NULL, FALSE, 10, QS_ALLINPUT);
        }
        live.waiting = 0;
        pacing_reanchor();
    }
    if (!seek_target && !fast && live_end() > frame + LIVE_BEHIND + LIVE_TOO_FAR) {
        seek_part = 0;
        seek_target = live_end() - LIVE_BEHIND;
        seek_started = now;
    }
}

// The recording of `rec`. In a run of several, its markers and rooms came with the timeline.
static const char *load_recording(void) {
    uint32_t expected = rec->frame_count, had_markers = marker_count, had_rooms = room_split_count;
    PodpReader r;
    if (rec->loaded)
        return NULL;
    rec->frame_count = 0;
    const char *why = read_recording(&r);
    if (why)
        return why;
    int end = load_chunks(&r);
    if (part_count > 1 || expected) {
        marker_count = had_markers;
        room_split_count = had_rooms;
    }
    if (!rec->frame_count)
        return "The recording ended before the first playable frame";
    if (expected && rec->frame_count != expected)
        return "The recording changed since the run was opened";
    settle_repairs();
    describe(&r, end);
    rec->loaded = TRUE;
    return NULL;
}

static void index_markers(void) {
    free(marker_index);
    marker_index = NULL;
    marker_index_cap = 0;
    if (marker_count > 1)
        qsort(markers, marker_count, sizeof(*markers), compare_markers);
}

// The game was restarted before it had shown more than its logos, so there is nothing to go to.
static void find_empty_parts(void) {
    for (unsigned i = 0; i < part_count; ++i) {
        Recording *part = &parts[i];
        part->empty = part->frame_count < 1000;
        for (unsigned m = 0; m < marker_count; ++m)
            if (markers[m].kind == REPLAY_MARKER_LEVEL && markers[m].frame > part->offset &&
                markers[m].frame + 2 <= part->offset + part->frame_count)
                part->empty = FALSE;
    }
}

// Nothing of it can be shown: it's only the game's start, and this game's own isn't at hand.
static BOOL hidden(unsigned part) { return parts[part].empty && !present_has_start(); }

// The next part that has something, or part_count.
static unsigned next_part(unsigned part) {
    do
        ++part;
    while (part < part_count && hidden(part));
    return part;
}

uint32_t replay_time(uint32_t at) {
    uint32_t low = 0, high = tick_count;
    while (low < high) {
        uint32_t middle = (low + high) / 2;
        if (clock_ticks[middle].frame <= at)
            low = middle + 1;
        else
            high = middle;
    }
    Tick from = low ? clock_ticks[low - 1] : (Tick){0};
    uint32_t ms = from.ms + (uint32_t)((uint64_t)(at - from.frame) * 1000 / 60);
    return low < tick_count ? min(ms, clock_ticks[low].ms) : ms;
}

static BOOL init_playback(const WCHAR *path) {
    if (!video_init())
        return refuse("Could not start the video");
    static WCHAR other[4096];
    unsigned part = 0;
    if (resolve_env_path(L"PODRACE_PC_REPLAY_TIMELINE", other, ARRAYSIZE(other))) {
        char number[16] = {0};
        FILE *file = _wfopen(other, L"rb");
        BOOL good = file && load_timeline(file);
        if (file)
            fclose(file);
        GetEnvironmentVariableA("PODRACE_PC_REPLAY_PART", number, sizeof(number));
        part = strtoul(number, NULL, 10);
        if (!good || part >= part_count)
            return refuse("Could not read the run's timeline");
        index_markers();
        find_empty_parts();
    } else {
        BOOL cached = resolve_env_path(L"PODRACE_PC_REPLAY_CACHE", other, ARRAYSIZE(other));
        if (!add_part(_wcsdup(path), cached ? _wcsdup(other) : NULL, 0, 0))
            return refuse("Out of memory");
    }
    own_part = part;
    rec = &parts[part];
    live.on = part_count == 1 && env_flag(L"PODRACE_PC_REPLAY_LIVE");
    if (GetFileType(GetStdHandle(STD_INPUT_HANDLE)) == FILE_TYPE_PIPE) {
        HANDLE t = CreateThread(NULL, 64 * 1024, playback_commands, NULL, 0, NULL);
        if (t)
            CloseHandle(t);
    }
    const char *why = live.on ? live_open() : load_recording();
    if (why)
        return refuse(why);
    if (part_count == 1) {
        run_total = rec->frame_count;
        index_markers();
    }

    preparing = env_flag(L"PODRACE_PC_REPLAY_PREPARE");
    // A video needs every picture drawn.
    fast = preparing || (env_flag(L"PODRACE_PC_REPLAY_FAST") && !video_on());
    strict = env_flag(L"PODRACE_PC_REPLAY_STRICT");
    trusted = env_flag(L"PODRACE_PC_REPLAY_STATES");
    if (env_flag(L"PODRACE_PC_REPLAY_SEEKED"))
        seeked = TRUE;
    if (env_flag(L"PODRACE_PC_REPLAY_PAUSED"))
        InterlockedExchange(&paused_flag, 1);
    if (env_flag(L"PODRACE_PC_REPLAY_HIDDEN"))
        replay_ui_hide(TRUE);
    char spd_buf[16] = {0};
    if (GetEnvironmentVariableA("PODRACE_PC_REPLAY_SPEED", spd_buf, sizeof(spd_buf)) && spd_buf[0]) {
        long si = strtol(spd_buf, NULL, 10);
        if (si >= 0 && si < SPEED_COUNT)
            InterlockedExchange(&speed_idx, (LONG)si);
    }
    char from_buf[32] = {0};
    if (GetEnvironmentVariableA("PODRACE_PC_REPLAY_FROM", from_buf, sizeof(from_buf))) {
        unsigned long from_val = strtoul(from_buf, NULL, 10);
        if (from_val > 1) {
            if (from_val > rec->frame_count)
                from_val = rec->frame_count;
            seek_target = (uint32_t)from_val;
            seeked = TRUE;
        }
    }
    if (video_on()) {
        char text[16] = {0};
        if (GetEnvironmentVariableA("PODRACE_PC_VIDEO_FROM", text, sizeof(text)))
            video_first = min(max(strtoul(text, NULL, 10), 1ul), (unsigned long)rec->frame_count);
        if (GetEnvironmentVariableA("PODRACE_PC_VIDEO_TO", text, sizeof(text)) && strtoul(text, NULL, 10) > video_first)
            video_end = strtoul(text, NULL, 10);
        video_from(replay_time(rec->offset + video_first));
    }
    DWORD length = GetEnvironmentVariableA("PODRACE_PC_TEST_SEEKS", test_seeks, sizeof(test_seeks));
    if (!fast && length && length < sizeof(test_seeks) && !env_flag(L"PODRACE_PC_REPLAY_SEEKED"))
        test_next = test_seeks;
    if (live.on) {
        if (!fast && !replay_audio_install())
            return refuse("Could not install the sound");
    } else if ((preparing || !fast) && !strict) {
        BOOL good = TRUE;
        for (unsigned i = 0; good && i < part_count; ++i)
            good = replay_cache_add(parts[i].cache, parts[i].frame_count);
        if (!good || !replay_cache_install(part, preparing) || !replay_audio_install())
            return refuse("Could not install replay checkpoints");
    }
    if (preparing) {
        replay_audio_never();
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
    playing = TRUE;
    repair_alone();
    tour_init();
    say("playing replay (%u frames, %u hashes, %u states%s%s)", rec->frame_count, rec->check_count,
        rec->state_count, trusted ? "" : ", file states untrusted",
        seek_target ? ", starting with seek" : "");
    return TRUE;
}

// When this frame's picture gives way to the next. The recording's last has a sixtieth of a second: what comes
// after it is from another game, which may have been started much later.
static uint32_t frame_until(uint32_t at) {
    uint32_t next = replay_time(rec->offset + at + 1);
    return at < rec->frame_count ? next : min(next, replay_time(rec->offset + at) + 17);
}

static void finish(void) {
    video_finish(frame > rec->frame_count ? frame_until(rec->frame_count) : replay_time(rec->offset + frame), !apart);
    if (preparing)
        replay_cache_finish();
    if (part_count > 1)
        tell_launcher("transport", "%u", (unsigned)speed_idx);
    int result = apart ? FAILED : (corrections || !checked || seeked) ? CORRECTED : VERIFIED;
    say("replay %s frames=%u hashes=%u mismatches=%u corrections=%u skipped=%u seeked=%d%s",
        apart         ? "failed"
        : seeked      ? "seeked"
        : corrections ? "corrected"
        : checked     ? "complete"
                      : "unchecked",
        rec->frame_count, checked, differences, corrections, skipped, seeked ? 1 : 0, rec->note);
    if (apart)
        tell_launcher("ended", "Failed: different from frame %u on (%s)%s", first_apart, first_what, rec->note);
    else if (seeked)
        tell_launcher("ended", "Played (seeked, not verified)%s", rec->note);
    else if (corrections)
        tell_launcher("ended", "Played with %u correction%s%s", corrections, corrections == 1 ? "" : "s", rec->note);
    else if (!checked)
        tell_launcher("ended", "Played, but the file has nothing to check it with%s", rec->note);
    else
        tell_launcher("ended", "Verified%s", rec->note);
    TerminateProcess(GetCurrentProcess(), result);
}

void replay_ended(void) {
    if (playing && (!live.on || live.over) && frame == rec->frame_count)
        finish();
}

static void differs(uint32_t expected, uint32_t actual, const char *what) {
    if (seeked) {
        if (!differences++)
            say("replay after seek differs at frame %u expected=%08x actual=%08x (%s)",
                frame, expected, actual, what);
        return;
    }
    apart = TRUE;
    first_apart = frame;
    ++differences;
    snprintf(first_what, sizeof(first_what), "%s", what);
    say("replay mismatch frame=%u expected=%08x actual=%08x (%s)", frame, expected, actual, what);
    tell_launcher("mismatch", "Different at frame %u (%s)", frame, what);
    if (strict)
        finish();
}

static void reset_cursors_to(uint32_t f) {
    next_check = 0;
    while (next_check < rec->check_count && rec->checks[next_check].frame < f)
        ++next_check;
    next_state = 0;
    while (next_state < rec->state_count && rec->states[next_state].head.frame < f)
        ++next_state;
    next_base = 0;
    while (next_base < rec->state_count && rec->states[next_base].head.base < f)
        ++next_base;
    next_room = 0;
    while (next_room < rec->room_count && get_u32(rec->rooms[next_room]) < f)
        ++next_room;
}

static void check(const uint32_t words[STATE_WORDS], uint32_t actual) {
    while (next_check < rec->check_count && rec->checks[next_check].frame < frame)
        ++next_check;
    if (next_check == rec->check_count || rec->checks[next_check].frame != frame)
        return;
    const Check *c = &rec->checks[next_check];
    if (replaced(frame)) {
        ++skipped;
        return;
    }
    ++checked;
    if (actual == c->hash || apart)
        return;
    uint32_t mask = 0;
    for (unsigned i = 0; c->words && i < STATE_WORDS; ++i)
        mask |= (uint32_t)(get_u32(c->words + i * 4) != words[i]) << i;
    char what[200] = "no details in this file";
    if (c->words && !mask && mods_shared_size())
        snprintf(what, sizeof(what), "mods"); // The hash covers their memory too.
    if (mask)
        repair_cause_text(mask, what, sizeof(what));
    differs(c->hash, actual, what);
}

static void use_states(const uint32_t now[STATE_WORDS], uint32_t actual) {
    if (seeked)
        return;
    for (; next_state < rec->state_count && rec->states[next_state].head.frame <= frame; ++next_state) {
        const State *s = &rec->states[next_state];
        const StateHead *h = &s->head;
        if (h->frame != frame || (actual == h->hash && !apart))
            continue;
        BOOL quiet = h->reason == STATE_REPAIR && !apart && repaired_at(frame);
        if (!apart && !quiet)
            differs(h->hash, actual, "its saved state");
        const char *why = NULL;
        BOOL tried = FALSE;
        uint32_t words[STATE_WORDS];
        if (!trusted)
            why = "the file isn't trusted";
        else if (!snapshot_allowed(step_flag))
            why = "the game is loading";
        else if (now[WORD_LEVEL] != h->level)
            why = "the game is in another level";
        else if (state_base() != h->base)
            why = "its room began differently";
        else if (!snapshot_save(frame, *step_flag))
            why = "out of memory";
        else if (tried = TRUE, !state_apply(h, s->data + sizeof(*h), &why))
            why = why ? why : "it doesn't fit this game";
        else {
            *step_flag = (int)h->flag;
            snapshot_save(frame, *step_flag);
            actual = game_state(words);
            if (actual != h->hash)
                why = "the game still differs";
        }
        if (why) {
            if (tried)
                snapshot_load(frame, step_flag);
            say("replay state at frame %u not used: %s", frame, why);
            if (quiet)
                differs(h->hash, actual, "after a repair");
            continue;
        }
        say("replay %s at frame %u", quiet ? "followed a repair" : "corrected", frame);
        if (quiet)
            continue;
        ++corrections;
        apart = FALSE;
        tell_launcher("corrected", "Put right at frame %u", frame);
    }
}

// The undo ring and file deltas have a single room as their base. Local images
// own their pages and graphics references independently of that history.
static void leave_history(void) {
    snapshot_reset();
    new_history = TRUE;
    undo_start = undo_end = 0;
}

void replay_device_reset(void) {
    leave_history();
}

static void begin_room(void) {
    if (live.on) {
        started = started || snapshot_allowed(step_flag);
        return; // Nobody goes back in it.
    }
    if (!snapshot_allowed(step_flag)) {
        if (!new_history)
            leave_history();
        return;
    }
    while (next_base < rec->state_count && rec->states[next_base].head.base < frame)
        ++next_base;
    if (new_history || (next_base < rec->state_count && rec->states[next_base].head.base == frame)) {
        leave_history();
        new_history = !snapshot_save(frame, *step_flag);
        if (!started && !new_history) {
            started = TRUE;
            start_end = frame;
        }
        if (!new_history && just_loaded)
            replay_cache_settled();
        just_loaded = FALSE;
    }
}

static void capture_local_checkpoints(void) {
    if ((fast && !preparing) || strict || live.on || new_history || !snapshot_allowed(step_flag))
        return;
    replay_cache_step(frame, *step_flag, frame == state_base());
    if (preparing && replay_cache_complete())
        finish();
    if (preparing)
        return;
    if (seek_target && (!paused_flag || seek_target - frame >= STEP_PRECAPTURE))
        return;
    if (snapshot_save(frame, *step_flag)) {
        if (!undo_start || (undo_end != frame && undo_end + 1 != frame))
            undo_start = frame;
        undo_end = frame;
        undo_audio[frame % ARRAYSIZE(undo_audio)] = replay_audio;
    }
}

static BOOL can_undo(uint32_t target) {
    return undo_start && target >= undo_start && target <= undo_end && snapshot_has(target);
}

enum { MAX_PAST_END = 3600 };
static unsigned steps_past_end;

// The launcher starts another game there, as that part has no moments yet.
static void leave_for(unsigned part, uint32_t target) {
    tell_launcher("jump", "%u/%u/%u", parts[part].offset + target, (unsigned)speed_idx, (unsigned)paused_flag);
    TerminateProcess(GetCurrentProcess(), 0);
}

static BOOL enter_part(unsigned part) {
    if (!replay_cache_has(part))
        return FALSE;
    Recording *was = rec;
    rec = &parts[part];
    const char *why = load_recording();
    if (why || !replay_cache_part(part)) {
        say("can't go on to part %u: %s", part + 1, why ? why : "it isn't ready");
        rec = was;
        return FALSE;
    }
    tell_launcher("part", "%u", part);
    return TRUE;
}

// The first frame that playback can go to in a part, or 0 if that isn't known. What comes before is the game
// starting, which looks the same each time, so it ends as this game's own did until the part's moments are ready.
static uint32_t opening_end(unsigned part) {
    const Recording *own = &parts[own_part], *it = &parts[part];
    if (it->empty)
        return it->frame_count + 1;
    uint32_t end = replay_cache_nearest_in(part, 1);
    if (end || !start_end)
        return end;
    end = start_end;
    if (own->movie && end >= own->movie_end)
        end -= own->movie_end - own->movie;
    if (it->movie)
        end += it->movie_end - it->movie;
    return min(end, it->frame_count);
}

static BOOL in_opening(unsigned part, uint32_t target) {
    return started && present_has_start() && target < opening_end(part);
}

// The picture for a frame of a part's start. All of it is as in this game's own start, but for when the Nvidia
// movie was skipped.
static void show_start(const Recording *part, unsigned at) {
    const Recording *own = &parts[own_part];
    if (part->movie && at >= part->movie && at < part->movie_end) {
        present_start_movie((at - part->movie) * 1000.0 / 60, replay_at_normal_speed());
        return;
    }
    movie_quiet();
    if (part->movie && at >= part->movie_end)
        at -= part->movie_end - part->movie;
    if (own->movie && at >= own->movie)
        at += own->movie_end - own->movie;
    present_start(at);
}

// Shows a part's start from this frame on, over the time it took when it was recorded, as games that are closed and
// opened again count in a run. `after_last`: from the end of the part before. Then sets where to go on.
static void show_opening(unsigned *part, uint32_t *target, BOOL after_last) {
    enum { MOST_CLOSED_MS = 15000 }; // A run that was saved can go on another day.
    uint32_t base = parts[*part].offset, end = opening_end(*part);
    uint32_t until = replay_time(base + end - (end > parts[*part].frame_count));
    if (end > parts[*part].frame_count)
        until += 1000 / 60;
    opening.on = TRUE;
    opening.part = *part;
    opening.frame = after_last ? 0 : *target;
    opening.ms = replay_time(base + opening.frame);
    if (after_last)
        opening.ms = max(opening.ms, (double)replay_time(base + 1) - MOST_CLOSED_MS);
    seek_target = 0;
    unsigned shown = UINT_MAX;
    double before = pacing_now_ms(), next_draw = before;
    while (opening.ms < until && !req_seek) {
        replay_pump_seek();
        double now = pacing_now_ms();
        if (InterlockedCompareExchange(&req_step_fwd, 0, 0) > 0) {
            InterlockedDecrement(&req_step_fwd);
            ++opening.frame;
            opening.ms = opening.frame < end ? replay_time(base + opening.frame) : until;
        } else if (!paused_flag && !replay_ui_dragging()) {
            opening.ms += (now - before) * replay_speeds[InterlockedCompareExchange(&speed_idx, 0, 0)];
            while (opening.frame + 1 < end && replay_time(base + opening.frame + 1) <= opening.ms)
                ++opening.frame;
        }
        before = now;
        replay_cache_poll();
        if (opening.frame != shown || now >= next_draw) {
            if (opening.frame != shown)
                show_start(&parts[*part], shown = opening.frame);
            present_replay_redraw();
            crash_other_picture();
            next_draw = now + 1000.0 / 60;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 2, QS_ALLINPUT);
    }
    opening.on = FALSE;
    movie_close();
    LONG asked = InterlockedExchange(&req_seek, 0);
    if (asked) {
        seeked = TRUE;
        advancing = FALSE;
        *part = req_part;
        *target = (uint32_t)asked;
    } else if (end > parts[*part].frame_count) {
        *part = next_part(*part);
        *target = 1;
    } else {
        *target = end;
    }
}

// A saved state precedes its numbered input. A scan from the current picture
// instead starts with the next input.
static BOOL handle_seek_request(unsigned part, uint32_t target) {
    if (target != seek_target || part != seek_part)
        seek_started = pacing_now_ms();
    seeked = seeked || !advancing;
    seek_target = target;
    seek_part = part;
    pacing_reanchor();
    BOOL here = &parts[part] == rec;
    if (here && target <= frame && !new_history && snapshot_allowed(step_flag) && can_undo(target)) {
        snapshot_load(target, step_flag);
        replay_cache_undone();
        replay_graphics_restored();
        replay_audio = undo_audio[target % ARRAYSIZE(undo_audio)];
        undo_end = frame = target;
        reset_cursors_to(frame);
        return TRUE;
    }
    replay_cache_poll();
    BOOL movable = snapshot_allowed(step_flag);
    if (in_opening(part, target) && !movable && (frame < rec->frame_count || ++steps_past_end < MAX_PAST_END)) {
        if (!InterlockedCompareExchange(&req_seek, (LONG)target, 0))
            req_part = part;
        return FALSE;
    }
    for (BOOL after_last = advancing; in_opening(part, target);) {
        unsigned was = part;
        show_opening(&part, &target, after_last);
        after_last = advancing && part != was;
        if (part == part_count) {
            // The run ends with the game's start.
            finish();
        }
        here = &parts[part] == rec;
        seek_target = target;
        seek_part = part;
        seek_started = pacing_now_ms();
        pacing_reanchor();
        replay_cache_poll();
    }
    unsigned best = here ? replay_cache_nearest(target) : replay_cache_nearest_in(part, target);
    // Before the first of them are only the game's own loading screens.
    if (here && !best && target <= frame)
        best = replay_cache_first();
    if (best > target)
        seek_target = target = best;
    BOOL jump = best && (!here || target <= frame || best > frame + 30);
    if (jump && !snapshot_allowed(step_flag) && (frame < rec->frame_count || ++steps_past_end < MAX_PAST_END)) {
        // Loading screens sample input outside Update. Finish that loop unseen, past the recording's end if
        // it stops there.
        if (!InterlockedCompareExchange(&req_seek, (LONG)target, 0))
            req_part = part;
        return FALSE;
    }
    if (!here && !best && replay_cache_waiting(part) && frame < rec->frame_count) {
        if (!InterlockedCompareExchange(&req_seek, (LONG)target, 0))
            req_part = part;
        return FALSE;
    }
    steps_past_end = 0;
    if (jump && snapshot_allowed(step_flag) && (here || enter_part(part)) && replay_cache_load(best, step_flag)) {
        leave_history();
        just_loaded = TRUE;
        advancing = FALSE;
        frame = best;
        reset_cursors_to(frame);
        return TRUE;
    }
    if (!here)
        leave_for(part, target);
    if (target > frame)
        return FALSE;

    // Outside the live history, restart from recorded inputs
    // with PODRACE_PC_REPLAY_FROM=target, preserving pause state and playback speed.
    DWORD was_paused = InterlockedCompareExchange(&paused_flag, 0, 0) ? 1u : 0u;
    DWORD spd = (DWORD)InterlockedCompareExchange(&speed_idx, 0, 0) & 7u;
    DWORD code = REPLAY_SEEK_MAGIC | (spd << 25) | (was_paused << 24) | (replay_ui_hidden() ? 1u << 23 : 0) |
                 (target & 0x007fffffu);
    if (part_count > 1)
        leave_for(part, target); // The runner would go back to the part it was started with.
    say("replay seeking backward across rooms to frame %u (restart)", target);
    TerminateProcess(GetCurrentProcess(), code);
    return FALSE;
}

static void test_apart(void) {
    static int at = -1;
    if (at < 0) {
        char text[16] = {0};
        GetEnvironmentVariableA("PODRACE_PC_TEST_APART", text, sizeof(text));
        at = atoi(text);
    }
    BYTE *player = *(BYTE **)0x78b2b4;
    if (at && frame >= (unsigned)at && player) {
        *(float *)(player + 0x68) += 0.5f;
        at = 0;
    }
}

void replay_play_frame(PadWord out[2]) {
    if (!playing)
        return;

    if (seek_target && !seek_started)
        seek_started = pacing_now_ms();
    if (!fast && !video_on())
        replay_ui_poll_pad();
    LONG pending_seek = InterlockedExchange(&req_seek, 0);
    unsigned part = req_part;
    if (live.on)
        live_step();
    if (!fast && !strict && (pending_seek || seek_target))
        replay_audio_silence();
    if (!live.on && !pending_seek && &parts[seek_part] == rec && seek_target > frame + 120) {
        // Another game may have got closer by now than this one has.
        replay_cache_poll();
        if (replay_cache_nearest(seek_target) > frame + 120)
            pending_seek = (LONG)seek_target, part = seek_part;
    }
    unsigned next = next_part(rec - parts);
    // A video has a game for each part.
    if (!pending_seek && !video_on() && frame == rec->frame_count && next < part_count &&
        (replay_cache_has(next) || in_opening(next, 1))) {
        // The run goes on in its next part, from when that was started.
        advancing = TRUE;
        pending_seek = 1;
        part = next;
    }
    BOOL restored = pending_seek > 0 && handle_seek_request(part, (uint32_t)pending_seek);

    if (!restored && frame == rec->frame_count && steps_past_end) {
        skip_render = TRUE;
        out[0] = out[1] = 0;
        return;
    }
    // A video's next part is another game's.
    if (!restored && (++frame > rec->frame_count || frame == video_end))
        finish();
    test_apart();
    uint32_t words[STATE_WORDS], actual = game_state(words);
    check(words, actual);
    use_states(words, actual);
    begin_room();
    capture_local_checkpoints();
    tour_step(frame);
    // Update seek & render-skip state.
    BOOL is_seeking = seek_target > 0 && (frame < seek_target || req_seek);
    if (seek_target && !is_seeking) {
        say("replay reached frame %u in %.1f ms", frame, pacing_now_ms() - seek_started);
        seek_target = 0;
        // A drag can land many times. Leave audio quiet until release.
        if (!replay_ui_dragging())
            replay_audio_resume();
        pacing_reanchor();
    }
    if (is_seeking) {
        double now = pacing_now_ms();
        skip_render = started || fast || live.on; // Its first screens are drawn even so, to keep them.
        if (!fast && now >= next_progress_ms) {
            next_progress_ms = now + 50.0;
            present_replay_redraw();
            crash_other_picture();
        }
    } else {
        int si = (int)InterlockedCompareExchange(&speed_idx, 0, 0);
        if (si < 0) si = 0;
        if (si >= SPEED_COUNT) si = SPEED_COUNT - 1;
        double spd = replay_speeds[si];
        pacing_set_speed(spd);
        // Above 1x, skip presenting intermediate frames so VSync never caps fast playback.
        if (fast) {
            skip_render = TRUE;
        } else if (spd > 1.0 && !paused_flag && frame != rec->frame_count && !seek_started) {
            unsigned stride = (unsigned)(spd + 0.5);
            skip_render = (frame % stride) != 0;
        } else {
            skip_render = FALSE;
        }
        seek_started = 0;
        if (preparing && frame % 600 == 0)
            crash_other_picture();
        if (video_on()) {
            // A movie is read a picture at a time, so it is drawn.
            skip_render = frame + VIDEO_LEAD < video_first && !movie_on();
            video_step(replay_time(rec->offset + frame), frame_until(frame));
        }
        static BOOL told;
        if (!told)
            tell_launcher("playing", "%s", "");
        told = TRUE;
    }
    out[0] = rec->pads[frame - 1][0];
    out[1] = rec->pads[frame - 1][1];
}

// A room is built from the seeds as they are then.
static void play_room(void) {
    while (next_room < rec->room_count && get_u32(rec->rooms[next_room]) < frame)
        ++next_room;
    if (next_room == rec->room_count || get_u32(rec->rooms[next_room]) != frame)
        return;
    const uint8_t *room = rec->rooms[next_room++];
    BOOL same = TRUE, reseeded = rec->desync_count && get_u32(room + 8) & ROOM_RESEEDED;
    for (unsigned i = 0; i < ROOM_SEEDS; ++i) {
        uint32_t *seed = (uint32_t *)replay_seeds[i], value = get_u32(room + 12 + i * 4);
        same = same && *seed == value;
        reseeded = reseeded && value == repair_seed(frame, i);
        *seed = value;
    }
    if (same || apart || reseeded || seeked)
        return;
    differs(0, 0, "random seeds as a room is built");
    apart = FALSE;
    ++corrections;
    tell_launcher("corrected", "Put right at frame %u", frame);
}

void replay_pump_seek(void) {
    if (!playing)
        return;
    double now = pacing_now_ms();
    if (now < next_pump_ms)
        return;
    next_pump_ms = now + 8.0;
    MSG msg;
    while (PeekMessageA(&msg, NULL, 0, 0, PM_REMOVE)) {
        if (msg.message == WM_QUIT) {
            replay_stop_now();
            return;
        }
        TranslateMessage(&msg);
        DispatchMessageA(&msg);
    }
    replay_ui_poll_pad();
    replay_ui_poll_drag();
}

static BOOL at_the_end(void) {
    return (!live.on || live.over) && !opening.on && frame == rec->frame_count && next_part(rec - parts) == part_count;
}

void replay_pause_loop(void) {
    // The device also presents during startup, before the first recorded input.
    if (!playing || !frame || video_on())
        return;
    // pair.py drives the same controls a viewer uses, after each landing.
    if (test_next && *test_next && !seek_target && !req_seek) {
        char *start = test_next;
        unsigned target = strtoul(start, &test_next, 10);
        if (start == test_next)
            test_next = NULL;
        else {
            if (*test_next == ',')
                ++test_next;
            replay_request_seek(target);
        }
    }
    // Give the last picture time to register before returning the result to the launcher.
    if (!fast && at_the_end() && !paused_flag && !req_seek) {
        double until = pacing_now_ms() + 750.0;
        while (!paused_flag && !req_seek && pacing_now_ms() < until) {
            replay_pump_seek();
            Sleep(4);
        }
    }
    // Check if stepping forward one frame.
    if (InterlockedCompareExchange(&req_step_fwd, 0, 0) > 0) {
        InterlockedDecrement(&req_step_fwd);
        return;
    }
    if (!paused_flag && !replay_ui_dragging())
        return;
    if (seek_target > 0 || InterlockedCompareExchange(&req_seek, 0, 0) > 0)
        return;

    movie_quiet();
    present_replay_redraw();
    double last_draw = pacing_now_ms();
    double last_beat = last_draw;
    while ((paused_flag || replay_ui_dragging()) &&
           InterlockedCompareExchange(&req_seek, 0, 0) == 0 &&
           InterlockedCompareExchange(&req_step_fwd, 0, 0) == 0) {
        MSG msg;
        while (PeekMessageA(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) {
                tell_launcher("ended", "stopped");
                TerminateProcess(GetCurrentProcess(), 0);
            }
            TranslateMessage(&msg);
            DispatchMessageA(&msg);
        }
        replay_ui_poll_pad();
        replay_ui_poll_drag();
        double now = pacing_now_ms();
        if (now - last_beat >= 1000.0) {
            // The watchdog counts shown/other pictures, never skipped simulation frames.
            present_replay_redraw();
            crash_other_picture();
            last_beat = now;
        }
        if (now - last_draw >= 12.0 && replay_ui_take_dirty()) {
            present_replay_redraw();
            last_draw = now;
        }
        MsgWaitForMultipleObjects(0, NULL, FALSE, 4, QS_ALLINPUT);
    }
    pacing_reanchor();
    if (!req_seek)
        replay_audio_resume();
    if (!req_seek && !paused_flag)
    if (InterlockedCompareExchange(&req_step_fwd, 0, 0) > 0)
        InterlockedDecrement(&req_step_fwd);
}

// --- UI state & interactive controls -------------------------------------------------------------

const char *replay_live(void) {
    if (!live.on)
        return NULL;
    return live.waiting && pacing_now_ms() - live.waiting > 1500 ? "Waiting for the run" : seek_target ? "Catching up" : "Live";
}

void replay_ui_snapshot(ReplayUiState *out) {
    out->frame = opening.on ? parts[opening.part].offset + opening.frame : rec->offset + frame;
    out->ms = opening.on ? (uint32_t)opening.ms : replay_time(out->frame);
    out->total = run_total;
    out->target = seek_target ? parts[seek_part].offset + seek_target : 0;
    replay_cache_poll();
    out->ready_count = 0;
    for (unsigned i = 0; i < part_count && out->ready_count < ARRAYSIZE(out->ready); ++i) {
        unsigned last = replay_cache_nearest_in(i, UINT_MAX);
        // One bar for those that follow each other.
        uint32_t *before = out->ready_count ? out->ready[out->ready_count - 1] : NULL;
        if (last && before && before[1] + REPLAY_CACHE_EVERY * 2 >= parts[i].offset)
            before[1] = parts[i].offset + last;
        else if (last)
            memcpy(out->ready[out->ready_count++], (uint32_t[2]){parts[i].offset + 1, parts[i].offset + last}, 8);
    }
    out->paused = InterlockedCompareExchange(&paused_flag, 0, 0) != 0;
    out->seeking = seek_target != 0;
    out->seeked = seeked;
    out->speed_index = (int)InterlockedCompareExchange(&speed_idx, 0, 0);
    out->markers = markers;
    out->marker_count = marker_count;
    out->rooms = room_splits;
    out->room_count = room_split_count;
}

void replay_toggle_pause(void) {
    if (live.on)
        return;
    LONG cur = InterlockedCompareExchange(&paused_flag, 0, 0);
    InterlockedExchange(&paused_flag, cur ? 0 : 1);
    replay_ui_touch();
}

// Out of a part with nothing in it, to the start of what comes after or the end of what came before.
static uint32_t leave_empty(uint32_t at, BOOL back) {
    unsigned part = part_at(at);
    if (!hidden(part))
        return at;
    unsigned next = next_part(part);
    while (part && hidden(part))
        --part;
    if (hidden(part) || (!back && next < part_count))
        return next < part_count ? parts[next].offset + 1 : at;
    return parts[part].offset + parts[part].frame_count;
}

// Where going to this place in the run ends up, as the game's start can only be shown from pictures.
static uint32_t landing(uint32_t at) {
    unsigned part = part_at(at);
    if (in_opening(part, at - parts[part].offset))
        return at;
    return max(at, parts[part].offset + replay_cache_nearest_in(part, 1));
}

static uint32_t heading_for(void) {
    LONG pending = InterlockedCompareExchange(&req_seek, 0, 0);
    return pending > 0   ? parts[req_part].offset + pending
           : seek_target ? parts[seek_part].offset + seek_target
           : opening.on  ? parts[opening.part].offset + opening.frame
                         : rec->offset + frame;
}

static void request_seek(uint32_t target, BOOL exact) {
    if (live.on || !rec || !rec->frame_count)
        return;
    target = leave_empty(min(max(target, 1), run_total), FALSE);
    unsigned part = part_at(target);
    uint32_t local = target - parts[part].offset;
    BOOL here = &parts[part] == rec;
    if (replay_ui_dragging() && !exact && !in_opening(part, local)) {
        // While the pointer moves, the closest kept picture is there at once. The exact one follows as it rests.
        uint32_t kept = replay_cache_nearest_in(part, local);
        if (here && local >= frame && kept <= frame)
            kept = min(local, frame + DRAG_STEPS); // Playing on from here is closer.
        if (!kept)
            return;
        local = kept;
    }
    if (parts[part].offset + local == heading_for())
        return;
    InterlockedExchange(&req_step_fwd, 0);
    req_part = part;
    InterlockedExchange(&req_seek, (LONG)local);
    advancing = FALSE;
    replay_ui_touch();
}

void replay_request_seek(uint32_t target) { request_seek(target, TRUE); }
void replay_request_drag(uint32_t target) { request_seek(target, FALSE); }

void replay_request_relative(int delta_frames) {
    int64_t next = (int64_t)heading_for() + delta_frames;
    next = leave_empty((uint32_t)min(max(next, 1), (int64_t)run_total), delta_frames < 0);
    uint32_t to = landing((uint32_t)next);
    unsigned part = part_at((uint32_t)next);
    // Back past a restart, the part before it goes on from its end.
    if (delta_frames < 0 && to > next && part)
        to = leave_empty(max(1, parts[part].offset - min(to - (uint32_t)next, parts[part].offset - 1)), TRUE);
    replay_request_seek(to);
}

void replay_step_frame(int delta) {
    if (live.on)
        return;
    InterlockedExchange(&paused_flag, 1);
    if (req_seek || seek_target || delta < 0) {
        replay_request_relative(delta);
        replay_ui_touch();
    } else if (delta > 0 && at_the_end()) {
        replay_ui_touch();
    } else if (delta > 0 && !opening.on && frame == rec->frame_count) {
        replay_request_seek(parts[next_part(rec - parts)].offset + 1);
    } else if (delta > 0) {
        InterlockedIncrement(&req_step_fwd);
        replay_ui_touch();
    }
}

void replay_adjust_speed(int delta) {
    if (live.on)
        return;
    int cur = (int)InterlockedCompareExchange(&speed_idx, 0, 0);
    int next = cur + delta;
    if (next < 0) next = 0;
    if (next >= SPEED_COUNT) next = SPEED_COUNT - 1;
    InterlockedExchange(&speed_idx, next);
    replay_ui_touch();
}

void replay_cycle_speed(void) {
    if (live.on)
        return;
    int cur = (int)InterlockedCompareExchange(&speed_idx, 0, 0);
    InterlockedExchange(&speed_idx, (cur + 1) % SPEED_COUNT);
    replay_ui_touch();
}

void replay_reset_speed(void) {
    InterlockedExchange(&speed_idx, DEFAULT_SPEED_INDEX);
    replay_ui_touch();
}

void replay_jump_level(int direction) {
    uint32_t at = heading_for(), target = direction < 0 ? landing(1) : run_total;
    for (uint32_t i = 0; i < marker_count; ++i) {
        if (markers[i].kind != REPLAY_MARKER_LEVEL && markers[i].kind != REPLAY_MARKER_RESTART)
            continue;
        uint32_t to = landing(markers[i].frame);
        if (direction < 0 && to + 90 < at)
            target = max(target, to);
        else if (direction > 0 && to > at)
            target = min(target, to);
    }
    replay_request_seek(target);
}

void replay_stop_now(void) {
    tell_launcher("ended", "stopped");
    TerminateProcess(GetCurrentProcess(), 0);
}

// --- Public entry points -------------------------------------------------------------------------

BOOL replay_init(BOOL linked) {
    WCHAR path[4096];
    const DWORD room = sizeof(path) / sizeof(path[0]);
    if (resolve_env_path(L"PODRACE_PC_REPLAY", path, room)) {
        if (linked) {
            say("cannot link and play a replay at the same time");
            return FALSE;
        }
        return init_playback(path);
    }
    if (resolve_env_path(L"PODRACE_PC_RECORD", path, room)) {
        if (!replay_record(path, !linked))
            say("playing on without a replay");
        else if (!linked)
            repair_alone();
    }
    return TRUE;
}

void replay_step(int *flag) {
    step_flag = flag;
    replay_record_flag(flag);
}

void replay_leaving(void) {
    if (playing)
        leave_history();
    else
        replay_record_leave();
}

void replay_room_built(unsigned at, BOOL reseeded) {
    if (playing)
        play_room();
    else
        replay_room(at, reseeded);
}

unsigned replay_current(void) { return playing ? frame : replay_recorded(); }
BOOL replay_playing(void) { return playing; }
BOOL replay_fast(void) { return playing && (fast || video_on() || seek_target > 0 || paused_flag); }
BOOL replay_preparing(void) { return playing && preparing; }
BOOL replay_unseen(void) { return playing && (preparing || video_on()); }
BOOL replay_skip_render(void) { return playing && skip_render; }
BOOL replay_starting(void) { return playing && !live.on && !started && !fast && !video_on() && frame && !movie_on(); }
BOOL replay_seeking(void) { return playing && seek_target; }
BOOL replay_at_normal_speed(void) {
    return !seek_target && !paused_flag && !replay_ui_dragging() && speed_idx == DEFAULT_SPEED_INDEX;
}
BOOL replay_has_movie(unsigned at) { return playing && rec->movie && rec->movie == at; }
BOOL replay_paused(void) { return playing && InterlockedCompareExchange(&paused_flag, 0, 0) != 0; }
