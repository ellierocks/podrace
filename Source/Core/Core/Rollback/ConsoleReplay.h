// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <array>
#include <span>
#include <string>
#include <vector>
#include "Common/CommonTypes.h"

namespace Core
{
class System;
}
namespace Rollback
{
// The .dol's big-endian PAD1 sectors survive conversion to PODR. Playback uses
// timing inputs only. Never restore an observed RNG, level or player state.
class ConsoleReplay
{
public:
  bool Append(std::span<const u8> sector, size_t frames);
  void OnBoundary(Core::System& system, u32 frame);
  std::string Result(bool seeked) const;
  bool Empty() const { return m_samples.empty(); }
  u32 Length() const { return m_length; }

private:
  struct Event
  {
    u32 frame;
    u8 load, timing;
  };
  struct Sample
  {
    u32 frame;
    std::array<u32, 8> values;
  };
  std::vector<Event> m_events;
  std::vector<Sample> m_samples;
  u32 m_run = 0, m_length = 0, m_matched = 0;
  std::string m_difference;
};
}  // namespace Rollback
