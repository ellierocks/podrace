// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <functional>

#include "Common/CommonTypes.h"

// What a link run tells the overlay. The run owns the data; readers get copies and callbacks.
namespace Orca::Events
{
// How the link is doing, refreshed every frame. Any thread.
struct LinkStats
{
  bool online = false;     // the other player is connected
  int round_trip_ms = -1;  // to the other player and back (-1: not measured yet)
  int stalled_ms = 0;      // how long the game has been stalled on the other player's input
};
LinkStats GetLinkStats();

// During a stall, every few milliseconds on the CPU thread: how long so far. The overlay redraws
// the last frame from here, since nothing is presented during a stall.
using StallCallback = std::function<void(int stalled_ms)>;
void SetStallCallback(StallCallback callback);

// How much longer than one video frame (`frame_ms`) the game took over a frame in emulated time:
// a load, the same on every machine and on a Wii. 0 unless it took 1.5 frames or more, and never
// more than this machine took past one frame (`wall_ms`), so a jump in emulated time adds nothing.
double GameHeldMs(double emulated_ms, double wall_ms, double frame_ms);

// Called by the session.
void PublishLinkStats(const LinkStats& stats);
void NotifyStall(int stalled_ms);
}  // namespace Orca::Events
