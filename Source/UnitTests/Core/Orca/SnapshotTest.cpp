// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include <gtest/gtest.h>

#include "AudioCommon/NullSoundStream.h"
#include "Common/Config/Config.h"
#include "Common/FileUtil.h"
#include "Common/IOFile.h"
#include "Common/ScopeGuard.h"
#include "Core/Config/MainSettings.h"
#include "Core/ConfigManager.h"
#include "Core/Core.h"
#include "Core/HW/DSP.h"
#include "Core/HW/HW.h"
#include "Core/HW/Memmap.h"
#include "Core/MemTools.h"
#include "Core/Orca/Profile.h"
#include "Core/Orca/Status.h"
#include "Core/PowerPC/PowerPC.h"
#include "Core/Rollback/Rollback.h"
#include "Core/System.h"
#include "UICommon/UICommon.h"
#include "VideoBackends/Null/VideoBackend.h"
#include "VideoCommon/BPMemory.h"
#include "VideoCommon/BPStructs.h"
#include "VideoCommon/TextureDecoder.h"
#include "VideoCommon/VideoConfig.h"

namespace
{
void SetSession(const std::string& value)
{
#ifdef _WIN32
  _putenv_s("ORCA_SESSION", value.c_str());
#else
  if (value.empty())
    unsetenv("ORCA_SESSION");
  else
    setenv("ORCA_SESSION", value.c_str(), 1);
#endif
  Orca::InvalidateSessionEnvironmentCache();
}

// Real GC device state with null graphics and a temporary user root. No disc, IOS, audio device,
// or controller backend is needed to exercise the snapshot paths.
class OrcaSnapshot : public testing::Test
{
protected:
  void SetUp() override
  {
    m_dir = File::CreateTempDir();
    ASSERT_FALSE(m_dir.empty());
    m_session = Orca::GetEnv("ORCA_SESSION");
    SetSession("0");
    UICommon::SetUserDirectory(m_dir);
    Config::Init();
    SConfig::Init();
    Orca::Profile profile;
    profile.game_id = "GALE01";
    Config::AddLayer(Orca::GenerateConfigLoader(profile));
    Config::Set(Config::LayerType::Netplay, Config::MAIN_CPU_CORE, PowerPC::CPUCore::Interpreter);
    Core::DeclareAsCPUThread();
    m_cpu_thread = true;
    m_system.Initialize();
    m_wii = m_system.IsWii();
    m_system.SetIsWii(false);
    ASSERT_EQ(m_system.GetIOS(), nullptr);
    m_system.SetSoundStream(std::make_unique<NullSound>());
    HW::Init(m_system, Orca::SessionSram());
    m_hw = true;
    g_video_backend = &m_backend;
    m_backend.InitBackendInfo({});
    g_Config.Refresh();
    ASSERT_TRUE(m_backend.Initialize({}));
    m_video = true;
    m_out = std::tmpfile();
    ASSERT_NE(m_out, nullptr);
    Orca::Status::SetOutput(m_out);
  }

  void TearDown() override
  {
    Core::NotifyStateChanged(Core::State::Uninitialized);
    Orca::Status::SetOutput(nullptr);
    Orca::SetActiveProfile(std::nullopt);
    if (m_out)
      std::fclose(m_out);
    if (m_video)
      m_backend.Shutdown();
    g_video_backend = nullptr;
    if (m_hw)
      HW::Shutdown(m_system);
    m_system.SetSoundStream(nullptr);
    m_system.SetIsWii(m_wii);
    if (m_cpu_thread)
      Core::UndeclareAsCPUThread();
    SConfig::Shutdown();
    Config::Shutdown();
    SetSession(m_session);
    File::DeleteDirRecursively(m_dir);
  }

  Core::System& m_system = Core::System::GetInstance();
  Null::VideoBackend m_backend;
  std::string m_dir, m_session;
  std::FILE* m_out = nullptr;
  bool m_wii = false, m_hw = false, m_video = false, m_cpu_thread = false;
};
}  // namespace

TEST_F(OrcaSnapshot, GameCubeCaptureAndRestoreWithoutIos)
{
  auto& memory = m_system.GetMemory();
  auto& cpu = m_system.GetPPCState();
  ASSERT_NE(memory.GetRAM(), nullptr);
  ASSERT_EQ(memory.GetEXRAM(), nullptr);
  memory.GetRAM()[123] = 42;
  memory.GetL1Cache()[456] = 17;
  cpu.gpr[3] = 0x12345678;
  Rollback::MachineImage origin;
  ASSERT_TRUE(Rollback::SnapshotRing::Capture(m_system, &origin));
  ASSERT_FALSE(origin.state.empty());
  EXPECT_TRUE(origin.mem2.empty());
  Rollback::SnapshotRing ring(3);
  ring.Save(m_system, 100);
  memory.GetRAM()[123] = 9;
  memory.GetL1Cache()[456] = 8;
  cpu.gpr[3] = 7;
  ASSERT_TRUE(ring.Load(m_system, 100));
  EXPECT_EQ(memory.GetRAM()[123], 42);
  EXPECT_EQ(memory.GetL1Cache()[456], 17);
  EXPECT_EQ(cpu.gpr[3], 0x12345678u);

  memory.GetRAM()[123] = 0;
  cpu.gpr[3] = 0;
  ASSERT_TRUE(ring.RestoreImage(m_system, origin));
  EXPECT_EQ(memory.GetRAM()[123], 42);
  EXPECT_EQ(cpu.gpr[3], 0x12345678u);
  EXPECT_FALSE(ring.Has(100));
  EXPECT_EQ(m_system.GetIOS(), nullptr);
  ring.Reset(m_system);
}

