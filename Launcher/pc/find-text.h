// SPDX-License-Identifier: GPL-2.0-or-later
// The game's search for one text in another, whatever the case (0x4cde30), several letters at a time. The game
// went letter by letter, and looks for hundreds of names in a room's settings each time it loads one.
#pragma once
#include <emmintrin.h>
#include <stdint.h>

// As the game does it: a to z, and the accented letters at the end of the code page.
static inline uint8_t text_upper(uint8_t c) { return (c >= 'a' && c <= 'z') || c >= 0xe0 ? (uint8_t)(c - 32) : c; }

// NULL in an empty text, even for an empty name.
static const char *find_text(const char *text, const char *name) {
    const uint8_t first = text_upper((uint8_t)name[0]);
    if (!text[0] || !first)
        return text[0] ? text : NULL;
    const uint8_t second = text_upper((uint8_t)name[1]);
    // What else reads as each of them.
#define TEXT_LOWER(c) (((c) >= 'A' && (c) <= 'Z') || ((c) >= 0xc0 && (c) < 0xe0) ? (c) + 32 : (c))
    const __m128i none = _mm_setzero_si128();
    const __m128i a = _mm_set1_epi8((char)first), a2 = _mm_set1_epi8((char)TEXT_LOWER(first));
    const __m128i b = _mm_set1_epi8((char)second), b2 = _mm_set1_epi8((char)TEXT_LOWER(second));
#undef TEXT_LOWER
    // Whole blocks, so that nothing past the text's own page is read.
    const uint8_t *block = (const uint8_t *)((uintptr_t)text & ~(uintptr_t)15);
    unsigned skip = (unsigned)((uintptr_t)text & 15);
    for (;; block += 16, skip = 0) {
        __m128i here = _mm_load_si128((const __m128i *)block);
        unsigned end = (unsigned)_mm_movemask_epi8(_mm_cmpeq_epi8(here, none)) >> skip << skip;
        unsigned starts = (unsigned)_mm_movemask_epi8(_mm_or_si128(_mm_cmpeq_epi8(here, a), _mm_cmpeq_epi8(here, a2)));
        if (second) { // The next letter of the last one is in the next block.
            __m128i next = _mm_or_si128(_mm_cmpeq_epi8(here, b), _mm_cmpeq_epi8(here, b2));
            starts &= (unsigned)_mm_movemask_epi8(next) >> 1 | 0x8000u;
        }
        starts = starts >> skip << skip;
        if (end)
            starts &= (end & -end) - 1;
        for (; starts; starts &= starts - 1) {
            const uint8_t *at = block + __builtin_ctz(starts), *want = (const uint8_t *)name;
            for (unsigned i = 1;; ++i) {
                if (!want[i])
                    return (const char *)at;
                if (!at[i] || text_upper(at[i]) != text_upper(want[i]))
                    break;
            }
        }
        if (end)
            return NULL;
    }
}
