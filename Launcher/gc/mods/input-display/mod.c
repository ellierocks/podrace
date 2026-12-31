// SPDX-License-Identifier: GPL-2.0-or-later
// Shows each player's stick and buttons with the game's own ring and letters, and buttons drawn to match.
#include "mod.h"
#include "options.h"
enum { TURNED = 2 }; // ART_X.
#include "pad.h"

// --- The art, in the empty strip at the bottom of the sheet of the game's font
enum { SHEET = 512, PAINTED_X = 4, PAINTED_Y = 482 }; // A place that is clear until the drawings are in.
static const Cell cells[ARTS] = {
    [ART_LARGE] = {0, 478, 32, 32}, [ART_X] = {33, 478, 47, 30},  [ART_Y] = {81, 478, 47, 32},
    [ART_SMALL] = {129, 478, 26, 26}, [ART_PILL] = {156, 478, 32, 15}, [ART_SHINE] = {189, 478, 26, 21},
};
static const Cell letters[BUTTONS] = {
    [JUMP] = {2, 7, 36, 40},     [ATTACK] = {40, 7, 32, 41},      [SPECIAL] = {291, 68, 32, 40},
    [TAG] = {325, 67, 33, 41}, [SHOULDER_L] = {366, 7, 26, 40}, [SHOULDER_R] = {75, 67, 33, 41},
};

static float root(float value) {
    float guess = value > 1 ? value / 2 : 1;
    for (int i = 0; i < 12; ++i)
        guess = (guess + value / guess) / 2;
    return guess;
}

// The nearest of the sheet's palette. It has greys, and black that can be seen through.
static int nearest(Texel texel)
{
    static const struct { uint8_t colour, value; } clear[] = {{2, 0}, {9, 36}, {7, 72}, {0, 109}, {4, 182}, {11, 218}, {3, 255}},
                                                   greys[] = {{3, 17}, {12, 85}, {5, 136}, {14, 170}, {10, 204}, {15, 221}, {1, 255}};
    int solid = texel.alpha > 0.93f, best = 0;
    float value = 255 * (solid ? texel.shade : texel.alpha), least = 999;
    for (int i = 0; i < 7; ++i) {
        float off = value - (solid ? greys : clear)[i].value;
        off = off < 0 ? -off : off;
        if (off < least)
            least = off, best = (solid ? greys : clear)[i].colour;
    }
    return best;
}

static void paint(uint8_t *sheet)
{
    for (int which = 0; which < ARTS; ++which) {
        const Cell *cell = &cells[which];
        for (int row = 0; row < cell->high; ++row)
            for (int column = 0; column < cell->wide; ++column) {
                Texel one = texel(which, which == TURNED ? middle(which, row, column) : middle(which, column, row));
                if (which == ART_SHINE) // There is no white that can be seen through.
                    one.alpha = one.alpha > 0.5f;
                int x = cell->x + column, y = cell->y + row, colour = nearest(one);
                uint8_t *two = sheet + ((y / 8 * (SHEET / 8) + x / 8) * 8 + y % 8) * 4 + x % 8 / 2;
                *two = x & 1 ? (*two & 0xf0) | colour : (*two & 0x0f) | colour << 4;
            }
    }
}

// The sheet of the game's font, which holds its button prompts, or null.
static uint8_t *font_sheet(void) {
    const uint8_t *font = MOD_VALUE(const uint8_t *, 0x80408c7c);
    if (!font)
        return 0;
    uint32_t id = MOD_VALUE(uint32_t, MOD_VALUE(uint32_t, font + 0x40) + 0xf4);
    const uint8_t *texture = id ? MOD_VALUE(const uint8_t *, 0x8021fcb0 + 4 * (id - 1)) : 0;
    if (!texture || MOD_VALUE(uint16_t, texture + 4) != SHEET || MOD_VALUE(uint16_t, texture + 6) != SHEET)
        return 0;
    return MOD_VALUE(uint8_t *, texture + 0xc);
}

// Starts a shape of the kind that the game draws letters with. False without the font.
static int begin(void)
{
    const uint8_t *font = MOD_VALUE(const uint8_t *, 0x80408c7c);
    if (font)
        MOD_GAME(void, 0x800374c8, (int, int, void *))(4, 7, MOD_VALUE(void *, font + 0x40));
    return font != 0;
}

static uint32_t part(float value) { return value >= 1.99f ? 255 : (uint32_t)(value * 128); } // Doubled later.

