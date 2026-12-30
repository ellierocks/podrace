// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/Events.h"

#include <algorithm>
#include <mutex>
#include <utility>

namespace Orca::Events
{
namespace
{
std::mutex s_lock;
LinkStats s_stats;
StallCallback s_stall;
}  // namespace

LinkStats GetLinkStats()
{
  std::lock_guard lk(s_lock);
  return s_stats;
}

void PublishLinkStats(const LinkStats& stats)
{
  std::lock_guard lk(s_lock);
  s_stats = stats;
}

void SetStallCallback(StallCallback callback)
{
  std::lock_guard lk(s_lock);
  s_stall = std::move(callback);
}

void NotifyStall(int stalled_ms)
{
  StallCallback callback;
  {
    std::lock_guard lk(s_lock);
    callback = s_stall;
  }
  if (callback)
    callback(stalled_ms);
}

double GameHeldMs(double emulated_ms, double wall_ms, double frame_ms)
{
  if (!(frame_ms > 0) || !(emulated_ms >= 1.5 * frame_ms) || !(wall_ms > frame_ms))
    return 0;
  return std::min(emulated_ms, wall_ms) - frame_ms;
}
}  // namespace Orca::Events
