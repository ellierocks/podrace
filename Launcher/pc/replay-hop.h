// SPDX-License-Identifier: GPL-2.0-or-later
// Part of replay.c. Ways to a place without playing all of the run up to it: from a moment that another game has kept, or
// by the recording's own states. Those have what changed since their room began, so each needs the start of its room.
#pragma once

enum { HOP = 100 };     // Steps that could be played in the time it takes to put in a state.
enum { TRIES = 64 };

// The last state of the room that begins at `base`, up to this step, or NULL.
static const State *state_for(const Recording *r, uint32_t base, uint32_t until) {
    const State *best = NULL;
    for (uint32_t i = 0; i < r->state_count && r->states[i].head.base <= base; ++i)
        if (r->states[i].head.base == base && r->states[i].head.frame <= until && !r->states[i].unfit)
            best = &r->states[i];
    return best;
}

// The next room that there is a state of, or 0.
static uint32_t next_start(const Recording *r, uint32_t after) {
    for (uint32_t i = 0; i < r->state_count; ++i)
        if (r->states[i].head.base > after)
            return r->states[i].head.base;
    return 0;
}

// About how many steps' time it takes from there to `goal`, by states up to `until`.
static uint32_t steps_to(const Recording *r, uint32_t from, uint32_t until, uint32_t goal) {
    uint32_t total = 0;
    while (trusted && from < goal) {
        const State *s = state_for(r, from, until);
        if (s && s->head.frame > from + HOP) {
            total += HOP;
            from = s->head.frame;
        }
        const uint32_t next = next_start(r, from);
        if (!next || next > goal)
            break;
        total += next - from;
        from = next;
    }
    return total + goal - from;
}

// The first step of the pause that this one is in, or 0.
static uint32_t pause_start(uint32_t at) {
    uint32_t i = 0, first = 0;
    while (i < rec->check_count && rec->checks[i].frame <= at)
        ++i;
    while (i-- && rec->checks[i].words && get_u32(rec->checks[i].words + 3 * 4))
        first = rec->checks[i].frame;
    return first;
}

// --- What the game froze --------------------------------------------------------------------------

// Steps that turned out to show what was frozen at another.
static struct {
    const Recording *of;
    uint32_t froze, until;
} learned[64];

static void learn(uint32_t froze, uint32_t at) {
    static unsigned next;
    for (unsigned i = 0; i < ARRAYSIZE(learned); ++i)
        if (learned[i].of == rec && learned[i].froze == froze) {
            learned[i].until = max(learned[i].until, at);
            return;
        }
    const unsigned to = next++ % ARRAYSIZE(learned);
    learned[to].of = rec;
    learned[to].froze = froze;
    learned[to].until = at;
}

static uint32_t frozen_for(uint32_t at) {
    uint32_t froze = replay_graphics_froze();
    for (unsigned i = 0; !froze && i < ARRAYSIZE(learned); ++i)
        if (learned[i].of == rec && at > learned[i].froze && at <= learned[i].until)
            froze = learned[i].froze;
    return froze ? froze : replay_cache_shows(this_part(), at);
}

// Has that made on the way to the place that playback is going to. It can freeze something at each of several steps, of
// which each is in the next. FALSE if that is so already.
static BOOL make(unsigned part, uint32_t froze) {
    if (making.first && froze >= making.first)
        return FALSE;
    if (!making.first || making.first - froze > 30 || replay_cache_starts(part, froze, making.first) ||
        next_start(&parts[part], froze) - froze <= making.first - froze)
        making.last = froze;
    making.first = froze;
    return TRUE;
}

