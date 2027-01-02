// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <atomic>
#include <mutex>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"
#include "Core/Rollback/ReplayCache.h"
#include "Core/Rollback/PodraceReplay.h"

// What playing a replay (LinkReplay.cpp) and its controls (LinkReplayControls.cpp) share. Only
// those two include this.
namespace Rollback::LinkReplay
{
constexpr int STEP_SKIP_FRAMES = 60 * 5;  // 5 s (Left/Right)
constexpr int BIG_SKIP_FRAMES = 60 * 10;  // 10 s (J/L)
// A seek shows pictures of the way there only if it takes longer than this.
constexpr s64 SEEK_PREVIEW_AFTER_MS = 400;

constexpr std::array<double, 6> kSpeeds = {0.25, 0.5, 1.0, 2.0, 4.0, 8.0};
constexpr int kDefaultSpeedIndex = 2;  // 1.0x

struct Settings
{
  std::string path;
  int start = 0;
  int from = 0;
  int to = -1;
  // Someone is watching: keep what the controls need.
  bool view = false;
  // Stay on the last frame instead of closing.
  bool hold = false;
  // Nobody is: play ahead as fast as possible and store states for the window that is watched.
  bool prepare = false;
  // Not alone: it plays parts that the first such process shares out, and is this one of them.
  int helper = 0;
  // Another process does that for this one.
  bool follow = false;
  // The run is still going, and someone is watching it.
  bool live = false;
  // Where the processes of this replay share its states.
  std::optional<ReplayPlaces> places;
  // This PC made the states that the recording has, so they can be used (RecordedStates.h).
  bool use_recorded = false;
  // Preparing: where to put new ones for the recording, or nowhere if this is empty.
  std::string recorded_out;
};
// Nothing outside a replay.
const std::optional<Settings>& TheSettings();

s64 NowMs();
// A frame as h:mm:ss.
std::string Time(int frame);

// Normalized [0, 1] hit-test rectangle.
struct NormRect
{
  float x0 = 0, y0 = 0, x1 = 0, y1 = 0;
  bool Contains(float x, float y) const
  {
    return x1 > x0 && y1 > y0 && x >= x0 && x <= x1 && y >= y0 && y <= y1;
  }
};

enum Button
{
  PREVIOUS,  // About the middle.
  BACK,
  STEP_BACK,
  PLAY,
  STEP,
  FORWARD,
  NEXT,
  SLOWER,  // At the right.
  SPEED,
  FASTER,
  HIDE,
  CLOSE,
  BUTTONS,
};

struct BarLayout
{
  bool valid = false;
  NormRect bar{};
  NormRect track_hit{};
  float track_x0 = 0.05f;
  float track_x1 = 0.95f;
  std::array<NormRect, BUTTONS> buttons{};
  // The chapters' portraits, with the frame each goes to.
  std::vector<std::pair<NormRect, int>> faces;

  int ButtonAt(float x, float y) const
  {
    for (int i = 0; i < BUTTONS; ++i)
    {
      if (buttons[i].Contains(x, y))
        return i;
    }
    return -1;
  }
  int FaceAt(float x, float y) const
  {
    for (const auto& [face, frame] : faces)
    {
      if (face.Contains(x, y))
        return frame;
    }
    return -1;
  }
};

// Shared state between CPU thread, video thread, and platform input thread.
inline std::atomic<int> s_frame{-1};
inline std::atomic<int> s_last{-1};
inline std::atomic<int> s_target{-1};
inline std::atomic<int> s_seek_percent{0};
inline std::atomic<s64> s_seek_started_ms{0};
inline std::atomic<int> s_requested_frame{-1};
inline std::atomic<int> s_step_forward{0};
inline std::atomic<bool> s_paused{false};
inline std::atomic<int> s_speed_index{kDefaultSpeedIndex};
inline std::atomic<bool> s_mute_audio{false};
// Run flat out to the next frame boundary: the game is loading and a control is waiting.
inline std::atomic<bool> s_rush{false};
inline std::atomic<bool> s_dragging{false};
enum class Stage
{
  Playing,
  Finished,  // Held after the last frame
  Failed,    // Held where the replay stopped matching the run
};
inline std::atomic<Stage> s_stage{Stage::Playing};
// A run that's still going: nothing of it has come for a while.
inline std::atomic<bool> s_live_waiting{false};
inline std::atomic<bool> s_ui_dirty{false};
inline std::atomic<s64> s_last_activity_ms{0};
inline std::atomic<bool> s_put_away{false};  // Until someone brings the controls back.
inline std::atomic<bool> s_controls_shown{true};
inline std::atomic<float> s_picture_share{1.0f};
inline float s_controls_alpha = 0.0f;  // Video thread only.

// Pointer & drag state (guarded by s_ui_mutex).
inline std::mutex s_ui_mutex;
inline float s_pointer_x = -1.0f;
inline float s_pointer_y = -1.0f;
inline bool s_pointer_inside = false;
inline int s_drag_frame = -1;
inline BarLayout s_layout;
inline std::vector<std::pair<int, int>> s_covered;  // The parts a seek reaches quickly
inline std::string s_message;                       // What the picture is held for at the end
inline std::vector<PodraceReplay::Marker> s_markers;
inline std::vector<PodraceReplay::RoomSplit> s_rooms;

// ---- What the controls ask for (any thread) ----

void TouchActivity();
void RequestSeek(int frame);

// Where playback is, or is going.
int Destination();
void RequestRelativeSeek(int delta_frames);
void TogglePause();
void StepFrame(int delta);
void PutAway(bool away);
void AdjustSpeed(int delta);
void CycleSpeed();
void ResetSpeed();

// The frame a level jump goes to, or -1 if there is no level that way.
int LevelTarget(int direction);
void JumpLevel(int direction);

// Whether a marker is for the timeline.
bool IsShown(const PodraceReplay::Marker& m);
void AddMarkerSorted(const PodraceReplay::Marker& m);
}  // namespace Rollback::LinkReplay
