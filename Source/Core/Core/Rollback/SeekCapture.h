// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <cstddef>
#include <vector>

#include "Common/Buffer.h"
#include "Common/CommonTypes.h"
#include "Core/Rollback/Rollback.h"

namespace Core
{
class System;
}

// The states that a replay is jumped to with (ReplayCache.h). They hold what
// SnapshotRing::Capture's do, with the memories that seldom change beside the savestate. So two
// states a moment apart differ in a few pages, and SeekTracker copies only those.
namespace Rollback
{
// The sections of an image, in the order they are stored. The savestate comes first. The rest is
// memory, whose pages stay where they are.
constexpr std::size_t SEEK_SECTIONS = 5;
constexpr std::size_t SEEK_PAGE = 4096;
std::array<const std::vector<u8>*, SEEK_SECTIONS> SeekSections(const MachineImage& image);
std::array<std::vector<u8>*, SEEK_SECTIONS> SeekSections(MachineImage& image);

// A hash of all in an image that is the game's: everything but its `host_only` parts. Two captures
// at the same frame have the same one if the run went exactly the same way until there, and goes on
// from both in the same way.
u64 GameHash(const MachineImage& image);

// A state, or what changed since the one captured before it.
struct SeekChange
{
  struct Page
  {
    u32 section = 0;
    u32 index = 0;
  };
  // Everything is in `image`. Otherwise only its savestate and L1 cache are.
  bool whole = true;
  MachineImage image;
  std::vector<Page> pages;
  // The contents of `pages`, one after the other.
  std::vector<u8> bytes;
};

// Captures the whole machine at the current frame boundary. `scratch`, kept between captures, saves
// making room for the savestate every time.
bool CaptureSeekImage(Core::System& system, MachineImage* image,
                      Common::UniqueBuffer<u8>* scratch = nullptr);

// Captures states one after the other for a process that only plays ahead. It write-protects RAM to
// see what changes, as a link run's rollback does (Cow.h), so no SnapshotRing may do that
// meanwhile.
class SeekTracker
{
public:
  bool Capture(Core::System& system, SeekChange* change);
  // The next one is whole. Call it before a state is loaded.
  void Reset(Core::System& system);

private:
  bool CaptureChange(Core::System& system, SeekChange* change);
  void Snapshot(Core::System& system);

  Common::UniqueBuffer<u8> m_scratch;
  SeekLayout m_layout;
  u64 m_cow_id = 0;
  u64 m_aram_id = 0;
  // Memory that nothing tracks, as it was last captured. Its regions in `m_layout`, one after the
  // other.
  std::vector<u8> m_untracked;
};
}  // namespace Rollback
