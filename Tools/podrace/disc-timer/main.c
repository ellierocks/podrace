// SPDX-License-Identifier: GPL-2.0-or-later
// Times LSW1's disc reads one by one on a real Wii in GameCube mode. See README.md.
//
// It drives the disc interface itself, as the game's library does, with interrupts off, and only
// ever asks the drive to read. Results stay in memory until a pass is over and the drive is idle.

#include <fat.h>
#include <gccore.h>
#include <malloc.h>
#include <ogc/lwp_watchdog.h>
#include <ogc/machine/processor.h>
#include <sdcard/gcsd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "console.h"

#define PASSES 10
#define MAX_READ 0x100000  // Also in table.py.
#define ERROR_BIT 0x80000000u

typedef struct
{
  char magic[4];
  u32 variants, groups, reads;
} Table;

typedef struct
{
  char name[24];
  u32 first, count;
} Group;

typedef struct
{
  u32 offset, length, gap;
} Read;

typedef struct
{
  u32 gap, took;
} Time;

// The results file is a FileHeader, then a PassHeader, its times and a CRC of both for each pass.
typedef struct
{
  char magic[4];
  u32 pass, variant, count, retries, last_error;
} PassHeader;

extern const u8 table[];
static const Table* const s_table = (const Table*)table;
static const Group* s_groups;
static const Read* s_reads;

// The processor never touches this, so it can't be in the cache and needs no work between reads.
static u8* s_buffer;
static u8* s_file;
static u32 s_file_size, s_saved;
static char s_path[32];

// Returns whether every read worked. Nothing else runs until it is done.
static bool run_group(const Group* group, Time* times)
{
  const Read* const reads = &s_reads[group->first];
  bool good = true;
  u32 level;
  _CPU_ISR_Disable(level);
  u32 done = gettick();
  for (u32 i = 0; i < group->count && good; ++i)
  {
    DI[STATUS] = STATUS_CLEAR;
    DI[COMMAND0] = 0xA8000000;
    DI[COMMAND1] = reads[i].offset >> 2;
    DI[COMMAND2] = reads[i].length;
    DI[ADDRESS] = MEM_VIRTUAL_TO_PHYSICAL(s_buffer);
    DI[LENGTH] = reads[i].length;
    u32 start;
    do
      start = gettick();
    while (start - done < reads[i].gap);
    DI[CONTROL] = 3;
    const u32 failed = wait_for_drive(start, 5 * CLOCK);
    times[i].gap = start - done;
    done = gettick();
    times[i].took = done - start;
    if (failed)
    {
      times[i].took |= ERROR_BIT;
      s_last_error = failed;
      good = false;
    }
  }
  _CPU_ISR_Restore(level);
  if (!good && s_last_error != TIMED_OUT)
    command(0xE0000000, &s_last_error);
  return good;
}

static u32 crc32(const u8* data, u32 size)
{
  u32 crc = ~0u;
  while (size--)
  {
    crc ^= *data++;
    for (int i = 0; i < 8; ++i)
      crc = (crc >> 1) ^ (0xEDB88320 & -(crc & 1));
  }
  return ~crc;
}

static bool mount_card(void)
{
  static const struct
  {
    const char* name;
    const DISC_INTERFACE* interface;
  } CARDS[] = {{"carda", &__io_gcsda}, {"cardb", &__io_gcsdb}, {"port2", &__io_gcsd2}};
  static int s_mounted = -1;
  if (s_mounted >= 0)
  {
    fatUnmount(CARDS[s_mounted].name);
    CARDS[s_mounted].interface->shutdown();
    s_mounted = -1;
  }
  for (int i = 0; i < 3; ++i)
  {
    if (!CARDS[i].interface->startup() || !fatMountSimple(CARDS[i].name, CARDS[i].interface))
      continue;
    s_mounted = i;
    for (int n = 1; n < 100; ++n)
    {
      snprintf(s_path, sizeof(s_path), "%s:/LSW1T%03d.BIN", CARDS[i].name, n);
      if (access(s_path, F_OK) != 0)
        return true;
    }
  }
  return false;
}

// Adds what isn't on the card yet, then reads the whole file back to check it.
static bool save(void)
{
  FILE* f = fopen(s_path, s_saved ? "ab" : "wb");
  if (!f)
    return false;
  const u32 size = s_file_size - s_saved;
  bool good = fwrite(s_file + s_saved, 1, size, f) == size;
  good = fclose(f) == 0 && good;
  f = good ? fopen(s_path, "rb") : NULL;
  if (!f)
    return false;
  static u8 s_check[0x4000];
  for (u32 at = 0; at < s_file_size && good; at += sizeof(s_check))
  {
    const u32 part = s_file_size - at < sizeof(s_check) ? s_file_size - at : sizeof(s_check);
    good = fread(s_check, 1, part, f) == part && memcmp(s_check, s_file + at, part) == 0;
  }
  good = good && fgetc(f) == EOF;
  fclose(f);
  if (good)
    s_saved = s_file_size;
  return good;
}

static u32 buttons(void)
{
  PAD_ScanPads();
  return PAD_ButtonsHeld(0) | PAD_ButtonsHeld(1) | PAD_ButtonsHeld(2) | PAD_ButtonsHeld(3);
}

