// SPDX-License-Identifier: GPL-2.0-or-later

// The controls drawn over a replay, and the pointer and keys that work them (LinkReplay.h).

#include "Core/Rollback/LinkReplay.h"

#include <algorithm>
#include <array>
#include <cfloat>
#include <cmath>
#include <string>
#include <utility>
#include <vector>

#include <fmt/format.h>
#include <imgui.h>

#include "Core/Core.h"
#include "Core/Rollback/LinkReplayState.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/ReplayArt.h"
#include "Core/System.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr s64 AUTO_HIDE_MS = 2500;

// The game's own colours: its menus' and its captions'.
constexpr u32 WHITE = 0xffffff;
constexpr u32 GREY = 0xafb1ae;
constexpr u32 BLUE = 0x007fff;
constexpr u32 CYAN = 0x00ffff;
constexpr u32 GOLD = 0xfcb400;
constexpr u32 RED = 0xff3c28;
constexpr u32 GREEN = 0x66dd72;
constexpr u32 LILAC = 0xb794f4;
constexpr u32 STEEL = 0x3c4446;  // Dexter's Diner's.
constexpr u32 READY = 0x687476;

// Everything is laid out in units, which are pixels in a window 900 high.
constexpr float ROOM = 132.0f;

float Unit(const ImVec2& size)
{
  return std::min(size.y / 900.0f, size.x / 960.0f);
}

struct Canvas
{
  ImDrawList* draw;
  ImFont* font;
  float unit;
  float alpha;

  ImU32 Colour(u32 rgb, float strength = 1) const
  {
    return IM_COL32(rgb >> 16, rgb >> 8 & 255, rgb & 255,
                    static_cast<int>(std::lround(255 * strength * alpha)));
  }
  ImVec2 At(float x, float y) const { return {x * unit, y * unit}; }
  void Rect(float x0, float y0, float x1, float y1, u32 rgb, float strength = 1) const
  {
    if (x1 > x0 && y1 > y0)
      draw->AddRectFilled(At(x0, y0), At(x1, y1), Colour(rgb, strength));
  }
  float Width(const std::string& text, float size) const
  {
    return font->CalcTextSizeA(size * unit, FLT_MAX, 0, text.c_str()).x / unit;
  }
  // The letters are about `y`. Gives where the text ends.
  float Text(float x, float y, float size, u32 rgb, const std::string& text) const
  {
    draw->AddText(font, size * unit, At(x, y - 0.455f * size), Colour(rgb), text.c_str());
    return x + Width(text, size);
  }
  float Fitting(const std::string& text, float size, float room) const
  {
    return std::max(1.0f, size * std::clamp(room / std::max(1.0f, Width(text, size)), 0.0f, 1.0f));
  }
};

enum class Sign
{
  Play,
  Pause,
  Again,
  Previous,
  Next,
};

void DrawSign(const Canvas& c, Sign sign, float x, float y, float size, u32 rgb)
{
  const float s = size / 64;
  const ImU32 colour = c.Colour(rgb);
  const auto box = [&](float x0, float x1, float half) {
    c.Rect(x + x0 * s, y - half * s, x + x1 * s, y + half * s, rgb);
  };
  switch (sign)
  {
  case Sign::Play:
    c.draw->AddTriangleFilled(c.At(x - 17 * s, y - 22 * s), c.At(x + 21 * s, y),
                              c.At(x - 17 * s, y + 22 * s), colour);
    break;
  case Sign::Pause:
    box(-18, -5, 21);
    box(5, 18, 21);
    break;
  case Sign::Next:
    c.draw->AddTriangleFilled(c.At(x - 21 * s, y - 17 * s), c.At(x + 9 * s, y),
                              c.At(x - 21 * s, y + 17 * s), colour);
    box(12, 19, 17);
    break;
  case Sign::Previous:
    // Clockwise, or the edges aren't smoothed.
    c.draw->AddTriangleFilled(c.At(x - 9 * s, y), c.At(x + 21 * s, y - 17 * s),
                              c.At(x + 21 * s, y + 17 * s), colour);
    box(-19, -12, 17);
    break;
  case Sign::Again:
  {
    constexpr float pi = 3.14159265f;
    c.draw->PathArcTo(c.At(x, y), 17 * s * c.unit, -0.25f * pi, 1.4f * pi, 32);
    c.draw->PathStroke(colour, 0, 7 * s * c.unit);
    const float ax = x + 12 * s, ay = y - 12 * s, a = 11 * s;
    c.draw->AddTriangleFilled(c.At(ax + a, ay - a), c.At(ax + a, ay + a),
                              c.At(ax - a, ay + a * 0.4f), colour);
    break;
  }
  }
}

