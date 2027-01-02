// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <array>
#include <chrono>
#include <cstring>
#include <filesystem>
#include <map>
#include <optional>
#include <random>
#include <string>
#include <thread>
#include <vector>

#include <fmt/format.h>
#include <gtest/gtest.h>
#include <xxh3.h>
#include <zstd.h>

#include "Common/CommonPaths.h"
#include "Common/FileUtil.h"
#include "Common/Hash.h"
#include "Common/IOFile.h"
#include "Common/ScopeGuard.h"
#include "Common/Swap.h"
#include "Core/HW/EXI/EXI.h"
#include "Core/HW/GCMemcard/GCMemcard.h"
#include "Core/HW/GCMemcard/GCMemcardRaw.h"
#include "Core/Rollback/DiscRefs.h"
#include "Core/Rollback/DiscRefsHash.h"
#include "Core/Rollback/Loopback.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/RecordedStates.h"
#include "Core/Rollback/ReplayCache.h"
#include "Core/Rollback/SeekCapture.h"

namespace
{
namespace fs = std::filesystem;

struct TempDir
{
  fs::path path;
  TempDir()
  {
    path = fs::temp_directory_path() /
           ("podrace-replay-unit-" + std::to_string(Rollback::PodraceReplay::NowUnix()) + "-" +
            std::to_string(reinterpret_cast<uintptr_t>(this)));
    fs::create_directories(path);
  }
  ~TempDir()
  {
    std::error_code ec;
    fs::remove_all(path, ec);
  }
};

void WriteLauncherHeader(const fs::path& file_path, const std::string& meta_json,
                         const std::string& codes_ini)
{
  File::IOFile file(file_path.string(), "wb");
  ASSERT_TRUE(file.IsOpen());
  const u8 header[8] = {'P', 'O', 'D', 'R', 2, 0, 0, 0};
  ASSERT_TRUE(file.WriteBytes(header, sizeof(header)));

  auto write_chunk = [&](u8 tag, const std::string& body) {
    const u32 len = static_cast<u32>(body.size());
    u8 ch[5] = {tag, static_cast<u8>(len & 0xff), static_cast<u8>((len >> 8) & 0xff),
                static_cast<u8>((len >> 16) & 0xff), static_cast<u8>((len >> 24) & 0xff)};
    ASSERT_TRUE(file.WriteBytes(ch, sizeof(ch)));
    if (!body.empty())
    {
      ASSERT_TRUE(file.WriteBytes(body.data(), body.size()));
    }
  };
  write_chunk(Rollback::PodraceReplay::kTagMeta, meta_json);
  if (!codes_ini.empty())
    write_chunk(Rollback::PodraceReplay::kTagCodes, codes_ini);
}

Orca::Net::Pads MakePads(int frame, bool four_ports = false)
{
  Orca::Net::Pads pads{};
  pads[0] = {
      static_cast<u8>(frame & 3), 0, static_cast<u8>(128 + (frame % 25)), 128, 128, 128, 0, 0};
  pads[1] = {
      0, static_cast<u8>((frame / 10) & 7), 128, static_cast<u8>(128 - (frame % 15)), 128, 128, 0,
      0};
  if (four_ports)
  {
    pads[2] = {1, 2, 3, 4, 5, 6, 7, 8};
    pads[3] = {8, 7, 6, 5, 4, 3, 2, 1};
  }
  else
  {
    pads[2] = Orca::Net::UNPLUGGED_PAD;
    pads[3] = Orca::Net::UNPLUGGED_PAD;
  }
  return pads;
}
struct Chunk
{
  u8 tag;
  std::string body;
};

std::vector<Chunk> ReadChunks(const std::string& path, u16* version = nullptr)
{
  std::string raw;
  EXPECT_TRUE(File::ReadFileToString(path, raw));
  std::vector<Chunk> chunks;
  if (raw.size() < 8)
    return chunks;
  if (version)
    *version = static_cast<u16>(static_cast<u8>(raw[4]) | (static_cast<u8>(raw[5]) << 8));
  size_t pos = 8;
  while (pos + 5 <= raw.size())
  {
    u32 len = 0;
    std::memcpy(&len, raw.data() + pos + 1, 4);
    if (len > raw.size() - pos - 5)
      break;
    chunks.push_back({static_cast<u8>(raw[pos]), raw.substr(pos + 5, len)});
    pos += 5 + len;
  }
  return chunks;
}

// The last PROGRESS chunk: (starts at a New Game, furthest level).
std::optional<std::pair<bool, s32>> LastProgress(const std::string& path)
{
  std::optional<std::pair<bool, s32>> progress;
  for (const Chunk& chunk : ReadChunks(path))
  {
    if (chunk.tag != Rollback::PodraceReplay::kTagProgress || chunk.body.size() < 5)
      continue;
    s32 furthest = 0;
    std::memcpy(&furthest, chunk.body.data() + 1, 4);
    progress = std::pair{(chunk.body[0] & 1) != 0, furthest};
  }
  return progress;
}

std::vector<u8> RandomBytes(size_t size, u32 seed)
{
  std::vector<u8> bytes(size);
  std::mt19937 rng(seed);
  size_t i = 0;
  for (; i + 4 <= size; i += 4)
  {
    const u32 v = static_cast<u32>(rng());
    std::memcpy(bytes.data() + i, &v, sizeof(v));
  }
  for (; i < size; ++i)
    bytes[i] = static_cast<u8>(rng());
  return bytes;
}

Rollback::MachineImage RandomImage(size_t state, size_t mem1, size_t mem2, size_t l1, u32 seed)
{
  return {RandomBytes(state, seed),
          RandomBytes(mem1, seed + 1),
          RandomBytes(mem2, seed + 2),
          RandomBytes(l1, seed + 3),
          RandomBytes(size_t{1} << 18, seed + 4),
          {}};
}

void ExpectSameImage(const Rollback::MachineImage& actual, const Rollback::MachineImage& expected)
{
  // Not EXPECT_EQ: it would print megabytes on failure.
  EXPECT_TRUE(actual.state == expected.state);
  EXPECT_TRUE(actual.mem1 == expected.mem1);
  EXPECT_TRUE(actual.mem2 == expected.mem2);
  EXPECT_TRUE(actual.l1_cache == expected.l1_cache);
  EXPECT_TRUE(actual.beside == expected.beside);
}
}  // namespace

TEST(PodraceReplayTest, RoundTripCompressesAndPreservesFramesAndChecksums)
{
  TempDir tmp;
  const fs::path path = tmp.path / "2026-12-07_010000.podrace";
  WriteLauncherHeader(path, R"({"started":1796481845,"solo":true})", "[Gecko]\n$Test\n");

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  constexpr int kFrames = 250;
  for (int f = 0; f < kFrames; ++f)
  {
    const u64 cs = (f % 60 == 0) ? (0x1000000000000000ull + static_cast<u64>(f)) : 0;
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), cs));
  }
  ASSERT_TRUE(writer.Close());
  ASSERT_TRUE(fs::exists(path));
  // 250 frames of binary compressed inputs should be well under raw (250 * 16 = 4000 bytes).
  EXPECT_LT(fs::file_size(path), 2048u);

  const auto loaded = Rollback::PodraceReplay::Load(path.string());
  EXPECT_FALSE(loaded.initial_state.has_value());
  ASSERT_EQ(loaded.frames.size(), static_cast<size_t>(kFrames));
  for (int f = 0; f < kFrames; ++f)
  {
    EXPECT_EQ(loaded.frames[f].pads, MakePads(f)) << "frame " << f;
    const u64 expected_cs = (f % 60 == 0) ? (0x1000000000000000ull + static_cast<u64>(f)) : 0;
    EXPECT_EQ(loaded.frames[f].checksum, expected_cs) << "frame " << f;
  }
}

TEST(PodraceReplayTest, FourPortFramesRoundTripLosslessly)
{
  TempDir tmp;
  const fs::path path = tmp.path / "four-port.podrace";

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  for (int f = 0; f < 90; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f, true), 0));
  ASSERT_TRUE(writer.Close());

  const auto loaded = Rollback::PodraceReplay::Load(path.string());
  ASSERT_EQ(loaded.frames.size(), 90u);
  for (int f = 0; f < 90; ++f)
    EXPECT_EQ(loaded.frames[f].pads, MakePads(f, true));
}

TEST(PodraceReplayTest, SplitCreatesIndependentFileWithStateAndUpdatedTimestamp)
{
  TempDir tmp;
  const fs::path first = tmp.path / "2026-12-07_010000.podrace";
  WriteLauncherHeader(first, R"({"version":"0.5.0","started":1796481845,"solo":true})",
                      "[Gecko]\n$Nocuts\n");

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(first.string()));
  for (int f = 0; f < 100; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), f == 60 ? 0xabcdu : 0));

  Rollback::MachineImage img;
  img.state = {1, 2, 3, 4, 5, 6, 7, 8};
  img.mem1.assign(4096, 0x5a);
  img.mem2 = {};
  img.l1_cache = {0xde, 0xad, 0xbe, 0xef};

  const std::string second = writer.Split(1796482000, img);
  ASSERT_FALSE(second.empty());
  EXPECT_NE(second, first.string());
  for (int f = 0; f < 80; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f + 1000), f == 20 ? 0x1234u : 0));
  ASSERT_TRUE(writer.Close());

  const auto loaded1 = Rollback::PodraceReplay::Load(first.string());
  EXPECT_FALSE(loaded1.initial_state.has_value());
  ASSERT_EQ(loaded1.frames.size(), 100u);
  EXPECT_EQ(loaded1.frames[60].checksum, 0xabcdu);

  const auto loaded2 = Rollback::PodraceReplay::Load(second);
  ASSERT_TRUE(loaded2.initial_state.has_value());
  EXPECT_EQ(loaded2.initial_state->state, img.state);
  EXPECT_EQ(loaded2.initial_state->mem1, img.mem1);
  EXPECT_EQ(loaded2.initial_state->mem2, img.mem2);
  EXPECT_EQ(loaded2.initial_state->l1_cache, img.l1_cache);
  ASSERT_EQ(loaded2.frames.size(), 80u);
  EXPECT_EQ(loaded2.frames[0].pads, MakePads(1000));
  EXPECT_EQ(loaded2.frames[20].checksum, 0x1234u);

  // Verify the updated `"started"` timestamp and preserved codes made it into the split file.
  std::string raw_second;
  ASSERT_TRUE(File::ReadFileToString(second, raw_second));
  EXPECT_NE(raw_second.find(R"("started":1796482000)"), std::string::npos);
  EXPECT_NE(raw_second.find("[Gecko]\n$Nocuts\n"), std::string::npos);
}

TEST(PodraceReplayTest, EachNewGameKeepsTheTitleOnBothSidesOfTheSplit)
{
  using namespace Rollback::PodraceReplay;
  TempDir tmp;
  Writer writer;
  std::vector<std::string> paths{(tmp.path / "boot.podrace").string()};
  ASSERT_TRUE(writer.Open(paths.front()));
  int captures = 0;
  auto capture = [&](Rollback::MachineImage* image) {
    image->state = {static_cast<u8>(++captures)};
    image->mem1.assign(64, 1);
    return true;
  };
  for (int frame = 0; frame < 2820; ++frame)
  {
    const bool title =
        frame < 941 || (frame >= 1542 && frame < 1812) || (frame >= 2433 && frame < 2812);
    const bool press = frame == 905 || frame == 1776 || frame == 2810;
    Lsw1Progress sample{title ? 124 : 123, press ? 123 : -1};
    sample.clock_us = frame * 17000;
    if (frame == 1542)
    {
      writer.Sample(frame, sample, capture);
      writer.Sample(frame + 1, sample, capture);
      writer.DiscardFrom(frame);
    }
    writer.Sample(frame, sample, capture);
    std::string next;
    ASSERT_TRUE(writer.Commit(frame, MakePads(frame), frame + 1, frame == 1550, &next));
    if (!next.empty())
      paths.push_back(next);
  }
  ASSERT_TRUE(writer.Close());
  ASSERT_EQ(paths.size(), 3u);
  EXPECT_EQ(captures, 3);
  const int starts[] = {0, 1542, 2433};
  const int presses[] = {905, 1776, 2810};
  const int ends[] = {1776, 2810, 2820};
  for (int i = 0; i < 3; ++i)
  {
    const auto loaded = Load(paths[i]);
    ASSERT_EQ(loaded.frames.size(), ends[i] - starts[i]);
    const auto progress = LastProgress(paths[i]);
    ASSERT_TRUE(progress && progress->first);
    if (i != 0)
    {
      ASSERT_TRUE(loaded.initial_state);
      EXPECT_EQ(loaded.initial_state->state, std::vector<u8>{static_cast<u8>(i + 1)});
    }
    std::vector<u32> games;
    for (const auto& room : loaded.rooms)
      if (room.kind == kRoomNewGame)
        games.push_back(room.start_frame);
    EXPECT_EQ(games, std::vector<u32>{static_cast<u32>(presses[i] - starts[i])});
    for (int f = starts[i]; f < ends[i]; ++f)
    {
      EXPECT_EQ(loaded.frames[f - starts[i]].pads, MakePads(f));
      EXPECT_EQ(loaded.frames[f - starts[i]].checksum, f + 1);
    }
    if (i < 2)
    {
      EXPECT_TRUE(std::any_of(loaded.markers.begin(), loaded.markers.end(), [&](const Marker& m) {
        return m.kind == kMarkerLevel && m.value == 124 &&
               m.frame == static_cast<u32>(starts[i + 1] - starts[i]);
      }));
    }
    if (i == 1)
    {
      EXPECT_TRUE(std::any_of(loaded.markers.begin(), loaded.markers.end(), [](const Marker& m) {
        return m.kind == kMarkerDesync && m.frame == 8;
      }));
    }
  }
}

