// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

namespace Core
{
class CPUThreadGuard;
}

namespace Orca::UX
{
class GuestMemory;
}

// Detects confirmed chapter crawl loading in LEGO Star Wars: The Video Game (GameCube NTSC-U,
// GL5E4F).
//
// During a chapter's opening crawl (fn_800CA4AC), the main thread calls the frame swap
// (NuRndrFootPrints -> FrameHook 0x80025C0C) every frame while the background load worker
// (fn_8009D41C running fn_800CA388) loads the chapter's characters. Because the frame hook fires
// every frame, the 100 ms no-boundary throttle bypass never triggers, even though fn_800CA4AC
// ignores Start input and withholds the "Please press START to begin" prompt until fn_800CA388
// stores 1 to lbl_804093E4.
//
// Nothing here writes guest memory: reads only, so it cannot alter emulation or determinism.
namespace Orca::Lsw1
{
// Mode gate for the host-only chapter-load pacing bypass: active only during a confirmed live
// solo Fast loads run, never during normal runs, co-op/link, online matches, replay playback or
// resimulation.
constexpr bool AllowSoloChapterFastLoad(bool solo_run, bool link_match, bool link_replay,
                                        bool online, bool resimulating, bool fast_disc_speed)
{
  return solo_run && !link_match && !link_replay && !online && !resimulating && fast_disc_speed;
}

// Returns true only while GL5E4F is inside fn_800CA4AC's chapter crawl loop waiting on an active
// background load worker before Start input is accepted (lbl_804093E4 == 0).
bool InChapterLoad(const Orca::UX::GuestMemory& memory);

// Convenience wrapper for the CPU thread at a frame boundary (checks that GL5E4F is active).
bool InChapterLoad(const Core::CPUThreadGuard& guard);
}  // namespace Orca::Lsw1
