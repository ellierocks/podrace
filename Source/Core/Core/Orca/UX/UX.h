// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

// The in-game overlay's lifetime (UX/Overlay.h).
namespace Orca::UX
{
// Call once before the game boots.
void Init();
// Call at exit, before the UI and logging shut down.
void Shutdown();
}  // namespace Orca::UX
