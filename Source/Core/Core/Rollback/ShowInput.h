// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

// Tells the launcher's input window what each player holds: PODRACE_INPUT_PORT is where it listens on
// this computer. The PC game sends the same (Launcher/pc/show-input.c).
//
// A datagram is "PIN1", then for each of the two players a byte of buttons (1 jump, 2 attack,
// 4 special, 8 tag, 16 Start, 32 L, 64 R) and the stick's two bytes, 0 to 255 with 128 in the middle,
// right and down positive.
namespace Rollback::ShowInput
{
// At each frame boundary that isn't run again, on the CPU thread, with the pads of the coming frame.
void OnBoundary();
}  // namespace Rollback::ShowInput
