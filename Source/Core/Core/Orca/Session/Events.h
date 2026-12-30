// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <functional>

#include "Common/CommonTypes.h"

// What a link run tells the overlay. The run owns the data; readers get copies and callbacks.
namespace Orca::Events
{
// Link health, refreshed about once a second. Any thread.
struct LinkStats
{
  bool online = false;  // the other player is connected
  int delay = 0;        // input delay, in frames
  double rollbacks_per_second = 0;
  int deepest_rollback = 0;  // frames, in the last second
  int stalls = 0;            // frames the game waited for a friend's input, in total
  int round_trip_ms = -1;  // to the room server; -1 before the first
  // How friends' inputs arrive (worst of them): 0 relay, 1 direct link, 2 direct link through TURN;
  // and that link's round trip (-1: none).
  int transport = 0;
  int link_rtt_ms = -1;
  // That link's one-way loss of game packets over the last few seconds, in permille (-1: not
  // measured): friends' packets lost on the way in, and this machine's lost on the way out.
  int loss_in_permille = -1;
  int loss_out_permille = -1;
  int stalled_ms = 0;  // how long the game has been stalled on a friend's input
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
