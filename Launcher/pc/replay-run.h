// SPDX-License-Identifier: GPL-2.0-or-later
// Part of replay.c. Opens a run: the timeline of its parts, each part's recording, and one that is still going on.
#pragma once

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

// All of the run, from the launcher: each part's place, length and files, what to show of them if not all, then the
// markers and rooms. These are only positions and labels, never the game's state.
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
        } else if (sscanf(line, "view %u %u", &at, &end) == 2) {
            if (!at || end < at || end > run_total)
                return FALSE;
            view_first = at;
            view_last = end;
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
    // The launcher deletes what it unpacked for this game when it stops it, which may be now.
    HANDLE file = CreateFileW(rec->path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, NULL, OPEN_EXISTING,
                              FILE_ATTRIBUTE_NORMAL, NULL);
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

// The next part that has something to show, or part_count.
static unsigned next_part(unsigned part) {
    do
        ++part;
    while (part < part_count && hidden(part));
    return part < part_count && parts[part].offset < view_end() ? part : part_count;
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