TEST(PodraceReplayTest, LongBootSaveResetAndLoadStayTogether)
{
  using namespace Rollback::PodraceReplay;
  TempDir tmp;
  Writer writer;
  const auto path = (tmp.path / "boot.podrace").string();
  ASSERT_TRUE(writer.Open(path));
  int frame = 0;
  int captures = 0;
  auto step = [&](int level, int pending = -1, u32 card = 0) {
    Lsw1Progress p{level, pending};
    p.card = card;
    writer.Sample(frame, p, [&](Rollback::MachineImage*) {
      ++captures;
      return true;
    });
    std::string next;
    ASSERT_TRUE(writer.Commit(frame, MakePads(frame), 0, false, &next));
    EXPECT_TRUE(next.empty());
    ++frame;
  };
  step(0, 0);
  for (int i = 0; i < 5000; ++i)
    step(124);
  step(124, 123);
  step(123);
  step(-1);
  step(124);
  step(124, -1, kLsw1CardLoad);
  step(124, 123);
  step(123);
  step(124);
  step(5);
  ASSERT_TRUE(writer.Close());
  EXPECT_EQ(captures, 2);
  const auto loaded = Load(path);
  EXPECT_EQ(loaded.frames.size(), frame);
  std::vector<u8> choices;
  for (const auto& room : loaded.rooms)
    if (room.kind == kRoomNewGame || room.kind == kRoomContinue)
      choices.push_back(room.kind);
  EXPECT_EQ(choices, (std::vector<u8>{kRoomNewGame, kRoomContinue}));
}

TEST(PodraceReplayTest, LongTitleKeepsEveryFrameAndLeavesNoScratchFile)
{
  using namespace Rollback::PodraceReplay;
  TempDir tmp;
  Writer writer;
  const auto path = (tmp.path / "boot.podrace").string();
  ASSERT_TRUE(writer.Open(path));
  std::string second;
  for (int frame = 0; frame <= 10002; ++frame)
  {
    Lsw1Progress p{frame == 1 ? 123 : 124, frame == 10002 ? 123 : -1};
    p.clock_us = frame * 17000;
    writer.Sample(frame, p, [](Rollback::MachineImage* image) {
      image->state = {1};
      image->mem1.assign(64, 1);
      return true;
    });
    ASSERT_TRUE(writer.Commit(frame, MakePads(frame), frame + 1, false, &second));
  }
  ASSERT_TRUE(writer.Close());
  ASSERT_FALSE(second.empty());
  // Nothing beside the two recordings, such as what was played on the title screen.
  EXPECT_EQ(std::distance(fs::directory_iterator(tmp.path), {}), 2);
  const auto loaded = Load(second);
  ASSERT_EQ(loaded.frames.size(), 10001u);
  for (int f = 0; f <= 10000; ++f)
    EXPECT_EQ(loaded.frames[f].pads, MakePads(f + 2));
  const auto chunks = ReadChunks(second);
  ASSERT_FALSE(chunks.empty());
  EXPECT_NE(chunks[0].body.find(R"("lead_in":10000)"), std::string::npos);
  EXPECT_NE(chunks[0].body.find(R"("session_ms":34)"), std::string::npos);
  EXPECT_TRUE(std::any_of(chunks.begin(), chunks.end(), [](const Chunk& chunk) {
    u32 first = 0;
    if (chunk.tag == kTagFrames && chunk.body.size() >= sizeof(first))
      std::memcpy(&first, chunk.body.data(), sizeof(first));
    return first == 10000;
  }));
}

TEST(PodraceReplayTest, EvenShortAttemptsKeepTheReturnToTitleAndReset)
{
  using namespace Rollback::PodraceReplay;
  TempDir tmp;
  Writer writer;
  const auto path = (tmp.path / "boot.podrace").string();
  ASSERT_TRUE(writer.Open(path));
  int frame = 0;
  std::string second;
  for (const Lsw1Progress& p :
       {Lsw1Progress{124}, {124, 123}, {123}, {-1}, {124}, {124, 123}, {123}, {124}})
  {
    writer.Sample(frame, p, [](Rollback::MachineImage* image) {
      image->state = {1};
      image->mem1.assign(64, 1);
      return true;
    });
    std::string next;
    ASSERT_TRUE(writer.Commit(frame, MakePads(frame), 0, false, &next));
    if (!next.empty())
      second = next;
    ++frame;
  }
  ASSERT_TRUE(writer.Close());
  EXPECT_EQ(Load(path).frames.size(), 5u);
  ASSERT_FALSE(second.empty());
  EXPECT_EQ(Load(second).frames.size(), 4u);
}

TEST(PodraceReplayTest, CrashTruncatedTailStillLoadsCompleteChunks)
{
  TempDir tmp;
  const fs::path path = tmp.path / "crashed.podrace";

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  for (int f = 0; f < 180; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  ASSERT_TRUE(writer.Close());

  // Remove the footer and append a half-written FRAMES chunk header.
  const u64 size = fs::file_size(path);
  fs::resize_file(path, size - 13);
  {
    File::IOFile append(path.string(), "ab");
    const u8 garbage[7] = {Rollback::PodraceReplay::kTagFrames, 0xff, 0x00, 0x00, 0x00, 0x01, 0x02};
    ASSERT_TRUE(append.WriteBytes(garbage, sizeof(garbage)));
  }

  const auto loaded = Rollback::PodraceReplay::Load(path.string());
  ASSERT_EQ(loaded.frames.size(), 180u);
  EXPECT_EQ(loaded.frames[179].pads, MakePads(179));
}

TEST(PodraceReplayTest, FollowerReadsARecordingAsItGrows)
{
  using Rollback::PodraceReplay::Follower;
  TempDir tmp;
  const std::string whole = (tmp.path / "whole.podrace").string();
  WriteLauncherHeader(whole, R"({"version":"0.9"})", "");
  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(whole));
  for (int f = 0; f < 200; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), f % 60 == 0 ? 1000 + f : 0));
  writer.NoteRepair();
  ASSERT_TRUE(writer.Close());
  std::string bytes;
  ASSERT_TRUE(File::ReadFileToString(whole, bytes));
  const auto expected = Rollback::PodraceReplay::Load(whole);
  ASSERT_EQ(expected.frames.size(), 200u);

  // It comes in pieces that end anywhere, the last one with the footer.
  const std::string path = (tmp.path / "live.podrace").string();
  File::IOFile out(path, "wb", File::SharedAccess::Read);
  constexpr size_t kPiece = 7;
  ASSERT_TRUE(out.WriteBytes(bytes.data(), 8) && out.Flush());
  Follower follower;
  ASSERT_TRUE(follower.Open(path));
  std::vector<Rollback::Loopback::RecordedFrame> frames;
  std::vector<Rollback::PodraceReplay::Marker> markers;
  bool grew = false;
  for (size_t at = 8; at < bytes.size(); at += kPiece)
  {
    ASSERT_EQ(follower.Poll(&frames, &markers), Follower::State::Going);
    grew |= !frames.empty() && frames.size() < 200;
    ASSERT_TRUE(out.WriteBytes(bytes.data() + at, std::min(kPiece, bytes.size() - at)) &&
                out.Flush());
  }
  EXPECT_EQ(follower.Poll(&frames, &markers), Follower::State::Over);
  EXPECT_TRUE(grew);
  ASSERT_EQ(frames.size(), 200u);
  for (size_t f = 0; f < frames.size(); ++f)
  {
    EXPECT_EQ(frames[f].pads, expected.frames[f].pads) << f;
    EXPECT_EQ(frames[f].checksum, expected.frames[f].checksum) << f;
  }
  EXPECT_EQ(markers.size(), expected.markers.size());
}

TEST(PodraceReplayTest, FollowerRefusesSavedStatesAndGaps)
{
  using Rollback::PodraceReplay::Follower;
  TempDir tmp;
  for (const u8 tag : {Rollback::PodraceReplay::kTagState, Rollback::PodraceReplay::kTagDiscState,
                       Rollback::PodraceReplay::kTagFrames})
  {
    const std::string path = (tmp.path / fmt::format("{}.podrace", tag)).string();
    WriteLauncherHeader(path, "{}", "");
    const std::array<u8, 5 + 16> chunk{tag, 16};
    ASSERT_TRUE(File::IOFile(path, "ab").WriteBytes(chunk.data(), chunk.size()));
    Follower follower;
    ASSERT_TRUE(follower.Open(path));
    std::vector<Rollback::Loopback::RecordedFrame> frames;
    std::vector<Rollback::PodraceReplay::Marker> markers;
    EXPECT_EQ(follower.Poll(&frames, &markers), Follower::State::Broken);
    EXPECT_TRUE(frames.empty());
  }
}

TEST(PodraceReplayTest, ShortRecordingIsDeletedOnCleanClose)
{
  TempDir tmp;
  const fs::path path = tmp.path / "short.podrace";

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  for (int f = 0; f < 30; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  ASSERT_TRUE(writer.Close());
  EXPECT_FALSE(fs::exists(path));
}

TEST(PodraceReplayTest, NonPodraceExtensionWritesTextPadsForBenchmarkTools)
{
  TempDir tmp;
  const fs::path path = tmp.path / "seat0.pads";
  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  for (int f = 0; f < 5; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), f == 2 ? 0x123456789abcdef0ull : 0));
  ASSERT_TRUE(writer.Close());

  std::string text;
  ASSERT_TRUE(File::ReadFileToString(path.string(), text));
  EXPECT_NE(text.find("2 "), std::string::npos);
  EXPECT_NE(text.find("123456789abcdef0"), std::string::npos);

  const auto loaded = Rollback::PodraceReplay::Load(path.string());
  ASSERT_EQ(loaded.frames.size(), 5u);
  EXPECT_EQ(loaded.frames[2].checksum, 0x123456789abcdef0ull);
}

TEST(PodraceReplayTest, FallsBackToLegacyTextPadsFormat)
{
  TempDir tmp;
  const fs::path path = tmp.path / "run.pads";
  {
    File::IOFile file(path.string(), "wb");
    for (int f = 0; f < 5; ++f)
    {
      ASSERT_TRUE(file.WriteString(
          Rollback::Loopback::FormatRecordedFrame(f, MakePads(f), f == 3 ? 0xfeedfaceu : 0)));
    }
  }
  const auto loaded = Rollback::PodraceReplay::Load(path.string());
  EXPECT_FALSE(loaded.initial_state.has_value());
  ASSERT_EQ(loaded.frames.size(), 5u);
  EXPECT_EQ(loaded.frames[3].checksum, 0xfeedfaceu);
  EXPECT_EQ(loaded.frames[4].pads, MakePads(4));
}

TEST(PodraceReplayTest, ProgressRecordsNewGameAndFurthestLevel)
{
  TempDir tmp;
  const fs::path first = tmp.path / "2026-12-08_000000.podrace";
  WriteLauncherHeader(first, R"({"started":1796688000,"solo":true})", "");

  using Rollback::PodraceReplay::Lsw1Progress;
  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(first.string()));
  int frame = 0;
  auto play = [&](s32 level, s32 pending, int frames) {
    for (int i = 0; i < frames; ++i, ++frame)
    {
      writer.NoteProgress(Lsw1Progress{level, pending});
      ASSERT_TRUE(writer.WriteFrame(frame, MakePads(frame), 0));
    }
  };
  // The level the file starts on doesn't count until it changes (a stale level at boot).
  play(40, -1, 30);
  EXPECT_FALSE(LastProgress(first.string()).has_value());
  writer.NoteNewGame();
  play(130, -1, 30);  // The title screen and the Diner aren't levels.
  play(130, 0, 30);   // Loading into level 0.
  play(0, -1, 60);
  play(3, -1, 60);
  play(2, -1, 60);  // Going back doesn't lower the furthest level.
  ASSERT_TRUE(writer.Close());

  const auto progress = LastProgress(first.string());
  ASSERT_TRUE(progress.has_value());
  EXPECT_TRUE(progress->first);
  EXPECT_EQ(progress->second, 3);
  // PROGRESS chunks don't disturb the frames.
  const auto loaded = Rollback::PodraceReplay::Load(first.string());
  ASSERT_EQ(loaded.frames.size(), static_cast<size_t>(frame));
  EXPECT_EQ(loaded.frames[200].pads, MakePads(200));
}