// What something under the pointer is, above the controls. The portrait and the upper line are
// optional.
void DrawLabel(const Canvas& c, float x, float bottom, float left, float right, int level,
               const std::string& name, const std::string& first, const std::string& second)
{
  const bool face = ReplayArt::HasFace(level);
  const float inset = face ? 72.0f : 12.0f;
  float width = std::max(name.empty() ? 0.0f : c.Width(name, 28),
                         c.Width(first, 24) + (second.empty() ? 0 : 14 + c.Width(second, 20)));
  const float scale = std::clamp((right - left) / (width + inset + 14), 0.1f, 1.0f);
  const float height = (name.empty() ? 38.0f : 68.0f) * scale;
  width = (width + inset + 14) * scale;
  x = std::clamp(x - width / 2, left, std::max(left, right - width));
  const float y = bottom - 8 - height;
  c.Rect(x, y, x + width, y + height, 0, 0.8f);
  if (face)
    ReplayArt::DrawFace(c.draw, level, c.At(x + 38 * scale, y + height / 2), 58 * scale * c.unit,
                        c.alpha);
  if (!name.empty())
    c.Text(x + inset * scale, y + 21 * scale, 28 * scale, GOLD, name);
  const float line = y + (name.empty() ? 19 : 49) * scale;
  const float end = c.Text(x + inset * scale, line, 24 * scale, WHITE, first);
  c.Text(end + 14 * scale, line, 20 * scale, GREY, second);
}

// What the run was in for a while, with a portrait to go there by if there is room for one.
struct Chapter
{
  int from = 0;
  int to = 0;
  std::string name;
  int level = -1;
  NormRect face{};
};

std::vector<Chapter> FindChapters(const std::vector<PodraceReplay::Marker>& markers, int start,
                                  int last)
{
  std::vector<Chapter> chapters;
  for (const auto& m : markers)
  {
    const char* name =
        m.kind == PodraceReplay::kMarkerLevel ? PodraceReplay::Lsw1LevelName(m.value) : nullptr;
    const int frame = std::max(static_cast<int>(m.frame), start);
    if (!name || frame > last)
      continue;
    if (!chapters.empty())
    {
      if (chapters.back().name == name)
        continue;
      // A part of a replay can start in the middle of one.
      if (chapters.back().from == frame)
        chapters.pop_back();
      else
        chapters.back().to = frame;
    }
    chapters.push_back({frame, last + 1, name, m.value});
  }
  return chapters;
}

const Chapter* ChapterAt(const std::vector<Chapter>& chapters, int frame)
{
  for (const Chapter& chapter : chapters)
  {
    if (frame >= chapter.from && frame < chapter.to)
      return &chapter;
  }
  return nullptr;
}

constexpr const char* LIVE = "Live";

std::string SpeedText(int idx)
{
  const double s = kSpeeds[std::clamp(idx, 0, static_cast<int>(kSpeeds.size()) - 1)];
  if (s == 0.25)
    return "0.25x";
  if (s == 0.5)
    return "0.5x";
  return fmt::format("{}x", static_cast<int>(s));
}

std::string SplitDuration(int frames)
{
  const int f = std::max(0, frames);
  const int cs = (f % 60) * 100 / 60;
  const int secs = f / 60;
  const int mins = secs / 60;
  const int hrs = mins / 60;
  if (hrs > 0)
    return fmt::format("{}:{:02}:{:02}.{:02}", hrs, mins % 60, secs % 60, cs);
  return fmt::format("{}:{:02}.{:02}", mins, secs % 60, cs);
}

