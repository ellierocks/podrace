// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <cstdlib>
#include <string>

#include <gtest/gtest.h>

#include "Common/FileUtil.h"
#include "Core/Core.h"
#include "Core/Orca/BootThrottle.h"
#include "Core/Orca/Profile.h"
#include "Core/Rollback/Harness.h"

namespace
{
void SetEnv(const char* name, const char* value)
{
#ifdef _WIN32
  _putenv_s(name, value);
#else
  setenv(name, value, 1);
#endif
  Orca::InvalidateSessionEnvironmentCache();
}

// Run in a fresh child: the harness caches its input file, and other suites can leave threads.
// _Exit avoids running process-wide teardown from the assertion child.
void ScriptedRun()
{
  const std::string directory = File::CreateTempDir();
  const std::string script = directory + "/input.yg";
  if (!File::WriteStringToFile(script, "0 1000 1 A SX=200\n"))
    std::_Exit(2);
  SetEnv("ORCA_SESSION", "1");
  SetEnv("YG_INPUT", script.c_str());
  if (!Rollback::Harness::Active())
    std::_Exit(3);
  const auto pad = Rollback::Harness::InputOverride(0);
  if (!pad || pad->button != PAD_BUTTON_A || pad->stickX != 200)
    std::_Exit(5);
  Core::SetIsThrottlerTempDisabled(false);
  Orca::BootThrottle::Begin();
  Orca::BootThrottle::FinishAtFirstFrame();
  const bool unthrottled = Core::GetIsThrottlerTempDisabled();
  File::DeleteDirRecursively(directory);
  std::_Exit(unthrottled ? 0 : 4);
}

class OrcaHarnessInput : public testing::Test
{
protected:
  void SetUp() override
  {
    m_style = GTEST_FLAG_GET(death_test_style);
    GTEST_FLAG_SET(death_test_style, "threadsafe");
  }
  void TearDown() override { GTEST_FLAG_SET(death_test_style, m_style); }

private:
  std::string m_style;
};
}  // namespace

TEST_F(OrcaHarnessInput, AScriptPlaysThePadsWithUnthrottledPacing)
{
  ASSERT_EXIT(ScriptedRun(), testing::ExitedWithCode(0), "");
}
