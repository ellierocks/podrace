// SPDX-License-Identifier: GPL-2.0-or-later
// An example with one of every kind of option. mod.json declares them, and options.h is made from that.
#include "mod.h"
#include "options.h"
#include <stdio.h>

typedef struct {
    unsigned count;
} State;
MOD_KEEP(State, state);

static void step(const ModStep *now) {
    for (int player = 0; player < 2; ++player)
        state->count += mod_pressed(&now->pads[player], mod_options->press);
}

static void draw(void) {
    if (!mod_options->panel)
        return;
    float size = mod_options->size / 100.0f, width = 200 * size;
    float x = mod_options->corner == OPTION_CORNER_LEFT ? 48 : 592 - width;
    char line[32];
    snprintf(line, sizeof(line), "Pressed %u", state->count);
    mod_box(x, 200, width, 60 * size, 0, 0.5f);
    mod_text(x + 8 * size, 206, 0.45f * size, mod_options->colour, MOD_ALIGN_LEFT, mod_options->title);
    mod_text(x + 8 * size, 206 + 26 * size, 0.4f * size, MOD_RGB(255, 255, 255), MOD_ALIGN_LEFT, line);
}

const Mod mod = {.made_for = MOD_INTERFACE, MOD_MEMORY(state), .step = step, .draw = draw};