int FrameForTrackX(float x, const BarLayout& layout)
{
  const int start = TheSettings()->start;
  const int last = s_last.load();
  if (last <= start || layout.track_x1 <= layout.track_x0)
    return start;
  const float frac =
      std::clamp((x - layout.track_x0) / (layout.track_x1 - layout.track_x0), 0.0f, 1.0f);
  return std::clamp(start + static_cast<int>(std::lround(frac * (last - start))), start, last);
}

// What someone watching a run that's going sees about it.
std::string LiveWord()
{
  if (s_live_waiting.load(std::memory_order_relaxed))
    return "Waiting for the run";
  return s_target.load(std::memory_order_relaxed) >= 0 ? "Catching up" : LIVE;
}
}  // namespace

void UpdateControls(int width, int height)
{
  const int frame = s_frame.load(std::memory_order_relaxed);
  const int last = s_last.load(std::memory_order_relaxed);
  const ImVec2 size(static_cast<float>(width), static_cast<float>(height));
  if (!Enabled() || TheSettings()->prepare || frame < 0 || last < TheSettings()->start ||
      size.x < 160 || size.y < 140)
  {
    s_picture_share.store(1.0f, std::memory_order_relaxed);
    return;
  }
  bool pointed_at = false;
  {
    std::lock_guard lock(s_ui_mutex);
    pointed_at =
        s_pointer_inside && s_layout.valid && s_layout.bar.Contains(s_pointer_x, s_pointer_y);
  }
  if (TheSettings()->live)
  {
    // Only a word, over the picture.
    const bool shown =
        !s_put_away.load(std::memory_order_relaxed) &&
        (LiveWord() != LIVE ||
         NowMs() - s_last_activity_ms.load(std::memory_order_relaxed) < AUTO_HIDE_MS);
    s_controls_shown.store(shown, std::memory_order_relaxed);
    s_controls_alpha = shown ? 1.0f : 0.0f;
    return;
  }
  const s64 now = NowMs();
  const bool stays = s_paused.load(std::memory_order_relaxed) ||
                     s_target.load(std::memory_order_relaxed) >= 0 || s_dragging || pointed_at ||
                     s_stage.load(std::memory_order_relaxed) != Stage::Playing;
  static float s_alpha = 1.0f;
  static s64 s_last_ms = now;
  const float dt = std::clamp(static_cast<float>(now - s_last_ms) / 1000.0f, 0.0f, 0.1f);
  s_last_ms = now;
  if (s_put_away.load(std::memory_order_relaxed))
    s_alpha = 0.0f;
  else if (stays)
    s_alpha = 1.0f;
  else if (now - s_last_activity_ms.load(std::memory_order_relaxed) < AUTO_HIDE_MS)
    s_alpha = std::min(1.0f, s_alpha + dt / 0.12f);
  else
    s_alpha = std::max(0.0f, s_alpha - dt / 0.25f);
  const bool shown = s_alpha > 0.01f;
  if (!shown)
  {
    std::lock_guard lock(s_ui_mutex);
    s_layout.valid = false;
  }
  s_controls_shown.store(shown, std::memory_order_relaxed);
  s_controls_alpha = shown ? s_alpha : 0.0f;
  s_picture_share.store(1.0f - ROOM * Unit(size) / size.y * s_controls_alpha,
                        std::memory_order_relaxed);
}

