// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "Common/CommonTypes.h"

namespace InputCommon
{
// How the launcher measured a GameCube controller's stick on the adapter (Shape in
// Launcher/podrace/src/pc_stick.rs). 32767 is as far as the adapter's numbers go.
struct StickShape
{
  std::array<double, 2> rest;
  // The furthest it goes to the right, then on every 45 degrees counterclockwise.
  std::array<std::array<double, 2>, 8> ways;
};

struct StickTuning
{
  std::optional<StickShape> shape;
  // Of full tilt, with the game's own dead zone in it. At or under that one, it changes nothing.
  double dead_zone = 0;
};

// How far a good stick is tilted at the adapter's 100, and what the game's PADClamp takes off that
// (Core/Orca/Games/Lsw1/PadClamp.h).
constexpr double STICK_FULL = 100;
constexpr double GAME_DEAD_ZONE = 0.15;

// By adapter port. `shapes` is as in "1:0,0,...;2:..." (a port, then 18 numbers) and `dead_zones` as in
// "1:20,2:35" (a port, then percent). A text that can't be read counts as empty.
std::array<StickTuning, 4> ReadStickTunings(std::string_view shapes, std::string_view dead_zones);

// Whether the gamepad there now is another type than a port's calibration was made on. `gamepads` is as
// in "1:SDL/0/DualSense<tab>2:SDL/1/Xbox 360 Controller", and `devices` are the connected ones.
bool IsAnotherGamepad(std::string_view gamepads, int port, const std::vector<std::string>& devices);

// Has a stick rest in the middle, reach as far as a good one, and start past its dead zone. What is left
// of the tilt still goes from nothing to full.
void TuneStick(const StickTuning& tuning, u8* x, u8* y);
}  // namespace InputCommon
