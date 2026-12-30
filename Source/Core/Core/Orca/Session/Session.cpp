// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/Session.h"

#include <algorithm>
#include <chrono>
#include <climits>
#include <cmath>
#include <utility>

#include <fmt/format.h>

namespace Orca::Net
{
namespace
{
// Snapshot spacing: one more predicted frame between snapshots per this many ms a save costs (about
// what a non-rendered re-run frame costs on a slow PC), with hysteresis around each step.
constexpr double SAVE_MS_PER_SPACING = 3.0;
constexpr double SPACING_DEAD_BAND_MS = 0.25;
}  // namespace

double Game::NowMs() const
{
  return std::chrono::duration<double, std::milli>(
             std::chrono::steady_clock::now().time_since_epoch())
      .count();
}

Session::Session(const Config& config, Game& game, Transport& transport)
    : m_config(config), m_peer(1 - config.local_seat), m_game(game), m_transport(transport),
      m_delay(config.input_delay)
{
  m_config.max_delay = std::max(m_config.max_delay, m_config.input_delay);
  m_config.frame_rate = std::max(m_config.frame_rate, 1);
  m_config.snapshot_every = std::clamp(m_config.snapshot_every, 0, MAX_SNAPSHOT_EVERY);
  StartDelay();
  ChooseSnapshotEvery();
  // Frames before the input delay have no sampled input: both sides treat them as neutral. Sending
  // them explicitly lets the other side confirm them like any other frame.
  for (int f = 0; f < m_delay; ++f)
    m_local[f] = Pad{};
}

void Session::AdvanceReceived()
{
  m_received = std::max(m_received, LogEnd() - 1);
  while (true)
  {
    const int next = m_received + 1;
    if (m_remote.contains(next))
    {
      m_received = next;
      continue;
    }
    // Completed park intervals (finite `until`, plus any deterministic wake frames) supply known
    // pads on both machines, so jump over them.
    int jump = -1;
    const auto skip = [&](const ParkPlan& park) {
      if (park.epoch > 0 && park.seat == m_peer && park.until != NEVER && next >= park.from &&
          next < park.End())
      {
        jump = std::max(jump, park.End() - 1);
      }
    };
    skip(m_park);
    std::ranges::for_each(m_prev_parks, skip);
    if (jump < next)
      break;
    m_received = jump;
  }
}

void Session::AppendConfirmedToLog()
{
  const int final_through = std::min(ConfirmedFrame(), m_frame - 1);
  while (LogEnd() <= final_through && LogEnd() < m_dirty)
  {
    const auto it = m_used.find(LogEnd());
    if (it == m_used.end())
      break;
    m_log.push_back(it->second);
  }
}

Step Session::Fail(std::string error)
{
  if (m_error.empty())
    m_error = std::move(error);
  if (m_resim_until >= 0)
  {
    m_resim_until = -1;
    m_game.SetResimulating(false);
  }
  return {StepKind::Ended, m_frame};
}

Step Session::OnBoundary(int completed_frame, const Pad& local_pad)
{
  if (!m_error.empty())
    return {StepKind::Ended, m_frame};
  // A re-run needs nothing from the transport: a connection lost mid re-run fails the session at
  // the next normal boundary.
  if (!m_transport.Connected() && m_resim_until < 0)
    return Fail("Connection lost");

  const bool show_frame_first = std::exchange(m_show_frame_first, false);
  bool new_boundary = true;
  // A re-run frame just completed.
  if (m_resim_until >= 0)
  {
    const int next = completed_frame + 1;
    if (!SaveForBoundary(next))
      return Fail(fmt::format("Saving frame {} failed", next));
    if (completed_frame < m_resim_until)
    {
      const Pads pads = PadsFor(next);
      m_used[next] = pads;
      m_game.SetPads(next, pads);
      return {StepKind::Run, next};
    }
    // Caught up with the newest frame already run: back to normal flow. This boundary's local input
    // was sampled and sent before the rollback started, unless CorrectEarly started it.
    m_resim_until = -1;
    m_game.SetResimulating(false);
    new_boundary = std::exchange(m_sample_owed, false);
  }
  else if (completed_frame != m_frame - 1)
  {
    return Fail(fmt::format("Frame alignment lost: frame {} ended, expected {}", completed_frame,
                            m_frame - 1));
  }

  if (new_boundary)
  {
    if (!m_wait_pending && !m_stalling)
      RebalanceAfterPark();
    if ((!m_config.skip_save_before_rollback || m_wait_pending) && !SaveForBoundary(m_frame))
      return Fail(fmt::format("Saving frame {} failed", m_frame));

    // Running ahead of the other player: give a frame back now, before it causes a stall here and
    // deep rollbacks there. Decided before sampling, so the frame's input is sampled after the
    // wait.
    if (m_wait_pending)
    {
      m_wait_pending = false;
      m_waiting = true;
      ++m_stats.waits;
      return {StepKind::Wait, m_frame};
    }
    SampleLocal(local_pad);
  }

  ReceivePackets();
  if (!m_error.empty())
    return {StepKind::Ended, m_frame};
  // When an older frame needs re-running, this boundary will be saved on the way back.
  if (m_config.skip_save_before_rollback && m_dirty >= m_frame && !SaveForBoundary(m_frame))
    return Fail(fmt::format("Saving frame {} failed", m_frame));
  // A stall ends when the input it waited on arrives, even if a rollback comes first; its length is
  // measured up to here (Packet::spared).
  if (m_stalling && m_stall_ended_ms < 0 && m_frame - ConfirmedFrame() <= StallLimit())
    m_stall_ended_ms = m_game.NowMs();
  CheckChecksums();
  if (!m_error.empty())
    return {StepKind::Ended, m_frame};
  if (m_config.allow_park)
  {
    UpdatePark();
    EnsureUnparkedLocalInputs(local_pad);
    MaybeReleaseSnapshots();
  }
  SendPacket();

  // A frame already ran with a wrong guess: load the newest snapshot at or before it and re-run to
  // the newest frame. Frames before the wrong one re-run with the same inputs, so they come out the
  // same.
  if (m_dirty < m_frame && !(show_frame_first && m_frame + 1 - m_dirty <= m_config.max_rollback))
    return StartRollback();

  if (m_config.repair && m_config.repair->pending)
  {
    if (const std::optional<Step> step = PollRepair())
      return *step;
  }

  if (MustWaitForActiveSeat())
    return {StepKind::Stall, m_frame};

  // Too far ahead of the other player's inputs: wait without running.
  if (m_frame - ConfirmedFrame() > StallLimit() || ParkLeadCapped())
  {
    if (!m_stalling)
    {
      ++m_stats.stalls;
      m_stall_frame = m_frame;
      m_stall_began_ms = m_game.NowMs();
      m_stall_after_input = ConfirmedFrame() >= 0 && m_frame >= SettleFrom();
      m_park_rebalance_waits = 0;
    }
    m_stalling = true;
    m_stall_ended_ms = -1;
    return {StepKind::Stall, m_frame};
  }
  if (m_stalling)
    JudgeStall();
  // After a stall or a wait, the time it held is not made up.
  if (m_stalling || m_waiting)
  {
    // A stall can absorb the whole lead. Discard any unfinished fractional correction and
    // measure again before slowing down, even if the stall ended on the window's last frame.
    if (m_slow_frames > 0)
      ResetSyncWindow();
    m_game.ResetPacing();
  }
  m_stalling = false;
  m_waiting = false;

  const int run = m_frame;
  // Every frame runs with this player's own input for it, the same one the other player gets.
  if (run >= LogEnd() && !ParkedPadAt(m_config.local_seat, run).has_value() &&
      !m_local.contains(run))
  {
    return Fail(fmt::format("No local input for frame {}", run));
  }
  const Pads pads = PadsFor(run);
  m_used[run] = pads;
  m_game.SetPads(run, pads);
  ++m_frame;
  m_stats.parked = AnySeatParked();
  if (m_stats.parked)
    ++m_stats.parked_frames;
  if (m_frame - m_window_start >= m_config.frame_rate)
  {
    AdaptDelay();
    ChooseSnapshotEvery();
  }
  TrackAdvantage();
  UpdateLateness();

  AppendConfirmedToLog();
  // History older than the deepest possible rollback (a snapshot up to MAX_SNAPSHOT_EVERY - 1
  // frames before the first wrong frame) is no longer needed. Keep one remote input before the
  // window, since predictions repeat the last known input.
  const int oldest = m_frame - m_config.max_rollback - MAX_SNAPSHOT_EVERY - 1;
  const int keep_local = std::min(oldest, m_acked + 1);
  std::erase_if(m_local, [keep_local](const auto& e) { return e.first < keep_local; });
  std::erase_if(m_used, [oldest](const auto& e) { return e.first < oldest; });
  m_saved.erase(m_saved.begin(), m_saved.lower_bound(oldest));
  while (m_remote.size() > 1 && std::next(m_remote.begin())->first < oldest)
    m_remote.erase(m_remote.begin());
  std::erase_if(m_local_checksums, [this](const auto& e) { return e.first < m_frame - 600; });
  std::erase_if(m_peer_checksums, [this](const auto& e) { return e.first < m_frame - 600; });
  std::erase_if(m_prev_parks, [oldest](const ParkPlan& p) { return p.End() < oldest; });

  m_stats.confirmed_frame = ConfirmedFrame();
  return {StepKind::Run, run};
}

std::optional<Step> Session::PollRepair()
{
  if (m_dirty < m_frame)
    return StartRollback();
  ChecksumRepair* const repair = m_config.repair;
  switch (repair->Poll(m_frame, FinalFrame(), m_local_checksums))
  {
  case ChecksumRepair::Action::Advance:
    break;
  case ChecksumRepair::Action::Hold:
    return Step{StepKind::Stall, m_frame};
  case ChecksumRepair::Action::Failed:
    return Fail(repair->error);
  case ChecksumRepair::Action::Restored:
    // No predicted input before this boundary survives. Keep all sampled pads and acks,
    // but never roll back through the repair or compare a late pre-repair checksum.
    if (FinalFrame() != m_frame)
      return Fail("The games could not agree on the repair frame");
    m_game.ReleaseSnapshots();
    m_saved.clear();
    m_last_saved = -1;
    if (!SaveOnce(m_frame))
      return Fail("Could not save the repaired game");
    m_peer_checksums.clear();
    m_peer_checksum_frame = m_frame;
    m_pending_checksum.reset();
    m_last_checksum_frame = m_frame - m_frame % m_config.checksum_every;
    m_stalling = false;
    ResetCorrectionHistory();
    ClearTimeSync();
    m_game.ResetPacing();
    break;
  }
  return std::nullopt;
}

std::optional<Step> Session::CorrectEarly(int completed_frame)
{
  if (!m_error.empty() || !m_transport.Connected() || completed_frame != m_frame - 1 ||
      !AwaitsSample(completed_frame) || m_stalling || m_waiting || AnySeatParked() ||
      ParkUnparking())
  {
    return std::nullopt;
  }
  ReceivePackets();
  // OnBoundary reports an error, and handles a park plan that just arrived.
  if (!m_error.empty() || m_dirty >= m_frame || AnySeatParked())
    return std::nullopt;
  const Step step = StartRollback();
  m_sample_owed = step.kind == StepKind::Rollback;
  ++m_stats.early_rollbacks;
  return step;
}

void Session::SampleInRerun(const Pad& local_pad)
{
  // A time-sync wait is decided before sampling, so it stays with the end of the re-run.
  if (!m_sample_owed || m_wait_pending || !m_error.empty() || !m_transport.Connected())
    return;
  m_sample_owed = false;
  SampleLocal(local_pad);
  SendPacket();
}

Step Session::StartRollback()
{
  const int dirty = m_dirty;
  m_dirty = INT_MAX;
  if (m_frame - dirty > m_config.max_rollback)
    return Fail(fmt::format("Rollback of {} frames exceeds the limit", m_frame - dirty));
  // There is always a snapshot at most k - 1 frames before any rollback target (NeedsSnapshot).
  const auto after = m_saved.upper_bound(dirty);
  const int from = after == m_saved.begin() ? -1 : *std::prev(after);
  const int depth = m_frame - from;
  if (from < 0 || depth > m_config.max_rollback + MAX_SNAPSHOT_EVERY - 1)
    return Fail(fmt::format("No snapshot to roll back to frame {} from", dirty));
  m_last_saved = -1;
  // A checksum taken after the wrong guess, too: the re-run takes it again.
  m_last_checksum_saved = -1;
  if (!m_game.Load(from))
    return Fail(fmt::format("Loading frame {} failed", from));
  // Snapshots after the loaded frame belong to the history being replaced.
  m_saved.erase(m_saved.upper_bound(from), m_saved.end());
  ++m_stats.rollbacks;
  m_stats.resimulated_frames += depth;
  m_stats.deepest_rollback = std::max(m_stats.deepest_rollback, depth);
  m_guessed_frames += m_frame - dirty;
  m_resim_until = m_frame - 1;
  m_game.SetResimulating(true);
  const Pads pads = PadsFor(from);
  m_used[from] = pads;
  m_game.SetPads(from, pads);
  return {StepKind::Rollback, from};
}

bool Session::SaveOnce(int frame)
{
  if (m_last_saved == frame)
    return true;
  if (!m_game.Save(frame))
    return false;
  m_last_saved = frame;
  m_snapshots_released = false;
  m_saved.insert(frame);
  ++m_stats.saves;
  return true;
}

bool Session::SaveForBoundary(int frame)
{
  const bool parked_checksum =
      m_config.allow_park && (m_snapshots_released || AnySeatParked()) && !NeedsSnapshot(frame);
  if (parked_checksum)
  {
    if (frame % m_config.checksum_every == 0 && m_last_checksum_saved != frame)
    {
      if (!m_game.SaveChecksum(frame))
        return false;
      m_last_checksum_saved = frame;
    }
    return true;
  }
  if (frame % m_config.checksum_every == 0 || NeedsSnapshot(frame))
    return SaveOnce(frame);
  return true;
}

void Session::ChooseSnapshotEvery()
{
  // A save that costs more than a re-run frame is worth spreading out: one more predicted frame per
  // SAVE_MS_PER_SPACING. Re-chosen once a window; changing it at any frame is safe because
  // NeedsSnapshot measures from the newest snapshot, not from frame numbers.
  if (m_config.snapshot_every > 0)
  {
    m_snapshot_every = m_config.snapshot_every;
  }
  else
  {
    const double save_ms = std::isfinite(m_game.SaveMs()) ? m_game.SaveMs() : 0;
    int& k = m_snapshot_every;
    while (k < MAX_SNAPSHOT_EVERY && save_ms > SAVE_MS_PER_SPACING * k + SPACING_DEAD_BAND_MS)
      ++k;
    while (k > 1 && save_ms < SAVE_MS_PER_SPACING * (k - 1) - SPACING_DEAD_BAND_MS)
      --k;
  }
  m_stats.snapshot_every = m_snapshot_every;
}

void Session::SampleLocal(const Pad& local_pad)
{
  const int target = m_frame + m_delay;
  const int newest = m_local.empty() ? -1 : m_local.rbegin()->first;
  // A lower or a repeated boundary never overwrites an input already sent.
  if (target <= newest)
    return;
  const Pad held = m_local.empty() ? local_pad : m_local.rbegin()->second;
  for (int frame = std::max(newest + 1, m_frame); frame < target; ++frame)
  {
    if (!ParkedPadAt(m_config.local_seat, frame).has_value())
      m_local[frame] = held;
  }
  if (ParkedPadAt(m_config.local_seat, target).has_value())
    return;
  m_local[target] = local_pad;
  if (m_delay_marks.empty() || m_delay_marks.back().second != m_delay)
  {
    m_delay_marks.emplace_back(target, m_delay);
    if (m_delay_marks.size() > 16)
      m_delay_marks.pop_front();
  }
}

Pads Session::PadsFor(int frame)
{
  if (const Pads* logged = LoggedPads(frame))
    return *logged;
  Pads pads{};
  if (const auto parked = ParkedPadAt(m_config.local_seat, frame))
    pads[m_config.local_seat] = *parked;
  else if (const auto it = m_local.find(frame); it != m_local.end())
    pads[m_config.local_seat] = it->second;
  if (const auto parked = ParkedPadAt(m_peer, frame))
  {
    pads[m_peer] = *parked;
  }
  // The input for this frame or, as a prediction, the last one known before it.
  else if (const auto after = m_remote.upper_bound(frame); after != m_remote.begin())
  {
    pads[m_peer] = std::prev(after)->second;
  }
  return pads;
}

bool Session::NeedsSnapshot(int frame) const
{
  // A locally parked seat (including its deterministic wake frames) never speculates past
  // ConfirmedFrame(), so no rollback snapshot is needed (checksums use Game::SaveChecksum).
  if (ParkedPadAt(m_config.local_seat, frame).has_value())
    return false;
  // A rollback only targets a frame that ran on a guess, which is past the newest confirmed one, so
  // the state at the start of a confirmed frame is never loaded.
  if (frame <= ConfirmedFrame())
    return false;
  // Save a predicted frame once it is k frames past the newest snapshot of this history. Any
  // rollback target ran predicted, so it was saved or has a snapshot less than k frames before it
  // that is still there (only a rollback to an earlier frame drops it, and that re-runs the target
  // too). So a rollback never re-runs more than k - 1 frames before the first wrong one. Saving
  // every frame divisible by k would not work: confirmed frames aren't saved, which could leave no
  // snapshot nearby.
  const auto newer = m_saved.lower_bound(frame);
  return newer == m_saved.begin() || frame - *std::prev(newer) >= m_snapshot_every;
}

int Session::ConfirmedFrame() const
{
  // While the other player is parked with no end in sight, every pad to come is known.
  if (m_park.epoch > 0 && m_park.seat == m_peer && m_park.until == NEVER &&
      m_received >= m_park.from - 1)
  {
    return m_frame;
  }
  return m_received;
}

void Session::ReceivePackets()
{
  for (const Packet& packet : m_transport.Receive())
  {
    if (packet.seat != m_peer)
      continue;
    ReceiveOne(packet);
    if (!m_error.empty())
      return;
  }
}

void Session::ReceiveOne(const Packet& packet)
{
  // Packets come from another machine: bound everything before using it. No honest peer sends
  // more than a packet's worth of inputs, inputs for frames it can't have reached, or frame
  // numbers near overflow. A parked player is behind by design, so the active one's frame and
  // checksums may be anywhere ahead.
  const int window = MAX_FRAMES_AHEAD + m_config.max_delay;
  const bool local_park_stream = m_config.allow_park && m_park.epoch > 0 &&
                                 m_park.seat == m_config.local_seat && m_frame < m_park.End();
  const int far_limit = local_park_stream ? (1 << 30) : m_frame + window;
  if (packet.pads.size() > static_cast<size_t>(MAX_PADS_IN_PACKET) || packet.first_frame < 0 ||
      packet.first_frame > m_frame + window ||
      packet.first_frame + static_cast<int>(packet.pads.size()) > m_frame + window + 1 ||
      packet.current_frame < 0 || packet.current_frame > far_limit ||
      (packet.checksum_frame && (*packet.checksum_frame < 0 || *packet.checksum_frame > far_limit)))
  {
    Fail(fmt::format("Player {} sent an invalid packet", m_peer + 1));
    return;
  }
  // A packet can arrive twice (by both routes of a link being replaced) and out of order. Inputs,
  // acks, running counts and a checksum are identical in every copy or only grow, so each copy adds
  // them. Fields that say where the sender is now (frame, lead, round trip) come only from a packet
  // newer than any before it; an older one would set time sync back.
  const bool stale = packet.sequence > 0 && packet.sequence <= m_peer_sequence;
  m_peer_sequence = std::max(m_peer_sequence, packet.sequence);
  if (m_config.allow_park)
  {
    if (packet.park)
    {
      ApplyPark(*packet.park);
      if (!m_error.empty())
        return;
    }
    if (!stale)
      m_peer_park_want = packet.park_want;
    if (packet.park_wake > 0 && packet.park_wake == m_park.epoch)
    {
      m_peer_park_wake = std::max(m_peer_park_wake, packet.park_wake);
      if (packet.park_wake_pad && !m_peer_wake_pad)
        m_peer_wake_pad = packet.park_wake_pad;
    }
  }
  for (size_t i = 0; i < packet.pads.size(); ++i)
  {
    const int f = packet.first_frame + static_cast<int>(i);
    const Pad& pad = packet.pads[i];
    // Final frames keep what they ran with, and inputs for parked frames never run.
    if (f < LogEnd() || ParkedPadAt(m_peer, f).has_value())
      continue;
    // New input for a frame that already ran and can no longer be checked: the stall rule should
    // make this impossible, so fail loudly rather than drift.
    if (f > m_received && f < m_frame && !m_used.contains(f) && !m_remote.contains(f))
    {
      Fail(fmt::format("Player {}'s input for frame {} arrived after that frame could be re-run",
                       m_peer + 1, f));
      return;
    }
    auto [it, inserted] = m_remote.emplace(f, pad);
    if (!inserted)
    {
      if (it->second != pad)
      {
        Fail(fmt::format("Player {} changed its input for frame {}", m_peer + 1, f));
        return;
      }
      continue;
    }
    // A frame that already ran with a different guess must be re-run.
    if (const auto used = m_used.find(f); used != m_used.end() && used->second[m_peer] != pad)
      m_dirty = std::min(m_dirty, f);
  }
  AdvanceReceived();
  const int ack = packet.ack[m_config.local_seat];
  const int acked_before = m_acked;
  // The park plan this packet brought counts too.
  const bool parked_now_or_soon = m_config.allow_park && m_park.epoch > 0 &&
                                  m_park.seat == m_config.local_seat && m_frame < m_park.End();
  const int ack_limit = (local_park_stream || parked_now_or_soon) ? (1 << 30) : m_frame + window;
  if (ack >= -1 && ack <= ack_limit)
    m_acked = std::max(m_acked, ack);
  // An older copy: its checksum may still be new. Running counts below never exceed a newer
  // packet's.
  if (stale)
  {
    AddPeerChecksum(packet);
    return;
  }
  // How far this player ran past the newest of our inputs it had, while it needed them: how deep
  // a change to them would roll it back. AdaptDelay's lowers watch this, and its stalls count for
  // our delay only when it reached max_rollback. Bounded, and ignored around a hitch on either
  // machine or while either seat is parked.
  const bool parked_now = AnySeatParked() || IsParkedAt(m_peer, packet.current_frame) ||
                          IsParkedAt(m_config.local_seat, packet.current_frame);
  if (!parked_now && ack >= 0 && !HitchNear(m_frame))
  {
    const int lag = std::clamp(packet.current_frame - ack, 0, MAX_FRAMES_AHEAD);
    // Plus the delay that input carried: how far its frame ran ahead of this player's sampling (a
    // lag clamped at 0 makes it an upper bound).
    m_window_peer_reach = std::max(m_window_peer_reach, lag + DelayOfInput(ack));
    if (lag >= m_config.max_rollback)
      m_edge_frame = m_frame;
  }
  m_remote_frame = packet.current_frame;
  // How far its inputs trail its own frame (UpdateLateness). Time sync places it no further on
  // than its inputs have come: holding them back makes this machine wait as real lag would.
  int peer_frame = packet.current_frame;
  if (!parked_now && m_received >= 0)
  {
    m_late_sum += packet.current_frame - m_received;
    ++m_late_samples;
    peer_frame = std::min(peer_frame, m_received + 1);
  }
  // Our lead over this peer, transit included (it cancels against the peer's own figure).
  m_advantage = m_frame - peer_frame;
  // Its own lead and round trip: telemetry, bounded rather than trusted.
  if (packet.advantage)
  {
    constexpr int bound = MAX_FRAMES_AHEAD * 10;
    m_remote_advantage = std::clamp(*packet.advantage, -bound, bound) / 10.0;
  }
  if (packet.rtt)
  {
    m_peer_rtt = std::clamp(*packet.rtt, 0, MAX_RTT_MS);
  }
  // Running counts only grow (a lower number is stale or hostile), and no more stalls can be
  // short than there were. A new stall of theirs just ended, so a stall here around now was
  // caused by it. It waited on the input after the newest of ours it had, whose delay AdaptDelay
  // judges it against.
  if (packet.stalls > m_peer_stalls)
  {
    m_peer_stalls = packet.stalls;
    m_last_peer_stall_frame = m_frame;
    m_peer_stall_delay = std::min(m_peer_stall_delay, DelayOfInput(acked_before + 1));
  }
  if (packet.spared)
  {
    m_peer_reports_spared = true;
    for (int k = 0; k < SPARED_FRAMES; ++k)
    {
      m_peer_spared[k] =
          std::max(m_peer_spared[k], std::clamp((*packet.spared)[k], 0, m_peer_stalls));
    }
  }
  if (packet.overruns)
  {
    for (int k = 0; k < OVERRUN_DELAYS; ++k)
      m_peer_overruns[k] = std::max(m_peer_overruns[k], (*packet.overruns)[k]);
  }
  if (packet.tight_overruns)
  {
    for (int k = 0; k < TIGHT_DELAYS; ++k)
      m_peer_tight_overruns[k] = std::max(m_peer_tight_overruns[k], (*packet.tight_overruns)[k]);
  }
  if (packet.hitches > m_peer_hitches)
  {
    m_peer_hitches = packet.hitches;
    m_stats.peer_hitches = packet.hitches;
    m_last_hitch_frame = m_frame;
  }
  AddPeerChecksum(packet);
}

void Session::AddPeerChecksum(const Packet& packet)
{
  // Checksums go out in frame order, one per packet: a frame at or before the newest taken is a
  // duplicate copy, already compared.
  if (!packet.checksum_frame || *packet.checksum_frame <= m_peer_checksum_frame)
    return;
  m_peer_checksum_frame = *packet.checksum_frame;
  m_peer_checksums[*packet.checksum_frame] = packet.checksum;
}

void Session::CheckChecksums()
{
  // The state at the start of frame f is final once every input before f is confirmed and no
  // earlier frame is waiting to be re-run.
  const int final_up_to = std::min({m_frame, ConfirmedFrame() + 1, m_dirty});
  int f = m_last_checksum_frame + m_config.checksum_every;
  while (f <= final_up_to)
  {
    const std::optional<u64> hash = m_game.SnapshotChecksum(f);
    if (!hash)
      break;  // not saved yet
    m_local_checksums[f] = *hash;
    m_pending_checksum = f;
    m_last_checksum_frame = f;
    f += m_config.checksum_every;
  }
  for (auto it = m_peer_checksums.begin(); it != m_peer_checksums.end();)
  {
    const auto mine = m_local_checksums.find(it->first);
    if (mine == m_local_checksums.end())
    {
      ++it;
      continue;
    }
    if (mine->second != it->second)
    {
      if (m_config.repair)
      {
        m_config.repair->Mismatch(mine->first, mine->second, it->second);
        it = m_peer_checksums.erase(it);
        continue;
      }
      Fail(fmt::format("Desync at frame {}: {:016x} here, {:016x} there", it->first, mine->second,
                       it->second));
      return;
    }
    ++m_stats.checksums_matched;
    it = m_peer_checksums.erase(it);
  }
}

void Session::SendPacket()
{
  if (m_local.empty() && !m_config.allow_park)
    return;
  int park_want = 0;
  int park_wake = 0;
  std::optional<Pad> park_wake_pad;
  bool send_park_plan = false;
  if (m_config.allow_park)
  {
    send_park_plan = m_park.epoch > 0 && m_park.seat != m_config.local_seat;
    if (m_park.epoch > 0 && m_park.seat == m_config.local_seat && m_park.until == NEVER)
    {
      if (m_local_wants_wake || !m_local_can_park)
      {
        park_wake = m_park.epoch;
        park_wake_pad = m_local_wake_pad;
      }
    }
    else if (m_local_can_park && !m_local_wants_wake && ConfirmedFrame() >= 0 &&
             (m_park.epoch == 0 || (m_park.until != NEVER && m_frame >= m_park.End() &&
                                    ConfirmedFrame() >= m_park.End() && m_acked >= m_park.End())))
    {
      park_want = m_park.epoch + 1;
    }
  }
  const int oldest_unacked = m_acked + 1;
  const int newest = m_local.empty() ? -1 : m_local.rbegin()->first;
  int first = m_local.empty() ? 0 :
                                std::max({oldest_unacked, newest - m_config.max_pads_per_packet + 1,
                                          m_local.begin()->first});
  int last = newest;
  // Whenever unacked inputs span more than max_pads_per_packet (a parked peer or a high-ping spike
  // after a dropped packet), send from oldest_unacked first, as many as fit.
  if (!m_local.empty() && oldest_unacked >= m_local.begin()->first &&
      newest - oldest_unacked + 1 > m_config.max_pads_per_packet)
  {
    first = oldest_unacked;
    last = std::min(newest, first + MAX_PADS_IN_PACKET - 1);
  }
  // A parked peer reports its progress; beyond MAX_FRAMES_AHEAD past that, its bounds check would
  // refuse the packet.
  if (send_park_plan)
    last = std::min(last, m_remote_frame + MAX_FRAMES_AHEAD - 16);
  const bool park_control_send =
      m_config.allow_park &&
      (park_want != m_last_sent_park_want || park_wake != m_last_sent_park_wake ||
       park_wake_pad != m_last_sent_park_wake_pad ||
       (send_park_plan && m_park != m_last_sent_park) || LocalSeatParked() ||
       (send_park_plan && m_park.until != NEVER && m_acked < m_park.End()));
  // Nothing new and no checksum to report: stay quiet.
  if (!park_control_send && newest == m_last_sent_newest && !m_pending_checksum && first > newest)
    return;

  Packet packet;
  packet.seat = m_config.local_seat;
  // Sequence numbers stop short of the wire format's bound; 1 << 30 packets is years of play.
  m_send_sequence = std::min(m_send_sequence + 1, (1 << 30) - 1);
  packet.sequence = m_send_sequence;
  packet.first_frame = first <= last ? first : 0;
  for (int f = first; f <= last; ++f)
  {
    const auto it = m_local.find(f);
    packet.pads.push_back(it != m_local.end() ? it->second : Pad{});
  }
  if (!packet.pads.empty())
    m_last_sent_pad = std::max(m_last_sent_pad, first + static_cast<int>(packet.pads.size()) - 1);
  if (m_config.allow_park)
  {
    if (send_park_plan)
      packet.park = m_park;
    packet.park_want = park_want;
    packet.park_wake = park_wake;
    packet.park_wake_pad = park_wake_pad;
    m_last_sent_park_want = park_want;
    m_last_sent_park_wake = park_wake;
    m_last_sent_park_wake_pad = park_wake_pad;
    if (send_park_plan)
      m_last_sent_park = m_park;
  }
  packet.ack[m_peer] = m_received;
  packet.current_frame = m_frame;
  packet.resimulated = m_last_resimulated;
  packet.stalls = m_link_stalls;
  packet.spared = m_spared;
  if (m_config.correction_delay > 0)
  {
    packet.overruns = m_overruns;
    if (std::ranges::any_of(m_tight_overruns, [](int n) { return n > 0; }))
      packet.tight_overruns = m_tight_overruns;
  }
  packet.hitches = m_hitches;
  if (m_smoothed_advantage)
  {
    constexpr double bound = MAX_FRAMES_AHEAD;
    packet.advantage =
        static_cast<int>(std::lround(std::clamp(*m_smoothed_advantage, -bound, bound) * 10));
  }
  packet.rtt = m_typical_rtt;
  if (m_pending_checksum)
  {
    packet.checksum_frame = m_pending_checksum;
    packet.checksum = m_local_checksums[*m_pending_checksum];
    m_pending_checksum.reset();
  }
  m_last_sent_newest = newest;
  m_transport.Send(packet);
}
}  // namespace Orca::Net
