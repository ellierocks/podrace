// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <optional>
#include <utility>
#include <vector>

#include "Core/Rollback/Rollback.h"

namespace Core
{
class System;
}

namespace Rollback::LinkReplay
{
class ReplayCache;

// For Tools/podrace/check-gc-seeking.py (ORCA_LINK_REPLAY_CHECK=1): shows that a replay goes on
// from each of its stored states as it did when it was played from the start. From every state it
// fills the memory that states leave out (UnusedMemory.h) with garbage, plays to the next state,
// and compares the whole machine with that one. With ORCA_LINK_REPLAY_CHECK=2 the garbage is other
// bytes, so pictures that differ between the two have some of it in them.
class StateCheck
{
public:
  StateCheck();
  static bool Wanted();
  // At every frame boundary. The state's frame if it went to one. `done` once all were compared.
  std::optional<int> OnBoundary(Core::System& system, ReplayCache& cache, SnapshotRing& ring,
                                int frame, bool* done);
  int Compared() const { return m_compared; }
  int Different() const { return m_different; }

private:
  void Compare(Core::System& system, int frame, const MachineImage& stored);

  std::vector<int> m_frames;
  size_t m_next = 0;
  int m_compared = 0;
  int m_different = 0;
  // Where it is in MEM1, and the bytes.
  std::vector<std::pair<u32, std::vector<u8>>> m_garbage;
  u32 m_random;
};
}  // namespace Rollback::LinkReplay