// Milliseconds at `frame`, as the launcher reads them.
static s64 ClockAt(const std::vector<Rollback::PodraceReplay::Marker>& markers, u32 frame)
{
  s64 ms = -1;
  for (const auto& m : markers)
  {
    if (m.kind == Rollback::PodraceReplay::kMarkerClock && m.frame <= frame)
      ms = m.value + s64{frame - m.frame} * m.flags * 1001 / 60;
  }
  return ms;
}

TEST(PodraceReplayTest, ClockCountsTimeWithoutSteps)
{
  using namespace Rollback::PodraceReplay;
  FrameClock clock;
  std::vector<Marker> markers;
  std::vector<u64> times;
  // The console had been on for a while.
  u64 us = 7'000'000;
  Lsw1Progress progress{1, -1};
  const auto play = [&](int frames, double refreshes) {
    for (int i = 0; i < frames; ++i)
    {
      times.push_back(us);
      progress.clock_us = us;
      clock.Update(static_cast<u32>(times.size() - 1), progress, false, &markers);
      us += static_cast<u64>(refreshes * 1001000 / 60);
    }
  };
  play(600, 1);
  EXPECT_EQ(markers.size(), 1u);
  play(600, 2);
  EXPECT_LE(markers.size(), 3u);
  progress.pending = 2;
  play(1, 400.5);
  progress = {2, -1};
  play(1, 1);
  // Nothing steps for seconds, and then the first frame is right.
  EXPECT_EQ(markers.back().frame, 1201u);
  EXPECT_NEAR(markers.back().value, (us - 7'000'000 - 16683) / 1000.0, 1.0);
  for (int i = 0; i < 200; ++i)
    play(1, i % 3 == 0 ? 2 : 1);
  for (u32 frame = 0; frame < times.size(); ++frame)
    EXPECT_NEAR(ClockAt(markers, frame), (times[frame] - times[0]) / 1000.0, 18.0) << frame;
  clock.Finish(&markers);
  const u32 last = static_cast<u32>(times.size() - 1);
  EXPECT_NEAR(ClockAt(markers, last), (times[last] - times[0]) / 1000.0, 1.0);

  // A check that starts from a state further on still counts from the first frame.
  FrameClock check;
  std::vector<Marker> found;
  check.Start(times[0]);
  check.Jumped();
  progress.clock_us = times[1300];
  check.Update(1300, progress, false, &found);
  ASSERT_EQ(found.size(), 1u);
  EXPECT_NEAR(found[0].value, (times[1300] - times[0]) / 1000.0, 1.0);
}

TEST(PodraceReplayTest, SplitStartsANewGameWithFreshProgress)
{
  TempDir tmp;
  const fs::path first = tmp.path / "2026-12-08_000000.podrace";
  WriteLauncherHeader(first, R"({"started":1796688000,"solo":true})", "");
  Rollback::DiscRefs::SetBootDisc("");

  using Rollback::PodraceReplay::Lsw1Progress;
  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(first.string()));
  for (int f = 0; f < 70; ++f)
  {
    writer.NoteProgress(Lsw1Progress{f < 10 ? 1 : 8, -1});
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  }
  Rollback::MachineImage img;
  img.state = {1, 2, 3};
  img.mem1.assign(1024, 7);
  const std::string second = writer.Split(1796688100, img);
  ASSERT_FALSE(second.empty());
  for (int f = 0; f < 70; ++f)
  {
    writer.NoteProgress(Lsw1Progress{f < 10 ? 130 : 0, -1});
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  }
  ASSERT_TRUE(writer.Close());

  EXPECT_EQ(LastProgress(first.string()), (std::pair<bool, s32>{false, 8}));
  EXPECT_EQ(LastProgress(second), (std::pair<bool, s32>{true, 0}));
  // Without a boot disc, the state is stored whole in a v2 file.
  u16 version = 0;
  ReadChunks(second, &version);
  EXPECT_EQ(version, 2);
  EXPECT_EQ(Rollback::PodraceReplay::Load(second).initial_state->state, img.state);
}

TEST(PodraceReplayTest, DiscHashAdvancesByFourScalarRolls)
{
  using namespace Rollback::DiscRefs::Hash;
  std::mt19937 rng(101);
  std::vector<u8> data(8195);
  for (u8& b : data)
    b = static_cast<u8>(rng());

  u64 h = HashWindow(data.data());
  for (size_t i = 0; i + kWindow + 4 <= data.size(); i += 4)
  {
    const u8* window = data.data() + i;
    u64 scalar = h;
    for (size_t j = 0; j < 4; ++j)
      scalar = Roll(scalar, window[j], window[j + kWindow]);
    h = Roll4(h, window, window + kWindow);
    ASSERT_EQ(h, scalar) << i;
    ASSERT_EQ(h, HashWindow(window + 4)) << i;
  }
}

TEST(PodraceReplayTest, DiscIndexMatchesScalarCacheAndRestoresBoundaryCopies)
{
  using namespace Rollback::DiscRefs;
  using namespace Rollback::DiscRefs::Hash;
  TempDir tmp;
  const std::string old_user = File::GetUserPath(D_USER_IDX);
  Common::ScopeGuard restore_user([&] { File::SetUserPath(D_USER_IDX, old_user); });
  File::SetUserPath(D_USER_IDX, (tmp.path / "User").string() + DIR_SEP);
  const std::string iso = (tmp.path / "test.iso").string();
  constexpr size_t chunk = 16u << 20;
  constexpr size_t crossing = chunk - 16;
  constexpr size_t large = chunk + (256u << 10) + 3;
  std::mt19937 rng(1234);
  for (size_t size : std::array<size_t, 6>{31, 32, 63, 4096, chunk + 3, large})
  {
    SCOPED_TRACE(size);
    std::vector<u8> disc(size);
    if (size >= chunk)
    {
      for (u8& b : disc)
        b = static_cast<u8>(rng());
    }
    std::memcpy(disc.data(), "GTSE01\0\0", 8);
    if (size >= kWindow)
      std::memcpy(disc.data() + 28, "\xc2\x33\x9f\x3d", 4);
    if (size == 32 || size == 63)
    {
      // Make the header itself a selected window, even on the smallest valid disc.
      disc[8] = 127;
      disc[9] = 1;
    }
    if (size == large)
    {
      // Force a selected window across both the scan and read-cache boundaries.
      // Later copies must lose to the four earliest, even after sorting.
      for (size_t i = 0; i < kWindow; ++i)
        disc[crossing + i] = static_cast<u8>(i);
      disc[crossing] = 32;
      disc[crossing + 1] = 0;
      for (size_t i = 1; i < 8; ++i)
        std::memcpy(disc.data() + crossing + 4096 * i, disc.data() + crossing, kWindow);
    }
    {
      File::IOFile file(iso, "wb");
      ASSERT_TRUE(file.WriteBytes(disc.data(), disc.size()));
    }
    const auto index = Index::Open(iso);
    if (size < kWindow)
    {
      EXPECT_FALSE(index);
      continue;
    }
    ASSERT_TRUE(index);

    // Original byte-at-a-time scan, independent of chunk and worker boundaries.
    std::map<u64, std::vector<u32>> expected;
    u64 h = HashWindow(disc.data());
    for (size_t i = 0;; ++i)
    {
      if (i % 4 == 0 && (Mix(h) >> 56) == 0 &&
          !std::all_of(disc.begin() + i, disc.begin() + i + kWindow,
                       [&](u8 b) { return b == disc[i]; }))
      {
        auto& offsets = expected[Mix(h)];
        if (offsets.size() < 4)
          offsets.push_back(static_cast<u32>(i / 4));
      }
      if (i + kWindow == size)
        break;
      h = Roll(h, disc[i], disc[i + kWindow]);
    }
    if (size == 4096)
    {
      EXPECT_TRUE(expected.empty());
    }
    if (size == 32 || size == 63)
    {
      EXPECT_EQ(expected.size(), 1u);
    }

    const fs::path cache = fs::path(File::GetUserPath(D_CACHE_IDX)) / "PodraceDiscIndex" /
                           ("GTSE01_rev_0__" + std::to_string(size) + "_bytes.idx");
    File::IOFile file(cache.string(), "rb");
    char magic[4];
    u32 version;
    u64 disc_size, count;
    ASSERT_TRUE(file.ReadBytes(magic, 4));
    ASSERT_EQ(std::string(magic, 4), "PDIX");
    ASSERT_TRUE(file.ReadArray(&version, 1));
    ASSERT_EQ(version, 1u);
    ASSERT_TRUE(file.ReadArray(&disc_size, 1));
    ASSERT_EQ(disc_size, size);
    ASSERT_TRUE(file.ReadArray(&count, 1));
    struct Record
    {
      u64 key;
      u32 offset_div4;
    };
    u64 seen = 0;
    for (const auto& [key, offsets] : expected)
    {
      for (u32 offset : offsets)
      {
        Record record;
        ASSERT_TRUE(file.ReadArray(&record, 1));
        ASSERT_EQ(record.key, key);
        ASSERT_EQ(record.offset_div4, offset);
        ++seen;
      }
    }
    EXPECT_EQ(count, seen);
    EXPECT_EQ(file.GetSize(), 24 + seen * sizeof(Record));

    if (size == large)
    {
      ASSERT_EQ(expected.at(0xae1ee35089e288ull).size(), 4u);
      for (size_t length : std::array<size_t, 2>{kWindow, size - crossing})
      {
        const auto refs = index->Find(disc.data() + crossing, length, 3, kWindow);
        ASSERT_EQ(refs.size(), 1u);
        EXPECT_EQ(refs[0].disc_offset, crossing);
        EXPECT_EQ(refs[0].image_offset, 3u);
        EXPECT_EQ(refs[0].length, length);
        std::vector<u8> image(length + 3);
        ASSERT_TRUE(Restore(iso, refs, image.data(), image.size()));
        EXPECT_EQ(std::memcmp(image.data() + 3, disc.data() + crossing, length), 0);
      }
    }
  }
}

TEST(PodraceReplayTest, SplitStoresDiscCopiesAsReferences)
{
  TempDir tmp;
  File::SetUserPath(D_USER_IDX, (tmp.path / "User").string() + DIR_SEP);

  // A fake GameCube disc: a header the disc reader accepts, then random (incompressible) data.
  std::vector<u8> disc(4u << 20);
  std::mt19937 rng(1234);
  for (u8& b : disc)
    b = static_cast<u8>(rng());
  std::memset(disc.data(), 0, 0x440);
  std::memcpy(disc.data(), "GTSE01", 6);
  const u8 magic[4] = {0xC2, 0x33, 0x9F, 0x3D};
  std::memcpy(disc.data() + 0x1C, magic, 4);
  std::memcpy(disc.data() + 0x20, "Test disc", 9);
  const fs::path iso = tmp.path / "test.iso";
  {
    File::IOFile file(iso.string(), "wb");
    ASSERT_TRUE(file.WriteBytes(disc.data(), disc.size()));
  }
  Rollback::DiscRefs::SetBootDisc(iso.string());

  // RAM holding disc data at odd offsets (as ARAM does), between bytes that aren't from the disc.
  Rollback::MachineImage img;
  img.state.assign(1u << 20, 0);
  std::memcpy(img.state.data() + 6, disc.data() + 0x100000, 300000);
  std::memcpy(img.state.data() + 500001, disc.data() + 0x2345678 % disc.size(), 200000);
  for (size_t i = 400000; i < 401000; ++i)
    img.state[i] = static_cast<u8>(rng());
  img.mem1.assign(2u << 20, 0);
  std::memcpy(img.mem1.data() + 4096, disc.data() + 0x300004, 1000000);
  img.mem1[4096 + 5000] ^= 0xFF;  // A patched byte splits a copy in two.
  img.l1_cache.assign(256, 0x11);

  const fs::path first = tmp.path / "2026-12-08_000000.podrace";
  WriteLauncherHeader(first, R"({"started":1796688000,"solo":true})", "");
  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(first.string()));
  for (int f = 0; f < 70; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  const std::string second = writer.Split(1796688100, img);
  ASSERT_FALSE(second.empty());
  for (int f = 0; f < 70; ++f)
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  ASSERT_TRUE(writer.Close());

  u16 version = 0;
  const auto chunks = ReadChunks(second, &version);
  EXPECT_EQ(version, Rollback::PodraceReplay::kDiscStateVersion);
  size_t state_bytes = 0;
  for (const Chunk& chunk : chunks)
  {
    EXPECT_NE(chunk.tag, Rollback::PodraceReplay::kTagState);
    if (chunk.tag == Rollback::PodraceReplay::kTagDiscState)
      state_bytes = chunk.body.size();
  }
  // 1.5 MB of random disc bytes become references; only ~1 KB of random RAM remains.
  EXPECT_GT(state_bytes, 0u);
  EXPECT_LT(state_bytes, 20000u);

  const auto loaded = Rollback::PodraceReplay::Load(second);
  ASSERT_TRUE(loaded.initial_state.has_value()) << loaded.error;
  EXPECT_EQ(loaded.initial_state->state, img.state);
  EXPECT_EQ(loaded.initial_state->mem1, img.mem1);
  EXPECT_EQ(loaded.initial_state->l1_cache, img.l1_cache);
  EXPECT_EQ(loaded.frames.size(), 70u);

  // The cached index is reused, and a different disc can't restore the state.
  EXPECT_TRUE(fs::exists(tmp.path / "User" / "Cache" / "PodraceDiscIndex"));
  const fs::path other = tmp.path / "other.iso";
  disc[0x100000 + 10] ^= 1;
  {
    File::IOFile file(other.string(), "wb");
    ASSERT_TRUE(file.WriteBytes(disc.data(), disc.size()));
  }
  Rollback::DiscRefs::SetBootDisc(other.string());
  const auto mismatched = Rollback::PodraceReplay::Load(second);
  EXPECT_FALSE(mismatched.initial_state.has_value());
  EXPECT_NE(mismatched.error.find("needs the disc"), std::string::npos);
  Rollback::DiscRefs::SetBootDisc("");
  const auto missing = Rollback::PodraceReplay::Load(second);
  EXPECT_FALSE(missing.initial_state.has_value());
  EXPECT_NE(missing.error.find("needs the disc"), std::string::npos);
}

