// SPDX-License-Identifier: GPL-2.0-or-later
#include <dirent.h>
#include <errno.h>
#include <fat.h>
#include <fcntl.h>
#include <gccore.h>
#include <ogc/machine/processor.h>
#include <sdcard/card_cmn.h>
#include <sdcard/card_io.h>
#include <sdcard/gcsd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#include <time.h>
#include <unistd.h>
#include "journal.h"

#define ROOT "cardb:/podrace/replays"
#define EMPTY 0x50414430u
static Header buffer[32] ATTRIBUTE_ALIGN(32);
static u32 run, base, mapped;
static bool fragmented;
static DISC_INTERFACE card;
static FN_MEDIUM_WRITESECTORS write_device;
#ifdef MAILBOX
#include "test-device.h"
#endif

static bool sector_addressed(void)
{
#ifdef MAILBOX
  return true;
#else
  return sdgecko_getAddressingType(1) == CARD_IO_SECTOR_ADDRESSING;
#endif
}

// Observe only the freshly numbered sectors during FAT allocation. Check the
// mapping independently by reading it back from the device after unmount.
static bool write_sectors(sec_t first, sec_t count, const void* data)
{
  if (!write_device(first, count, data))
    return false;
  for (u32 i = 0; i < count; ++i)
  {
    Header h;
    memcpy(&h, (const u8*)data + i * 512, 16);
    if (h.magic != EMPTY || h.run != run || h.sectors != SECTORS)
      continue;
    if (!mapped)
      base = first + i;
    if (first + i != base + mapped || h.started != mapped)
      fragmented = true;
    ++mapped;
  }
  return true;
}

static bool mkdir_ok(const char* path)
{
  return mkdir(path, 0777) == 0 || errno == EEXIST;
}

static bool last_run(char* path, size_t size)
{
  DIR* root = opendir(ROOT);
  if (!root)
    return false;
  struct dirent* e;
  while ((e = readdir(root)))
  {
    const char* name = e->d_name;
    if (strlen(name) != 7 || name[4] != '-' || strspn(name, "0123456789-") != 7)
      continue;
    char folder[64];
    snprintf(folder, sizeof(folder), ROOT "/%.7s", name);
    DIR* month = opendir(folder);
    if (!month)
    {
      closedir(root);
      return false;
    }
    struct dirent* file;
    while ((file = readdir(month)))
    {
      unsigned n;
      int end = 0;
      if (sscanf(file->d_name, "%8u_%6u_%9u.podrace%n", &n, &n, &n, &end) == 3 && end &&
          !file->d_name[end] && n > run)
      {
        run = n;
        snprintf(path, size, "%s/%.*s", folder, end, file->d_name);
      }
    }
    closedir(month);
  }
  closedir(root);
  return run < 999999999;
}

// Discard only our untouched reservation, never a damaged or unrecognised
// sector.
static bool trim(const char* path)
{
  FILE* f = fopen(path, "rb");
  if (!f)
    return false;
  Header h;
  if (fread(&h, 512, 1, f) != 1 || h.magic != MAGIC || h.run != run || h.sectors != SECTORS)
  {
    fclose(f);
    return true;
  }
  u32 keep = 1;
  for (u32 i = 1; fread(&h, 512, 1, f) == 1; ++i)
  {
    Header expected = {.magic = EMPTY, .run = run, .started = i - 1, .sectors = SECTORS};
    if (memcmp(&h, &expected, 512))
      keep = i + 1;
  }
  bool good = !ferror(f) && ftell(f) == SECTORS * 512;
  fclose(f);
  if (!good || keep >= SECTORS)
    return true;
  int fd = open(path, O_WRONLY);
  if (fd < 0)
    return false;
  bool done = ftruncate(fd, keep * 512) == 0;
  close(fd);
  return done;
}