void DrawControls()
{
  if (!Enabled() || s_controls_alpha <= 0.0f)
    return;
  const int frame = s_frame.load(std::memory_order_relaxed);
  const int last = s_last.load(std::memory_order_relaxed);
  const int start = TheSettings()->start;
  if (frame < 0 || last < start)
    return;

  const ImVec2 size = ImGui::GetIO().DisplaySize;
  if (size.x < 160 || size.y < 140)
    return;

  if (TheSettings()->live)
  {
    const Canvas c{ImGui::GetForegroundDrawList(), ReplayArt::Lettering(), Unit(size), 1.0f};
    const std::string word = LiveWord();
    const float bottom = size.y / c.unit - 20;
    c.Rect(20, bottom - 42, 44 + c.Width(word, 28), bottom, 0, 0.6f);
    c.Text(32, bottom - 21, 28, word == LIVE ? GOLD : WHITE, word);
    return;
  }

  const bool paused = s_paused.load(std::memory_order_relaxed);
  const bool seeking = s_target.load(std::memory_order_relaxed) >= 0;
  const int speed_idx = s_speed_index.load(std::memory_order_relaxed);
  const Stage stage = s_stage.load(std::memory_order_relaxed);
  const bool over = stage != Stage::Playing;
  // Where playback is going counts as where it is, so the bar answers before the picture can.
  const int destination = Destination();
  const bool has_next_level = LevelTarget(1) >= 0;
  const bool long_seek = seeking && NowMs() - s_seek_started_ms.load(std::memory_order_relaxed) >=
                                        SEEK_PREVIEW_AFTER_MS;

  float ptr_x = -1.0f;
  float ptr_y = -1.0f;
  bool ptr_in = false;
  bool dragging = false;
  int drag_frame = -1;
  std::vector<PodraceReplay::Marker> markers;
  std::vector<PodraceReplay::RoomSplit> rooms;
  std::vector<std::pair<int, int>> covered;
  std::string message;
  {
    std::lock_guard lock(s_ui_mutex);
    ptr_x = s_pointer_x;
    ptr_y = s_pointer_y;
    ptr_in = s_pointer_inside;
    dragging = s_dragging;
    drag_frame = s_drag_frame;
    markers = s_markers;
    rooms = s_rooms;
    covered = s_covered;
    if (over)
      message = s_message;
  }

  const Canvas c{ImGui::GetForegroundDrawList(), ReplayArt::Lettering(), Unit(size),
                 s_controls_alpha};
  const float w = size.x / c.unit, h = size.y / c.unit, top = h - ROOM * s_controls_alpha;
  const float bar = std::min(w - 52.0f, 1600.0f), left = (w - bar) / 2, right = left + bar;
  const float track_y = top + 54.0f, row = top + 98.0f;
  const auto norm = [&](float x0, float y0, float x1, float y1) {
    return NormRect{x0 / w, y0 / h, x1 / w, y1 / h};
  };

  BarLayout layout;
  layout.valid = true;
  layout.bar = norm(0, top, w, h + 1);
  layout.track_x0 = left / w;
  layout.track_x1 = right / w;
  layout.track_hit = norm(left - 8, track_y - 14, right + 8, track_y + 14);

  // The right side first: its words are as wide as they are, and the middle keeps clear of them.
  std::array<std::string, BUTTONS> words;
  words[BACK] = "-5s";
  words[STEP_BACK] = "-1f";
  words[STEP] = "+1f";
  words[FORWARD] = "+5s";
  words[SLOWER] = "<";
  words[SPEED] = SpeedText(speed_idx);
  words[FASTER] = ">";
  words[HIDE] = "Hide";
  words[CLOSE] = "Close";
  std::array<float, BUTTONS> middles, halves;
  float x = right;
  for (int i = CLOSE; i >= SLOWER; --i)
  {
    halves[i] = i == SPEED ? 43 : i >= HIDE ? c.Width(words[i], 28) / 2 + 9 : 19;
    middles[i] = x + (i == CLOSE ? 9 : 0) - halves[i];
    x = middles[i] - halves[i] - (i == HIDE ? 12 : 0);
  }
  constexpr std::array<float, 7> apart{-171, -114, -58, 0, 58, 114, 171};
  const float middle = std::min(w / 2, x - 200);
  for (int i = PREVIOUS; i <= NEXT; ++i)
  {
    middles[i] = middle + apart[i];
    halves[i] = 28;
  }
  for (int i = 0; i < BUTTONS; ++i)
    layout.buttons[i] = norm(middles[i] - halves[i], row - 26, middles[i] + halves[i], row + 26);

  // Portraits where they fit, but always that of the chapter that is playing.
  std::vector<Chapter> chapters = FindChapters(markers, start, last);
  const int shown =
      std::clamp(dragging && drag_frame >= start ? drag_frame : destination, start, last);
  const Chapter* playing = ChapterAt(chapters, shown);
  const float span = static_cast<float>(std::max(1, last - start));
  const auto at = [&](int f) {
    return left + bar * std::clamp(static_cast<float>(f - start) / span, 0.0f, 1.0f);
  };
  constexpr float FACE = 40.0f;
  const bool playing_face = playing && ReplayArt::HasFace(playing->level);
  const float playing_at = playing ? std::clamp(at(playing->from), left, right - FACE) : 0;
  float free_from = left;
  for (Chapter& chapter : chapters)
  {
    const float place = std::clamp(at(chapter.from), left, right - FACE);
    if (!ReplayArt::HasFace(chapter.level) || (&chapter != playing && place < free_from) ||
        (playing_face && &chapter < playing && place + FACE > playing_at))
    {
      continue;
    }
    chapter.face = norm(place, track_y - 50, place + FACE, track_y - 10);
    layout.faces.emplace_back(chapter.face, chapter.from);
    free_from = place + FACE + 2;
  }
  {
    std::lock_guard lock(s_ui_mutex);
    s_layout = layout;
  }

  const bool on_track = ptr_in && layout.track_hit.Contains(ptr_x, ptr_y);
  const int button = ptr_in && !dragging && !on_track ? layout.ButtonAt(ptr_x, ptr_y) : -1;
  const int on_face = ptr_in && !dragging && !on_track ? layout.FaceAt(ptr_x, ptr_y) : -1;
  const int pointed = dragging && drag_frame >= start ? drag_frame :
                      on_face >= 0                    ? on_face :
                      on_track                        ? FrameForTrackX(ptr_x, layout) :
                                                        -1;
  const Chapter* pointed_chapter = pointed >= 0 ? ChapterAt(chapters, pointed) : nullptr;

  // The track, in pieces that are the chapters.
  const float now_x = at(shown);
  for (size_t i = 0; i <= chapters.size(); ++i)
  {
    // Before the first there can be a little that has no name.
    const Chapter* chapter = i ? &chapters[i - 1] : nullptr;
    const float from = chapter ? at(chapter->from) : left;
    float to = chapter ? at(chapter->to) : chapters.empty() ? right : at(chapters[0].from);
    if (to - from > 6 && i < chapters.size())
      to -= 3;
    const bool lit = chapter && chapter == pointed_chapter;
    const float half = lit ? 8.0f : 5.5f;
    c.Rect(from, track_y - half, to, track_y + half, STEEL);
    // The parts a jump reaches at once.
    for (const auto& [first, end] : covered)
      c.Rect(std::max(from, at(first)), track_y - half, std::min(to, at(end)), track_y + half,
             READY);
    c.Rect(from, track_y - half, std::min(to, now_x), track_y + half, lit ? CYAN : BLUE);
  }
  for (const auto& r : rooms)
  {
    const int rf = static_cast<int>(r.start_frame);
    if (rf < start || rf > last)
      continue;
    const float rx = at(rf);
    if (r.kind == PodraceReplay::kRoomNewGame)
      c.Rect(rx - 1, track_y - 10, rx + 1, track_y + 10, GREEN);
    else if (r.kind == PodraceReplay::kRoomRunEnd)
      c.Rect(rx - 1.5f, track_y - 10, rx + 1.5f, track_y + 10, GOLD);
    else if (r.kind == PodraceReplay::kRoomSplit || r.kind == PodraceReplay::kRoomChapterEnd)
      c.Rect(rx - 0.75f, track_y - 5.5f, rx + 0.75f, track_y + 5.5f, 0, 0.7f);
  }
  for (const auto& m : markers)
  {
    const int mf = static_cast<int>(m.frame);
    if (mf < start || mf > last)
      continue;
    const float mx = at(mf);
    if (m.kind == PodraceReplay::kMarkerLoad)
      c.Rect(mx - 1, track_y + 7, mx + 1, track_y + 12, GOLD, 0.8f);
    else if (m.kind == PodraceReplay::kMarkerPause)
      c.Rect(mx - 1, track_y + 7, mx + 1, track_y + 12, LILAC, 0.8f);
    else if (m.kind == PodraceReplay::kMarkerDesync)
      c.Rect(mx - 1.5f, track_y - 10, mx + 1.5f, track_y + 10, RED);
  }
  // How far a seek has come on its way there.
  if (long_seek && !dragging && frame >= start)
    c.Rect(at(frame) - 1, track_y - 8, at(frame) + 1, track_y + 8, WHITE);
  for (const Chapter& chapter : chapters)
  {
    if (chapter.face.x1 > 0)
    {
      ReplayArt::DrawFace(c.draw, chapter.level,
                          c.At((chapter.face.x0 + chapter.face.x1) / 2 * w, track_y - 30),
                          (chapter.from == on_face ? 46 : FACE) * c.unit, c.alpha);
    }
  }
  const float stud = dragging || on_track ? 36.0f : 30.0f;
  if (!ReplayArt::DrawStud(c.draw, c.At(now_x, track_y), stud * c.unit, c.alpha))
    c.draw->AddCircleFilled(c.At(now_x, track_y), stud * 0.4f * c.unit, c.Colour(GOLD));

  // The time and where that is.
  const float space = middles[PREVIOUS] - halves[PREVIOUS] - 10 - left;
  const std::string time = Time(shown - start);
  std::string more = fmt::format("/ {}", Time(last - start));
  float end = c.Text(left, row - 13, c.Fitting(time, 32, space), WHITE, time) + 8;
  if (long_seek && !dragging)
  {
    more = fmt::format("{}%", s_seek_percent.load(std::memory_order_relaxed));
  }
  else if (paused)
  {
    const std::string exact = fmt::format("Frame {}", shown - start + 1);
    const std::string both = more + "  " + exact;
    more = end + c.Width(both, 21) <= left + space ? both : exact;
  }
  c.Text(end, row - 10.5f, c.Fitting(more, 21, left + space - end), GREY, more);
  if (const std::string where = stage == Stage::Finished ? "End of replay" :
                                playing                  ? playing->name :
                                                           "";
      !where.empty())
  {
    c.Text(left, row + 17, c.Fitting(where, 24, space), GOLD, where);
  }

  std::array<bool, BUTTONS> off{};
  off[PREVIOUS] = off[BACK] = off[STEP_BACK] = destination <= start;
  off[STEP] = over;
  off[FORWARD] = destination >= last || over;
  off[NEXT] = !has_next_level;
  off[SLOWER] = speed_idx <= 0;
  off[FASTER] = speed_idx + 1 >= static_cast<int>(kSpeeds.size());
  for (int i = 0; i < BUTTONS; ++i)
  {
    const bool lit = i == button && !off[i];
    const float grow = lit ? 1.12f : 1.0f;
    const u32 colour = off[i] ? READY : lit ? CYAN : WHITE;
    if (i == PLAY)
    {
      DrawSign(c,
               over   ? Sign::Again :
               paused ? Sign::Play :
                        Sign::Pause,
               middles[i], row, 58 * grow, over || paused ? CYAN : colour);
    }
    else if (i == PREVIOUS || i == NEXT)
    {
      DrawSign(c, i == NEXT ? Sign::Next : Sign::Previous, middles[i], row, 48 * grow, colour);
    }
    else
    {
      // Gold when it isn't as it was played.
      const bool odd = i == SPEED && speed_idx != kDefaultSpeedIndex && !lit;
      c.Text(middles[i] - c.Width(words[i], 28 * grow) / 2, row, 28 * grow, odd ? GOLD : colour,
             words[i]);
    }
  }

  if (pointed >= 0)
  {
    // The room, and whatever else happened close by.
    std::string about;
    const PodraceReplay::RoomSplit* room = nullptr;
    for (const auto& r : rooms)
    {
      if ((r.kind == PodraceReplay::kRoomSplit || r.kind == PodraceReplay::kRoomChapterEnd) &&
          static_cast<int>(r.start_frame) <= pointed &&
          (r.end_frame == 0 || pointed <= static_cast<int>(r.end_frame)))
      {
        room = &r;
      }
    }
    if (room)
    {
      // "Theed · Hangar": the chapter's name is above it already.
      constexpr std::string_view DOT = "\xc2\xb7";
      about = room->name;
      if (const size_t dot = about.find(DOT); dot != std::string::npos)
        about.erase(0, about.find_first_not_of(' ', dot + DOT.size()));
      if (room->end_frame > room->start_frame)
        about += " " + SplitDuration(static_cast<int>(room->end_frame - room->start_frame));
    }
    const int near_frames = std::max(30, (last - start) / 80);
    for (const auto& m : markers)
    {
      if (m.kind == PodraceReplay::kMarkerLevel ||
          std::abs(static_cast<int>(m.frame) - pointed) > near_frames)
      {
        continue;
      }
      about += about.empty() ? "" : "  ";
      about += m.kind == PodraceReplay::kMarkerDesync ? "Desync" :
               m.kind == PodraceReplay::kMarkerLoad   ? "Load" :
                                                        "Paused";
      break;
    }
    DrawLabel(c, at(pointed), top, left, right, pointed_chapter ? pointed_chapter->level : -1,
              pointed_chapter ? pointed_chapter->name : "", Time(pointed - start), about);
  }
  else if (button >= 0)
  {
    static constexpr std::array<std::pair<const char*, const char*>, BUTTONS> does{{
        {"Previous room", "P"},
        {"Back 5 seconds", "Left"},
        {"Back one frame", "Comma"},
        {"Pause", "Space"},
        {"Forward one frame", "Period"},
        {"Forward 5 seconds", "Right"},
        {"Next room", "N"},
        {"Slower", "Minus"},
        {"Normal speed", "0"},
        {"Faster", "Plus"},
        {"Hide until you press H", ""},
        {"Close the replay", "Esc"},
    }};
    DrawLabel(c, middles[button], top, left, right, -1, "",
              button != PLAY ? does[button].first :
              over           ? "Watch again" :
              paused         ? "Play" :
                               "Pause",
              does[button].second);
  }
  else if (!message.empty())
  {
    // What the end means.
    DrawLabel(c, w / 2, top, left, right, -1, "", message, "");
  }
}

