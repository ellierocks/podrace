// SPDX-License-Identifier: GPL-2.0-or-later
// Shows this player's frame rate and ping in the game's own text.
#include "mod.h"
#include "options.h"

// In the strips above the portraits and below the hints, clear of the input display and the room timer too.
// The line at the edge of the screen is the frame rate, or the ping without it.
typedef struct {
    float x;
    ModAlign align;
    int bottom;
} Place;
static const Place places[] = {
    [OPTION_PLACE_TOP_LEFT] = {48, MOD_ALIGN_LEFT, 0},
    [OPTION_PLACE_TOP] = {320, MOD_ALIGN_CENTRE, 0},
    [OPTION_PLACE_TOP_RIGHT] = {592, MOD_ALIGN_RIGHT, 0},
    [OPTION_PLACE_BOTTOM_LEFT] = {48, MOD_ALIGN_LEFT, 1},
    [OPTION_PLACE_BOTTOM] = {320, MOD_ALIGN_CENTRE, 1},
    [OPTION_PLACE_BOTTOM_RIGHT] = {592, MOD_ALIGN_RIGHT, 1},
};
static const float SIZE = 0.35f, HEIGHT = 22, LINE = 18; // At 100%: the text, how high that is, and from one line to the next.

static void draw(void) {
    const Place *place = &places[mod_options->place];
    float size = mod_options->size / 100.0f;
    float y = place->bottom ? 480 - HEIGHT * size : 0, line = place->bottom ? -LINE * size : LINE * size;
    if (mod_options->fps) {
        mod_stat(MOD_FPS, place->x, y, SIZE * size, mod_options->colour, place->align);
        y += line;
    }
    if (mod_options->ping)
        mod_stat(MOD_PING, place->x, y, SIZE * size, mod_options->colour, place->align);
}

const Mod mod = {.made_for = MOD_INTERFACE, .draw = draw};
