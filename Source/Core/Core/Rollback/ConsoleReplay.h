// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <array>
#include <optional>
#include <span>
#include <string>
#include <vector>
#include "Common/CommonTypes.h"

namespace Core
{
class System;
}
namespace Rollback
{
// The .dol's big-endian PAD1 sectors survive conversion to PODR. Playback uses
// timing inputs only. Never restore an observed RNG, level or player state.
class ConsoleReplay
{
public:
  struct StartingSave
  {
    struct File
    {
      std::array<u8, 64> dentry{};
      std::vector<u8> data;
    };
    // 0 = no memory card in Slot A; otherwise card size in Mbits (4, 8, 16, 32, 64, 128).
    u16 card_mbits = 0;
    std::vector<File> files;
  };

  static std::optional<StartingSave> ParseStartingSave(std::span<const u8> payload);
  static u16 ClampCardMbits(u16 mbits);

  bool SetStartingSave(std::span<const u8> payload);
  const std::optional<StartingSave>& GetStartingSave() const { return m_starting_save; }

  bool Append(std::span<const u8> sector, size_t frames);
  enum class Sampled
  {
    Nothing,
    Match,
    FirstDifference,
  };
  // Compares the game with the console's sample for this frame, if it has one.
  Sampled Check(Core::System& system, u32 frame, std::string* why);
  // Gives the game the console's timing for this frame.
  void Apply(Core::System& system, u32 frame);
  // Whether the running game plays a console's run back. Loads then come from an instant drive.
  static bool Playing();
  static void SetPlaying(bool playing);
  bool Differs() const { return !m_difference.empty(); }
  const std::string& Difference() const { return m_difference; }
  bool Empty() const { return m_samples.empty(); }
  u32 Length() const { return m_length; }

private:
  struct Event
  {
    u32 frame;
    u8 load, timing;
    u16 animations;
    u8 card;
    u64 pushes;
  };
  struct Sample
  {
    u32 frame;
    std::array<u32, 8> values;
    bool loading;
  };
  std::optional<StartingSave> m_starting_save;
  std::vector<Event> m_events;
  std::vector<Sample> m_samples;
  u32 m_run = 0, m_length = 0;
  // The title screen's movie played. Later versions of podrace.dol stop it.
  bool m_title_movies = false;
  std::string m_difference;
};
}  // namespace Rollback
