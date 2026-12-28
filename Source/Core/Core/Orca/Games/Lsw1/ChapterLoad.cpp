// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Games/Lsw1/ChapterLoad.h"

#include "Common/CommonTypes.h"
#include "Core/Core.h"
#include "Core/Orca/Engine/GuestMemory.h"
#include "Core/Orca/Games/Lsw1/Nameplates.h"
#include "Core/Orca/Profile.h"

namespace Orca::Lsw1
{
namespace
{
// Addresses from the matching decompilation (lsw1-decomp, config/GL5E4F/symbols.txt),
// matching fn_800CA4AC, fn_800CA388, fn_8009D160 and fn_8009D41C.
constexpr u32 kChapterLoaded = 0x804093E4;     // lbl_804093E4; 0 in fn_800CA4AC until fn_800CA388 finishes
constexpr u32 kLoaderQueueCount = 0x80408E80;  // lbl_80408E80; queued/running worker jobs (0..16)
constexpr u32 kActiveLoaderJob = 0x8040A624;   // lbl_8040A624; active NetJob* in MEM1, or 0
constexpr u32 kCurrentChapter = 0x804093C8;    // lbl_804093C8; s32 chapter index (0..0x14 chapters, 0x15 Diner)
constexpr u32 kCrawlFade = 0x8040A654;         // lbl_8040A654; f32 crawl alpha (kCrawlFadeMax while loading)
constexpr u32 kCrawlFadeMax = 0x804093F0;      // lbl_804093F0; f32 1.0f constant in .sdata

constexpr u32 kMaxLoaderQueue = 16;  // OSInitMessageQueue(..., 0x10)
constexpr s32 kDinerChapter = 0x15;
constexpr u32 kFloatOneBits = 0x3F800000u;
constexpr u32 kMem1Start = 0x80000000u;
constexpr u32 kMem1End = 0x81800000u;

bool Word(const Orca::UX::GuestMemory& memory, u32 address)
{
  return memory.Valid(address) && memory.Valid(address + 3);
}
}  // namespace

bool InChapterLoad(const Orca::UX::GuestMemory& memory)
{
  if (!Word(memory, kChapterLoaded) || !Word(memory, kLoaderQueueCount) ||
      !Word(memory, kActiveLoaderJob) || !Word(memory, kCurrentChapter) ||
      !Word(memory, kCrawlFade) || !Word(memory, kCrawlFadeMax))
  {
    return false;
  }

  // fn_800CA4AC clears lbl_804093E4 to 0 on entry and skips Start checks / Start prompt until
  // fn_800CA388 stores 1 upon completion.
  if (memory.Read32(kChapterLoaded) != 0)
    return false;

  // Confirm the background loader queue has live work (fn_8009D160 increments before entering the
  // crawl loop; fn_8009D41C decrements after fn_800CA388 writes lbl_804093E4 = 1).
  const u32 queued = memory.Read32(kLoaderQueueCount);
  if (queued == 0 || queued > kMaxLoaderQueue)
    return false;

  // On the first crawl boundary before the lower-priority worker thread runs, lbl_8040A624 can
  // still be 0; once running it points to a NetJob in MEM1.
  const u32 active_job = memory.Read32(kActiveLoaderJob);
  if (active_job != 0 && (active_job < kMem1Start || active_job >= kMem1End))
    return false;

  // Only story/bonus chapters (0..0x14), never Diner (0x15) or frontend (-1).
  const s32 chapter = static_cast<s32>(memory.Read32(kCurrentChapter));
  if (chapter < 0 || chapter >= kDinerChapter)
    return false;

  // Confirm .sdata is initialized and fn_800CA4AC is in its chapter crawl path (lbl_8040A654 is
  // set to lbl_804093F0 = 1.0f only on crawl entry and stays equal to it until after Start / fade).
  const u32 fade_max = memory.Read32(kCrawlFadeMax);
  if (fade_max != kFloatOneBits || memory.Read32(kCrawlFade) != fade_max)
    return false;

  return true;
}

bool InChapterLoad(const Core::CPUThreadGuard& guard)
{
  const Orca::Profile* profile = Orca::ActiveProfile();
  if (!profile || profile->game_id != Orca::UX::Lsw1::GAME_ID)
    return false;
  Orca::UX::GuardMemory memory(guard);
  return InChapterLoad(memory);
}
}  // namespace Orca::Lsw1
