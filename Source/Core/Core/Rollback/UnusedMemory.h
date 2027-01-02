// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <vector>

#include "Common/CommonTypes.h"

namespace Core
{
class System;
}

// The parts of main memory that a game is done with at the end of a frame: what it told the
// graphics chip to draw. The game writes all of it again before anything reads it, so the states
// that a replay jumps to leave it out (SeekCapture.h). Tools/podrace/check-gc-seeking.py shows that
// nothing in the game or in its pictures depends on it.
namespace Rollback
{
struct MemoryRange
{
  u32 offset = 0;  // In MEM1
  u32 size = 0;
  bool operator==(const MemoryRange&) const = default;
};

// In order, and none touches another. None if this isn't a game it is known for. `drawn`: with a
// video thread, it has caught up (Fifo::SyncGPU). Commands that the chip hasn't run yet then count
// as used, with all that they will read. Otherwise nothing of that does, for a hash that must not
// depend on how far the chip got.
std::vector<MemoryRange> UnusedMemory(Core::System& system, bool drawn);

// A hash of MEM1 and MEM2 without that, so the same in a run that goes on from a stored state. It
// doesn't need the chip to have finished.
u64 UsedRamHash(Core::System& system);
}  // namespace Rollback
