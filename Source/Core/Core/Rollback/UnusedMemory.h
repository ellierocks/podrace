// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <vector>

#include "Common/CommonTypes.h"

namespace Core
{
class System;
}

// The parts of main memory that a game is done with at the end of a frame: what it told the
// graphics chip to draw, and the chip has drawn. The game writes all of it again before anything
// reads it, so the states that a replay jumps to leave it out (SeekCapture.h).
// Tools/podrace/check-gc-seeking.py shows that nothing in the game depends on it.
namespace Rollback
{
struct MemoryRange
{
  u32 offset = 0;  // In MEM1
  u32 size = 0;
  bool operator==(const MemoryRange&) const = default;
};

// In order, and none touches another. None if this isn't a game it is known for. `drawn`: the chip
// has finished (Fifo::SyncGPU), so what it has read of its commands says what it is done with.
// Otherwise all of the commands count as unused, for a hash that must not depend on how far it got.
std::vector<MemoryRange> UnusedMemory(Core::System& system, bool drawn);

// A hash of MEM1 and MEM2 without that, so the same in a run that goes on from a stored state. It
// doesn't need the chip to have finished.
u64 UsedRamHash(Core::System& system);
}  // namespace Rollback
