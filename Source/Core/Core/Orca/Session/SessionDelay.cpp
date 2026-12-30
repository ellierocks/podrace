// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

// The delay this player's inputs carry, chosen or adapted to the link.

#include "Core/Orca/Session/Session.h"

#include <algorithm>
#include <array>
#include <climits>
#include <cmath>
#include <string>
#include <utility>

#include <fmt/format.h>

namespace Orca::Net
{
namespace
{
// Input delay, Slippi-style: two frames (Config::input_delay), and rollback hides the rest of the
// link, spikes included. Delay costs every input all the time, while a rollback or stall costs only
// the frames it touches, so the adaptive delay covers only what rollback can't and a little delay
// cures. It rises for these reasons:
//
// - The typical link (LatencyDelay): the median of the recent round trips. A median ignores spikes
//   in up to half the window but follows a link that really got slower. Never a maximum or a mean.
// - Stalls the other player had on this one's inputs. Each side reports how many of its stalls
//   ended within 1..4 frames (Packet::spared), i.e. how many a little more delay would have spared.
//   A raise is taken only when it would have spared stalls in RAISE_SPARED windows per frame: one
//   frame on every input is costly, so random spikes and long dropouts don't raise it. A player
//   raises its own delay only on the other's stalls, and only once its lag on these inputs reached
//   max_rollback. Stalls don't count when they coincide with a hitch on either machine, are caused
//   by the other side's own stall, happen within SETTLE_SECONDS of the start or a park's end, or
//   while waiting for the first packet.
// - Late corrections, where the game asks for it (Config::correction_delay). A rollback that fits
//   in the frame is rollback doing its job and never moves the delay. One that ends more than a
//   frame late stops the picture. Each side reports how many of those it had, and would have had at
//   other delays, since every frame of delay is a frame less to re-run. A frame is added once that
//   would have helped in OVERRUN_RAISE of the last OVERRUN_WINDOWS windows, up to correction_delay
//   frames. It stays while a frame less would stop the picture in more than OVERRUN_HOLD of them.
//
// The delay comes back down a frame per window: a link-driven raise once the link has wanted less
// for LINK_HOLD_WINDOWS, a stall-driven one after STALL_HOLD_WINDOWS quiet windows. A step down
// also needs two frames of room, judged from how far the other ran past this player's inputs
// ("reach") over the last ROOM_WINDOWS. A raise soon after a step down undoes it and doubles the
// quiet run the next try needs. A delay the player chose (Config::fixed_delay) never adapts.
constexpr int MIN_RTT_SAMPLES = 3;
constexpr int LINK_HOLD_WINDOWS = 3;
constexpr int EDGE_WINDOWS = 3;
constexpr int RAISE_SPARED = 8;
constexpr int ROOM_WINDOWS = 5;
constexpr int LONE_WINDOWS = 1;
constexpr int OVERRUN_RAISE = 6;
constexpr int OVERRUN_HOLD = 2;
// Below input_delay (delay 1), rise back to 2 before players see repeated full-frame stops: 3 of
// 10 s with > 25 ms corrections that delay 2 would avoid, or 2 of 10 s with full > 33 ms stops.
// Dropping 2 -> 1 requires at most 1 of 10 s where delay 1 would have hit > 25 ms.
constexpr int LOW_DELAY_TIGHT_RAISE = 3;
constexpr int LOW_DELAY_OVERRUN_RAISE = 2;
constexpr int LOW_DELAY_TIGHT_HOLD = 1;
constexpr int STALL_HOLD_WINDOWS = ROOM_WINDOWS;
constexpr int MAX_STALL_HOLD_WINDOWS = 8 * STALL_HOLD_WINDOWS;
constexpr int PROBATION_WINDOWS = 60;
// A window with nothing to say (Session::m_need_history).
constexpr int NO_NEED = INT_MIN / 4;
// A stall measured this much over k frames still counts as within k (the stalled boundary is polled
// about every millisecond).
constexpr double SPARED_SLACK_MS = 2.0;
// Settling time after the start or a park's end: the game is loading, or the player that was parked
// runs behind until time sync evens it out. No stall counts until then.
constexpr int SETTLE_SECONDS = 10;
// What the link needs: an input arrives one way after sampling and runs at the next boundary (up to
// a frame later); one more frame is kept free for jitter.
constexpr int LATENCY_SLACK_FRAMES = 2;
// Hysteresis: the link raises the delay only once its one-way time is this far past a frame
// boundary, and lowers it only once this far short, so a median wandering by a ms doesn't flip it.
constexpr double LINK_DEAD_BAND_MS = 4.0;
// A stall that began within this many frames after a hitch on either machine (or overlapped one) is
// the hitch's fault, not the link's.
constexpr int HITCH_FRAMES = 30;
}  // namespace

void Session::StartDelay()
{
  m_hold_windows = STALL_HOLD_WINDOWS;
  m_need_history.fill(NO_NEED);
  if (m_config.fixed_delay)
  {
    m_fixed_delay =
        std::clamp(*m_config.fixed_delay, std::min(1, m_config.max_delay), m_config.max_delay);
    m_delay = *m_fixed_delay;
  }
  else if (m_config.initial_rtt_ms && *m_config.initial_rtt_ms >= 0 &&
           *m_config.initial_rtt_ms <= MAX_RTT_MS)
  {
    for (int i = 0; i < MIN_RTT_SAMPLES; ++i)
      m_rtts.push_back(*m_config.initial_rtt_ms);
    m_typical_rtt = *m_config.initial_rtt_ms;
    m_stats.rtt_median = *m_typical_rtt;
    const int high = LatencyDelay(-LINK_DEAD_BAND_MS).value_or(m_config.input_delay);
    const int low = LatencyDelay(LINK_DEAD_BAND_MS).value_or(m_config.input_delay);
    if (high > m_config.input_delay)
    {
      m_delay = high;
      m_delay_from_link = true;
    }
    else if (low < m_config.input_delay)
    {
      m_delay = low;
    }
  }
  m_stats.delay = m_delay;
  m_stats.delay_fixed = m_fixed_delay.has_value();
}

int Session::SettleFrom() const
{
  // The start of the match, or the newest unpark frame.
  return std::max(m_last_unpark_frame, 0) + SETTLE_SECONDS * m_config.frame_rate;
}

void Session::OnRoundTrip(int rtt_ms)
{
  // No working link measures this: a broken clock, a ping answered after a freeze, or a repair
  // transfer saturating the link.
  if (rtt_ms < 0 || rtt_ms > MAX_RTT_MS || (m_config.repair && m_config.repair->pending))
    return;
  m_rtts.push_back(rtt_ms);
  if (static_cast<int>(m_rtts.size()) > RTT_SAMPLES)
    m_rtts.pop_front();
  const int count = static_cast<int>(m_rtts.size());
  if (count < MIN_RTT_SAMPLES)
    return;
  // The median (the lower one of an even count): what most round trips are, whatever the spikes.
  std::array<int, RTT_SAMPLES> sorted{};
  const auto end = std::copy(m_rtts.begin(), m_rtts.end(), sorted.begin());
  const auto middle = sorted.begin() + (count - 1) / 2;
  std::nth_element(sorted.begin(), middle, end);
  m_typical_rtt = *middle;
  m_stats.rtt_median = *m_typical_rtt;
  RaiseToLink();
}

int Session::EffectiveMinDelay() const
{
  return m_config.min_delay > 0 ? std::min(m_config.min_delay, m_config.input_delay) :
                                  m_config.input_delay;
}

std::optional<int> Session::LatencyDelay(double margin_ms) const
{
  // Input delay covers only what the rollback window alone would stall on. One-way transit is half
  // the round trip. A sample taken d frames ahead arrives one way later and runs at the next
  // boundary, with LATENCY_SLACK_FRAMES for jitter; the other side runs up to max_rollback frames
  // on a guess before stalling.
  if (!m_typical_rtt)
    return std::nullopt;
  const double one_way = *m_typical_rtt / 2.0 + margin_ms;
  const int min_d = EffectiveMinDelay();
  const int frames = static_cast<int>(std::ceil(FramesFromMs(one_way) - 1e-6));
  const int budget = m_config.target_rollback > 0 ?
                         std::min(m_config.target_rollback, m_config.max_rollback) :
                         m_config.max_rollback;
  int wanted = frames + LATENCY_SLACK_FRAMES - budget;
  if (min_d < m_config.input_delay && m_config.low_delay_max_rtt_ms > 0 &&
      *m_typical_rtt + 2.0 * margin_ms > m_config.low_delay_max_rtt_ms)
  {
    wanted = std::max(wanted, m_config.input_delay);
  }
  return std::clamp(wanted, min_d, m_config.max_delay);
}

double Session::FramesFromMs(double ms) const
{
  return ms * m_config.frame_rate / 1000.0;
}

int Session::RoundTripFrames() const
{
  // This player's typical round trip, the other's while only that is known, and six frames while
  // neither is.
  const std::optional<int> rtt = m_typical_rtt ? m_typical_rtt : m_peer_rtt;
  return rtt ? static_cast<int>(std::ceil(FramesFromMs(*rtt))) : 6;
}

void Session::RaiseToLink()
{
  // The typical link outgrew the rollback window plus the delay: raise to what it needs at once.
  // Lowering happens only in AdaptDelay, a frame at a time.
  if (m_fixed_delay || (m_config.repair && m_config.repair->pending) ||
      m_config.max_delay <= EffectiveMinDelay())
    return;
  const std::optional<int> link = LatencyDelay(-LINK_DEAD_BAND_MS);
  if (!link || *link <= m_delay)
    return;
  const int from = m_delay;
  m_delay = *link;
  m_delay_from_link = true;
  ++m_stats.delay_raises;
  m_stats.delay = m_delay;
  NoteDelay(from,
            fmt::format("the link (median round trip {} ms) needs {}", m_stats.rtt_median, *link));
}

void Session::NoteDelay(int from, std::string why)
{
  if (m_delay_notes.size() >= MAX_DELAY_NOTES)
    m_delay_notes.erase(m_delay_notes.begin());
  m_delay_notes.push_back(
      fmt::format("input delay {} -> {} at frame {}: {}", from, m_delay, m_frame, why));
}

int Session::DelayOfInput(int frame) const
{
  // The delay the input for `frame` was sampled at: the newest mark at or before it (the first
  // delay if none).
  for (auto it = m_delay_marks.rbegin(); it != m_delay_marks.rend(); ++it)
  {
    if (it->first <= frame)
      return it->second;
  }
  return m_delay_marks.empty() ? m_delay : m_delay_marks.front().second;
}

void Session::OnLocalHitch()
{
  ++m_hitches;
  m_stats.hitches = m_hitches;
  m_last_hitch_frame = m_frame;
}

void Session::OnLoadHitch()
{
  ++m_stats.load_hitches;
  m_last_hitch_frame = m_frame;
}

bool Session::HitchNear(int frame) const
{
  return m_last_hitch_frame >= frame - HITCH_FRAMES;
}

void Session::JudgeStall()
{
  // A stall just ended; judge it now that the packet ending it (and any hitch or stall it reports)
  // is in. See the rules at the top of this file. Its length, up to when the awaited input arrived,
  // says how many more frames of the other player's delay would have spared it (Packet::spared).
  if (!m_stall_after_input || HitchNear(m_stall_frame) ||
      m_last_peer_stall_frame >= m_stall_frame - HITCH_FRAMES)
    return;
  m_stats.counted_stalls = ++m_link_stalls;
  const double held_ms =
      (m_stall_ended_ms >= 0 ? m_stall_ended_ms : m_game.NowMs()) - m_stall_began_ms;
  const double frame_ms = 1000.0 / m_config.frame_rate;
  for (int k = 0; k < SPARED_FRAMES; ++k)
  {
    if (!(held_ms > (k + 1) * frame_ms + SPARED_SLACK_MS))
      ++m_spared[k];
  }
  m_stats.spared_stalls = m_spared[0];
}

void Session::OnCorrected(double late_ms, double frame_ms)
{
  // Like stalls: a hitch's, held stall, repair hold, or settling after a start is no reason to
  // raise.
  if (AnySeatParked() || m_stalling || (m_config.repair && m_config.repair->pending) ||
      m_frame < SettleFrom() || HitchNear(m_frame))
  {
    return;
  }
  const double full_ms = 1000.0 / m_config.frame_rate;
  const double tight_ms = 500.0 / m_config.frame_rate;
  for (int k = 0; k < OVERRUN_DELAYS; ++k)
  {
    if (late_ms - (k - 1) * frame_ms > full_ms)
      ++m_overruns[k];
  }
  for (int k = 0; k < TIGHT_DELAYS; ++k)
  {
    if (late_ms - (k - 1) * frame_ms > tight_ms)
      ++m_tight_overruns[k];
  }
  m_stats.overruns = m_overruns[1];
}

void Session::ResetCorrectionHistory()
{
  m_overrun_windows = 0;
  m_overrun_delay = -1;
  m_overrun_history = {};
  m_tight_history = {};
  m_peer_overruns_seen = m_peer_overruns;
  m_peer_tight_overruns_seen = m_peer_tight_overruns;
}

void Session::TakeOverruns()
{
  std::array<int, OVERRUN_DELAYS> window{};
  std::array<int, TIGHT_DELAYS> tight_window{};
  for (int k = 0; k < OVERRUN_DELAYS; ++k)
    window[k] = m_peer_overruns[k] - m_peer_overruns_seen[k];
  for (int k = 0; k < TIGHT_DELAYS; ++k)
    tight_window[k] = m_peer_tight_overruns[k] - m_peer_tight_overruns_seen[k];
  m_peer_overruns_seen = m_peer_overruns;
  m_peer_tight_overruns_seen = m_peer_tight_overruns;
  // What other delays would have done is judged against the delay the inputs carried, so a change
  // starts the evidence over, and the window it fell in is mixed. Don't accumulate zero-filled
  // settling windows (when OnCorrected ignores corrections) as clean evidence.
  if (AnySeatParked() || m_frame < SettleFrom() ||
      std::exchange(m_overrun_delay, m_delay) != m_delay)
  {
    m_overrun_windows = 0;
    return;
  }
  std::shift_left(m_overrun_history.begin(), m_overrun_history.end(), 1);
  m_overrun_history.back() = window;
  std::shift_left(m_tight_history.begin(), m_tight_history.end(), 1);
  m_tight_history.back() = tight_window;
  m_overrun_windows = std::min(m_overrun_windows + 1, OVERRUN_WINDOWS);
}

int Session::OverrunWindows(int from, int to) const
{
  // In how many windows late corrections would have been fewer at delay `to` than at `from`, as
  // indexes into Packet::overruns. `to` = OVERRUN_DELAYS: with any at all at `from`.
  return static_cast<int>(std::count_if(
      m_overrun_history.end() - m_overrun_windows, m_overrun_history.end(),
      [&](const auto& window) { return window[from] > (to < OVERRUN_DELAYS ? window[to] : 0); }));
}

int Session::TightOverrunWindows(int from, int to) const
{
  return static_cast<int>(std::count_if(
      m_tight_history.end() - m_overrun_windows, m_tight_history.end(),
      [&](const auto& window) { return window[from] > (to < TIGHT_DELAYS ? window[to] : 0); }));
}

void Session::AdaptDelay()
{
  // Once a "second" (frame_rate frames run); the rules are at the top of this file.
  m_window_start = m_frame;
  m_last_resimulated = m_guessed_frames - m_window_resimulated;
  m_window_resimulated = m_guessed_frames;
  TakeOverruns();
  // This window's stalls of theirs, taken from their running counts.
  const int stalls = std::min(m_peer_stalls - m_peer_stalls_seen, m_config.frame_rate);
  std::array<int, SPARED_FRAMES> spared{};
  for (int k = 0; k < SPARED_FRAMES; ++k)
    spared[k] = m_peer_spared[k] - m_peer_spared_seen[k];
  const int stall_delay = std::exchange(m_peer_stall_delay, INT_MAX);
  m_peer_stalls_seen = m_peer_stalls;
  m_peer_spared_seen = m_peer_spared;
  if (AnySeatParked() || (m_config.repair && m_config.repair->pending))
  {
    m_window_peer_reach = 0;
    return;
  }
  // This window's need: the least delay at which the other player would have stalled on none of
  // this player's inputs. Only stalls while it was waiting on this one's inputs count (its lag
  // reached max_rollback within the last EDGE_WINDOWS). A stall that ended within k frames needs k
  // more frames than its awaited input carried; a longer one needs more than any raise could give.
  // No window holds more stalls than frames, even from a hostile count.
  int need = NO_NEED;
  if (stalls > 0 && m_frame - m_edge_frame <= EDGE_WINDOWS * m_config.frame_rate)
  {
    int frames = 1;
    if (m_peer_reports_spared)
    {
      // SPARED_FRAMES + 1 when no count covers them all.
      while (frames <= SPARED_FRAMES &&
             *std::max_element(spared.begin(), spared.begin() + frames) < stalls)
        ++frames;
    }
    need = (stall_delay != INT_MAX ? stall_delay : m_delay) + frames;
  }
  // And how close to the edge they ran: their furthest reach minus the window is the least delay
  // that kept them within it. Never above the delay: an uncounted stall (a hitch's, or while
  // settling) is no reason to raise.
  need = std::max(need,
                  std::min(std::exchange(m_window_peer_reach, 0) - m_config.max_rollback, m_delay));
  std::shift_left(m_need_history.begin(), m_need_history.end(), 1);
  m_need_history.back() = need;
  m_evidence_windows = std::min(m_evidence_windows + 1, NEED_WINDOWS);
  // Room for a frame less: in none of the last ROOM_WINDOWS would the other player have stalled
  // with a frame less or run within a frame of their window's edge (two frames of room), and at
  // most one window stalled them even at this delay (a spike it couldn't spare either).
  static_assert(ROOM_WINDOWS <= NEED_WINDOWS && MAX_STALL_HOLD_WINDOWS < INT_MAX / 4);
  int tight = 0;
  int over = 0;
  for (int w = NEED_WINDOWS - ROOM_WINDOWS; w < NEED_WINDOWS; ++w)
  {
    tight += m_need_history[w] >= m_delay - 2 && m_need_history[w] <= m_delay ? 1 : 0;
    over += m_need_history[w] > m_delay ? 1 : 0;
  }
  const bool room = tight == 0 && over <= LONE_WINDOWS;
  // Consecutive quiet windows: none where a frame less would have left under two frames of room.
  // Nor any while a frame less would bring late corrections back.
  const int min_d = EffectiveMinDelay();
  const int correction_max =
      std::min(m_config.input_delay + m_config.correction_delay, m_config.max_delay);
  const bool tight_holds = m_delay <= m_config.input_delay && m_delay > min_d &&
                           m_config.correction_delay > 0 &&
                           TightOverrunWindows(0, TIGHT_DELAYS) > LOW_DELAY_TIGHT_HOLD;
  const bool corrections_hold = (m_delay <= correction_max && m_config.correction_delay > 0 &&
                                 OverrunWindows(0, OVERRUN_DELAYS) > OVERRUN_HOLD) ||
                                tight_holds;
  const bool quiet = (need < m_delay - 2 || need > m_delay) && !corrections_hold;
  m_quiet_windows = quiet ? std::min(m_quiet_windows + 1, INT_MAX / 2) : 0;
  m_windows_since_lower = std::min(m_windows_since_lower + 1, INT_MAX / 2);
  // A step down that survived probation: halve the quiet run the next one needs, back toward
  // STALL_HOLD_WINDOWS.
  if (m_windows_since_lower == PROBATION_WINDOWS)
    m_hold_windows = std::max(m_hold_windows / 2, STALL_HOLD_WINDOWS);
  if (m_fixed_delay || m_config.max_delay <= min_d)
    return;

  // What the link needs, with hysteresis.
  const int link =
      LatencyDelay(-LINK_DEAD_BAND_MS).value_or(m_typical_rtt ? m_delay : m_config.input_delay);
  const int link_holds =
      LatencyDelay(LINK_DEAD_BAND_MS).value_or(m_typical_rtt ? m_delay : m_config.input_delay);
  m_link_below_windows = link_holds < m_delay ? m_link_below_windows + 1 : 0;
  // A raise is worth it once it would have spared the other's stalls in at least RAISE_SPARED
  // windows per frame, among the windows since the last step down (at most NEED_WINDOWS): sustained
  // lateness a little delay cures. Raises go a frame at a time; the next window judges the next
  // frame.
  int raise_for = 0;
  int spared_windows = 0;
  for (int k = 1; m_delay + k <= m_config.max_delay && raise_for == 0; ++k)
  {
    int cured = 0;
    for (int w = NEED_WINDOWS - m_evidence_windows; w < NEED_WINDOWS; ++w)
      cured += m_need_history[w] > m_delay && m_need_history[w] <= m_delay + k ? 1 : 0;
    if (cured >= k * RAISE_SPARED)
    {
      raise_for = k;
      spared_windows = cured;
    }
  }
  // The same for late corrections, up to correction_max. Below input_delay (delay 1), rise back
  // sooner on > 25 ms hitches (TightOverrunWindows) or full > 33 ms stops before players feel it.
  int correct_for = 0;
  bool tight_raise = false;
  if (m_delay < m_config.input_delay && m_config.correction_delay > 0)
  {
    if (TightOverrunWindows(1, 2) >= LOW_DELAY_TIGHT_RAISE)
    {
      correct_for = 1;
      tight_raise = true;
    }
    else if (OverrunWindows(1, 2) >= LOW_DELAY_OVERRUN_RAISE)
    {
      correct_for = 1;
    }
  }
  for (int k = 1; m_delay + k <= correction_max && 1 + k < OVERRUN_DELAYS && correct_for == 0; ++k)
  {
    if (OverrunWindows(1, 1 + k) >= OVERRUN_RAISE)
      correct_for = k;
  }
  // A link-driven delay follows the link back down once it has wanted less for a few windows (e.g.
  // a first median inflated by a keyframe transfer); a stall-driven one waits out the quiet hold,
  // then steps down a frame per window while there is room.
  const bool link_down = m_delay_from_link && m_link_below_windows >= LINK_HOLD_WINDOWS;
  const int from = m_delay;
  // Raises a frame. Needing to soon after a step down means that was wrong: undo it, and require a
  // longer quiet run next time. Returns what to add to the note.
  const auto raise = [&]() -> std::string {
    m_quiet_windows = 0;
    m_delay_from_link = false;
    m_delay = std::clamp(m_delay + 1, link, m_config.max_delay);
    if (m_windows_since_lower >= PROBATION_WINDOWS)
    {
      ++m_stats.delay_raises;
      return "";
    }
    ++m_stats.delay_reverts;
    m_hold_windows = std::min(m_hold_windows * 2, MAX_STALL_HOLD_WINDOWS);
    m_windows_since_lower = INT_MAX / 2;
    return fmt::format("; undoes a step down, the next one waits for {} quiet s", m_hold_windows);
  };
  if (raise_for > 0)
  {
    std::string needs;
    for (int w = NEED_WINDOWS - m_evidence_windows; w < NEED_WINDOWS; ++w)
    {
      if (m_need_history[w] > m_delay)
        needs += fmt::format("{}{}", needs.empty() ? "" : " ", m_need_history[w]);
    }
    const std::string undone = raise();
    NoteDelay(from,
              fmt::format("{} frame{} more would have spared the other player's stalls on this "
                          "player's inputs in {} of the last {} s (the delays those "
                          "seconds needed: {}){}",
                          raise_for, raise_for == 1 ? "" : "s", spared_windows, m_evidence_windows,
                          needs, undone));
  }
  else if (link > m_delay)
  {
    RaiseToLink();
  }
  else if (correct_for > 0)
  {
    const int windows =
        tight_raise ? TightOverrunWindows(1, 2) : OverrunWindows(1, 1 + correct_for);
    const std::string undone = raise();
    NoteDelay(from,
              fmt::format("{} frame{} more would have kept the other player's corrections from "
                          "{} in {} of the last {} s{}",
                          correct_for, correct_for == 1 ? "" : "s",
                          tight_raise ? "slowing their picture" : "stopping their picture", windows,
                          m_overrun_windows, undone));
  }
  else if (m_delay > link_holds && room && !corrections_hold &&
           (m_delay > m_config.input_delay || m_config.correction_delay == 0 ||
            m_overrun_windows == OVERRUN_WINDOWS) &&
           (link_down || (m_quiet_windows >= m_hold_windows &&
                          (m_delay > correction_max || m_config.correction_delay == 0 ||
                           m_overrun_windows == OVERRUN_WINDOWS))))
  {
    // Above what the link needs, with room for a frame less: step down one. Earlier windows are
    // spent (the lateness that raised it has passed).
    std::string needs;
    for (int w = NEED_WINDOWS - ROOM_WINDOWS; w < NEED_WINDOWS; ++w)
    {
      needs += fmt::format("{}{}", needs.empty() ? "" : " ",
                           m_need_history[w] == NO_NEED ? std::string("-") :
                                                          std::to_string(m_need_history[w]));
    }
    --m_delay;
    ++m_stats.delay_lowers;
    m_windows_since_lower = 0;
    m_evidence_windows = 0;
    NoteDelay(from, link_down ? fmt::format("the link has needed {} for {} s", link_holds,
                                            m_link_below_windows) :
                                fmt::format("{} quiet s, and room for a frame less (in the "
                                            "last {} s, no second a frame less would have "
                                            "stalled the other player or run it within a frame of "
                                            "their window's edge, nor more than one this delay "
                                            "did not spare either: the delays those seconds "
                                            "needed: {})",
                                            m_quiet_windows, ROOM_WINDOWS, needs));
  }
  m_stats.delay = m_delay;
}
}  // namespace Orca::Net
