// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/LinkReplay.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <memory>
#include <mutex>
#include <numeric>
#include <optional>
#include <span>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#ifdef _WIN32
#include <Windows.h>
#else
#include <cerrno>
#include <unistd.h>
#endif

#include <fmt/format.h>
#include <imgui.h>
#include <picojson.h>
#include <xxh3.h>

#include "Common/CommonPaths.h"
#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Common/MemoryUtil.h"
#include "Common/Version.h"
#include "Core/Config/MainSettings.h"
#include "Core/Core.h"
#include "Core/CoreTiming.h"
#include "Core/HW/GCPad.h"
#include "Core/HW/Memmap.h"
#include "Core/HW/SystemTimers.h"
#include "Core/Host.h"
#include "Core/Orca/Games/Lsw1/GameMods.h"
#include "Core/Orca/Profile.h"
#include "Core/Orca/Session/Session.h"
#include "Core/Orca/UX/Overlay.h"
#include "Core/Rollback/Loopback.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/RamWatch.h"
#include "Core/Rollback/ReplayCache.h"
#include "Core/Rollback/SeekCapture.h"
#include "Core/Rollback/SessionPort.h"
#include "Core/System.h"
#include "InputCommon/ControllerEmu/ControllerEmu.h"
#include "InputCommon/InputConfig.h"
#include "VideoCommon/AsyncRequests.h"
#include "VideoCommon/Fifo.h"
#include "VideoCommon/Present.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr int CHECKSUM_EVERY = 60;
constexpr int STEP_SKIP_FRAMES = 60 * 5;  // 5 s (Left/Right)
constexpr int BIG_SKIP_FRAMES = 60 * 10;  // 10 s (J/L)
constexpr s64 AUTO_HIDE_MS = 2500;

// Stored states are this far apart, so a jump rarely has to replay more than this. A long replay
// spreads its states over at most MAX_STATES places to stay inside the disk budget.
constexpr int MIN_STATE_GAP = 60;
constexpr int MAX_STATE_GAP = 60 * 20;
constexpr int MAX_STATES = 8000;
constexpr int LEVEL_STATE_GAP = 30;
// Shorter parts of a run aren't worth another process's time to get there.
constexpr int MIN_STRETCH = 60 * 10;
// Restoring a state takes about as long as replaying this many frames.
constexpr int JUMP_WORTH = 30;

// The frames just played, for stepping back at once. The video thread keeps at most 64 of these.
constexpr std::size_t STEP_RING_SLOTS = 60;

// A picture appears one frame after it is drawn, over what the frame before left in the frame
// buffer. So this many are drawn before the one a seek goes to.
constexpr int ARRIVE_FRAMES = 3;

// While the timeline is dragged the picture comes from the nearest state. Once the pointer rests
// this long, it goes on to the exact frame.
constexpr s64 DRAG_REST_MS = 65;
// A seek shows pictures of the way there only if it takes longer than this.
constexpr s64 SEEK_PREVIEW_AFTER_MS = 400;
constexpr s64 SEEK_PREVIEW_EVERY_MS = 100;
constexpr s64 STATUS_EVERY_MS = 250;
constexpr s64 POLL_CACHE_EVERY_MS = 250;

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
  std::string cache_dir;
};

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
  const std::string view = s.prepare ? "" : Orca::GetEnv("ORCA_LINK_REPLAY_VIEW");
  s.view = !view.empty();
  s.hold = s.view && view != "close";
  s.follow = s.view && Orca::GetEnv("ORCA_LINK_REPLAY_FOLLOW") == "1";
  s.cache_dir = Orca::GetEnv("ORCA_LINK_REPLAY_CACHE");
  return s;
}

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

void Status(const std::string& word, const std::string& detail = {})
{
  picojson::object message;
  message["status"] = picojson::value(word);
  if (!detail.empty())
    message["detail"] = picojson::value(detail);
  const std::string line = fmt::format("lk {}\n", picojson::value(message).serialize());
  std::fwrite(line.data(), 1, line.size(), stdout);
  std::fflush(stdout);
}

void Report(const PodraceReplay::Marker& m)
{
  std::printf("lk {\"seen\":{\"frame\":%u,\"kind\":%u,\"flags\":%u,\"value\":%d}}\n", m.frame, m.kind,
              m.flags, m.value);
}

