// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <string>

#include "Common/CommonTypes.h"

struct ImDrawList;
struct ImFont;
struct ImVec2;

// What the replay controls are drawn with: the game menus' lettering, and the game's own portraits
// and stud, read from the player's disc. Reading them touches nothing of the running game's.
namespace Rollback::ReplayArt
{
// Before the controls are first drawn. Without a readable disc they go without pictures.
void Load(const std::string& disc_path);

// The rest is for the video thread, while a frame of ImGui's is open.
ImFont* Lettering();
// Whether there is a portrait for this level: the character its chapter is known by.
bool HasFace(int level);
void DrawFace(ImDrawList* draw, int level, const ImVec2& middle, float size, float alpha);
// False if there is no picture of it.
bool DrawStud(ImDrawList* draw, const ImVec2& middle, float size, float alpha);
}  // namespace Rollback::ReplayArt
