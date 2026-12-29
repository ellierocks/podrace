// SPDX-License-Identifier: GPL-2.0-or-later
// The same as Source/Core/Core/Rollback/Nv12.h.
#pragma once
#include <stddef.h>
#include <stdint.h>
#include <cpuid.h>
#include <tmmintrin.h>
#define NV12_SSSE3 __attribute__((target("ssse3")))

// A picture of four bytes a pixel as NV12 for BT.709 video, in the range that video has: a row of light for every
// row, then one of colour for every two, U before V. `red` and `blue`: where those are in a pixel. The width and
// the height are even.
//
// The rows from `x` on, a pixel at a time.
static void nv12_light(const uint8_t *row, int x, int width, int red, int blue, uint8_t *out) {
    for (; x < width; ++x)
        out[x] = (uint8_t)((11966 * row[x * 4 + red] + 40254 * row[x * 4 + 1] + 4064 * row[x * 4 + blue] + (16 << 16) + 32768) >> 16);
}

static void nv12_colour(const uint8_t *a, const uint8_t *b, int x, int width, int red, int blue, uint8_t *out) {
    for (; x < width; x += 2) {
        const uint8_t *p = a + x * 4, *q = b + x * 4;
        int r = p[red] + p[4 + red] + q[red] + q[4 + red];
        int g = p[1] + p[5] + q[1] + q[5];
        int bl = p[blue] + p[4 + blue] + q[blue] + q[4 + blue];
        out[x] = (uint8_t)((-6596 * r - 22188 * g + 28784 * bl + (128 << 18) + (1 << 17)) >> 18);
        out[x + 1] = (uint8_t)((28784 * r - 26145 * g - 2639 * bl + (128 << 18) + (1 << 17)) >> 18);
    }
}

// Sixteen pixels at a time, with the factors in seven bits as every player's own conversion has them. Returns how
// many pixels of the row it did.
NV12_SSSE3 static int nv12_light_fast(const uint8_t *row, int width, int red, uint8_t *out) {
    const char r = 23, g = 79, b = 8;
    const __m128i k = red ? _mm_setr_epi8(b, g, r, 0, b, g, r, 0, b, g, r, 0, b, g, r, 0)
                          : _mm_setr_epi8(r, g, b, 0, r, g, b, 0, r, g, b, 0, r, g, b, 0);
    const __m128i half = _mm_set1_epi16(64), black = _mm_set1_epi8(16);
    int x = 0;
    for (; x + 16 <= width; x += 16) {
        const __m128i *p = (const __m128i *)(row + x * 4);
        __m128i lo = _mm_hadd_epi16(_mm_maddubs_epi16(_mm_loadu_si128(p), k), _mm_maddubs_epi16(_mm_loadu_si128(p + 1), k));
        __m128i hi = _mm_hadd_epi16(_mm_maddubs_epi16(_mm_loadu_si128(p + 2), k), _mm_maddubs_epi16(_mm_loadu_si128(p + 3), k));
        lo = _mm_srli_epi16(_mm_add_epi16(lo, half), 7);
        hi = _mm_srli_epi16(_mm_add_epi16(hi, half), 7);
        _mm_storeu_si128((__m128i *)(out + x), _mm_add_epi8(_mm_packus_epi16(lo, hi), black));
    }
    return x;
}

NV12_SSSE3 static int nv12_colour_fast(const uint8_t *a, const uint8_t *b, int width, int red, uint8_t *out) {
    const char ur = -13, ug = -43, ub = 56, vr = 56, vg = -51, vb = -5;
    const __m128i ku = red ? _mm_setr_epi8(ub, ug, ur, 0, ub, ug, ur, 0, ub, ug, ur, 0, ub, ug, ur, 0)
                           : _mm_setr_epi8(ur, ug, ub, 0, ur, ug, ub, 0, ur, ug, ub, 0, ur, ug, ub, 0);
    const __m128i kv = red ? _mm_setr_epi8(vb, vg, vr, 0, vb, vg, vr, 0, vb, vg, vr, 0, vb, vg, vr, 0)
                           : _mm_setr_epi8(vr, vg, vb, 0, vr, vg, vb, 0, vr, vg, vb, 0, vr, vg, vb, 0);
    const __m128i half = _mm_set1_epi16(64), middle = _mm_set1_epi8((char)128);
    int x = 0;
    for (; x + 16 <= width; x += 16) {
        const __m128i *p = (const __m128i *)(a + x * 4), *q = (const __m128i *)(b + x * 4);
        // Each pixel with the one under it, then each of those with the one beside it.
        __m128 r0 = _mm_castsi128_ps(_mm_avg_epu8(_mm_loadu_si128(p), _mm_loadu_si128(q)));
        __m128 r1 = _mm_castsi128_ps(_mm_avg_epu8(_mm_loadu_si128(p + 1), _mm_loadu_si128(q + 1)));
        __m128 r2 = _mm_castsi128_ps(_mm_avg_epu8(_mm_loadu_si128(p + 2), _mm_loadu_si128(q + 2)));
        __m128 r3 = _mm_castsi128_ps(_mm_avg_epu8(_mm_loadu_si128(p + 3), _mm_loadu_si128(q + 3)));
        __m128i lo = _mm_avg_epu8(_mm_castps_si128(_mm_shuffle_ps(r0, r1, 0x88)), _mm_castps_si128(_mm_shuffle_ps(r0, r1, 0xdd)));
        __m128i hi = _mm_avg_epu8(_mm_castps_si128(_mm_shuffle_ps(r2, r3, 0x88)), _mm_castps_si128(_mm_shuffle_ps(r2, r3, 0xdd)));
        __m128i u = _mm_hadd_epi16(_mm_maddubs_epi16(lo, ku), _mm_maddubs_epi16(hi, ku));
        __m128i v = _mm_hadd_epi16(_mm_maddubs_epi16(lo, kv), _mm_maddubs_epi16(hi, kv));
        u = _mm_srai_epi16(_mm_add_epi16(u, half), 7);
        v = _mm_srai_epi16(_mm_add_epi16(v, half), 7);
        __m128i both = _mm_add_epi8(_mm_unpacklo_epi8(_mm_packs_epi16(u, u), _mm_packs_epi16(v, v)), middle);
        _mm_storeu_si128((__m128i *)(out + x), both);
    }
    return x;
}

// `to` has room for width * height * 3 / 2 bytes. `fast`: with SSSE3, where the processor has it.
static void nv12_from(const uint8_t *from, int stride, int width, int height, int red, int blue, int fast, uint8_t *to) {
    uint8_t *light = to, *colour = to + (size_t)width * height;
    unsigned a, b, c = 0, d;
    fast = fast && __get_cpuid(1, &a, &b, &c, &d) && (c & bit_SSSE3);
    for (int y = 0; y < height; ++y, light += width) {
        const uint8_t *row = from + (ptrdiff_t)y * stride;
        nv12_light(row, fast ? nv12_light_fast(row, width, red, light) : 0, width, red, blue, light);
    }
    for (int y = 0; y < height; y += 2, colour += width) {
        const uint8_t *upper = from + (ptrdiff_t)y * stride, *lower = upper + stride;
        nv12_colour(upper, lower, fast ? nv12_colour_fast(upper, lower, width, red, colour) : 0, width, red, blue, colour);
    }
}
