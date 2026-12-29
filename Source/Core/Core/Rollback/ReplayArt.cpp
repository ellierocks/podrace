// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/ReplayArt.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <optional>
#include <string_view>
#include <vector>

#include <imgui.h>
#include <imgui_internal.h>

#include "Common/CommonPaths.h"
#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Common/Swap.h"
#include "DiscIO/DiscExtractor.h"
#include "DiscIO/Filesystem.h"
#include "DiscIO/Volume.h"
#include "VideoCommon/TextureDecoder.h"

namespace Rollback::ReplayArt
{
namespace
{
constexpr int FACE = 64;
constexpr int STUD = 32;

struct Chapter
{
  int first, last;
  u32 texture;
};
// Who a chapter is known by, as its place among the textures of things.csc. The PC game's are in
// Launcher/pc/replay-art.c.
constexpr std::array<Chapter, 18> CHAPTERS{{
    {0, 6, 113},      // Qui-Gon Jinn
    {7, 13, 109},     // Jar Jar Binks
    {14, 22, 108},    // Queen Amidala
    {23, 32, 122},    // Anakin as a boy
    {33, 43, 111},    // Captain Panaka
    {44, 50, 148},    // Darth Maul
    {52, 61, 124},    // Obi-Wan Kenobi
    {62, 71, 120},    // C-3PO
    {72, 75, 129},    // Mace Windu
    {76, 78, 134},    // Yoda
    {79, 83, 157},    // Count Dooku
    {86, 87, 114},    // R2-D2
    {88, 97, 150},    // Chancellor Palpatine
    {98, 99, 146},    // General Grievous
    {100, 104, 127},  // Chewbacca
    {105, 110, 130},  // Obi-Wan Kenobi, older
    {111, 115, 126},  // Darth Vader
    {119, 122, 172},  // Princess Leia
}};
constexpr u32 STUD_TEXTURE = 94;

// A square picture as it is and at half its size, for small windows.
struct Picture
{
  int size = 0;
  std::array<std::vector<u32>, 2> pixels;
  std::array<ImFontAtlasRectId, 2> places{ImFontAtlasRectId_Invalid, ImFontAtlasRectId_Invalid};
};
std::array<Picture, CHAPTERS.size() + 1> s_pictures;  // The last one is the stud.

u32 Part(u32 pixel, int part)
{
  return pixel >> (8 * part) & 0xff;
}

// Clear pixels get the colour beside them, or smoothing would darken the edges.
void SpreadColour(std::vector<u32>* pixels, int size)
{
  const std::vector<u32> from = *pixels;
  for (int y = 0; y < size; ++y)
  {
    for (int x = 0; x < size; ++x)
    {
      if (Part(from[y * size + x], 3))
        continue;
      std::array<u32, 3> sum{};
      u32 count = 0;
      for (int v = std::max(0, y - 1); v <= std::min(size - 1, y + 1); ++v)
      {
        for (int u = std::max(0, x - 1); u <= std::min(size - 1, x + 1); ++u)
        {
          const u32 beside = from[v * size + u];
          if (!Part(beside, 3))
            continue;
          ++count;
          for (int i = 0; i < 3; ++i)
            sum[i] += Part(beside, i);
        }
      }
      if (count)
        (*pixels)[y * size + x] = sum[0] / count | sum[1] / count << 8 | sum[2] / count << 16;
    }
  }
}

std::vector<u32> Halved(const std::vector<u32>& from, int size)
{
  std::vector<u32> to;
  for (int y = 0; y < size; y += 2)
  {
    for (int x = 0; x < size; x += 2)
    {
      const std::array<u32, 4> four{from[y * size + x], from[y * size + x + 1],
                                    from[(y + 1) * size + x], from[(y + 1) * size + x + 1]};
      u32 alpha = 0;
      std::array<u32, 3> sum{};
      for (const u32 pixel : four)
      {
        const u32 weight = Part(pixel, 3);
        alpha += weight;
        for (int i = 0; i < 3; ++i)
          sum[i] += Part(pixel, i) * weight;
      }
      const u32 by = std::max(alpha, 1u);
      to.push_back(sum[0] / by | sum[1] / by << 8 | sum[2] / by << 16 | alpha / 4 << 24);
    }
  }
  return to;
}

// Texture `index` of a scene file, if it is a square of this size: a TST0 section lists them, 60
// bytes each, with each one's data placed relative to its offset field.
bool Read(const std::vector<u8>& scene, size_t list, u32 index, int size, float brighter,
          Picture* picture)
{
  const size_t entry = list + 16 + 60 * size_t{index};
  if (index >= Common::swap32(&scene[list + 8]) || entry + 12 > scene.size() ||
      Common::swap16(&scene[entry]) != size || Common::swap16(&scene[entry + 2]) != size ||
      Common::swap16(&scene[entry + 4]) != static_cast<u16>(TextureFormat::CMPR))
  {
    return false;
  }
  const size_t start = entry + 8 + size_t{Common::swap32(&scene[entry + 8])};
  if (start + size * size / 2 > scene.size())
    return false;
  alignas(16) std::array<u32, FACE * FACE> decoded;
  TexDecoder_Decode(reinterpret_cast<u8*>(decoded.data()), &scene[start], size, size,
                    TextureFormat::CMPR, nullptr, TLUTFormat::IA8);
  std::vector<u32> pixels(decoded.begin(), decoded.begin() + size * size);
  for (u32& pixel : pixels)
  {
    u32 lit = pixel & 0xff000000;
    for (int i = 0; i < 3; ++i)
      lit |= std::min<u32>(255, std::lround(Part(pixel, i) * brighter)) << (8 * i);
    pixel = lit;
  }
  SpreadColour(&pixels, size);
  picture->size = size;
  picture->pixels[1] = Halved(pixels, size);
  picture->pixels[0] = std::move(pixels);
  return true;
}

void Place(Picture* picture)
{
  ImFontAtlas* atlas = ImGui::GetIO().Fonts;
  for (int i = 0; i < 2; ++i)
  {
    const int size = picture->size >> i;
    ImFontAtlasRect rect;
    picture->places[i] = size ? atlas->AddCustomRect(size, size, &rect) : ImFontAtlasRectId_Invalid;
    if (picture->places[i] == ImFontAtlasRectId_Invalid)
      continue;
    ImTextureData* texture = atlas->TexData;
    for (int y = 0; y < size; ++y)
      std::memcpy(texture->GetPixelsAt(rect.x, rect.y + y), &picture->pixels[i][y * size], size * 4);
    ImFontAtlasTextureBlockQueueUpload(atlas, texture, rect.x, rect.y, size, size);
  }
}

bool Draw(ImDrawList* draw, const Picture& picture, const ImVec2& middle, float size, float alpha)
{
  ImFontAtlas* atlas = ImGui::GetIO().Fonts;
  ImFontAtlasRect rect;
  const int smaller = size <= picture.size * 0.6f ? 1 : 0;
  if (!picture.size || !atlas->GetCustomRect(picture.places[smaller], &rect))
    return false;
  const float half = size / 2;
  draw->AddImage(atlas->TexRef, {middle.x - half, middle.y - half}, {middle.x + half, middle.y + half},
                 rect.uv0, rect.uv1,
                 IM_COL32(255, 255, 255, static_cast<int>(std::lround(255 * alpha))));
  return true;
}

std::optional<size_t> FaceOf(int level)
{
  for (size_t i = 0; i < CHAPTERS.size(); ++i)
  {
    if (level >= CHAPTERS[i].first && level <= CHAPTERS[i].last && s_pictures[i].size)
      return i;
  }
  return std::nullopt;
}
}  // namespace

void Load(const std::string& disc_path)
{
  const auto volume = disc_path.empty() ? nullptr : DiscIO::CreateVolume(disc_path);
  const DiscIO::FileSystem* files =
      volume ? volume->GetFileSystem(volume->GetGamePartition()) : nullptr;
  const auto file = files ? files->FindFileInfo("Stuff/things.csc") : nullptr;
  std::vector<u8> scene(file && file->GetSize() < 16 << 20 ? file->GetSize() : 0);
  if (!scene.empty() && DiscIO::ReadFile(*volume, volume->GetGamePartition(), file.get(),
                                         scene.data(), scene.size()) != scene.size())
  {
    scene.clear();
  }
  constexpr std::string_view LIST = "0TST";
  const size_t list = std::ranges::search(scene, LIST).begin() - scene.begin();
  bool all = list + 16 <= scene.size();
  for (size_t i = 0; all && i < CHAPTERS.size(); ++i)
    all = Read(scene, list, CHAPTERS[i].texture, FACE, 1, &s_pictures[i]);
  // The game lights the stud too.
  if (!all || !Read(scene, list, STUD_TEXTURE, STUD, 1.6f, &s_pictures.back()))
    WARN_LOG_FMT(ROLLBACK, "Replay: the game's portraits can't be read, so the controls lack them");
}

ImFont* Lettering()
{
  static constexpr const char* NAME = "Podrace Menu";
  static bool s_unusable = false;
  ImGuiIO& io = ImGui::GetIO();
  // The video backend can replace the atlas, and then the pictures are gone from it too.
  for (ImFont* font : io.Fonts->Fonts)
  {
    if (font && std::string_view(font->GetDebugName()) == NAME)
      return font;
  }
  if (!s_unusable && (io.BackendFlags & ImGuiBackendFlags_RendererHasTextures))
  {
    const std::string path = File::GetSysDirectory() + "Orca/Fonts/PodraceMenu-Regular.ttf";
    ImFont* font = nullptr;
    if (File::Exists(path))
    {
      ImFontConfig config;
      config.Flags |= ImFontFlags_NoLoadError;
      std::snprintf(config.Name, sizeof(config.Name), "%s", NAME);
      font = io.Fonts->AddFontFromFileTTF(path.c_str(), 16.0f, &config);
    }
    s_unusable = font == nullptr;
    if (font)
    {
      for (Picture& picture : s_pictures)
        Place(&picture);
      return font;
    }
  }
  return ImGui::GetFont();
}

bool HasFace(int level)
{
  return FaceOf(level).has_value();
}

void DrawFace(ImDrawList* draw, int level, const ImVec2& middle, float size, float alpha)
{
  if (const auto face = FaceOf(level))
    Draw(draw, s_pictures[*face], middle, size, alpha);
}

bool DrawStud(ImDrawList* draw, const ImVec2& middle, float size, float alpha)
{
  return Draw(draw, s_pictures.back(), middle, size, alpha);
}
}  // namespace Rollback::ReplayArt
