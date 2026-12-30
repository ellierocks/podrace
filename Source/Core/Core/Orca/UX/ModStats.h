// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <string>
#include <vector>

#include "Common/CommonTypes.h"

struct ImDrawList;

// A mod's mod_stat: this player's own frame rate or ping, in the game's lettering. The two players'
// numbers differ and Podrace compares all of the game's memory, so the game only says where they
// go. They are drawn over its picture.
namespace Orca::UX
{
struct PictureArea;

// mod_stat's arguments (Launcher/gc/mod.h).
struct ModStat
{
  enum Kind : u32
  {
    FPS,
    PING,
  };
  enum Align : u32
  {
    LEFT,
    CENTRE,
    RIGHT,
  };
  u32 kind;
  float x, y, size;
  u32 colour, align;
};
// Whether it can be drawn: these come from the game's memory, where a mod can write anything.
bool Drawable(const ModStat& stat);

// What the numbers say. Driven by a clock, so that tests can run it.
class StatValues
{
public:
  // A new frame is on the screen.
  void FrameShown(double now_ms);
  // The round trip measured now, or -1 without one.
  void Ping(double now_ms, int round_trip_ms);
  // Such as "60 fps", or empty without a value.
  std::string Text(u32 kind) const;

private:
  // The times and the counts at the last three looks, half a second apart. The newest is the last.
  std::array<double, 3> m_at{};
  std::array<u32, 3> m_count{};
  u32 m_frames = 0;
  u32 m_looks = 0;
  int m_fps = -1;

  // The lowest of each half second.
  double m_ping_since = 0;
  int m_lowest = -1;
  int m_ping = -1;
};

// What the mods want drawn over the frame that the game just drew. Any thread.
void SetModStats(std::vector<ModStat> stats);
void InitModStats();
void ShutdownModStats();
// On the video thread, over the game's picture.
void DrawModStats(ImDrawList* draw, const PictureArea& picture);
}  // namespace Orca::UX