static void quad(float x0, float y0, float x1, float y1, float u0, float v0, float u1, float v1, int turned, Colour colour)
{
    uint32_t tint = 128u << 24 | part(colour.blue) << 16 | part(colour.green) << 8 | part(colour.red);
    for (int i = 0; i < 4; ++i) {
        int right = i == 1 || i == 2, down = i >= 2;
        MOD_GAME(void, 0x8003777c, (float, float))(((turned ? down : right) ? u1 : u0) / SHEET,
                                                   ((turned ? right : down) ? v1 : v0) / SHEET);
        MOD_GAME(void, 0x80037788, (uint32_t))(tint);
        MOD_GAME(void, 0x800377ac, (float, float, float))(right ? x1 : x0, (down ? y1 : y0) * 224 / 480, 0);
    }
}

// --- The display
// An object the HUD has loaded, facing the screen.
static void icon(int index, float x, float y, float size, float away) {
    const uint8_t *level = MOD_VALUE(const uint8_t *, 0x80409410);
    const void *object = level + 0x76c + 16 * index;
    if (!level || !MOD_GAME(int, 0x800130f4, (const void *))(object))
        return;
    float place[16] = {size, 0, 0, 0, 0, size, 0, 0, 0, 0, size, 0,
                       (x / 320 - 1) * MOD_VALUE(float, 0x8040b098),
                       (1 - y / 240) * MOD_VALUE(float, 0x8040b094), away, 1};
    MOD_GAME(void, 0x8000d134, (float *, const float *, const void *))(place, place, (const void *)0x80313268);
    MOD_GAME(int, 0x800272a0, (const void *, const float *, float))(object, place, 1);
}

// Whether the game keeps this picture as the still behind the pause menu. Its ring shows for the whole pause,
// as the game draws no objects over it. The rest would show through what is drawn over it.
#define KEPT_AS_STILL MOD_VALUE(int, 0x80407f5c)

// The hint keeps its state, time and sounds, as the game sees to those elsewhere.
static void no_hint(void) {}

static int playing(int player) {
    const uint8_t *object = MOD_VALUE(const uint8_t *, 0x801d5338 + 4 * player);
    return object && (MOD_VALUE(uint32_t, object + 0x20c) & 0x01000000);
}

static void step(const ModStep *now)
{
    uint8_t *sheet = font_sheet();
    // They go in again if the game loads its font again.
    if (sheet && MOD_VALUE(uint32_t, sheet + ((PAINTED_Y / 8 * 64 + PAINTED_X / 8) * 8 + PAINTED_Y % 8) * 4) == 0x22222222) {
        paint(sheet);
        MOD_GAME(void, 0x8015d900, (void *, uint32_t))(sheet, SHEET * SHEET / 2);
    }
    step_state(now);
}

static void draw(void) {
    // The HUD is away in scenes and fades, and in levels that aren't played. So is this.
    const uint8_t *level = MOD_VALUE(const uint8_t *, 0x80409410);
    if (MOD_VALUE(int, 0x8040afac) || MOD_VALUE(float, 0x80408f00) != -0.1f || !level ||
        (MOD_VALUE(uint32_t, MOD_VALUE(uint32_t, level + 0x1a8) + 4) & 0x4002) != 2)
        return;
    float hud = below(MOD_VALUE(float, 0x8040a6bc));
    for (int player = 0; player < 2; ++player)
        if (state->in[player] && mod_options->players != (player ? OPTION_PLAYERS_ONE : OPTION_PLAYERS_TWO)) {
            float down = below((float)state->in[player] / IN);
            if (hud > down)
                down = hud;
            Point ring = ring_at(player, down);
            // The ring is drawn a little up and towards the middle of the screen from where it is put.
            icon(player ? 200 : 201, ring.x + (player ? 0.75f : -0.75f) * scale(), ring.y + scale(), 0.16f * scale(), 1.001f);
            if (!KEPT_AS_STILL && begin()) {
                controller(player, down);
                MOD_GAME(void, 0x80037864, (void))();
            }
        }
}

// The game writes its hints across the display.
static const ModChange changes[] = {MOD_CALL(0x800d85c4, 0x800d8b70, no_hint)};

const Mod mod = {.made_for = MOD_INTERFACE, MOD_CHANGES(changes), MOD_MEMORY(state), .step = step, .draw = draw};
