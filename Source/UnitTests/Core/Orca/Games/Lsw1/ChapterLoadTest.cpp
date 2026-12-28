// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <map>

#include <gtest/gtest.h>

#include "Core/Orca/Engine/GuestMemory.h"
#include "Core/Orca/Games/Lsw1/ChapterLoad.h"

namespace
{
class FakeMemory final : public Orca::UX::GuestMemory
{
public:
  bool Valid(u32 address) const override { return bytes.contains(address); }
  u8 Read8(u32 address) const override { return bytes.at(address); }
  u16 Read16(u32 address) const override
  {
    return static_cast<u16>(Read8(address) << 8 | Read8(address + 1));
  }
  u32 Read32(u32 address) const override
  {
    return u32(Read16(address)) << 16 | Read16(address + 2);
  }
  void Write8(u32 address, u8 value) override { bytes[address] = value; }
  void Write16(u32 address, u16 value) override
  {
    Write8(address, static_cast<u8>(value >> 8));
    Write8(address + 1, static_cast<u8>(value));
  }
  void Write32(u32 address, u32 value) override
  {
    Write16(address, static_cast<u16>(value >> 16));
    Write16(address + 2, static_cast<u16>(value));
  }

  std::map<u32, u8> bytes;
};

constexpr u32 kChapterLoaded = 0x804093E4;
constexpr u32 kLoaderQueueCount = 0x80408E80;
constexpr u32 kActiveLoaderJob = 0x8040A624;
constexpr u32 kCurrentChapter = 0x804093C8;
constexpr u32 kCrawlFade = 0x8040A654;
constexpr u32 kCrawlFadeMax = 0x804093F0;
constexpr u32 kFloatOneBits = 0x3F800000u;

void ChapterCrawlLoading(FakeMemory& mem, s32 chapter = 2, u32 active_job = 0x802D5D94)
{
  mem.Write32(kChapterLoaded, 0);
  mem.Write32(kLoaderQueueCount, 1);
  mem.Write32(kActiveLoaderJob, active_job);
  mem.Write32(kCurrentChapter, static_cast<u32>(chapter));
  mem.Write32(kCrawlFadeMax, kFloatOneBits);
  mem.Write32(kCrawlFade, kFloatOneBits);
}
}  // namespace

TEST(Lsw1ChapterLoad, DetectsConfirmedChapterCrawlLoading)
{
  FakeMemory mem;
  // Escape from Naboo (chapter 2) with active worker job running.
  ChapterCrawlLoading(mem, 2, 0x802D5D94);
  EXPECT_TRUE(Orca::Lsw1::InChapterLoad(mem));

  // First crawl boundary right after fn_8009D160 before lower-priority worker pops the job.
  ChapterCrawlLoading(mem, 2, 0);
  EXPECT_TRUE(Orca::Lsw1::InChapterLoad(mem));

  // First story chapter (0) and Episode IV bonus chapter (0x14).
  ChapterCrawlLoading(mem, 0);
  EXPECT_TRUE(Orca::Lsw1::InChapterLoad(mem));
  ChapterCrawlLoading(mem, 0x14);
  EXPECT_TRUE(Orca::Lsw1::InChapterLoad(mem));
}

TEST(Lsw1ChapterLoad, StopsImmediatelyOnceLoadedOrWorkerIdle)
{
  FakeMemory mem;

  // Start prompt / Start input window: fn_800CA388 has written lbl_804093E4 = 1.
  ChapterCrawlLoading(mem);
  mem.Write32(kChapterLoaded, 1);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  // No active load worker in queue, or out-of-range queue count.
  ChapterCrawlLoading(mem);
  mem.Write32(kLoaderQueueCount, 0);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  ChapterCrawlLoading(mem);
  mem.Write32(kLoaderQueueCount, 17);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  // Corrupt active job pointer outside MEM1.
  ChapterCrawlLoading(mem);
  mem.Write32(kActiveLoaderJob, 0x12345678);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));
}

TEST(Lsw1ChapterLoad, RejectsNonChapterNonCrawlAndUninitializedStates)
{
  FakeMemory mem;

  // Diner (0x15) and none (-1).
  ChapterCrawlLoading(mem, 0x15);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));
  ChapterCrawlLoading(mem, -1);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  // Non-crawl path / normal gameplay (crawl fade is 0.0f) or fading out (0.5f).
  ChapterCrawlLoading(mem);
  mem.Write32(kCrawlFade, 0);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  ChapterCrawlLoading(mem);
  mem.Write32(kCrawlFade, 0x3F000000u);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  // .sdata not initialized (kCrawlFadeMax != 1.0f).
  ChapterCrawlLoading(mem);
  mem.Write32(kCrawlFadeMax, 0);
  mem.Write32(kCrawlFade, 0);
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(mem));

  // Missing/unmapped guest memory.
  FakeMemory empty;
  EXPECT_FALSE(Orca::Lsw1::InChapterLoad(empty));
}

TEST(Lsw1ChapterLoad, ModeGateRequiresLiveSoloFastLoadsOnly)
{
  using Orca::Lsw1::AllowSoloChapterFastLoad;
  // Live solo + Fast loads -> allowed.
  EXPECT_TRUE(AllowSoloChapterFastLoad(true, false, false, false, false, true));

  // Normal solo (Fast loads off) -> disallowed.
  EXPECT_FALSE(AllowSoloChapterFastLoad(true, false, false, false, false, false));
  // Not solo -> disallowed.
  EXPECT_FALSE(AllowSoloChapterFastLoad(false, false, false, false, false, true));
  // Link / co-op -> disallowed.
  EXPECT_FALSE(AllowSoloChapterFastLoad(true, true, false, false, false, true));
  // Replay playback -> disallowed.
  EXPECT_FALSE(AllowSoloChapterFastLoad(true, false, true, false, false, true));
  // Online match -> disallowed.
  EXPECT_FALSE(AllowSoloChapterFastLoad(true, false, false, true, false, true));
  // Resimulation -> disallowed.
  EXPECT_FALSE(AllowSoloChapterFastLoad(true, false, false, false, true, true));
}
