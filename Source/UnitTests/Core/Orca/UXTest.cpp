// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <utility>
#include <vector>

#include <fmt/format.h>
#include <gtest/gtest.h>
#include <imgui.h>

#include "Core/Orca/Session/Events.h"
#include "Core/Orca/UX/GamePatches.h"
#include "Core/Orca/UX/ModStats.h"
#include "Core/Orca/UX/Overlay.h"
#include "VideoCommon/OnScreenDisplay.h"

using namespace Orca::UX;

TEST(OrcaUXOverlay, WaitingOnlyAfterAQuarterSecondOfStall)
{
  OverlayModel m;
  EXPECT_EQ(m.View(0, 0).waiting, "");
  EXPECT_EQ(m.View(100, OverlayModel::WAITING_AFTER_MS).waiting, "");
  EXPECT_NE(m.View(160, OverlayModel::WAITING_AFTER_MS + 1).waiting.find("Waiting"), std::string::npos);
  // Long enough to be a lost link.
  EXPECT_NE(m.View(180, OverlayModel::RECONNECTING_AFTER_MS + 1).waiting.find("Reconnecting"),
            std::string::npos);
  EXPECT_EQ(m.View(200, 0).waiting, "");
}

TEST(OrcaUXOverlay, ANoticeFadesOutAtTheEndOfItsTime)
{
  OverlayModel m;
  m.AddNotice("first", 0);
  m.AddNotice("second", 1000);
  const auto both = m.View(5000, 0).notices;
  ASSERT_EQ(both.size(), 2u);
  EXPECT_EQ(both[0].text, "first");
  EXPECT_EQ(both[1].text, "second");
  EXPECT_FLOAT_EQ(both[0].alpha, 1);
  EXPECT_NEAR(m.View(OverlayModel::NOTICE_MS - OverlayModel::NOTICE_FADE_MS / 2, 0).notices[0].alpha,
              0.5f, 1e-4);
  const auto one = m.View(OverlayModel::NOTICE_MS + 1, 0).notices;
  ASSERT_EQ(one.size(), 1u);
  EXPECT_EQ(one[0].text, "second");
  EXPECT_TRUE(m.View(OverlayModel::NOTICE_MS + 1001, 0).notices.empty());
}

TEST(OrcaUXModStats, FrameRateIsOfTheLastSecond)
{
  StatValues v;
  double now = 0;
  const auto play = [&](int frames, double every) {
    for (int i = 0; i < frames; ++i)
      v.FrameShown(now += every);
  };
  play(59, 1000 / 60.0);
  EXPECT_EQ(v.Text(ModStat::FPS), "");
  play(120, 1000 / 60.0);
  EXPECT_EQ(v.Text(ModStat::FPS), "60 fps");
  play(60, 1000 / 30.0);
  EXPECT_EQ(v.Text(ModStat::FPS), "30 fps");
  // Nothing was shown for ten seconds.
  play(1, 10000);
  EXPECT_LE(std::stoi(v.Text(ModStat::FPS)), 4);
}

TEST(OrcaUXModStats, PingIsTheLowestOfHalfASecond)
{
  StatValues v;
  for (int i = 0; i < 29; ++i)
    v.Ping(i * 16.7, i == 7 ? 31 : 40);
  EXPECT_EQ(v.Text(ModStat::PING), "");
  v.Ping(501, 90);
  EXPECT_EQ(v.Text(ModStat::PING), "31 ms");
  // Gone with the link, and measured anew after it.
  v.Ping(520, -1);
  EXPECT_EQ(v.Text(ModStat::PING), "");
  v.Ping(540, 50);
  EXPECT_EQ(v.Text(ModStat::PING), "");
  v.Ping(1100, 60);
  EXPECT_EQ(v.Text(ModStat::PING), "50 ms");
}

TEST(OrcaUXModStats, OnlyWhatFitsAScreenIsDrawn)
{
  const ModStat good{ModStat::FPS, 48, 0, 0.35f, 0xffffff, ModStat::LEFT};
  EXPECT_TRUE(Drawable(good));
  const auto with = [&](auto change) {
    ModStat stat = good;
    change(stat);
    return Drawable(stat);
  };
  EXPECT_FALSE(with([](ModStat& s) { s.kind = 2; }));
  EXPECT_FALSE(with([](ModStat& s) { s.align = 3; }));
  EXPECT_FALSE(with([](ModStat& s) { s.x = std::nanf(""); }));
  EXPECT_FALSE(with([](ModStat& s) { s.y = 1e9f; }));
  EXPECT_FALSE(with([](ModStat& s) { s.size = std::nanf(""); }));
  EXPECT_FALSE(with([](ModStat& s) { s.size = 0; }));
  EXPECT_FALSE(with([](ModStat& s) { s.size = 1e9f; }));
}