TEST(PodraceReplayTest, WritesAndLoadsTimelineMarkers)
{
  TempDir tmp;
  const fs::path path = tmp.path / "markers.podrace";
  WriteLauncherHeader(path, R"({"started":1796688000,"solo":true})", "");

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  for (int f = 0; f < 130; ++f)
  {
    Rollback::PodraceReplay::Lsw1Progress prog;
    prog.level = f < 40 ? 123 : 2;
    prog.pending = (f >= 35 && f < 40) ? 2 : -1;
    prog.paused = (f >= 70 && f < 90);
    // The load took a second longer than its frames.
    prog.clock_us = f * 16683ull + (f >= 40 ? 1'000'000 : 0);
    writer.NoteProgress(prog);
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  }
  ASSERT_TRUE(writer.Close());

  auto loaded = Rollback::PodraceReplay::Load(path.string());
  EXPECT_EQ(loaded.frames.size(), 130u);
  EXPECT_EQ(ClockAt(loaded.markers, 0), 0);
  EXPECT_NEAR(ClockAt(loaded.markers, 129), 3152, 1);
  EXPECT_EQ(
      std::erase_if(loaded.markers,
                    [](const auto& m) { return m.kind == Rollback::PodraceReplay::kMarkerClock; }),
      2u);
  ASSERT_EQ(loaded.markers.size(), 5u);
  EXPECT_EQ(loaded.markers[0].frame, 0u);
  EXPECT_EQ(loaded.markers[0].kind, Rollback::PodraceReplay::kMarkerLevel);
  EXPECT_EQ(loaded.markers[0].value, 123);
  EXPECT_EQ(loaded.markers[1].frame, 35u);
  EXPECT_EQ(loaded.markers[1].kind, Rollback::PodraceReplay::kMarkerLoad);
  EXPECT_EQ(loaded.markers[2].frame, 40u);
  EXPECT_EQ(loaded.markers[2].kind, Rollback::PodraceReplay::kMarkerLevel);
  EXPECT_EQ(loaded.markers[2].value, 2);
  EXPECT_EQ(loaded.markers[3].frame, 40u);
  EXPECT_EQ(loaded.markers[3].kind, Rollback::PodraceReplay::kMarkerLoad);
  EXPECT_EQ(loaded.markers[3].flags, 0);
  EXPECT_EQ(loaded.markers[3].value, 2);
  EXPECT_EQ(loaded.markers[4].frame, 70u);
  EXPECT_EQ(loaded.markers[4].kind, Rollback::PodraceReplay::kMarkerPause);
}

TEST(PodraceReplayTest, WritesAndLoadsRoomSplitsAndAnyPercentBounds)
{
  TempDir tmp;
  const fs::path path = tmp.path / "rooms.podrace";
  WriteLauncherHeader(path, R"({"started":1796688000,"solo":true})", "");

  Rollback::PodraceReplay::Writer writer;
  ASSERT_TRUE(writer.Open(path.string()));
  for (int f = 0; f < 300; ++f)
  {
    Rollback::PodraceReplay::Lsw1Progress prog;
    if (f < 20)
    {
      prog.level = 124;
      prog.pending = (f >= 10) ? 123 : -1;
    }
    else if (f < 40)
    {
      prog.level = 123;
      prog.pending = -1;
    }
    else if (f < 140)
    {
      prog.level = 0;  // Negotiations Room 1 -> Hangar at f=90 -> chapter end at f=130
      prog.pending = (f >= 130) ? 6 : -1;
      if (f >= 90)
        prog.door = "door_to_hangar";
    }
    else
    {
      prog.level = 44;  // Darth Maul -> Boss at f=180 -> outro at f=250
      prog.pending = -1;
      if (f >= 180)
        prog.door = "door_8";
      if (f >= 250)
      {
        prog.scene_playing = 1;
        prog.scene = 0x80500000;
        prog.scene_music = true;
      }
    }
    writer.NoteProgress(prog);
    ASSERT_TRUE(writer.WriteFrame(f, MakePads(f), 0));
  }
  ASSERT_TRUE(writer.Close());

  const auto loaded = Rollback::PodraceReplay::Load(path.string());
  EXPECT_EQ(loaded.frames.size(), 300u);
  ASSERT_GE(loaded.rooms.size(), 5u);

  EXPECT_EQ(loaded.rooms[0].kind, Rollback::PodraceReplay::kRoomNewGame);
  EXPECT_EQ(loaded.rooms[0].start_frame, 10u);

  EXPECT_EQ(loaded.rooms[1].kind, Rollback::PodraceReplay::kRoomSplit);
  EXPECT_EQ(loaded.rooms[1].start_frame, 40u);
  EXPECT_EQ(loaded.rooms[1].end_frame, 90u);
  EXPECT_EQ(loaded.rooms[1].name, "Negotiations · Room 1");

  EXPECT_EQ(loaded.rooms[2].kind, Rollback::PodraceReplay::kRoomChapterEnd);
  EXPECT_EQ(loaded.rooms[2].start_frame, 90u);
  EXPECT_EQ(loaded.rooms[2].end_frame, 130u);
  EXPECT_EQ(loaded.rooms[2].name, "Negotiations · Hangar");

  const auto& last = loaded.rooms.back();
  EXPECT_EQ(last.kind, Rollback::PodraceReplay::kRoomRunEnd);
  EXPECT_EQ(last.start_frame, 250u);
  EXPECT_TRUE((last.flags & Rollback::PodraceReplay::kRoomFlagMaulEnd) != 0);
}

TEST(PodraceReplayTest, LoadingASaveIsntANewGame)
{
  using namespace Rollback::PodraceReplay;
  Lsw1RoomTracker tracker;
  std::vector<RoomSplit> rooms;
  u32 frame = 0;
  const auto step = [&](s32 level, s32 pending, u32 card) {
    Lsw1Progress p;
    p.level = level;
    p.pending = pending;
    p.card = card;
    tracker.Update(frame++, p, &rooms);
  };
  // A game is loaded after a reset, before the game knows the slot.
  step(124, -1, 0);
  step(124, -1, 12);
  step(124, -1, 1);
  step(124, 123, 1);
  step(123, -1, 1);
  ASSERT_FALSE(rooms.empty());
  EXPECT_EQ(rooms.back().kind, kRoomContinue);
  EXPECT_EQ(rooms.back().name, "Continue");
  // Back to the title for a new one.
  step(124, -1, 1);
  step(124, 123, 1);
  EXPECT_EQ(rooms.back().kind, kRoomNewGame);
}

TEST(PodraceReplayTest, EndingsAfterDarthMaulsStillCount)
{
  // Runs play the episodes in any order.
  std::vector<Rollback::PodraceReplay::RoomSplit> rooms;
  Rollback::PodraceReplay::Lsw1RoomTracker tracker;
  u32 frame = 0;
  const auto fight = [&](s32 level, const char* door) {
    Rollback::PodraceReplay::Lsw1Progress prog;
    prog.level = level;
    tracker.Update(frame++, prog, &rooms);
    prog.door = door;
    tracker.Update(frame++, prog, &rooms);
    prog.scene = 0x80500000;
    prog.scene_playing = 1;
    prog.scene_music = true;
    tracker.Update(frame++, prog, &rooms);
    tracker.Update(frame++, prog, &rooms);
  };
  fight(49, "door_8");
  fight(114, "door_fight");
  fight(121, "door_from_room2");
  std::erase_if(rooms,
                [](const auto& r) { return r.kind != Rollback::PodraceReplay::kRoomRunEnd; });
  ASSERT_EQ(rooms.size(), 3u);
  EXPECT_EQ(rooms[0].start_frame, 2u);
  EXPECT_EQ(rooms[1].start_frame, 6u);
  EXPECT_EQ(rooms[2].start_frame, 10u);
}

TEST(PodraceReplayTest, SaveTableChangesBecomeMarkers)
{
  using namespace Rollback::PodraceReplay;
  Lsw1ProgressMarkers tracker;
  std::vector<Marker> markers;
  Lsw1Progress prog;
  prog.level = 123;
  prog.chapters[0] = kChapterUnlocked;
  // Outside a level the flag says nothing.
  prog.free_play = 1;
  tracker.Update(10, prog, &markers);
  tracker.Update(11, prog, &markers);
  prog.level = 0;
  prog.chapters[0] = kChapterUnlocked | kChapterComplete | kChapterMinikit | 10 << 8;
  tracker.Update(12, prog, &markers);
  ASSERT_EQ(markers.size(), 3u);
  EXPECT_EQ(markers[0].frame, 10u);
  EXPECT_EQ(markers[0].kind, kMarkerChapter);
  EXPECT_EQ(markers[1].value, prog.chapters[0]);
  EXPECT_EQ(markers[2].kind, kMarkerFreePlay);
  EXPECT_EQ(markers[2].value, 1);
  // The intro text is up until the level is no longer pending.
  prog.pending = 0;
  tracker.Update(13, prog, &markers);
  EXPECT_EQ(markers.size(), 3u);
  prog.pending = -1;
  tracker.Update(14, prog, &markers);
  ASSERT_EQ(markers.size(), 4u);
  EXPECT_EQ(markers[3].frame, 14u);
  EXPECT_EQ(markers[3].kind, kMarkerLoad);
  EXPECT_EQ(markers[3].flags, 0);
}

namespace
{
// A machine as a real one is: mostly memory that stays the same from one state to the next.
Rollback::MachineImage GameImage(u32 seed)
{
  return RandomImage(300000, 1 << 20, 0, 1 << 14, seed);
}

// The same machine a moment later: some memory changed, and the savestate grew in the middle.
Rollback::MachineImage Later(Rollback::MachineImage image, u32 seed, size_t grown)
{
  const auto noise = RandomBytes(9000, seed);
  std::copy(noise.begin(), noise.end(), image.mem1.begin() + (seed * 7919) % (1 << 19));
  image.state.insert(image.state.begin() + 100000, noise.begin(), noise.begin() + grown);
  image.l1_cache[seed % image.l1_cache.size()] ^= 0xff;
  return image;
}

struct CacheFixture
{
  TempDir tmp;
  std::string replay = (tmp.path / "run.podrace").string();
  // As the launcher gives them, but for being on a disk.
  Rollback::LinkReplay::ReplayPlaces places;
  std::vector<Rollback::MachineImage> images;

