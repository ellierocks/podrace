// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/LinkReplayState.h"

#include <algorithm>
#include <chrono>
#include <cstdlib>

#include <fmt/format.h>

#include "Core/Orca/Profile.h"

namespace Rollback::LinkReplay
{
namespace
{
std::optional<Settings> SettingsFromEnv()
{
  if (!Orca::SessionActive() || Orca::GetEnv("ORCA_LINK") == "1")
    return std::nullopt;
  Settings s;
  s.path = Orca::GetEnv("ORCA_LINK_REPLAY");
  if (s.path.empty())
    return std::nullopt;
  if (const std::string start = Orca::GetEnv("ORCA_LINK_REPLAY_START"); !start.empty())
    s.start = std::max(0, std::atoi(start.c_str()));
  if (const std::string from = Orca::GetEnv("ORCA_LINK_REPLAY_FROM"); !from.empty())
    s.from = std::max(0, std::atoi(from.c_str()));
  if (const std::string to = Orca::GetEnv("ORCA_LINK_REPLAY_TO"); !to.empty())
    s.to = std::atoi(to.c_str());
  s.prepare = Orca::GetEnv("ORCA_LINK_REPLAY_PREPARE") == "1";
  if (s.prepare)
    s.helper = std::atoi(Orca::GetEnv("ORCA_LINK_REPLAY_HELPER").c_str());
  s.live = !s.prepare && Orca::GetEnv("ORCA_LINK_REPLAY_LIVE") == "1";
  if (s.live)
    s.start = s.from = 0, s.to = -1;
  const std::string view = s.prepare || s.live ? "" : Orca::GetEnv("ORCA_LINK_REPLAY_VIEW");
  s.view = !view.empty();
  s.hold = s.view && view != "close";
  s.follow = s.view && Orca::GetEnv("ORCA_LINK_REPLAY_FOLLOW") == "1";
  s.places = ReplayPlaces::Parse(Orca::GetEnv("ORCA_LINK_REPLAY_STATES"));
  s.use_recorded = Orca::GetEnv("ORCA_LINK_REPLAY_USE_RECORDED") == "1";
  if (s.prepare && !s.helper)
    s.recorded_out = Orca::GetEnv("ORCA_LINK_REPLAY_STATES_OUT");
  return s;
}
}  // namespace

const std::optional<Settings>& TheSettings()
{
  static const std::optional<Settings> settings = SettingsFromEnv();
  return settings;
}

s64 NowMs()
{
  return std::chrono::duration_cast<std::chrono::milliseconds>(
             std::chrono::steady_clock::now().time_since_epoch())
      .count();
}

std::string Time(int frame)
{
  const int seconds = std::max(0, frame) / 60;
  const int h = seconds / 3600;
  const int m = (seconds / 60) % 60;
  const int s = seconds % 60;
  if (h > 0)
    return fmt::format("{}:{:02}:{:02}", h, m, s);
  return fmt::format("{}:{:02}", m, s);
}

void TouchActivity()
{
  s_last_activity_ms.store(NowMs(), std::memory_order_relaxed);
  s_ui_dirty.store(true, std::memory_order_relaxed);
}

void RequestSeek(int frame)
{
  const int last = s_last.load();
  const int start = TheSettings()->start;
  if (last < start)
    return;
  const int clamped = std::clamp(frame, start, last);
  s_step_forward.store(0, std::memory_order_relaxed);
  s_seek_started_ms.store(NowMs(), std::memory_order_relaxed);
  s_requested_frame.store(clamped, std::memory_order_release);
  TouchActivity();
}

int Destination()
{
  if (const int requested = s_requested_frame.load(std::memory_order_acquire); requested >= 0)
    return requested;
  const int target = s_target.load(std::memory_order_relaxed);
  return target >= 0 ? target : s_frame.load(std::memory_order_relaxed);
}

void RequestRelativeSeek(int delta_frames)
{
  if (const int from = Destination(); from >= 0)
    RequestSeek(from + delta_frames);
}

void TogglePause()
{
  if (s_stage.load() != Stage::Playing)
  {
    // Nothing is left to play, so start again.
    s_paused = false;
    RequestSeek(TheSettings()->start);
    return;
  }
  s_paused = !s_paused.load();
  TouchActivity();
}

void StepFrame(int delta)
{
  const int from = Destination();
  if (from < 0)
    return;
  s_paused.store(true, std::memory_order_relaxed);
  if (delta < 0)
    RequestSeek(from - 1);
  else if (s_stage.load() == Stage::Playing)
    s_step_forward.fetch_add(1, std::memory_order_relaxed);
  TouchActivity();
}

void PutAway(bool away)
{
  s_put_away.store(away, std::memory_order_relaxed);
  TouchActivity();
}

void AdjustSpeed(int delta)
{
  int idx = s_speed_index.load(std::memory_order_relaxed);
  idx = std::clamp(idx + delta, 0, static_cast<int>(kSpeeds.size()) - 1);
  s_speed_index.store(idx, std::memory_order_relaxed);
  TouchActivity();
}

void CycleSpeed()
{
  int idx = s_speed_index.load(std::memory_order_relaxed);
  idx = (idx + 1) % static_cast<int>(kSpeeds.size());
  s_speed_index.store(idx, std::memory_order_relaxed);
  TouchActivity();
}

void ResetSpeed()
{
  s_speed_index.store(kDefaultSpeedIndex, std::memory_order_relaxed);
  TouchActivity();
}

int LevelTarget(int direction)
{
  const int cur = Destination();
  const int start = TheSettings()->start;
  const int last = s_last.load();
  if (cur < 0 || last < start)
    return -1;
  // Going back within 1.5 s of a level's start goes to the one before, so pressing again keeps
  // going.
  int target = direction < 0 ? start : -1;
  std::lock_guard lock(s_ui_mutex);
  for (const auto& m : s_markers)
  {
    const int frame = static_cast<int>(m.frame);
    if (m.kind != PodraceReplay::kMarkerLevel || frame < start || frame > last)
      continue;
    if (direction < 0 && frame < cur - 90)
      target = std::max(target, frame);
    else if (direction > 0 && frame > cur + 10 && (target < 0 || frame < target))
      target = frame;
  }
  return target;
}

void JumpLevel(int direction)
{
  if (const int target = LevelTarget(direction); target >= 0)
    RequestSeek(target);
}

bool IsShown(const PodraceReplay::Marker& m)
{
  return m.kind <= PodraceReplay::kMarkerDesync &&
         (m.kind != PodraceReplay::kMarkerLoad || m.flags != 0);
}

void AddMarkerSorted(const PodraceReplay::Marker& m)
{
  if (!IsShown(m))
    return;
  std::lock_guard lock(s_ui_mutex);
  for (const auto& existing : s_markers)
  {
    if (existing.frame == m.frame && existing.kind == m.kind && existing.flags == m.flags &&
        existing.value == m.value)
    {
      return;
    }
  }
  s_markers.push_back(m);
  std::sort(s_markers.begin(), s_markers.end(),
            [](const PodraceReplay::Marker& a, const PodraceReplay::Marker& b) {
              return a.frame != b.frame ? a.frame < b.frame : a.kind < b.kind;
            });
}
}  // namespace Rollback::LinkReplay