TEST(OrcaUXOverlay, OnlyThePartOfThePictureInTheWindowIsUsed)
{
  // Letterboxed: all of it.
  const PictureArea inside = VisiblePicture({100, 0, 800, 600}, 1000, 600);
  EXPECT_FLOAT_EQ(inside.x, 100);
  EXPECT_FLOAT_EQ(inside.w, 800);
  // Cropped to fill: what the window shows.
  const PictureArea cropped = VisiblePicture({-50, -20, 1100, 640}, 1000, 600);
  EXPECT_FLOAT_EQ(cropped.x, 0);
  EXPECT_FLOAT_EQ(cropped.y, 0);
  EXPECT_FLOAT_EQ(cropped.w, 1000);
  EXPECT_FLOAT_EQ(cropped.h, 600);
}

// Text in a very short picture would round to 0 px, which ImGui asserts on
// (ImFontAtlasBakedGetOrAdd: font_size > 0.0f). Below the minimum height the overlay draws nothing.
TEST(OrcaUXOverlay, NothingInAPictureTooThinForText)
{
  for (const float h : {0.0f, 1.0f, 2.0f, 16.0f, 17.0f, 99.0f, -5.0f, std::nanf("")})
    EXPECT_EQ(OverlayUnit(h), 0.0f) << h;
  EXPECT_FLOAT_EQ(OverlayUnit(OVERLAY_MIN_HEIGHT), OVERLAY_MIN_HEIGHT / 100);
  EXPECT_FLOAT_EQ(OverlayUnit(1080), 10.8f);
  // Wherever it draws, its smallest text (3 units) rounds to at least one pixel.
  for (float h = OVERLAY_MIN_HEIGHT; h < 4000; h += 0.5f)
    ASSERT_GE(std::floor(3 * OverlayUnit(h) + 0.5f), 1.0f) << h;
}

// Draws the real overlay (via OSD::DrawHostOverlay) into ImGui frames set up like OnScreenUI's,
// with a notice so there is something to draw.
class OrcaUXOverlayDraw : public ::testing::Test
{
protected:
  void SetUp() override
  {
    m_context = ImGui::CreateContext();
    ImGuiIO& io = ImGui::GetIO();
    io.BackendFlags |=
        ImGuiBackendFlags_RendererHasTextures | ImGuiBackendFlags_RendererHasVtxOffset;
    io.Fonts->AddFontDefault();
    InitOverlay();
    ShowNotice("The games had drifted apart. They match again.");
  }
  void TearDown() override
  {
    ShutdownOverlay();
    ImGui::DestroyContext(m_context);
  }
  // The frame's vertex count; only the overlay draws.
  static int Frame(float width, float height)
  {
    ImGuiIO& io = ImGui::GetIO();
    io.DisplaySize = ImVec2(width, height);
    io.DeltaTime = 1.0f / 60;
    ImGui::NewFrame();
    OSD::DrawHostOverlay();
    ImGui::Render();
    return ImGui::GetDrawData()->TotalVtxCount;
  }
  ImGuiContext* m_context = nullptr;
};

// Any picture size, even 0 px, draws without an ImGui assert: a window shrunk to a few pixels
// would otherwise round the overlay's text to 0 px. The overlay draws only in pictures at least
// OVERLAY_MIN_HEIGHT tall.
TEST_F(OrcaUXOverlayDraw, AnyPictureSizeDrawsWithoutAnImGuiAssert)
{
  const std::size_t failures = ImGuiAssertFailures();
  // Backbuffer heights; no negatives, since ImGui itself asserts on a negative DisplaySize.
  for (const float h : {480.0f, 0.0f, 1.0f, 10.0f, 16.0f, 17.0f, 33.0f, 99.0f, 100.0f, 1080.0f})
  {
    SCOPED_TRACE(h);
    const int vertices = Frame(640, h);
    if (h >= OVERLAY_MIN_HEIGHT)
      EXPECT_GT(vertices, 0);
    else
      EXPECT_EQ(vertices, 0);
    EXPECT_EQ(Frame(0, h), 0);
  }
  EXPECT_EQ(ImGuiAssertFailures(), failures);
}

// In a release build an ImGui assert is counted and logged once per call site, and never raises
// the alert dialog (a headless run would answer it "no" and trap). See imgui_user_config.h.
TEST(OrcaUXOverlay, ReleaseBuildImGuiAssertCarriesOn)
{
#if defined(_DEBUG) || defined(DEBUGFAST)
  GTEST_SKIP() << "a debug build stops on an ImGui assert";
#else
  const std::size_t failures = ImGuiAssertFailures();
  ::testing::internal::CaptureStderr();
  for (int i = 0; i < 3; ++i)
    IM_ASSERT(i < 0 && "the test's own assert");
  const std::string said = ::testing::internal::GetCapturedStderr();
  EXPECT_EQ(ImGuiAssertFailures(), failures + 3);
  std::size_t times = 0;
  for (std::size_t at = said.find("ImGui assert failed"); at != std::string::npos;
       at = said.find("ImGui assert failed", at + 1))
  {
    ++times;
  }
  EXPECT_EQ(times, 1u) << said;
  EXPECT_NE(said.find("the test's own assert"), std::string::npos) << said;
#endif
}

