// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <emmintrin.h>

// The same sums in the same order as the game's x87 code at 0x4965f0, which rounds each step to a float just as
// SSE does. The order differs from one column to the next, so the products trade places first.
__attribute__((used)) void replay_multiply(float *out, const float *a, const float *b) {
    const __m128 b0 = _mm_loadu_ps(b), b1 = _mm_loadu_ps(b + 4), b2 = _mm_loadu_ps(b + 8), b3 = _mm_loadu_ps(b + 12);
    const __m128 three = _mm_castsi128_ps(_mm_setr_epi32(-1, -1, -1, 0)), last = _mm_setr_ps(0, 0, 0, 1);
    __m128 row[4], x[4], y[4], z[4];
    for (int i = 0; i < 4; ++i) {
        x[i] = _mm_mul_ps(_mm_set1_ps(a[i * 4]), b0);
        y[i] = _mm_mul_ps(_mm_set1_ps(a[i * 4 + 1]), b1);
        z[i] = _mm_mul_ps(_mm_set1_ps(a[i * 4 + 2]), b2);
    }
#define HALVES(low, high) _mm_shuffle_ps(low, high, _MM_SHUFFLE(3, 2, 1, 0)) // Two columns of each.
    // (x+z)+y, (z+y)+x, (z+y)+x
    row[0] = _mm_add_ps(_mm_add_ps(z[0], _mm_move_ss(y[0], x[0])), _mm_move_ss(x[0], y[0]));
    // (x+z)+y, (y+z)+x, (y+x)+z
    row[1] = _mm_add_ps(_mm_add_ps(HALVES(_mm_move_ss(y[1], x[1]), x[1]), HALVES(z[1], y[1])),
                        HALVES(_mm_move_ss(x[1], y[1]), z[1]));
    // (x+z)+y, (x+z)+y, (x+y)+z
    row[2] = _mm_add_ps(_mm_add_ps(x[2], HALVES(z[2], y[2])), HALVES(y[2], z[2]));
    // (y+z)+x, (y+x)+z, (x+z)+y, then the move
    row[3] = _mm_add_ps(_mm_add_ps(_mm_move_ss(x[3], y[3]), HALVES(_mm_move_ss(y[3], z[3]), z[3])),
                        HALVES(_mm_move_ss(z[3], x[3]), y[3]));
    row[3] = _mm_add_ps(row[3], b3);
#undef HALVES
    for (int i = 0; i < 4; ++i)
        _mm_storeu_ps(out + i * 4, i < 3 ? _mm_and_ps(row[i], three) : _mm_or_ps(_mm_and_ps(row[i], three), last));
}
