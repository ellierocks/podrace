// SPDX-License-Identifier: GPL-2.0-or-later
// cc -O2 -Wall -Wextra -Werror -fsanitize=address,undefined replay-pack-test.c -o /tmp/t && /tmp/t
#include "replay-pack.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

static uint32_t next(void) {
    static uint32_t s = 1;
    s ^= s << 13;
    s ^= s >> 17;
    return s ^= s << 5;
}

int main(void) {
    for (unsigned round = 0; round < 20000; ++round) {
        uint32_t size = round < 200 ? round : next() % 9000;
        uint8_t *in = malloc(size + 1), *out = malloc(pack_bound(size)), *back = malloc(size + 1);
        unsigned kind = round % 5;
        for (uint32_t i = 0; i < size; ++i)
            in[i] = kind == 0   ? 0
                    : kind == 1 ? next()
                    : kind == 2 ? next() % 40 ? 0 : next()
                    : kind == 3 ? "the same few words "[i % 19] + (next() % 60 == 0 ? 1u : 0u)
                                : i >= 700 && next() % 50 ? in[i - 700] : next() % 7;
        uint32_t packed = pack(in, size, out);
        assert(packed <= pack_bound(size));
        // In a block of its own, so that reading past its end is caught.
        uint8_t *exact = malloc(packed ? packed : 1);
        memcpy(exact, out, packed);
        assert(unpack(exact, packed, back, size) && !memcmp(in, back, size));
        PackHash hash = pack_hash(in, size), same = pack_hash(back, size);
        assert(hash.low == same.low && hash.high == same.high);
        if (size) {
            back[next() % size] ^= 1u << next() % 8;
            same = pack_hash(back, size);
            assert(hash.low != same.low && hash.high != same.high);
            // Damaged data gives something or nothing, but stays inside its blocks.
            for (unsigned i = 0; i < 4; ++i)
                exact[next() % packed] = next();
            unpack(exact, packed, back, size);
            unpack(exact, next() % packed, back, size);
        }
        free(exact);
        free(in);
        free(out);
        free(back);
    }
    uint8_t a[4096] = {0}, b[4096] = {0};
    PackHash base = pack_hash(a, sizeof(a));
    a[16] = 1, b[48] = 1; // The same change in another place.
    assert(pack_hash(a, sizeof(a)).low != base.low && pack_hash(a, sizeof(a)).low != pack_hash(b, sizeof(b)).low);
    puts("replay-pack: ok");
}
