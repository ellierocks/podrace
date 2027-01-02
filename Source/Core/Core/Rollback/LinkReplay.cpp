// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/LinkReplay.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <future>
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
#include <picojson.h>
#include <xxh3.h>

#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Core/Config/MainSettings.h"
#include "Core/Core.h"
#include "Core/CoreTiming.h"
#include "Core/HW/GCPad.h"
#include "Core/HW/Memmap.h"
#include "Core/HW/SystemTimers.h"
#include "Core/Host.h"
#include "Core/Orca/Games/Lsw1/GameMods.h"
#include "Core/Orca/BootMemory.h"
#include "Core/Orca/Profile.h"
#include "Core/Orca/UX/Overlay.h"
#include "Core/Rollback/LinkReplayState.h"
#include "Core/Rollback/Loopback.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/RamWatch.h"
#include "Core/Rollback/RecordedStates.h"
#include "Core/Rollback/ReplayArt.h"
#include "Core/Rollback/ReplayCache.h"
#include "Core/Rollback/SeekCapture.h"
#include "Core/Rollback/SessionPort.h"
#include "Core/Rollback/SharedFile.h"
#include "Core/Rollback/StateCheck.h"
#include "Core/Rollback/UnusedMemory.h"
#include "Core/Rollback/VideoExport.h"
#include "Core/System.h"
#include "InputCommon/ControllerEmu/ControllerEmu.h"
#include "InputCommon/InputConfig.h"
#include "VideoCommon/AsyncRequests.h"
#include "VideoCommon/OpcodeDecoding.h"
#include "VideoCommon/Present.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr int CHECKSUM_EVERY = 60;

// Stored states are this far apart, so a jump rarely has to replay more than this. A long replay
// spreads its states over at most MAX_STATES places to stay inside the disk budget.
constexpr int MIN_STATE_GAP = 60;
constexpr int MAX_STATE_GAP = 60 * 20;
constexpr int MAX_STATES = 8000;
constexpr int LEVEL_STATE_GAP = 30;
// The launcher ends preparing at any moment, and it only goes on from a state that leaves nothing
// out. One a minute takes 2 to 8% more room.
constexpr int WHOLE_STATE_EVERY = 60 * 60;
// Shorter parts of a run aren't worth another process's time to get there.
constexpr int MIN_STRETCH = 60 * 10;
// How long a process that fills in waits for the first jump of the one that watches.
constexpr s64 FILL_AFTER_MS = 8000;
// Restoring a state takes about as long as replaying this many frames.
constexpr int JUMP_WORTH = 30;
// A right picture is worth replaying this many frames for, which takes under a second.
// With the states that a recording has, it always is: they are never far apart.
constexpr int GO_BACK_WORTH = 60 * 5;
// A part of a video plays this many frames before its first one and after its last one, unseen, for
// the sound that goes with them (VideoExport.h).
constexpr int VIDEO_LEAD = 8;
constexpr int VIDEO_TAIL = 2;

// The frames just played, for stepping back at once. The video thread keeps at most 64 of these.
constexpr std::size_t STEP_RING_SLOTS = 60;

// A picture appears one frame after it is drawn, over what the frame before left in the frame
// buffer. So the last this many frames of a seek are drawn.
constexpr int ARRIVE_FRAMES = 3;
// The picture that stays while the game draws nothing (kMarkerFrozen) is made by this many frames
// before that.
constexpr int FROZEN_PICTURE_FRAMES = ARRIVE_FRAMES + 1;

// While the timeline is dragged the picture comes from the nearest state. Once the pointer rests
// this long, it goes on to the exact frame.
constexpr s64 DRAG_REST_MS = 65;
// A seek that shows pictures of the way there (SEEK_PREVIEW_AFTER_MS) shows one this often.
constexpr s64 SEEK_PREVIEW_EVERY_MS = 100;
constexpr s64 STATUS_EVERY_MS = 250;
constexpr s64 POLL_CACHE_EVERY_MS = 250;

// A run that's still being recorded is played this far behind what is there of it. That comes in
// pieces of a second, some of them late.
constexpr int LIVE_BEHIND = 150;
// Further behind that by this much, it goes on unseen to where it should be. Less while the game
// loads, when there is little to miss.
constexpr int LIVE_TOO_FAR = 300;
constexpr int LIVE_TOO_FAR_LOADING = 60;
constexpr s64 LIVE_POLL_EVERY_MS = 50;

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
  std::printf("lk {\"seen\":{\"frame\":%u,\"kind\":%u,\"flags\":%u,\"value\":%d}}\n", m.frame,
              m.kind, m.flags, m.value);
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

