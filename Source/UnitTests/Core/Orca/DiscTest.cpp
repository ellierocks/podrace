// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <memory>
#include <string>

#ifndef _WIN32
#include <sys/stat.h>
#include <unistd.h>
#endif

#include <gtest/gtest.h>

#include "Common/FileUtil.h"
#include "Core/Orca/Disc.h"
#include "InputCommon/ControllerInterface/CoreDevice.h"

namespace
{
class FakeDevice final : public ciface::Core::Device
{
public:
  FakeDevice(std::string source, std::string name, int id)
      : m_source(std::move(source)), m_name(std::move(name))
  {
    SetId(id);
  }
  std::string GetName() const override { return m_name; }
  std::string GetSource() const override { return m_source; }

private:
  std::string m_source, m_name;
};
}  // namespace

// The -e file is checked before the boot reads it: a path with nothing there, or a file that won't
// open, is named on one line instead of a panic alert that waits forever.
TEST(OrcaDisc, BootFileThatIsGoneIsNamed)
{
  const Orca::DiscCheck gone = Orca::CheckBootFile("/nonexistent/brawl.iso");
  EXPECT_FALSE(gone.ok);
  EXPECT_EQ(gone.code, "disc_missing");
  EXPECT_EQ(gone.sentence, "/nonexistent/brawl.iso");
  EXPECT_EQ(Orca::CheckBootFile("").code, "disc_missing");
}

TEST(OrcaDisc, BootFileThatOpensPasses)
{
  const std::string dir = File::CreateTempDir();
  const std::string path = dir + "/brawl.iso";
  ASSERT_TRUE(File::WriteStringToFile(path, "x"));
  EXPECT_TRUE(Orca::CheckBootFile(path).ok);
  // A folder is the boot's own business (an extracted disc), not a missing file.
  EXPECT_TRUE(Orca::CheckBootFile(dir).ok);
  File::DeleteDirRecursively(dir);
}

#ifndef _WIN32
TEST(OrcaDisc, BootFileThatWontOpenIsNamed)
{
  if (geteuid() == 0)
    GTEST_SKIP() << "root reads any file";
  const std::string dir = File::CreateTempDir();
  const std::string path = dir + "/brawl.iso";
  ASSERT_TRUE(File::WriteStringToFile(path, "x"));
  ASSERT_EQ(chmod(path.c_str(), 0), 0);
  const Orca::DiscCheck locked = Orca::CheckBootFile(path);
  EXPECT_FALSE(locked.ok);
  EXPECT_EQ(locked.code, "disc_unreadable");
  EXPECT_EQ(locked.sentence, path);
  chmod(path.c_str(), 0600);
  File::DeleteDirRecursively(dir);
}

#endif

// The default pad mapping names "SDL/0/*": any model's first gamepad, never another source or id.
TEST(OrcaInput, AnyNameMatchesSourceAndId)
{
  ciface::Core::DeviceQualifier any;
  any.FromString("SDL/0/*");
  EXPECT_TRUE(any == static_cast<const ciface::Core::Device*>(
                         std::make_unique<FakeDevice>("SDL", "Xbox Wireless Controller", 0).get()));
  EXPECT_TRUE(any == static_cast<const ciface::Core::Device*>(
                         std::make_unique<FakeDevice>("SDL", "DualSense", 0).get()));
  EXPECT_FALSE(any == static_cast<const ciface::Core::Device*>(
                          std::make_unique<FakeDevice>("SDL", "DualSense", 1).get()));
  EXPECT_FALSE(any == static_cast<const ciface::Core::Device*>(
                          std::make_unique<FakeDevice>("Quartz", "Keyboard & Mouse", 0).get()));

  ciface::Core::DeviceQualifier exact;
  exact.FromString("SDL/0/DualSense");
  const auto xbox = std::make_unique<FakeDevice>("SDL", "Xbox Wireless Controller", 0);
  EXPECT_FALSE(exact == static_cast<const ciface::Core::Device*>(xbox.get()));
}