  CacheFixture()
  {
    EXPECT_TRUE(File::WriteStringToFile(replay, std::string(2048, 'R')));
    for (size_t i = 0; i < places.stores.size(); ++i)
    {
      places.stores[i] = (tmp.path / fmt::format("store{}", i)).string();
      EXPECT_TRUE(File::WriteStringToFile(places.stores[i], ""));
    }
    places.numbers = (tmp.path / "numbers").string();
    EXPECT_TRUE(File::WriteStringToFile(
        places.numbers, std::string(Rollback::SharedNumbers::kBytes, '\0')));
    images.push_back(GameImage(1));
    for (u32 i = 1; i < 8; ++i)
      images.push_back(Later(images.back(), i, i % 3 == 0 ? 0 : i * 5));
  }
  // The states at frames 0, 240, 480 and so on.
  void Store(Rollback::LinkReplay::ReplayCache& cache, size_t first, size_t end) const
  {
    for (size_t i = first; i < end; ++i)
    {
      cache.StoreAsync(static_cast<int>(i) * 240, images[i]);
      // Queued work must not pile up, or states are dropped.
      ASSERT_NE(cache.Load(static_cast<int>(i) * 240), nullptr);
    }
  }
  void ExpectAll(Rollback::LinkReplay::ReplayCache& cache, size_t count) const
  {
    // In an order that needs changes both ways, near and far.
    for (const size_t i : {count - 1, size_t{0}, count / 2, count - 1, size_t{1}, size_t{0}})
    {
      SCOPED_TRACE(i);
      const auto* image = cache.Load(static_cast<int>(i) * 240);
      ASSERT_NE(image, nullptr);
      ExpectSameImage(*image, images[i]);
    }
  }
  fs::path File() const { return places.stores[0]; }
};
using Rollback::LinkReplay::ReplayCache;
}  // namespace

TEST(PodraceReplayTest, OnlyWhatWasSearchedCountsAsSeen)
{
  using Parts = std::vector<std::pair<int, int>>;
  const CacheFixture f;
  ReplayCache cache;
  cache.Init(f.replay, f.places, 1);
  const auto seen = [&](u32 from, int to) {
    cache.StoreMarker({from, Rollback::PodraceReplay::kMarkerSeen, 0, to});
  };
  // States of a viewing, which looks for nothing.
  f.Store(cache, 0, 8);
  EXPECT_EQ(cache.Unseen(2000), (Parts{{0, 2000}}));
  seen(0, 240);
  seen(240, 480);
  seen(960, 1200);
  // Markers are stored in the background.
  const auto stored = [&](size_t count) {
    const auto limit = std::chrono::steady_clock::now() + std::chrono::seconds(10);
    while (cache.Markers().size() < count && std::chrono::steady_clock::now() < limit)
      std::this_thread::sleep_for(std::chrono::milliseconds(1));
    return cache.Markers().size() == count;
  };
  ASSERT_TRUE(stored(3));
  f.ExpectAll(cache, 8);
  EXPECT_EQ(cache.Unseen(2000), (Parts{{480, 960}, {1200, 2000}}));
  // Without a state there, it starts from the one before.
  seen(480, 500);
  ASSERT_TRUE(stored(4));
  f.Store(cache, 0, 8);
  f.ExpectAll(cache, 8);
  EXPECT_EQ(cache.Unseen(2000), (Parts{{480, 960}, {1200, 2000}}));
}

TEST(PodraceReplayTest, ReplayStatesShareWhatIsTheSameAndSurviveReopening)
{
  const CacheFixture f;
  {
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    ASSERT_TRUE(cache.Shares());
    f.Store(cache, 0, 8);
    f.ExpectAll(cache, 8);
    cache.StoreMarker({600, Rollback::PodraceReplay::kMarkerLevel, 0, 2});
    cache.StoreMarker({600, Rollback::PodraceReplay::kMarkerLevel, 0, 2});
    cache.MarkComplete(1700);
    EXPECT_EQ(cache.Nearest(239), std::optional<int>(0));
    EXPECT_EQ(cache.Nearest(240), std::optional<int>(240));
    EXPECT_EQ(cache.Nearest(5000), std::optional<int>(1680));
  }
  // The data is random, so without sharing each of the eight would take 1.3 MB.
  EXPECT_LT(fs::file_size(f.File()), 2u << 20);

  ReplayCache reopened;
  reopened.Init(f.replay, f.places, 1);
  EXPECT_EQ(reopened.Count(), 8u);
  EXPECT_EQ(reopened.Markers().size(), 1u);
  EXPECT_EQ(reopened.CompleteTo(), std::optional<int>(1700));
  f.ExpectAll(reopened, 8);
}

// More blocks than are kept unpacked, so they take each other's places within a state and between
// two of them.
TEST(PodraceReplayTest, LargeReplayStatesStayRightWhenJumpingBetweenThem)
{
  const CacheFixture f;
  const std::array images{RandomImage(300000, 48 << 20, 0, 1 << 14, 1),
                          RandomImage(200000, 48 << 20, 0, 1 << 14, 2)};
  ReplayCache cache;
  cache.Init(f.replay, f.places, 1);
  for (const int i : {0, 1, 0, 0, 1, 0})
  {
    SCOPED_TRACE(i);
    if (!cache.Has(i * 240))
      cache.StoreAsync(i * 240, images[i]);
    const auto* image = cache.Load(i * 240);
    ASSERT_NE(image, nullptr);
    ExpectSameImage(*image, images[i]);
  }
}

namespace
{
// What a SeekTracker gives for `now` after `before`.
Rollback::SeekChange Change(const Rollback::MachineImage& before, const Rollback::MachineImage& now)
{
  Rollback::SeekChange change;
  change.whole = false;
  change.image.state = now.state;
  change.image.l1_cache = now.l1_cache;
  for (const u32 section : {1u, 2u, 4u})
  {
    const auto& was = *Rollback::SeekSections(before)[section];
    const auto& is = *Rollback::SeekSections(now)[section];
    for (u32 page = 0; page < is.size() / Rollback::SEEK_PAGE; ++page)
    {
      const auto at = is.begin() + page * Rollback::SEEK_PAGE;
      if (std::equal(at, at + Rollback::SEEK_PAGE, was.begin() + page * Rollback::SEEK_PAGE))
        continue;
      change.pages.push_back({section, page});
      change.bytes.insert(change.bytes.end(), at, at + Rollback::SEEK_PAGE);
    }
  }
  return change;
}

Rollback::SeekChange Whole(const Rollback::MachineImage& image)
{
  Rollback::SeekChange change;
  change.image = image;
  return change;
}
}  // namespace

TEST(PodraceReplayTest, StatesStoredAsChangesAreTheSameAsWholeOnes)
{
  CacheFixture f;
  for (size_t i = 1; i < f.images.size(); ++i)
  {
    // Memory beside the savestate changes too, and changes back.
    f.images[i].beside = f.images[i - 1].beside;
    f.images[i].beside[(i % 3) * 5000] ^= 0xff;
  }
  {
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    cache.Store(0, Whole(f.images[0]));
    // More at once than the queue holds: none may be dropped.
    for (int i = 1; i < 8; ++i)
    {
      const auto change = Change(f.images[i - 1], f.images[i]);
      EXPECT_LT(change.pages.size(), 8u);
      cache.Store(i * 240, change);
    }
    f.ExpectAll(cache, 8);
  }
  ReplayCache reopened;
  reopened.Init(f.replay, f.places, 1);
  f.ExpectAll(reopened, 8);

  // There is nothing for a change to build on, so it isn't stored until a whole one was.
  reopened.Store(9000, Change(f.images[6], f.images[7]));
  EXPECT_EQ(reopened.Load(9000), nullptr);
  reopened.Store(9240, Whole(f.images[6]));
  reopened.Store(9480, Change(f.images[6], f.images[7]));
  const auto* image = reopened.Load(9480);
  ASSERT_NE(image, nullptr);
  ExpectSameImage(*image, f.images[7]);

  // A page outside of the memory is refused, and so is all that builds on it.
  auto wrong = Change(f.images[6], f.images[7]);
  wrong.pages[0].index = 1u << 20;
  reopened.Store(9720, wrong);
  reopened.Store(9960, Change(f.images[6], f.images[7]));
  EXPECT_EQ(reopened.Load(9720), nullptr);
  EXPECT_EQ(reopened.Load(9960), nullptr);
}

TEST(PodraceReplayTest, OnlyWhatIsNotTheGamesIsLeftOutOfItsHash)
{
  auto image = GameImage(1);
  image.host_only = {{200, 10}, {1000, 50}};
  const u64 hash = Rollback::GameHash(image);
  const auto changed = [&](std::vector<u8> Rollback::MachineImage::* section, size_t at) {
    auto other = image;
    (other.*section)[at] ^= 1;
    return Rollback::GameHash(other) != hash;
  };
  using Image = Rollback::MachineImage;
  for (const size_t at : {200, 209, 1000, 1049})
    EXPECT_FALSE(changed(&Image::state, at)) << at;
  for (const size_t at : {0, 199, 210, 999, 1050, 299999})
    EXPECT_TRUE(changed(&Image::state, at)) << at;
  EXPECT_TRUE(changed(&Image::beside, 200));
  EXPECT_TRUE(changed(&Image::mem1, 0));
  EXPECT_TRUE(changed(&Image::mem1, 1000));
  EXPECT_TRUE(changed(&Image::l1_cache, 1000));
  // Such a part may have another size.
  auto grown = image;
  grown.state.insert(grown.state.begin() + 1010, 7, 0);
  grown.host_only[1].size += 7;
  EXPECT_EQ(Rollback::GameHash(grown), hash);
}

TEST(PodraceReplayTest, HelpersStoreTheirPartsForEverybody)
{
  using Rollback::PodraceReplay::kMarkerSeen;
  using Rollback::PodraceReplay::kMarkerStretch;
  const CacheFixture f;
  const auto init = [&](ReplayCache& cache, ReplayCache::Role role, int helper = 0) {
    cache.Init(f.replay, f.places, 1, role, ReplayCache::kSharedBudget, helper);
  };
  {
    ReplayCache first, second, third, viewer;
    init(first, ReplayCache::Role::Write);
    f.Store(first, 0, 2);
    // Nothing is shared out yet.
    EXPECT_FALSE(first.Claim(0));
    first.ForgetClaims(true);
    EXPECT_FALSE(first.HasHelper());
    init(second, ReplayCache::Role::Help, 1);
    init(third, ReplayCache::Role::Help, 2);
    init(viewer, ReplayCache::Role::Follow);
    ASSERT_TRUE(second.Shares());
    ASSERT_TRUE(third.Shares());
    EXPECT_TRUE(first.HasHelper());
    EXPECT_TRUE(first.Claim(0));
    EXPECT_TRUE(second.Claim(480));
    EXPECT_FALSE(third.Claim(480));
    EXPECT_FALSE(first.Claim(480));

    // They start from the first one's states.
    f.ExpectAll(second, 2);
    f.Store(second, 2, 4);
    f.Store(third, 4, 8);
    second.StoreMarker({480, kMarkerSeen, 0, 960});
    second.StoreMarker({480, kMarkerStretch, 1, 960});
    f.ExpectAll(second, 4);
    second.Close();
    EXPECT_TRUE(viewer.Poll());
    EXPECT_TRUE(first.Poll());
    f.ExpectAll(viewer, 8);
    f.ExpectAll(first, 8);
    EXPECT_EQ(first.Markers().size(), 2u);
    third.Close();
    EXPECT_FALSE(first.HasHelper());

    // Were one of them wrong, none would count, for whoever looks now or later.
    first.Distrust();
    EXPECT_EQ(first.Count(), 1u);
    EXPECT_TRUE(first.Markers().empty());
    EXPECT_TRUE(viewer.Poll());
    f.Store(first, 1, 3);
    viewer.Poll();
    EXPECT_EQ(viewer.Count(), 3u);
    first.ForgetClaims(false);
    EXPECT_FALSE(second.Claim(720));
  }
  ReplayCache viewer;
  init(viewer, ReplayCache::Role::Follow);
  EXPECT_EQ(viewer.Count(), 3u);
  ReplayCache helper;
  init(helper, ReplayCache::Role::Help, 2);
  EXPECT_EQ(helper.Count(), 3u);
  EXPECT_TRUE(helper.Markers().empty());
}

TEST(PodraceReplayTest, ReplayStatesAppearInAnotherProcessAsTheyAreStored)
{
  const CacheFixture f;
  ReplayCache viewer;
  viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
  EXPECT_FALSE(viewer.Shares());
  EXPECT_FALSE(viewer.Poll());
  EXPECT_EQ(viewer.Nearest(5000), std::nullopt);

  ReplayCache ahead;
  ahead.Init(f.replay, f.places, 1);
  ASSERT_TRUE(ahead.Shares());
  f.Store(ahead, 0, 4);
  EXPECT_TRUE(viewer.Poll());
  EXPECT_EQ(viewer.Count(), 4u);
  f.ExpectAll(viewer, 4);

  f.Store(ahead, 4, 7);
  EXPECT_TRUE(viewer.Poll());
  f.ExpectAll(viewer, 7);
  // Its own states stay with it.
  viewer.StoreAsync(7 * 240, f.images[7]);
  f.ExpectAll(viewer, 8);
  EXPECT_FALSE(ahead.Has(7 * 240));

  // 240 frames apart, so together they cover everything up to 240 past the last one.
  const auto covered = viewer.Covered(240);
  ASSERT_EQ(covered.size(), 1u);
  EXPECT_EQ(covered[0].first, 0);

  // Only one process writes a file. Another keeps its states in memory.
  ReplayCache second;
  second.Init(f.replay, f.places, 1);
  EXPECT_FALSE(second.Shares());
  f.ExpectAll(second, 7);
}

