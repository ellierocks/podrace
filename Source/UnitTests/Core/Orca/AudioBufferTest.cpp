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

TEST(OrcaAudioBuffer, SoloGrowsOnRepeatedUnderflowsAndBacksOffShrinkHold)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = true;
  cfg.rollback_adaptive = false;
  cfg.min_target_ms = 24.0;
  cfg.min_post_callback_ms = 18.0;
  SessionAudioBuffer buf(cfg);

  // Inside the deadband around 24 ms: exact 1.0x rate (zero pitch shift).
  EXPECT_DOUBLE_EQ(buf.Update(24.0, 5.33, true, false, 0, false), 1.0);
  EXPECT_DOUBLE_EQ(buf.Update(26.0, 5.33, true, false, 0, false), 1.0);
  EXPECT_DOUBLE_EQ(buf.Update(22.0, 5.33, true, false, 0, false), 1.0);

  // High queue fill drains smoothly with rate <= 1.004 (<= 6.9 cents).
  double rate = 1.0;
  for (int i = 0; i < 200; ++i)
  {
    rate = buf.Update(48.0, 5.33, true, false, 0, false);
    EXPECT_GE(rate, 1.0);
    EXPECT_LE(rate, 1.0 + cfg.max_rate_adjust + 1e-12);
  }
  EXPECT_GT(rate, 1.001);

  // One isolated underflow in solo (e.g. a load blip) does not grow target.
  buf.OnUnderflow(false, 0);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0);

  // A second underflow within 30 s (e.g. a slower PC) DOES grow solo's target.
  for (int i = 0; i < 100; ++i)  // ~0.53 s > cooldown
    buf.Update(24.0, 5.33, true, false, 0, false);
  buf.OnUnderflow(false, 0);
  const double grown = 24.0 + cfg.pressure_step_ms;
  EXPECT_DOUBLE_EQ(buf.TargetMs(), grown);

  // After the initial 6 s quiet hold, target begins shrinking.
  for (int i = 0; i < 1300; ++i)  // ~6.9 s
    buf.Update(buf.TargetMs(), 5.33, true, false, 0, false);
  EXPECT_LT(buf.TargetMs(), grown);
  EXPECT_DOUBLE_EQ(buf.HoldBeforeShrinkSeconds(), 6.0);

  // If an underflow happens during probation (< 60 s after shrinking), solo regrows immediately
  // and doubles the hold time so it won't cycle back into crackling every ~10 s.
  buf.OnUnderflow(false, 0);
  EXPECT_DOUBLE_EQ(buf.HoldBeforeShrinkSeconds(), 12.0);
  const double regrown = buf.TargetMs();
  EXPECT_GT(regrown, grown - 1.0);

  // At 8 s quiet (past 6 s, under 12 s): still held at regrown, NOT shrinking yet.
  for (int i = 0; i < 1500; ++i)  // ~8 s
    buf.Update(regrown, 5.33, true, false, 0, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), regrown);

  // After > 12 s quiet it shrinks again, and another probation underflow doubles hold to 24 s.
  for (int i = 0; i < 1200; ++i)  // +6.4 s -> total 14.4 s > 12 s
    buf.Update(buf.TargetMs(), 5.33, true, false, 0, false);
  EXPECT_LT(buf.TargetMs(), regrown);
  buf.OnUnderflow(false, 0);
  EXPECT_DOUBLE_EQ(buf.HoldBeforeShrinkSeconds(), 24.0);

  // Two clean 60 s windows decay hold back step by step: 24 -> 12 -> 6 s.
  for (int i = 0; i < 30000; ++i)  // ~160 s clean
    buf.Update(buf.TargetMs(), 5.33, true, false, 0, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0);
  EXPECT_DOUBLE_EQ(buf.HoldBeforeShrinkSeconds(), 6.0);
}