// Once what this step shows is needed: puts in place what the game froze before, or goes to have that made. FALSE then.
static BOOL settle_frozen(BOOL needed) {
    BOOL right, made = FALSE;
    GraphicsContent c = {0};
    if (!replay_graphics_shows(&right) || right)
        return TRUE;
    const uint32_t froze = frozen_for(frame);
    if (froze && froze < frame && (made = replay_cache_frozen(this_part(), froze, &c))) {
        learn(froze, frame);
        if (c.data && replay_graphics_put_frozen(&c))
            return TRUE;
    }
    if (!needed)
        return TRUE;
    if (tries++ >= TRIES || (froze && froze >= frame) || made || (!froze && came_from <= replay_cache_first(this_part()))) {
        say("what frame %u shows that the game froze can't be made again", frame);
        return TRUE;
    }
    if (froze) {
        learn(froze, frame);
        make(this_part(), froze);
        go_until = UINT32_MAX;
    } else {
        // It was before the step that playback came from. A menu can be open for long.
        const uint32_t paused = pause_start(frame);
        go_until = min(came_from - 1, paused > 2 ? paused - 2 : UINT32_MAX);
    }
    InterlockedCompareExchange(&req_seek, (LONG)seek_target, 0);
    req_part = this_part();
    return FALSE;
}

// --- Choosing -------------------------------------------------------------------------------------

typedef struct {
    unsigned lane;
    uint32_t from; // 0 if there is none, or the step that the game is at.
} Way;

static Way best_way(unsigned part, uint32_t target) {
    const Recording *r = &parts[part];
    uint32_t goal = making.first ? making.first : target;
    GraphicsContent c;
    for (uint32_t froze; (froze = replay_cache_shows(part, goal)) && !replay_cache_frozen(part, froze, &c) && make(part, froze);)
        goal = froze;
    const uint32_t until = min(goal > REPLAY_REFLECTED ? goal - REPLAY_REFLECTED : 1, go_until);
    Way best = {FILL, replay_cache_nearest(part, FILL, min(goal, go_until))};
    uint32_t cost = best.from ? steps_to(r, best.from, until, goal) : UINT32_MAX;
    const BOOL known = replay_cache_nearest(part, FILL, UINT32_MAX) >= goal;
    const uint32_t room = known ? 0 : replay_cache_nearest(part, ROOMS, min(goal, go_until));
    if (room && steps_to(r, room, until, goal) < cost) {
        best = (Way){ROOMS, room};
        cost = steps_to(r, room, until, goal);
    }
    if (r != rec || frame >= goal || frame > go_until || spoiled)
        return best;
    // Going on from here needs nothing put in place.
    if (known ? best.from <= frame + 30 && !replay_cache_starts(part, frame, best.from) : steps_to(r, frame, until, goal) <= cost + HOP)
        best = (Way){FILL, frame};
    return best;
}

// --- Going ----------------------------------------------------------------------------------------

// Two clocks that only pictures go by, for what moves on textures, aren't in the recording's states. 518cb0 adds to `shown`
// right after 50fd40 has counted one more of the same steps, and that count is in the states. 51e2b0 adds to `drawn` at the
// end of each step that leaves the game unpaused, which a recording says of each. One by one, as the sums are rounded.
static void move_clocks(uint32_t from, uint32_t to, uint32_t counted) {
    volatile float *drawn = (float *)0x77c0d4, *shown = (float *)0x2fc94fc;
    const float tenth = *(const float *)0x77c0d0, sixtieth = *(const float *)0x32956a4;
    BOOL paused = FALSE;
    for (uint32_t at = from, c = 0; at < to; ++at) {
        for (; c < rec->check_count && rec->checks[c].frame <= at + 1; ++c)
            paused = rec->checks[c].words && get_u32(rec->checks[c].words + 3 * 4);
        if (!paused)
            *drawn += tenth;
    }
    for (uint32_t i = 0; i < *(const uint32_t *)0x2f53e08 - counted; ++i)
        *shown += sixtieth;
}