void Report(const PodraceReplay::RoomSplit& room)
{
  picojson::object o;
  o["start_frame"] = picojson::value(static_cast<double>(room.start_frame));
  o["end_frame"] = picojson::value(static_cast<double>(room.end_frame));
  o["level"] = picojson::value(static_cast<double>(room.level));
  o["kind"] = picojson::value(static_cast<double>(room.kind));
  o["flags"] = picojson::value(static_cast<double>(room.flags));
  o["name"] = picojson::value(room.name);
  picojson::object message;
  message["room"] = picojson::value(o);
  const std::string line = fmt::format("lk {}\n", picojson::value(message).serialize());
  std::fwrite(line.data(), 1, line.size(), stdout);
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

std::string SpeedText(int idx)
{
  const double s = kSpeeds[std::clamp(idx, 0, static_cast<int>(kSpeeds.size()) - 1)];
  if (s == 0.25)
    return "0.25x";
  if (s == 0.5)
    return "0.5x";
  return fmt::format("{}x", static_cast<int>(s));
}

// Normalized [0, 1] hit-test rectangle.
struct NormRect
{
  float x0 = 0, y0 = 0, x1 = 0, y1 = 0;
  bool Contains(float x, float y) const
  {
    return x1 > x0 && y1 > y0 && x >= x0 && x <= x1 && y >= y0 && y <= y1;
  }
};

struct BarLayout
{
  bool valid = false;
  NormRect bar{};
  NormRect track_hit{};
  float track_x0 = 0.05f;
  float track_x1 = 0.95f;
  NormRect btn_prev_level{};
  NormRect btn_back{};
  NormRect btn_step_back{};
  NormRect btn_play{};
  NormRect btn_step_fwd{};
  NormRect btn_fwd{};
  NormRect btn_next_level{};
  NormRect btn_speed_down{};
  NormRect btn_speed{};
  NormRect btn_speed_up{};
  NormRect btn_stop{};
};

// Shared state between CPU thread, video thread, and platform input thread.
std::atomic<int> s_frame{-1};
std::atomic<int> s_last{-1};
std::atomic<int> s_target{-1};
std::atomic<int> s_seek_percent{0};
std::atomic<s64> s_seek_started_ms{0};
std::atomic<int> s_requested_frame{-1};
std::atomic<int> s_step_forward{0};
std::atomic<bool> s_paused{false};
std::atomic<int> s_speed_index{kDefaultSpeedIndex};
std::atomic<bool> s_mute_audio{false};
// Run flat out to the next frame boundary: the game is loading and a control is waiting.
std::atomic<bool> s_rush{false};
std::atomic<bool> s_dragging{false};
enum class Stage
{
  Playing,
  Finished,  // Held after the last frame
  Failed,    // Held where the replay stopped matching the run
};
std::atomic<Stage> s_stage{Stage::Playing};
std::atomic<bool> s_ui_dirty{false};
std::atomic<s64> s_last_activity_ms{0};

// Pointer & drag state (guarded by s_ui_mutex).
std::mutex s_ui_mutex;
float s_pointer_x = -1.0f;
float s_pointer_y = -1.0f;
bool s_pointer_inside = false;
int s_drag_frame = -1;
BarLayout s_layout;
std::vector<std::pair<int, int>> s_covered;  // The parts a seek reaches quickly
std::string s_message;                       // What the picture is held for at the end
std::vector<PodraceReplay::Marker> s_markers;
std::vector<PodraceReplay::RoomSplit> s_rooms;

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

// CPU thread only.
bool s_show_seek_preview = false;
bool s_skip_render_frame = false;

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

// Where playback is, or is going.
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

// The frame a level jump goes to, or -1 if there is no level that way.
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

// Whether a marker is for the timeline.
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

std::string LevelAtFrame(int frame)
{
  std::lock_guard lock(s_ui_mutex);
  s32 level = -1;
  for (const auto& m : s_markers)
  {
    if (m.kind == PodraceReplay::kMarkerLevel && static_cast<int>(m.frame) <= frame)
      level = m.value;
    else if (static_cast<int>(m.frame) > frame)
      break;
  }
  if (level < 0)
    return {};
  if (const char* name = PodraceReplay::Lsw1LevelName(level))
    return name;
  return fmt::format("Level {}", level);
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

struct Stretch
{
  int from = 0;
  int to = 0;
  // GameHash of the state at `to`, or 0 at the end of the replay.
  u64 leads_to = 0;
};

struct Player
{
  ConsoleReplay console;
  std::vector<Loopback::RecordedFrame> recording;
  std::unique_ptr<RingPort> port;
  SnapshotRing ring{STEP_RING_SLOTS};
  bool ring_running = false;
  ReplayCache cache;
  std::function<GCPadStatus()> read_local_pad;
  int last = -1;
  // The frame a seek goes to. Playback holds only once it has run.
  int target = 0;
  int seek_begin = 0;
  int checked = 0;
  int last_checked_frame = -1;
  int state_gap = MIN_STATE_GAP;
  s64 next_preview_ms = 0;
  s64 next_status_ms = 0;
  s64 next_poll_ms = 0;
  s64 next_pad_poll_ms = 0;
  // Held buttons don't count as presses when the window opens or gets the focus back.
  u16 prev_pad_buttons = 0xffff;
  RamWatch watch;
  bool started = false;
  bool ended = false;
  bool seeking = false;
  bool loaded_initial_state = false;
  bool has_initial_state = false;
  bool repaired = false;
  bool seeked = false;
  bool jumped = false;
  // The last frame looked at isn't the one before this.
  bool landed = false;
  bool retried = false;
  // Preparing: the parts that are still to be played, each from a state to another.
  std::vector<std::pair<int, int>> holes;
  int seen_from = 0;
  // Preparing with helpers. The run was recorded with states in it, and this is what lies between
  // them. Each part is played by one process, and leads to the next one's state or none counts.
  std::vector<Stretch> stretches;
  std::optional<size_t> stretch;
  // What the launcher checks a run with, for a replay that doesn't have it.
  PodraceReplay::Lsw1ProgressMarkers progress_markers;
  PodraceReplay::Lsw1RoomTracker room_tracker;
  bool has_rooms = false;
  // Only where the recording doesn't have the console's clock.
  PodraceReplay::FrameClock clock;
  bool has_clock = false;
  std::string last_status;
  int running = -1;
  u64 boundary_ticks = 0;
  double applied_speed = 1.0;

  // Dragging: where the pointer is while that frame isn't shown yet, since when, and which state's
  // picture is.
  int drag_target = -1;
  s64 drag_moved_ms = 0;
  int drag_state = -1;
  bool rough = false;
  // A seek hasn't reached its frame yet.
  bool arriving = false;

  // Preparing: a state waits here until the run's next checksum says it is right.
  std::optional<std::pair<int, SeekChange>> unchecked_state;
  SeekTracker tracker;

  // Live marker discovery while playing/seeking (populates timeline for older .podrace files).
  s32 last_level = -1;
  bool last_loading = false;
  bool last_paused = false;
};

Player& ThePlayer()
{
  static Player player;
  return player;
}

// A gamepad's buttons work as controls too. A pad mapped to the keyboard doesn't: its keys would
// act twice, or act on keys that aren't controls.
void PollControllerShortcuts(Player& player)
{
  const s64 now = NowMs();
  if (!player.read_local_pad || now < player.next_pad_poll_ms)
    return;
  player.next_pad_poll_ms = now + 16;
  const bool keyboard = !ReadsLocalGameCubeAdapter() &&
                        Pad::GetConfig()->GetController(0)->GetDefaultDevice().name.find(
                            "eyboard") != std::string::npos;
  if (keyboard || !Host_RendererHasFocus())
  {
    player.prev_pad_buttons = 0xffff;
    return;
  }

  const GCPadStatus pad = player.read_local_pad();
  if (!pad.isConnected)
    return;
  const u16 pressed = pad.button & ~std::exchange(player.prev_pad_buttons, pad.button);
  if (pressed == 0)
    return;

  if (pressed & (PAD_BUTTON_A | PAD_BUTTON_START))
  {
    TogglePause();
  }
  else if (pressed & PAD_BUTTON_LEFT)
  {
    RequestRelativeSeek(-STEP_SKIP_FRAMES);
  }
  else if (pressed & PAD_BUTTON_RIGHT)
  {
    RequestRelativeSeek(STEP_SKIP_FRAMES);
  }
  else if (pressed & PAD_TRIGGER_L)
  {
    JumpLevel(-1);
  }
  else if (pressed & PAD_TRIGGER_R)
  {
    JumpLevel(1);
  }
  else if (pressed & PAD_BUTTON_X)
  {
    StepFrame(-1);
  }
  else if (pressed & PAD_BUTTON_Y)
  {
    StepFrame(1);
  }
  else if (pressed & PAD_TRIGGER_Z)
  {
    CycleSpeed();
  }
  else if (pressed & PAD_BUTTON_B)
  {
    TouchActivity();
  }
}

// Takes in what the process playing ahead stored, for seeks and the timeline.
void PollCache(Player& player)
{
  player.next_poll_ms = NowMs() + POLL_CACHE_EVERY_MS;
  player.cache.Poll();
  for (const auto& m : player.cache.Markers())
    AddMarkerSorted(m);
  if (!player.has_rooms)
  {
    if (auto rooms = player.cache.Rooms(); !rooms.empty())
    {
      std::ranges::sort(rooms, {}, &PodraceReplay::RoomSplit::start_frame);
      std::lock_guard lock(s_ui_mutex);
      if (rooms.size() != s_rooms.size())
      {
        s_rooms = std::move(rooms);
        s_ui_dirty.store(true, std::memory_order_relaxed);
      }
    }
  }
  auto covered = player.cache.Covered(player.state_gap + JUMP_WORTH);
  std::lock_guard lock(s_ui_mutex);
  if (covered == s_covered)
    return;
  s_covered = std::move(covered);
  s_ui_dirty.store(true, std::memory_order_relaxed);
}

// Not through the C library: a read waiting there holds a lock that exiting needs too, so a process
// that was done would stay until its viewer closed.
void WaitForStdinToClose()
{
  char buffer[64];
#ifdef _WIN32
  DWORD got = 0;
  while (ReadFile(GetStdHandle(STD_INPUT_HANDLE), buffer, sizeof(buffer), &got, nullptr) && got > 0)
  {
  }
#else
  ssize_t got;
  do
  {
    got = read(STDIN_FILENO, buffer, sizeof(buffer));
  } while (got > 0 || (got < 0 && errno == EINTR));
#endif
}

void ReportFound(const Player& player)
{
  for (const auto& m : player.cache.Markers())
  {
    if (m.kind != PodraceReplay::kMarkerSeen && m.kind != PodraceReplay::kMarkerStretch)
      Report(m);
  }
  for (const auto& room : player.cache.Rooms())
    Report(room);
  std::fflush(stdout);
}

// Lists the parts that preparing hasn't played yet, and tells the launcher what it found in the
// rest. States alone don't say so: a recorded run has them at its levels, and a viewing leaves some
// too.
void FindHoles(Player& player)
{
  player.holes = player.cache.Unseen(player.last + 1);
  ReportFound(player);
}

// How many processes may share the work with this one. Each keeps a core and a bit busy, and takes
// half a gigabyte or so.
int HelpersWanted()
{
  const int allowed = std::atoi(Orca::GetEnv("ORCA_LINK_REPLAY_HELPERS").c_str());
  const int cores = static_cast<int>(std::thread::hardware_concurrency()) / 4;
  const int memory = static_cast<int>(Common::MemPhysical() / (5ull << 30));
  return std::clamp(std::min({allowed, cores, memory}), 0, ReplayCache::kMaxHelpers);
}

// Splits a run at the states that were stored while it was recorded, if there are any and other
// processes to share it with.
void FindStretches(Player& player)
{
  const Settings& s = *TheSettings();
  const int helpers = s.helper ? 0 : HelpersWanted();
  if (!player.cache.WritesFile() || (helpers == 0 && !s.helper) ||
      player.cache.CompleteTo().value_or(-1) >= player.last)
  {
    return;
  }
  std::vector<Stretch> stretches(1);
  for (const auto& [frame, game] : player.cache.Starts())
  {
    if (frame - stretches.back().from < MIN_STRETCH || player.last - frame < MIN_STRETCH)
      continue;
    stretches.back().to = frame;
    stretches.back().leads_to = game;
    stretches.push_back({frame});
  }
  stretches.back().to = player.last + 1;
  if (stretches.size() < 2)
    return;
  player.stretches = std::move(stretches);
  // Whoever stored those states noted these in the recording too.
  player.has_rooms = player.has_clock = true;
  if (s.helper)
    return;
  player.cache.MakeRoomForHelpers(true);
  player.cache.ForgetClaims(true);
  std::printf("lk {\"helpers\":%d}\n",
              std::min(helpers, static_cast<int>(player.stretches.size()) - 1));
  std::fflush(stdout);
}

// How many frames have been played by all processes together.
int SeenFrames(const Player& player)
{
  std::vector<std::pair<int, int>> seen{{player.seen_from, player.running + 1}};
  for (const auto& m : player.cache.Markers())
  {
    if (m.kind == PodraceReplay::kMarkerSeen)
      seen.emplace_back(static_cast<int>(m.frame), m.value);
  }
  std::ranges::sort(seen);
  int at = 0;
  int count = 0;
  for (const auto& [from, to] : seen)
  {
    count += std::max(0, to - std::max(from, at));
    at = std::max(at, to);
  }
  return count;
}

// Preparing has played all from the last state it passed to this one.
void NoteSeen(Player& player, int state_frame)
{
  if (!TheSettings()->prepare || state_frame <= player.seen_from)
    return;
  player.cache.StoreMarker({static_cast<u32>(player.seen_from), PodraceReplay::kMarkerSeen, 0,
                            state_frame});
  player.seen_from = state_frame;
}

void Start(Core::System& system, Player& player)
{
  const Settings& s = *TheSettings();
  player.started = true;
  auto loaded = PodraceReplay::Load(s.path);
  player.console = std::move(loaded.console);
  ConsoleReplay::SetPlaying(!player.console.Empty());
  player.recording = std::move(loaded.frames);
  player.repaired = std::ranges::any_of(loaded.markers, [](const auto& marker) {
    return marker.kind == PodraceReplay::kMarkerDesync;
  });
  player.has_rooms = !loaded.rooms.empty();
  player.has_clock = !player.console.Empty() ||
                     std::ranges::any_of(loaded.markers, [](const auto& marker) {
                       return marker.kind == PodraceReplay::kMarkerClock;
                     });
  player.ring.Reset(system);
  if (player.recording.empty())
  {
    ERROR_LOG_FMT(ROLLBACK, "Replay: no usable recording in {}", s.path);
    player.ended = true;
    Status("ended", loaded.error.empty() ?
                        "the replay file is missing or damaged" :
                        fmt::format("couldn't play this replay: {}", loaded.error));
    Core::QueueHostJob([](Core::System& host_system) { Core::Stop(host_system); });
    return;
  }
  if (loaded.initial_state.has_value())
  {
    if (!player.ring.RestoreImage(system, *loaded.initial_state))
    {
      ERROR_LOG_FMT(ROLLBACK, "Replay: couldn't load starting state from {}", s.path);
      player.ended = true;
      Status("ended",
             "couldn't load this replay's starting state (it may be from another Podrace version)");
      Core::QueueHostJob([](Core::System& host_system) { Core::Stop(host_system); });
      return;
    }
    player.loaded_initial_state = true;
    player.has_initial_state = true;
  }
  const int last = static_cast<int>(player.recording.size()) - 1;
  player.last = s.to >= 0 ? std::min(s.to, last) : last;
  player.target = s.prepare ? player.last : std::clamp(s.from, 0, player.last);
  player.state_gap = std::clamp(player.last / MAX_STATES, MIN_STATE_GAP, MAX_STATE_GAP);
  player.seeked = s.from > 0 || s.start > 0;
  player.port = std::make_unique<RingPort>(system, 0, false, CHECKSUM_EVERY);

  {
    std::lock_guard lock(s_ui_mutex);
    s_markers = loaded.markers;
    std::erase_if(s_markers, std::not_fn(IsShown));
    s_rooms = loaded.rooms;
  }
  if (const std::string out = Orca::GetEnv("ORCA_LINK_WATCH_OUT"); !out.empty())
  {
    player.watch.Open(Orca::GetEnv("ORCA_LINK_WATCH"), out);
  }
  else
  {
    const std::string dir =
        s.cache_dir.empty() ? File::GetUserPath(D_CACHE_IDX) + "ReplaySeek" : s.cache_dir;
    player.cache.Init(s.path, dir, CacheCompatHash(system, player.loaded_initial_state),
                      s.follow ? ReplayCache::Role::Follow :
                      s.helper ? ReplayCache::Role::Help :
                                 ReplayCache::Role::Write,
                      ReplayCache::kDefaultRamBudget, ReplayCache::kDefaultDiskBudget, s.helper);
    PollCache(player);
    if (s.prepare)
    {
      FindHoles(player);
      FindStretches(player);
    }
  }

  // The frame meter is for playing. Here it would measure the pauses and seeks.
  Orca::UX::SetPerf(Orca::UX::Perf::Off);
  if (s.prepare)
  {
    // The launcher holds the other end, so this also closes when the launcher does.
    std::thread([] {
      WaitForStdinToClose();
      Core::QueueHostJob([](Core::System& host_system) { Core::Stop(host_system); });
    }).detach();
  }
  s_last.store(player.last, std::memory_order_relaxed);
  s_seek_started_ms.store(NowMs(), std::memory_order_relaxed);
  TouchActivity();
  NOTICE_LOG_FMT(ROLLBACK, "Replay: {} frames from {}, from frame {}{}, {} stored states",
                 player.recording.size(), s.path, s.from,
                 s.to >= 0 ? fmt::format(" to {}", s.to) : "", player.cache.Count());
}

void End(Core::System& system, Player& player, const std::string& reason, bool error)
{
  player.ended = true;
  ConsoleReplay::SetPlaying(false);
  s_frame.store(-1, std::memory_order_relaxed);
  s_target.store(-1, std::memory_order_relaxed);
  s_mute_audio.store(false, std::memory_order_relaxed);
  s_rush.store(false, std::memory_order_relaxed);
  s_show_seek_preview = false;
  s_skip_render_frame = false;
  system.GetCoreTiming().SetReplaySpeed(0.0);
  NOTICE_LOG_FMT(ROLLBACK, "Replay: ended at frame {} ({}): {} checksums matched, seeked={}",
                 player.running, reason, player.checked, player.seeked);
  player.watch.Close();
  player.tracker.Reset(system);
  player.cache.Close();
  player.ring.Reset(system);
  if (player.port)
  {
    player.port->SetCatchingUp(false);
    player.port.reset();
  }
  Status("ended", reason);
  if (error)
    Core::DisplayMessage(fmt::format("Replay stopped: {}", reason), 10000);
  Core::QueueHostJob([](Core::System& host_system) { Core::Stop(host_system); });
}

// Notes what the launcher checks a run with.
void SeeProgress(Player& player, int frame, const PodraceReplay::Lsw1Progress& progress)
{
  std::vector<PodraceReplay::Marker> markers;
  std::vector<PodraceReplay::RoomSplit> rooms;
  player.progress_markers.Update(static_cast<u32>(frame), progress, &markers);
  if (!player.has_rooms)
  {
    player.room_tracker.Update(static_cast<u32>(frame), progress, &rooms);
    if (frame == player.last)
      player.room_tracker.Finish(static_cast<u32>(frame + 1), &rooms);
  }
  if (!player.has_clock)
  {
    const bool exact = !markers.empty() || !rooms.empty() || frame == player.last;
    player.clock.Update(static_cast<u32>(frame), progress, exact, &markers);
  }
  for (const auto& m : markers)
  {
    player.cache.StoreMarker(m);
    Report(m);
  }
  for (const auto& room : rooms)
  {
    player.cache.StoreRoom(room);
    Report(room);
  }
}

void SampleLiveMarkers(Core::System& system, Player& player, int frame, bool* level_changed)
{
  *level_changed = false;
  const auto prog = PodraceReplay::ReadLsw1Progress(system);
  if (!prog)
    return;
  if (player.landed && player.stretch)
  {
    // Whoever plays the part before this one notes what changes here.
    std::vector<PodraceReplay::Marker> known;
    player.progress_markers.Reset();
    player.progress_markers.Update(static_cast<u32>(frame), *prog, &known);
  }
  else if (TheSettings()->prepare)
  {
    SeeProgress(player, frame, *prog);
  }
  const bool loading = prog->pending >= 0;
  if (std::exchange(player.landed, false))
  {
    // Nothing happens here just because it differs from where the jump began. Whoever stored this
    // state noted what does.
    player.last_level = prog->level;
    player.last_loading = loading;
    player.last_paused = prog->paused;
    return;
  }
  if (prog->level >= 0 && prog->level != player.last_level)
  {
    player.last_level = prog->level;
    *level_changed = true;
    const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerLevel, 0,
                                  prog->level};
    AddMarkerSorted(m);
    if (!player.watch.IsOpen())
      player.cache.StoreMarker(m);
    if (TheSettings()->prepare)
      Report(m);
  }
  if (loading != player.last_loading)
  {
    player.last_loading = loading;
    if (loading)
    {
      const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerLoad, 1,
                                    prog->pending};
      AddMarkerSorted(m);
      if (!player.watch.IsOpen())
        player.cache.StoreMarker(m);
    }
  }
  if (prog->paused != player.last_paused)
  {
    player.last_paused = prog->paused;
    if (prog->paused)
    {
      const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerPause, 1, 0};
      AddMarkerSorted(m);
      if (!player.watch.IsOpen())
        player.cache.StoreMarker(m);
    }
  }
}

