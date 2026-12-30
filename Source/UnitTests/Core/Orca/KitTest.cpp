// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <cstddef>

#include <gtest/gtest.h>
#include <imgui.h>

#include "Core/Orca/UX/Kit.h"

namespace Kit = Orca::UX::Kit;

TEST(OrcaKitDraw, EveryPrimitiveDrawsAtAnySize)
{
  ImGuiContext* context = ImGui::CreateContext();
  ImGuiIO& io = ImGui::GetIO();
  io.BackendFlags |= ImGuiBackendFlags_RendererHasTextures | ImGuiBackendFlags_RendererHasVtxOffset;
  io.Fonts->AddFontDefault();
  const std::size_t failures = ImGuiAssertFailures();
  for (const float h : {100.0f, 720.0f, 2160.0f})
  {
    io.DisplaySize = ImVec2(h * 16 / 9, h);
    io.DeltaTime = 1.0f / 60;
    ImGui::NewFrame();
    ImDrawList* dl = ImGui::GetForegroundDrawList();
    const float u = h / 100;
    int drawn = dl->VtxBuffer.Size;
    const auto drew = [&] {
      const bool more = dl->VtxBuffer.Size > drawn;
      drawn = dl->VtxBuffer.Size;
      return more;
    };
    const Kit::TextLook look = Kit::LabelLook(u);
    const ImVec2 size = Kit::Measure(look, "ada and bo");
    EXPECT_GT(size.x, 0);
    EXPECT_GT(size.y, 0);
    EXPECT_FLOAT_EQ(Kit::Text(dl, ImVec2(10, 10), look, "ada and bo", 1, Kit::Align::Centre).x, size.x);
    EXPECT_TRUE(drew());
    Kit::Plate(dl, ImVec2(10, 10), ImVec2(40 * u, 20 * u), u);
    EXPECT_TRUE(drew());
    Kit::Title(dl, ImVec2(10, 10), u, "Waiting");
    EXPECT_TRUE(drew());
    Kit::Label(dl, ImVec2(10, 10), u, "for your friend");
    EXPECT_TRUE(drew());
    const Kit::Box card =
        Kit::NoticeCard(dl, ImVec2(10, 10), u, "A notice long enough to need a second line", 30 * u);
    EXPECT_TRUE(drew());
    EXPECT_LE(card.max.x - card.min.x, 30 * u + 1);
    EXPECT_GT(card.max.y, card.min.y);
    // A fade to nothing draws nothing.
    Kit::Text(dl, ImVec2(10, 10), look, "gone", 0);
    EXPECT_FALSE(drew());
    ImGui::Render();
  }
  EXPECT_EQ(ImGuiAssertFailures(), failures);
  ImGui::DestroyContext(context);
}
