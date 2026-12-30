// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

// Seat parking (Config::allow_park): one player has dropped out, so the other plays without
// rollback and the parked one watches its inputs arrive.

#include "Core/Orca/Session/Session.h"

#include <algorithm>
#include <climits>
#include <cmath>

#include <fmt/format.h>

namespace Orca::Net
{
namespace
{
// How far ahead the active seat runs without acks from the parked one (~15 s).
constexpr int MAX_PARK_LEAD = 900;
// The longest the active seat waits for a parked one that lags to catch up before it wakes.
constexpr int MAX_WAKE_WAIT_FRAMES = 15;
// How many frames both machines hold the button that woke a player, so the game sees it pressed.
constexpr int PARK_WAKE_FRAMES = 2;
// The inputs the parked player keeps in hand against jitter.
constexpr int PARK_WATCH_BUFFER = 3;
// After a park, one frame of lead is given back every this many.
constexpr int PARK_REBALANCE_INTERVAL = 3;
}  // namespace

void Session::SetParkPolicy(bool local_can_park, bool peer_can_park, bool local_wants_wake,
                            std::optional<Pad> wake_pad)
{
  m_local_can_park = local_can_park;
  m_peer_can_park = peer_can_park;
  m_local_wants_wake = local_wants_wake;
  if (m_park.epoch > 0 && m_park.seat == m_config.local_seat && m_park.until == NEVER)
  {
    if (local_wants_wake && wake_pad)
      m_local_wake_pad = wake_pad;
  }
  else
  {
    m_local_wake_pad.reset();
  }
}

bool Session::IsParkedAt(int seat, int frame) const
{
  if (!m_config.allow_park)
    return false;
  if (m_park.epoch > 0 && m_park.seat == seat && frame >= m_park.from && frame < m_park.until)
    return true;
  for (const ParkPlan& prev : m_prev_parks)
  {
    if (prev.seat == seat && frame >= prev.from && frame < prev.until)
      return true;
  }
  return false;
}

std::optional<Pad> Session::ParkedPadAt(int seat, int frame) const
{
  if (!m_config.allow_park)
    return std::nullopt;
  const auto check = [seat, frame](const ParkPlan& p) -> std::optional<Pad> {
    if (p.epoch <= 0 || p.seat != seat || frame < p.from)
      return std::nullopt;
    if (frame < p.until)
      return Pad{};
    if (p.until != NEVER && p.wake_frames > 0 && frame < p.until + p.wake_frames)
      return p.wake_pad;
    return std::nullopt;
  };
  if (const auto pad = check(m_park))
    return pad;
  for (const ParkPlan& prev : m_prev_parks)
  {
    if (const auto pad = check(prev))
      return pad;
  }
  return std::nullopt;
}

bool Session::LocalSeatParked() const
{
  return IsParkedAt(m_config.local_seat, m_frame);
}

bool Session::PeerSeatParked() const
{
  return IsParkedAt(m_peer, m_frame);
}

bool Session::AnySeatParked() const
{
  return LocalSeatParked() || PeerSeatParked();
}

bool Session::ParkUnparking() const
{
  if (!m_config.allow_park || m_park.epoch <= 0 || m_park.seat != m_config.local_seat)
    return false;
  if (m_park.until != NEVER)
    return m_frame < m_park.End();
  return m_local_wants_wake || !m_local_can_park;
}

int Session::ParkBufferedFrames() const
{
  return m_config.allow_park ? std::max(0, m_received - m_frame + 1) : 0;
}

bool Session::MustWaitForActiveSeat()
{
  if (!ParkedPadAt(m_config.local_seat, m_frame).has_value())
  {
    m_park_waiting = false;
    m_park_buffering = false;
    return false;
  }
  // Parked spectator (including deterministic wake frames): wait for the active seat's confirmed
  // pad before running `m_frame`, so we never speculate, roll back, or count pacing waits as
  // stalls. When running dry during steady watching (not unparking), refill to PARK_WATCH_BUFFER
  // frames so ordinary high-ping jitter does not stall every frame.
  const bool unparking = ParkUnparking();
  if (unparking)
    m_park_buffering = false;
  if (m_frame > ConfirmedFrame())
  {
    if (!unparking)
      m_park_buffering = true;
    m_park_waiting = true;
    return true;
  }
  if (m_park_buffering && ParkBufferedFrames() < PARK_WATCH_BUFFER)
  {
    m_park_waiting = true;
    return true;
  }
  m_park_buffering = false;
  if (m_park_waiting)
  {
    m_park_waiting = false;
    m_game.ResetPacing();
  }
  return false;
}

bool Session::ParkLeadCapped() const
{
  // Active seat safety cap while the peer is parked: don't outrun an unacking peer past
  // MAX_PARK_LEAD frames so m_local stays bounded if the peer disconnects.
  return PeerSeatParked() && m_frame - m_acked > MAX_PARK_LEAD;
}

void Session::RebalanceAfterPark()
{
  // One frame given back every few, until the lead the park left is shed.
  if (m_park_rebalance_waits <= 0 || m_frame < m_park_rebalance_next)
    return;
  if (--m_park_rebalance_waits == 0)
    ClearTimeSync();
  m_wait_pending = true;
  m_park_rebalance_next = m_frame + PARK_REBALANCE_INTERVAL;
}

void Session::ApplyPark(const ParkPlan& incoming)
{
  if (incoming.epoch <= 0 || incoming.seat < 0 || incoming.seat > 1 || incoming.from < 0 ||
      incoming.until < incoming.from || incoming.until > NEVER || incoming.wake_frames < 0 ||
      incoming.wake_frames > 4 || (incoming.until == NEVER && incoming.wake_frames != 0))
  {
    Fail("Invalid park plan");
    return;
  }
  // Only the active seat (1 - incoming.seat) may author a plan for incoming.seat.
  if (incoming.seat != m_config.local_seat)
  {
    Fail("Wrong seat authored park plan");
    return;
  }
  if (incoming.epoch < m_park.epoch)
    return;
  if (incoming.epoch == m_park.epoch)
  {
    if (incoming.seat != m_park.seat || incoming.from != m_park.from)
    {
      Fail("Peer changed active park plan");
      return;
    }
    if (incoming.until == m_park.until && incoming.wake_frames == m_park.wake_frames &&
        incoming.wake_pad == m_park.wake_pad)
      return;
    // An older copy of the plan, from before its end was chosen, came late.
    if (incoming.until == NEVER)
      return;
    if (m_park.until != NEVER)
    {
      Fail("Peer moved park unpark frame");
      return;
    }
    if (incoming.until != NEVER)
    {
      m_park.until = incoming.until;
      m_park.wake_frames = incoming.wake_frames;
      m_park.wake_pad = incoming.wake_pad;
      const int end = m_park.End();
      m_last_unpark_frame = end;
      m_local_wake_pad.reset();
      m_snapshots_released = false;
      std::erase_if(m_local,
                    [this, end](const auto& e) { return e.first >= m_park.from && e.first < end; });
      ClearTimeSync();
      AdvanceReceived();
    }
    return;
  }
  if (incoming.epoch > m_park.epoch + 1)
  {
    Fail("Peer skipped park epoch");
    return;
  }
  // New epoch (m_park.epoch + 1), authored by the other player to park this one.
  if (m_park.epoch > 0)
  {
    if (m_park.until == NEVER || incoming.from < m_park.End())
    {
      Fail("Overlapping park epoch");
      return;
    }
    m_prev_parks.push_back(m_park);
  }
  m_park = incoming;
  ++m_stats.park_episodes;
  const int end = m_park.End();
  if (m_park.until != NEVER)
  {
    m_last_unpark_frame = end;
    m_local_wake_pad.reset();
  }
  ClearTimeSync();
  // Drop any pre-sampled local inputs inside [from, end): those frames use deterministic pads.
  std::erase_if(m_local,
                [this, end](const auto& e) { return e.first >= m_park.from && e.first < end; });
  // If we already speculated any frame in [from, end) with a different pad, roll back to it.
  // Because the active seat always chooses from > its last sent frame, from > ConfirmedFrame()
  // here, so a snapshot at or before `from` is guaranteed to exist.
  for (auto it = m_used.lower_bound(m_park.from); it != m_used.end() && it->first < end; ++it)
  {
    const auto expected = ParkedPadAt(m_park.seat, it->first);
    if (it->first < m_frame && expected && it->second[m_park.seat] != *expected)
      m_dirty = std::min(m_dirty, it->first);
  }
  AdvanceReceived();
}

void Session::UpdatePark()
{
  if (m_resim_until >= 0 || m_dirty != INT_MAX)
    return;

  // Currently authoring an open park for the other player: check whether to unpark.
  if (m_park.epoch > 0 && m_park.seat == m_peer && m_park.until == NEVER)
  {
    const bool forced_unpark = !m_peer_can_park;
    const bool wake_requested = m_peer_park_wake == m_park.epoch;
    if (forced_unpark || wake_requested)
    {
      const int lag = m_frame - m_remote_frame;
      const int expected_lag = std::max(0, RoundTripFrames() - m_delay);
      if (forced_unpark || lag - expected_lag <= m_config.max_rollback ||
          ++m_wake_wait_frames >= MAX_WAKE_WAIT_FRAMES)
      {
        if (wake_requested && m_peer_wake_pad)
        {
          // One-way wake: apply the peer's wake pad deterministically starting right after the
          // newest pad already sent so both machines agree with zero rollback.
          m_park.until = std::max({m_frame, m_last_sent_pad + 1, m_park.from});
          m_park.wake_frames = PARK_WAKE_FRAMES;
          m_park.wake_pad = *m_peer_wake_pad;
        }
        else
        {
          // Forced unpark (no wake pad): start live speculation after both `m_frame` and any
          // already-sent pad so SaveForBoundary snapshots the first speculative frame cleanly.
          m_park.until = std::max({m_frame + 1, m_last_sent_pad + 1, m_park.from});
          m_park.wake_frames = 0;
          m_park.wake_pad = Pad{};
        }
        m_last_unpark_frame = m_park.End();
        m_wake_wait_frames = 0;
        m_peer_wake_pad.reset();
        m_snapshots_released = false;
        ClearTimeSync();
        // While parked, the watching peer could only run confirmed frames from us, so on high-ping
        // links it trails us by roughly (one_way - delay) frames. Shed that structural lead gently
        // right away (1 frame every PARK_REBALANCE_INTERVAL frames) so we do not stall waiting for
        // its first live inputs or sit at double rollback depth for seconds after unparking.
        if (m_config.time_sync)
        {
          int one_way = 0;
          if (m_typical_rtt)
          {
            one_way = static_cast<int>(std::ceil(FramesFromMs(*m_typical_rtt / 2.0) - 1e-6));
          }
          else if (m_peer_rtt)
          {
            one_way = (RoundTripFrames() + 1) / 2;
          }
          else
          {
            const int observed = std::max(0, m_frame - m_remote_frame);
            one_way = (observed + m_delay + 1) / 2;
          }
          m_park_rebalance_waits = std::clamp(one_way - m_delay, 0, m_config.max_rollback);
          m_park_rebalance_next = m_frame + 1;
        }
        AdvanceReceived();
      }
    }
    return;
  }

  // Can we start a new park for the other player?
  const int prev_end = m_park.End();
  const bool previous_done =
      m_park.epoch == 0 || (m_park.until != NEVER && m_frame >= prev_end &&
                            ConfirmedFrame() >= prev_end && m_acked >= prev_end);
  if (!previous_done || m_local_can_park || !m_peer_can_park)
    return;
  const int next_epoch = m_park.epoch + 1;
  if (m_peer_park_want != next_epoch)
    return;
  // Require at least one confirmed frame from the peer before ever parking.
  if (ConfirmedFrame() < 0)
    return;

  if (m_park.epoch > 0)
    m_prev_parks.push_back(m_park);
  const int newest_remote = std::max(m_received, m_remote.empty() ? -1 : m_remote.rbegin()->first);
  const int from = std::max({m_frame + m_delay, m_last_sent_pad + 1, newest_remote + 1});
  m_park = ParkPlan{next_epoch, m_peer, from, NEVER, 0, Pad{}};
  m_wake_wait_frames = 0;
  m_peer_wake_pad.reset();
  m_park_rebalance_waits = 0;
  ++m_stats.park_episodes;
  ClearTimeSync();
}

void Session::EnsureUnparkedLocalInputs(const Pad& local_pad)
{
  for (int frame = m_frame; frame <= m_frame + m_delay; ++frame)
  {
    if (!ParkedPadAt(m_config.local_seat, frame).has_value())
      m_local.try_emplace(frame, local_pad);
  }
}

void Session::MaybeReleaseSnapshots()
{
  if (m_snapshots_released || m_resim_until >= 0 || m_dirty != INT_MAX)
    return;
  if (m_park.epoch <= 0 || m_park.until != NEVER || m_frame < m_park.from)
    return;
  if (ConfirmedFrame() < m_frame - 1)
    return;
  m_game.ReleaseSnapshots();
  m_saved.clear();
  m_last_saved = -1;
  m_snapshots_released = true;
}
}  // namespace Orca::Net
