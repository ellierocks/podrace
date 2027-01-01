// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

// `--sticks`: tells the launcher's Controls page where each control stick is, read the way the game
// would but before any calibration or dead zone. It ends when stdin does, or is written to.
//
//   gamepads<TAB>SDL/0/name<TAB>SDL/1/name   whenever they change
//   port 1 -32768 0      port 1's or 2's own mapping (GCPadNew.ini), each time it moves
//   adapter 1 2560 -256  the GameCube adapter's port 1 or 2
//   gone 1               nothing is in that adapter port anymore
//   ready                the adapter has been looked for
int ReportSticks();