// Why reaching the end doesn't show that the inputs alone gave the whole run, or null if it does.
const char* Doubt(const Player& player)
{
  if (player.repaired)
    return "games repaired";
  if (player.seeked)
    return "seeked";
  if (player.has_initial_state)
    return "starts from a saved state";
  if (player.console.Differs())
    return "differs from the console";
  if (player.checked == 0)
    return "nothing to check against";
  return nullptr;
}

const char* DoubtText(const Player& player)
{
  if (player.repaired)
    return "the games were matched again during this run";
  if (player.seeked)
    return "only a viewing without jumps checks the whole run";
  if (player.has_initial_state)
    return "this recording starts from a saved state";
  if (player.console.Differs())
    return "it differs from what the console recorded";
  return "this recording has nothing to check against";
}

// Whether the picture stands still until someone does something.
bool Held()
{
  return s_paused.load() || s_dragging.load() || s_stage.load() != Stage::Playing;
}

void ReportStatus(Player& player, const std::string& word, const std::string& detail = {})
{
  if (word == player.last_status && detail.empty())
    return;
  player.last_status = word;
  Status(word, detail);
}

double Speed()
{
  return kSpeeds[s_speed_index.load(std::memory_order_relaxed)];
}

// Sound follows the speed as a tape does. Past these speeds it is only noise.
bool TooFastOrSlowToHear()
{
  return Speed() < 0.5 || Speed() > 2.0;
}

void ApplySpeed(Core::System& system, Player& player)
{
  const double speed = Speed();
  if (std::exchange(player.applied_speed, speed) != speed)
    system.GetCoreTiming().SetReplaySpeed(speed);
}

// Draws the last picture again with the controls as they are now.
void Redraw()
{
  s_ui_dirty.store(false, std::memory_order_relaxed);
  AsyncRequests::GetInstance()->PushEvent([] {
    if (g_presenter)
      g_presenter->RepresentLast();
  });
}

void UpdateSeek(Player& player, int frame, bool new_target)
{
  const s64 now = NowMs();
  const bool seeking = frame < player.target;
  if (seeking != player.seeking)
  {
    player.seeking = seeking;
    player.port->SetCatchingUp(seeking);
  }
  s_target.store(seeking && !player.rough ? player.target : -1, std::memory_order_relaxed);
  s_show_seek_preview = false;
  s_skip_render_frame = false;

  s_mute_audio.store(seeking || Held() || TooFastOrSlowToHear(), std::memory_order_relaxed);
  if (new_target)
    player.arriving = true;
  if (!seeking)
  {
    if (std::exchange(player.arriving, false))
    {
      NOTICE_LOG_FMT(ROLLBACK, "Replay: at frame {} in {} ms, {} of them replayed", frame,
                     now - s_seek_started_ms.load(std::memory_order_relaxed),
                     new_target ? 0 : frame - player.seek_begin);
    }
    if (!s_dragging.load())
      ReportStatus(player, s_paused.load() ? "paused" : "playing");
    if (Speed() > 1.0 && frame > player.target)
      s_skip_render_frame = frame % std::lround(Speed()) != 0;
    return;
  }

  if (new_target)
  {
    player.seek_begin = frame;
    player.next_preview_ms = now + SEEK_PREVIEW_AFTER_MS;
    player.next_status_ms = now;
  }
  player.seek_begin = std::min(player.seek_begin, frame);
  const int length = std::max(1, player.target - player.seek_begin);
  s_seek_percent.store(static_cast<int>(100LL * (frame - player.seek_begin) / length),
                       std::memory_order_relaxed);
  if (TheSettings()->prepare && now >= player.next_status_ms)
  {
    player.next_status_ms = now + STATUS_EVERY_MS;
    ReportStatus(player, "seeking",
                 player.stretches.empty() ?
                     fmt::format("{}/{}/{}", player.seek_begin, frame, player.target) :
                     fmt::format("0/{}/{}", SeenFrames(player), player.target));
  }
  if (TheSettings()->prepare)
    return;
  if (frame > player.target - ARRIVE_FRAMES)
  {
    // The picture that stays on screen builds on the ones before it.
    s_show_seek_preview = true;
  }
  else if (now >= player.next_preview_ms)
  {
    s_show_seek_preview = true;
    player.next_preview_ms = now + SEEK_PREVIEW_EVERY_MS;
  }
  else if (s_ui_dirty.load(std::memory_order_relaxed))
  {
    Redraw();
  }
}