TEST(OrcaAudioBuffer, LargeCallbacksRaiseEffectiveFloor)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = true;
  cfg.rollback_adaptive = false;
  cfg.min_target_ms = 24.0;
  cfg.min_post_callback_ms = 18.0;
  SessionAudioBuffer buf(cfg);

  // Small Linux callback (256 frames = 5.33 ms): stays at min_target_ms (24 ms).
  buf.Update(24.0, 5.33, true, false, 0, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0);

  // Windows WASAPI 480-frame (10 ms) callback: raises floor to 10 + 18 = 28 ms so post-callback
  // fill keeps the same headroom above Dequeue()'s 1-granule (4 ms) empty threshold.
  buf.Update(28.0, 10.0, true, false, 0, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 28.0);

  // Larger 960-frame (20 ms) device callback: raises floor to 20 + 18 = 38 ms.
  buf.Update(38.0, 20.0, true, false, 0, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 38.0);
}

TEST(OrcaAudioBuffer, CoopGrowsOnlyOnRollbackPressureAndShrinksSlowly)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = true;
  cfg.rollback_adaptive = true;
  cfg.min_target_ms = 24.0;
  cfg.min_post_callback_ms = 18.0;
  cfg.max_target_ms = 56.0;
  SessionAudioBuffer buf(cfg);

  // Rollbacks that finish with plenty of post-callback headroom left do NOT grow the buffer.
  // (16.0 - 5.33 = 10.67 ms > low_water_ms = 5.0 ms)
  for (u64 rb = 1; rb <= 10; ++rb)
    buf.Update(16.0, 5.33, true, true, rb, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0);

  // A rollback whose post-callback fill drops below low_water_ms grows proactively.
  // (9.5 - 5.33 = 4.17 ms <= 5.0 ms)
  buf.Update(9.5, 5.33, true, true, 11, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0 + cfg.pressure_step_ms);

  // Cooldown prevents one rollback burst from ratcheting every callback.
  buf.Update(8.0, 5.33, true, true, 11, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0 + cfg.pressure_step_ms);

  // Advance past cooldown, then trigger a rollback-related underflow -> grows by grow_step_ms.
  for (int i = 0; i < 80; ++i)
    buf.Update(28.0, 5.33, true, false, 11, false);
  buf.OnUnderflow(true, 12);
  const double grown = 24.0 + cfg.pressure_step_ms + cfg.grow_step_ms;
  EXPECT_DOUBLE_EQ(buf.TargetMs(), grown);

  // During the quiet hold period (6 s), target stays steady.
  for (int i = 0; i < 1000; ++i)  // ~5.33 s < 6 s
    buf.Update(grown, 5.33, true, false, 12, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), grown);

  // After the hold period, target shrinks slowly back to min_target_ms.
  for (int i = 0; i < 4000; ++i)  // ~21.3 s
    buf.Update(buf.TargetMs(), 5.33, true, false, 12, false);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), cfg.min_target_ms);

  // Regrowing on rollback pressure within 60 s of shrinking doubles the hold time.
  buf.Update(9.5, 5.33, true, true, 13, false);
  EXPECT_DOUBLE_EQ(buf.HoldBeforeShrinkSeconds(), 12.0);
}

TEST(OrcaAudioBuffer, HoldAndMuteFreezeAdaptationAndReanchorOnResume)
{
  SessionAudioBuffer::Config cfg;
  cfg.adaptive = true;
  cfg.min_target_ms = 24.0;
  cfg.min_post_callback_ms = 18.0;
  SessionAudioBuffer buf(cfg);

  // Seed EWMA at 40 ms.
  for (int i = 0; i < 200; ++i)
    buf.Update(40.0, 5.33, true, false, 0, false);
  EXPECT_GT(buf.SmoothedFillMs(), 35.0);

  // While muted (replay seek, fast load, or repair/stall hold): rate is 1.0 and target stays put.
  for (int i = 0; i < 50; ++i)
    EXPECT_DOUBLE_EQ(buf.Update(0.0, 5.33, true, false, 1, true), 1.0);
  EXPECT_DOUBLE_EQ(buf.TargetMs(), 24.0);

  // Resuming at 24 ms re-anchors EWMA cleanly instead of dragging down from 40 ms.
  EXPECT_DOUBLE_EQ(buf.Update(24.0, 5.33, true, false, 1, false), 1.0);
  EXPECT_DOUBLE_EQ(buf.SmoothedFillMs(), 24.0);
}
}  // namespace
