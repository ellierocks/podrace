// SPDX-License-Identifier: GPL-2.0-or-later
// Shows each player's stick and buttons with the game's own ring, and buttons drawn to match.
#include "mod.h"
#include "options.h"
enum { TURNED = -1, SLICES = 2 };
#define SHINE_TEXEL 0.83f
#include "pad.h"

// --- The art, in two parts of the sheet of the game's font that none of its characters use
enum { SHEET = 1024, FORMAT = 26 }; // D3DFMT_A4R4G4B4
typedef struct { int left, top, right, bottom; } Area; // RECT
static const Area areas[] = {{708, 0, 848, 48}, {0, 1008, 320, 1024}};
static const Cell cells[ARTS] = {
    [ART_LARGE] = {708, 0, 32, 32}, [ART_X] = {741, 0, 30, 47},   [ART_Y] = {772, 0, 47, 32},
    [ART_SMALL] = {820, 0, 26, 26}, [ART_PILL] = {708, 33, 32, 15}, [ART_SHINE] = {820, 27, 26, 21},
};
static const Cell letters[BUTTONS] = {
    [JUMP] = {0, 1008, 52, 16},  [ATTACK] = {53, 1008, 52, 16},      [SPECIAL] = {106, 1008, 52, 16},
    [TAG] = {159, 1008, 52, 16}, [SHOULDER_L] = {212, 1008, 52, 16}, [SHOULDER_R] = {265, 1008, 52, 16},
};

static float root(float value) { return __builtin_sqrtf(value); }

typedef struct { int pitch; uint8_t *bits; } Locked; // D3DLOCKED_RECT
typedef struct { unsigned format, type, usage, pool, samples, quality, width, height; } Surface; // D3DSURFACE_DESC
#define TEXTURE(SLOT, ...) ((long(__stdcall *)(void *, __VA_ARGS__))(*(void ***)texture)[SLOT])
#define LEVELS(TEXTURE_) ((unsigned(__stdcall *)(void *))(*(void ***)(TEXTURE_))[13])(TEXTURE_)

// The sheet, an IDirect3DTexture9, or null. PC keeps a table of textures by the number in a material.
static void *font_sheet(void) {
    const uint8_t *font = MOD_VALUE(const uint8_t *, 0x2ee6304);
    const uint8_t *material = font ? MOD_VALUE(const uint8_t *, font + 0x40) : NULL;
    int id = material ? MOD_VALUE(int16_t, material + 0x78) : 0;
    return id > 0 && id <= 3000 ? MOD_VALUE(void *, 0x32ee194 + 48 * id) : NULL;
}

// What goes in a texel of the sheet. The letters are after the drawings.
static Texel at_texel(int x, int y)
{
    for (int i = 0; i < ARTS + BUTTONS; ++i) {
        const Cell *cell = i < ARTS ? &cells[i] : &letters[i - ARTS];
        int right = x - cell->x, down = y - cell->y;
        if (right >= 0 && down >= 0 && right < cell->wide && down < cell->high)
            return i < ARTS ? texel(i, middle(i, right, down)) : sliced(i - ARTS, right, down);
    }
    return (Texel){0, 0};
}

// Each smaller copy of the sheet is drawn from the same art, a square of texels for each of its own.
static void paint(void *texture, unsigned level, const Area *area)
{
    int across = 1 << level;
    Area part = {area->left >> level, area->top >> level, area->right >> level, area->bottom >> level};
    Locked locked;
    if (TEXTURE(19, unsigned, Locked *, const Area *, unsigned)(texture, level, &locked, &part, 0) < 0)
        return;
    for (int row = 0; row < part.bottom - part.top; ++row)
        for (int column = 0; column < part.right - part.left; ++column) {
            float shade = 0, alpha = 0;
            for (int i = 0; i < across * across; ++i) {
                Texel one = at_texel(area->left + column * across + i % across, area->top + row * across + i / across);
                shade += one.shade * one.alpha, alpha += one.alpha;
            }
            unsigned grey = alpha > 0 ? (unsigned)(clamp(shade / alpha) * 15 + 0.5f) : 0;
            unsigned solid = (unsigned)(alpha / (across * across) * 15 + 0.5f);
            ((uint16_t *)(locked.bits + row * locked.pitch))[column] = solid << 12 | grey << 8 | grey << 4 | grey;
        }
    TEXTURE(20, unsigned)(texture, level);
}

// Whether the sheet holds the drawings: a place in the first is clear until they are in, and again if
// the game loads its font again.
static int painted(void *texture) {
    Area area = {712, 4, 713, 5};
    Locked locked;
    if (TEXTURE(19, unsigned, Locked *, const Area *, unsigned)(texture, 0, &locked, &area, 0x10) < 0) // Only to read.
        return 1;
    int full = *(const uint16_t *)locked.bits != 0;
    TEXTURE(20, unsigned)(texture, 0);
    return full;
}