// Goes to the last usable state at or before `limit`. False if there is none.
bool Jump(Core::System& system, Player& player, int limit, int* frame)
{
  player.unchecked_state.reset();
  player.tracker.Reset(system);
  while (const auto best = player.cache.Nearest(limit))
  {
    const Rollback::MachineImage* image = player.cache.Load(*best);
    if (!image)
      continue;
    player.ring_running = false;
    if (!player.ring.RestoreImage(system, *image))
      return false;
    *frame = *best;
    player.last_checked_frame = -1;
    player.jumped = player.landed = true;
    player.seen_from = *best;
    player.clock.Jumped();
    return true;
  }
  return false;
}

// Goes to the start of the next part to play. True if it is elsewhere.
bool NextHole(Core::System& system, Player& player, int* frame)
{
  const int from = player.holes.front().first;
  return from > *frame && Jump(system, player, from, frame);
}

enum class Next
{
  Play,
  // Every part was played, and each led to exactly the state that the next began from. So together
  // they are the same as one that was played from the start.
  Done,
  // One of them didn't, or no longer matched the recording.
  Failed,
  // This helper isn't needed any more.
  Leave,
};

// Goes to the start of a part that nobody plays yet, or to where it was left. The first process
// waits here for the others at the end.
Next NextStretch(Core::System& system, Player& player, int* frame)
{
  const bool helper = TheSettings()->helper != 0;
  player.stretch.reset();
  bool alone = false;
  while (Core::GetState(system) != Core::State::Stopping)
  {
    player.cache.Poll();
    if (player.cache.Starts().empty())
      return helper ? Next::Leave : Next::Failed;
    std::vector<std::pair<int, int>> seen;
    std::vector<size_t> left(player.stretches.size());
    std::iota(left.begin(), left.end(), size_t{0});
    for (const auto& m : player.cache.Markers())
    {
      const int from = static_cast<int>(m.frame);
      if (m.kind == PodraceReplay::kMarkerSeen)
        seen.emplace_back(from, m.value);
      if (m.kind != PodraceReplay::kMarkerStretch)
        continue;
      if (m.flags == 0)
        return helper ? Next::Leave : Next::Failed;
      std::erase_if(left, [&](size_t i) {
        return player.stretches[i].from == from && player.stretches[i].to == m.value;
      });
    }
    if (left.empty())
      return helper ? Next::Leave : Next::Done;

    // The longest first, so nobody is left with one at the end. The very first can only start from
    // the game's own start until it has a state there, so it is for the first process.
    std::ranges::sort(left, std::greater{}, [&](size_t i) {
      const auto& [from, to, leads_to] = player.stretches[i];
      return from == 0 ? player.last + 1 : to - from;
    });
    for (const size_t i : left)
    {
      const auto& [from, to, leads_to] = player.stretches[i];
      if ((helper && from == 0) || (!player.cache.Claim(from) && !alone))
        continue;
      // An earlier preparing may have played some of it.
      std::ranges::sort(seen);
      int at = from;
      for (const auto& [first, end] : seen)
      {
        if (first <= at)
          at = std::max(at, end);
      }
      at = player.cache.Nearest(std::min(at, to - 1)).value_or(0);
      if (at != *frame && (at < from || !Jump(system, player, at, frame) || *frame < from))
        return Next::Failed;
      player.seen_from = *frame;
      player.stretch = i;
      return Next::Play;
    }
    if (helper)
      return Next::Leave;
    // Another process plays the rest. If it stopped halfway, this one takes over.
    alone = !player.cache.HasHelper();
    std::this_thread::sleep_for(std::chrono::milliseconds(20));
  }
  return Next::Leave;
}

// Notes whether this part led to exactly the state that the next one starts from: every byte of the
// game's memory and hardware (GameHash).
void EndStretch(Core::System& system, Player& player, int frame, bool matches)
{
  const auto [from, to, leads_to] = player.stretches[*player.stretch];
  if (matches && leads_to != 0)
  {
    Rollback::MachineImage image;
    matches = CaptureSeekImage(system, &image) && GameHash(image) == leads_to;
  }
  if (matches)
  {
    if (player.unchecked_state)
    {
      player.cache.Store(player.unchecked_state->first, std::move(player.unchecked_state->second));
      NoteSeen(player, player.unchecked_state->first);
    }
    NoteSeen(player, frame);
  }
  else
  {
    WARN_LOG_FMT(ROLLBACK, "Replay: frames {} to {} don't lead to the state stored there", from,
                 frame);
    player.tracker.Reset(system);
  }
  player.unchecked_state.reset();
  player.cache.StoreMarker({static_cast<u32>(from), PodraceReplay::kMarkerStretch,
                            static_cast<u8>(matches ? 1 : 0), to});
  player.stretch.reset();
}

// Moves to `requested`, or as near before it as there is a state. The frames between run unseen.
bool Seek(Core::System& system, Player& player, int requested, int* frame, bool* moved)
{
  s_stage.store(Stage::Playing, std::memory_order_relaxed);
  // Already on screen, unless the seek before this one was still on its way.
  if (requested == player.running && *frame == player.running + 1 &&
      player.target <= player.running)
  {
    player.target = requested;
    return true;
  }
  player.seeked = true;

  if (player.rough)
  {
    // Don't show an older picture on the way to a later one. The pointer may not even be moving:
    // each click on the timeline starts like this.
    const auto best = player.cache.Nearest(requested);
    if (requested >= *frame && (!best || *best <= *frame + JUMP_WORTH))
    {
      player.target = std::min(player.target, requested);
      return true;
    }
    if (!Jump(system, player, requested, frame))
      return requested >= *frame;
    player.target = std::min(*frame + ARRIVE_FRAMES - 1, player.last);
    *moved = true;
    return true;
  }

  player.target = requested;
  if (requested < *frame && player.ring_running && player.ring.Has(requested) &&
      player.ring.Load(system, requested))
  {
    player.landed = true;
    player.last_checked_frame = -1;
    *frame = requested;
    *moved = true;
    return true;
  }
  // Forcing an undo window before a paused click can skip the only state in a level.
  const auto best = player.cache.Nearest(requested);
  if (requested >= *frame && (!best || *best <= *frame + JUMP_WORTH))
    return true;
  if (Jump(system, player, requested, frame))
  {
    *moved = true;
    return true;
  }
  return requested >= *frame;
}

// Preparing: some part didn't fit the others, so none of the stored states can be trusted. Plays
// all from the start, as a replay without them. Returns the frame to go to.
int PlayAlone(Core::System& system, Player& player)
{
  WARN_LOG_FMT(ROLLBACK, "Replay: the parts don't fit together. Playing it all from the start");
  player.stretches.clear();
  player.stretch.reset();
  player.unchecked_state.reset();
  player.tracker.Reset(system);
  player.cache.Distrust();
  player.cache.ForgetClaims(false);
  player.cache.MakeRoomForHelpers(false);
  player.holes = {{0, player.last + 1}};
  // Nothing before this counts, and what is wrong from here on is so in the recording itself.
  player.checked = 0;
  player.retried = true;
  return player.last;
}

// The frame to go to now, or -1. While the timeline is dragged, first the nearest state, then,
// once the pointer rests, the frame itself.
int TakeRequest(Player& player)
{
  const int requested = s_requested_frame.exchange(-1, std::memory_order_acq_rel);
  player.rough = false;
  if (!s_dragging.load())
  {
    player.drag_target = player.drag_state = -1;
    return requested;
  }
  const s64 now = NowMs();
  if (requested >= 0)
  {
    player.drag_target = requested;
    player.drag_moved_ms = now;
    const int state = player.cache.Nearest(requested).value_or(-1);
    if (std::exchange(player.drag_state, state) == state)
      return -1;
    player.rough = true;
    return requested;
  }
  if (player.drag_target >= 0 && now - player.drag_moved_ms >= DRAG_REST_MS)
  {
    // Going on from here leaves that state's picture.
    player.drag_state = -1;
    return std::exchange(player.drag_target, -1);
  }
  return -1;
}

// Waits, on the CPU thread, until a control changes something. Only the controls are redrawn.
void Hold(Core::System& system, Player& player)
{
  s_mute_audio.store(true, std::memory_order_relaxed);
  Redraw();
  s64 last_draw = NowMs();
  while (Core::GetState(system) != Core::State::Stopping && Held() &&
         s_requested_frame.load(std::memory_order_acquire) < 0 &&
         s_step_forward.load(std::memory_order_relaxed) <= 0)
  {
    const s64 now = NowMs();
    if (player.drag_target >= 0 && now - player.drag_moved_ms >= DRAG_REST_MS)
      break;
    PollControllerShortcuts(player);
    if (now >= player.next_poll_ms)
      PollCache(player);
    if (s_ui_dirty.load(std::memory_order_relaxed) && now - last_draw >= 8)
    {
      Redraw();
      last_draw = now;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(2));
  }
}

