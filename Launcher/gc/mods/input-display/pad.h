// SPDX-License-Identifier: GPL-2.0-or-later
// The controller that the Input display draws: its drawings, where they go and how they move. The GameCube
// and PC mods have the same copy of this file, and Launcher/podrace/src/pad_art.rs has the same numbers for the
// launcher's window. The mods' tests check that the copies match, and the launcher's that its numbers do.
//
// The places are M'Overlay's (https://github.com/bkacjios/m-overlay), made to fit around the game's own
// portrait ring. The look is that of the game's button prompts.
//
// mod.c has what differs between the games: where all this is in the sheet of the font, how to draw from it,
// how large a texel of the shine is, and how many slices a letter is in.
#pragma once

enum { BUTTONS = 7, JUMP = 0, ATTACK, SPECIAL, TAG, START, SHOULDER_L, SHOULDER_R }; // In the order of their bits.
typedef struct {
    ModPad pads[2];
    uint8_t held[2][BUTTONS]; // Steps since it was pressed, from 1, or 0.
    uint8_t left[2][BUTTONS]; // Steps of its fade that are left after it was let go.
    uint8_t tilt[2];          // The same for the stick.
    uint8_t in[2];            // How far a player's display has come in, up to IN.
} State;
MOD_KEEP(State, state);
enum { IN = 30, FADE = 8 };
// The size of a button on the steps after it is pressed, which ends at the last, and as it fades. The gaps
// have room for it.
static const float POP[] = {1.06f, 1.12f, 1.1f, 1.08f, 1.06f};
static const float LAND[FADE + 1] = {1, 1, 1, 1, 1.01f, 1.02f, 1.03f, 1.04f, 1.05f};

typedef struct { float x, y; } Point;
typedef struct { float red, green, blue; } Colour; // 1 is full.

// --- The places, from the middle of the ring. The screen is 640 by 480.
static const float RING_X = 72, RING_Y = 419; // From the side, as the HUD's portraits are.
static const float RING = 24.8f, CAP = 14, HOLLOW = 8.6f, TRAVEL = 13, LEAN = 2.2f;
static const Point A_AT = {69, -1.6f}, B_AT = {44.5f, 16.4f}, START_AT = {38.5f, -10};
static const Point L_AT = {0, -37}, R_AT = {89.5f, -37};
// Player 2's ring is on the other side of the buttons, as far from them as Player 1's.
static const float SECOND = 134;
static const float A_SIZE = 16.8f, B_SIZE = 8.6f, START_SIZE = 6.8f;
// X and Y are bent around A. This is the line in their middle: how far it is from A's, which way its middle
// is, and the slope to either end.
static const float BEND = 27.1f, SLOPE = 0.27f, THICK = 7.6f;
static const Point X_WAY = {0.97f, -0.243f}, Y_WAY = {-0.292f, -0.956f};
static const float PILL = 6.5f, THICKNESS = 6.2f; // L and R: how far the middle of either end is, and its radius.
static const float RIM = 1.7f;                   // Every outline is as thick.

// --- The drawings
enum { ART_LARGE, ART_SMALL, ART_X, ART_Y, ART_PILL, ART_SHINE, ARTS };
// What each is of, in the units above: from its left and top, and how large a texel is. The round ones are the lower
// right quarter, which is turned over for the others, with a little more so that no seam shows.
typedef struct { float left, top, texel; } Art;
static const Art arts[ARTS] = {
    [ART_LARGE] = {-1.2f, -1.2f, 0.6f},     [ART_SMALL] = {-0.75f, -0.75f, 0.375f}, [ART_X] = {15.75f, -21.4f, 0.64f},
    [ART_Y] = {-22.4f, -35.1f, 0.64f}, [ART_PILL] = {-13.28f, -6.225f, 0.83f}, [ART_SHINE] = {-15.6f, -15.6f, SHINE_TEXEL},
};
// Where each is in the sheet, and its size. TURNED is the one whose x goes down the sheet, if any: X is taller than the
// room there is on GameCube.
typedef struct { short x, y, wide, high; } Cell;
static const Cell cells[ARTS], letters[BUTTONS]; // In mod.c, with a letter for each button that has one.

static float root(float value);
// Draws a part of the sheet, between places on the screen.
static void quad(float x0, float y0, float x1, float y1, float u0, float v0, float u1, float v1, int turned, Colour colour);
static int playing(int player); // Whether a player is in the game.

static float clamp(float value) { return value < 0 ? 0 : value > 1 ? 1 : value; }
static float length(Point p) { return root(p.x * p.x + p.y * p.y); }

