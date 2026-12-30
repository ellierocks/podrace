// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/UX/Overlay.h"

#include <algorithm>
#include <chrono>
#include <string>
#include <utility>
#include <vector>

#include <imgui.h>

#include "Core/Orca/Session/Events.h"
#include "Core/Orca/UX/Kit.h"
#include "Core/Orca/UX/ModStats.h"
#include "Core/Rollback/LinkReplay.h"
#include "VideoCommon/AsyncRequests.h"
#include "VideoCommon/OnScreenDisplay.h"
#include "VideoCommon/Present.h"

namespace Orca::UX
{
namespace
{
double NowMs()
{
  return std::chrono::duration<double, std::milli>(
             std::chrono::steady_clock::now().time_since_epoch())
      .count();
}

}  // namespace

void OverlayModel::AddNotice(std::string text, double now_ms)
{
  std::lock_guard lk(m_lock);
  m_notices.push_back({now_ms, std::move(text)});
  while (m_notices.size() > 3)
    m_notices.pop_front();
}

OverlayModel::Frame OverlayModel::View(double now_ms, int stalled_ms)
{
  std::lock_guard lk(m_lock);
  std::erase_if(m_notices, [&](const NoticeEntry& n) { return n.at + NOTICE_MS <= now_ms; });
  Frame f;
  if (stalled_ms > WAITING_AFTER_MS)
  {
    f.waiting = stalled_ms > RECONNECTING_AFTER_MS ? "Reconnecting to your friend…" :
                                                     "Waiting for your friend…";
  }
  for (const NoticeEntry& n : m_notices)
  {
    const double left = n.at + NOTICE_MS - now_ms;
    f.notices.push_back(
        {n.text, static_cast<float>(std::clamp(left / NOTICE_FADE_MS, 0.0, 1.0))});
  }
  return f;
}

namespace
{
OverlayModel s_overlay;

// The game's picture in the window (letterboxed or pillarboxed), or the whole display if the
// presenter has none.
void PictureRect(ImVec2* pic, ImVec2* pic_size)
{
  *pic = ImVec2(0, 0);
  *pic_size = ImGui::GetIO().DisplaySize;
  if (g_presenter)
  {
    const MathUtil::Rectangle<int>& r = g_presenter->GetTargetRectangle();
    if (r.GetWidth() > 0 && r.GetHeight() > 0)
    {
      *pic = ImVec2(static_cast<float>(r.left), static_cast<float>(r.top));
      *pic_size = ImVec2(static_cast<float>(r.GetWidth()), static_cast<float>(r.GetHeight()));
      // Present() draws it smaller while the replay controls show.
      const float share = Rollback::LinkReplay::PictureShare();
      const float middle = ImGui::GetIO().DisplaySize.x / 2;
      *pic = ImVec2(middle + (pic->x - middle) * share, pic->y * share);
      *pic_size = ImVec2(pic_size->x * share, pic_size->y * share);
    }
  }
}

void DrawScene()
{
  const double now = NowMs();
  const Events::LinkStats link = Events::GetLinkStats();
  const OverlayModel::Frame f = s_overlay.View(now, link.online ? link.stalled_ms : 0);
  // Load the notices' font before one needs it.
  Kit::WarmCard();
  ImVec2 pic, pic_size;
  PictureRect(&pic, &pic_size);
  const float unit = OverlayUnit(pic_size.y);
  // Nothing to draw on yet, or the window is too thin.
  if (unit <= 0 || !(pic_size.x >= 1))
    return;
  const PictureArea vis = VisiblePicture({pic.x, pic.y, pic_size.x, pic_size.y},
                                         ImGui::GetIO().DisplaySize.x, ImGui::GetIO().DisplaySize.y);
  ImDrawList* dl = ImGui::GetForegroundDrawList();
  DrawModStats(dl, {pic.x, pic.y, pic_size.x, pic_size.y});
  const float margin = 2.5f * unit;
  const float left = vis.x + margin;
  if (!f.waiting.empty())
  {
    const float top = std::max(vis.y + vis.h * 0.18f, vis.y + 1.5f * unit);
    Kit::Title(dl, ImVec2(vis.x + vis.w / 2, top), unit, f.waiting, 5.0f, Kit::Align::Centre);
  }
  if (f.notices.empty())
    return;
  // Below Dolphin's messages.
  float y = std::max(vis.y + margin, OSD::MessagesBottom() + unit);
  const float wrap =
      std::max(std::min(0.36f * pic_size.x, vis.x + vis.w - margin - left), 12.0f * unit);
  const float bottom = vis.y + vis.h - margin;
  for (const OverlayModel::Notice& n : f.notices)
  {
    if (y >= bottom)
      break;
    y = Kit::NoticeCard(dl, ImVec2(left, y), unit, n.text, wrap, n.alpha).max.y + 0.8f * unit;
  }
}

void Draw()
{
  DrawScene();
  Rollback::LinkReplay::DrawControls();
}
}  // namespace

PictureArea VisiblePicture(const PictureArea& picture, float display_w, float display_h)
{
  const float x0 = std::max(picture.x, 0.0f), y0 = std::max(picture.y, 0.0f);
  const float x1 = std::min(picture.x + picture.w, display_w);
  const float y1 = std::min(picture.y + picture.h, display_h);
  // !(>) also rejects NaN.
  if (!(x1 > x0 && y1 > y0))
    return picture;
  return {x0, y0, x1 - x0, y1 - y0};
}

float OverlayUnit(float display_height)
{
  // !(>=) also rejects NaN.
  if (!(display_height >= OVERLAY_MIN_HEIGHT))
    return 0;
  return display_height / 100;
}

void ShowNotice(std::string text)
{
  s_overlay.AddNotice(std::move(text), NowMs());
}

void ShutdownOverlay()
{
  OSD::SetHostOverlay({});
  ShutdownModStats();
}

void RepresentDuringStall(int stalled_ms)
{
  // Sessions run single core, so this presents on the CPU thread inside the stall wait, which
  // hears nothing (input, a stop) while it presents. So skip short stalls and hidden windows,
  // present ~15 times a second (4 if slow), and stop for this stall once a present takes over
  // 50 ms (vsync can hold a Metal drawable that long).
  static double s_last = 0;
  static double s_every = 66;
  static int s_stall_ms = 0;
  static bool s_off_this_stall = false;
  if (stalled_ms < s_stall_ms)
    s_off_this_stall = false;  // a new stall
  s_stall_ms = stalled_ms;
  if (s_off_this_stall || !VideoCommon::Presenter::IsSurfaceVisible() ||
      stalled_ms < OverlayModel::WAITING_AFTER_MS - 50)
  {
    return;
  }
  const double now = NowMs();
  if (now - s_last < s_every)
    return;
  AsyncRequests::GetInstance()->PushEvent([] {
    if (g_presenter)
      g_presenter->RepresentLast();
  });
  const double took = NowMs() - now;
  s_every = took > 12 ? 250 : 66;
  if (took > 50)
    s_off_this_stall = true;
  s_last = NowMs();
}

void InitOverlay()
{
  InitModStats();
  OSD::SetHostOverlay(&Draw);
}
}  // namespace Orca::UX