// Whether the game's memory is what the run had at this frame, where the recording says. Frame 0
// is skipped, as the session that recorded it did.
bool MatchesRun(Core::System& system, Player& player, int frame, std::string* why)
{
  const u64 expected = player.recording[frame].checksum;
  if (frame == 0 || expected == 0 || player.last_checked_frame == frame)
    return true;
  auto& memory = system.GetMemory();
  const std::span<const u8> mem2 =
      memory.GetEXRAM() ? std::span<const u8>(memory.GetEXRAM(), memory.GetExRamSize()) :
                          std::span<const u8>{};
  const u64 actual = RamChecksum({memory.GetRAM(), memory.GetRamSize()}, mem2);
  if (actual != expected)
  {
    *why = fmt::format("it no longer matches the run (Desync at frame {}: {:016x} here, {:016x} "
                       "there)",
                       frame, actual, expected);
    return false;
  }
  player.last_checked_frame = frame;
  ++player.checked;
  if (player.unchecked_state)
  {
    player.cache.Store(player.unchecked_state->first, std::move(player.unchecked_state->second));
    NoteSeen(player, player.unchecked_state->first);
    player.unchecked_state.reset();
  }
  return true;
}

// A console's run has samples of the game instead of checksums. A difference is shown and marked, and
// the rest can still be watched, but it is never verified after that.
void ApplyConsole(Core::System& system, Player& player, int frame)
{
  if (player.console.Empty())
    return;
  std::string why;
  switch (player.console.Check(system, static_cast<u32>(frame), &why))
  {
  case ConsoleReplay::Sampled::Match:
    ++player.checked;
    break;
  case ConsoleReplay::Sampled::FirstDifference:
    WARN_LOG_FMT(ROLLBACK, "Replay: {}", why);
    if (TheSettings()->prepare)
    {
      // Kept, as whoever goes on from here later won't find it again.
      const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerDesync, 0, 0};
      player.cache.StoreMarker(m);
      Report(m);
    }
    AddMarkerSorted(
        PodraceReplay::Marker{static_cast<u32>(frame), PodraceReplay::kMarkerDesync, 0, 0});
    Core::DisplayMessage(why, 10000);
    break;
  case ConsoleReplay::Sampled::Nothing:
    break;
  }
  player.console.Apply(system, static_cast<u32>(frame));
}

// Stores a state to seek to, where the replay has none nearby.
void StoreState(Core::System& system, Player& player, int frame, bool level_changed)
{
  const Settings& s = *TheSettings();
  if ((!s.view && !s.prepare) || player.watch.IsOpen())
    return;
  const auto nearest = player.cache.Nearest(frame);
  if (player.unchecked_state)
  {
    // Some old recordings have no checksums.
    if (frame < player.unchecked_state->first + CHECKSUM_EVERY * 2)
      return;
    player.cache.Store(player.unchecked_state->first, std::move(player.unchecked_state->second));
    NoteSeen(player, player.unchecked_state->first);
    player.unchecked_state.reset();
  }
  int gap = level_changed ? LEVEL_STATE_GAP : player.state_gap;
  // The copy costs a moment, which shows at normal speed. Leave it to the process playing ahead.
  if (s.follow && !player.seeking)
    gap = player.state_gap * 4;
  // Past this part's share of the disk budget, spread the rest out.
  if (player.stretch)
  {
    if (player.cache.FileBytes() > player.cache.FileBudget() * 3 / 4)
      gap *= 4;
  }
  else if (s.prepare && player.cache.FileBytes() >
                            ReplayCache::kDefaultDiskBudget / 8 +
                                ReplayCache::kDefaultDiskBudget * 7 / 8 * frame / (player.last + 1))
  {
    gap *= 4;
  }
  if (nearest && frame - *nearest < gap)
    return;
  SeekChange change = player.cache.TakeSpare();
  if (!s.prepare)
  {
    if (CaptureSeekImage(system, &change.image))
      player.cache.StoreAsync(frame, std::move(change.image));
    return;
  }
  if (!player.tracker.Capture(system, &change))
    return;
  if (frame > 0)
    player.unchecked_state.emplace(frame, std::move(change));
  else
    player.cache.Store(frame, std::move(change));
}

// Keeps the last frames for stepping back, whenever they are likely to be wanted.
void StoreStep(Core::System& system, Player& player, int frame)
{
  if (!TheSettings()->view || player.watch.IsOpen() || player.rough)
    return;
  const bool wanted = player.seeking ? player.target - frame < static_cast<int>(STEP_RING_SLOTS) &&
                                           s_paused.load() :
                                       Speed() <= 1.0 || s_paused.load();
  if (wanted)
    player.ring.Save(system, frame);
  else if (player.ring_running)
    player.ring.Pause(system);
  player.ring_running = wanted;
}
}  // namespace

u64 CacheCompatHash(Core::System& system, bool has_initial_state)
{
  // The launcher takes these from the replay, but another launcher version, or someone starting the
  // emulator by hand, can choose differently for the same file.
  std::string codes;
  if (const std::string file = Orca::LinkCodesFile(); !file.empty())
    File::ReadFileToString(file, codes);
  const std::string key = fmt::format(
      "v3|{}|dc={}|fl={}|quick={}|quiet={}|disc={}|init={}|tags={}{}|{}|{}|codes={:016x}{}",
      Common::GetScmRevGitStr(), system.IsDualCoreMode() ? 1 : 0,
      Config::Get(Config::MAIN_FAST_DISC_SPEED) ? 1 : 0, Orca::QuickLoads() ? 1 : 0,
      Orca::QuietLoads() ? 1 : 0,
      Orca::OldDiscTiming(), has_initial_state ? 1 : 0, Orca::OldNametags() ? "old-" : "",
      Orca::GetEnv("ORCA_NAMEPLATES"),
      Orca::GetEnv("ORCA_NAME_P1"), Orca::GetEnv("ORCA_NAME_P2"),
      XXH3_64bits(codes.data(), codes.size()), Orca::Lsw1::GameMods::Key());
  return XXH3_64bits(key.data(), key.size());
}

bool Enabled()
{
  return TheSettings().has_value();
}

const std::optional<ConsoleReplay::StartingSave>& StartingConsoleSave()
{
  static const std::optional<ConsoleReplay::StartingSave> save =
      []() -> std::optional<ConsoleReplay::StartingSave> {
    const auto& settings = TheSettings();
    if (!settings)
      return std::nullopt;
    return PodraceReplay::LoadConsoleSave(settings->path);
  }();
  return save;
}

bool ShowSeekPreview()
{
  return s_show_seek_preview;
}

bool SkipRenderFrame()
{
  return s_skip_render_frame;
}

bool MuteAudio()
{
  return s_mute_audio.load(std::memory_order_relaxed);
}

double AudioSpeed()
{
  return Enabled() ? kSpeeds[s_speed_index.load(std::memory_order_relaxed)] : 1.0;
}

bool Preparing()
{
  return Enabled() && TheSettings()->prepare;
}

bool Rushing()
{
  return s_rush.load(std::memory_order_relaxed);
}

