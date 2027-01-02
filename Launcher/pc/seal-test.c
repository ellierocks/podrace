// SPDX-License-Identifier: GPL-2.0-or-later
// cc -O2 -Wall -Wextra -Werror -IExternals/mbedtls/include Launcher/pc/seal-test.c -o seal-test && ./seal-test
#undef NDEBUG
#include "seal.c"
#include <assert.h>

enum { SIZE = 704, SEALED = SIZE + SEAL_SIZE }; // As long as the ones with the pads.
static const char LINK[] = "pc2 0123456789abcdef 00000000000000aa 00000000000000bb";
static uint8_t packet[SIZE];
static Seal host, guest;

static void start(void) {
    uint8_t halves[2][KEY_SIZE];
    for (unsigned i = 0; i < KEY_SIZE; ++i) {
        halves[0][i] = i;
        halves[1][i] = 100 + i;
    }
    for (unsigned i = 0; i < SIZE; ++i)
        packet[i] = 7 * i;
    assert(seal_keys(&host, 0, halves, LINK) && seal_keys(&guest, 1, halves, LINK));
}

static int opens(Seal *s, const uint8_t *sealed, unsigned size) {
    uint8_t opened[SEALED];
    unsigned got = unseal(s, sealed, size, opened);
    assert(!got || (got == SIZE && !memcmp(opened, packet, SIZE)));
    return got != 0;
}

// Both ways. The tags are what Python's cryptography module makes of the same halves and packet, and a tag covers all
// of a packet.
static void known_packets(void) {
    static const uint8_t first[TAG] = {0x9d, 0x5b, 0x86, 0x65, 0x6d, 0xdc, 0x44, 0x9b,
                                       0x7d, 0x9f, 0x93, 0x4e, 0x86, 0x18, 0x63, 0xfd};
    static const uint8_t second[TAG] = {0xec, 0x19, 0xe2, 0xde, 0xe8, 0x5c, 0x5b, 0xd6,
                                        0x05, 0x02, 0x96, 0xb5, 0x11, 0x2c, 0x18, 0x98};
    uint8_t sealed[SEALED];
    start();
    assert(seal(&host, packet, SIZE, sealed) == SEALED && !memcmp(sealed + SEALED - TAG, first, TAG));
    assert(opens(&guest, sealed, SEALED));
    assert(seal(&guest, packet, SIZE, sealed) == SEALED && seal(&guest, packet, SIZE, sealed) == SEALED);
    assert(!memcmp(sealed + SEALED - TAG, second, TAG) && opens(&host, sealed, SEALED));
}

static void changed_packets(void) {
    uint8_t sealed[SEALED + 1] = {0};
    start();
    seal(&host, packet, SIZE, sealed);
    for (unsigned bit = 0; bit < 8 * SEALED; ++bit) {
        sealed[bit / 8] ^= 1 << bit % 8;
        assert(!opens(&guest, sealed, SEALED));
        sealed[bit / 8] ^= 1 << bit % 8;
    }
    for (unsigned size = 0; size <= SEALED + 1; ++size)
        assert(size == SEALED || !opens(&guest, sealed, size));
    // Nor does one that comes back to its sender.
    assert(!opens(&host, sealed, SEALED));
    // None of these kept the real one from counting.
    assert(opens(&guest, sealed, SEALED));
}

static void copies_and_late_packets(void) {
    enum { COUNT = 3 * SEAL_WINDOW };
    static uint8_t sealed[COUNT][SEALED];
    start();
    for (unsigned i = 0; i < COUNT; ++i)
        seal(&host, packet, SIZE, sealed[i]);
    // Each counts once, in whatever order they come.
    for (unsigned i = 0; i < SEAL_WINDOW; ++i)
        assert(opens(&guest, sealed[i ^ 7], SEALED) && !opens(&guest, sealed[i ^ 7], SEALED));
    for (unsigned i = 0; i < SEAL_WINDOW; ++i)
        assert(!opens(&guest, sealed[i], SEALED));
    // After a gap, the ones that are only just not too late still do.
    assert(opens(&guest, sealed[COUNT - 1], SEALED));
    assert(!opens(&guest, sealed[COUNT - 1 - SEAL_WINDOW], SEALED));
    for (unsigned i = COUNT - SEAL_WINDOW; i < COUNT - 1; ++i)
        assert(opens(&guest, sealed[i], SEALED));
    for (unsigned i = 0; i < COUNT; ++i)
        assert(!opens(&guest, sealed[i], SEALED));
}

// The keys are for one run and its two players, and need what both games drew.
static void other_keys(void) {
    uint8_t halves[2][KEY_SIZE] = {{1}, {2}}, sealed[SEALED];
    for (unsigned change = 0; change < 4; ++change) {
        char link[] = "pc2 0123456789abcdef 00000000000000aa 00000000000000bb";
        assert(seal_keys(&host, 0, halves, link));
        if (change == 1)
            ++link[4];
        if (change > 1)
            ++halves[change - 2][31];
        assert(seal_keys(&guest, 1, halves, link));
        seal(&host, packet, SIZE, sealed);
        assert(opens(&guest, sealed, SEALED) == !change);
    }
}

int main(void) {
    known_packets();
    changed_packets();
    copies_and_late_packets();
    other_keys();
    return 0;
}