static void put_art_in(void)
{
    void *texture = font_sheet();
    Surface surface;
    if (!texture || TEXTURE(17, unsigned, Surface *)(texture, 0, &surface) < 0 || surface.format != FORMAT ||
        surface.width != SHEET || surface.height != SHEET || painted(texture))
        return;
    for (unsigned level = LEVELS(texture) < 3 ? LEVELS(texture) : 3; level-- > 0;)
        for (int i = 0; i < 2; ++i)
            paint(texture, level, &areas[i]);
}

// The game shows its picture less tall than it draws it, with black above and below, so circles have to be taller.
static const float TALL = 1.064f;
static float taller(float y) { return RING_Y + (y - RING_Y) * TALL; }

static uint32_t part(float value) { return value >= 1.99f ? 255 : (uint32_t)(value * 128); } // Doubled later.

static void quad(float x0, float y0, float x1, float y1, float u0, float v0, float u1, float v1, int turned, Colour colour)
{
    (void)turned; // None are here.
    const uint8_t *font = MOD_VALUE(const uint8_t *, 0x2ee6304);
    if (!font)
        return;
    const float down = 16 * 224 / 480.0f; // In sixteenths of a screen of 640 by 224.
    y0 = taller(y0), y1 = taller(y1);
    int left = (int)(x0 * 16 + 0.5f), top = (int)(y0 * down + 0.5f);
    MOD_GAME(void, 0x4f6920, (int, int, int, int, float, float, float, float, uint32_t, uint32_t))(
        left, top, (int)(x1 * 16 + 0.5f) - left, (int)(y1 * down + 0.5f) - top, u0 / SHEET, v0 / SHEET, u1 / SHEET,
        v1 / SHEET, 128u << 24 | part(colour.blue) << 16 | part(colour.green) << 8 | part(colour.red),
        MOD_VALUE(uint32_t, font + 0x40));
}

// --- The display
// An object the HUD has loaded, facing the screen.
static void icon(int index, float x, float y, float size, float away) {
    const uint8_t *level = MOD_VALUE(const uint8_t *, 0x7731fc);
    const void *object = level + 0x76c + 16 * index;
    if (!level || !MOD_GAME(int, 0x4bd2f0, (const void *))(object))
        return;
    float place[16] = {size, 0, 0, 0, 0, size * TALL, 0, 0, 0, 0, size, 0,
                       (x / 320 - 1) * MOD_VALUE(float, 0x32913e0),
                       (1 - y / 240) * MOD_VALUE(float, 0x3293b20), away, 1};
    MOD_GAME(void, 0x4965f0, (float *, const float *, const void *))(place, place, (const void *)0x338f7e0);
    MOD_GAME(int, 0x4b6040, (const void *, const float *, float))(object, place, 1);
}

static int playing(int player) {
    const uint8_t *object = MOD_VALUE(const uint8_t *, 0x78b294 + 4 * player);
    return object && object[0x204] & 0x80;
}

static void step(const ModStep *now)
{
    put_art_in();
    step_state(now);
}

// The hint keeps its state, time and sounds, as the game sees to those elsewhere.
static void no_hint(void) {}

static void draw(void) {
    // The HUD is away in scenes and fades, and in levels that aren't played. So is this.
    const uint8_t *level = MOD_VALUE(const uint8_t *, 0x7731fc);
    const uint8_t *info = level ? MOD_VALUE(const uint8_t *, level + 0x1a8) : NULL;
    if (MOD_VALUE(uint32_t, 0x32a02e8) || MOD_VALUE(float, 0x7732d0) != -0.1f || !info ||
        (MOD_VALUE(uint32_t, info + 4) & 0x4002) != 2)
        return;
    float hud = below(MOD_VALUE(float, 0x79a748));
    for (int player = 0; player < 2; ++player)
        if (state->in[player] && mod_options->players != (player ? OPTION_PLAYERS_ONE : OPTION_PLAYERS_TWO)) {
            float down = below((float)state->in[player] / IN);
            if (hud > down)
                down = hud;
            Point ring = ring_at(player, down);
            // The ring is drawn a little up and towards the middle of the screen from where it is put.
            icon(player ? 200 : 201, ring.x + (player ? 0.75f : -0.75f) * scale(), taller(ring.y + scale()), 0.16f * scale(), 1.001f);
            controller(player, down);
        }
}

// The game writes its hints across the display.
static const ModChange changes[] = {MOD_CALL(0x480b31, 0x4803c0, no_hint)};

const Mod mod = {.made_for = MOD_INTERFACE, MOD_CHANGES(changes), MOD_MEMORY(state), .step = step, .draw = draw};