void DrawControls()
{
  if (!Enabled())
    return;
  const int frame = s_frame.load(std::memory_order_relaxed);
  const int last = s_last.load(std::memory_order_relaxed);
  const int start = TheSettings()->start;
  if (frame < 0 || last < start)
    return;

  const ImVec2 size = ImGui::GetIO().DisplaySize;
  if (size.x < 160 || size.y < 140)
    return;

  const int target = s_target.load(std::memory_order_relaxed);
  const bool paused = s_paused.load(std::memory_order_relaxed);
  const bool seeking = target >= 0;
  const int speed_idx = s_speed_index.load(std::memory_order_relaxed);
  const Stage stage = s_stage.load(std::memory_order_relaxed);
  // Where playback is going counts as where it is, so the bar answers before the picture can.
  const int destination = Destination();
  const bool can_go_back = destination > start;
  const bool has_next_level = LevelTarget(1) >= 0;
  const s64 seeking_ms = NowMs() - s_seek_started_ms.load(std::memory_order_relaxed);

  float ptr_x = -1.0f;
  float ptr_y = -1.0f;
  bool ptr_in = false;
  bool dragging = false;
  int drag_frame = -1;
  std::vector<PodraceReplay::Marker> markers;
  std::vector<PodraceReplay::RoomSplit> rooms;
  std::vector<std::pair<int, int>> covered;
  std::string message;
  BarLayout prev_layout;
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
    if (stage != Stage::Playing)
      message = s_message;
    prev_layout = s_layout;
  }

  const s64 idle_ms = NowMs() - s_last_activity_ms.load(std::memory_order_relaxed);
  const bool stays = paused || seeking || dragging || stage != Stage::Playing;
  const bool want_visible = stays || idle_ms < AUTO_HIDE_MS;

  // Smooth fade-in / fade-out alpha using steady wall clock.
  static float s_alpha = 1.0f;
  static s64 s_last_draw_ms = -1;
  const s64 now_ms = NowMs();
  const float dt = (s_last_draw_ms < 0 || now_ms < s_last_draw_ms) ?
                       0.016f :
                       std::min(0.1f, static_cast<float>(now_ms - s_last_draw_ms) / 1000.0f);
  s_last_draw_ms = now_ms;
  if (stays)
    s_alpha = 1.0f;
  else if (want_visible)
    s_alpha = std::min(1.0f, s_alpha + dt / 0.12f);
  else
    s_alpha = std::max(0.0f, s_alpha - dt / 0.25f);

  if (s_alpha <= 0.01f)
    return;

  const auto col = [&](int r, int g, int b, int a) {
    return IM_COL32(r, g, b, static_cast<int>(std::lround(a * s_alpha)));
  };

  // Compute pixel layout and store normalized hit rects.
  const float margin_x = std::clamp(size.x * 0.025f, 12.0f, 36.0f);
  const float margin_bottom = std::clamp(size.y * 0.025f, 10.0f, 24.0f);
  const float bar_h = std::clamp(size.y * 0.085f, 64.0f, 150.0f);
  const float bar_x0 = margin_x;
  const float bar_x1 = size.x - margin_x;
  const float bar_y1 = size.y - margin_bottom;
  const float bar_y0 = bar_y1 - bar_h;
  const float pad_x = 14.0f;

  const float track_x0 = bar_x0 + pad_x;
  const float track_x1 = bar_x1 - pad_x;
  const float track_y = bar_y0 + bar_h * 0.28f;
  const float row_y0 = bar_y0 + bar_h * 0.48f;
  const float row_y1 = bar_y1 - 8.0f;
  const float row_cy = (row_y0 + row_y1) * 0.5f;

  const auto to_norm = [&](float x0, float y0, float x1, float y1) -> NormRect {
    return {x0 / size.x, y0 / size.y, x1 / size.x, y1 / size.y};
  };

  const float track_w = std::max(40.0f, track_x1 - track_x0);
  const bool show_pm = track_w >= 540.0f;
  const float gap = track_w >= 460.0f ? 5.0f : 3.0f;
  float btn_w_sm = std::clamp(bar_h * 0.44f, 26.0f, 66.0f);
  float btn_w_skip = btn_w_sm + 4.0f;
  float btn_w_play = std::clamp(bar_h * 0.85f, 48.0f, 128.0f);
  float btn_w_stop = std::clamp(bar_h * 0.72f, 42.0f, 108.0f);
  float btn_w_speed = std::clamp(bar_h * 0.72f, 40.0f, 108.0f);
  float btn_w_pm = show_pm ? std::clamp(bar_h * 0.36f, 22.0f, 54.0f) : 0.0f;

  // Guarantee zero overlap even on very narrow windows by scaling button widths proportionally.
  const float left_raw = btn_w_sm * 4 + btn_w_skip * 2 + btn_w_play + gap * 6;
  const float right_raw = btn_w_stop + btn_w_speed + (show_pm ? (btn_w_pm * 2 + gap * 3) : gap);
  const float min_mid = 8.0f;
  float scale = 1.0f;
  if (left_raw + right_raw + min_mid > track_w)
  {
    const float gaps_total = gap * (show_pm ? 9.0f : 7.0f) + min_mid;
    const float widths_raw = (left_raw + right_raw) - gap * (show_pm ? 9.0f : 7.0f);
    scale = std::clamp((track_w - gaps_total) / std::max(1.0f, widths_raw), 0.45f, 1.0f);
    btn_w_sm *= scale;
    btn_w_skip *= scale;
    btn_w_play *= scale;
    btn_w_stop *= scale;
    btn_w_speed *= scale;
    btn_w_pm *= scale;
  }

  const float font_size = std::clamp(bar_h * 0.22f * std::min(1.0f, scale + 0.12f), 10.0f, 30.0f);
  const float small_font = std::clamp(bar_h * 0.19f * std::min(1.0f, scale + 0.12f), 9.5f, 25.0f);
  ImFont* font = ImGui::GetFont();

  auto measure = [&](const std::string& text, float sz) {
    return font->CalcTextSizeA(sz, size.x, 0.0f, text.c_str()).x;
  };

  BarLayout layout;
  layout.valid = true;
  layout.bar = to_norm(bar_x0, bar_y0, bar_x1, bar_y1);
  layout.track_x0 = track_x0 / size.x;
  layout.track_x1 = track_x1 / size.x;
  layout.track_hit = to_norm(track_x0 - 6.0f, bar_y0 + 2.0f, track_x1 + 6.0f, row_y0 - 2.0f);

  float cx = track_x0;
  auto place_left = [&](float w) -> NormRect {
    NormRect r = to_norm(cx, row_y0, cx + w, row_y1);
    cx += w + gap;
    return r;
  };
  layout.btn_prev_level = place_left(btn_w_sm);
  layout.btn_back = place_left(btn_w_skip);
  layout.btn_step_back = place_left(btn_w_sm);
  layout.btn_play = place_left(btn_w_play);
  layout.btn_step_fwd = place_left(btn_w_sm);
  layout.btn_fwd = place_left(btn_w_skip);
  layout.btn_next_level = place_left(btn_w_sm);
  const float left_end_px = cx;

  float rx = track_x1;
  auto place_right = [&](float w) -> NormRect {
    rx -= w;
    NormRect r = to_norm(rx, row_y0, rx + w, row_y1);
    rx -= gap;
    return r;
  };
  layout.btn_stop = place_right(btn_w_stop);
  if (show_pm)
    layout.btn_speed_up = place_right(btn_w_pm);
  layout.btn_speed = place_right(btn_w_speed);
  if (show_pm)
    layout.btn_speed_down = place_right(btn_w_pm);
  const float right_start_px = rx;

  {
    std::lock_guard lock(s_ui_mutex);
    s_layout = layout;
  }

  ImDrawList* draw = ImGui::GetForegroundDrawList();
  // Floating panel with subtle border.
  draw->AddRectFilled(ImVec2(bar_x0, bar_y0), ImVec2(bar_x1, bar_y1), col(16, 19, 26, 228), 9.0f);
  draw->AddRect(ImVec2(bar_x0, bar_y0), ImVec2(bar_x1, bar_y1), col(255, 255, 255, 32), 9.0f, 0,
                1.0f);

  // Timeline track.
  const int span = std::max(1, last - start);
  auto x_for_frame = [&](int f) {
    const float frac = std::clamp(static_cast<float>(f - start) / span, 0.0f, 1.0f);
    return track_x0 + (track_x1 - track_x0) * frac;
  };
  const float track_h = 5.0f;
  draw->AddRectFilled(ImVec2(track_x0, track_y - track_h * 0.5f),
                      ImVec2(track_x1, track_y + track_h * 0.5f), col(75, 84, 98, 220), 2.5f);

  // The parts a jump reaches at once.
  for (const auto& [first, end] : covered)
  {
    if (end <= start || first >= last)
      continue;
    draw->AddRectFilled(ImVec2(x_for_frame(first), track_y - track_h * 0.5f),
                        ImVec2(x_for_frame(end), track_y + track_h * 0.5f), col(115, 201, 255, 70),
                        2.5f);
  }

  // Progress fill.
  const int shown_frame =
      std::clamp(dragging && drag_frame >= start ? drag_frame : destination, start, last);
  const float cur_x = x_for_frame(shown_frame);
  draw->AddRectFilled(ImVec2(track_x0, track_y - track_h * 0.5f),
                      ImVec2(cur_x, track_y + track_h * 0.5f), col(115, 201, 255, 255), 2.5f);

  // Markers along the track.
  for (const auto& m : markers)
  {
    const int mf = static_cast<int>(m.frame);
    if (mf < start || mf > last)
      continue;
    const float mx = x_for_frame(mf);
    ImU32 mc = col(115, 201, 255, 220);
    float half_h = 5.5f;
    float thick = 2.0f;
    if (m.kind == PodraceReplay::kMarkerLevel)
    {
      mc = col(125, 211, 252, 235);
      half_h = 7.0f;
      thick = 2.0f;
    }
    else if (m.kind == PodraceReplay::kMarkerLoad)
    {
      mc = col(242, 184, 75, 210);
      half_h = 5.0f;
      thick = 1.5f;
    }
    else if (m.kind == PodraceReplay::kMarkerPause)
    {
      mc = col(183, 148, 244, 210);
      half_h = 4.5f;
      thick = 1.5f;
    }
    else if (m.kind == PodraceReplay::kMarkerDesync)
    {
      mc = col(245, 101, 101, 255);
      half_h = 8.0f;
      thick = 2.5f;
    }
    draw->AddLine(ImVec2(mx, track_y - half_h), ImVec2(mx, track_y + half_h), mc, thick);
  }

  // Little room-split markers along the track (subtle mint/ice ticks, green New Game, gold Run
  // End).
  for (const auto& r : rooms)
  {
    const int rf = static_cast<int>(r.start_frame);
    if (rf < start || rf > last)
      continue;
    const float room_x = x_for_frame(rf);
    if (r.kind == PodraceReplay::kRoomNewGame)
    {
      draw->AddLine(ImVec2(room_x, track_y - 8.0f), ImVec2(room_x, track_y + 8.0f),
                    col(74, 222, 128, 255), 2.0f);
    }
    else if (r.kind == PodraceReplay::kRoomRunEnd)
    {
      draw->AddLine(ImVec2(room_x, track_y - 8.5f), ImVec2(room_x, track_y + 8.5f),
                    col(250, 204, 21, 255), 2.5f);
    }
    else if (r.kind == PodraceReplay::kRoomSplit || r.kind == PodraceReplay::kRoomChapterEnd)
    {
      draw->AddLine(ImVec2(room_x, track_y - 4.5f), ImVec2(room_x, track_y + 4.5f),
                    col(186, 230, 253, 200), 1.5f);
    }
  }

  // How far a long seek has come.
  if (seeking && !dragging && seeking_ms >= SEEK_PREVIEW_AFTER_MS && frame >= start)
    draw->AddCircle(ImVec2(x_for_frame(frame), track_y), 4.5f, col(242, 184, 75, 255), 0, 2.0f);

  // Playhead thumb.
  const bool hover_track = ptr_in && layout.track_hit.Contains(ptr_x, ptr_y);
  const float thumb_r = (dragging || hover_track) ? 7.5f : 5.5f;
  draw->AddCircleFilled(ImVec2(cur_x, track_y), thumb_r, col(235, 245, 255, 255));
  draw->AddCircle(ImVec2(cur_x, track_y), thumb_r, col(115, 201, 255, 255), 0, 1.5f);

  const auto draw_tip = [&](const std::string& tip, float tip_x) {
    const float tw = measure(tip, small_font) + 16.0f;
    const float tx0 = std::clamp(tip_x - tw * 0.5f, bar_x0, std::max(bar_x0, bar_x1 - tw));
    const float ty1 = bar_y0 - 6.0f;
    const float ty0 = ty1 - small_font - 10.0f;
    draw->AddRectFilled(ImVec2(tx0, ty0), ImVec2(tx0 + tw, ty1), col(14, 17, 24, 242), 5.0f);
    draw->AddRect(ImVec2(tx0, ty0), ImVec2(tx0 + tw, ty1), col(115, 201, 255, 110), 5.0f, 0, 1.0f);
    draw->AddText(font, small_font, ImVec2(tx0 + 8.0f, ty0 + 5.0f), col(240, 245, 252, 255),
                  tip.c_str());
  };

  // Hover / drag tooltip above the track.
  if (dragging || hover_track)
  {
    const int tip_frame =
        dragging && drag_frame >= start ? drag_frame : FrameForTrackX(ptr_x, layout);
    const float tip_x = x_for_frame(tip_frame);
    std::string tip = Time(tip_frame - start);
    const PodraceReplay::RoomSplit* active_room = nullptr;
    for (const auto& r : rooms)
    {
      if ((r.kind == PodraceReplay::kRoomSplit || r.kind == PodraceReplay::kRoomChapterEnd) &&
          static_cast<int>(r.start_frame) <= tip_frame &&
          (r.end_frame == 0 || tip_frame <= static_cast<int>(r.end_frame)))
      {
        active_room = &r;
      }
    }
    if (active_room)
    {
      tip += "  ·  " + active_room->name;
      if (active_room->end_frame > active_room->start_frame)
      {
        tip += " (" +
               SplitDuration(static_cast<int>(active_room->end_frame - active_room->start_frame)) +
               ")";
      }
    }
    else if (const std::string lvl = LevelAtFrame(tip_frame); !lvl.empty())
    {
      tip += "  ·  " + lvl;
    }
    // Check if pointer is close to a Load / Pause / Desync marker.
    const int near_frames = std::max(30, span / 80);
    for (const auto& m : markers)
    {
      if (m.kind == PodraceReplay::kMarkerLevel)
        continue;
      if (std::abs(static_cast<int>(m.frame) - tip_frame) <= near_frames)
      {
        if (m.kind == PodraceReplay::kMarkerDesync)
          tip += "  ·  Desync";
        else if (m.kind == PodraceReplay::kMarkerLoad)
          tip += "  ·  Load";
        else if (m.kind == PodraceReplay::kMarkerPause)
          tip += "  ·  Paused";
        break;
      }
    }
    draw_tip(tip, tip_x);
  }

  enum class Icon
  {
    None,
    PreviousLevel,
    StepBack,
    Play,
    Pause,
    Again,
    StepForward,
    NextLevel,
  };
  const auto draw_btn = [&](const NormRect& nr, Icon icon, const std::string& text, const char* tip,
                            bool enabled = true, bool accent = false) {
    const float x0 = nr.x0 * size.x;
    const float y0 = nr.y0 * size.y;
    const float x1 = nr.x1 * size.x;
    const float y1 = nr.y1 * size.y;
    const bool hovered = ptr_in && !dragging && nr.Contains(ptr_x, ptr_y);
    const bool lit = hovered && enabled;
    const ImU32 bg = accent ? (lit ? col(115, 201, 255, 240) : col(80, 165, 230, 215)) :
                              (lit ? col(255, 255, 255, 42) : col(255, 255, 255, 18));
    const ImU32 fg = accent ? col(12, 16, 22, 255) : col(236, 241, 248, enabled ? 255 : 70);
    draw->AddRectFilled(ImVec2(x0, y0), ImVec2(x1, y1), bg, 5.0f);
    const float mx = (x0 + x1) * 0.5f;
    const float my = (y0 + y1) * 0.5f;
    const float h = std::min(y1 - y0, x1 - x0) * 0.24f;  // Half an icon's height
    const float w = h * 0.85f;
    const float bar_w = std::max(1.5f, h * 0.36f);
    const auto triangle = [&](float x, float direction) {
      ImVec2 tip_point(x + direction * w, my);
      ImVec2 top(x - direction * w, my - h);
      ImVec2 bottom(x - direction * w, my + h);
      // Clockwise, or the edges aren't smoothed.
      if (direction > 0)
        draw->AddTriangleFilled(top, tip_point, bottom, fg);
      else
        draw->AddTriangleFilled(tip_point, top, bottom, fg);
    };
    const auto upright = [&](float x) {
      draw->AddRectFilled(ImVec2(x - bar_w * 0.5f, my - h), ImVec2(x + bar_w * 0.5f, my + h), fg);
    };
    switch (icon)
    {
    case Icon::None:
      draw->AddText(font, small_font,
                    ImVec2(mx - measure(text, small_font) * 0.5f, my - small_font * 0.5f), fg,
                    text.c_str());
      break;
    case Icon::PreviousLevel:
      upright(mx - w * 1.3f);
      triangle(mx + w * 0.3f, -1.0f);
      break;
    case Icon::NextLevel:
      triangle(mx - w * 0.3f, 1.0f);
      upright(mx + w * 1.3f);
      break;
    case Icon::StepBack:
      triangle(mx - w * 0.45f, -1.0f);
      upright(mx + w * 1.15f);
      break;
    case Icon::StepForward:
      upright(mx - w * 1.15f);
      triangle(mx + w * 0.45f, 1.0f);
      break;
    case Icon::Play:
      triangle(mx + w * 0.12f, 1.0f);
      break;
    case Icon::Pause:
      upright(mx - h * 0.45f);
      upright(mx + h * 0.45f);
      break;
    case Icon::Again:
    {
      constexpr float pi = 3.14159265f;
      draw->PathArcTo(ImVec2(mx, my), h, -0.25f * pi, 1.4f * pi, 20);
      draw->PathStroke(fg, 0, std::max(1.5f, h * 0.24f));
      const ImVec2 at(mx + h * 0.71f, my - h * 0.71f);
      const float a = h * 0.55f;
      draw->AddTriangleFilled(ImVec2(at.x + a, at.y - a), ImVec2(at.x + a, at.y + a),
                              ImVec2(at.x - a, at.y + a * 0.4f), fg);
      break;
    }
    }
    if (hovered && tip)
      draw_tip(tip, mx);
  };

  const bool over = stage != Stage::Playing;
  draw_btn(layout.btn_prev_level, Icon::PreviousLevel, {}, "Previous level (P)", can_go_back);
  draw_btn(layout.btn_back, Icon::None, "-5s", "Back 5 seconds (Left; J for 10)", can_go_back);
  draw_btn(layout.btn_step_back, Icon::StepBack, {}, "Back one frame (,)", can_go_back);
  draw_btn(layout.btn_play,
           over   ? Icon::Again :
           paused ? Icon::Play :
                    Icon::Pause,
           {},
           over   ? "Watch again (Space)" :
           paused ? "Play (Space)" :
                    "Pause (Space)",
           true, true);
  draw_btn(layout.btn_step_fwd, Icon::StepForward, {}, "Forward one frame (.)", !over);
  draw_btn(layout.btn_fwd, Icon::None, "+5s", "Forward 5 seconds (Right; L for 10)",
           destination < last && !over);
  draw_btn(layout.btn_next_level, Icon::NextLevel, {}, "Next level (N)", has_next_level);

  if (show_pm)
    draw_btn(layout.btn_speed_down, Icon::None, "-", "Slower (-)", speed_idx > 0);
  draw_btn(layout.btn_speed, Icon::None, SpeedText(speed_idx), "Speed (0 for normal)");
  if (show_pm)
  {
    draw_btn(layout.btn_speed_up, Icon::None, "+", "Faster (+)",
             speed_idx + 1 < static_cast<int>(kSpeeds.size()));
  }
  draw_btn(layout.btn_stop, Icon::None, "Close", "Close the replay (Esc)");

  // What the end means, above the bar.
  if (!message.empty() && !(ptr_in && layout.bar.Contains(ptr_x, ptr_y)))
    draw_tip(message, (bar_x0 + bar_x1) * 0.5f);

  // The time and level, and how far a long seek is.
  const std::string time = fmt::format("{} / {}", Time(shown_frame - start), Time(last - start));
  std::string progress;
  if (seeking && !dragging && seeking_ms >= SEEK_PREVIEW_AFTER_MS)
    progress = fmt::format("  ·  {}%", s_seek_percent.load(std::memory_order_relaxed));
  std::string level;
  if (const std::string name = LevelAtFrame(shown_frame); !name.empty())
    level = "  ·  " + name;
  const float avail_center = right_start_px - left_end_px - 12.0f;
  if (avail_center > 40.0f)
  {
    // The longest one that fits.
    std::string center = time;
    float used_font = small_font;
    for (const auto& [text, font_px] :
         {std::pair{time + level + progress, font_size},
          std::pair{time + level + progress, small_font}, std::pair{time + progress, small_font}})
    {
      if (measure(text, font_px) > avail_center)
        continue;
      center = text;
      used_font = font_px;
      break;
    }
    const float cw = measure(center, used_font);
    if (cw <= avail_center)
    {
      draw->AddText(font, used_font,
                    ImVec2((left_end_px + right_start_px - cw) * 0.5f, row_cy - used_font * 0.5f),
                    col(232, 238, 246, 255), center.c_str());
    }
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
  if (layout.btn_stop.Contains(x, y))
  {
    Core::Stop(Core::System::GetInstance());
    return true;
  }
  if (layout.btn_play.Contains(x, y))
  {
    TogglePause();
    return true;
  }
  if (layout.btn_back.Contains(x, y))
  {
    RequestRelativeSeek(-STEP_SKIP_FRAMES);
    return true;
  }
  if (layout.btn_fwd.Contains(x, y))
  {
    RequestRelativeSeek(STEP_SKIP_FRAMES);
    return true;
  }
  if (layout.btn_step_back.Contains(x, y))
  {
    StepFrame(-1);
    return true;
  }
  if (layout.btn_step_fwd.Contains(x, y))
  {
    StepFrame(1);
    return true;
  }
  if (layout.btn_prev_level.Contains(x, y))
  {
    JumpLevel(-1);
    return true;
  }
  if (layout.btn_next_level.Contains(x, y))
  {
    JumpLevel(1);
    return true;
  }
  if (layout.btn_speed_down.Contains(x, y))
  {
    AdjustSpeed(-1);
    return true;
  }
  if (layout.btn_speed_up.Contains(x, y))
  {
    AdjustSpeed(1);
    return true;
  }
  if (layout.btn_speed.Contains(x, y))
  {
    CycleSpeed();
    return true;
  }
  return true;
}