TEST(PodraceReplayTest, StatesStoredWhileRecordingAreUsedForTheReplay)
{
  const std::string meta = R"({"started":1796688000,"solo":true})";
  for (const u64 build : {1, 2})
  {
    CacheFixture f;
    WriteLauncherHeader(f.replay, meta, "");
    Rollback::PodraceReplay::Writer writer;
    ASSERT_TRUE(writer.Open(f.replay));
    EXPECT_EQ(writer.CurrentMeta(), meta);
    ReplayCache run;
    run.InitRecording(writer.CurrentMeta(), f.places.stores[Rollback::LinkReplay::ReplayPlaces::kStart], 1);
    ASSERT_TRUE(run.Shares());
    f.Store(run, 1, 4);
    run.Close();
    for (int frame = 0; frame < 300; ++frame)
      ASSERT_TRUE(writer.WriteFrame(frame, MakePads(frame), 0));
    ASSERT_TRUE(writer.Close());

    ReplayCache cache;
    cache.Init(f.replay, f.places, build);
    ASSERT_TRUE(cache.Shares());
    ASSERT_EQ(cache.Starts().size(), build == 1 ? 3u : 0u);
    if (build == 1)
      EXPECT_EQ(cache.Starts()[1], (std::pair{480, Rollback::GameHash(f.images[2])}));
    // Not in another build of the game.
    EXPECT_EQ(cache.Count(), build == 1 ? 3u : 0u);
    EXPECT_EQ(cache.CompleteTo(), std::nullopt);
    f.Store(cache, 4, 6);
    const Rollback::PodraceReplay::RoomSplit room{40, 90, 0, 1, 1, "Negotiations · Room 1"};
    cache.StoreRoom(room);
    cache.Close();

    ReplayCache again;
    again.Init(f.replay, f.places, build);
    EXPECT_EQ(again.Count(), build == 1 ? 5u : 2u);
    ASSERT_EQ(again.Rooms().size(), 1u);
    EXPECT_EQ(again.Rooms()[0].name, room.name);
    EXPECT_EQ(again.Rooms()[0].end_frame, room.end_frame);
    if (build == 1)
      ExpectSameImage(*again.Load(480), f.images[2]);
    EXPECT_EQ(again.Nearest(900), build == 1 ? std::optional<int>(720) : std::nullopt);
    EXPECT_EQ(again.NearestPrepared(900), std::nullopt);
    if (build == 1)
    {
      // Preparing stores one at the same frame that leaves memory out. Who needs all of the memory
      // gets the other.
      auto image = f.images[2];
      image.left_out = {{4096, 100}};
      std::fill_n(image.mem1.begin() + 4096, 100, u8{0});
      again.Store(480, Whole(image));
      const auto* const whole = again.Load(480);
      ASSERT_NE(whole, nullptr);
      ExpectSameImage(*whole, f.images[2]);
      EXPECT_FALSE(again.LeavesOut(480));
      EXPECT_EQ(again.NearestWhole(500), std::optional<int>(480));
    }
    again.MarkComplete(1300);
    again.Close();

    // Those of the recording itself stay for as long as it is watched.
    ReplayCache viewer;
    viewer.Init(f.replay, f.places, build, ReplayCache::Role::Follow);
    EXPECT_EQ(viewer.Count(), build == 1 ? 5u : 2u);
    EXPECT_EQ(viewer.Starts().size(), build == 1 ? 3u : 0u);
  }
}

TEST(PodraceReplayTest, ReplayStatesForAnotherBuildOrReplayAreIgnored)
{
  const CacheFixture f;
  {
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    f.Store(cache, 0, 2);
  }
  ReplayCache viewer;
  viewer.Init(f.replay, f.places, 2, ReplayCache::Role::Follow);
  viewer.Poll();
  EXPECT_EQ(viewer.Count(), 0u);
  // The one that prepares starts over, and the viewer notices.
  ReplayCache ahead;
  ahead.Init(f.replay, f.places, 2);
  EXPECT_EQ(ahead.Count(), 0u);
  f.Store(ahead, 0, 3);
  EXPECT_TRUE(viewer.Poll());
  f.ExpectAll(viewer, 3);
}

TEST(PodraceReplayTest, ReplayStatesCutShortAreStoredAgain)
{
  const CacheFixture f;
  {
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    f.Store(cache, 0, 4);
  }
  // As if the process was killed while it wrote.
  fs::resize_file(f.File(), fs::file_size(f.File()) - 5);
  ReplayCache cache;
  cache.Init(f.replay, f.places, 1);
  EXPECT_EQ(cache.Count(), 3u);
  f.ExpectAll(cache, 3);
  f.Store(cache, 3, 8);
  f.ExpectAll(cache, 8);
}

TEST(PodraceReplayTest, DamagedReplayStatesAreNeverRestored)
{
  for (const int part : {0, 1, 2, 3})
  {
    SCOPED_TRACE(part);
    const CacheFixture f;
    {
      ReplayCache cache;
      cache.Init(f.replay, f.places, 1);
      f.Store(cache, 0, 8);
      cache.MarkComplete(1700);
    }
    const u64 size = fs::file_size(f.File());
    {
      File::IOFile file(f.File().string(), "r+b");
      const u64 at = std::array<u64, 4>{20, 5000, size / 2, size - 3000}[part];
      ASSERT_TRUE(file.Seek(static_cast<s64>(at), File::SeekOrigin::Begin));
      ASSERT_TRUE(file.WriteString(std::string(64, 'x')));
    }
    {
      ReplayCache cache;
      cache.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
      size_t good = 0;
      for (size_t i = 0; i < 8; ++i)
      {
        const auto* image = cache.Load(static_cast<int>(i) * 240);
        if (!image)
        {
          // It is gone, so the search for a state goes on before it.
          EXPECT_FALSE(cache.Has(static_cast<int>(i) * 240));
          continue;
        }
        ++good;
        ExpectSameImage(*image, f.images[i]);
      }
      EXPECT_LT(good, 8u);
    }
  }
}

// Whoever goes on with a file that was being written has to know what is in it.
TEST(PodraceReplayTest, DamagedReplayStatesAreNotAddedTo)
{
  // The end of the last memory that was packed, and of the last list of what a state has.
  for (const char type : {3, 4})
  {
    SCOPED_TRACE(int{type});
    const CacheFixture f;
    {
      ReplayCache cache;
      cache.Init(f.replay, f.places, 1);
      f.Store(cache, 0, 4);
    }
    ReplayCache viewer;
    viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
    EXPECT_EQ(viewer.Count(), 4u);
    const std::string path = f.File().string();
    std::string data;
    ASSERT_TRUE(File::ReadFileToString(path, data));
    size_t end = 0;
    u32 length = 0;
    for (size_t at = 40; at < data.size(); at += 5 + length)
    {
      std::memcpy(&length, data.data() + at + 1, sizeof(length));
      if (data[at] == type)
        end = at + 5 + length;
    }
    {
      File::IOFile file(path, "r+b");
      ASSERT_TRUE(file.Seek(static_cast<s64>(end) - 6, File::SeekOrigin::Begin));
      ASSERT_TRUE(file.WriteString("damage"));
    }
    // It read the lists when it opened the file.
    EXPECT_EQ(viewer.Load(720) == nullptr, type == 3);
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    ASSERT_TRUE(cache.Shares());
    EXPECT_EQ(cache.Count(), 0u);
    // By the time that the viewer looks, the file is longer than it was.
    f.Store(cache, 0, 8);
    EXPECT_TRUE(viewer.Poll());
    EXPECT_TRUE(viewer.Poll());
    f.ExpectAll(viewer, 8);
    EXPECT_FALSE(cache.WasDistrusted());
    // That one isn't damaged.
    cache.Close();
    viewer.Close();
    EXPECT_TRUE(File::Exists(path));
  }
}

TEST(PodraceReplayTest, PreparingOnlyGoesOnFromStatesThatLeaveNothingOut)
{
  const CacheFixture f;
  auto image = f.images[1];
  image.left_out = {{4096, 100}, {8192, 5000}};
  {
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    cache.Store(0, Whole(f.images[0]));
    cache.Store(240, Whole(image));
    cache.Store(480, Whole(f.images[2]));
    cache.Store(720, Whole(image));
    cache.StoreCheck(300, 0x123456789abcdef0);
  }
  ReplayCache cache;
  cache.Init(f.replay, f.places, 1);
  EXPECT_EQ(cache.Check(300), std::optional<u64>(0x123456789abcdef0));
  EXPECT_EQ(cache.Check(301), std::nullopt);
  EXPECT_FALSE(cache.LeavesOut(0));
  EXPECT_TRUE(cache.LeavesOut(240));
  EXPECT_FALSE(cache.LeavesOut(480));
  EXPECT_EQ(cache.Nearest(1000), std::optional<int>(720));
  EXPECT_EQ(cache.NearestWhole(1000), std::optional<int>(480));
  EXPECT_EQ(cache.NearestWhole(479), std::optional<int>(0));
}

namespace
{
// A disc that the disc reader accepts, with random data.
std::vector<u8> TestDisc(u32 seed)
{
  std::vector<u8> disc = RandomBytes(13 << 20, seed);
  std::memset(disc.data(), 0, 0x440);
  std::memcpy(disc.data(), "GTSE01", 6);
  std::memcpy(disc.data() + 0x1C, "\xc2\x33\x9f\x3d", 4);
  return disc;
}
}  // namespace

TEST(PodraceReplayTest, ReplayStatesLeaveToTheDiscWhatIsOnIt)
{
  CacheFixture f;
  const std::string old_user = File::GetUserPath(D_USER_IDX);
  Common::ScopeGuard restore_user([&] { File::SetUserPath(D_USER_IDX, old_user); });
  File::SetUserPath(D_USER_IDX, (f.tmp.path / "User").string() + DIR_SEP);
  const std::string iso = (f.tmp.path / "test.iso").string();
  const auto insert = [&](u32 seed) {
    const auto disc = TestDisc(seed);
    File::IOFile file(iso, "wb");
    ASSERT_TRUE(file.WriteBytes(disc.data(), disc.size()));
    Rollback::DiscRefs::SetBootDisc(iso);
  };
  Common::ScopeGuard no_disc([] { Rollback::DiscRefs::SetBootDisc(""); });
  insert(5);
  const auto disc = TestDisc(5);
  for (size_t i = 0; i < f.images.size(); ++i)
  {
    // Over the edges of pages, with a change in the middle, and elsewhere in every state.
    auto& mem1 = f.images[i].mem1;
    std::copy_n(disc.begin() + 0x10001 + i * 0x80000, 400000, mem1.begin() + 5000);
    mem1[200000 + i] ^= 0xff;
    std::fill_n(mem1.begin() + 600000, 100000, u8{0});
    std::copy_n(disc.begin() + 0x3000, 200000, f.images[i].state.begin() + 1000);
    // More in a row than is read at once.
    f.images[i].beside.assign(disc.begin() + (4 << 20), disc.end());
    // Too little to go that far for.
    std::copy_n(disc.begin() + 0x280000, 60000, mem1.begin() + 800000);
  }
  {
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    f.Store(cache, 0, 8);
    f.ExpectAll(cache, 8);
  }
  // 12 MB of it is on the disc.
  EXPECT_LT(fs::file_size(f.File()), 1600u << 10);
  {
    // Going on with it.
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    EXPECT_EQ(cache.Count(), 8u);
    const u64 before = fs::file_size(f.File());
    cache.StoreAsync(5000, f.images[3]);
    ASSERT_NE(cache.Load(5000), nullptr);
    EXPECT_LT(fs::file_size(f.File()), before + 20000);
    f.ExpectAll(cache, 8);
  }
  {
    // So that isn't read from there.
    File::IOFile file(iso, "r+b");
    ASSERT_TRUE(file.Seek(0x280000, File::SeekOrigin::Begin));
    ASSERT_TRUE(file.WriteString(std::string(60000, 'x')));
    ASSERT_TRUE(file.Close());
    ReplayCache viewer;
    viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
    f.ExpectAll(viewer, 8);
  }
  // Another disc that looks like the same gives no wrong memory.
  insert(6);
  ReplayCache viewer;
  viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
  EXPECT_EQ(viewer.Count(), 9u);
  EXPECT_EQ(viewer.Load(240), nullptr);
}

