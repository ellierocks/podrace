// SPDX-License-Identifier: GPL-2.0-or-later
// Compares replay-speed-math.h with the game's own order of operations, a float at a time.
#include "replay-speed-math.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static float add(float a, float b) { volatile float r = a + b; return r; }
static float mul(float a, float b) { volatile float r = a * b; return r; }

// Read off 0x4965f0: which product is added last in each place.
static void game(float *out, const float *a, const float *b) {
    static const int last[4][3] = {{1, 0, 0}, {1, 0, 2}, {1, 1, 2}, {0, 2, 1}};
    for (int row = 0; row < 4; ++row) {
        for (int column = 0; column < 3; ++column) {
            float product[3], sum = 0;
            int l = last[row][column];
            for (int i = 0; i < 3; ++i)
                product[i] = mul(a[row * 4 + i], b[i * 4 + column]);
            sum = add(add(product[(l + 1) % 3], product[(l + 2) % 3]), product[l]);
            out[row * 4 + column] = row == 3 ? add(sum, b[12 + column]) : sum;
        }
        out[row * 4 + 3] = row == 3;
    }
}

int main(void) {
    uint32_t seed = 1;
    for (int n = 0; n < 2000000; ++n) {
        float in[32], want[16];
        for (int i = 0; i < 32; ++i) {
            seed = seed * 1664525 + 1013904223;
            // Signs, all of the fraction, and sizes from 2^-20 to 2^11.
            uint32_t bits = (seed & 0x807fffff) | (107 + (seed * 2654435761u >> 27)) << 23;
            memcpy(&in[i], &bits, 4);
            if (n % 4 == 0 && seed >> 13 & 1)
                in[i] = seed >> 14 & 1 ? 0.f : 1.f;
        }
        game(want, in, in + 16);
        // The game also multiplies a matrix in place, on either side.
        float *out = in + (n % 2) * 16;
        replay_multiply(out, in, in + 16);
        if (memcmp(out, want, sizeof(want))) {
            printf("matrix %d differs\n", n);
            return 1;
        }
    }
    puts("replay-speed-test: ok");
}
