// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <string>
#include <string_view>
#include <vector>

#include <imgui.h>

// The overlay's drawing primitives: outlined text, a plate and a notice card. Drawn with the host's
// ImGui over the presented picture, so they are display only and never touch emulation. Sizes are
// pixels; `unit` is 1% of the picture's height (OverlayUnit). Call from the video thread inside the
// ImGui frame.
namespace Orca::UX::Kit
{
enum class Align
{
  Left,
  Centre,
  Right,
};

struct TextLook
{
  float px = 20;  // line height in pixels
  ImU32 top = IM_COL32_WHITE;
  ImU32 bottom = IM_COL32_WHITE;
  float outline = 0;  // pixels; 0 = none
  ImU32 outline_colour = IM_COL32(12, 14, 24, 255);
  ImVec2 shadow{0, 0};  // offset in pixels; (0, 0) = none
  ImU32 shadow_colour = IM_COL32(0, 0, 0, 150);
};

// Body text: white, outlined, small shadow.
TextLook LabelLook(float unit, float size = 3.0f);
// Title text: cream to gold, outlined and shadowed.
TextLook TitleLook(float unit, float size = 5.0f);

ImVec2 Measure(const TextLook& look, std::string_view text);
// Draws `text` with its top-left at `pos` (moved for `align`); returns its size.
ImVec2 Text(ImDrawList* dl, ImVec2 pos, const TextLook& look, std::string_view text,
            float alpha = 1, Align align = Align::Left);

struct Box
{
  ImVec2 min, max;
};

// A raised panel over [min, max].
void Plate(ImDrawList* dl, ImVec2 min, ImVec2 max, float unit, float alpha = 1);
// One line of title text. Returns its box.
Box Title(ImDrawList* dl, ImVec2 pos, float unit, std::string_view text, float size = 5.0f,
          Align align = Align::Left, float alpha = 1);
// One line of body text. Returns its box.
Box Label(ImDrawList* dl, ImVec2 pos, float unit, std::string_view text, float size = 3.0f,
          Align align = Align::Left, ImU32 colour = IM_COL32_WHITE, float alpha = 1);

// Loads the notice cards' font (Roboto, Data/Sys/Orca/Fonts, Apache 2.0) so the file is read in the
// menus, not mid-run. Cheap after the first call.
void WarmCard();
// A notice on a card at `pos`, at most `width` wide. Returns the card.
Box NoticeCard(ImDrawList* dl, ImVec2 pos, float unit, std::string_view text, float width,
               float alpha = 1);
}  // namespace Orca::UX::Kit
