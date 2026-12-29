// SPDX-License-Identifier: GPL-2.0-or-later
#include "console.h"
#include "journal.h"
extern const u8 resident[], resident_end[];
#include <stdio.h>

bool prepare_card(State* state, const u8* drive_date, u32 frames_60);
extern const u8 stage[], stage_end[];

int main(void)
{
  start_screen();
#define TEXT_OF(x) #x
#define TEXT(x) TEXT_OF(x)
  // One piece, so the launcher finds it in the file.
  static const char version[] = "podrace.dol version " TEXT(RECORDER);
  printf("\n  %s  -  experimental console recording\n\n", version);
  FileHeader header = {0};
  const u32 frames_60 = time_60_frames();
  if (frames_60 > 55000000)
    printf("  Start from Swiss in GameCube mode.\n");
  else if (!start_drive(&header))
    printf("  Cannot read the disc.\n");
  else if (memcmp(header.disc, "GL5E4F", 6) || header.disc[6] || header.disc[7])
    printf("  Requires the original USA LEGO Star Wars disc.\n");
  else
  {
    memset(STATE, 0, 0x680);
    if (!prepare_card(STATE, header.drive + 4, frames_60))
    {
      printf("  Recording unavailable. Check slot B and write protection.\n  "
             "Power off and retry.\n");
      for (;;)
        VIDEO_WaitVSync();
    }

    printf("  GL5E4F revision 0. Starting game...\n");
    // The game can reuse the framebuffer as soon as the apploader starts.
    VIDEO_SetBlack(TRUE);
    VIDEO_Flush();
    VIDEO_WaitVSync();
    memcpy((void*)0x80001820, resident, resident_end - resident);
    DCFlushRange((void*)0x80001820, 0x17e0);
    ICInvalidateRange((void*)0x80001820, 0x17e0);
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