// CPU thread only.
bool s_show_seek_preview = false;
bool s_skip_render_frame = false;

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
  // All of the memory is what the run had. Not after a jump to a state that leaves some out
  // (UnusedMemory.h). The run's checksums can't be used then, so the rest of the memory is compared
  // with what it was when the run was prepared, which did check all of it.
  bool whole = true;
  // Preparing, with the recording's own states: all of it was checked when those were made, and
  // what was found then came with them. So this only stores more states, each part from one of them.
  bool filling = false;
  // What the states are for.
  u64 compat_hash = 0;
  // Compares the game with the first of those, and then puts them where every process finds them.
  std::future<void> unpacking;
  // When the state before this one was stored or gone to.
  u64 stored_busy = 0;
  int stored_frame = 0;
  // The last state that was stored or gone to with all of the memory.
  int last_whole = 0;
  // What to compare once the process playing ahead has got there: UsedRamHash by frame.
  std::map<int, u64> unchecked_frames;
  int state_gap = MIN_STATE_GAP;
  s64 next_preview_ms = 0;
  s64 next_status_ms = 0;
  s64 next_poll_ms = 0;
  s64 next_pad_poll_ms = 0;
  // Held buttons don't count as presses when the window opens or gets the focus back.
  u16 prev_pad_buttons = 0xffff;
  RamWatch watch;
  // A run that's still being recorded.
  std::optional<PodraceReplay::Follower> live;
  PodraceReplay::Follower::State live_state = PodraceReplay::Follower::State::Going;
  // It stopped matching the run. A live one goes on.
  bool differs = false;
  bool started = false;
  bool ended = false;
  bool seeking = false;
  // The last frame of a video's part, when the game plays on after it. -1: it doesn't.
  int video_last = -1;
  bool loaded_initial_state = false;
  bool has_initial_state = false;
  // Where the two games were matched again after a desync.
  std::vector<u32> repairs;
  bool seeked = false;
  bool jumped = false;
  // The last frame looked at isn't the one before this.
  bool landed = false;
  // The frame before this one was drawn.
  bool drawn = false;
  // The pause, load or wipe whose picture was kept in this viewing
  // (PodraceReplay::KeptPictureMarker). -1: none was, or a wrong one, as it came on a frame that
  // wasn't drawn.
  int kept_picture = -1;
  bool last_shows_kept_picture = false;
  // Where wipes within a level begin. The timeline doesn't show those.
  std::vector<PodraceReplay::Marker> wipes;
  // kMarkerFrozen, in order. Those aren't there either.
  std::vector<PodraceReplay::Marker> frozen;
  // Whether the last frame drew nothing. Unknown after a jump.
  std::optional<bool> drew_nothing;
  // What the game drew last isn't on screen, as that frame went by unseen.
  bool stale = false;
  // A seek first goes to this one, for its picture. -1: it doesn't.
  int fetching = -1;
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
  StateCheck check;

  // Live marker discovery while playing/seeking (populates timeline for older .podrace files).
  s32 last_level = -1;
  bool last_loading = false;
  bool last_paused = false;

  // It plays from the start to the end, with no stored states to jump to.
  bool OnlyForward() const { return live || watch.IsOpen(); }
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
  // A check or a video plays where nobody sees it, and the player may be using the pad for a game.
  if (TheSettings()->prepare || VideoExport::Wanted())
    return;
  const s64 now = NowMs();
  if (player.live || !player.read_local_pad || now < player.next_pad_poll_ms)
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
    // Away if they show, or back.
    PutAway(!s_put_away.load() && s_controls_shown.load());
  }
}

