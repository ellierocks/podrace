// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <atomic>
#include <chrono>
#include <deque>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include <juice/juice.h>

#include "Common/CommonTypes.h"
#include "Core/Orca/Session/DirectCrypto.h"
#include "Core/Orca/Session/DirectLink.h"

namespace Orca::Net
{
// The two kinds of datagram: the game's packets, and keepalives, which carry a report.
constexpr u8 KIND_PACKET = 1;
constexpr u8 KIND_KEEPALIVE = 2;

// One path to the other player: an ICE agent with its keys, counters and measurements. A rebuild
// makes a new one with the next generation (DirectLink.cpp).
struct DirectPath : std::enable_shared_from_this<DirectPath>
{
  using Clock = std::chrono::steady_clock;
  // How many packets may arrive at once before the rate below applies (TakeToken).
  static constexpr double FLOOD_BURST = 64;
  // Token bucket on delivered packets, a second. An honest peer sends one per frame, or one every
  // 4 ms while stalled, well under this. Excess datagrams are dropped, so a modified peer holding
  // the keys can't flood Receive on the emulator thread.
  static constexpr double FLOOD_RATE = 300;
  // Keeps recent transmit timestamps for RTT echo matching across high-ping stalls without
  // wrapping.
  static constexpr size_t SENT_RING = 256;

  DirectPath();

  DirectLink::Impl* owner = nullptr;
  // Tells callbacks from this path's agent from an earlier one's.
  const u64 serial;
  u16 generation = 0;
  // Set before the agent can call back or be sent on; cleared under the send mutex before it is
  // destroyed.
  juice_agent_t* agent = nullptr;
  std::atomic<int> state{JUICE_STATE_DISCONNECTED};

  std::mutex m;  // guards everything below
  bool keyed = false;
  DirectCrypto::Cipher tx_cipher, rx_cipher;
  u64 tx_counter = 0;
  DirectCrypto::ReplayWindow replay;
  // The newest datagram received (echoed back for the peer's round trip), and when.
  u64 echo_counter = 0;
  Clock::time_point echo_at{};
  u32 last_echo_used = 0;
  // When each recent counter went out (indexed by counter % SENT_RING).
  std::array<std::pair<u64, Clock::time_point>, SENT_RING> sent_at{};
  std::deque<int> rtt_us;
  std::optional<Clock::time_point> last_rx;
  Clock::time_point last_tx{};
  u64 sent = 0, received = 0, auth_drops = 0, replays = 0;
  // The game's packets (not keepalives) sent and received on this link, and the latest counts the
  // peer reported (Report): what it sent, and what of this side's it received.
  u64 packets_sent = 0, packets_received = 0;
  std::optional<u64> peer_sent, peer_received;
  // One-way loss of the game's packets, in permille (-1: not measured yet). In: the peer's packets
  // that didn't arrive here, from its reported sent count against this side's received count at
  // each report. Out: this side's that didn't arrive there, as the peer reports it.
  int loss_in_permille = -1;
  int loss_out_permille = -1;
  std::optional<Clock::time_point> loss_window_at;
  u64 loss_window_sent = 0, loss_window_received = 0;
  // Tests only (Test("blackhole")): this path drops the game's packets on the way out and keeps
  // sending keepalives, as a path that loses large datagrams would.
  std::atomic<bool> blackhole{false};
  // Sends on the caller's thread, sealing included: the longest, the total, and how many took over
  // a millisecond.
  int max_send_us = 0;
  u64 send_us_total = 0, sends_timed = 0, slow_sends = 0;

  // Deliver's token bucket (TakeToken), under DirectLink::Impl::inbox_mutex, and the authentic
  // packets it dropped (readable from anywhere).
  double tokens = FLOOD_BURST;
  std::optional<Clock::time_point> tokens_at;
  std::atomic<u64> flood_drops{0};

  // Under inbox_mutex: whether a packet arriving now may be delivered.
  bool TakeToken(Clock::time_point now);
  bool Selected() const;
  // A datagram of `kind` carrying `payload`; nothing before the keys are in.
  std::optional<std::vector<u8>> Seal(u8 kind, std::string_view payload);
  // The payload of an authentic, not-yet-seen datagram on this path (`kind` says which); else
  // nothing.
  std::optional<std::string> Open(const u8* data, size_t size, u8* kind);
  // A keepalive's payload: how many of the game's packets this side sent and received here, and the
  // loss it measured on the way in.
  std::string Report();
  // Under m: the median of the recent round trips (-1: none yet).
  int MedianRttMs() const;

private:
  void MeasureLossIn(Clock::time_point now);
};
}  // namespace Orca::Net
