// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <deque>
#include <mutex>
#include <string>
#include <vector>

// The in-game overlay: only what the game has nothing native for: "Waiting for your friend...",
// notices, and the frame rate and ping of a mod that shows them (ModStats.h). It is drawn with
// ImGui over the presented image, never into the emulated framebuffer, and writes no game state, so
// nothing in it can change emulation or desync.
namespace Orca::UX
{
// What one frame of the overlay shows. A pure state machine, so tests can drive it with a clock.
class OverlayModel
{
public:
  // How long a notice shows, and how long it fades at the end of that.
  static constexpr double NOTICE_MS = 8000;
  static constexpr double NOTICE_FADE_MS = 500;
  static constexpr int WAITING_AFTER_MS = 250;
  // A stall this long is a lost link more often than a slow frame: the line says it's coming back.
  static constexpr int RECONNECTING_AFTER_MS = 5000;

  struct Notice
  {
    std::string text;
    float alpha;
  };
  struct Frame
  {
    std::string waiting;          // empty if not shown
    std::vector<Notice> notices;  // oldest first
  };

  // A notice, such as a corrected desync. Any thread.
  void AddNotice(std::string text, double now_ms);
  // `stalled_ms`: how long the game has waited for a connected friend's input, 0 if it isn't.
  Frame View(double now_ms, int stalled_ms);

private:
  std::mutex m_lock;
  struct NoticeEntry
  {
    double at;
    std::string text;
  };
  std::deque<NoticeEntry> m_notices;
};

// Registers the overlay with the OSD layer and the session.
void InitOverlay();
void ShutdownOverlay();
// Called from the session's stall wait on the CPU thread, which blocks presenting. Once the stall
// nears 250 ms it re-presents the last frame with the overlay, about 15 times a second. Host-only.
void RepresentDuringStall(int stalled_ms);
// Shows a notice for OverlayModel::NOTICE_MS, for news the player must not miss. Any thread.
void ShowNotice(std::string text);
// The overlay's unit, 1% of the picture's height, or 0 (draw nothing) below OVERLAY_MIN_HEIGHT.
// ImGui aborts on a text size that rounds to 0 pixels, which a very short window would reach.
constexpr float OVERLAY_MIN_HEIGHT = 100;
float OverlayUnit(float display_height);
// A box on the display, in pixels.
struct PictureArea
{
  float x = 0, y = 0, w = 0, h = 0;
};
// The part of the picture inside the display: a stretched or cropped picture can extend past the
// window. Returns the whole picture if none of it is visible.
PictureArea VisiblePicture(const PictureArea& picture, float display_w, float display_h);
}  // namespace Orca::UX
