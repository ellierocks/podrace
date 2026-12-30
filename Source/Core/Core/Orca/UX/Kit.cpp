// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/UX/Kit.h"

#include <algorithm>
#include <cfloat>
#include <cmath>
#include <cstdio>
#include <numbers>

#include "Common/CommonTypes.h"
#include "Common/FileUtil.h"

namespace Orca::UX::Kit
{
namespace
{
ImU32 Rgb(int r, int g, int b, float a = 1)
{
  return IM_COL32(r, g, b, static_cast<int>(std::lround(std::clamp(a, 0.0f, 1.0f) * 255)));
}

// `c` with its alpha scaled by `alpha`.
ImU32 Fade(ImU32 c, float alpha)
{
  const float a = static_cast<float>((c >> IM_COL32_A_SHIFT) & 0xFF) * std::clamp(alpha, 0.0f, 1.0f);
  return (c & ~IM_COL32_A_MASK) | (static_cast<ImU32>(std::lround(a)) << IM_COL32_A_SHIFT);
}

ImU32 Mix(ImU32 a, ImU32 b, float t)
{
  t = std::clamp(t, 0.0f, 1.0f);
  ImU32 out = 0;
  for (int shift = 0; shift < 32; shift += 8)
  {
    const float x = static_cast<float>((a >> shift) & 0xFF);
    const float y = static_cast<float>((b >> shift) & 0xFF);
    out |= static_cast<ImU32>(std::lround(x + (y - x) * t)) << shift;
  }
  return out;
}

// Applies a vertical gradient to vertices from `first` on, keeping each vertex's alpha as a factor
// so ImGui's anti-aliased edges still fade out.
void Recolour(ImDrawList* dl, int first, float y0, float y1, ImU32 top, ImU32 bottom)
{
  const float span = std::max(1e-3f, y1 - y0);
  for (int i = first; i < dl->VtxBuffer.Size; ++i)
  {
    ImDrawVert& v = dl->VtxBuffer[i];
    const float own = static_cast<float>((v.col >> IM_COL32_A_SHIFT) & 0xFF) / 255.0f;
    v.col = Fade(Mix(top, bottom, (v.pos.y - y0) / span), own);
  }
}

// Outline offsets: 8 directions, or 12 when thicker than 2 pixels.
template <typename F>
void AroundOutline(float outline, F&& f)
{
  const int n = outline > 2.0f ? 12 : 8;
  for (int k = 0; k < n; ++k)
  {
    const float a = 2 * std::numbers::pi_v<float> * static_cast<float>(k) / static_cast<float>(n);
    f(ImVec2(std::cos(a) * outline, std::sin(a) * outline));
  }
}

ImVec2 Add(ImVec2 a, ImVec2 b)
{
  return ImVec2(a.x + b.x, a.y + b.y);
}

void FillRounded(ImDrawList* dl, ImVec2 min, ImVec2 max, float radius, ImU32 top, ImU32 bottom,
                 ImDrawFlags flags = ImDrawFlags_None)
{
  if (max.x <= min.x || max.y <= min.y)
    return;
  const int first = dl->VtxBuffer.Size;
  dl->AddRectFilled(min, max, IM_COL32_WHITE, std::max(0.0f, radius), flags);
  Recolour(dl, first, min.y, max.y, top, bottom);
}

float Snap(float v)
{
  return std::floor(v + 0.5f);
}

// How a plate is painted: a rim lit from above, a dark inner line, a gradient body and a gloss over
// the top half.
struct Paint
{
  ImU32 top, bottom;          // body gradient
  ImU32 rim_top, rim_bottom;  // rim gradient
  ImU32 line;                 // between rim and body
  float gloss;                // gloss alpha at the top
};

// A game-style button: soft shadow, lit rim, dark inner line, gradient body, top gloss.
void Slab(ImDrawList* dl, ImVec2 min, ImVec2 max, float radius, float unit, const Paint& p,
          float alpha)
{
  const float h = max.y - min.y;
  const float rim = std::clamp(h * 0.11f, 1.0f, 0.55f * unit);
  const float line = std::clamp(h * 0.05f, 1.0f, 0.3f * unit);
  dl->AddRectFilled(ImVec2(min.x + 0.1f * unit, min.y + 0.35f * unit),
                    ImVec2(max.x + 0.35f * unit, max.y + 0.55f * unit), Rgb(0, 0, 0, 0.34f * alpha),
                    radius + 0.2f * unit);
  FillRounded(dl, min, max, radius, Fade(p.rim_top, alpha), Fade(p.rim_bottom, alpha));
  const ImVec2 lmin(min.x + rim, min.y + rim), lmax(max.x - rim, max.y - rim);
  FillRounded(dl, lmin, lmax, std::max(0.0f, radius - rim), Fade(p.line, alpha),
              Fade(p.line, alpha));
  const ImVec2 bmin(lmin.x + line, lmin.y + line), bmax(lmax.x - line, lmax.y - line);
  const float r = std::max(0.0f, radius - rim - line);
  FillRounded(dl, bmin, bmax, r, Fade(p.top, alpha), Fade(p.bottom, alpha));
  if (p.gloss > 0)
  {
    FillRounded(dl, bmin, ImVec2(bmax.x, bmin.y + (bmax.y - bmin.y) * 0.5f), r,
                Rgb(255, 255, 255, p.gloss * alpha), Rgb(255, 255, 255, 0.13f * p.gloss * alpha),
                ImDrawFlags_RoundCornersTop);
  }
}

constexpr const char* FONT_NAME = "Podrace Roboto";

// Roboto, added to ImGui's atlas on first use, or ImGui's default font if it can't load. The video
// backend can replace the atlas, so the font is looked up by name each time and re-added if gone.
// A missing or broken file is tried once. Video thread only.
ImFont* CardFont()
{
  static bool s_unusable = false;
  ImGuiIO& io = ImGui::GetIO();
  ImFontAtlas* atlas = io.Fonts;
  for (ImFont* font : atlas->Fonts)
  {
    if (font && std::string_view(font->GetDebugName()) == FONT_NAME)
      return font;
  }
  if (!s_unusable && (io.BackendFlags & ImGuiBackendFlags_RendererHasTextures))
  {
    const std::string path = File::GetSysDirectory() + "Orca/Fonts/Roboto-Medium.ttf";
    ImFont* font = nullptr;
    if (File::Exists(path))
    {
      ImFontConfig config;
      config.Flags |= ImFontFlags_NoLoadError;
      std::snprintf(config.Name, sizeof(config.Name), "%s", FONT_NAME);
      font = atlas->AddFontFromFileTTF(path.c_str(), 16.0f, &config);
    }
    s_unusable = font == nullptr;
    if (font)
      return font;
  }
  return ImGui::GetFont();
}

ImVec2 MeasureCard(std::string_view text, float px)
{
  return CardFont()->CalcTextSizeA(std::max(1.0f, px), FLT_MAX, 0, text.data(),
                                   text.data() + text.size());
}

std::vector<std::string> WrapCard(std::string_view text, float px, float width)
{
  // ImGui's word wrap, which also breaks words wider than the line, so every line fits.
  std::vector<std::string> lines;
  const char* at = text.data();
  const char* const end = text.data() + text.size();
  ImFont* font = CardFont();
  const float size = std::max(1.0f, px);
  while (at < end)
  {
    while (at < end && *at == ' ')
      ++at;
    if (at == end)
      break;
    const char* stop = font->CalcWordWrapPosition(size, at, end, std::max(1.0f, width));
    if (stop <= at)
      stop = at + 1;  // always move on
    std::string_view line(at, static_cast<std::size_t>(stop - at));
    while (!line.empty() && line.back() == ' ')
      line.remove_suffix(1);
    if (!line.empty())
      lines.emplace_back(line);
    at = stop;
  }
  return lines;
}

}  // namespace

TextLook LabelLook(float unit, float size)
{
  TextLook look;
  look.px = std::max(1.0f, size * unit);
  look.outline = std::max(1.0f, look.px * 0.08f);
  look.outline_colour = Rgb(10, 10, 16);
  look.shadow = ImVec2(0, std::max(1.0f, look.px * 0.06f));
  look.shadow_colour = IM_COL32(0, 0, 0, 110);
  return look;
}

TextLook TitleLook(float unit, float size)
{
  TextLook look;
  look.px = std::max(1.0f, size * unit);
  // Cream to gold.
  look.top = Rgb(255, 250, 226);
  look.bottom = Rgb(238, 186, 72);
  look.outline_colour = Rgb(22, 8, 8);
  look.outline = std::max(1.0f, look.px * 0.085f);
  look.shadow = ImVec2(look.px * 0.03f, look.px * 0.07f);
  look.shadow_colour = IM_COL32(0, 0, 0, 120);
  return look;
}

ImVec2 Measure(const TextLook& look, std::string_view text)
{
  const ImVec2 s = ImGui::GetFont()->CalcTextSizeA(std::max(1.0f, look.px), FLT_MAX, 0, text.data(),
                                                   text.data() + text.size());
  return ImVec2(s.x + 2 * look.outline, s.y);
}

ImVec2 Text(ImDrawList* dl, ImVec2 pos, const TextLook& look, std::string_view text, float alpha,
            Align align)
{
  const ImVec2 size = Measure(look, text);
  if (text.empty() || alpha <= 0)
    return size;
  if (align == Align::Centre)
    pos.x -= size.x / 2;
  else if (align == Align::Right)
    pos.x -= size.x;
  pos = ImVec2(Snap(pos.x + look.outline), Snap(pos.y));
  // Overlapping passes stack, so each of n outline or shadow passes uses the alpha whose n-fold
  // stack equals the requested one.
  const int passes = look.outline > 2.0f ? 12 : 8;
  const auto per_pass = [passes](float a) {
    a = std::clamp(a, 0.0f, 1.0f);
    return a >= 1.0f ? 1.0f : 1.0f - std::pow(1.0f - a, 1.0f / static_cast<float>(passes));
  };
  const float shadow_a = static_cast<float>((look.shadow_colour >> IM_COL32_A_SHIFT) & 0xFF) / 255;
  const float outline_a = static_cast<float>((look.outline_colour >> IM_COL32_A_SHIFT) & 0xFF) / 255;
  const ImU32 shadow = Fade(look.shadow_colour, look.outline > 0 ?
                                                    per_pass(shadow_a * alpha) / std::max(1e-3f, shadow_a) :
                                                    alpha);
  const ImU32 outline = Fade(look.outline_colour, per_pass(outline_a * alpha) / std::max(1e-3f, outline_a));
  const ImU32 top = Fade(look.top, alpha), bottom = Fade(look.bottom, alpha);
  const bool has_shadow = (look.shadow.x != 0 || look.shadow.y != 0) && shadow_a > 0;
  ImFont* font = ImGui::GetFont();
  const float px = std::max(1.0f, look.px);
  const char* b = text.data();
  const char* e = text.data() + text.size();
  if (has_shadow && look.outline > 0)
  {
    const ImVec2 at = Add(pos, look.shadow);
    AroundOutline(look.outline,
                  [&](ImVec2 d) { dl->AddText(font, px, Add(at, d), shadow, b, e); });
  }
  else if (has_shadow)
  {
    dl->AddText(font, px, Add(pos, look.shadow), shadow, b, e);
  }
  if (look.outline > 0)
  {
    AroundOutline(look.outline,
                  [&](ImVec2 d) { dl->AddText(font, px, Add(pos, d), outline, b, e); });
  }
  const int first = dl->VtxBuffer.Size;
  dl->AddText(font, px, pos, IM_COL32_WHITE, b, e);
  Recolour(dl, first, pos.y, pos.y + size.y, top, bottom);
  return size;
}

void Plate(ImDrawList* dl, ImVec2 min, ImVec2 max, float unit, float alpha)
{
  if (!(max.x > min.x && max.y > min.y) || alpha <= 0)
    return;
  const Paint paint{Rgb(182, 104, 110, 0.96f), Rgb(120, 56, 62, 0.96f), Rgb(252, 250, 250),
                    Rgb(194, 188, 188), Rgb(18, 8, 8), 0.3f};
  const float radius = std::clamp(std::min(max.y - min.y, max.x - min.x) * 0.3f, 0.5f * unit,
                                  2.2f * unit);
  Slab(dl, min, max, radius, unit, paint, alpha);
}

Box Title(ImDrawList* dl, ImVec2 pos, float unit, std::string_view text, float size, Align align,
          float alpha)
{
  const TextLook look = TitleLook(unit, size);
  const ImVec2 s = Text(dl, pos, look, text, alpha, align);
  const float x = align == Align::Centre ? pos.x - s.x / 2 : align == Align::Right ? pos.x - s.x : pos.x;
  return {ImVec2(x, pos.y), ImVec2(x + s.x, pos.y + s.y)};
}

Box Label(ImDrawList* dl, ImVec2 pos, float unit, std::string_view text, float size, Align align,
          ImU32 colour, float alpha)
{
  TextLook look = LabelLook(unit, size);
  look.top = colour;
  look.bottom = Mix(colour, Rgb(0, 0, 0, static_cast<float>((colour >> 24) & 0xFF) / 255), 0.12f);
  const ImVec2 s = Text(dl, pos, look, text, alpha, align);
  const float x = align == Align::Centre ? pos.x - s.x / 2 : align == Align::Right ? pos.x - s.x : pos.x;
  return {ImVec2(x, pos.y), ImVec2(x + s.x, pos.y + s.y)};
}

void WarmCard()
{
  CardFont();
}

Box NoticeCard(ImDrawList* dl, ImVec2 pos, float unit, std::string_view text, float width,
               float alpha)
{
  const float pad = 1.4f * unit, px = 1.95f * unit;
  const std::vector<std::string> lines =
      WrapCard(text, px, std::max(10.0f * unit, width - 2 * pad));
  float text_w = 0;
  for (const std::string& l : lines)
    text_w = std::max(text_w, MeasureCard(l, px).x);
  const float line_h = px * 1.28f;
  const float h =
      line_h * static_cast<float>(std::max<std::size_t>(lines.size(), 1)) + 2 * pad;
  const Box box{pos, ImVec2(pos.x + std::min(width, text_w + 2 * pad), pos.y + h)};
  if (alpha <= 0)
    return box;
  // Soft shadow, slate fill, hairline edge.
  const float r = 1.9f * unit;
  dl->AddRectFilled(ImVec2(box.min.x, box.min.y + 0.6f * unit),
                    ImVec2(box.max.x, box.max.y + 1.0f * unit), Rgb(0, 0, 0, 0.3f * alpha), r);
  dl->AddRectFilled(box.min, box.max, Rgb(15, 23, 42, 0.93f * alpha), r);
  dl->AddRect(box.min, box.max, Rgb(148, 163, 184, 0.28f * alpha), r, 0,
              std::max(1.0f, 0.14f * unit));
  float y = pos.y + pad + 0.1f * unit;
  for (const std::string& l : lines)
  {
    dl->AddText(CardFont(), std::max(1.0f, px), ImVec2(Snap(pos.x + pad), Snap(y)),
                Rgb(203, 213, 225, alpha), l.data(), l.data() + l.size());
    y += line_h;
  }
  return box;
}
}  // namespace Orca::UX::Kit
