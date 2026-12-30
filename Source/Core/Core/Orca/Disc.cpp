// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Disc.h"

#include "Common/FileUtil.h"
#include "Common/IOFile.h"

namespace Orca
{
DiscCheck CheckBootFile(const std::string& path)
{
  if (path.empty() || !File::Exists(path))
    return DiscCheck{false, "disc_missing", path};
  // A folder (an extracted disc) is left to the boot's own checks.
  if (!File::IsDirectory(path) && !File::IOFile(path, "rb").IsOpen())
    return DiscCheck{false, "disc_unreadable", path};
  return DiscCheck{true, {}, {}};
}
}  // namespace Orca