TEST_F(OrcaSnapshot, GameCubeRingSnapshotsStaySlimAndRestoreAramAndFakeVMem)
{
  EMM::InstallExceptionHandler();
  Common::ScopeGuard uninstall_handler([] { EMM::UninstallExceptionHandler(); });
  SetSession("1");
  auto& memory = m_system.GetMemory();
  auto& dsp = m_system.GetDSP();
  ASSERT_NE(memory.GetRAM(), nullptr);
  ASSERT_NE(memory.GetFakeVMEM(), nullptr);
  ASSERT_TRUE(dsp.CanSnapshotARAM());

  dsp.WriteARAM(0x11, 0x0010);
  dsp.WriteARAM(0x22, 0x5000);
  memory.GetFakeVMEM()[0x2000] = 0x33;

  Rollback::SnapshotRing ring(4);
  ring.Save(m_system, 10);
  // FakeVMEM, ARAM, the empty FIFO and texture decoder TMEM stay out of the ring state buffer.
  EXPECT_LT(ring.LastState().size(), 256u * 1024u);

  dsp.WriteARAM(0xAA, 0x0010);
  dsp.WriteARAM(0xBB, 0x5000);
  memory.GetFakeVMEM()[0x2000] = 0xCC;
  ring.Save(m_system, 11);

  ASSERT_TRUE(ring.Load(m_system, 10));
  EXPECT_EQ(dsp.ReadARAM(0x0010), 0x11);
  EXPECT_EQ(dsp.ReadARAM(0x5000), 0x22);
  EXPECT_EQ(memory.GetFakeVMEM()[0x2000], 0x33);

  // Subsequent writes after a rewind are still tracked cleanly.
  dsp.WriteARAM(0xDD, 0x0010);
  ASSERT_TRUE(ring.Load(m_system, 10));
  EXPECT_EQ(dsp.ReadARAM(0x0010), 0x11);
  ring.Reset(m_system);
}

TEST_F(OrcaSnapshot, RingSnapshotsRestoreTmemAcrossDroppedFramesAndRewinds)
{
  constexpr u32 TLUT_DEST = 7 * 512;
  constexpr u32 PRELOAD_EVEN = 0x8000;
  constexpr u32 PRELOAD_ODD = 0xC000;
  constexpr u32 SOURCE = 0x1000;
  constexpr u32 TLUT_LINES = 17;

  auto* const source = m_system.GetMemory().GetRAM() + SOURCE;
  const auto load_tlut = [&](u8 value) {
    std::fill_n(source, TLUT_LINES * TMEM_LINE_SIZE, value);
    BPU_LoadTlutInfo tlut{};
    tlut.tmem_addr = TLUT_DEST / 512;
    tlut.tmem_line_count = TLUT_LINES;
    LoadBPReg(BPMEM_LOADTLUT0, SOURCE / 32, 0);
    LoadBPReg(BPMEM_LOADTLUT1, tlut.hex, 0);
  };
  const auto preload = [&](u8 even, u8 odd) {
    std::fill_n(source, TMEM_LINE_SIZE, even);
    std::fill_n(source + TMEM_LINE_SIZE, TMEM_LINE_SIZE, odd);
    BPU_PreloadTileInfo tile{};
    tile.count = 1;
    tile.type = 3;
    LoadBPReg(BPMEM_PRELOAD_ADDR, SOURCE / 32, 0);
    LoadBPReg(BPMEM_PRELOAD_TMEMEVEN, PRELOAD_EVEN / TMEM_LINE_SIZE, 0);
    LoadBPReg(BPMEM_PRELOAD_TMEMODD, PRELOAD_ODD / TMEM_LINE_SIZE, 0);
    LoadBPReg(BPMEM_PRELOAD_MODE, tile.hex, 0);
  };

  load_tlut(0x11);
  Rollback::SnapshotRing ring(4);
  ring.Save(m_system, 10);
  load_tlut(0x22);
  ring.Save(m_system, 11);
  preload(0x33, 0x44);
  ring.Save(m_system, 12);
  ring.Save(m_system, 11);  // Drop the original frame 11 and merge its pre-images into frame 10.
  EXPECT_EQ(s_tex_mem[TLUT_DEST], 0x22);
  EXPECT_EQ(s_tex_mem[4096], 0x22);
  EXPECT_EQ(s_tex_mem[PRELOAD_EVEN], 0x33);
  EXPECT_EQ(s_tex_mem[PRELOAD_ODD], 0x44);

  ASSERT_TRUE(ring.Load(m_system, 10));
  EXPECT_FALSE(ring.Has(11));
  EXPECT_FALSE(ring.Has(12));
  EXPECT_EQ(s_tex_mem[TLUT_DEST], 0x11);
  EXPECT_EQ(s_tex_mem[4096], 0x11);
  EXPECT_EQ(s_tex_mem[PRELOAD_EVEN], 0x00);
  EXPECT_EQ(s_tex_mem[PRELOAD_ODD], 0x00);

  preload(0x55, 0x66);
  ASSERT_TRUE(ring.Load(m_system, 10));
  EXPECT_EQ(s_tex_mem[PRELOAD_EVEN], 0x00);
  EXPECT_EQ(s_tex_mem[PRELOAD_ODD], 0x00);
  ring.Reset(m_system);
}
