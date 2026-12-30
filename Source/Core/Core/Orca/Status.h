// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <cstddef>
#include <cstdio>
#include <string_view>

// Machine-readable status lines for the launcher, printed on stdout in a session:
//   orca state booting|ended
//   orca error <code> <sentence for the player>
//   orca shaders <compiled> <total>   while the boot compiles shaders
// Error codes: boot, low_memory, disc_missing, disc_unreadable, disc_revision, profile, settings,
// mods, gpu_lost (the graphics device was lost and the run stops: Orca/GpuLost.h). Only the first
// error is printed, since it explains the exit. Outside a session nothing is printed.
namespace Orca::Status
{
void State(std::string_view state);
void Error(std::string_view code, std::string_view sentence);
// "orca shaders <compiled> <total>", about once a second while the boot compiles shaders before the
// first frame, so the launcher can tell a slow boot from a hung one; once more when it ends. Only
// before the first frame, and only if the wait lasts a second or more.
void Shaders(std::size_t compiled, std::size_t total);
// 0 after a normal leave; 1 once an error was reported.
int ExitCode();
// The game reached its first frame. Called every frame boundary; cheap after the first.
void GameStarted();
// Called once, at the first GameStarted, on the CPU thread. Set before the boot.
void SetFirstFrameListener(void (*listener)());
// Where lines go (default stdout), for tests.
void SetOutput(std::FILE* out);
// The run was asked to stop. A game stopped before its first frame was not a boot that failed:
// Finish() then reports no boot error.
void Stopping();
bool IsStopping();
// At exit: reports a boot error if the game never reached a frame, no reason was given and nothing
// stopped it, then "ended". Returns ExitCode().
int Finish();
}  // namespace Orca::Status