TEST(OrcaEvents, GameHeldTimeIsWhatTheGameTookPastOneFrame)
{
  using Orca::Events::GameHeldMs;
  constexpr double frame = 1000 / 59.94;
  EXPECT_EQ(GameHeldMs(frame, 100, frame), 0);
  EXPECT_EQ(GameHeldMs(16.4, 100, frame), 0);
  // Jitter around the hook and a slow frame under 1.5 frames are the host's to explain.
  EXPECT_EQ(GameHeldMs(24, 100, frame), 0);
  EXPECT_NEAR(GameHeldMs(2 * frame, 100, frame), frame, 1e-9);
  EXPECT_NEAR(GameHeldMs(306.1, 320, frame), 306.1 - frame, 1e-9);
  // Never more than this machine took: a load it ran ahead of real time, and a jump in emulated
  // time outside the hook, hold only what the frame took here.
  EXPECT_NEAR(GameHeldMs(314.5, 260.9, frame), 260.9 - frame, 1e-9);
  EXPECT_NEAR(GameHeldMs(60000, 17, frame), 17 - frame, 1e-9);
  EXPECT_EQ(GameHeldMs(300, 10, frame), 0);
  EXPECT_EQ(GameHeldMs(100, 100, 0), 0);
}

TEST(OrcaUXGamePatches, ParsesTheFileAndRefusesAnythingElse)
{
  std::string error;
  const auto ok = ParseGamePatches("# a comment\r\n\n806CAD50 41820010 48000010    # code\n"
                                   "9017B640 * 000001ff\n",
                                   &error);
  ASSERT_TRUE(ok.has_value()) << error;
  ASSERT_EQ(ok->size(), 2u);
  EXPECT_EQ((*ok)[0].address, 0x806CAD50u);
  EXPECT_EQ((*ok)[0].original, std::optional<u32>(0x41820010u));
  EXPECT_EQ((*ok)[0].value, 0x48000010u);
  EXPECT_EQ((*ok)[1].address, 0x9017B640u);
  EXPECT_FALSE((*ok)[1].original.has_value());
  EXPECT_EQ((*ok)[1].value, 0x1FFu);
  EXPECT_TRUE(ParseGamePatches("\xEF\xBB\xBF" "806CAD50 41820010 48000010\n", &error).has_value());
  for (const char* good : {"817FFFFC * 0", "93FFFFFC * 0", "80000000 * 0", "90000000 * 0"})
    EXPECT_TRUE(ParseGamePatches(good, &error).has_value()) << good;
  for (const char* bad : {"806CAD50 41820010", "806CAD51 * 0", "7FFFFFFC * 0", "818000000 * 0",
                          "81800000 * 0", "8FFFFFFC * 0", "806CAD50 4182001G 48000010",
                          "806CAD50 41820010 48000010 1", "94000000 * 0",
                          "9017B640 * 1\n9017B640 * 2"})
  {
    error.clear();
    EXPECT_FALSE(ParseGamePatches(bad, &error).has_value()) << bad;
    EXPECT_FALSE(error.empty()) << bad;
  }
}

TEST(OrcaUXGamePatches, ConsecutiveCodeLinesAreOneGroupWrittenWhole)
{
  const auto p = ParseGamePatches("811A6430 1 A\n811A6434 2 2\n811A6438 3 C\n"  // a group, one guard
                                  "811A6440 4 D\n"                               // not consecutive
                                  "9017B640 * 5\n9017B644 * 6\n",               // data: alone
                                  nullptr);
  ASSERT_TRUE(p.has_value());
  ASSERT_EQ(p->size(), 6u);
  EXPECT_FALSE((*p)[0].joins_previous);
  EXPECT_TRUE((*p)[1].joins_previous);
  EXPECT_TRUE((*p)[2].joins_previous);
  EXPECT_FALSE((*p)[3].joins_previous);
  EXPECT_FALSE((*p)[4].joins_previous);
  EXPECT_FALSE((*p)[5].joins_previous);
  const std::span<const GamePatch> group(p->data(), 3);
  const auto applies = [&](std::vector<u32> now) { return GroupApplies(group, now); };
  EXPECT_TRUE(applies({1, 2, 3}));    // the module is there, unpatched
  EXPECT_FALSE(applies({0xA, 2, 0xC}));  // already patched
  EXPECT_FALSE(applies({1, 2, 9}));   // something else: one word differs
  EXPECT_FALSE(applies({1, 9, 3}));   // the guard word differs
  EXPECT_FALSE(applies({0xA, 2, 3}));  // half patched (never written so): left alone
  EXPECT_FALSE(applies({1, 2}));      // not all of it mapped
  const std::span<const GamePatch> data(p->data() + 4, 1);
  EXPECT_TRUE(GroupApplies(data, std::vector<u32>{0}));
  EXPECT_FALSE(GroupApplies(data, std::vector<u32>{5}));
  // A group of guards only never writes.
  const auto guards = ParseGamePatches("80001000 7 7\n80001004 8 8\n", nullptr);
  ASSERT_TRUE(guards.has_value());
  EXPECT_FALSE(GroupApplies(*guards, std::vector<u32>{7, 8}));
}
