// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <cstdio>
#include <cstdlib>
#include <string>

#include <gtest/gtest.h>

#include "Core/Orca/Profile.h"
#include "Core/Orca/Status.h"

namespace
{
void SetEnv(const char* name, const std::string& value)
{
#ifdef _WIN32
  _putenv_s(name, value.c_str());
#else
  if (value.empty())
    unsetenv(name);
  else
    setenv(name, value.c_str(), 1);
#endif
  Orca::InvalidateSessionEnvironmentCache();
}
}  // namespace

TEST(OrcaStatusDeathTest, OnlyTheFirstErrorIsPrintedAndItSaysPodrace)
{
  // The first failure lasts for the process, so report it in a fresh child.
  const auto child = [] {
    SetEnv("ORCA_SESSION", "1");
    std::FILE* out = std::tmpfile();
    if (!out)
      std::_Exit(2);
    Orca::Status::SetOutput(out);
    Orca::Status::Error("orca_code", "Orca needs\n/Applications/Orca.app");
    Orca::Status::Error("boot", "Later");
    std::rewind(out);
    char line[256]{}, more[256]{};
    const bool ok =
        std::fgets(line, sizeof(line), out) &&
        std::string(line) == "orca error orca_code Podrace needs /Applications/Orca.app\n" &&
        !std::fgets(more, sizeof(more), out) && Orca::Status::ExitCode() == 1;
    std::_Exit(ok ? 0 : 4);
  };
  ASSERT_EXIT(child(), ::testing::ExitedWithCode(0), "");
}
