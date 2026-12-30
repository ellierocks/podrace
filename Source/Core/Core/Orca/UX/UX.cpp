// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/UX/UX.h"

#include "Core/Orca/Session/Events.h"
#include "Core/Orca/UX/Overlay.h"

namespace Orca::UX
{
void Init()
{
  InitOverlay();
  // While the game waits for the other player, re-present the last frame with "Waiting for ...".
  Orca::Events::SetStallCallback([](int stalled_ms) { RepresentDuringStall(stalled_ms); });
}

void Shutdown()
{
  Orca::Events::SetStallCallback({});
  ShutdownOverlay();
}
}  // namespace Orca::UX
