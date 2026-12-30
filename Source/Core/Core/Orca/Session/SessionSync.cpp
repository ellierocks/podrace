// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

// Keeping the two players level: the one running ahead slows down, and one whose inputs keep coming
// late gets fewer frames of guesses.

#include "Core/Orca/Session/Session.h"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <utility>

#include <fmt/format.h>

namespace Orca::Net
{
namespace
{
// Ignore up to half a frame of jitter for smooth fractional pacing (and up to a full frame for
// hard whole-frame waits). Proportional fractional nudges spread up to one 60 Hz frame across 15
// fresh frames (~0.56-1.11 ms/frame) so equilibrium lead stays near zero without 33 ms freezes.
constexpr int TIME_SYNC_FRAMES = 30;
constexpr double TIME_SYNC_LEAD = 1.0;
constexpr double TIME_SYNC_SLOW_LEAD = 0.5;
constexpr int TIME_SYNC_SLOW_FRAMES = 15;
constexpr double TIME_SYNC_FRAME_US = 16667.0;
// For this many frames after a park, the balance is judged sooner.
constexpr int PARK_FAST_SYNC_WINDOW = 180;
constexpr int PARK_FAST_SYNC_FRAMES = 8;

// Input lateness. An honest packet carries its sender's inputs up to its own frame plus its delay
// less one, whatever the link: both come from the same packet. A player whose inputs keep coming
// after its own frame, by more than LATE_SLACK frames on average for LATE_WINDOWS windows of
// LATE_WINDOW_FRAMES in a row, holds them back (a lag switch: this machine would run on guesses up
// to the rollback limit every frame). Such a player gets LATE_STALL_LIMIT frames of guesses rather
// than max_rollback, until it comes on time for LATE_WINDOWS windows again.
constexpr int LATE_WINDOW_FRAMES = 60;
constexpr double LATE_SLACK = 2.0;
constexpr int LATE_WINDOWS = 3;
constexpr int LATE_STALL_LIMIT = 3;
}  // namespace

void Session::TrackAdvantage()
{
  // GGPO-style time sync: a player running ahead keeps running frames the other's inputs haven't
  // reached, so it rolls back deep and stalls while they never wait. Each side reports its lead
  // (its frame minus the other's last reported one). Both leads include the same transit, so
  // half their difference is how far ahead this side really is.
  if (!m_config.time_sync || AnySeatParked())
  {
    m_slow_frames = 0;
    return;
  }
  std::optional<double> balance;
  if (m_advantage)
  {
    auto& smoothed = m_smoothed_advantage;
    smoothed = smoothed ? *smoothed + (*m_advantage - *smoothed) / 8 : *m_advantage;
    if (m_remote_advantage)
      balance = (*smoothed - *m_remote_advantage) / 2;
  }
  if (balance)
  {
    m_balance_sum += *balance;
    ++m_balance_samples;
    if (*balance <= TIME_SYNC_LEAD)
      m_park_rebalance_waits = 0;
  }
  int sync_frames = TIME_SYNC_FRAMES;
  if (m_config.allow_park && m_last_unpark_frame >= 0 &&
      m_frame - m_last_unpark_frame < PARK_FAST_SYNC_WINDOW)
  {
    sync_frames = std::clamp(RoundTripFrames() + 4, PARK_FAST_SYNC_FRAMES, TIME_SYNC_FRAMES);
  }
  if (m_frame - m_sync_start >= sync_frames)
  {
    if (m_balance_samples == 0)
    {
      ResetSyncWindow();
      return;
    }
    const double average = m_balance_sum / m_balance_samples;
    m_stats.frame_advantage = average;
    ResetSyncWindow();
    if (average <= TIME_SYNC_LEAD)
      m_park_rebalance_waits = 0;
    if (m_park_rebalance_waits == 0)
    {
      if (average > m_config.time_sync_wait_lead)
      {
        m_wait_pending = true;
      }
      else if (average > TIME_SYNC_SLOW_LEAD && m_config.time_sync_wait_lead > TIME_SYNC_LEAD)
      {
        const double give_frames = std::min(average, 1.0);
        m_slow_frames = TIME_SYNC_SLOW_FRAMES;
        m_slow_nudge = std::chrono::microseconds(static_cast<long long>(
            std::lround(give_frames * TIME_SYNC_FRAME_US / TIME_SYNC_SLOW_FRAMES)));
      }
    }
  }
  // Only fresh frames reach here. Stop early if no peer balance is available or the peer has
  // caught up.
  if (!balance || *balance <= 0.0)
    m_slow_frames = 0;
  if (m_slow_frames > 0)
  {
    --m_slow_frames;
    m_game.DelayPacing(m_slow_nudge);
  }
}

void Session::ResetSyncWindow()
{
  m_balance_sum = 0;
  m_balance_samples = 0;
  m_sync_start = m_frame;
  m_slow_frames = 0;
  m_slow_nudge = {};
}

void Session::ClearTimeSync()
{
  m_advantage.reset();
  m_smoothed_advantage.reset();
  m_remote_advantage.reset();
  ResetLateness();
  ResetSyncWindow();
  m_wait_pending = false;
  m_park_rebalance_waits = 0;
  m_stats.frame_advantage = 0;
}

int Session::StallLimit() const
{
  // How far past the other player's inputs this player may run.
  return m_late ? std::min(m_config.max_rollback, LATE_STALL_LIMIT) : m_config.max_rollback;
}

void Session::UpdateLateness()
{
  const bool parked = AnySeatParked();
  if (!parked && m_frame - m_late_window_start < LATE_WINDOW_FRAMES)
    return;
  m_late_window_start = m_frame;
  const int sum = std::exchange(m_late_sum, 0);
  const int samples = std::exchange(m_late_samples, 0);
  if (parked || samples < LATE_WINDOW_FRAMES / 4)
    return;
  const double average = static_cast<double>(sum) / samples;
  if (average > LATE_SLACK)
  {
    m_clean_windows = 0;
    if (++m_late_windows >= LATE_WINDOWS && !m_late)
    {
      m_late = true;
      ++m_stats.late_spells;
      m_delay_notes.push_back(fmt::format(
          "frame {}: player {}'s inputs come {:.1f} frames after its own frame: it gets "
          "{} frames of guesses",
          m_frame, m_peer + 1, average, StallLimit()));
    }
    return;
  }
  m_late_windows = 0;
  if (m_late && ++m_clean_windows >= LATE_WINDOWS)
  {
    m_late = false;
    m_delay_notes.push_back(
        fmt::format("frame {}: player {}'s inputs are on time again", m_frame, m_peer + 1));
  }
}

void Session::ResetLateness()
{
  m_late = false;
  m_late_sum = 0;
  m_late_samples = 0;
  m_late_windows = 0;
  m_clean_windows = 0;
}
}  // namespace Orca::Net