bool ClickControls(float x, float y)
{
  const bool pressed = PointerButton(x, y, true);
  if (pressed)
    PointerButton(x, y, false);
  return pressed;
}

bool KeyEvent(ReplayKey key, bool repeat)
{
  if (!Enabled())
    return false;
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
  case ReplayKey::Q:
  case ReplayKey::Escape:
    if (!repeat)
      Core::Stop(Core::System::GetInstance());
    return true;
  }
  return false;
}

void OnThrottle(Core::System& system)
{
  Player& player = ThePlayer();
  if (!player.started || player.ended || player.seeking || TheSettings()->prepare)
    return;
  const u64 now = system.GetCoreTiming().GetTicks();
  if (now < player.boundary_ticks + system.GetSystemTimers().GetTicksPerSecond() / 10)
    return;
  // The game shows its loading screens by itself, so no boundary comes until the load is over.
  PollControllerShortcuts(player);
  ApplySpeed(system, player);
  const auto waiting = [] {
    return s_requested_frame.load(std::memory_order_acquire) >= 0 ||
           s_step_forward.load(std::memory_order_relaxed) > 0;
  };
  if (Held() && !waiting())
  {
    if (!s_dragging.load())
      ReportStatus(player, "paused");
    Hold(system, player);
    system.GetCoreTiming().ResetThrottleToNow();
  }
  // What waits needs a boundary, so get there quickly.
  const bool rush = waiting() || (s_dragging.load() && player.drag_target >= 0);
  s_rush.store(rush, std::memory_order_relaxed);
  s_mute_audio.store(rush || TooFastOrSlowToHear(), std::memory_order_relaxed);
}

