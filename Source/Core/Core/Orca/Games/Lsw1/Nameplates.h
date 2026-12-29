// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <cstddef>
#include <string>
#include <string_view>

#include "Common/CommonTypes.h"

namespace Core
{
class CPUThreadGuard;
}

namespace Orca::UX
{
class GuestMemory;
}

// The players' names in LEGO Star Wars (GameCube NTSC-U GL5E4F), for its mods: Launcher/gc/mods/nametags
// draws them over the players, and any mod can ask for them (mod_player_name, Launcher/gc/runtime).
//
// They are in the block below, written at each frame boundary once Podrace's patches have freed its
// space. Both peers write the same bytes (the names come from the room, ORCA_NAME_P1/P2), so the
// block is part of the synced game.
//
// Up to LINK_COMPAT 160 the nametags were a forced patch instead, which replays from then still get
// (Orca::OldNametags, Tools/podrace/lsw1-nametags/nametags.c). It reads this block too, and only for
// it the switch (ORCA_NAMEPLATES) means anything.
namespace Orca::UX::Lsw1
{
inline constexpr std::string_view GAME_ID = "GL5E4F";

// fn_8010CA18 (the FMV callback setter), which Podrace's patches make return at once; the rest
// of its body is free. The old nametags keep their state at 0x8010CA28.
inline constexpr u32 kFmvEntry = 0x8010CA18;
inline constexpr u32 kBlr = 0x4E800020;
inline constexpr u32 kNametagHost = 0x8010CAF0;
inline constexpr u32 kNametagMagic = 0x4E544147;  // 'NTAG'
// Bytes per name, the terminator included.
inline constexpr std::size_t kNameField = 32;
inline constexpr std::size_t kNametagHostSize = 8 + 2 * kNameField;
// The most characters a name keeps; the room servers cut names to this many too.
inline constexpr std::size_t kNameChars = 24;

using Names = std::array<std::string, 2>;

// A name as the game draws it: trimmed, Latin letters without their accents, other characters
// the game's font lacks dropped, at most kNameChars characters; "P1"/"P2" if nothing is left. The
// game's font has printable ASCII; `~` starts its colour codes, so it becomes `-`.
std::string Shown(std::string_view raw, int port);

// The block: magic, enable (for the old nametags), then each name in a 32-byte zero-padded field.
std::array<u8, kNametagHostSize> NametagHost(const Names& names, bool enabled);
// Writes the block once the patches have freed its space (fn_8010CA18 returns at once), only the
// words that differ. Returns whether the block is in place.
bool WriteNametagHost(GuestMemory& memory, const Names& names, bool enabled);
// At each frame boundary, first runs and re-runs, after the game patches: the launcher's names
// (ORCA_NAME_P1/P2) for LSW1, nothing for other games.
void WriteNametags(const Core::CPUThreadGuard& guard);
}  // namespace Orca::UX::Lsw1
