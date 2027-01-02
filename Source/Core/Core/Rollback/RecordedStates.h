// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <optional>
#include <span>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"

// The states that a GameCube recording has itself, one for each half minute or less, so that a replay
// that was just opened can jump anywhere. The launcher puts them at the end of the recording as a
// STATES chunk (docs/REPLAYS.md) once all of it was played and checked, and gives them to the
// emulator only if this PC made them: a state goes straight into the emulator. They are a shortcut
// and nothing else. Without them, or if they turn out wrong, the inputs still give all of the run.
//
//   u8 format + u64 what they are for (CacheCompatHash) + u32 last frame
//   u32 size + u32 unpacked size + xz(table):
//     u32 count, then of each marker: u32 frame + u8 kind + u8 flags + s32 value
//     u32 size + the payload of a ROOMS chunk
//     u32 count, then of each check: u32 frame, then of each: u64 UsedRamHash
//     u32 count, then of each state: u32 frame + u32 section sizes[5] + u8 flags (1: it leaves out
//                memory, see UnusedMemory.h) + u64 GameHash + u32 changed pages +
//                u16 how many host-only parts + u32 offset and u32 size of each such part
//   Groups of states to the end: u32 states + 4 times (u32 size + u32 unpacked size) + 4 * xz:
//     Pages:   u32 section << 24 | index, then u16 kWords, or how many parts are on the disc, each
//              u32 disc offset + u16 place in the page + u16 size
//     Masks:   of a kWords page, a bit for each 4 bytes: whether they differ from the state before
//     Words:   those that do
//     Rest:    of the other pages, what isn't on the disc
// The state before the first one is all zeros.
namespace Rollback::LinkReplay
{
class ReplayCache;
class StateStore;

namespace RecordedStates
{
// Of the frames that have states, each with how long it took to play there from the one before, the
// ones to keep: at most this many, so that none is long to play to from the one before it. The first
// is always among them.
std::vector<int> Choose(const std::vector<std::pair<int, u32>>& states, size_t most);

// Once all up to `last_frame` was played and checked. Empty if it can't be done.
std::vector<u8> Pack(ReplayCache& cache, u64 compat_hash, int last_frame,
                     bool dual_core);

// The GameHash of the state at frame 0, to compare with the game's own there. Nullopt if they are
// for something else or damaged.
std::optional<u64> FirstHash(std::span<const u8> packed, u64 compat_hash);

// Puts them in `to`, and everything else that is known of the recording. False if they are damaged,
// with those before that there. The one to play to `wanted` from comes first, well before the others.
bool Unpack(std::span<const u8> packed, StateStore* to, int wanted = -1);
}  // namespace RecordedStates
}  // namespace Rollback::LinkReplay
