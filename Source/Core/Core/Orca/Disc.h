// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <string>

namespace Orca
{
struct DiscCheck
{
  bool ok = false;
  // For a refusal: the status code (Orca::Status) and a sentence for the player.
  std::string code;
  std::string sentence;
};

// Checks the boot file (-e) before anything else: "disc_missing" if nothing is at the path,
// "disc_unreadable" if it won't open; the sentence is the path. Dolphin's own check raises a panic
// alert, which would stop a run the launcher started until someone found it.
DiscCheck CheckBootFile(const std::string& path);
}  // namespace Orca