// The way to a place from the nearest of the line that a drawing is around.
static Point way(int which, Point p)
{
    if (which == ART_PILL) {
        p.x -= p.x > PILL ? PILL : p.x < -PILL ? -PILL : p.x;
    } else if (which == ART_X || which == ART_Y) {
        Point to = which == ART_X ? X_WAY : Y_WAY;
        float out = p.x * to.x + p.y * to.y, side = p.y * to.x - p.x * to.y;
        float far = length(p), most = 1 / root(1 + SLOPE * SLOPE);
        Point near = {p.x / (far > 0.1f ? far : 1) * BEND, p.y / (far > 0.1f ? far : 1) * BEND};
        if (out <= 0 || side > out * SLOPE || side < -out * SLOPE) {
            float end = (side > 0 ? SLOPE : -SLOPE) * most * BEND;
            near = (Point){to.x * most * BEND - to.y * end, to.y * most * BEND + to.x * end};
        }
        p.x -= near.x, p.y -= near.y;
    }
    return p;
}

typedef struct { float shade, alpha; } Texel;

// A pale crescent inside the outline at the upper left, where the light is from.
static float crescent(int which, Point p, float inside)
{
    Point here = way(which, p);
    float fine = arts[which].texel;
    float off = length(here), lit = off > 0.1f ? (here.x * -0.6f + here.y * -0.8f) / off : 0;
    float edge = length(way(which, (Point){p.x - 1.4f, p.y - 1.8f})) - inside;
    return clamp(edge / fine + 0.5f) * clamp((inside - 0.4f - off) / fine + 0.5f) * clamp((lit - 0.5f) * 4);
}

// One place of a drawing. The round ones have their own shine, as they come in several sizes.
static Texel texel(int which, Point p)
{
    if (which == ART_SHINE)
        return (Texel){1, crescent(which, p, A_SIZE - RIM)};
    float radius = which == ART_LARGE ? A_SIZE : which == ART_SMALL ? B_SIZE : which == ART_PILL ? THICKNESS : THICK;
    float fine = arts[which].texel, off = length(way(which, p));
    float face = clamp((radius - RIM - off) / fine + 0.5f);
    float shade = which == ART_LARGE || which == ART_SMALL ? 1 : 0.68f + 0.32f * crescent(which, p, radius - RIM);
    return (Texel){0.067f + (shade - 0.067f) * face, clamp((radius - off) / fine + 0.5f)};
}

// The letters, plain and bold, as lines in tenths of a texel from the middle, up to one of no length.
typedef signed char Line[4];
static const Line A[] = {{-80, 98, 0, -98}, {0, -98, 80, 98}, {-52, 42, 52, 42}, {0}};
static const Line B[] = {{-62, -98, -62, 98}, {-62, -98, 20, -98}, {20, -98, 52, -74}, {52, -74, 52, -32}, {52, -32, 20, -6},
                         {-62, -6, 26, -6},   {26, -6, 64, 24},    {64, 24, 64, 70},   {64, 70, 26, 98},   {26, 98, -62, 98}, {0}};
static const Line X[] = {{-66, -98, 66, 98}, {66, -98, -66, 98}, {0}};
static const Line Y[] = {{-72, -98, 0, 6}, {72, -98, 0, 6}, {0, 6, 0, 98}, {0}};
static const Line L[] = {{-44, -98, -44, 98}, {-44, 98, 56, 98}, {0}};
static const Line R[] = {{-58, -98, -58, 98}, {-58, -98, 20, -98}, {20, -98, 56, -70}, {56, -70, 56, -22}, {56, -22, 20, 6},
                         {20, 6, -58, 6},     {8, 6, 66, 98},      {0}};
static const Line *const lines[BUTTONS] = {A, B, X, Y, NULL, L, R};
enum { TALL_TEXELS = 28, WIDE_TEXELS = 26 };
static const float INK = 2.7f;

// One place of a letter, in texels from its middle: white, with a thin dark edge that keeps it clear of its button.
static Texel letter_texel(int button, Point p)
{
    float least = 9999;
    for (const signed char *l = lines[button][0]; l[0] || l[1] || l[2] || l[3]; l += 4) {
        Point a = {l[0] / 10.0f, l[1] / 10.0f}, to = {l[2] / 10.0f - a.x, l[3] / 10.0f - a.y};
        float along = clamp(((p.x - a.x) * to.x + (p.y - a.y) * to.y) / (to.x * to.x + to.y * to.y));
        Point off = {p.x - a.x - along * to.x, p.y - a.y - along * to.y};
        float far = off.x * off.x + off.y * off.y;
        least = far < least ? far : least;
    }
    float far = root(least);
    return (Texel){0.067f + 0.933f * clamp(INK + 0.5f - far), clamp(INK + 1.3f - far)};
}

