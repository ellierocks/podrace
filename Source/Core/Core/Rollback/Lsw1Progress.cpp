// SPDX-License-Identifier: GPL-2.0-or-later

// What LEGO Star Wars is doing, read from its memory, and the levels, rooms and times a replay
// notes from it (PodraceReplay.h).

#include "Core/Rollback/PodraceReplay.h"

#include <algorithm>
#include <cstring>
#include <utility>
#include <vector>

#include <fmt/format.h>

#include "Common/Swap.h"
#include "Core/CoreTiming.h"
#include "Core/HW/Memmap.h"
#include "Core/HW/SystemTimers.h"
#include "Core/Orca/Games/Lsw1/Nameplates.h"
#include "Core/Orca/Profile.h"
#include "Core/System.h"

namespace Rollback::PodraceReplay
{
namespace
{
// The level-table index being played, the one loading (-1 when none), pause flag, and
// room-split signals matching ellierocks767/autosplitters (lsw1).
constexpr u32 kLsw1LevelAddress = 0x804093AC;
constexpr u32 kLsw1PendingLevelAddress = 0x804093B0;
constexpr u32 kLsw1PausedAddress = 0x8040912C;
// The game draws a picture that it kept behind a menu or a load, or wipes from it to the next room
// (fn_8009E8B4).
constexpr u32 kLsw1KeptPictureAddress = 0x80408F20;
constexpr u32 kLsw1WipeAddress = 0x80408F14;
constexpr u32 kLsw1CardAddress = 0x8040a434;
constexpr u32 kLsw1FreePlayAddress = 0x804091F8;
constexpr u32 kLsw1StatusSkipHookAddress = 0x800A170C;
constexpr u32 kLsw1ScenePlayingAddress = 0x8040AFAC;
constexpr u32 kLsw1SceneAddress = 0x8040AFB0;
constexpr u32 kLsw1DoorAddress = 0x801DC964;
// The save table's chapters, 8 bytes each: unlocked, complete, True Jedi, minikit built, canisters.
constexpr u32 kLsw1ChaptersAddress = 0x803E03A8;
constexpr size_t kLsw1ChapterStride = 8;
constexpr s32 kLsw1Diner = 123;

struct ChapterRange
{
  s32 first;
  s32 last;
  const char* short_name;
};

constexpr ChapterRange kChapters[] = {
    {0, 6, "Negotiations"},  {7, 13, "Invasion"},    {14, 22, "Escape"},     {23, 32, "Podrace"},
    {33, 43, "Theed"},       {44, 50, "Darth Maul"}, {52, 61, "Kamino"},     {62, 71, "Factory"},
    {72, 75, "Jedi Battle"}, {76, 78, "Gunship"},    {79, 83, "Dooku"},      {86, 87, "Coruscant"},
    {88, 97, "Chancellor"},  {98, 99, "Grievous"},   {100, 104, "Kashyyyk"}, {105, 110, "Ruin"},
    {111, 115, "Vader"},     {119, 122, "Bonus"},
};

constexpr s32 kOutroLevels[] = {5, 12, 21, 30, 31, 42, 59, 60, 74, 82, 95, 96};
constexpr s32 kVehicleStarts[] = {23, 76, 86};

const ChapterRange* ChapterRangeOf(s32 level)
{
  for (const auto& c : kChapters)
  {
    if (level >= c.first && level <= c.last)
      return &c;
  }
  return nullptr;
}

std::optional<s32> ChapterOf(s32 level)
{
  if (const auto* c = ChapterRangeOf(level))
    return c->first;
  return std::nullopt;
}

bool EndsChapter(s32 request)
{
  for (s32 o : kOutroLevels)
  {
    if (o == request)
      return true;
  }
  for (const auto& c : kChapters)
  {
    if (c.last == request)
      return true;
  }
  return false;
}

struct RoomRule
{
  enum class Kind
  {
    Enter,
    Leave,
    Level,
  };
  s32 chapter;
  Kind kind;
  const char* door;
  s32 level;
  const char* next_name;
};

constexpr RoomRule kRoomRules[] = {
    {0, RoomRule::Kind::Enter, "door_to_hangar", -1, "Negotiations · Hangar"},
    {7, RoomRule::Kind::Enter, "door_into_ruins1", -1, "Invasion · Ruins 1"},
    {7, RoomRule::Kind::Enter, "door_into_ruins2", -1, "Invasion · Ruins 2"},
    {7, RoomRule::Kind::Leave, "door_into_ruins2", -1, "Invasion · Swamp"},
    {7, RoomRule::Kind::Enter, "door_swamp", -1, "Invasion · Swamp"},
    {14, RoomRule::Kind::Enter, "RescueA_RescueB", -1, "Escape · Room 2"},
    {14, RoomRule::Kind::Enter, "RescueB_RescueC", -1, "Escape · Room 3"},
    {14, RoomRule::Kind::Enter, "RescueC_RescueE", -1, "Escape · Room 4"},
    {33, RoomRule::Kind::Enter, "retakeA_retakeB", -1, "Theed · Room 2"},
    {33, RoomRule::Kind::Enter, "retakeB_retakeD", -1, "Theed · Room 3"},
    {33, RoomRule::Kind::Enter, "retakeD_retakeE", -1, "Theed · Room 4"},
    {33, RoomRule::Kind::Enter, "retakeE_retakeF", -1, "Theed · Room 5"},
    {33, RoomRule::Kind::Enter, "Palace_Hangar", -1, "Theed · Hangar"},
    {52, RoomRule::Kind::Enter, "door1in", -1, "Kamino · Room 2"},
    {52, RoomRule::Kind::Enter, "door10out", -1, "Kamino · Room 3"},
    {52, RoomRule::Kind::Leave, "door10out", -1, "Kamino · Room 4"},
    {52, RoomRule::Kind::Enter, "door2corr", -1, "Kamino · Corridor"},
    {52, RoomRule::Kind::Enter, "door_bossout", -1, "Kamino · Boss"},
    {62, RoomRule::Kind::Enter, "door_4", -1, "Factory · Room 2"},
    {62, RoomRule::Kind::Enter, "door_3in", -1, "Factory · Room 3"},
    {62, RoomRule::Kind::Enter, "door_5in", -1, "Factory · Room 4"},
    {62, RoomRule::Kind::Enter, "door_6in", -1, "Factory · Room 5"},
    {62, RoomRule::Kind::Enter, "door_8out", -1, "Factory · Boss"},
    {76, RoomRule::Kind::Enter, "GunshipA_mid", -1, "Gunship · Part 2"},
    {76, RoomRule::Kind::Enter, "GunshipA_B", -1, "Gunship · Core"},
    {79, RoomRule::Kind::Enter, "door_main_in", -1, "Dooku · Boss"},
    {88, RoomRule::Kind::Enter, "door_grev", -1, "Chancellor · Grievous"},
    {88, RoomRule::Kind::Level, "", 89, "Chancellor · Cruiser B"},
    {88, RoomRule::Kind::Level, "", 90, "Chancellor · Cruiser C"},
    {88, RoomRule::Kind::Level, "", 91, "Chancellor · Cruiser D"},
    {88, RoomRule::Kind::Level, "", 92, "Chancellor · Cruiser E"},
    {88, RoomRule::Kind::Level, "", 93, "Chancellor · Cruiser F"},
    {100, RoomRule::Kind::Enter, "door_to_beach", -1, "Kashyyyk · Beach"},
    {100, RoomRule::Kind::Enter, "door_to_swamp", -1, "Kashyyyk · Swamp"},
    {100, RoomRule::Kind::Enter, "door_to_forest", -1, "Kashyyyk · Forest"},
    {105, RoomRule::Kind::Enter, "door_to_inside", -1, "Ruin · Inside"},
    {105, RoomRule::Kind::Level, "", 109, "Ruin · Temple C"},
    {105, RoomRule::Kind::Enter, "door_to_control", -1, "Ruin · Control"},
    {111, RoomRule::Kind::Level, "", 113, "Vader · Room 2"},
    {111, RoomRule::Kind::Level, "", 114, "Vader · Room 3"},
    {111, RoomRule::Kind::Enter, "door_fight", -1, "Vader · Fight"},
    {44, RoomRule::Kind::Enter, "door_2", -1, "Darth Maul · Room 2"},
    {44, RoomRule::Kind::Enter, "door_3", -1, "Darth Maul · Room 3"},
    {44, RoomRule::Kind::Level, "", 48, "Darth Maul · Room 4"},
    {44, RoomRule::Kind::Enter, "door_8", -1, "Darth Maul · Boss"},
};
static_assert(sizeof(kRoomRules) / sizeof(kRoomRules[0]) <= 64);

std::string DefaultRoomName(s32 level)
{
  if (const auto* c = ChapterRangeOf(level))
  {
    if (c->first == 23)
      return "Podrace · Lap 1";
    return fmt::format("{} · Room 1", c->short_name);
  }
  if (const char* name = Lsw1LevelName(level))
    return name;
  return fmt::format("Level {}", level);
}
}  // namespace

std::optional<Lsw1Progress> ReadLsw1Progress(Core::System& system)
{
  const Orca::Profile* profile = Orca::ActiveProfile();
  if (!profile || profile->game_id != Orca::UX::Lsw1::GAME_ID)
    return std::nullopt;
  const auto read_u32 = [&](u32 address) -> std::optional<u32> {
    const std::span<u8> span = system.GetMemory().GetSpanForAddress(address);
    if (span.size() < 4)
      return std::nullopt;
    u32 be = 0;
    std::memcpy(&be, span.data(), sizeof(be));
    return Common::swap32(be);
  };
  const auto read_s16 = [&](u32 address) -> std::optional<s16> {
    const std::span<u8> span = system.GetMemory().GetSpanForAddress(address);
    if (span.size() < 2)
      return std::nullopt;
    u16 be = 0;
    std::memcpy(&be, span.data(), sizeof(be));
    return static_cast<s16>(Common::swap16(be));
  };
  const auto level = read_u32(kLsw1LevelAddress);
  const auto pending = read_u32(kLsw1PendingLevelAddress);
  if (!level || !pending)
    return std::nullopt;
  Lsw1Progress out;
  out.level = static_cast<s32>(*level);
  out.pending = static_cast<s32>(*pending);
  out.paused = read_u32(kLsw1PausedAddress).value_or(0) != 0;
  out.shows_kept_picture = read_u32(kLsw1KeptPictureAddress).value_or(0) != 0 ||
                           read_u32(kLsw1WipeAddress).value_or(0) != 0;
  out.card = read_u32(kLsw1CardAddress).value_or(0);
  out.free_play = read_u32(kLsw1FreePlayAddress).value_or(0);
  out.status_skip = (read_u32(kLsw1StatusSkipHookAddress).value_or(0) >> 26) == 18;
  out.scene_playing = read_u32(kLsw1ScenePlayingAddress).value_or(0);
  out.scene = read_u32(kLsw1SceneAddress).value_or(0);
  if (out.scene >= 0x80000000u && out.scene < 0x817ffff0u)
  {
    if (const auto header = read_u32(out.scene + 8);
        header && *header >= 0x80000000u && *header < 0x817ffff0u)
    {
      out.scene_music = read_s16(*header + 4).value_or(-1) != -1;
    }
  }
  const std::span<u8> door_span = system.GetMemory().GetSpanForAddress(kLsw1DoorAddress);
  if (door_span.size() >= 16)
  {
    size_t len = 0;
    while (len < 16 && door_span[len] != 0)
      ++len;
    out.door.assign(reinterpret_cast<const char*>(door_span.data()), len);
  }
  const std::span<u8> table = system.GetMemory().GetSpanForAddress(kLsw1ChaptersAddress);
  if (table.size() >= kLsw1SaveChapters * kLsw1ChapterStride)
  {
    for (size_t i = 0; i < kLsw1SaveChapters; ++i)
    {
      const u8* const chapter = table.data() + i * kLsw1ChapterStride;
      u16 value = static_cast<u16>(chapter[4] << 8);
      for (int bit = 0; bit < 4; ++bit)
        value |= chapter[bit] != 0 ? 1 << bit : 0;
      out.chapters[i] = value;
    }
  }
  const u64 ticks = system.GetCoreTiming().GetTicks();
  const u64 per_second = system.GetSystemTimers().GetTicksPerSecond();
  out.clock_us = ticks / per_second * 1000000 + ticks % per_second * 1000000 / per_second;
  return out;
}

namespace
{
constexpr s64 RefreshesUs(s64 count)
{
  return count * 1001000 / 60;
}
}  // namespace

void FrameClock::Start(u64 us)
{
  Reset();
  m_started = true;
  m_base_us = us;
}

void FrameClock::Note(u32 frame, u64 us, s64 tolerance_us, std::vector<Marker>* out)
{
  const s64 expected =
      static_cast<s64>(m_noted_us) + RefreshesUs(s64{frame - m_noted_frame} * m_noted_step);
  if (std::abs(static_cast<s64>(us) - expected) <= tolerance_us)
    return;
  m_noted_frame = frame;
  m_noted_us = us;
  m_noted_step = m_steady ? m_step : 1;
  out->push_back(Marker{frame, kMarkerClock, m_noted_step, static_cast<s32>((us + 500) / 1000)});
}

void FrameClock::Update(u32 frame, const Lsw1Progress& cur, bool exact, std::vector<Marker>* out)
{
  if (!m_started)
    Start(cur.clock_us);
  const u64 us = cur.clock_us - std::min(cur.clock_us, m_base_us);
  if (std::exchange(m_jumped, false))
  {
    m_steady = false;
    // Anything but what's expected, so that it's noted.
    Note(frame, us, -1, out);
  }
  else
  {
    const s64 took = static_cast<s64>(us) - static_cast<s64>(m_us);
    const u8 step = static_cast<u8>(std::clamp<s64>((took * 60 + 500500) / 1001000, 1, 255));
    m_steady = std::exchange(m_step, step) == step;
  }
  m_frame = frame;
  m_us = us;
  exact |= std::exchange(m_level, cur.level) != cur.level;
  exact |= std::exchange(m_pending, cur.pending) != cur.pending;
  Note(frame, us, exact ? 500 : 17000, out);
}

void FrameClock::Finish(std::vector<Marker>* out)
{
  if (m_started)
    Note(m_frame, m_us, 500, out);
}

void Lsw1ProgressMarkers::Update(u32 frame, const Lsw1Progress& cur, std::vector<Marker>* out)
{
  for (size_t i = 0; i < cur.chapters.size(); ++i)
  {
    if (std::exchange(m_chapters[i], cur.chapters[i]) != cur.chapters[i])
      out->push_back(Marker{frame, kMarkerChapter, static_cast<u8>(i), cur.chapters[i]});
  }
  // The flag may change anywhere, but only counts in a level.
  const bool in_level = cur.level >= 0 && cur.level < kLsw1FirstHubLevel;
  const bool free_play = in_level && cur.free_play != 0;
  if (std::exchange(m_free_play, free_play) != free_play)
    out->push_back(Marker{frame, kMarkerFreePlay, 0, free_play ? 1 : 0});
  // The game keeps the level in `pending` through its intro text, until the picture wipes to it.
  const bool loading = cur.pending >= 0;
  if (std::exchange(m_loading, loading) && !loading)
    out->push_back(Marker{frame, kMarkerLoad, 0, cur.level});
}

void Lsw1RoomTracker::Reset()
{
  m_has_prev = false;
  m_prev = {};
  m_taken = 0;
  m_laps = 0;
  m_chapter_ended.reset();
  m_run_ended = false;
  m_active = false;
  m_active_start = 0;
  m_active_level = -1;
  m_active_flags = 0;
  m_active_name.clear();
}

// New Game asks for the Diner at once. Load Game does once the card has been read.
u8 Lsw1RoomTracker::TitleChoice(const Lsw1Progress& cur) const
{
  if (!m_has_prev || cur.level != kLsw1Title || m_prev.pending == kLsw1Diner ||
      cur.pending != kLsw1Diner)
    return 0;
  return (m_prev.level == kLsw1Title && m_loaded) || cur.card == kLsw1CardLoad ? kRoomContinue :
                                                                                 kRoomNewGame;
}

void Lsw1RoomTracker::Update(u32 frame, const Lsw1Progress& cur, std::vector<RoomSplit>* out)
{
  if (!out)
    return;
  auto close_active = [&](u8 kind) {
    if (m_active && frame > m_active_start && !m_active_name.empty())
    {
      out->push_back(
          RoomSplit{m_active_start, frame, m_active_level, kind, m_active_flags, m_active_name});
    }
    m_active = false;
    m_active_name.clear();
  };
  auto start_room = [&](s32 level, u8 flags, std::string name) {
    m_active = true;
    m_active_start = frame;
    m_active_level = level;
    m_active_flags = flags;
    m_active_name = std::move(name);
  };

  const u8 choice = TitleChoice(cur);
  if (!m_has_prev || m_prev.level != kLsw1Title || cur.level != kLsw1Title)
    m_loaded = false;
  m_loaded |= cur.card == kLsw1CardLoad;
  if (!m_has_prev)
  {
    m_prev = cur;
    m_has_prev = true;
    if (cur.level >= 0 && cur.level < kLsw1FirstHubLevel)
      start_room(cur.level, 0, DefaultRoomName(cur.level));
    return;
  }

  const Lsw1Progress old = m_prev;
  m_prev = cur;

  const auto old_ch = ChapterOf(old.level);
  const auto cur_ch = ChapterOf(cur.level);
  if (old_ch != cur_ch)
  {
    m_taken = 0;
    m_laps = 0;
    if (m_chapter_ended != cur_ch)
      m_chapter_ended.reset();
  }

  if (choice)
  {
    if (choice == kRoomNewGame)
    {
      m_run_ended = false;
      out->push_back(
          RoomSplit{frame, 0, kLsw1Title, kRoomNewGame, kRoomFlagAnyPercent, "New Game"});
    }
    else
    {
      out->push_back(RoomSplit{frame, 0, kLsw1Title, kRoomContinue, 0, "Continue"});
    }
  }

  // Check boss end scenes (Darth Maul Any% end, Vader, ANH).
  const bool scene_started = (cur.scene != old.scene && cur.scene != 0) ||
                             (old.scene_playing == 0 && cur.scene_playing != 0);
  auto is_end_scene = [&](s32 chapter, const char* door) {
    return cur_ch == chapter && cur.door == door && scene_started && cur.scene_music;
  };
  if (!m_run_ended && is_end_scene(44, "door_8"))
  {
    m_run_ended = true;
    close_active(kRoomChapterEnd);
    out->push_back(RoomSplit{frame, 0, cur.level, kRoomRunEnd,
                             kRoomFlagAnyPercent | kRoomFlagMaulEnd, "Darth Maul (Any% End)"});
    return;
  }
  // Runs don't take the episodes in order, so these can come after Darth Maul.
  if (is_end_scene(111, "door_fight"))
  {
    close_active(kRoomChapterEnd);
    out->push_back(RoomSplit{frame, 0, cur.level, kRoomRunEnd, 0, "Darth Vader (Outro)"});
    return;
  }
  if (is_end_scene(119, "door_from_room2"))
  {
    close_active(kRoomChapterEnd);
    out->push_back(RoomSplit{frame, 0, cur.level, kRoomRunEnd, 0, "A New Hope (Outro)"});
    return;
  }

  // Chapter end on outro/status request (including Nocuts Noships vehicle skip).
  bool chapter_split = false;
  if (cur.pending != old.pending && cur.pending >= 0)
  {
    const bool skipping = cur.status_skip && cur.free_play == 0;
    bool vehicle_skip = false;
    if (skipping)
    {
      for (s32 v : kVehicleStarts)
      {
        if (v == cur.pending)
          vehicle_skip = true;
      }
    }
    if (vehicle_skip)
    {
      chapter_split = true;
    }
    else if (const auto req_ch = ChapterOf(cur.pending);
             req_ch && EndsChapter(cur.pending) && m_chapter_ended != req_ch)
    {
      m_chapter_ended = req_ch;
      chapter_split = true;
    }
  }
  if (chapter_split)
  {
    close_active(kRoomChapterEnd);
    return;
  }

  // Any% room-split rules (Podrace laps + 45 door/level triggers).
  const bool moved_door = old.door != cur.door;
  if (cur_ch == 23 && moved_door && cur.door == "door_B" && m_laps < 2)
  {
    ++m_laps;
    close_active(kRoomSplit);
    start_room(cur.level, kRoomFlagAnyPercent, fmt::format("Podrace · Lap {}", m_laps + 1));
    return;
  }
  for (size_t i = 0; i < sizeof(kRoomRules) / sizeof(kRoomRules[0]); ++i)
  {
    if ((m_taken & (1ull << i)) != 0)
      continue;
    const RoomRule& r = kRoomRules[i];
    const bool here = cur_ch == r.chapter || ChapterOf(cur.pending) == r.chapter;
    bool reached = false;
    if (r.kind == RoomRule::Kind::Enter)
      reached = here && moved_door && cur.door == r.door;
    else if (r.kind == RoomRule::Kind::Leave)
      reached = here && moved_door && old.door == r.door;
    else
      reached = cur.level == r.level && old.level != r.level;
    if (reached)
    {
      m_taken |= (1ull << i);
      close_active(kRoomSplit);
      start_room(cur.level >= 0 ? cur.level : r.chapter, kRoomFlagAnyPercent, r.next_name);
      return;
    }
  }

  // Entering a chapter (or leaving a chapter to Diner/Title/Ending).
  if (cur.level != old.level)
  {
    if (cur.level >= 0 && cur.level < kLsw1FirstHubLevel && cur_ch != old_ch)
    {
      close_active(kRoomSplit);
      start_room(cur.level, kRoomFlagAnyPercent, DefaultRoomName(cur.level));
    }
    else if (cur.level >= kLsw1FirstHubLevel || cur.level < 0)
    {
      close_active(kRoomSplit);
    }
    else if (!m_active && cur.level >= 0 && cur.level < kLsw1FirstHubLevel &&
             !EndsChapter(cur.level))
    {
      start_room(cur.level, 0, DefaultRoomName(cur.level));
    }
  }
}

void Lsw1RoomTracker::Finish(u32 frame, std::vector<RoomSplit>* out)
{
  if (!out || !m_active)
    return;
  if (frame > m_active_start && !m_active_name.empty())
  {
    out->push_back(RoomSplit{m_active_start, frame, m_active_level, kRoomSplit, m_active_flags,
                             m_active_name});
  }
  m_active = false;
}

const char* Lsw1LevelName(s32 level)
{
  if (level >= 0 && level <= 6)
    return "Negotiations";
  if (level >= 7 && level <= 13)
    return "Invasion of Naboo";
  if (level >= 14 && level <= 22)
    return "Escape from Naboo";
  if (level >= 23 && level <= 32)
    return "Mos Espa Podrace";
  if (level >= 33 && level <= 43)
    return "Retake Theed Palace";
  if (level >= 44 && level <= 50)
    return "Darth Maul";
  if (level == 51)
    return "Episode I Ending";
  if (level >= 52 && level <= 61)
    return "Discovery on Kamino";
  if (level >= 62 && level <= 71)
    return "Droid Factory";
  if (level >= 72 && level <= 75)
    return "Jedi Battle";
  if (level >= 76 && level <= 78)
    return "Gunship Cavalry";
  if (level >= 79 && level <= 83)
    return "Count Dooku";
  if (level == 84 || level == 85)
    return "Episode II Ending";
  if (level >= 86 && level <= 87)
    return "Battle over Coruscant";
  if (level >= 88 && level <= 97)
    return "Chancellor in Peril";
  if (level >= 98 && level <= 99)
    return "General Grievous";
  if (level >= 100 && level <= 104)
    return "Defense of Kashyyyk";
  if (level >= 105 && level <= 110)
    return "Ruin of the Jedi";
  if (level >= 111 && level <= 115)
    return "Darth Vader";
  if (level >= 116 && level <= 118)
    return "Episode III Ending";
  if (level >= 119 && level <= 122)
    return "Bonus";
  if (level == 123)
    return "Dexter's Diner";
  if (level == 124)
    return "Title";
  if (level == 125)
    return "Credits";
  return nullptr;
}
}  // namespace Rollback::PodraceReplay
