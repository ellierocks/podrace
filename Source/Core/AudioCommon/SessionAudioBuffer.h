// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <string_view>

#include "Common/CommonTypes.h"

namespace AudioCommon
{
// Chooses the Cubeb output latency in frames for a stream.
// Surround (DPL2) keeps Dolphin's 512-frame floor. Stereo drops the floor to 256 frames so
// Windows WASAPI uses its exact 10 ms default period (480 frames at 48 kHz) instead of rounding
// 512 frames (10.67 ms) up to an extra period, and caps Linux PulseAudio/PipeWire below
// cubeb_pulse's hardcoded 25 ms minimum (1200 frames).
inline u32 ChooseCubebLatencyFrames(std::string_view backend_id, u32 sample_rate,
                                    u32 minimum_latency, bool stereo, u32 surround_floor = 512)
{
  if (!stereo)
    return std::max(surround_floor, minimum_latency);

  constexpr u32 STEREO_FLOOR = 256;
  constexpr u32 PULSE_TARGET_MS = 8;

  if (backend_id == "pulse" || backend_id == "pulse-rust")
  {
    const u32 pulse_target =
        std::max(STEREO_FLOOR, static_cast<u32>((u64{sample_rate} * PULSE_TARGET_MS + 999) / 1000));
    return minimum_latency > 0 ? std::min(minimum_latency, pulse_target) : pulse_target;
  }

  return std::max(STEREO_FLOOR, minimum_latency);
}

// Host-side adaptive mixer queue target for Orca sessions.
//
// Dolphin's default MixerFifo leaves the queue wherever boot/loads happen to leave it (often
// 24-50 ms) until it drifts into an overflow or underflow, and forces an 80 ms ceiling in sessions.
// SessionAudioBuffer keeps the queue centered around a tight target fill using a slow EWMA and
// subtle proportional rate control (<= 0.4%, ~6.9 cents: inaudible, no clicks, no dropped samples).
//
// In solo/replay sessions (rollback_adaptive = false), target starts at min_target_ms and grows
// only if repeated host underflows occur (e.g. a slower PC), preventing persistent crackle.
// In co-op rollback sessions (rollback_adaptive = true), target also grows proactively when
// rollback re-runs drain headroom or cause an underflow. Both shrink slowly after a quiet hold
// period, doubling the hold (probation backoff) if regrowth is needed soon after shrinking so the
// buffer doesn't cycle between shrinking and crackling.
class SessionAudioBuffer final
{
public:
  struct Config
  {
    bool adaptive = true;
    bool rollback_adaptive = false;
    double min_target_ms = 24.0;
    // Minimum queue fill to retain AFTER a callback drains callback_ms, so larger host periods
    // (e.g. Windows WASAPI 480-frame / 10 ms or 960-frame / 20 ms devices) keep the same margin
    // above Dequeue()'s 1-granule (4 ms) empty threshold as Linux's smaller callbacks.
    double min_post_callback_ms = 18.0;
    double max_target_ms = 56.0;
    // Extra headroom above target_ms before MixerFifo's hard overflow jump triggers, so Rush Frame
    // Presentation bursts never drop audio.
    double overflow_headroom_ms = 48.0;
    // Below this post-callback fill during/just after a rollback, grow proactively before
    // underflowing.
    double low_water_ms = 5.0;
    double grow_step_ms = 10.0;
    double pressure_step_ms = 6.0;
    double grow_cooldown_s = 0.35;
    double non_rb_repeat_window_s = 30.0;
    double hold_before_shrink_s = 6.0;
    double max_hold_before_shrink_s = 120.0;
    double shrink_probation_s = 60.0;
    double shrink_ms_per_s = 2.0;
    // EWMA and deadband parameters for click-free, pitch-transparent convergence.
    double ewma_tau_ms = 300.0;
    double deadband_ms = 2.5;
    double gain_per_ms = 0.00025;
    double max_rate_adjust = 0.004;
  };

  SessionAudioBuffer() = default;
  explicit SessionAudioBuffer(const Config& config)
      : m_config(config), m_target_ms(config.min_target_ms),
        m_hold_before_shrink_s(config.hold_before_shrink_s)
  {
  }