// Takes in what the process playing ahead stored, for seeks and the timeline.
void PollCache(Player& player)
{
  player.next_poll_ms = NowMs() + POLL_CACHE_EVERY_MS;
  player.cache.Poll();
  player.wipes.clear();
  player.frozen.clear();
  for (const auto& m : player.cache.Markers())
  {
    if (m.kind == PodraceReplay::kMarkerKeptPicture)
      player.wipes.push_back(m);
    else if (m.kind == PodraceReplay::kMarkerFrozen)
      player.frozen.push_back(m);
    else
      AddMarkerSorted(m);
  }
  std::ranges::stable_sort(player.frozen, {}, &PodraceReplay::Marker::frame);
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
    if (m.kind != PodraceReplay::kMarkerSeen && m.kind != PodraceReplay::kMarkerStretch &&
        m.kind != PodraceReplay::kMarkerKeptPicture && m.kind != PodraceReplay::kMarkerFrozen)
    {
      Report(m);
    }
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

// How many processes may share the work with this one. Each keeps a core and a bit busy.
int HelpersWanted()
{
  const int allowed = std::atoi(Orca::GetEnv("ORCA_LINK_REPLAY_HELPERS").c_str());
  const int cores = static_cast<int>(std::thread::hardware_concurrency()) / 4;
  // The game that is watched, this process and the states may still need some of what is free.
  constexpr s64 kEach = 700ll << 20;
  constexpr s64 kOthers = 2ll << 30;
  const s64 memory = (static_cast<s64>(Orca::BootMemory::Available()) - kOthers) / kEach;
  return std::clamp(std::min({allowed, cores, static_cast<int>(memory)}), 0,
                    ReplayCache::kMaxHelpers);
}

// For the states of all processes together.
size_t SharedBudget()
{
  return static_cast<size_t>(
      std::clamp<u64>(Orca::BootMemory::Available() / 4, 64ull << 20, ReplayCache::kSharedBudget));
}

// Whether the recording's own states cover all that is shown.
bool HasCheckedStates(const Player& player)
{
  return player.cache.CheckedTo().value_or(-1) >= player.last;
}

// The states that the recording has are of use only if this emulator's are still the same. The very
// first one tells: every run starts there by itself.
void UseRecordedStates(Core::System& system, Player& player)
{
  const auto states = std::make_shared<std::vector<u8>>(
      PodraceReplay::ReadStates(TheSettings()->path));
  StateStore* const to = player.cache.OpenStart();
  // Another process has it already, such as one that makes another part of the same video.
  if (!to)
    return;
  const auto first = RecordedStates::FirstHash(*states, player.compat_hash);
  Rollback::MachineImage image;
  if (!first || !CaptureSeekImage(system, &image) || GameHash(image) != *first)
  {
    NOTICE_LOG_FMT(ROLLBACK, "Replay: the recording's states are for another version");
    player.cache.GiveUpStart();
    std::printf("lk {\"recorded_states\":\"old\"}\n");
    std::fflush(stdout);
    return;
  }
  const int lead = VideoExport::Wanted() ? VIDEO_LEAD : ARRIVE_FRAMES - 1;
  const int wanted = TheSettings()->prepare ? -1 : std::max(player.target - lead, 0);
  player.unpacking = std::async(std::launch::async, [&player, states, to, wanted] {
    const s64 began = NowMs();
    if (RecordedStates::Unpack(*states, to, wanted))
    {
      NOTICE_LOG_FMT(ROLLBACK, "Replay: {} states from the recording, {} KB, in {} ms",
                     to->Frames().size(), states->size() >> 10, NowMs() - began);
      return;
    }
    WARN_LOG_FMT(ROLLBACK, "Replay: the recording's states are damaged");
    player.cache.GiveUpStart();
    std::printf("lk {\"recorded_states\":\"damaged\"}\n");
    std::fflush(stdout);
  });
}

// How long the game takes to play, in microseconds on some computer. That it is the same whenever a
// run is played, whatever else this computer does, is what the recording's states are spread by.
u32 PlayingCost(u64 busy_ticks, int frames)
{
  return static_cast<u32>(std::min<u64>(busy_ticks / 1750 + u64(std::max(frames, 0)) * 1275, ~0u));
}

u64 BusyTicks(Core::System& system)
{
  const auto& timing = system.GetCoreTiming();
  return timing.GetTicks() - timing.GetIdleTicks();
}

// Until the process that does the above is through with it.
void WaitForRecordedStates(Core::System& system, Player& player)
{
  const s64 until = NowMs() + 20 * 1000;
  while (Core::GetState(system) != Core::State::Stopping && NowMs() < until &&
         !player.cache.NoStarts() && !player.cache.CheckedTo())
  {
    std::this_thread::sleep_for(std::chrono::milliseconds(5));
    player.cache.Poll();
  }
}

// Once all of a recording was played: the states for it.
void PackStates(Player& player, int last, bool dual_core)
{
  const Settings& s = *TheSettings();
  if (s.recorded_out.empty() || player.filling || s.to >= 0 || last < 0)
    return;
  const s64 began = NowMs();
  player.cache.Flush();
  player.cache.Poll();
  const std::vector<u8> states = RecordedStates::Pack(
      player.cache, player.compat_hash, last, dual_core);
  SharedFile out;
  const bool ok = !states.empty() && out.OpenWriter(s.recorded_out) && out.Shorten(0) &&
                  out.Append(states.data(), states.size());
  NOTICE_LOG_FMT(ROLLBACK, "Replay: packed {} KB of states in {} ms{}", states.size() >> 10,
                 NowMs() - began, ok ? "" : ", but couldn't store them");
  if (ok)
  {
    std::printf("lk {\"recorded_states\":\"made\"}\n");
    std::fflush(stdout);
  }
}

// Splits a run at the states that were stored while it was recorded, if there are any and other
// processes to share it with.
void FindStretches(Player& player)
{
  const Settings& s = *TheSettings();
  const int helpers = s.helper ? 0 : HelpersWanted();
  if (!player.cache.Shares() || (helpers == 0 && !s.helper) ||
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
  player.cache.StoreMarker(
      {static_cast<u32>(player.seen_from), PodraceReplay::kMarkerSeen, 0, state_frame});
  player.seen_from = state_frame;
}

void Redraw();

void NoteRepairs(Player& player, const std::vector<PodraceReplay::Marker>& markers)
{
  for (const auto& marker : markers)
  {
    if (marker.kind == PodraceReplay::kMarkerDesync)
      player.repairs.push_back(marker.frame);
  }
}

// Takes in what has come of a run that's still going.
void PollLive(Player& player)
{
  player.next_poll_ms = NowMs() + LIVE_POLL_EVERY_MS;
  std::vector<PodraceReplay::Marker> markers;
  player.live_state = player.live->Poll(&player.recording, &markers);
  NoteRepairs(player, markers);
  player.last = static_cast<int>(player.recording.size()) - 1;
  s_last.store(player.last, std::memory_order_relaxed);
}

void StartLive(Core::System& system, Player& player)
{
  const std::string& path = TheSettings()->path;
  player.ring.Reset(system);
  player.has_rooms = player.has_clock = true;
  player.port = std::make_unique<RingPort>(system, 0, false, CHECKSUM_EVERY);
  ReplayArt::Load(Orca::GetEnv("ORCA_LINK_REPLAY_ART"));
  player.live.emplace();
  if (player.live->Open(path))
    PollLive(player);
  else
    player.live_state = PodraceReplay::Follower::State::Broken;
  TouchActivity();
  NOTICE_LOG_FMT(ROLLBACK, "Replay: {} frames so far of a run that's going, from {}",
                 player.recording.size(), path);
}

// Waits, on the CPU thread, until enough of the run has come to go on at `frame`.
void WaitForRun(Core::System& system, Player& player, int frame)
{
  s_mute_audio.store(true, std::memory_order_relaxed);
  s_live_waiting.store(true, std::memory_order_relaxed);
  const s64 began = NowMs();
  s64 last_draw = began;
  while (Core::GetState(system) != Core::State::Stopping &&
         player.live_state == PodraceReplay::Follower::State::Going &&
         player.last < frame + LIVE_BEHIND)
  {
    PollLive(player);
    if (const s64 now = NowMs(); now - last_draw >= 100)
    {
      Redraw();
      last_draw = now;
    }
    std::this_thread::sleep_for(std::chrono::milliseconds(10));
  }
  s_live_waiting.store(false, std::memory_order_relaxed);
  NOTICE_LOG_FMT(ROLLBACK, "Replay: waited {} ms for the run at frame {}", NowMs() - began, frame);
  player.port->ResetPacing();
}

void Start(Core::System& system, Player& player)
{
  const Settings& s = *TheSettings();
  player.started = true;
  if (s.live)
  {
    StartLive(system, player);
    return;
  }
  auto loaded = PodraceReplay::Load(s.path);
  player.console = std::move(loaded.console);
  ConsoleReplay::SetPlaying(!player.console.Empty());
  player.recording = std::move(loaded.frames);
  NoteRepairs(player, loaded.markers);
  player.has_rooms = !loaded.rooms.empty();
  player.has_clock =
      !player.console.Empty() || std::ranges::any_of(loaded.markers, [](const auto& marker) {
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
  if (VideoExport::Wanted() && player.last < last)
  {
    player.video_last = player.last;
    player.last = std::min(player.last + VIDEO_TAIL, last);
  }
  player.state_gap = std::clamp(player.last / MAX_STATES, MIN_STATE_GAP, MAX_STATE_GAP);
  player.seeked = s.from > 0 || s.start > 0;
  player.port = std::make_unique<RingPort>(system, 0, VideoExport::Wanted(), CHECKSUM_EVERY);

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
    player.compat_hash = CacheCompatHash(system, player.loaded_initial_state);
    player.cache.Init(s.path, s.places, player.compat_hash,
                      // A video only reads the states that are there.
                      s.follow || VideoExport::Wanted() || StateCheck::Wanted() ?
                          ReplayCache::Role::Follow :
                      s.helper ? ReplayCache::Role::Help :
                                 ReplayCache::Role::Write,
                      SharedBudget(), s.helper);
    if (s.use_recorded && (!s.prepare || StateCheck::Wanted()))
      UseRecordedStates(system, player);
    // A video is quicker from there than without.
    if (s.use_recorded && (s.prepare || VideoExport::Wanted()))
      WaitForRecordedStates(system, player);
    player.filling = s.use_recorded && s.prepare && HasCheckedStates(player);
    // The first jump of whoever watches gets all of the processor.
    const s64 until = NowMs() + FILL_AFTER_MS;
    while (player.filling && !player.cache.Watching() && NowMs() < until &&
           Core::GetState(system) != Core::State::Stopping)
    {
      std::this_thread::sleep_for(std::chrono::milliseconds(10));
    }
    PollCache(player);
    if (s.prepare)
    {
      if (player.filling)
      {
        player.has_rooms = player.has_clock = true;
        player.holes = {{0, player.last + 1}};
      }
      else
      {
        FindHoles(player);
      }
      FindStretches(player);
    }
  }

  if (s.view)
    ReplayArt::Load(Orca::GetEnv("ORCA_LINK_REPLAY_ART"));

  if (s.prepare || VideoExport::Wanted())
  {
    Orca::GiveWayOnGpu();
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
  VideoExport::End(system.GetCoreTiming().GetTicks(),
                   !error && reason.starts_with("end of the ") && !player.console.Differs());
  player.watch.Close();
  player.tracker.Reset(system);
  if (player.unpacking.valid())
    player.unpacking.wait();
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
    player.last_shows_kept_picture = prog->shows_kept_picture;
    return;
  }
  if (prog->level >= 0 && prog->level != player.last_level)
  {
    player.last_level = prog->level;
    *level_changed = true;
    const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerLevel, 0,
                                  prog->level};
    AddMarkerSorted(m);
    if (!player.OnlyForward())
      player.cache.StoreMarker(m);
    if (TheSettings()->prepare)
      Report(m);
  }
  if (loading != player.last_loading)
  {
    player.last_loading = loading;
    if (loading)
    {
      player.kept_picture = player.drawn ? frame : -1;
      const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerLoad, 1,
                                    prog->pending};
      AddMarkerSorted(m);
      if (!player.OnlyForward())
        player.cache.StoreMarker(m);
    }
  }
  if (prog->paused != player.last_paused)
  {
    player.last_paused = prog->paused;
    if (prog->paused)
    {
      player.kept_picture = player.drawn ? frame : -1;
      const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerPause, 1, 0};
      AddMarkerSorted(m);
      if (!player.OnlyForward())
        player.cache.StoreMarker(m);
    }
  }
  if (player.last_shows_kept_picture && !prog->shows_kept_picture)
  {
    const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerKeptPicture,
                                  PodraceReplay::kKeptPictureGone, 0};
    player.wipes.push_back(m);
    if (!player.OnlyForward())
      player.cache.StoreMarker(m);
  }
  // On the way to another level, the picture is the one from when its load began.
  const bool leaving = loading && prog->pending != prog->level;
  if (!std::exchange(player.last_shows_kept_picture, prog->shows_kept_picture) &&
      prog->shows_kept_picture && !leaving && !prog->paused)
  {
    player.kept_picture = player.drawn ? frame : -1;
    const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerKeptPicture, 0, 0};
    player.wipes.push_back(m);
    if (!player.OnlyForward())
      player.cache.StoreMarker(m);
  }
}

