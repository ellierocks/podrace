// SPDX-License-Identifier: GPL-2.0-or-later

#include <gtest/gtest.h>

#include "AudioCommon/SessionAudioBuffer.h"

namespace
{
using AudioCommon::ChooseCubebLatencyFrames;
using AudioCommon::SessionAudioBuffer;

TEST(OrcaAudioBuffer, CubebLatencySelectionForWindowsLinuxAndSurround)
{
  // Windows WASAPI stereo: exact 10 ms default period (480 frames at 48 kHz), not bumped to 512.
  EXPECT_EQ(ChooseCubebLatencyFrames("wasapi", 48000, 480, true), 480u);
  EXPECT_EQ(ChooseCubebLatencyFrames("wasapi", 44100, 441, true), 441u);
  // Larger device minimums are still respected on WASAPI.
  EXPECT_EQ(ChooseCubebLatencyFrames("wasapi", 48000, 960, true), 960u);
  // Tiny device minimums clamp to the 256-frame stereo floor.
  EXPECT_EQ(ChooseCubebLatencyFrames("wasapi", 48000, 128, true), 256u);

  // Linux PulseAudio/PipeWire stereo: capped at 8 ms (384 frames at 48 kHz), below cubeb_pulse's
  // hardcoded 25 ms (1200-frame) minimum.
  EXPECT_EQ(ChooseCubebLatencyFrames("pulse", 48000, 1200, true), 384u);
  EXPECT_EQ(ChooseCubebLatencyFrames("pulse-rust", 48000, 1200, true), 384u);
  // If PulseAudio ever reports a smaller minimum than 8 ms, honor it down to 256.
  EXPECT_EQ(ChooseCubebLatencyFrames("pulse", 48000, 300, true), 300u);

  // Surround (DPL2) keeps Dolphin's 512-frame floor and respects backend minimums.
  EXPECT_EQ(ChooseCubebLatencyFrames("wasapi", 48000, 480, false), 512u);
  EXPECT_EQ(ChooseCubebLatencyFrames("pulse", 48000, 1200, false), 1200u);
}

TEST(OrcaAudioBuffer, SoloStaysLowAndTracksSmoothlyWithinPitchLimit)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = false;
  cfg.min_target_ms = 16.0;
  SessionAudioBuffer buf(cfg);

  // Inside the deadband around 16 ms: exact 1.0x rate (zero pitch shift).
  EXPECT_DOUBLE_EQ(buf.Update(16.0, 5.33, true, false, 0, false), 1.0);
  EXPECT_DOUBLE_EQ(buf.Update(18.0, 5.33, true, false, 0, false), 1.0);
  EXPECT_DOUBLE_EQ(buf.Update(14.0, 5.33, true, false, 0, false), 1.0);

  // High queue fill drains smoothly with rate <= 1.004 (<= 6.9 cents).
  double rate = 1.0;
  for (int i = 0; i < 200; ++i)
  {
    rate = buf.Update(44.0, 5.33, true, false, 0, false);
    EXPECT_GE(rate, 1.0);
    EXPECT_LE(rate, 1.0 + cfg.max_rate_adjust + 1e-12);
  }
  EXPECT_GT(rate, 1.001);

  // Solo never grows target even on an underflow.
  buf.OnUnderflow(false, 0);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 16.0);
}

TEST(OrcaAudioBuffer, CoopGrowsOnlyOnRollbackPressureAndShrinksSlowly)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = true;
  cfg.min_target_ms = 16.0;
  cfg.max_target_ms = 56.0;
  SessionAudioBuffer buf(cfg);

  // Rollbacks that finish with plenty of headroom left do NOT grow the buffer.
  for (u64 rb = 1; rb <= 10; ++rb)
    buf.Update(12.0, 5.33, true, true, rb, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 16.0);

  // A rollback that drains the queue below low_water_ms grows proactively.
  buf.Update(4.0, 5.33, true, true, 11, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 16.0 + cfg.pressure_step_ms);

  // Cooldown prevents one rollback burst from ratcheting every callback.
  buf.Update(3.0, 5.33, true, true, 11, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 16.0 + cfg.pressure_step_ms);

  // Advance past cooldown, then trigger a rollback-related underflow -> grows by grow_step_ms.
  for (int i = 0; i < 80; ++i)
    buf.Update(20.0, 5.33, true, false, 11, false);
  buf.OnUnderflow(true, 12);
  const double grown = 16.0 + cfg.pressure_step_ms + cfg.grow_step_ms;
  EXPECT_DOUBLE_EQ(buf.TargetMs(), grown);

  // During the quiet hold period (6 s), target stays steady.
  for (int i = 0; i < 1000; ++i)  // ~5.33 s < 6 s
    buf.Update(grown, 5.33, true, false, 12, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), grown);

  // After the hold period, target shrinks slowly back to min_target_ms.
  for (int i = 0; i < 4000; ++i)  // ~21.3 s
    buf.Update(buf.TargetMs(), 5.33, true, false, 12, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), cfg.min_target_ms);

  // A single isolated non-rollback underflow does not grow target; a second within 10 s does.
  buf.OnUnderflow(false, 12);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), cfg.min_target_ms);
  for (int i = 0; i < 100; ++i)  // ~0.53 s > cooldown, < 10 s
    buf.Update(16.0, 5.33, true, false, 12, false);
  buf.OnUnderflow(false, 12);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), cfg.min_target_ms + cfg.pressure_step_ms);
}

TEST(OrcaAudioBuffer, HoldAndMuteFreezeAdaptationAndReanchorOnResume)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = true;
  cfg.min_target_ms = 16.0;
  SessionAudioBuffer buf(cfg);

  // Seed EWMA at 40 ms.
  for (int i = 0; i < 200; ++i)
    buf.Update(40.0, 5.33, true, false, 0, false);
  EXPECT_GT(buf.SmoothedFillMs(), 35.0);

  // While muted (replay seek, fast load, or repair/stall hold): rate is 1.0 and target stays put.
  for (int i = 0; i < 50; ++i)
    EXPECT_DOUBLE_EQ(buf.Update(0.0, 5.33, true, false, 1, true), 1.0);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 16.0);

  // Resuming at 16 ms re-anchors EWMA cleanly instead of dragging down from 40 ms.
  EXPECT_DOUBLE_EQ(buf.Update(16.0, 5.33, true, false, 1, false), 1.0);
  EXPECT_DOUBLE_EQ(buf.SmoothedFillMs(), 16.0);
}
}  // namespace