bool prepare_card(State* state)
{
  card = __io_gcsdb;
#ifdef MAILBOX
  card.startup = card.shutdown = card.isInserted = card.clearStatus = yes;
  card.readSectors = read_image;
  card.writeSectors = write_image;
#endif
  write_device = card.writeSectors;
  card.writeSectors = write_sectors;
  if (!card.startup() || !fatMountSimple("cardb", &card) || !sector_addressed())
  {
    printf("  Use a FAT32 SDHC card in slot B.\n");
    return false;
  }
  char path[128] = {0};
  if (!mkdir_ok("cardb:/podrace") || !mkdir_ok(ROOT) || !last_run(path, sizeof(path)))
    return false;
  if (run)
  {
    printf("  Last run %s\n", strrchr(path, '/') + 1);
    if (!trim(path))
      printf("  Could not reclaim unused space.\n");
  }
  struct statvfs fs;
  if (statvfs(ROOT, &fs))
    return false;
  u32 free_mb = (uint64_t)fs.f_bavail * fs.f_frsize / (1024 * 1024);
  printf("  %u MiB free. 16 MiB per run.\n", (unsigned)free_mb);
  if (free_mb < 17)
    return false;
  time_t now = time(NULL);
#ifdef MAILBOX
  now = 0;
#endif
  struct tm* t = gmtime(&now);
  if (!t || t->tm_year < 100 || t->tm_year > 199)
  {
    now = 946684800;
    t = gmtime(&now);
  }
  char month[48], stamp[24];
  strftime(month, sizeof(month), ROOT "/%Y-%m", t);
  strftime(stamp, sizeof(stamp), "%Y%m%d_%H%M%S", t);
  if (!mkdir_ok(month))
    return false;
  ++run;
  snprintf(path, sizeof(path), "%s/%s_%06u.podrace", month, stamp, (unsigned)run);
  printf("  Run %u   %s\n\n  Hold L+R+Z+Down for 90 frames to finish.\n"
         "  Release and wait 10 seconds before powering off.\n"
         "  Leave the card in slot B during play.\n\n  Press A to reserve "
         "space and start.\n",
         (unsigned)run, stamp);
#ifndef MAILBOX
  do
  {
    VIDEO_WaitVSync();
    PAD_ScanPads();
  } while (!(PAD_ButtonsDown(0) & PAD_BUTTON_A));
#endif
  int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0666);
  if (fd < 0)
    return false;
  printf("  Preparing and checking the card...\n");
  bool ok = true;
  for (u32 i = 0; i < SECTORS && ok; i += 32)
  {
    for (u32 j = 0; j < 32; j++)
      buffer[j] = (Header){.magic = EMPTY, .run = run, .started = i + j - 1, .sectors = SECTORS};
    if (!i)
      buffer[0] = (Header){.magic = MAGIC,
                           .run = run,
                           .started = now,
                           .sectors = SECTORS,
                           .clock = 40500000,
                           .console = *(vu32*)0x8000002c,
                           .processor = mfpvr(),
                           .flipper = *(volatile u32*)0xcc00302c,
                           .disc = "GL5E4F"};
    ok = write(fd, buffer, sizeof(buffer)) == sizeof(buffer);
  }
  ok = close(fd) == 0 && ok;
  fatUnmount("cardb");
  if (!ok || !base || base > UINT32_MAX - SECTORS || fragmented || mapped != SECTORS - 1)
  {
    printf("  Need 16 MiB of contiguous writable space.\n");
    return false;
  }
  if (!card.startup() || !sector_addressed())
    return false;
  for (u32 i = 0; i < mapped; i += 32)
  {
    u32 n = mapped - i < 32 ? mapped - i : 32;
    if (!card.readSectors(base + i, n, buffer))
      return false;
    for (u32 j = 0; j < n; j++)
    {
      Header expected = {.magic = EMPTY, .run = run, .started = i + j, .sectors = SECTORS};
      if (memcmp(&buffer[j], &expected, 512))
        return false;
    }
  }
  state->run = run;
  state->started = now;
  state->sector = base;
  state->guard = ~base;
  state->limit = mapped;
  return true;
}