// Since when the game draws nothing at `frame`, as far as that is known, or -1.
int FrozenSince(const Player& player, int frame)
{
  const auto since = PodraceReplay::FrozenSince(player.frozen, static_cast<u32>(frame));
  return since ? static_cast<int>(*since) : -1;
}

// Notes where the game stops drawing and where it goes on. To call for each frame that is about to be
// played, before player.drawn says whether that is seen.
void SampleDrawing(Player& player, int frame)
{
  const bool nothing = !OpcodeDecoder::g_drew_anything.exchange(false, std::memory_order_relaxed);
  // What was played up to here is from before a jump.
  if (player.landed)
  {
    player.drew_nothing.reset();
    return;
  }
  if (!nothing)
    player.stale = !player.drawn;
  const bool same = player.drew_nothing == nothing;
  // The one who played the frames before may have seen it freeze.
  const bool needless = !player.drew_nothing && !nothing && !TheSettings()->prepare &&
                        FrozenSince(player, frame) < 0;
  player.drew_nothing = nothing;
  if (same || needless)
    return;
  const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerFrozen,
                                static_cast<u8>(nothing ? 1 : 0), 0};
  player.frozen.insert(
      std::ranges::upper_bound(player.frozen, m.frame, {}, &PodraceReplay::Marker::frame), m);
  if (!player.OnlyForward())
    player.cache.StoreMarker(m);
}