TEST(PodraceReplayTest, ReplayStateSizesThatWrapAroundAreRefused)
{
  // 16 KB of a block that `count` pieces of 16 KB each are said to be in, then a marker.
  const auto crafted = [](u32 count) {
    std::string out;
    const auto put = [&](u64 v, int bytes) {
      for (int i = 0; i < bytes; ++i)
        out.push_back(static_cast<char>(v >> (i * 8)));
    };
    std::vector<u8> table(size_t{count} * 12);
    for (u32 i = 0; i < count; ++i)
      table[i * 2 + 1] = 16384 >> 8;
    std::vector<u8> packed(ZSTD_compressBound(table.size()));
    packed.resize(ZSTD_compress(packed.data(), packed.size(), table.data(), table.size(), 1));
    put(3, 1);
    put(33 + packed.size() + 1, 4);
    put(1, 1);
    put(count, 4);
    put(16384, 4);
    put(0, 4);
    put(packed.size(), 4);
    put(XXH3_64bits(packed.data(), packed.size()), 8);
    put(XXH3_64bits("z", 1), 8);
    out.append(packed.begin(), packed.end());
    out.push_back('z');
    put(2, 1);
    put(12, 4);
    put(0, 8);
    put(0, 4);
    return out;
  };
  // One piece fits. More don't, not even as many as would add up to the same in 32 bits.
  for (const u32 count : {1u, 2u, (1u << 18) + 1})
  {
    SCOPED_TRACE(count);
    const CacheFixture f;
    {
      ReplayCache cache;
      cache.Init(f.replay, f.places, 1);
      f.Store(cache, 0, 4);
    }
    {
      File::IOFile file(f.File().string(), "ab");
      ASSERT_TRUE(file.WriteString(crafted(count)));
    }
    ReplayCache viewer;
    viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
    EXPECT_EQ(viewer.Markers().size(), count == 1 ? 1u : 0u);
    f.ExpectAll(viewer, 4);
    // The one that writes goes on from the last good record.
    ReplayCache cache;
    cache.Init(f.replay, f.places, 1);
    EXPECT_EQ(cache.Count(), 4u);
    f.Store(cache, 4, 8);
    f.ExpectAll(cache, 8);
  }
}

TEST(PodraceReplayTest, WrongReplayStatesAreNotTrustedAgain)
{
  const CacheFixture f;
  {
    ReplayCache ahead;
    ahead.Init(f.replay, f.places, 1);
    f.Store(ahead, 0, 4);
    ReplayCache viewer;
    viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
    EXPECT_EQ(viewer.Count(), 4u);
    EXPECT_FALSE(viewer.WasDistrusted());
    viewer.Distrust();
    EXPECT_TRUE(viewer.WasDistrusted());
    EXPECT_EQ(viewer.Count(), 1u);
    // What the other process stores after that isn't read either. Its own states still work.
    f.Store(ahead, 4, 6);
    ahead.MarkComplete(1700);
    EXPECT_FALSE(viewer.Poll());
    EXPECT_EQ(viewer.Count(), 1u);
    f.Store(viewer, 1, 3);
    f.ExpectAll(viewer, 3);
  }

  // The next viewing waits until the one playing ahead has dropped them.
  ReplayCache viewer;
  viewer.Init(f.replay, f.places, 1, ReplayCache::Role::Follow);
  EXPECT_FALSE(viewer.Poll());
  EXPECT_EQ(viewer.Count(), 0u);
  {
    ReplayCache ahead;
    ahead.Init(f.replay, f.places, 1);
    ASSERT_TRUE(ahead.Shares());
    EXPECT_EQ(ahead.Count(), 0u);
    EXPECT_EQ(ahead.CompleteTo(), std::nullopt);
    EXPECT_TRUE(ahead.WasDistrusted());
    f.Store(ahead, 0, 5);
    EXPECT_TRUE(viewer.Poll());
    f.ExpectAll(viewer, 5);

    // The one that writes can find out too, and whoever reads along hears of it.
    ahead.Distrust();
    f.Store(ahead, 1, 3);
    EXPECT_TRUE(viewer.Poll());
    f.ExpectAll(viewer, 3);
    EXPECT_EQ(viewer.Count(), 3u);
  }
  ReplayCache reopened;
  reopened.Init(f.replay, f.places, 1);
  EXPECT_EQ(reopened.Count(), 3u);
  EXPECT_TRUE(reopened.WasDistrusted());
  f.ExpectAll(reopened, 3);
}

TEST(PodraceReplayTest, ReplayStatesInMemoryKeepToTheirBudget)
{
  const CacheFixture f;
  ReplayCache cache;
  cache.Init(f.replay, f.places, 1, ReplayCache::Role::Write, 2 << 20);
  f.Store(cache, 0, 8);
  f.ExpectAll(cache, 8);
  // Nothing in common with the others, so it doesn't fit.
  cache.StoreAsync(9000, GameImage(1000));
  EXPECT_EQ(cache.Load(9000), nullptr);
  f.ExpectAll(cache, 8);

  cache.Distrust();
  EXPECT_EQ(cache.Count(), 1u);
  EXPECT_EQ(cache.Nearest(9000), std::optional<int>(0));
}

TEST(PodraceReplayTest, RecordedStatesAreSpreadByWhatItTakesToPlayToThem)
{
  using Rollback::LinkReplay::RecordedStates::Choose;
  // Each with what it takes from the one before. The second half is ten times as slow.
  std::vector<std::pair<int, u32>> states;
  for (int i = 0; i < 40; ++i)
    states.emplace_back(i * 60, i == 0 ? 0 : i < 20 ? 10 : 100);
  const auto chosen = Choose(states, 10);
  ASSERT_FALSE(chosen.empty());
  EXPECT_LE(chosen.size(), 10u);
  EXPECT_EQ(chosen[0], 0);
  EXPECT_TRUE(std::ranges::is_sorted(chosen));
  // Most are where it is slow, and nothing takes more than a little over its share of it all.
  EXPECT_GE(std::ranges::count_if(chosen, [](int frame) { return frame >= 20 * 60; }), 7);
  u32 longest = 0;
  u32 since = 0;
  for (const auto& [frame, cost] : states)
  {
    since += cost;
    longest = std::max(longest, since);
    if (std::ranges::find(chosen, frame) != chosen.end())
      since = 0;
  }
  EXPECT_LE(longest, 300u);
  EXPECT_EQ(Choose(states, 100).size(), 40u);
  EXPECT_EQ(Choose({}, 10), std::vector<int>{});
}

TEST(PodraceReplayTest, ARecordingsOwnStatesComeBackTheSame)
{
  using namespace Rollback::LinkReplay;
  CacheFixture f;
  ReplayCache cache;
  cache.Init(f.replay, f.places, 1);
  // All but the first one leave something out, as only those are for a recording.
  for (size_t i = 0; i < f.images.size(); ++i)
  {
    auto& image = f.images[i];
    image.host_only = {{static_cast<u32>(100 + i), 20}};
    if (i != 0)
    {
      image.left_out = {{4096, 100}};
      std::fill_n(image.mem1.begin() + 4096, 100, u8{0});
    }
    auto whole = Whole(image);
    whole.cost = 5;
    cache.Store(static_cast<int>(i) * 1800, std::move(whole));
  }
  const int last = static_cast<int>(f.images.size()) * 1800;
  cache.StoreMarker({600, Rollback::PodraceReplay::kMarkerLevel, 0, 2});
  cache.StoreMarker({600, Rollback::PodraceReplay::kMarkerSeen, 0, 700});
  cache.StoreCheck(660, 0x123456789abcdef0);
  cache.Flush();
  const auto packed = RecordedStates::Pack(cache, 1, last, false);
  ASSERT_FALSE(packed.empty());
  EXPECT_EQ(RecordedStates::FirstHash(packed, 1),
            std::optional<u64>(Rollback::GameHash(f.images[0])));
  EXPECT_EQ(RecordedStates::FirstHash(packed, 2), std::nullopt);

  const auto expect_all = [&](StateStore& store) {
    ASSERT_EQ(store.Frames().size(), f.images.size());
    StateStore::Loaded loaded;
    for (size_t i = 0; i < f.images.size(); ++i)
    {
      SCOPED_TRACE(i);
      const auto* image = store.Load(static_cast<int>(i) * 1800, &loaded);
      ASSERT_NE(image, nullptr);
      EXPECT_EQ(Rollback::GameHash(*image), Rollback::GameHash(f.images[i]));
      EXPECT_EQ(image->mem1, f.images[i].mem1);
      EXPECT_EQ(image->state, f.images[i].state);
      EXPECT_EQ(store.LeavesOut(static_cast<int>(i) * 1800), i != 0);
    }
  };
  // Whichever one is wanted first, and wherever that is.
  for (const int wanted : {-1, 0, 1799, 1800, 5000, last, last + 9000})
  {
    SCOPED_TRACE(wanted);
    StateStore store;
    store.OpenMemory(64 << 20);
    ASSERT_TRUE(RecordedStates::Unpack(packed, &store, wanted));
    EXPECT_EQ(store.CompleteTo(), std::optional<int>(last));
    EXPECT_EQ(store.Check(660), std::optional<u64>(0x123456789abcdef0));
    // What only says how far someone looked isn't kept.
    EXPECT_EQ(store.Markers().size(), 1u);
    expect_all(store);
  }

  // Anything else than that is never taken for a whole set, and doesn't crash.
  for (size_t at = 0; at < packed.size(); at += packed.size() / 60 + 1)
  {
    SCOPED_TRACE(at);
    auto damaged = packed;
    damaged[at] ^= 0x40;
    for (const auto& bytes : {damaged, std::vector<u8>(packed.begin(), packed.begin() + at)})
    {
      for (const int wanted : {-1, 5000})
      {
        StateStore store;
        store.OpenMemory(64 << 20);
        if (!RecordedStates::FirstHash(bytes, 1) ||
            !RecordedStates::Unpack(bytes, &store, wanted))
        {
          continue;
        }
        // The checksums in it may not cover every byte, such as those of a length of time.
        expect_all(store);
      }
    }
  }
}

TEST(PodraceReplayTest, ConsoleTimingRequiresContiguousIntactSamples)
{
  Rollback::ConsoleReplay console;
  std::array<u8, 512> sector{};
  const auto put = [&](size_t at, u32 value) { Common::WriteSwap32(sector.data() + at, value); };
  const auto seal = [&] { put(508, Common::ComputeCRC32(sector.data(), 508)); };
  put(0, 0x50414431);
  put(4, 1);
  put(496, 90);
  sector[44] = 2;
  sector[47] = 2;
  put(48, 0x00ffffff);  // step 0: everything, with the time
  put(52, 0xff000000);
  put(88, 0x04000000);  // step 4: one pad byte
  put(92, 0x10000000);
  seal();
  EXPECT_FALSE(console.Append(sector, 89));
  sector[60] ^= 1;
  EXPECT_FALSE(console.Append(sector, 90));
  seal();
  ASSERT_TRUE(console.Append(sector, 90));
  EXPECT_FALSE(console.Append(sector, 180));
  put(8, 1);
  put(12, 90);
  for (const u32 bad :
       {0x5a000000u, 0x00000000u})  // past the block, and not after the event before
  {
    put(88, bad);
    seal();
    EXPECT_FALSE(console.Append(sector, 180));
  }
  put(88, 0x59000000);
  sector[44] = 250;  // more events than fit
  seal();
  EXPECT_FALSE(console.Append(sector, 180));
  sector[44] = 2;
  sector[47] = 4;  // no title movies, but without the flag every block has
  seal();
  EXPECT_FALSE(console.Append(sector, 180));
  sector[47] = 6;
  seal();
  EXPECT_TRUE(console.Append(sector, 180));
  EXPECT_EQ(console.Length(), 180u);
  EXPECT_FALSE(console.Differs());
}

TEST(PodraceReplayTest, RepairedBoundaryIsMarkedEvenWithMatchingChecksums)
{
  TempDir tmp;
  for (const char* name : {"repair.podrace", "repair.pads"})
  {
    const std::string path = (tmp.path / name).string();
    Rollback::PodraceReplay::Writer writer;
    ASSERT_TRUE(writer.Open(path));
    for (int frame = 0; frame < 180; ++frame)
    {
      if (frame == 83)
        writer.NoteRepair();
      ASSERT_TRUE(writer.WriteFrame(frame, MakePads(frame), frame % 60 == 0 ? 17 : 0));
    }
    ASSERT_TRUE(writer.Close());
    const auto loaded = Rollback::PodraceReplay::Load(path);
    ASSERT_EQ(loaded.frames.size(), 180u);
    ASSERT_EQ(loaded.markers.size(), 1u);
    EXPECT_EQ(loaded.markers.front().kind, Rollback::PodraceReplay::kMarkerDesync);
    EXPECT_EQ(loaded.markers.front().frame, 83u);
    EXPECT_EQ(loaded.frames[120].checksum, 17u);
  }
}

