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
#define CHUNK 128
static Header buffer[CHUNK] ATTRIBUTE_ALIGN(32);
static u8 card_workarea[CARD_WORKAREA_SIZE] ATTRIBUTE_ALIGN(32);
static u8 card_block[8192] ATTRIBUTE_ALIGN(32);
static u32 run, reserve_sectors, base, mapped;
static bool fragmented;
static DISC_INTERFACE card;
static FN_MEDIUM_WRITESECTORS write_device;
#ifdef MAILBOX
#include "test-device.h"
#endif

// Probe and mount Slot A strictly read-only, copying only GL5E (LEGO Star Wars)
// save files as packed GCI records (64-byte card_direntry + raw save blocks).
static void read_slot_a_saves(u16* out_mbits, u8** out_data, u32* out_bytes, u16* out_sectors)
{
  *out_mbits = 0;
  *out_data = NULL;
  *out_bytes = 0;
  *out_sectors = 0;

  CARD_Init(NULL, NULL);
  s32 mem_size = 0, sect_size = 0, ret = CARD_ERROR_BUSY;
  for (int i = 0; i < 60 && ret == CARD_ERROR_BUSY; ++i)
  {
    ret = CARD_ProbeEx(CARD_SLOTA, &mem_size, &sect_size);
    if (ret == CARD_ERROR_BUSY)
      VIDEO_WaitVSync();
  }
  if (ret != CARD_ERROR_READY || mem_size < 4 || mem_size > 128 || sect_size != 8192)
  {
    printf("  Slot A: no memory card.\n");
    return;
  }
  *out_mbits = (u16)mem_size;
  ret = CARD_Mount(CARD_SLOTA, card_workarea, NULL);
  if (ret < 0)
  {
    CARD_Unmount(CARD_SLOTA);
    printf("  Slot A: %u-block card (unreadable, err %d).\n", (unsigned)(mem_size * 16 - 5),
           (int)ret);
    return;
  }

  u8* buf = NULL;
  u32 used = 0, cap = 0, count = 0;
  const u32 max_bytes = MAX_SAVE_SECTORS * 512u;
  card_dir dir;
  for (s32 r = CARD_FindFirst(CARD_SLOTA, &dir, true); r == CARD_ERROR_READY;
       r = CARD_FindNext(&dir))
  {
    if (memcmp(dir.gamecode, "GL5E", 4) != 0)
      continue;
    card_direntry entry;
    _Static_assert(sizeof(card_direntry) == 64, "GCI header size");
    if (CARD_GetStatusEx(CARD_SLOTA, (s32)dir.fileno, &entry) != CARD_ERROR_READY)
      continue;
    if (memcmp(entry.gamecode, "GL5E", 4) != 0 || entry.length == 0 || entry.length > 2043)
      continue;
    u32 data_len = (u32)entry.length * 8192u;
    u32 rec_len = 64u + data_len;
    if (rec_len > max_bytes - used)
    {
      printf("  Slot A: GL5E saves exceed %u KiB limit, skipping extra.\n",
             (unsigned)(max_bytes / 1024));
      break;
    }
    card_file file;
    if (CARD_OpenEntry(CARD_SLOTA, &dir, &file) != CARD_ERROR_READY)
      continue;
    if (file.len != (s32)data_len)
    {
      CARD_Close(&file);
      continue;
    }
    if (used + rec_len > cap)
    {
      u32 next_cap = used + rec_len;
      u8* next = realloc(buf, next_cap);
      if (!next)
      {
        CARD_Close(&file);
        break;
      }
      buf = next;
      cap = next_cap;
    }
    memcpy(buf + used, &entry, 64);
    bool read_ok = true;
    for (u32 off = 0; off < data_len; off += 8192u)
    {
      if (CARD_Read(&file, card_block, 8192u, off) != CARD_ERROR_READY)
      {
        read_ok = false;
        break;
      }
      memcpy(buf + used + 64u + off, card_block, 8192u);
    }
    CARD_Close(&file);
    if (read_ok)
    {
      used += rec_len;
      ++count;
    }
  }
  CARD_Unmount(CARD_SLOTA);
  if (used > 0)
  {
    *out_data = buf;
    *out_bytes = used;
    *out_sectors = (u16)((used + 511u) / 512u);
    printf("  Slot A: %u-block card, %u GL5E save%s (%u KiB).\n", (unsigned)(mem_size * 16 - 5),
           (unsigned)count, count == 1 ? "" : "s", (unsigned)((used + 1023u) / 1024u));
  }
  else
  {
    free(buf);
    printf("  Slot A: %u-block card, no GL5E saves.\n", (unsigned)(mem_size * 16 - 5));
  }
}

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
    if (h.magic != EMPTY || h.run != run || h.sectors != reserve_sectors)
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
  if (fread(&h, 512, 1, f) != 1 || h.magic != MAGIC || h.run != run || h.sectors < 2 ||
      h.sectors > SECTORS)
  {
    fclose(f);
    return true;
  }
  u32 total = h.sectors;
  u32 data_start = 1 + h.save_sectors;
  if (data_start >= total || h.save_sectors > MAX_SAVE_SECTORS)
  {
    fclose(f);
    return true;
  }
  if (fseek(f, 0, SEEK_END) != 0 || ftell(f) != (long)(total * 512) ||
      fseek(f, (long)(data_start * 512), SEEK_SET) != 0)
  {
    fclose(f);
    return true;
  }
  u32 keep = total;
  bool found_empty = false;
  for (u32 i = data_start; i < total && !found_empty;)
  {
    u32 want = total - i < CHUNK ? total - i : CHUNK;
    size_t got = fread(buffer, 512, want, f);
    if (got != want)
    {
      fclose(f);
      return false;
    }
    for (u32 j = 0; j < want; ++j)
    {
      if (buffer[j].magic == DATA)
        continue;
      Header expected = {
          .magic = EMPTY, .run = run, .started = i + j - data_start, .sectors = total};
      if (memcmp(&buffer[j], &expected, 512))
      {
        fclose(f);
        return true;
      }
      keep = i + j;
      found_empty = true;
      break;
    }
    i += want;
  }
  if (!found_empty || keep >= total)
  {
    fclose(f);
    return true;
  }
  Header tail;
  Header expected_tail = {
      .magic = EMPTY, .run = run, .started = (total - 1) - data_start, .sectors = total};
  bool tail_ok = fseek(f, (long)((total - 1) * 512), SEEK_SET) == 0 && fread(&tail, 512, 1, f) == 1 &&
                 !memcmp(&tail, &expected_tail, 512);
  fclose(f);
  if (!tail_ok)
    return true;
  int fd = open(path, O_WRONLY);
  if (fd < 0)
    return false;
  bool done = ftruncate(fd, keep * 512) == 0;
  close(fd);
  return done;
}