bool PointerMove(float x, float y)
{
  if (!Enabled())
    return false;
  bool consumed = false;
  bool moved = false;
  int drag_seek_target = -1;
  {
    std::lock_guard lock(s_ui_mutex);
    const bool inside = (x >= 0.0f && x <= 1.0f && y >= 0.0f && y <= 1.0f);
    moved = inside && (!s_pointer_inside || std::fabs(x - s_pointer_x) > 0.0015f ||
                       std::fabs(y - s_pointer_y) > 0.0015f);
    s_pointer_x = x;
    s_pointer_y = y;
    s_pointer_inside = inside;
    if (s_dragging && s_layout.valid)
    {
      const int frame = FrameForTrackX(x, s_layout);
      if (std::exchange(s_drag_frame, frame) != frame)
        drag_seek_target = frame;
      consumed = true;
    }
    else if (s_layout.valid && s_layout.bar.Contains(x, y))
    {
      consumed = true;
    }
  }
  if (drag_seek_target >= 0)
    RequestSeek(drag_seek_target);
  if (moved)
    TouchActivity();
  return consumed;
}

void PointerLeave()
{
  {
    std::lock_guard lock(s_ui_mutex);
    if (!std::exchange(s_pointer_inside, false))
      return;
  }
  TouchActivity();
}

