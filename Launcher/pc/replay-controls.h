// SPDX-License-Identifier: GPL-2.0-or-later
// Part of replay.c. What the viewer's controls show and do.
#pragma once

// --- UI state & interactive controls -------------------------------------------------------------

const char *replay_live(void) {
    if (!live.on)
        return NULL;
    return live.waiting && pacing_now_ms() - live.waiting > 1500 ? "Waiting for the run" : seek_target ? "Catching up" : "Live";
}

void replay_ui_snapshot(ReplayUiState *out) {
    out->frame = opening.on ? parts[opening.part].offset + opening.frame : rec->offset + frame;
    out->ms = opening.on ? (uint32_t)opening.ms : replay_time(out->frame);
    out->first = view_first;
    out->last = view_end();
    out->target = seek_target ? parts[seek_part].offset + seek_target : 0;
    replay_cache_poll();
    out->ready_count = 0;
    for (unsigned i = 0; i < part_count && out->ready_count < ARRAYSIZE(out->ready); ++i) {
        unsigned last = replay_cache_nearest(i, FILL, UINT32_MAX);
        // One bar for those that follow each other.
        uint32_t *before = out->ready_count ? out->ready[out->ready_count - 1] : NULL;
        if (last && before && before[1] + REPLAY_CACHE_EVERY * 2 >= parts[i].offset)
            before[1] = parts[i].offset + last;
        else if (last)
            memcpy(out->ready[out->ready_count++], (uint32_t[2]){parts[i].offset + 1, parts[i].offset + last}, 8);
    }
    out->paused = InterlockedCompareExchange(&paused_flag, 0, 0) != 0;
    out->seeking = seek_target != 0;
    out->percent = &parts[seek_part] == rec && long_seek(pacing_now_ms()) && frame < seek_target
                       ? (int)(100ull * (frame - min(seek_from, frame)) / (seek_target - min(seek_from, frame)))
                       : -1;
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
    return max(at, parts[part].offset + replay_cache_first(part));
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
    target = leave_empty(min(max(target, view_first), view_end()), FALSE);
    unsigned part = part_at(target);
    uint32_t local = target - parts[part].offset;
    BOOL here = &parts[part] == rec;
    if (replay_ui_dragging() && !exact && !in_opening(part, local)) {
        // While the pointer moves, the closest kept picture is there at once. The exact one follows as it rests.
        uint32_t kept = max(max(replay_cache_nearest(part, FILL, local), replay_cache_nearest(part, ROOMS, local)), replay_cache_first(part));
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
    next = leave_empty((uint32_t)min(max(next, (int64_t)view_first), (int64_t)view_end()), delta_frames < 0);
    uint32_t to = landing((uint32_t)next);
    unsigned part = part_at((uint32_t)next);
    // Back past a restart, the part before it goes on from its end.
    if (delta_frames < 0 && to > next && parts[part].offset >= view_first)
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
    uint32_t at = heading_for(), target = direction < 0 ? landing(view_first) : view_end();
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