static void wait_for(u32 button)
{
  while (buttons() & button)
    VIDEO_WaitVSync();
  while (!(buttons() & button))
    VIDEO_WaitVSync();
}

static void retry_message(const char* message)
{
  printf("\n  %s\n  Then press A to try again.\n", message);
  wait_for(PAD_BUTTON_A);
}

int main(void)
{
  start_screen();
  printf("\n  LSW1 disc timer, music off\n\n");

  s_groups = (const Group*)(s_table + 1);
  s_reads = (const Read*)(s_groups + s_table->variants * s_table->groups);
  const u32 table_size = (const u8*)(s_reads + s_table->reads) - table;
  u32 largest = 0;
  for (u32 v = 0; v < s_table->variants; ++v)
  {
    u32 count = 0;
    for (u32 g = 0; g < s_table->groups; ++g)
      count += s_groups[v * s_table->groups + g].count;
    if (count > largest)
      largest = count;
  }
  s_buffer = memalign(32, MAX_READ);
  s_file = memalign(32, sizeof(FileHeader) +
                            PASSES * (sizeof(PassHeader) + largest * sizeof(Time) + sizeof(u32)));
  if (!s_buffer || !s_file)
  {
    printf("  Not enough memory.\n");
    wait_for(0);
  }
  DCInvalidateRange(s_buffer, MAX_READ);

  FileHeader* const header = (FileHeader*)s_file;
  memset(header, 0, sizeof(*header));
  memcpy(header->magic, "LTR1", 4);
  header->table_crc = crc32(table, table_size);
  header->frames_60 = time_60_frames();
  header->console = *(vu32*)0x8000002C;
  header->processor = mfpvr();
  header->flipper = PI[11];
  s_file_size = sizeof(*header);

  // In Wii mode this clock runs half as fast again.
  if (header->frames_60 > 55000000)
  {
    printf("  This console is in Wii mode, so its loads aren't the game's.\n"
           "  Start this from Swiss instead. You can turn the console off.\n");
    for (;;)
      VIDEO_WaitVSync();
  }

  while (!mount_card())
    retry_message("No SD card found in a memory card slot, or it isn't FAT32.\n  Put it in.");
  while (!save())
  {
    retry_message("Can't write to the SD card. Is it locked or full?");
    mount_card();
  }
  printf("  Saving to %s\n", s_path);

  for (;;)
  {
    printf("  Starting the disc...\n");
    if (!start_drive(header))
      retry_message("Can't read the disc. Check that it's in and clean.");
    else if (memcmp(header->disc, "GL5E4F", 6) != 0)
      retry_message("That isn't the USA LEGO Star Wars disc. Swap it.");
    else
      break;
  }
  printf("  USA disc found.\n\n  Ready. This takes about 15 minutes. Leave the Wii alone\n"
         "  until it says DONE. Hold B between loads to stop early.\n\n  Press A to start.\n");
  wait_for(PAD_BUTTON_A);

  // The file starts again now that the header is complete.
  s_saved = 0;
  bool stopped = false;
  u32 passes = 0;
  while (passes < PASSES && !stopped)
  {
    PassHeader* const pass = (PassHeader*)(s_file + s_file_size);
    Time* times = (Time*)(pass + 1);
    memset(pass, 0, sizeof(*pass));
    memcpy(pass->magic, "PASS", 4);
    pass->pass = passes;
    pass->variant = passes % s_table->variants;
    s_last_error = 0;
    for (u32 g = 0; g < s_table->groups && !stopped; ++g)
    {
      const Group* const group = &s_groups[pass->variant * s_table->groups + g];
      printf("\x1b[2J\n  LSW1 disc timer, music off\n\n  Pass %u of %u\n  %u of %u: %s\n\n"
             "  Passes saved: %u    Reads tried again: %u\n\n  Hold B to stop early.\n",
             (unsigned)passes + 1, PASSES, (unsigned)g + 1, (unsigned)s_table->groups, group->name,
             (unsigned)passes, (unsigned)pass->retries);
      VIDEO_WaitVSync();
      for (int attempt = 0; !run_group(group, times); ++attempt)
      {
        ++pass->retries;
        if (!start_drive(header) || attempt == 2)
        {
          printf("\n  The drive reported error %08x.", (unsigned)s_last_error);
          retry_message("Check that the disc is in and clean.");
          start_drive(header);
          attempt = -1;
        }
      }
      times += group->count;
      pass->count += group->count;
      stopped = (buttons() & PAD_BUTTON_B) != 0;
      if (g + 1 == s_table->groups)
        stopped = false;  // This pass is complete, so keep it and look again after the next load.
    }
    if (stopped)
      break;
    pass->last_error = s_last_error;
    const u32 size = (u8*)times - (u8*)pass;
    const u32 crc = crc32((u8*)pass, size);
    memcpy(times, &crc, sizeof(crc));
    s_file_size += size + sizeof(crc);

    while (!save())
    {
      retry_message("Can't write to the SD card. Check that it's in.");
      s_saved = 0;  // Write everything to a new file.
      mount_card();
    }
    ++passes;
  }

  printf("\x1b[2J\n  LSW1 disc timer, music off\n\n  %s. %u passes saved to\n  %s\n\n"
         "  You can turn the Wii off and take the card out.\n",
         stopped ? "STOPPED" : "DONE", (unsigned)passes, s_path);
  for (;;)
    VIDEO_WaitVSync();
}