  void Configure(const Config& config)
  {
    m_config = config;
    const double floor_ms = EffectiveMinTargetMs();
    m_target_ms = std::clamp(m_target_ms, floor_ms, m_config.max_target_ms);
    m_hold_before_shrink_s = std::clamp(m_hold_before_shrink_s, m_config.hold_before_shrink_s,
                                        m_config.max_hold_before_shrink_s);
    if (!m_config.adaptive)
      m_target_ms = floor_ms;
  }

  void Reset()
  {
    m_last_callback_ms = 0.0;
    m_target_ms = m_config.min_target_ms;
    m_smoothed_fill_ms = m_target_ms;
    m_ewma_initialized = false;
    m_was_muted = false;
    m_quiet_s = 0.0;
    m_hold_before_shrink_s = m_config.hold_before_shrink_s;
    m_since_shrink_s = m_config.shrink_probation_s + 1.0;
    m_shrunk_recently = false;
    m_grow_cooldown_s = 0.0;
    m_recent_rollback_s = 10.0;
    m_since_non_rb_underflow_s = 100.0;
    m_last_resim_count = 0;
  }

  // Called once per Mix() callback on the audio thread. Returns the input sample rate multiplier
  // (1.0 +/- max_rate_adjust) that smoothly guides the queue fill toward TargetMs().
  double Update(double current_fill_ms, double callback_ms, bool is_running, bool resimulating,
                u64 resim_count, bool muted)
  {
    const bool new_rollback = resimulating || (resim_count != m_last_resim_count);
    m_last_resim_count = resim_count;

    if (!is_running || muted || callback_ms <= 0.0)
    {
      if (muted || !is_running)
        m_was_muted = true;
      return 1.0;
    }

    m_last_callback_ms = callback_ms;
    const double floor_ms = EffectiveMinTargetMs();
    if (!m_config.adaptive)
      m_target_ms = floor_ms;
    else if (m_target_ms < floor_ms)
      m_target_ms = floor_ms;

    if (m_was_muted)
    {
      // Re-anchor EWMA after a replay seek, fast load, or repair/stall hold.
      m_ewma_initialized = false;
      m_was_muted = false;
    }

    const double dt_s = callback_ms / 1000.0;
    m_quiet_s += dt_s;
    m_grow_cooldown_s = std::max(0.0, m_grow_cooldown_s - dt_s);
    m_since_non_rb_underflow_s = std::min(100.0, m_since_non_rb_underflow_s + dt_s);
    if (m_shrunk_recently || m_hold_before_shrink_s > m_config.hold_before_shrink_s)
    {
      m_since_shrink_s += dt_s;
      if (m_since_shrink_s >= m_config.shrink_probation_s)
      {
        m_shrunk_recently = false;
        m_hold_before_shrink_s =
            std::max(m_config.hold_before_shrink_s, m_hold_before_shrink_s * 0.5);
        m_since_shrink_s = 0.0;
      }
    }
    if (new_rollback)
      m_recent_rollback_s = 0.0;
    else
      m_recent_rollback_s = std::min(10.0, m_recent_rollback_s + dt_s);

    if (!m_ewma_initialized)
    {
      m_smoothed_fill_ms = current_fill_ms;
      m_ewma_initialized = true;
    }
    else
    {
      const double alpha = 1.0 - std::exp(-callback_ms / m_config.ewma_tau_ms);
      m_smoothed_fill_ms += alpha * (current_fill_ms - m_smoothed_fill_ms);
    }

    if (m_config.adaptive)
    {
      const double post_callback_fill_ms = current_fill_ms - callback_ms;
      // Proactive growth in co-op: a rollback drained the queue close to empty.
      if (m_config.rollback_adaptive && m_recent_rollback_s <= 0.25 &&
          post_callback_fill_ms <= m_config.low_water_ms)
      {
        m_quiet_s = 0.0;
        if (m_grow_cooldown_s <= 0.0)
          Grow(m_config.pressure_step_ms);
      }
      else if (m_target_ms > floor_ms && m_quiet_s >= m_hold_before_shrink_s)
      {
        m_target_ms = std::max(floor_ms, m_target_ms - m_config.shrink_ms_per_s * dt_s);
        m_shrunk_recently = true;
        m_since_shrink_s = 0.0;
      }
    }

    const double error_ms = m_smoothed_fill_ms - m_target_ms;
    if (std::abs(error_ms) <= m_config.deadband_ms)
      return 1.0;

    const double excess_ms =
        error_ms > 0.0 ? (error_ms - m_config.deadband_ms) : (error_ms + m_config.deadband_ms);
    const double adj = std::clamp(excess_ms * m_config.gain_per_ms, -m_config.max_rate_adjust,
                                  m_config.max_rate_adjust);
    return 1.0 + adj;
  }