static BOOL put_in(const State *s) {
    const char *why = NULL;
    const uint32_t from = frame, counted = *(const uint32_t *)0x2f53e08;
    if (!snapshot_save(frame, *step_flag))
        return FALSE;
    if (!state_apply(&s->head, s->data + sizeof(s->head), &why)) {
        snapshot_load(frame, step_flag);
        say("replay state at frame %u not used: %s", s->head.frame, why);
        return FALSE;
    }
    frame = came_from = s->head.frame;
    move_clocks(from, frame, counted);
    memcpy(*(void **)0x32b74a0, (void *)0x32b7300, 64); // The camera, on the game's heap. The last step left it as this.
    *step_flag = (int)s->head.flag;
    snapshot_save(frame, *step_flag);
    undo_start = undo_end = 0;
    reset_cursors_to(frame);
    replay_graphics_hopped();
    uint32_t words[STATE_WORDS];
    step_hash = game_state(words);
    return TRUE;
}

// At the start of a room: goes on to the last state that is of any use on the way.
static void hop(void) {
    if (!trusted || live.on || replay_text.on || !snapshot_allowed(step_flag) || state_base() != frame)
        return;
    const uint32_t lead = replay_graphics_adapts() ? ADAPTED : video_on() ? VIDEO_LEAD : REPLAY_REFLECTED;
    uint32_t goal;
    if (preparing) {
        if (!replay_cache_scouting())
            return;
        goal = UINT32_MAX;
    } else if (video_on()) {
        goal = video_froze[0] ? min(video_froze[0], video_first) : video_first;
    } else {
        goal = making.first ? making.first : seek_target;
        if (!seek_target || req_seek || &parts[seek_part] != rec || replay_cache_last() >= goal)
            return;
    }
    const State *s = goal > lead ? state_for(rec, frame, min(goal - lead, go_until)) : NULL;
    if (s && s->head.frame > frame + HOP && put_in(s) && !preparing)
        hopped = frame;
}

// The game that prepares first goes through the whole run like that, which takes seconds, and keeps each room's start. Then
// it plays every step. TRUE as it starts to.
static BOOL scout(void) {
    static enum { NOT_YET, GOING, OVER } state;
    if (!preparing || state == OVER || !movable() || !replay_cache_first(this_part()))
        return FALSE;
    if (state == NOT_YET) {
        state = trusted && next_start(rec, frame) && rec->frame_count > frame + 3600 ? GOING : OVER;
        scout_started = pacing_now_ms();
        if (state == GOING)
            replay_cache_scout();
        return FALSE;
    }
    if (!apart && !strayed && next_start(rec, frame))
        return FALSE;
    if (next_start(rec, frame))
        say("rooms after frame %u can't be gone to yet", frame);
    if (state_base() == frame)
        return FALSE; // That one is kept as this step goes on.
    state = OVER;
    const uint32_t first = replay_cache_first(this_part());
    if (!load_moment(this_part(), FILL, first, room_flag))
        return FALSE;
    say("replay went through its rooms in %.1f ms", pacing_now_ms() - scout_started);
    if (env_flag(L"PODRACE_PC_TEST_ROOMS")) // Testing only: what a viewer does before there is more.
        Sleep(INFINITE);
    step_flag = replay_text.on ? NULL : room_flag;
    frame = first;
    apart = strayed = FALSE;
    checked = skipped = differences = corrections = put_right = 0;
    first_what[0] = 0;
    reset_cursors_to(frame);
    return TRUE;
}

// A recording of another computer: whether its states are what this game has at their steps, so that from then on a game
// here can go by them. Those that aren't are told to the launcher.
static void check_states(void) {
    static uint32_t next;
    if (!preparing || trusted)
        return;
    for (; next < rec->state_count && rec->states[next].head.frame <= frame; ++next) {
        const State *s = &rec->states[next];
        if (s->head.frame != frame || !snapshot_allowed(step_flag) || !snapshot_save(frame, *step_flag) ||
            state_differs(&s->head, s->data + sizeof(s->head)))
            tell_launcher("unfit", "%u", s->head.frame);
    }
}
