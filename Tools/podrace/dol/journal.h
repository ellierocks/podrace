// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stdint.h>

// All fields on the card are big endian. The first sector is a run descriptor.
// Raise it with every change to podrace.dol. The launcher looks for it to tell an old one on a card
// (sd_cards.rs), and each recording has it. Recordings from before it was kept have 0. Podrace for Wii
// puts its own version there, from version 6 on. Before that it was always 1.
#define RECORDER 1
enum
{
  QUICK_SECTORS = 4096,
  SECTORS = 32768,
  MAX_SAVE_SECTORS = 1024,
  PAYLOAD = 448,
  BLOCKS = 3,
  CARD_FLAG_PROBED = 1,
  FAST_PADS = 2,  // In card_flags too: controllers were sampled every millisecond.
  NO_MOVIE = 4,  // In a block's flags: the title screen's movie can't play.
  // From Podrace for Wii (https://github.com/ellierocks/Nintendont, podrace/journal.h), in card_flags.
  WII_MODE = 8,  // The game ran in Wii mode.
  SLOW_READS = 16,  // In Wii mode: disc reads went through Nintendont's read thread. Only its first builds could.
  LOAD_TEST = 64  // The recorder played this by itself to time loads (load-test.h). It is not a run.
};
enum
{
  TEST_PARTS = 4,  // Starts of the game that make a pass of the load test
  MOST_PASSES = 20
};
typedef struct
{
  uint32_t magic, run, started, sectors;
  uint32_t clock, console, processor, flipper;
  char disc[8];
  uint16_t card_mbits;
  uint16_t save_sectors;
  uint32_t save_bytes;
  uint32_t card_flags;
  uint8_t drive_date[4];
  uint32_t frames_60;
  uint32_t recorder;
  // Only from Podrace for Wii: the Gecko codes that were on, as the text of a codes.ini with only
  // those in it, in the sectors after the saves'. The blocks come after both.
  uint16_t code_sectors;
  uint16_t unused;
  uint32_t code_bytes;
  // Only with LOAD_TEST: how many starts of the game the test was to have, and for each pass of
  // TEST_PARTS starts the share, in hundredths, that Podrace for Wii held reads back for of the game's
  // time before them: of its first 100 ms, and of what a longer pause has over that.
  uint32_t test_starts;
  uint8_t test_shares[MOST_PASSES][2];
  uint8_t reserved[396];
} Header;
_Static_assert(sizeof(Header) == 512, "header sector size");

// What the game had at one step. A block's events hold the bytes that changed since the event before.
typedef struct
{
  uint8_t level, target, load, music;
  uint8_t pads[2][8];
  uint8_t animations[2];
  uint8_t card;
  uint8_t pushes[8];
} Step;
_Static_assert(sizeof(Step) == 31, "one mask bit per byte");
// An event: steps since the block's first step (1 byte), a mask (4 bytes, big endian), the time
// base if its top bit is set (4 bytes), then the bytes of Step whose bits are set, lowest first. The
// first event in a block has all of them.
enum
{
  TICK = 1u << 31,
  EVENT = 5 + 4 + sizeof(Step),
  STEPS = 250
};

typedef struct
{
  uint32_t magic, run, seq, first, boot, level;
  uint8_t hearts[2], timing, snapshots;
  uint32_t rng, random, seed;
  uint32_t cost;
  uint8_t count, busy, music, flags;
  // PAD1 events grow forward. DVD snapshots grow backward in the unused tail.
  union
  {
    uint8_t events[PAYLOAD];
    uint32_t totals[PAYLOAD / 4];
  };
  uint32_t length, positions[2], crc;
} Block;
_Static_assert(sizeof(Block) == 512, "sector size");

typedef struct
{
  uint32_t run, started, sector, limit;
  volatile uint32_t produced, saved;
  uint32_t frame, boot, cost, phase, timeout, held, stopped, error, guard;
  uint32_t close;
} State;
_Static_assert(__builtin_offsetof(State, close) == 60, "wrap uses this offset");
#define STATE ((State*)0x80002980)
// Which characters could be pushed aside in the last step, the first in the last word's lowest bit
#define PUSHES ((volatile uint32_t*)0x800029d8)
#define RING ((Block*)0x80002a00)
#define MAGIC 0x50524731u  // PRG1
#define DATA 0x50414431u   // PAD1

static inline uint32_t block_crc(const Block* b)
{
  const uint8_t* bytes = (const uint8_t*)b;
  uint32_t crc = ~0u;
  for (int i = 0; i < 508; i++)
  {
    crc ^= bytes[i];
    for (int j = 0; j < 8; j++)
      crc = (crc >> 1) ^ (0xedb88320u & -(crc & 1));
  }
  return ~crc;
}
