// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <cmath>
#include <string>

#include <gtest/gtest.h>

#include "InputCommon/ControllerEmu/ControlGroup/AnalogStick.h"
#include "InputCommon/StickShape.h"

using namespace InputCommon;

namespace
{
// Rests at (138, 118), and only goes 80 to the left where the other ways go 100.
constexpr const char* WORN = "2:2560,-2560,28160,-2560,20736,15616,2560,23040,-15616,15616,-17920,-2560,"
                             "-15616,-20736,2560,-28160,20736,-20736";

std::array<int, 2> Tuned(const StickTuning& tuning, int x, int y)
{
  u8 bytes[2] = {static_cast<u8>(x), static_cast<u8>(y)};
  TuneStick(tuning, &bytes[0], &bytes[1]);
  return {bytes[0], bytes[1]};
}
using Bytes = std::array<int, 2>;

// A gamepad's stick as GCPad has it.
class GamepadStick : public ControllerEmu::OctagonAnalogStick
{
public:
  GamepadStick() : OctagonAnalogStick("Main Stick", 0.7874016) {}
  // Where it is for the game's pad, of 127.
  Bytes At(double x, double y) const
  {
    const auto at = Reshape(x, y);
    return {static_cast<int>(std::lround(at.x * 127)), static_cast<int>(std::lround(at.y * 127))};
  }
};
}  // namespace

TEST(StickShape, NothingSetChangesNothing)
{
  for (const auto& tunings : {ReadStickTunings("", ""), ReadStickTunings("", "1:15,2:10")})
  {
    for (int x = 0; x < 256; x += 5)
      for (int y = 0; y < 256; y += 5)
        EXPECT_EQ(Tuned(tunings[0], x, y), (Bytes{x, y}));
  }
}

TEST(StickShape, AWornStickRestsInTheMiddleAndReachesTheEdge)
{
  const auto tunings = ReadStickTunings(WORN, "");
  ASSERT_TRUE(tunings[1].shape);
  EXPECT_FALSE(tunings[0].shape);
  EXPECT_EQ(Tuned(tunings[1], 138, 118), (Bytes{128, 128}));
  EXPECT_EQ(Tuned(tunings[1], 238, 118), (Bytes{228, 128}));
  EXPECT_EQ(Tuned(tunings[1], 58, 118), (Bytes{28, 128}));
  EXPECT_EQ(Tuned(tunings[1], 98, 118), (Bytes{78, 128}));
  EXPECT_EQ(Tuned(tunings[1], 138, 218), (Bytes{128, 228}));
  EXPECT_EQ(Tuned(tunings[1], 209, 189), (Bytes{199, 199}));
  // No further than a good one.
  EXPECT_EQ(Tuned(tunings[1], 255, 118), (Bytes{228, 128}));
}

TEST(StickShape, TheGameStartsAtTheEndOfTheDeadZone)
{
  for (const int percent : {20, 35, 60})
  {
    const auto tuning = ReadStickTunings("", "1:" + std::to_string(percent))[0];
    // PADClamp takes 15 off an axis.
    EXPECT_LE(Tuned(tuning, 128 + percent, 128)[0], 128 + 15);
    EXPECT_GT(Tuned(tuning, 128 + percent + 2, 128)[0], 128 + 15);
    EXPECT_EQ(Tuned(tuning, 228, 128), (Bytes{228, 128}));
    EXPECT_EQ(Tuned(tuning, 128, 28), (Bytes{128, 28}));
    int before = 0;
    for (int x = 128; x < 256; ++x)
    {
      const int now = Tuned(tuning, x, 128)[0];
      EXPECT_GE(now, before);
      before = now;
    }
  }
}

// The launcher writes a gamepad's calibration for Dolphin's own (Shape::gate in pc_stick.rs).
TEST(StickShape, ACalibratedGamepadFeelsLikeAGoodOneThatIsNot)
{
  const GamepadStick good;
  GamepadStick same, worn;
  same.SetCalibrationData(std::vector<double>(8, 0.7937));
  // Rests up to the right, and goes 80% as far.
  worn.SetCalibrationData(std::vector<double>(8, 0.8 * 0.7937));
  worn.SetCenter({0.1, 0.05});
  for (int degrees = 0; degrees < 360; degrees += 5)
  {
    for (double tilt = 0; tilt <= 1; tilt += 0.1)
    {
      const double x = tilt * std::cos(degrees * 0.017453292519943295);
      const double y = tilt * std::sin(degrees * 0.017453292519943295);
      const Bytes expected = good.At(x, y);
      for (const Bytes& at : {same.At(x, y), worn.At(0.1 + 0.8 * x, 0.05 + 0.8 * y)})
      {
        EXPECT_NEAR(at[0], expected[0], 1);
        EXPECT_NEAR(at[1], expected[1], 1);
      }
    }
  }
  // Keys on the same port have no resting place to take off.
  EXPECT_EQ(worn.At(0, 0), (Bytes{0, 0}));
  EXPECT_EQ(worn.At(0, 1)[0], 0);
  EXPECT_EQ(worn.At(-1, 0)[1], 0);
  // Another type of gamepad in its place plays as if nothing was set.
  worn.SetTuningUsed(false);
  EXPECT_EQ(worn.At(0.1, 0.05), good.At(0.1, 0.05));
  EXPECT_EQ(worn.At(0.5, 0.5), good.At(0.5, 0.5));
}

TEST(StickShape, TextThatCannotBeReadIsLeftOut)
{
  for (const std::string text : {"1", "5:1,2", "1:1,2,3", "1:0,0,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1"})
  {
    for (const auto& tuning : ReadStickTunings(std::string(WORN) + ";" + text, ""))
      EXPECT_FALSE(tuning.shape) << text;
  }
  for (const char* text : {"1:x", "1:20,9:20", "1:-3", "1:95"})
  {
    for (const auto& tuning : ReadStickTunings("", text))
      EXPECT_EQ(tuning.dead_zone, 0) << text;
  }
}

TEST(StickShape, ACalibrationIsOnlyForTheGamepadItWasMadeOn)
{
  const char* const made_on = "1:SDL/0/DualSense\t2:SDL/1/Xbox/360";
  EXPECT_FALSE(InputCommon::IsAnotherGamepad(made_on, 0, {"SDL/0/DualSense", "SDL/1/DualSense"}));
  EXPECT_TRUE(InputCommon::IsAnotherGamepad(made_on, 1, {"SDL/0/DualSense", "SDL/1/DualSense"}));
  EXPECT_FALSE(InputCommon::IsAnotherGamepad(made_on, 1, {"SDL/1/Xbox/360"}));
  EXPECT_TRUE(InputCommon::IsAnotherGamepad(made_on, 0, {"XInput2/0/Keyboard", "SDL/0/DualSense 2"}));
  // Not connected, or nothing known about it.
  EXPECT_FALSE(InputCommon::IsAnotherGamepad(made_on, 0, {"SDL/10/Another"}));
  EXPECT_FALSE(InputCommon::IsAnotherGamepad(made_on, 2, {"SDL/2/Another"}));
  EXPECT_FALSE(InputCommon::IsAnotherGamepad("", 0, {"SDL/0/Another"}));
  EXPECT_FALSE(InputCommon::IsAnotherGamepad("1:SDL", 0, {"SDL/0/Another"}));
}