// The same for a texel of the sheet, from the letter's place there. A slice has a row of the next one at either end,
// so that no seam shows, and the slices are beside each other.
enum { SLICE = TALL_TEXELS / SLICES };
static Texel sliced(int button, int column, int row)
{
    int slice = column / WIDE_TEXELS;
    return letter_texel(button, (Point){column % WIDE_TEXELS + 0.5f - WIDE_TEXELS / 2,
                                        slice * SLICE + row - 0.5f - TALL_TEXELS / 2});
}

// The middle of one of a drawing's texels.
static Point middle(int which, int column, int row)
{
    const Art *art = &arts[which];
    return (Point){art->left + (column + 0.5f) * art->texel, art->top + (row + 0.5f) * art->texel};
}

// --- Drawing it
// Everything is placed for the usual size, then drawn larger or smaller from the player's corner of the screen.
static float scale(void) { return mod_options->size / 100.0f; }

static const Colour WHITE = {1, 1, 1}, GREEN = {0, 0.69f, 0.48f}, RED = {1, 0.14f, 0.03f};
static Colour dim(Colour c, float by) { return (Colour){c.red * by, c.green * by, c.blue * by}; }

// A drawing with the place that is 0, 0 in it at a place on the screen.
static void whole(int which, Point at, float size, Colour colour)
{
    const Art *art = &arts[which];
    const Cell *cell = &cells[which];
    int turned = which == TURNED;
    float left = at.x + art->left * size, top = at.y + art->top * size;
    int wide = turned ? cell->high : cell->wide, high = turned ? cell->wide : cell->high;
    quad(left, top, left + wide * art->texel * size, top + high * art->texel * size, cell->x, cell->y,
         cell->x + cell->wide, cell->y + cell->high, turned, colour);
}

// A round one from its quarter.
static void disc(Point at, float radius, Colour colour)
{
    int which = radius > 11 ? ART_LARGE : ART_SMALL;
    const Cell *cell = &cells[which];
    float far = (cell->wide - 2) * arts[which].texel * radius / (which == ART_LARGE ? A_SIZE : B_SIZE);
    for (int i = 0; i < 4; ++i)
        quad(at.x - (i & 1 ? 0 : far), at.y - (i & 2 ? 0 : far), at.x + (i & 1 ? far : 0), at.y + (i & 2 ? far : 0),
             cell->x + (i & 1 ? 2 : cell->wide), cell->y + (i & 2 ? 2 : cell->high),
             cell->x + (i & 1 ? cell->wide : 2), cell->y + (i & 2 ? cell->high : 2), 0, colour);
}

static void shine(Point at, float radius, float bright)
{
    whole(ART_SHINE, at, (radius - RIM) / (A_SIZE - RIM), dim(WHITE, bright));
}

// A button's letter, HIGH tall. On a grey one that is held it is dark, as the button is nearly white.
static void letter(int which, Point at, float high, float bright)
{
    if (!mod_options->labels)
        return;
    const Cell *cell = &letters[which];
    // What is seen is a little less than the texels it is in.
    float one = high / (2 * (9.8f + INK)), wide = WIDE_TEXELS * one / 2, top = at.y - TALL_TEXELS * one / 2;
    int dark = bright >= 1 && which != JUMP && which != ATTACK;
    for (int i = 0; i < SLICES; ++i)
        quad(at.x - wide, top + i * SLICE * one, at.x + wide, top + (i + 1) * SLICE * one, cell->x + i * WIDE_TEXELS,
             cell->y + 1, cell->x + (i + 1) * WIDE_TEXELS, cell->y + 1 + SLICE, 0,
             dim(WHITE, dark ? 0.1f : 0.3f + 0.7f * bright));
}

// How bright what isn't held is.
static float rest(void) { return mod_options->rest / 100.0f; }
static float fading(int left) { return rest() + (0.8f - rest()) * left / FADE; }
// The grey ones go from dark to nearly white, as M'Overlay's fill in.
static Colour grey(float bright) { return dim(WHITE, bright * (0.3f + 0.7f * bright) * 1.27f); }

// How large and bright a button is. A press is at its brightest at once.
static float look(int player, int button, float *bright)
{
    int held = state->held[player][button], left = state->left[player][button];
    *bright = held ? 1 : fading(left);
    return (held ? POP[held - 1] : LAND[left]) * scale();
}

