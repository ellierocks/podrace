// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/StateCheck.h"

#include <algorithm>
#include <array>
#include <cstdlib>
#include <map>
#include <string>

#include <fmt/format.h>

#include "Common/Logging/Log.h"
#include "Core/HW/Memmap.h"
#include "Core/Orca/Profile.h"
#include "Core/Rollback/ReplayCache.h"
#include "Core/Rollback/SeekCapture.h"
#include "Core/Rollback/UnusedMemory.h"
#include "Core/System.h"

namespace Rollback::LinkReplay
{
// Which garbage, or 0 if it isn't wanted.
static u32 Seed()
{
  static const u32 seed = std::strtoul(Orca::GetEnv("ORCA_LINK_REPLAY_CHECK").c_str(), nullptr, 10);
  return seed;
}

StateCheck::StateCheck() : m_random(Seed())
{
}

bool StateCheck::Wanted()
{
  return Seed() != 0;
}

static void Hide(std::vector<u8>* mem1, const std::vector<MemoryRange>& ranges)
{
  for (const MemoryRange& range : ranges)
    std::fill_n(mem1->begin() + range.offset, range.size, u8{0});
}

void StateCheck::Compare(Core::System& system, int frame, const MachineImage& stored)
{
  MachineImage now;
  if (!CaptureSeekImage(system, &now))
    return;
  MachineImage before = stored;
  // What the stored state leaves out. Besides that, a byte may differ only where it is still the
  // garbage that it was given.
  const std::vector<MemoryRange> unused = UnusedMemory(system, true);
  for (const auto& [offset, garbage] : m_garbage)
  {
    for (size_t i = 0; i < garbage.size(); ++i)
    {
      if (now.mem1[offset + i] == garbage[i])
        now.mem1[offset + i] = before.mem1[offset + i];
    }
  }
  Hide(&now.mem1, unused);
  Hide(&before.mem1, unused);
  // What only this computer knows may differ (GameHash).
  if (now.state.size() == before.state.size())
  {
    for (const auto& part : now.host_only)
    {
      std::copy_n(now.state.begin() + part.offset, part.size, before.state.begin() + part.offset);
    }
  }
  static constexpr std::array NAMES{"savestate", "MEM1", "MEM2", "L1", "other memories"};
  const auto a = SeekSections(now);
  const auto b = SeekSections(before);
  std::string found;
  const auto garbage_at = [&](size_t at) {
    for (const auto& [offset, garbage] : m_garbage)
    {
      if (at >= offset && at - offset < garbage.size())
        return fmt::format("{:02x}", garbage[at - offset]);
    }
    return std::string("none");
  };
  for (size_t s = 0; s < a.size(); ++s)
  {
    if (*a[s] == *b[s])
      continue;
    std::map<size_t, int> places;
    size_t count = 0;
    std::string bytes_found;
    for (size_t i = 0; i < std::min(a[s]->size(), b[s]->size()); ++i)
    {
      if ((*a[s])[i] != (*b[s])[i])
      {
        ++places[i / 256];
        if (++count <= 24)
        {
          bytes_found += fmt::format(" {:x}:{:02x}/{:02x}", i, (*b[s])[i], (*a[s])[i]);
          if (s == 1)
            bytes_found += "/" + garbage_at(i);
        }
      }
    }
    found += fmt::format(" {}: {} bytes ({} and {} long)", NAMES[s], count, a[s]->size(),
                         b[s]->size());
    int shown = 0;
    for (const auto& [place, bytes] : places)
    {
      if (shown++ == 12)
        break;
      found += fmt::format(" {:x}+{}", place * 256, bytes);
    }
    // What was stored, what is there now, and the garbage that was there.
    found += " |" + bytes_found;
  }
  ++m_compared;
  if (found.empty())
    return;
  ++m_different;
  WARN_LOG_FMT(ROLLBACK, "Check: different at frame {}, from the state at {}:{}", frame,
               m_frames[m_next - 1], found);
}

std::optional<int> StateCheck::OnBoundary(Core::System& system, ReplayCache& cache,
                                          SnapshotRing& ring, int frame, bool* done)
{
  if (m_frames.empty())
    m_frames = cache.Frames();
  if (m_next < m_frames.size() && frame < m_frames[m_next] && m_next != 0)
    return std::nullopt;
  *done = m_next >= m_frames.size();
  if (*done)
    return std::nullopt;
  const int at = m_frames[m_next];
  const MachineImage* const stored = cache.Load(at);
  if (!stored)
  {
    WARN_LOG_FMT(ROLLBACK, "Check: couldn't read the state at frame {}", at);
    ++m_different;
    ++m_next;
    *done = true;
    return std::nullopt;
  }
  if (m_next != 0)
    Compare(system, at, *stored);
  ++m_next;
  if (!ring.RestoreImage(system, *stored))
  {
    *done = true;
    ++m_different;
    return std::nullopt;
  }
  size_t size = 0;
  m_garbage.clear();
  for (const MemoryRange& range : UnusedMemory(system, true))
  {
    std::vector<u8>& garbage = m_garbage.emplace_back(range.offset, range.size).second;
    for (u8& byte : garbage)
    {
      m_random = m_random * 1664525 + 1013904223;
      byte = static_cast<u8>(m_random >> 24);
    }
    std::ranges::copy(garbage, system.GetMemory().GetRAM() + range.offset);
    size += range.size;
  }
  INFO_LOG_FMT(ROLLBACK, "Check: from frame {} with {} bytes of garbage", at, size);
  *done = m_next == m_frames.size();
  return at;
}
}  // namespace Rollback::LinkReplay