std::optional<int> OnBoundary(Core::System& system,
                              const std::function<GCPadStatus()>& read_local_pad)
{
  Player& player = ThePlayer();
  const Settings& s = *TheSettings();
  s_rush.store(false, std::memory_order_relaxed);
  if (!player.started)
  {
    player.read_local_pad = read_local_pad;
    Start(system, player);
  }
  if (player.ended)
    return std::nullopt;

  int frame = player.running + 1;
  bool moved = std::exchange(player.loaded_initial_state, false);
  bool new_target = player.running < 0;
  if (frame == 0 && s.prepare)
  {
    if (const auto progress = PodraceReplay::ReadLsw1Progress(system))
      player.clock.Start(progress->clock_us);
    // Go on where an earlier viewing left off.
    if (player.cache.CompleteTo().value_or(-1) >= player.last || !player.cache.WritesFile())
    {
      End(system, player, "already prepared", false);
      return std::nullopt;
    }
    if (player.stretches.empty())
      moved = NextHole(system, player, &frame) || moved;
  }
  else if (frame == 0 && !player.watch.IsOpen() &&
           player.cache.Nearest(player.target).value_or(0) > JUMP_WORTH)
  {
    moved = Jump(system, player, player.target, &frame) || moved;
  }

  if (!s.prepare)
    PollControllerShortcuts(player);
  int again = -1;
  for (;;)
  {
    if (Core::GetState(system) == Core::State::Stopping)
      return std::nullopt;
    const int requested = again >= 0 ? std::exchange(again, -1) : TakeRequest(player);
    // A RAM trace is chronological: the launcher splits older recordings with it.
    if (requested >= 0 && player.watch.IsOpen())
    {
      player.target = std::max(requested, frame);
    }
    else if (requested >= 0)
    {
      new_target = true;
      if (!Seek(system, player, requested, &frame, &moved))
      {
        End(system, player, "couldn't restore a stored state", true);
        return std::nullopt;
      }
    }

    if (!player.stretches.empty() &&
        (!player.stretch || frame >= player.stretches[*player.stretch].to))
    {
      bool matches = true;
      if (player.stretch)
      {
        if (frame <= player.last)
        {
          std::string why;
          matches = MatchesRun(system, player, frame, &why);
          bool level_changed = false;
          SampleLiveMarkers(system, player, frame, &level_changed);
        }
        EndStretch(system, player, frame, matches);
      }
      const int before = frame;
      const Next next = matches ? NextStretch(system, player, &frame) : Next::Failed;
      if (frame != before)
        moved = true;
      if (next == Next::Leave || (next == Next::Failed && s.helper))
      {
        End(system, player, "the other processes do the rest", false);
        return std::nullopt;
      }
      if (next == Next::Failed)
      {
        again = PlayAlone(system, player);
        frame = player.last + 1;
        continue;
      }
      if (next == Next::Done)
      {
        player.cache.ForgetClaims(false);
        ReportFound(player);
        player.stretches.clear();
        frame = player.last + 1;
      }
    }

    // The rest up to the next part is known. What changed on the last frame of this one counts too.
    if (s.prepare && player.holes.size() > 1 && frame > player.holes.front().second)
    {
      player.holes.erase(player.holes.begin());
      if (NextHole(system, player, &frame))
        moved = true;
    }

    if (frame > player.last)
    {
      const std::string end = frame == static_cast<int>(player.recording.size()) ?
                                  "end of the replay" :
                                  "end of the clip";
      const char* const doubt = Doubt(player);
      // A console's samples don't cover the whole game state, so say what was compared.
      const bool console = !player.console.Empty();
      const std::string reason =
          player.console.Differs() ?
              fmt::format("{} ({}, not verified)", end, player.console.Difference()) :
          doubt   ? fmt::format("{} ({}, not verified)", end, doubt) :
          console ? fmt::format("{} (console samples matched)", end) :
                    end;
      if (s.prepare)
        player.cache.MarkComplete(player.last);
      if (!s.hold)
      {
        End(system, player, reason, false);
        return std::nullopt;
      }
      if (s_stage.exchange(Stage::Finished) != Stage::Finished)
      {
        NOTICE_LOG_FMT(ROLLBACK, "Replay: finished ({}): {} checksums matched", reason,
                       player.checked);
        {
          std::lock_guard lock(s_ui_mutex);
          s_message = doubt   ? fmt::format("End. Not verified: {}.", DoubtText(player)) :
                      console ? "End. Console replay matched all samples." :
                                "End. Verified: it played just as it was recorded.";
        }
        ReportStatus(player, "finished", reason);
        TouchActivity();
      }
      s_target.store(-1, std::memory_order_relaxed);
      s_step_forward.store(0, std::memory_order_relaxed);
      Hold(system, player);
      continue;
    }

    std::string why;
    if (!MatchesRun(system, player, frame, &why))
    {
      if (player.stretch)
      {
        WARN_LOG_FMT(ROLLBACK, "Replay: {}", why);
        EndStretch(system, player, frame, false);
        if (s.helper)
        {
          End(system, player, why, false);
          return std::nullopt;
        }
        again = PlayAlone(system, player);
        frame = player.last + 1;
        continue;
      }
      if (player.jumped && !player.retried)
      {
        // One of the stored states may be wrong, so play up to here without them.
        WARN_LOG_FMT(ROLLBACK, "Replay: {}. Trying again from the start", why);
        player.retried = true;
        player.rough = false;
        player.unchecked_state.reset();
        player.cache.Distrust();
        player.ring.Reset(system);
        player.ring_running = false;
        again = std::max(frame, player.target);
        frame = player.last + 1;
        continue;
      }
      if (s_stage.load() != Stage::Failed)
      {
        AddMarkerSorted(
            PodraceReplay::Marker{static_cast<u32>(frame), PodraceReplay::kMarkerDesync, 0, 0});
      }
      if (!s.view)
      {
        if (s.prepare)
        {
          const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerDesync, 0, 0};
          player.cache.StoreMarker(m);
          Report(m);
        }
        End(system, player, why, true);
        return std::nullopt;
      }
      if (s_stage.exchange(Stage::Failed) != Stage::Failed)
      {
        ERROR_LOG_FMT(ROLLBACK, "Replay: {}", why);
        {
          std::lock_guard lock(s_ui_mutex);
          s_message = fmt::format("From {} on, this replay no longer plays as it was recorded. You "
                                  "can still watch everything before that.",
                                  Time(frame - s.start));
        }
        ReportStatus(player, "failed", why);
        TouchActivity();
      }
      s_target.store(-1, std::memory_order_relaxed);
      s_step_forward.store(0, std::memory_order_relaxed);
      Hold(system, player);
      continue;
    }

    if (frame > player.target && Held())
    {
      if (s_step_forward.load(std::memory_order_relaxed) > 0)
      {
        s_step_forward.fetch_sub(1, std::memory_order_relaxed);
        player.target = frame;
        break;
      }
      s_target.store(-1, std::memory_order_relaxed);
      if (!s_dragging.load())
        ReportStatus(player, "paused");
      Hold(system, player);
      player.port->ResetPacing();
      continue;
    }

    // The process playing ahead may have got further than this seek.
    if (frame + JUMP_WORTH * 2 < player.target && frame % JUMP_WORTH == 0 && !s.prepare &&
        !player.watch.IsOpen() &&
        player.cache.Nearest(player.target).value_or(0) > frame + JUMP_WORTH * 2)
    {
      if (Jump(system, player, player.target, &frame))
        moved = true;
    }
    break;
  }

  if (NowMs() >= player.next_poll_ms && !player.watch.IsOpen())
    PollCache(player);
  bool level_changed = false;
  SampleLiveMarkers(system, player, frame, &level_changed);
  player.watch.Sample(system, frame);
  player.watch.Write(frame + 1);
  player.running = frame;
  s_frame.store(frame, std::memory_order_relaxed);
  ApplySpeed(system, player);
  UpdateSeek(player, frame, new_target);
  if (s.prepare && player.cache.Has(frame))
    NoteSeen(player, frame);
  StoreState(system, player, frame, level_changed);
  StoreStep(system, player, frame);
  ApplyConsole(system, player, frame);
  player.port->SetPads(frame, player.recording[frame].pads);
  player.boundary_ticks = system.GetCoreTiming().GetTicks();
  return moved ? std::optional<int>(frame) : std::nullopt;
}
}  // namespace Rollback::LinkReplay
