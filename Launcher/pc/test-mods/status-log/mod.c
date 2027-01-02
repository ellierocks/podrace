// SPDX-License-Identifier: GPL-2.0-or-later
#include "mod.h"
#include "options.h"
#include <stdio.h>

#define AREA MOD_VALUE(int, 0x772434)
#define TARGET MOD_VALUE(int, 0x772438)
#define PLAYER_1 MOD_VALUE(uint8_t *, 0x78b294)
enum { STATUS_SCREEN = 0x4000 }; // A flag of a level.

typedef struct {
    int area;
    unsigned since;
} State;
MOD_KEEP(State, state);

static void step(const ModStep *now) {
    char line[200];
    if (AREA != state->area) {
        snprintf(line, sizeof(line), "status log: room %d at %u", AREA, now->frame);
        mod_log(line);
        state->area = AREA;
        state->since = 0;
    }
    int shown = AREA >= 0 && AREA < 0x7b && MOD_VALUE(uint8_t *, 0x7731fc) &&
                MOD_VALUE(uint32_t, *(uint32_t *)(MOD_VALUE(uint8_t *, 0x7731fc) + 0x1a8) + 4) & STATUS_SCREEN;
    if (!shown) {
        // Status init takes each player's studs from here.
        if (PLAYER_1 && MOD_VALUE(uint8_t *, PLAYER_1 + 0xed8))
            MOD_VALUE(int, MOD_VALUE(uint8_t *, PLAYER_1 + 0xed8) + 0x140) = mod_options->studs;
        MOD_VALUE(int, 0x329c324) = 0; // Someone can walk over a stud on the way there.
        // Autosave, so that the screen saves and goes on without anyone picking a slot. tour.c does this too.
        MOD_VALUE(int, 0x77be74) = 0;
        MOD_VALUE(int, 0x2f53ba0) = 1;
        return;
    }
    uint32_t save = 2166136261u;
    for (unsigned at = 0x329c120; at < 0x329c330; at++)
        save = (save ^ MOD_VALUE(uint8_t, at)) * 16777619u;
    unsigned entry = MOD_VALUE(uint8_t, 0x79b0be);
    snprintf(line, sizeof(line), "status: %u %u %d %u %d %u %08x %08x %d %d %d %08x %d", now->frame, state->since++, AREA,
             entry, MOD_VALUE(int8_t, 0x79b0a0 + entry), MOD_VALUE(uint8_t, 0x79b0bf), MOD_VALUE(uint32_t, 0x79b0b4),
             MOD_VALUE(uint32_t, 0x79b0b8), MOD_VALUE(int, 0x79b088), MOD_VALUE(int, 0x329c324), TARGET, save,
             MOD_VALUE(uint8_t, 0x79b0d8));
    mod_log(line);
}

const Mod mod = {.made_for = MOD_INTERFACE, MOD_MEMORY(state), .step = step};
