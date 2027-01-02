// SPDX-License-Identifier: GPL-2.0-or-later
// Seals the packets between the two games, so that nobody else can read, change or fake one, and a copy of one doesn't
// count. The GameCube version's link does the same with the same library (DirectCrypto.h).
#pragma once
#include <stdint.h>

enum {
    KEY_SIZE = 32,
    SEAL_SIZE = 8 + 16, // What a sealed packet has besides the packet: its number, and a tag that proves it.
    SEAL_WINDOW = 1024, // A packet this many behind the newest is too late.
};
typedef struct Seal {
    uint8_t ours[KEY_SIZE], theirs[KEY_SIZE]; // One key for each direction, so our own packets don't count as theirs.
    uint64_t sent, newest;                    // Numbers start at 1, and never repeat under one key.
    uint64_t taken[SEAL_WINDOW];              // The last number to arrive in each place.
} Seal;

// `halves` are what each game drew at random for this run, and sent the other through the room: the host's, then the
// guest's. `link` says which run and players the keys are for. Both games have to pass the same. 0 if it failed.
int seal_keys(Seal *s, unsigned seat, const uint8_t halves[2][KEY_SIZE], const char *link);
// Writes SEAL_SIZE bytes more than the packet has, and returns how many that is, or 0 if it failed.
unsigned seal(Seal *s, const void *packet, unsigned size, uint8_t *sealed);
// Returns the packet's size, or 0 for anything but a new packet that the partner sealed.
unsigned unseal(Seal *s, const uint8_t *sealed, unsigned size, void *packet);
