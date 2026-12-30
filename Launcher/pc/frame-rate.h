// SPDX-License-Identifier: GPL-2.0-or-later
// How many frames the game shows in a second, for a player to read. No Windows here, so pacing-test.c can run it.
#pragma once

// The count and the time at the last three looks, half a second apart or more. The newest is the last.
typedef struct {
    double at[3];
    unsigned count[3], frames, looks;
    int fps; // -1 until the first second is over.
} FrameRate;

// A frame was shown at this time. Between two frames of their own times, so that a steady 60 isn't 59 or 61
// by where a second happens to begin.
static inline void frame_rate_shown(FrameRate *r, double now_ms) {
    if (!r->looks)
        r->fps = -1;
    ++r->frames;
    if (r->looks && now_ms - r->at[2] < 499)
        return;
    r->at[0] = r->at[1], r->at[1] = r->at[2], r->at[2] = now_ms;
    r->count[0] = r->count[1], r->count[1] = r->count[2], r->count[2] = r->frames;
    if (r->looks < 3 && ++r->looks < 3)
        return;
    r->fps = (int)((r->count[2] - r->count[0]) * 1000.0 / (r->at[2] - r->at[0]) + 0.5);
}