bool PointerButton(float x, float y, bool down)
{
  if (!Enabled())
    return false;
  const int frame = s_frame.load(std::memory_order_relaxed);
  const int last = s_last.load(std::memory_order_relaxed);
  if (frame < 0 || last < TheSettings()->start)
    return false;

  BarLayout layout;
  bool was_dragging = false;
  int final_drag_frame = -1;
  {
    std::lock_guard lock(s_ui_mutex);
    s_pointer_x = x;
    s_pointer_y = y;
    s_pointer_inside = (x >= 0.0f && x <= 1.0f && y >= 0.0f && y <= 1.0f);
    layout = s_layout;
    if (!down && s_dragging)
    {
      was_dragging = true;
      s_dragging = false;
      final_drag_frame = layout.valid ? FrameForTrackX(x, layout) : s_drag_frame;
      s_drag_frame = -1;
    }
  }

  if (was_dragging)
  {
    if (final_drag_frame >= 0)
      RequestSeek(final_drag_frame);
    return true;
  }

  if (!down || !layout.valid || !layout.bar.Contains(x, y))
    return false;

  TouchActivity();
  if (layout.track_hit.Contains(x, y))
  {
    const int target = FrameForTrackX(x, layout);
    {
      std::lock_guard lock(s_ui_mutex);
      s_dragging = true;
      s_drag_frame = target;
    }
    RequestSeek(target);
    return true;
  }
  if (const int chapter = layout.FaceAt(x, y); chapter >= 0)
  {
    RequestSeek(chapter);
    return true;
  }
  switch (layout.ButtonAt(x, y))
  {
  case PREVIOUS:
    JumpLevel(-1);
    break;
  case BACK:
    RequestRelativeSeek(-STEP_SKIP_FRAMES);
    break;
  case STEP_BACK:
    StepFrame(-1);
    break;
  case PLAY:
    TogglePause();
    break;
  case STEP:
    StepFrame(1);
    break;
  case FORWARD:
    RequestRelativeSeek(STEP_SKIP_FRAMES);
    break;
  case NEXT:
    JumpLevel(1);
    break;
  case SLOWER:
    AdjustSpeed(-1);
    break;
  case SPEED:
    ResetSpeed();
    break;
  case FASTER:
    AdjustSpeed(1);
    break;
  case HIDE:
    PutAway(true);
    break;
  case CLOSE:
    Core::Stop(Core::System::GetInstance());
    break;
  }
  return true;
}

