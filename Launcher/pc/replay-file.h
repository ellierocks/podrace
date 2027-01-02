// SPDX-License-Identifier: GPL-2.0-or-later
// Part of replay.c. What a recording holds, read from its chunks. The file may be a stranger's.
#pragma once

// --- The file ------------------------------------------------------------------------------------

typedef struct {
    uint32_t frame, hash;
    const uint8_t *words; // The state it's the hash of, or NULL.
} Check;

typedef struct {
    StateHead head;
    const uint8_t *data; // Points into file_data.
    BOOL unfit;          // It isn't what the game had at that step, so it isn't used.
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
    uint32_t *unfit, unfit_count, unfit_room; // The steps of states that aren't used.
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

static BOOL spilled; // The last SWITCHES chunk is from before 1.1.1, see pad_unspilled.

static BOOL load_switches(const PodpChunk *c) {
    spilled = c->size % 5 == 0;
    for (uint32_t i = 0; i + 5 <= c->size; i += 5) {
        uint32_t f = get_u32(c->data + i), held = c->data[i + 4];
        if (!f || f > rec->frame_count || held > (spilled ? 63 : 15))
            return FALSE;
        rec->pads[f - 1][0] |= (held & 3) << 16;
        rec->pads[f - 1][1] |= (held >> 2 & 3) << 16;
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
        PadWord *pad = rec->pads[f - 1];
        if (spilled && (pad[0] | pad[1]) & PAD_SWITCHES)
            pad[1] = pad_unspilled(pad[0], pad[1], f > 1 ? rec->pads[f - 2][1] : 0);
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
            rec->states[rec->state_count++] = (State){head, c.data, FALSE};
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