bool prepare_card(State* state, const u8* drive_date, u32 frames_60)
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
  printf("  %u MiB free.\n", (unsigned)free_mb);
  if (free_mb < 3)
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
  u16 slot_a_mbits = 0, save_sectors = 0;
  u8* save_buf = NULL;
  u32 save_bytes = 0;
  read_slot_a_saves(&slot_a_mbits, &save_buf, &save_bytes, &save_sectors);

  ++run;
  snprintf(path, sizeof(path), "%s/%s_%06u.podrace", month, stamp, (unsigned)run);
  printf("  Run %u   %s\n\n"
         "  Stop: hold L+R+Z+Down until the top-left bar fills.\n"
         "  Yellow = saving   Green = safe to power off   Red = SD error\n"
         "  Leave the card in slot B during play.\n\n",
         (unsigned)run, stamp);
  // A minute of play takes some 25 KiB, resets and all.
  const bool full = free_mb >= 17;
  if (full)
    printf("  Press A to record for up to 10 hours\n"
           "  Press X to record for up to 1 hour, which is ready sooner\n");
  else
    printf("  Press A to record for up to 1 hour. Free 17 MiB for more.\n");
  reserve_sectors = QUICK_SECTORS;
#ifndef MAILBOX
  for (;;)
  {
    VIDEO_WaitVSync();
    PAD_ScanPads();
    u16 down = PAD_ButtonsDown(0);
    if (down & PAD_BUTTON_A)
    {
      reserve_sectors = full ? SECTORS : QUICK_SECTORS;
      break;
    }
    if (down & PAD_BUTTON_X)
      break;
  }