// Why reaching the end doesn't show that the inputs alone gave the whole run, or null if it does.
const char* Doubt(const Player& player)
{
  if (player.differs)
    return "it stopped matching the run";
  if (!player.repairs.empty())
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
  if (!player.repairs.empty())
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

// The marker of the last picture that the game kept up to `frame`, or -1.
int KeptPictureAt(const Player& player, int frame)
{
  const auto last = [&](std::span<const PodraceReplay::Marker> markers) {
    const auto marker = PodraceReplay::KeptPictureMarker(markers, static_cast<u32>(frame));
    return marker ? static_cast<int>(*marker) : -1;
  };
  std::lock_guard lock(s_ui_mutex);
  return std::max(last(s_markers), last(player.wipes));
}

// Whether what is drawn at `frame` stays on screen because the game draws nothing after it.
bool DrawsFrozenPicture(const Player& player, int frame)
{
  const int since = FrozenSince(player, frame + FROZEN_PICTURE_FRAMES);
  return since >= 0 && frame <= since;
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
      if (TheSettings()->view)
        player.cache.SetWatching();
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
  // A video's launcher waits as long as this goes on.
  if ((TheSettings()->prepare || VideoExport::Wanted()) && now >= player.next_status_ms)
  {
    player.next_status_ms = now + STATUS_EVERY_MS;
    ReportStatus(player, "seeking",
                 player.stretches.empty() ?
                     fmt::format("{}/{}/{}", player.seek_begin, frame, player.target) :
                     fmt::format("0/{}/{}", SeenFrames(player), player.target));
  }
  if (TheSettings()->prepare)
    return;
  if (frame > player.target - ARRIVE_FRAMES || KeptPictureAt(player, frame + 1) >= frame ||
      DrawsFrozenPicture(player, frame))
  {
    // The picture that stays on screen builds on the ones before it. The one that the game keeps
    // when a pause, a load or a wipe begins is drawn over the frame before that and its first one.
    // Another stays because the game draws none after it.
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

// Whoever prepares has to check all of the memory. So does a video, unless all was prepared.
bool NeedsWhole(const Player& player)
{
  return (TheSettings()->prepare && !player.filling) ||
         (VideoExport::Wanted() && !HasCheckedStates(player));
}

// The last state at or before `target` that this process may go on from.
std::optional<int> Nearest(const Player& player, int target)
{
  return NeedsWhole(player) ? player.cache.NearestWhole(target) : player.cache.Nearest(target);
}

// Whether the right picture at `to` is worth playing from `from` on for.
bool WorthGoingBack(const Player& player, int from, int to)
{
  return to - from <= GO_BACK_WORTH || HasCheckedStates(player);
}

// The latest state worth jumping to on the way to the target. From one at the target itself, the
// picture there is what was on screen before the jump. Where the run is still being prepared, that
// beats playing the part before it.
int JumpLimit(const Player& player)
{
  if (VideoExport::Wanted())
    return std::max(player.target - VIDEO_LEAD, 0);
  const int limit = std::max(player.target - (ARRIVE_FRAMES - 1), 0);
  const int there = Nearest(player, player.target).value_or(0);
  return WorthGoingBack(player, Nearest(player, limit).value_or(0), there) ? limit : there;
}

// Goes to the last usable state at or before `limit`. False if there is none.
bool Jump(Core::System& system, Player& player, int limit, int* frame)
{
  player.unchecked_state.reset();
  player.tracker.Reset(system);
  while (const auto best = Nearest(player, limit))
  {
    const Rollback::MachineImage* image = player.cache.Load(*best);
    const bool whole = !player.cache.LeavesOut(*best);
    // If it is damaged, it is forgotten now.
    if (!image || (!whole && NeedsWhole(player)))
      continue;
    player.ring_running = false;
    if (!player.ring.RestoreImage(system, *image))
      return false;
    player.whole = whole;
    if (whole)
      player.last_whole = *best;
    *frame = *best;
    player.last_checked_frame = -1;
    player.jumped = player.landed = true;
    player.seen_from = *best;
    player.clock.Jumped();
    player.stored_busy = BusyTicks(system);
    player.stored_frame = *best;
    return true;
  }
  return false;
}

// The marker of the kept picture that the game shows at `frame` when it isn't there, or -1. Also if
// the game is known to be done with it before the target, as then nobody gets to see it.
int MissingPicture(Core::System& system, const Player& player, int frame)
{
  const auto progress = PodraceReplay::ReadLsw1Progress(system);
  const int marker = progress && progress->shows_kept_picture ? KeptPictureAt(player, frame) : -1;
  if (marker <= 0 || marker == player.kept_picture)
    return -1;
  const bool gone = std::ranges::any_of(player.wipes, [&](const PodraceReplay::Marker& m) {
    return m.flags == PodraceReplay::kKeptPictureGone && static_cast<int>(m.frame) > frame &&
           static_cast<int>(m.frame) <= player.target - ARRIVE_FRAMES;
  });
  return gone ? -1 : marker;
}

// A jump into a pause, a wipe or a load leaves out the frame whose picture the game shows there, so
// goes to that first. OnBoundary goes on with the seek once it's drawn. True if it moved.
// `landed`: the frame before this one wasn't played either, so a load's picture isn't there.
bool FetchPicture(Core::System& system, Player& player, int* frame, bool landed)
{
  const int kept = MissingPicture(system, player, *frame);
  int frozen = landed ? FrozenSince(player, *frame + 1) : -1;
  // Nor does anybody see that one if the game draws again before the target.
  if (frozen != FrozenSince(player, std::max(*frame + 1, player.target - ARRIVE_FRAMES + 1)))
    frozen = -1;
  int from = kept;
  int until = kept;
  if (frozen > 0)
  {
    const int first = std::max(frozen - FROZEN_PICTURE_FRAMES, 1);
    from = kept > 0 ? std::min(kept, first) : first;
    until = std::max(kept, frozen);
  }
  if (from < 0)
    return false;
  // Only the one state to play from may be there so far.
  if (player.unpacking.valid())
    WaitForRecordedStates(system, player);
  const auto before = Nearest(player, from - 1);
  if (!before || !WorthGoingBack(player, *before, from) || !Jump(system, player, from - 1, frame))
    return false;
  player.fetching = until;
  return true;
}

// Goes to the start of the next part to play. True if it is elsewhere.
bool NextHole(Core::System& system, Player& player, int* frame)
{
  // Without such a state further on, what was played before is played again up to there.
  const auto from = Nearest(player, player.holes.front().first);
  return from && *from > *frame && Jump(system, player, *from, frame);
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
      at = Nearest(player, std::min(at, to - 1)).value_or(0);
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
    // The recording's own leave out some memory.
    matches = CaptureSeekImage(system, &image, nullptr, player.filling) &&
              GameHash(image) == leads_to;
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
  player.fetching = -1;
  // Already on screen, unless the seek before this one was still on its way.
  if (requested == player.running && *frame == player.running + 1 &&
      player.target <= player.running &&
      (player.rough || MissingPicture(system, player, *frame) < 0))
  {
    player.target = requested;
    return true;
  }
  player.seeked = true;

  if (player.rough)
  {
    // Don't show an older picture on the way to a later one. The pointer may not even be moving:
    // each click on the timeline starts like this.
    const auto best = Nearest(player, requested);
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
  const int limit = JumpLimit(player);
  // For one step back, what is in the frame buffer is close enough. Showing the frames before it
  // would make holding the key flicker.
  const int kept = requested == player.running - 1 ? requested : limit;
  if (requested < *frame && player.ring_running && player.ring.Has(kept) &&
      player.ring.Load(system, kept))
  {
    player.landed = true;
    player.last_checked_frame = -1;
    *frame = kept;
    FetchPicture(system, player, frame, requested != player.running - 1);
    *moved = true;
    return true;
  }
  // Forcing an undo window before a paused click can skip the only state in a level.
  const auto best = Nearest(player, limit);
  if (requested >= *frame && (!best || *best <= *frame + JUMP_WORTH))
  {
    *moved = FetchPicture(system, player, frame, false) || *moved;
    return true;
  }
  if (Jump(system, player, limit, frame))
  {
    FetchPicture(system, player, frame, true);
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
  player.filling = false;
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
  int requested = s_requested_frame.exchange(-1, std::memory_order_acq_rel);
  // For Tools/podrace/check-gc-seeking.py: a jump once the first one has its picture on screen.
  static int s_then = std::atoi(("0" + Orca::GetEnv("YG_REPLAY_THEN")).c_str());
  if (s_then > 0 && !player.seeking && player.running >= TheSettings()->from + 3)
    requested = std::exchange(s_then, 0);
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
    const int state = Nearest(player, requested).value_or(-1);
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

// Whether the frames that were played since a jump are as they were when the run was prepared, as
// far as that has got.
bool MatchesPrepared(Player& player, std::string* why)
{
  for (auto it = player.unchecked_frames.begin(); it != player.unchecked_frames.end();)
  {
    const auto expected = player.cache.Check(it->first);
    if (!expected)
    {
      ++it;
      continue;
    }
    if (it->second != *expected)
    {
      *why = fmt::format("it no longer matches the run (Desync at frame {}: {:016x} here, {:016x} "
                         "when it was prepared)",
                         it->first, it->second, *expected);
      return false;
    }
    ++player.checked;
    it = player.unchecked_frames.erase(it);
  }
  return true;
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
  if (!player.whole)
  {
    player.last_checked_frame = frame;
    if (!PodraceReplay::IsRepairedAfter(player.repairs, static_cast<u32>(frame)))
      player.unchecked_frames[frame] = UsedRamHash(system);
    return MatchesPrepared(player, why);
  }
  const u64 actual = RamChecksum({memory.GetRAM(), memory.GetRamSize()}, mem2);
  if (actual != expected && PodraceReplay::IsRepairedAfter(player.repairs, static_cast<u32>(frame)))
  {
    // The recording player's own game was wrong here, and the inputs give what replaced it.
    NOTICE_LOG_FMT(ROLLBACK, "Replay: frame {} differs, but the games were matched again after it",
                   frame);
    player.last_checked_frame = frame;
    return true;
  }
  if (actual != expected)
  {
    *why = fmt::format("it no longer matches the run (Desync at frame {}: {:016x} here, {:016x} "
                       "there)",
                       frame, actual, expected);
    return false;
  }
  player.last_checked_frame = frame;
  ++player.checked;
  if (player.cache.Shares() && !player.cache.Check(frame))
    player.cache.StoreCheck(frame, UsedRamHash(system));
  if (player.unchecked_state)
  {
    player.cache.Store(player.unchecked_state->first, std::move(player.unchecked_state->second));
    NoteSeen(player, player.unchecked_state->first);
    player.unchecked_state.reset();
  }
  return true;
}

// A console's run has samples of the game instead of checksums. A difference is shown and marked,
// and the rest can still be watched, but it is never verified after that.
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
  if ((!s.view && !s.prepare) || player.OnlyForward())
    return;
  // While preparing, those of the run itself don't count: they go once it is done.
  const auto nearest =
      s.prepare ? player.cache.NearestPrepared(frame) : player.cache.Nearest(frame);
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
  // It stores far more than this, so a seek doesn't have to either.
  if (s.follow)
    gap = player.state_gap * (player.seeking ? 8 : 4);
  // Past this part's share of the budget, spread the rest out.
  if (player.stretch)
  {
    if (player.cache.OwnBytes() > player.cache.OwnBudget() * 3 / 4)
      gap *= 4;
  }
  else if (s.prepare && player.cache.OwnBytes() > player.cache.OwnBudget() / 8 +
                                                      player.cache.OwnBudget() * 7 / 8 * frame /
                                                          (player.last + 1))
  {
    gap *= 4;
  }
  if (nearest && frame - *nearest < gap)
    return;
  SeekChange change = player.cache.TakeSpare();
  const int last_whole = std::max(player.last_whole, player.cache.NearestWhole(frame).value_or(0));
  const bool whole =
      player.whole && (player.cache.WasDistrusted() || frame - last_whole >= WHOLE_STATE_EVERY);
  const bool leave_out = frame > 0 && !whole;
  const u64 busy = BusyTicks(system);
  change.cost = PlayingCost(busy - std::exchange(player.stored_busy, busy),
                            frame - std::exchange(player.stored_frame, frame));
  if (!leave_out)
    player.last_whole = frame;
  if (!s.prepare)
  {
    if (CaptureSeekImage(system, &change.image, nullptr, leave_out))
      player.cache.StoreAsync(frame, std::move(change.image));
    return;
  }
  if (!player.tracker.Capture(system, &change, leave_out))
    return;
  if (frame > 0)
    player.unchecked_state.emplace(frame, std::move(change));
  else
    player.cache.Store(frame, std::move(change));
}

// Keeps the last frames for stepping back, whenever they are likely to be wanted.
void StoreStep(Core::System& system, Player& player, int frame)
{
  if (!TheSettings()->view || player.OnlyForward() || player.rough)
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
  {
    if (const auto bytes = SharedFile::ReadAll(file))
      codes.assign(bytes->begin(), bytes->end());
  }
  // States have parts of the disc that they came from.
  const auto disc = DiscRefs::BootReader();
  const std::string key = fmt::format(
      "v6|disc={:016x}|dc={}|fl={}|init={}|{}|{}|codes={:016x}{}", disc ? disc->Hash() : 0, system.IsDualCoreMode() ? 1 : 0, Orca::FastLoads() ? 1 : 0,
      has_initial_state ? 1 : 0, Orca::GetEnv("ORCA_NAME_P1"), Orca::GetEnv("ORCA_NAME_P2"),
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

bool Live()
{
  return Enabled() && TheSettings()->live;
}

bool Preparing()
{
  return Enabled() && TheSettings()->prepare;
}

bool Rushing()
{
  return s_rush.load(std::memory_order_relaxed);
}

float PictureShare()
{
  return s_picture_share.load(std::memory_order_relaxed);
}

bool HidesPointer()
{
  return Enabled() && !s_controls_shown.load(std::memory_order_relaxed);
}

void OnThrottle(Core::System& system)
{
  Player& player = ThePlayer();
  if (!player.started || player.ended || player.seeking || TheSettings()->prepare)
    return;
  const u64 now = system.GetCoreTiming().GetTicks();
  if (now < player.boundary_ticks + system.GetSystemTimers().GetTicksPerSecond() / 10)
    return;
  if (player.live)
  {
    // The player's own game was done with this load sooner, so catch up with it.
    if (NowMs() >= player.next_poll_ms)
      PollLive(player);
    const bool rush = player.last >= player.running + LIVE_BEHIND;
    s_rush.store(rush, std::memory_order_relaxed);
    s_mute_audio.store(rush, std::memory_order_relaxed);
    return;
  }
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
  if (StateCheck::Wanted())
  {
    bool done = false;
    const auto state = player.check.OnBoundary(system, player.cache, player.ring, frame, &done);
    frame = state.value_or(frame);
    if (done || frame > player.last)
    {
      End(system, player,
          fmt::format("compared {} stored states, {} differ", player.check.Compared(),
                      player.check.Different()),
          false);
      return std::nullopt;
    }
    if (!std::exchange(player.seeking, true))
      player.port->SetCatchingUp(true);
    s_show_seek_preview = true;  // Pictures are compared too
    player.running = frame;
    ApplyConsole(system, player, frame);
    player.port->SetPads(frame, player.recording[frame].pads);
    return state || moved ? std::optional<int>(frame) : std::nullopt;
  }
  if (frame == 0 && s.prepare)
  {
    if (const auto progress = PodraceReplay::ReadLsw1Progress(system))
      player.clock.Start(progress->clock_us);
    // Go on where an earlier viewing left off.
    if (player.cache.CompleteTo().value_or(-1) >= player.last)
    {
      End(system, player, "already prepared", false);
      return std::nullopt;
    }
    // The launcher shows this after a check, as nothing has been played.
    if (!player.cache.Shares())
    {
      End(system, player, "Podrace couldn't get the memory for it.", false);
      return std::nullopt;
    }
    if (player.stretches.empty())
      moved = NextHole(system, player, &frame) || moved;
  }
  else if (frame == 0 && !player.OnlyForward() &&
           Nearest(player, JumpLimit(player)).value_or(0) > JUMP_WORTH)
  {
    moved = Jump(system, player, JumpLimit(player), &frame) || moved;
    FetchPicture(system, player, &frame, true);
  }

  PollControllerShortcuts(player);
  if (player.live)
  {
    if (NowMs() >= player.next_poll_ms)
      PollLive(player);
    if (frame > player.last)
      WaitForRun(system, player, frame);
    const int too_far = player.last_loading ? LIVE_TOO_FAR_LOADING : LIVE_TOO_FAR;
    if (frame >= player.target && player.last > frame + LIVE_BEHIND + too_far)
    {
      player.target = player.last - LIVE_BEHIND;
      s_seek_started_ms.store(NowMs(), std::memory_order_relaxed);
      new_target = true;
    }
    if (frame > player.last && player.live_state == PodraceReplay::Follower::State::Broken)
    {
      End(system, player, "the run can't be read", true);
      return std::nullopt;
    }
  }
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

    if (player.fetching >= 0 && frame > player.fetching)
    {
      // Its picture is there now.
      player.fetching = -1;
      const int limit = JumpLimit(player);
      if (Nearest(player, limit).value_or(0) > frame)
        moved = Jump(system, player, limit, &frame) || moved;
    }
    else if (frame == player.target && player.fetching < 0 && !s.prepare && !player.OnlyForward() &&
             std::exchange(player.stale, false))
    {
      // Only on the way here it turned out that nothing is drawn here.
      moved = FetchPicture(system, player, &frame, true) || moved;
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
      {
        player.cache.MarkComplete(player.last);
        PackStates(player, player.last, system.IsDualCoreMode());
      }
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
    if (!player.differs && !MatchesRun(system, player, frame, &why))
    {
      if (player.live)
      {
        // The rest can still be worth watching.
        ERROR_LOG_FMT(ROLLBACK, "Replay: {}", why);
        player.differs = true;
        ReportStatus(player, "failed", why);
        break;
      }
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
        player.unchecked_frames.clear();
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
          const PodraceReplay::Marker m{static_cast<u32>(frame), PodraceReplay::kMarkerDesync, 0,
                                        0};
          player.cache.StoreMarker(m);
          Report(m);
          // Up to there it can still be watched.
          PackStates(player, frame - 1, system.IsDualCoreMode());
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
        !player.OnlyForward() && player.fetching < 0 &&
        Nearest(player, JumpLimit(player)).value_or(0) > frame + JUMP_WORTH * 2)
    {
      if (Jump(system, player, JumpLimit(player), &frame))
      {
        FetchPicture(system, player, &frame, true);
        moved = true;
      }
    }
    break;
  }

  if (NowMs() >= player.next_poll_ms && !player.OnlyForward())
    PollCache(player);
  SampleDrawing(player, frame);
  bool level_changed = false;
  SampleLiveMarkers(system, player, frame, &level_changed);
  player.watch.Sample(system, frame);
  player.watch.Write(frame + 1);
  player.running = frame;
  s_frame.store(frame, std::memory_order_relaxed);
  ApplySpeed(system, player);
  UpdateSeek(player, frame, new_target);
  player.drawn = player.seeking ? s_show_seek_preview : !s_skip_render_frame;
  if (s.prepare && player.cache.Has(frame))
    NoteSeen(player, frame);
  if (VideoExport::Wanted() && !player.seeking)
    VideoExport::Begin(system.GetCoreTiming().GetTicks());
  if (player.video_last >= 0 && frame == player.video_last + 1)
    VideoExport::Quiet(system.GetCoreTiming().GetTicks());
  StoreState(system, player, frame, level_changed);
  StoreStep(system, player, frame);
  ApplyConsole(system, player, frame);
  player.port->SetPads(frame, player.recording[frame].pads);
  player.boundary_ticks = system.GetCoreTiming().GetTicks();
  return moved ? std::optional<int>(frame) : std::nullopt;
}
}  // namespace Rollback::LinkReplay