TEST(PodraceReplayTest, AWrongChecksumCountsAsRepairedOnlyShortlyBeforeARepair)
{
  using Rollback::PodraceReplay::IsRepairedAfter;
  const std::vector<u32> repairs{1872, 9000};
  EXPECT_TRUE(IsRepairedAfter(repairs, 1860));
  EXPECT_TRUE(IsRepairedAfter(repairs, 8940));
  // From the repair on, both files have the same checksums.
  EXPECT_FALSE(IsRepairedAfter(repairs, 1872));
  EXPECT_FALSE(IsRepairedAfter(repairs, 1920));
  EXPECT_FALSE(IsRepairedAfter(repairs, 9000));
  // No repair came of these.
  EXPECT_FALSE(IsRepairedAfter(repairs, 600));
  EXPECT_FALSE(IsRepairedAfter({}, 1860));
}

TEST(PodraceReplayTest, TheKeptPictureCameWithTheLastPauseOrLoad)
{
  using namespace Rollback::PodraceReplay;
  const std::vector<Marker> markers{
      {.frame = 100, .kind = kMarkerLevel, .value = 3},
      {.frame = 200, .kind = kMarkerPause, .flags = 1},
      {.frame = 300, .kind = kMarkerLoad, .flags = 1, .value = 4},
      // The load ends, and the level changes. The wipe goes on.
      {.frame = 307, .kind = kMarkerLoad, .value = 4},
      {.frame = 307, .kind = kMarkerLevel, .value = 4},
      {.frame = 400, .kind = kMarkerDesync},
  };
  EXPECT_EQ(KeptPictureMarker(markers, 199), std::nullopt);
  EXPECT_EQ(KeptPictureMarker(markers, 200), 200u);
  EXPECT_EQ(KeptPictureMarker(markers, 299), 200u);
  EXPECT_EQ(KeptPictureMarker(markers, 300), 300u);
  EXPECT_EQ(KeptPictureMarker(markers, 360), 300u);
  EXPECT_EQ(KeptPictureMarker(markers, 5000), 300u);
  EXPECT_EQ(KeptPictureMarker({}, 5000), std::nullopt);
  // A wipe within a level has a list of its own.
  const std::vector<Marker> wipes{{.frame = 450, .kind = kMarkerKeptPicture}};
  EXPECT_EQ(KeptPictureMarker(wipes, 449), std::nullopt);
  EXPECT_EQ(KeptPictureMarker(wipes, 480), 450u);
}

TEST(PodraceReplayTest, AFrozenPictureIsFromBeforeTheFirstFrameWithoutADrawing)
{
  using namespace Rollback::PodraceReplay;
  const std::vector<Marker> markers{
      {.frame = 50, .kind = kMarkerFrozen},
      {.frame = 100, .kind = kMarkerFrozen, .flags = 1},
      {.frame = 120, .kind = kMarkerLevel, .value = 3},
      // Another process started there.
      {.frame = 150, .kind = kMarkerFrozen, .flags = 1},
      {.frame = 200, .kind = kMarkerFrozen},
      {.frame = 300, .kind = kMarkerFrozen, .flags = 1},
  };
  EXPECT_EQ(FrozenSince(markers, 99), std::nullopt);
  EXPECT_EQ(FrozenSince(markers, 100), 100u);
  EXPECT_EQ(FrozenSince(markers, 199), 100u);
  EXPECT_EQ(FrozenSince(markers, 200), std::nullopt);
  EXPECT_EQ(FrozenSince(markers, 9000), 300u);
  EXPECT_EQ(FrozenSince({}, 100), std::nullopt);
}

TEST(PodraceReplayTest, ConsoleSaveChunkRoundTripsAndPopulatesInMemoryCard)
{
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(1), Memcard::MBIT_SIZE_MEMORY_CARD_59);
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(4), Memcard::MBIT_SIZE_MEMORY_CARD_59);
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(16), Memcard::MBIT_SIZE_MEMORY_CARD_251);
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(20), Memcard::MBIT_SIZE_MEMORY_CARD_507);
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(64), Memcard::MBIT_SIZE_MEMORY_CARD_1019);
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(128), Memcard::MBIT_SIZE_MEMORY_CARD_2043);
  EXPECT_EQ(Rollback::ConsoleReplay::ClampCardMbits(256), Memcard::MBIT_SIZE_MEMORY_CARD_2043);

  // Build a 2-block GL5E GCI record.
  Memcard::DEntry entry{};
  std::memcpy(entry.m_gamecode.data(), "GL5E", 4);
  std::memcpy(entry.m_makercode.data(), "4F", 2);
  entry.m_unused_1 = 0xff;
  std::memcpy(entry.m_filename.data(), "FILE_V6", 7);
  entry.m_block_count = 2;
  entry.m_unused_2 = {0xff, 0xff};

  std::vector<u8> payload;
  payload.push_back(16);
  payload.push_back(0);
  payload.push_back(0);
  payload.push_back(0);
  const auto* entry_bytes = reinterpret_cast<const u8*>(&entry);
  payload.insert(payload.end(), entry_bytes, entry_bytes + Memcard::DENTRY_SIZE);
  for (u32 b = 0; b < 2; ++b)
  {
    for (u32 i = 0; i < Memcard::BLOCK_SIZE; ++i)
      payload.push_back(static_cast<u8>((b * 37 + i) & 0xff));
  }

  TempDir tmp;
  const std::string path = (tmp.path / "console-save.podrace").string();
  {
    File::IOFile file(path, "wb");
    ASSERT_TRUE(file.IsOpen());
    const u8 hdr[8] = {'P', 'O', 'D', 'R', 2, 0, 0, 0};
    ASSERT_TRUE(file.WriteBytes(hdr, sizeof(hdr)));
    auto write_chunk = [&](u8 tag, std::span<const u8> data) {
      u8 ch[5] = {
          tag, static_cast<u8>(data.size() & 0xff), static_cast<u8>((data.size() >> 8) & 0xff),
          static_cast<u8>((data.size() >> 16) & 0xff), static_cast<u8>((data.size() >> 24) & 0xff)};
      ASSERT_TRUE(file.WriteBytes(ch, sizeof(ch)));
      if (!data.empty())
      {
        ASSERT_TRUE(file.WriteBytes(data.data(), data.size()));
      }
    };
    const std::string meta = R"({"solo":true})";
    write_chunk(Rollback::PodraceReplay::kTagMeta,
                {reinterpret_cast<const u8*>(meta.data()), meta.size()});
    write_chunk(Rollback::PodraceReplay::kTagConsoleSave, payload);
  }

  const auto fast = Rollback::PodraceReplay::LoadConsoleSave(path);
  ASSERT_TRUE(fast.has_value());
  EXPECT_EQ(fast->card_mbits, Memcard::MBIT_SIZE_MEMORY_CARD_251);
  ASSERT_EQ(fast->files.size(), 1u);
  EXPECT_EQ(fast->files[0].data.size(), 2u * Memcard::BLOCK_SIZE);
  EXPECT_EQ(std::memcmp(fast->files[0].dentry.data() + 8, "FILE_V6", 7), 0);

  const auto full = Rollback::PodraceReplay::Load(path);
  ASSERT_TRUE(full.console.GetStartingSave().has_value());
  EXPECT_EQ(full.console.GetStartingSave()->card_mbits, Memcard::MBIT_SIZE_MEMORY_CARD_251);

  // Build an in-memory session card with this starting save and verify it with GCMemcard::Open.
  std::vector<Memcard::Savefile> savefiles(1);
  std::memcpy(&savefiles[0].dir_entry, fast->files[0].dentry.data(), Memcard::DENTRY_SIZE);
  savefiles[0].blocks.resize(2);
  std::memcpy(savefiles[0].blocks[0].m_block.data(), fast->files[0].data.data(),
              Memcard::BLOCK_SIZE);
  std::memcpy(savefiles[0].blocks[1].m_block.data(),
              fast->files[0].data.data() + Memcard::BLOCK_SIZE, Memcard::BLOCK_SIZE);
  CardFlashId flash_id{};
  Memcard::HeaderData mc_header{};
  Memcard::InitializeHeaderData(&mc_header, flash_id, Memcard::MBIT_SIZE_MEMORY_CARD_251, false, 0,
                                0, 123456);
  MemoryCard raw_card(ExpansionInterface::Slot::A, Memcard::MBIT_SIZE_MEMORY_CARD_251, mc_header,
                      savefiles);
  const std::span<u8> raw_bytes = raw_card.SessionBytesForRepair();
  ASSERT_EQ(raw_bytes.size(), static_cast<size_t>(Memcard::MBIT_SIZE_MEMORY_CARD_251) *
                                  Memcard::MBIT_TO_BLOCKS * Memcard::BLOCK_SIZE);
  const std::string card_path = (tmp.path / "session.raw").string();
  {
    File::IOFile card_file(card_path, "wb");
    ASSERT_TRUE(card_file.IsOpen());
    ASSERT_TRUE(card_file.WriteBytes(raw_bytes.data(), raw_bytes.size()));
  }
  auto [err, opened] = Memcard::GCMemcard::Open(card_path);
  EXPECT_FALSE(err.HasCriticalErrors());
  ASSERT_TRUE(opened.has_value());
  EXPECT_EQ(opened->GetNumFiles(), 1u);
  const auto exported = opened->ExportFile(0);
  ASSERT_TRUE(exported.has_value());
  EXPECT_EQ(std::memcmp(exported->dir_entry.m_filename.data(), "FILE_V6", 7), 0);
  ASSERT_EQ(exported->blocks.size(), 2u);
  EXPECT_EQ(exported->blocks[0].m_block, savefiles[0].blocks[0].m_block);
  EXPECT_EQ(exported->blocks[1].m_block, savefiles[0].blocks[1].m_block);

  // What the game saves is kept once the card has settled, and starts the next run as it was.
  const std::string kept = (tmp.path / "kept.raw").string();
  {
    MemoryCard session(ExpansionInterface::Slot::A, Memcard::MBIT_SIZE_MEMORY_CARD_251, mc_header,
                       savefiles);
    session.KeepIn(kept);
    const auto frames = [&](int count) {
      for (int i = 0; i < count; ++i)
        session.KeepAtBoundary();
    };
    frames(MemoryCard::KEEP_AFTER_FRAMES * 2);
    const u8 first = 0x5a, second = 0xa5;
    const u32 at = Memcard::BLOCK_SIZE * Memcard::MC_FST_BLOCKS;
    session.Write(at, 1, &first);
    frames(MemoryCard::KEEP_AFTER_FRAMES);
    session.Write(at, 1, &second);
    frames(MemoryCard::KEEP_AFTER_FRAMES + 1);
  }
  std::string kept_bytes;
  ASSERT_TRUE(File::ReadFileToString(kept, kept_bytes));
  ASSERT_EQ(kept_bytes.size(), raw_bytes.size());
  EXPECT_EQ(static_cast<u8>(kept_bytes[Memcard::BLOCK_SIZE * Memcard::MC_FST_BLOCKS]), 0xa5);
  const auto [kept_error, kept_card] = Memcard::GCMemcard::Open(kept);
  EXPECT_FALSE(kept_error.HasCriticalErrors());
  ASSERT_TRUE(kept_card.has_value());
  EXPECT_EQ(kept_card->GetNumFiles(), 1u);
  {
    // Closing the game in the middle of a save leaves the last whole one.
    MemoryCard session(ExpansionInterface::Slot::A, Memcard::MBIT_SIZE_MEMORY_CARD_251, mc_header,
                       savefiles);
    session.KeepIn(kept);
    session.ClearAll();
    session.KeepAtBoundary();
  }
  std::string still_kept;
  ASSERT_TRUE(File::ReadFileToString(kept, still_kept));
  EXPECT_EQ(still_kept, kept_bytes);

  // No-card marker (card_mbits == 0, empty save stream) is valid.
  const std::array<u8, 4> no_card = {0, 0, 0, 0};
  const auto parsed_none = Rollback::ConsoleReplay::ParseStartingSave(no_card);
  ASSERT_TRUE(parsed_none.has_value());
  EXPECT_EQ(parsed_none->card_mbits, 0u);
  EXPECT_TRUE(parsed_none->files.empty());

  // Reject non-GL5E saves, non-zero flags, truncated data, or saves attached to card_mbits == 0.
  auto bad_game = payload;
  bad_game[4] = 'G';
  bad_game[5] = 'Z';
  EXPECT_FALSE(Rollback::ConsoleReplay::ParseStartingSave(bad_game).has_value());
  auto bad_flags = payload;
  bad_flags[2] = 1;
  EXPECT_FALSE(Rollback::ConsoleReplay::ParseStartingSave(bad_flags).has_value());
  auto bad_trunc = payload;
  bad_trunc.pop_back();
  EXPECT_FALSE(Rollback::ConsoleReplay::ParseStartingSave(bad_trunc).has_value());
  auto bad_no_card = payload;
  bad_no_card[0] = 0;
  EXPECT_FALSE(Rollback::ConsoleReplay::ParseStartingSave(bad_no_card).has_value());
}