#endif
  u32 data_start = 1 + save_sectors;
  u32 expected_mapped = reserve_sectors - data_start;
  base = mapped = 0;
  fragmented = false;
  int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0666);
  if (fd < 0)
  {
    free(save_buf);
    return false;
  }
  printf("  Preparing %u MiB...\n", (unsigned)(reserve_sectors / 2048));
  bool ok = true;
  for (u32 i = 0; i < reserve_sectors && ok; i += CHUNK)
  {
    u32 n = reserve_sectors - i < CHUNK ? reserve_sectors - i : CHUNK;
    for (u32 j = 0; j < n; j++)
    {
      u32 sec = i + j;
      if (sec == 0)
      {
        buffer[j] = (Header){.magic = MAGIC,
                             .run = run,
                             .started = now,
                             .sectors = reserve_sectors,
                             .clock = 40500000,
                             .console = *(vu32*)0x8000002c,
                             .processor = mfpvr(),
                             .flipper = *(volatile u32*)0xcc00302c,
                             .disc = "GL5E4F",
                             .card_mbits = slot_a_mbits,
                             .save_sectors = save_sectors,
                             .save_bytes = save_bytes,
                             .card_flags = CARD_FLAG_PROBED | FAST_PADS,
                             .frames_60 = frames_60,
                             .recorder = RECORDER};
        memcpy(buffer[j].drive_date, drive_date, 4);
      }
      else if (sec < data_start)
      {
        u32 off = (sec - 1) * 512u;
        u32 avail = off < save_bytes ? save_bytes - off : 0;
        u32 copy = avail > 512u ? 512u : avail;
        memset(&buffer[j], 0, 512);
        if (copy)
          memcpy(&buffer[j], save_buf + off, copy);
      }
      else
      {
        buffer[j] = (Header){.magic = EMPTY,
                             .run = run,
                             .started = sec - data_start,
                             .sectors = reserve_sectors};
      }
    }
    ok = write(fd, buffer, n * 512) == (ssize_t)(n * 512);
    printf("\r  Preparing card... %3u%%", (unsigned)((i + n) * 100 / reserve_sectors));
  }
  printf("\n");
  free(save_buf);
  ok = close(fd) == 0 && ok;
  fatUnmount("cardb");
  if (!ok || !base || base > UINT32_MAX - SECTORS || fragmented || mapped != expected_mapped)
  {
    printf("  Need %u MiB of contiguous writable space.\n", (unsigned)(reserve_sectors / 2048));
    return false;
  }
  if (!card.startup() || !sector_addressed())
    return false;
  // Spot-check start, end and evenly spaced sectors across the contiguous span.
  for (u32 s = 0; s < 16; ++s)
  {
    u32 idx = s == 0 ? 0 : s == 1 ? 1 : s == 15 ? mapped - 1 : (mapped - 1) * s / 15;
    if (!card.readSectors(base + idx, 1, buffer))
      return false;
    Header expected = {.magic = EMPTY, .run = run, .started = idx, .sectors = reserve_sectors};
    if (memcmp(&buffer[0], &expected, 512))
      return false;
  }
  state->run = run;
  state->started = now;
  state->sector = base;
  state->guard = ~base;
  state->limit = mapped;
  return true;
}
