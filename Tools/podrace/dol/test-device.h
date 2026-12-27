// SPDX-License-Identifier: GPL-2.0-or-later
#include <ogc/lwp_watchdog.h>
// Test build only. The host supplies an unmounted FAT image over Dolphin shared
// RAM.
static bool transfer(u32 op, u32 sector, u32 count, const void* data)
{
  volatile u32* request = (volatile u32*)0x800029e0;
  request[1] = sector;
  request[2] = count;
  request[3] = (u32)data & 0x1ffffff;
  request[0] = op;
  u32 start = gettick();
  while (request[0] == op)
    if (gettick() - start > 405000000)
      return false;
  return !request[0];
}
static bool read_image(sec_t first, sec_t count, void* data)
{
  return transfer(1, first, count, data);
}
static bool write_image(sec_t first, sec_t count, const void* data)
{
  return transfer(2, first, count, data);
}
static bool yes(void)
{
  return true;
}
