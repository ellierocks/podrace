// SPDX-License-Identifier: GPL-2.0-or-later
#include "console.h"
#include <stdio.h>

extern const u8 stage[], stage_end[];

int main(void)
{
  start_screen();
  printf("\n  Podrace disc boot test (no recording)\n\n");
  FileHeader header = {0};
  if (time_60_frames() > 55000000)
    printf("  Start from Swiss in GameCube mode.\n");
  else if (!start_drive(&header))
    printf("  Cannot read the disc.\n");
  else if (memcmp(header.disc, "GL5E4F", 6) || header.disc[6] || header.disc[7])
    printf("  Requires the original USA LEGO Star Wars disc.\n");
  else
  {
    printf("  GL5E4F revision 0. Starting game...\n");
    // The game can reuse the framebuffer as soon as the apploader starts.
    VIDEO_SetBlack(TRUE);
    VIDEO_Flush();
    VIDEO_WaitVSync();
    SYS_ResetSystem(SYS_SHUTDOWN, 0, 0);
    IRQ_Disable();
    memcpy((void*)0x80000000, header.disc, 32);
    void* target = (void*)0x81000000;
    const u32 size = stage_end - stage;
    memcpy(target, stage, size);
    DCFlushRange(target, size);
    ICInvalidateRange(target, size);
    ((void (*)(void))target)();
  }
  for (;;)
    VIDEO_WaitVSync();
}
