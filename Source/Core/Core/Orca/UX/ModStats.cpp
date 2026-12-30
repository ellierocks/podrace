// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/UX/ModStats.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <mutex>
#include <utility>

#include <fmt/format.h>
#include <imgui.h>

#include "Common/HookableEvent.h"
#include "Core/Orca/Session/Events.h"
#include "Core/Orca/UX/Overlay.h"
#include "Core/Rollback/ReplayArt.h"
#include "VideoCommon/VideoEvents.h"

namespace Orca::UX
{
namespace
{
constexpr double LOOK_MS = 499;
constexpr int MOST = 9999;
// A line of the game's text at size 1, on mod_text's screen of 640 by 480, and how wide a letter is
// for its height there.
constexpr float LINE = 66.7f;
constexpr float NARROWER = 0.887f;
// The outline around each letter, as a part of the line's height.
constexpr float OUTLINE = 0.047f;

std::mutex s_lock;
std::vector<ModStat> s_stats;
StatValues s_values;
Common::EventHook s_frame_hook;

double NowMs()
{
  return std::chrono::duration<double, std::milli>(
             std::chrono::steady_clock::now().time_since_epoch())
      .count();
}

void DrawLine(ImDrawList* draw, const PictureArea& picture, const ModStat& stat,
              const std::string& text)
{
  const float across = picture.w / 640, down = picture.h / 480;
  const float height = LINE * stat.size * down;
  // ImGui aborts on text that rounds to no height, and makes each letter in the size it's drawn.
  if (!(height >= 4 && height <= 1024))
    return;
  ImFont* const font = Rollback::ReplayArt::Lettering();
  // ImGui draws letters as wide as they are, so its corners are moved together afterwards.
  const float narrower = NARROWER * across / down;
  const float width = font->CalcTextSizeA(height, FLT_MAX, 0, text.c_str()).x;
  float left = picture.x + stat.x * across;
  if (stat.align != ModStat::LEFT)
    left -= width * narrower * (stat.align == ModStat::RIGHT ? 1.0f : 0.5f);
  const float top = picture.y + stat.y * down;
  const int first = draw->VtxBuffer.Size;
  // As MOD_FADE has it, the top byte is how far it's seen through.
  const u32 alpha = 255 - (stat.colour >> 24);
  const float outline = std::max(height * OUTLINE, 1.0f);
  for (int i = 0; i < 12; ++i)
  {
    const float angle = static_cast<float>(i) * 0.5235988f;
    draw->AddText(font, height, {left + std::cos(angle) * outline, top + std::sin(angle) * outline},
                  IM_COL32(0, 0, 0, alpha), text.c_str());
  }
  draw->AddText(font, height, {left, top},
                IM_COL32(stat.colour >> 16 & 255, stat.colour >> 8 & 255, stat.colour & 255, alpha),
                text.c_str());
  for (int i = first; i < draw->VtxBuffer.Size; ++i)
  {
    float& x = draw->VtxBuffer[i].pos.x;
    x = left + (x - left) * narrower;
  }
}
}  // namespace

bool Drawable(const ModStat& stat)
{
  const auto on_screen = [](float at) { return std::abs(at) <= 2000; };  // Not NaN either.
  return stat.kind <= ModStat::PING && stat.align <= ModStat::RIGHT && on_screen(stat.x) &&
         on_screen(stat.y) && stat.size > 0 && stat.size <= 10;
}

void StatValues::FrameShown(double now_ms)
{
  ++m_frames;
  if (m_looks && now_ms - m_at[2] < LOOK_MS)
    return;
  // From one frame to another, so a steady 60 isn't 59 or 61 by where a second happens to begin.
  m_at = {m_at[1], m_at[2], now_ms};
  m_count = {m_count[1], m_count[2], m_frames};
  m_looks = std::min(m_looks + 1, 3u);
  if (m_looks == 3)
  {
    m_fps = static_cast<int>(std::lround((m_count[2] - m_count[0]) * 1000.0 / (m_at[2] - m_at[0])));
  }
}

void StatValues::Ping(double now_ms, int round_trip_ms)
{
  if (round_trip_ms < 0)
  {
    m_lowest = m_ping = -1;
    return;
  }
  if (m_lowest < 0)
    m_ping_since = now_ms;
  m_lowest = m_lowest < 0 ? round_trip_ms : std::min(m_lowest, round_trip_ms);
  if (now_ms - m_ping_since < LOOK_MS)
    return;
  m_ping = std::exchange(m_lowest, -1);
}

std::string StatValues::Text(u32 kind) const
{
  const int value = kind == ModStat::FPS ? m_fps : m_ping;
  if (value < 0)
    return {};
  return fmt::format("{} {}", std::min(value, MOST), kind == ModStat::FPS ? "fps" : "ms");
}

void SetModStats(std::vector<ModStat> stats)
{
  std::erase_if(stats, [](const ModStat& stat) { return !Drawable(stat); });
  std::lock_guard lk(s_lock);
  s_stats = std::move(stats);
}

void InitModStats()
{
  {
    std::lock_guard lk(s_lock);
    s_stats.clear();
    s_values = {};
  }
  s_frame_hook = GetVideoEvents().before_present_event.Register([](const PresentInfo& info) {
    if (info.reason == PresentInfo::PresentReason::VideoInterfaceDuplicate)
      return;
    std::lock_guard lk(s_lock);
    s_values.FrameShown(NowMs());
  });
}

void ShutdownModStats()
{
  s_frame_hook.reset();
}

void DrawModStats(ImDrawList* draw, const PictureArea& picture)
{
  const Events::LinkStats link = Events::GetLinkStats();
  // Not the last one measured while the link is down.
  const bool measured = link.online && link.stalled_ms <= OverlayModel::WAITING_AFTER_MS;
  std::lock_guard lk(s_lock);
  s_values.Ping(NowMs(), measured ? link.round_trip_ms : -1);
  for (const ModStat& stat : s_stats)
  {
    if (const std::string text = s_values.Text(stat.kind); !text.empty())
      DrawLine(draw, picture, stat, text);
  }
}
}  // namespace Orca::UX
