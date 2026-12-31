// SPDX-License-Identifier: GPL-2.0-or-later
// One player's input for one frame, as games exchange it: 32 bits.
//
// Bits 4 to 8 are the buttons (input.h's actions), and 16 and 17 are Free Play's switch left and
// right, which replays keep apart from the other 16 (PODP_SWITCHES). A direction from keys or a D-pad is bits 0 to 3
// with the rest clear.
//
// A stick has bit 18 set and holds the two bytes the game reads, 0 to 255 with 128 in the middle, right
// and down positive: x in bits 24 to 31, y's upper seven bits in 9 to 15 and its lowest in bit 19. The
// game takes a byte for each axis, so nothing of the stick is lost. Replays keep these in PODP_STICKS.
//
// Before that a stick was a cell of a 45 by 45 grid, 22 steps each way from the middle: 16 + the cell
// in bits 9 to 15 and 0 to 3, with bit 18 clear. Recordings made then, and test scripts, still have it.
#ifndef PODRACE_PAD_WORD_H
#define PODRACE_PAD_WORD_H
#include <stdint.h>

enum { STICK_STEPS = 22, STICK_SPAN = 2 * STICK_STEPS + 1, STICK_FULL = 127, PAD_LEFT = 0x10000,
       PAD_RIGHT = 0x20000, PAD_FINE = 0x40000, PAD_SWITCHES = PAD_LEFT | PAD_RIGHT,
       PAD_BUTTONS = 0x1f0 | PAD_SWITCHES };
typedef uint32_t PadWord;

static inline unsigned pad_high(PadWord word) { return word >> 9 & 0x7f; }

static inline int pad_cell(PadWord word) {
    return (int)(pad_high(word) << 4 | (word & 15)) - 16;
}

// All the way along an axis or a diagonal, or the middle: what keys give.
static inline int pad_key_byte(unsigned byte) { return byte == 0 || byte == 128 || byte == 255; }

static inline unsigned pad_fine_x(PadWord word) { return word >> 24; }
static inline unsigned pad_fine_y(PadWord word) { return pad_high(word) << 1 | (word >> 19 & 1); }

static inline int pad_valid(PadWord word) {
    if (word & PAD_FINE)
        return !(word & 0xf0000f) && !(pad_key_byte(pad_fine_x(word)) && pad_key_byte(pad_fine_y(word)));
    return !(word >> 18) && (!pad_high(word) || pad_cell(word) < STICK_SPAN * STICK_SPAN);
}

static inline PadWord pad_keys(int x, int y) {
    return (PadWord)((x < 0) | (x > 0) << 1 | (y < 0) << 2 | (y > 0) << 3);
}

// The byte the game reads for a push of -STICK_FULL to STICK_FULL: 0, 128 and 255 at the ends and the middle.
static inline unsigned pad_byte(int push) {
    return (unsigned)(128 + (push < 0 ? push * 128 / STICK_FULL : push));
}

// The direction bits for a stick's two bytes. Check them with pad_valid: keys' bytes aren't a stick.
static inline PadWord pad_bytes(unsigned x, unsigned y) {
    return PAD_FINE | (PadWord)x << 24 | (PadWord)(y >> 1) << 9 | (PadWord)(y & 1) << 19;
}

// The direction bits for a stick pushed x and y, each -STICK_FULL to STICK_FULL, right and down positive.
static inline PadWord pad_fine(int x, int y) {
    unsigned bx = pad_byte(x), by = pad_byte(y);
    return pad_key_byte(bx) && pad_key_byte(by) ? pad_keys(x, y) : pad_bytes(bx, by);
}

// The same for a cell of the old grid, each -STICK_STEPS to STICK_STEPS.
static inline PadWord pad_direction(int x, int y) {
    if (x % STICK_STEPS == 0 && y % STICK_STEPS == 0)
        return pad_keys(x, y);
    int cell = 16 + (x + STICK_STEPS) * STICK_SPAN + y + STICK_STEPS;
    return (PadWord)(cell >> 4 << 9 | (cell & 15));
}

// Whether the direction is a stick position, and the two bytes the game reads for it.
static inline int pad_stick_bytes(PadWord word, unsigned *x, unsigned *y) {
    if (word & PAD_FINE) {
        *x = pad_fine_x(word);
        *y = pad_fine_y(word);
        return 1;
    }
    if (!pad_high(word))
        return 0;
    int cx = pad_cell(word) / STICK_SPAN - STICK_STEPS, cy = pad_cell(word) % STICK_SPAN - STICK_STEPS;
    *x = (unsigned)(128 + cx * (cx < 0 ? 128 : 127) / STICK_STEPS);
    *y = (unsigned)(128 + cy * (cy < 0 ? 128 : 127) / STICK_STEPS);
    return 1;
}

static inline int pad_steps(unsigned byte) {
    int push = (int)byte - 128;
    return (push * STICK_STEPS + (push < 0 ? -64 : 63)) / (push < 0 ? 128 : 127);
}

// Whether the direction is a stick position, and which, in steps of the old grid: exact for a cell,
// the nearest for a byte.
static inline int pad_stick(PadWord word, int *x, int *y) {
    if (word & PAD_FINE) {
        *x = pad_steps(pad_fine_x(word));
        *y = pad_steps(pad_fine_y(word));
        return 1;
    }
    if (!pad_high(word))
        return 0;
    *x = pad_cell(word) / STICK_SPAN - STICK_STEPS;
    *y = pad_cell(word) % STICK_SPAN - STICK_STEPS;
    return 1;
}

// What a replay's SWITCHES chunk holds for a frame: Player 1's switch left and right, then Player 2's.
static inline unsigned pad_switches(PadWord one, PadWord two) {
    return (one & PAD_SWITCHES) >> 16 | (two & PAD_SWITCHES) >> 16 << 2;
}

// Before 1.1.1 a stick's bits 18 and 19 got in there too, Player 1's as Player 2's switches. This is what Player 2
// held on such a frame, whose own stick bits are gone from `two`. Where Player 1's stick hides a switch, it's as on the
// frame `before`. The chunk only has frames with a switch held, so without any other it was one of Player 2's.
static inline PadWord pad_unspilled(PadWord one, PadWord two, PadWord before) {
    PadWord hidden = one & PAD_FINE ? PAD_LEFT | (one >> 19 & 1 ? PAD_RIGHT : 0) : 0;
    PadWord held = (two & PAD_SWITCHES & ~hidden) | (before & hidden);
    if (!held && !(one & PAD_SWITCHES))
        held = PAD_LEFT;
    return (two & ~(PadWord)PAD_SWITCHES) | held;
}

// The 16 bits a replay's FRAMES chunk holds: a stick as the nearest cell of the old grid.
static inline unsigned pad_coarse(PadWord word) {
    int x, y;
    if (!(word & PAD_FINE))
        return word & 0xffff;
    pad_stick(word, &x, &y);
    return (word & 0x1f0) | pad_direction(x, y);
}
#endif
