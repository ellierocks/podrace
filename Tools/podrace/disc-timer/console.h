// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <gccore.h>
#include <ogc/lwp_watchdog.h>
#include <string.h>
#include <unistd.h>

#define CLOCK 40500000u
#define TIMED_OUT 0xFFFFFFFFu

typedef struct
{
  char magic[4];
  u32 table_crc, frames_60, console, processor, flipper, streaming, reserved;
  u8 drive[32], disc[32];
} FileHeader;

static vu32* const DI = (vu32*)0xCC006000;
static vu32* const PI = (vu32*)0xCC003000;
enum
{
  STATUS,
  COVER,
  COMMAND0,
  COMMAND1,
  COMMAND2,
  ADDRESS,
  LENGTH,
  CONTROL,
  IMMEDIATE
};
#define STATUS_CLEAR 0x54  // Clears every interrupt flag and leaves them all masked.
#define STATUS_ERROR 0x04

static u8 s_small[32] ATTRIBUTE_ALIGN(32);

static u32 s_last_error;

static u32 wait_for_drive(u32 start, u32 timeout)
{
  while (DI[CONTROL] & 1)
  {
    // Look every microsecond, to stay out of the transfer's way.
    const u32 now = gettick();
    if (now - start > timeout)
      return TIMED_OUT;
    while (gettick() - now < CLOCK / 1000000)
      ;
  }
  return DI[STATUS] & STATUS_ERROR;
}

// A command with no data. Returns 0 if it worked.
static u32 command(u32 command0, u32* result)
{
  DI[STATUS] = STATUS_CLEAR;
  DI[COMMAND0] = command0;
  DI[COMMAND1] = 0;
  DI[COMMAND2] = 0;
  DI[IMMEDIATE] = 0;
  DI[CONTROL] = 1;
  const u32 failed = wait_for_drive(gettick(), 5 * CLOCK);
  if (result)
    *result = DI[IMMEDIATE];
  return failed;
}

// The 32 byte answers: the drive's version and the disc's ID.
static u32 small_read(u32 command0, u32 command2, u8* out)
{
  DCInvalidateRange(s_small, sizeof(s_small));
  DI[STATUS] = STATUS_CLEAR;
  DI[COMMAND0] = command0;
  DI[COMMAND1] = 0;
  DI[COMMAND2] = command2;
  DI[ADDRESS] = MEM_VIRTUAL_TO_PHYSICAL(s_small);
  DI[LENGTH] = sizeof(s_small);
  DI[CONTROL] = 3;
  const u32 failed = wait_for_drive(gettick(), 15 * CLOCK);
  DCInvalidateRange(s_small, sizeof(s_small));
  memcpy(out, s_small, sizeof(s_small));
  return failed;
}

// Resets the drive and sets it up as starting a game does: read the ID, then set the size of the
// audio stream's buffer from it, which is taken from what the drive has for data.
static bool start_drive(FileHeader* header)
{
  for (int attempt = 0; attempt < 5; ++attempt)
  {
    const u32 reset = PI[9];
    PI[9] = (reset & ~4u) | 1;
    usleep(100);
    PI[9] = reset | 5;
    usleep(1200000);

    if (DI[COVER] & 1)  // The lid is open or there is no disc.
      continue;
    if (small_read(0xA8000040, 32, header->disc) == 0)
    {
      const u8 on = header->disc[8], size = header->disc[9];
      header->streaming = on ? 0xE4010000 | (size ? size & 15 : 10) : 0xE4000000;
      small_read(0x12000000, 32, header->drive);
      if (command(header->streaming, NULL) == 0)
        return true;
    }
    command(0xE0000000, &s_last_error);
  }
  return false;
}

static void start_screen(void)
{
  VIDEO_Init();
  PAD_Init();
  GXRModeObj* const mode = VIDEO_GetPreferredMode(NULL);
  void* const screen = MEM_K0_TO_K1(SYS_AllocateFramebuffer(mode));
  VIDEO_ClearFrameBuffer(mode, screen, COLOR_BLACK);
  console_init(screen, 40, 40, mode->fbWidth - 80, mode->xfbHeight - 80,
               mode->fbWidth * VI_DISPLAY_PIX_SZ);
  VIDEO_Configure(mode);
  VIDEO_SetNextFramebuffer(screen);
  VIDEO_SetBlack(FALSE);
  VIDEO_Flush();
  VIDEO_WaitVSync();
  VIDEO_WaitVSync();
}

static u32 time_60_frames(void)
{
  VIDEO_WaitVSync();
  const u32 start = gettick();
  for (int i = 0; i < 60; ++i)
    VIDEO_WaitVSync();
  return gettick() - start;
}
