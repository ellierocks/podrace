// SPDX-License-Identifier: GPL-2.0-or-later
// The load test: the recorder plays the record route's 17 level loads with nobody at the controller,
// so that loading times can be measured again and again. The same file is in Podrace (Tools/podrace/dol)
// and in Podrace for Wii (podrace). Keep the two the same. It is PARTS and input_script() of Podrace's
// Tools/podrace/load-times.py, which times the same loads in the emulator, and its steps come from there.
// Each also waits for the game, since a real drive takes its own time.
//
// The file that includes it has SDA() for the game's small data, and STATE.
#pragma once

#ifndef FIRST_PART
#define FIRST_PART 0  // The emulator's test starts at each of them
#endif

enum
{
  OPENING = 0x80,  // A level that opens a chapter, with its crawl. The others are its next rooms, then its status screen.
  PART_END = 0xff,
  TITLE = 124,
  DINER = 123
};
// A pass is these parts, each from a start of the game.
static const u8 route[] = {
    OPENING | 0, 2, 4, 6, OPENING | 7, 8, 11, 13, PART_END,
    OPENING | 86, 87, OPENING | 88, 89, 94, 97, OPENING | 98, 99, OPENING | 100, 101, 103, 104,
    OPENING | 105, 107, 109, 110, OPENING | 111, 112, 114, 115, PART_END,
    OPENING | 52, 54, 58, 61, OPENING | 62, 65, 70, 71, OPENING | 72, 73, 75, OPENING | 76, 77, 78,
    OPENING | 79, 80, 81, 83, PART_END,
    OPENING | 14, 17, 20, 22, OPENING | 23, 27, 29, 32, OPENING | 33, 36, 41, 43, OPENING | 44, 45, 49, 50,
    PART_END};

static struct
{
  const u8* next;    // What to ask the game for next
  u32 boot;          // The start of the game this is for, plus one
  u32 age;           // Steps since the game was last asked for something
  u32 idle;          // Steps since its loader was last busy
  u32 ready;         // Steps since the level was loaded
  uint16_t buttons;  // For controller 1 in the next step
  u8 level;          // What was last asked for, or the title screen, or PART_END once the part is over
  u8 finished;       // Every pass is done
} test;

// Controller 1 is the script's, and the others are out. Holding L+R+Z+Down still ends the recording.
static void load_test_pads(volatile u8* pads)
{
  if (!pads[10] && (pads[1] & 0x74) == 0x74)
    return;
  for (int i = 0; i < 48; i++)
    pads[i] = i % 12 == 10 && i > 10 ? 0xff : 0;
  pads[0] = test.buttons >> 8;
  pads[1] = test.buttons;
}

static void load_test_ask(u32 level)
{
  // A chapter after the first goes on from the status screen of the one before.
  if (level & OPENING && test.next > route + 1 && test.next[-2] != PART_END)
    SDA(0x804093fc) = 1;
  SDA(0x804093b0) = level & 0x7f;
}

// Once a step, after the step is recorded. `parts` is how many starts of the game the test takes.
static void load_test_step(u32 parts)
{
  // The options menu's Music stays off, as in the filmed runs. The game takes it up at the title screen and
  // whenever it starts a track.
  *(volatile u8*)0x803e02a1 = 0;
  u32 boot = STATE->boot;
  if (test.boot != boot + 1)
  {
    test.boot = boot + 1;
    test.next = route;
    for (u32 skip = (boot + FIRST_PART) & 3; skip;)
      skip -= *test.next++ == PART_END;
    test.age = test.idle = test.ready = 0;
    test.level = TITLE;
  }
  u32 level = SDA(0x804093ac), target = SDA(0x804093b0);
  u32 age = ++test.age, asked = test.level & 0x7f;
  test.idle = SDA(0x80408e80) ? 0 : test.idle + 1;
  test.ready = SDA(0x804093e4) && level == asked ? test.ready + 1 : 0;
  test.buttons = 0;
  if (test.finished)
    return;
  if (test.level == PART_END)
  {
    // As the console's own reset button leaves it.
    if (age % 600 == 1)
      SDA(0x804080f8) = 1;
    return;
  }
  // The game is stuck: go on with the next start of it.
  u32 stuck = age > 7200;
  u32 wait = 600;
  if (test.level == TITLE)
  {
    if (target == DINER || level == DINER)
    {
      test.level = DINER;
      test.age = 0;
      return;
    }
    // New Game, which a blank memory card leaves chosen. Before the title screen the game only stops to
    // ask about a memory card it can't use, and the lower answer goes on without one.
    if (test.idle > 30 && (level == TITLE || age > 1200))
      test.buttons = age % 60 < 3 ? 0x1000 : age % 60 - 30 < 3 ? 0x0100 : 0;
    if (level != TITLE && age > 1200 && age % 120 - 15 < 3)
      test.buttons = 0x0004;
    wait = ~0u;
  }
  else if (test.level == DINER)
  {
    // Its introduction takes no level change for a while.
    wait = test.ready > 977 ? 0 : ~0u;
  }
  else if (test.level & OPENING)
  {
    // The game did not take it.
    if (age % 300 == 0 && level != asked && target != asked)
      load_test_ask(test.level);
    // Start skips the crawl, once the level has loaded. Later it would pause the game.
    if (target == asked && test.ready > 10 && age >= 330 && age % 180 - 150 < 2)
      test.buttons = 0x1000;
    wait = test.ready ? 1000 : ~0u;
  }
  else if (*test.next & OPENING)  // A status screen, or a part's last, as PART_END has the bit too
    wait = 500;
  if (!stuck && (age < wait || target != ~0u || test.idle < 30))
    return;
  test.age = 0;
  test.level = stuck ? PART_END : *test.next++;
  if (test.level != PART_END)
    load_test_ask(test.level);
  else if (boot + 1 >= parts)
    test.finished = 1;
}