bool KeyEvent(ReplayKey key, bool repeat)
{
  if (!Enabled())
    return false;
  // Nobody can pause or go back in a run that's going.
  if (Live() && key != ReplayKey::H && key != ReplayKey::Q && key != ReplayKey::Escape)
    return true;
  switch (key)
  {
  case ReplayKey::Space:
  case ReplayKey::K:
    if (!repeat)
      TogglePause();
    return true;
  case ReplayKey::Left:
    RequestRelativeSeek(-STEP_SKIP_FRAMES);
    return true;
  case ReplayKey::Right:
    RequestRelativeSeek(STEP_SKIP_FRAMES);
    return true;
  case ReplayKey::J:
    RequestRelativeSeek(-BIG_SKIP_FRAMES);
    return true;
  case ReplayKey::L:
    RequestRelativeSeek(BIG_SKIP_FRAMES);
    return true;
  case ReplayKey::Comma:
    StepFrame(-1);
    return true;
  case ReplayKey::Period:
    StepFrame(1);
    return true;
  case ReplayKey::Minus:
    if (!repeat)
      AdjustSpeed(-1);
    return true;
  case ReplayKey::Plus:
    if (!repeat)
      AdjustSpeed(1);
    return true;
  case ReplayKey::Zero:
    if (!repeat)
      ResetSpeed();
    return true;
  case ReplayKey::P:
  case ReplayKey::PageUp:
    if (!repeat)
      JumpLevel(-1);
    return true;
  case ReplayKey::N:
  case ReplayKey::PageDown:
    if (!repeat)
      JumpLevel(1);
    return true;
  case ReplayKey::Home:
    if (!repeat)
      RequestSeek(TheSettings()->start);
    return true;
  case ReplayKey::End:
    if (!repeat)
      RequestSeek(s_last.load());
    return true;
  case ReplayKey::H:
    if (!repeat)
      PutAway(!s_put_away.load());
    return true;
  case ReplayKey::Q:
  case ReplayKey::Escape:
    if (!repeat)
      Core::Stop(Core::System::GetInstance());
    return true;
  }
  return false;
}
}  // namespace Rollback::LinkReplay