// Where a place from the ring's middle is on the screen.
static Point place(int player, float down, Point from)
{
    float x = RING_X + from.x, y = RING_Y + from.y + down;
    return (Point){player ? 640 - (640 - x) * scale() : x * scale(), 480 - (480 - y) * scale()};
}

// Where one of the others is: Player 2's buttons are to the left of the ring, in the same order.
static Point button_at(int player, float down, Point from)
{
    if (player)
        from.x += 640 - 2 * RING_X - SECOND;
    return place(player, down, from);
}

static void round_button(int player, int button, Point at, float radius, const Colour *colour)
{
    float bright, size = look(player, button, &bright);
    disc(at, radius * size, colour ? dim(*colour, bright) : dim(grey(bright), 0.68f));
    shine(at, radius * size, bright);
    if (colour)
        letter(button, at, radius * size * (radius > 11 ? 0.82f : 0.98f), bright);
}

// X and Y are drawn from A's middle, and grow from their own.
static void bent(int player, int button, int which, Point a, Point to)
{
    float bright, size = look(player, button, &bright), out = BEND * (scale() - size);
    whole(which, (Point){a.x + to.x * out, a.y + to.y * out}, size, grey(bright));
    out = BEND * scale();
    letter(button, (Point){a.x + to.x * out, a.y + to.y * out}, 8 * size, bright);
}

static void shoulder(int player, int button, Point at)
{
    float bright, size = look(player, button, &bright);
    whole(ART_PILL, at, size, grey(bright));
    letter(button, at, 6.6f * size, bright);
}

static Point ring_at(int player, float down)
{
    return place(player, down, (Point){player ? 640 - 2 * RING_X : 0, 0});
}

static void controller(int player, float down)
{
    // The game's directions reach the edges of a square. The ring is round, so the cap keeps to a circle.
    const ModPad *pad = &state->pads[player];
    Point at = ring_at(player, down), tilt = {pad->x / 22.0f, pad->y / 22.0f};
    float far = length(tilt), size = scale();
    if (!pad->x && !pad->y)
        tilt = (Point){0, 0};
    else if (far > 1)
        tilt.x /= far, tilt.y /= far;
    float bright = pad->x || pad->y ? 1 : fading(state->tilt[player]);
    at.x += tilt.x * TRAVEL * size, at.y += tilt.y * TRAVEL * size;
    disc(at, CAP * size, dim(grey(bright), 0.68f));
    shine(at, CAP * size, bright);
    // Its hollow goes further, so that the cap leans.
    at.x += tilt.x * LEAN * size, at.y += tilt.y * LEAN * size;
    disc(at, HOLLOW * size, dim(grey(bright), 0.52f));

    Point a = button_at(player, down, A_AT);
    round_button(player, START, button_at(player, down, START_AT), START_SIZE, NULL);
    round_button(player, ATTACK, button_at(player, down, B_AT), B_SIZE, &RED);
    bent(player, SPECIAL, ART_X, a, X_WAY);
    bent(player, TAG, ART_Y, a, Y_WAY);
    round_button(player, JUMP, a, A_SIZE, &GREEN);
    if (!mod_options->shoulders)
        return;
    shoulder(player, SHOULDER_L, player ? place(player, down, (Point){640 - 2 * RING_X + L_AT.x, L_AT.y})
                                        : place(player, down, L_AT));
    shoulder(player, SHOULDER_R, button_at(player, down, R_AT));
}

// --- As the game runs
static void step_state(const ModStep *now)
{
    memcpy(state->pads, now->pads, sizeof(state->pads));
    for (int player = 0; player < 2; ++player) {
        const ModPad *pad = &state->pads[player];
        for (int i = 0; i < BUTTONS; ++i) {
            uint8_t *held = &state->held[player][i], *left = &state->left[player][i];
            if (pad->buttons & MOD_JUMP << i) {
                *held += *held < sizeof(POP) / sizeof(*POP);
                *left = FADE + 1;
            } else {
                *held = 0;
                *left -= *left > 0;
            }
        }
        state->tilt[player] = pad->x || pad->y ? FADE + 1 : state->tilt[player] - (state->tilt[player] > 0);
        uint8_t *in = &state->in[player];
        *in = playing(player) ? *in + (*in < IN) : *in - (*in > 0);
    }
}

// How far below its place something is that has come in by PART, as the HUD does from the top.
static float below(float part)
{
    float turn = clamp(part) * 1.570796f, square = turn * turn;
    return 122.4f * (1 - turn * (1 - square / 6 * (1 - square / 20 * (1 - square / 42))));
}