  // Called from Dequeue() on an underflow while emulation is running and unmuted.
  void OnUnderflow(bool resimulating, u64 resim_count)
  {
    const bool rollback_related =
        m_config.rollback_adaptive &&
        (resimulating || (resim_count != m_last_resim_count) || m_recent_rollback_s <= 0.35);
    m_last_resim_count = resim_count;
    m_quiet_s = 0.0;

    if (!m_config.adaptive)
    {
      m_smoothed_fill_ms = m_target_ms;
      return;
    }

    if (rollback_related)
    {
      m_recent_rollback_s = 0.0;
      if (m_grow_cooldown_s <= 0.0)
        Grow(m_config.grow_step_ms);
    }
    else
    {
      // Ignore a single isolated non-rollback blip (e.g. a load transition), unless we just
      // shrank into this size (probation) or underflows repeat within non_rb_repeat_window_s.
      const bool repeat = m_since_non_rb_underflow_s <= m_config.non_rb_repeat_window_s;
      if ((m_shrunk_recently || repeat) && m_grow_cooldown_s <= 0.0)
        Grow(m_config.pressure_step_ms);
      m_since_non_rb_underflow_s = 0.0;
    }
    m_smoothed_fill_ms = m_target_ms;
  }

  void OnOverflow() { m_smoothed_fill_ms = m_target_ms; }

  double TargetMs() const { return m_target_ms; }
  double EffectiveMinTargetMs() const
  {
    const double cb_floor = m_last_callback_ms + m_config.min_post_callback_ms;
    return std::min(m_config.max_target_ms, std::max(m_config.min_target_ms, cb_floor));
  }
  double MaxQueueMs() const { return m_target_ms + m_config.overflow_headroom_ms; }
  double SmoothedFillMs() const { return m_smoothed_fill_ms; }
  double HoldBeforeShrinkSeconds() const { return m_hold_before_shrink_s; }

  std::size_t TargetGranules(double in_sample_rate, std::size_t granule_overlap,
                             std::size_t max_granules) const
  {
    const double granules = m_target_ms * in_sample_rate / (1000.0 * granule_overlap);
    return std::clamp<std::size_t>(static_cast<std::size_t>(std::llround(granules)), 2,
                                   max_granules);
  }

  std::size_t MaxQueueGranules(double in_sample_rate, std::size_t granule_overlap,
                               std::size_t max_granules) const
  {
    const double granules = MaxQueueMs() * in_sample_rate / (1000.0 * granule_overlap);
    return std::clamp<std::size_t>(static_cast<std::size_t>(std::llround(granules)), 4,
                                   max_granules);
  }

private:
  void Grow(double step_ms)
  {
    m_target_ms = std::min(m_config.max_target_ms, m_target_ms + step_ms);
    m_grow_cooldown_s = m_config.grow_cooldown_s;
    if (m_shrunk_recently && m_since_shrink_s < m_config.shrink_probation_s)
    {
      m_hold_before_shrink_s =
          std::min(m_config.max_hold_before_shrink_s, m_hold_before_shrink_s * 2.0);
      m_shrunk_recently = false;
      m_since_shrink_s = 0.0;
    }
  }

  Config m_config;
  double m_last_callback_ms = 0.0;
  double m_target_ms = 24.0;
  double m_smoothed_fill_ms = 24.0;
  bool m_ewma_initialized = false;
  bool m_was_muted = false;
  double m_quiet_s = 0.0;
  double m_hold_before_shrink_s = 6.0;
  double m_since_shrink_s = 61.0;
  bool m_shrunk_recently = false;
  double m_grow_cooldown_s = 0.0;
  double m_recent_rollback_s = 10.0;
  double m_since_non_rb_underflow_s = 100.0;
  u64 m_last_resim_count = 0;
};
}  // namespace AudioCommon
