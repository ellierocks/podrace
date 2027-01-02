// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

// What the partner's pads say about a step that ran on a prediction.
typedef enum { STEP_UNKNOWN, STEP_RIGHT, STEP_WRONG } StepVerdict;

// The first wrong step after `confirmed` and before `end`, or 0. Only final pads right behind each
// other count: `right` is the last step they bear out, or `confirmed`.
static inline unsigned first_wrong(unsigned confirmed, unsigned end, StepVerdict (*judge)(unsigned frame),
                                   unsigned *right) {
    for (*right = confirmed; *right + 1 < end; ++*right) {
        StepVerdict verdict = judge(*right + 1);
        if (verdict != STEP_RIGHT)
            return verdict == STEP_WRONG ? *right + 1 : 0;
    }
    return 0;
}

#ifdef _WIN32
#include <windows.h>
#include "pad-word.h"

BOOL link_start(void);
void link_frame(PadWord pads[2]);
void link_step(int *flag);
BOOL link_settle(PadWord pads[2]);
// The two games stopped matching. Lasts until both restart.
BOOL link_desynced(void);
BOOL link_predicting(void);
BOOL link_replaying(void);
// Nobody will see what this step draws: a replay's, or most of a test run with pair.py --fast.
BOOL link_undrawn(void);
// The game keeps this step's picture to show for many steps, so it is drawn even in a replay.
BOOL link_keeps_picture(void);
void link_draw(BOOL begins); // Between the game's Update and its swap.
void link_keep_picture(void); // The game copies this one too, so it is drawn even if it isn't shown.
// For the wait before the next step, which hasn't read its pads yet. link_arm_pre_correction() is
// TRUE when a step has to be corrected now. The game's loop then has to go round, unpaced, with
// link_pre_correcting() and link_replaying() TRUE, until link_finish_pre_correction() is TRUE after
// a draw. The event is set when the partner's pads arrive.
HANDLE link_wake_event(void);
BOOL link_arm_pre_correction(double slack_ms);
BOOL link_pre_correcting(void);
BOOL link_finish_pre_correction(void);
BOOL link_retry(void);
BOOL link_room(void); // Just before the game builds a room.
unsigned link_current(void);
double link_sample_ms(unsigned frame);
void link_fallback(void);
int link_ping_ms(void);
int link_seat(void);
// Ends the run for a fast restart, telling the launcher "reset".
void link_reset(void);
// hooks.c runs this on the game's thread while it waits for the partner.
void link_waiting(void);
#endif
