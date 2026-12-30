// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Profile.h"

#include <algorithm>
#include <cstdlib>
#include <fstream>

#include <fmt/format.h>

#include "Common/CPUDetect.h"
#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Common/StringUtil.h"
#ifdef USE_RETRO_ACHIEVEMENTS
#include "Core/Config/AchievementSettings.h"
#endif
#include "Core/Config/FreeLookSettings.h"
#include "Core/Config/GraphicsSettings.h"
#include "Core/Config/MainSettings.h"
#include "Core/Config/SYSCONFSettings.h"
#include "Core/Config/SessionSettings.h"
#include "Core/Config/WiimoteSettings.h"
#include "Core/HW/EXI/EXI.h"
#include "Core/HW/EXI/EXI_Device.h"
#include "Core/HW/HSP/HSP_Device.h"
#include "Core/HW/SI/SI_Device.h"
#include "Core/HW/Sram.h"
#include "Core/HW/Wiimote.h"
#include "Core/Orca/Session/Session.h"
#include "Core/PowerPC/PowerPC.h"
#include "Core/Rollback/VideoExport.h"
#include "DiscIO/Enums.h"
#include "VideoCommon/VideoConfig.h"

namespace Orca
{
namespace
{
bool EnvIs(const char* name, const char* value)
{
  return GetEnv(name) == value;
}

// Decimal, or hex with a 0x prefix (a leading zero is still decimal, not octal).
bool ParseNumber(const std::string& text, u32* out)
{
  if (text.starts_with("0x") || text.starts_with("0X"))
    return TryParse(text, out, 16);
  return TryParse(text, out, 10);
}

// Every setting an Orca session forces, whatever the game. ForcedConfigLoader applies these and
// VerifyForcedSettings checks them, so the two lists can't drift apart.
template <typename F>
void ForEachUniversalSetting(F&& f, bool fast_loads = false)
{
  // CPU and timing. Each host uses its own JIT (JitArm64 on Mac, Jit64 on PC); both compute the
  // same game (see MAIN_ACCURATE_NANS below).
  f(Config::MAIN_CPU_THREAD, SessionDualCore() != 0);
  f(Config::MAIN_SYNC_GPU, SessionDualCore() == 2);
  // Dual core needs the deterministic GPU thread to compute the same on every machine.
  f(Config::MAIN_GPU_DETERMINISM_MODE,
    std::string(SessionDualCore() != 0 ? "fake-completion" : "auto"));
  f(Config::MAIN_CPU_CORE, TestCpuCore().value_or(PowerPC::DefaultCPUCore()));
  f(Config::MAIN_OVERCLOCK_ENABLE, false);
  f(Config::MAIN_OVERCLOCK, 1.0f);
  f(Config::MAIN_VI_OVERCLOCK_ENABLE, false);
  f(Config::MAIN_MMU, false);
  f(Config::MAIN_FASTMEM, Config::MAIN_FASTMEM.GetDefaultValue());
  // PowerPC NaN rules on every host: an input NaN is picked in PowerPC operand order and quieted,
  // and a NaN produced from non-NaNs (inf * 0, inf - inf, 0 / 0, frsqrte of -1) is the positive
  // default 0x7FF8000000000000. Host rules differ (x86-64 and ARM with FEAT_AFP make it negative,
  // ARM without it positive), and Project+ produces such a NaN when a match starts. The accurate
  // paths cost one never-taken branch per arithmetic op unless a NaN comes out.
  f(Config::MAIN_ACCURATE_NANS, true);
  f(Config::MAIN_ACCURATE_FMADDS, Config::MAIN_ACCURATE_FMADDS.GetDefaultValue());
  f(Config::MAIN_FPRF, false);
  f(Config::MAIN_FLOAT_EXCEPTIONS, false);
  f(Config::MAIN_DIVIDE_BY_ZERO_EXCEPTIONS, false);
  f(Config::MAIN_DISABLE_ICACHE, false);
  f(Config::MAIN_ACCURATE_CPU_CACHE, false);
  f(Config::MAIN_JIT_FOLLOW_BRANCH, Config::MAIN_JIT_FOLLOW_BRANCH.GetDefaultValue());
  f(Config::MAIN_SYNC_ON_SKIP_IDLE, Config::MAIN_SYNC_ON_SKIP_IDLE.GetDefaultValue());
  // Fused multiply-add changes float results. ARM64 always has it; on x86-64 it depends on the
  // host, so both players must agree on it.
  f(Config::SESSION_USE_FMA, cpu_info.bFMA);
  f(Config::MAIN_RAM_OVERRIDE_ENABLE, false);
  // Switching to another window must not pause the run.
  f(Config::MAIN_PAUSE_ON_FOCUS_LOST, false);
  // No usage reports to Dolphin's analytics server.
  f(Config::MAIN_ANALYTICS_ENABLED, false);
  f(Config::MAIN_CUSTOM_RTC_ENABLE, true);
  // A pinned clock, the same for both players. Not Dolphin's default (2000-01-01, the GameCube
  // epoch): there the timebase reads about -2^32 at boot, and an SI alarm queued for a small
  // absolute time waits ~70 s for it to climb past 0, which would leave a game's pads in PADReset. 2025-01-01
  // UTC.
  f(Config::MAIN_CUSTOM_RTC_VALUE, 1735689600u);
  f(Config::MAIN_DSP_HLE, true);
  f(Config::MAIN_FAST_DISC_SPEED, fast_loads);
  f(Config::MAIN_SKIP_IPL, true);
  f(Config::SESSION_LOAD_IPL_DUMP, false);
  // Cheats only for a link run's agreed Gecko codes (LinkCodesFile); PatchEngine never loads the
  // player's own codes in a session.
  f(Config::MAIN_ENABLE_CHEATS, !LinkCodesFile().empty());
  // No SD card: writes would outlive a rollback and differ between players.
  f(Config::MAIN_WII_SD_CARD, false);
  f(Config::MAIN_ALLOW_SD_WRITES, false);
  f(Config::MAIN_WII_SD_CARD_ENABLE_FOLDER_SYNC, false);
  f(Config::MAIN_BLUETOOTH_PASSTHROUGH_ENABLED, false);
  // No USB keyboard and no real USB device handed to the guest.
  f(Config::MAIN_WII_KEYBOARD, false);
  f(Config::MAIN_USB_PASSTHROUGH_DEVICES, std::string());
  f(Config::MAIN_OVERRIDE_REGION_SETTINGS, true);
  // Dolphin otherwise takes it from the host locale. The game is an NTSC-U disc, and a disc boot uses
  // the disc's own region.
  f(Config::MAIN_FALLBACK_REGION, DiscIO::Region::NTSC_U);
  f(Config::MAIN_GC_LANGUAGE, 0);  // English; written into the session SRAM
  f(Config::MAIN_WII_WIILINK_ENABLE, false);
  f(Config::MAIN_EMULATE_SKYLANDER_PORTAL, false);
  f(Config::MAIN_EMULATE_INFINITY_BASE, false);
  f(Config::MAIN_EMULATE_WII_SPEAK, false);
  for (const auto& mic : Config::MAIN_EMULATE_LOGITECH_MIC)
    f(mic, false);
  // No memory cards or other EXI devices (netplay forces these too), unless the profile inserts
  // the session card (MemoryCard = A).
  for (const auto slot : {ExpansionInterface::Slot::A, ExpansionInterface::Slot::B,
                          ExpansionInterface::Slot::SP1})
  {
    f(Config::GetInfoForEXIDevice(slot), ExpansionInterface::EXIDeviceType::None);
  }
#ifdef USE_RETRO_ACHIEVEMENTS
  // Hardcore mode refuses state loads, which rollback needs.
  f(Config::RA_HARDCORE_ENABLED, false);
#endif

  // Wii system settings: the same on both machines rather than each user's.
  f(Config::SYSCONF_LANGUAGE, 1u);  // English
  f(Config::SYSCONF_COUNTRY, 49u);  // USA
  f(Config::SYSCONF_WIDESCREEN, true);
  f(Config::SYSCONF_PROGRESSIVE_SCAN, true);
  f(Config::SYSCONF_PAL60, false);  // BootCore forces it off for NTSC Wii games anyway
  f(Config::SYSCONF_SOUND_MODE, 1u);

  // Controllers: GameCube pads only, in the two ports co-op uses.
  const bool four = TestPads() == 4;
  f(Config::GetInfoForSIDevice(0), SerialInterface::SIDEVICE_GC_CONTROLLER);
  f(Config::GetInfoForSIDevice(1), SerialInterface::SIDEVICE_GC_CONTROLLER);
  f(Config::GetInfoForSIDevice(2),
    four ? SerialInterface::SIDEVICE_GC_CONTROLLER : SerialInterface::SIDEVICE_NONE);
  f(Config::GetInfoForSIDevice(3),
    four ? SerialInterface::SIDEVICE_GC_CONTROLLER : SerialInterface::SIDEVICE_NONE);
  for (int i = 0; i < 5; ++i)
    f(Config::GetInfoForWiimoteSource(i), WiimoteSource::None);

  // Graphics: EFB copies stay on the GPU, so RAM only ever gets a constant placeholder, never
  // pixels; no CPU readbacks of GPU results; no graphics mods (they can skip copies).
  f(Config::GFX_HACK_SKIP_EFB_COPY_TO_RAM, true);
  f(Config::GFX_HACK_SKIP_XFB_COPY_TO_RAM, true);
  f(Config::GFX_HACK_DISABLE_COPY_TO_VRAM, false);
  f(Config::GFX_HACK_DEFER_EFB_COPIES, true);
  // Latency: present each frame at its XFB copy instead of waiting for the VI field that would scan
  // it out (about 20 ms sooner), and after a rollback show the corrected frame. Host-side only:
  // ImmediateSwap is skipped on re-runs, the VI throttle it bypasses only sleeps, and SyncGPU does
  // nothing in single core. The game makes one XFB copy per frame, so CapImmediateXFB stays off.
  // See ORCA.md, "Input latency".
  // A video is what a console shows: one picture for each field, at that field's time.
  f(Config::GFX_HACK_IMMEDIATE_XFB, !Rollback::VideoExport::Wanted());
  // Smooth Early Presentation: Immediate XFB frames are shown at a steady offset from their VI time
  // that covers the usual rollback re-run (VideoCommon/PresentPacing.h), so with the v-sync move's
  // early copy a re-run doesn't move the picture. Host-side only.
  f(Config::MAIN_SMOOTH_EARLY_PRESENTATION, true);
  // Those presents wait until a set time: sleep to it precisely (Dolphin's default). Host-only.
  f(Config::MAIN_PRECISION_FRAME_TIMING, true);
  // VSync adds 2-19 ms of display latency with no pacing gain (a composited window never tears)
  // and, below 60 Hz, would slow the game: always off in a session, whatever GFX.ini says.
  f(Config::GFX_VSYNC, false);
  // The JIT vertex loaders: the session's vertex bounds (VertexLoaderManager::IndexedReadsFit)
  // assume what they read, and the software loader reads a skipped vertex's position too.
  f(Config::GFX_VERTEX_LOADER_TYPE, VertexLoaderType::Native);
  f(Config::GFX_HACK_EFB_ACCESS_ENABLE, false);
  f(Config::GFX_HACK_BBOX_ENABLE, false);
  f(Config::GFX_HACK_EFB_EMULATE_FORMAT_CHANGES, false);
  f(Config::GFX_PERF_QUERIES_ENABLE, false);
  f(Config::GFX_MODS_ENABLE, false);
  // Texture replacement, for Orca's own pack (the Online menu's labels, Data/Sys/Orca/Textures),
  // loaded alongside the player's own. It only changes what is drawn: the cache hashes RAM, and
  // nothing drawn reaches RAM. Prefetching stays the player's choice, since forcing it would load a
  // player's whole pack into memory; Orca's few labels are always preloaded.
  f(Config::GFX_HIRES_TEXTURES, true);
  // Shaders: every pipeline seen before (Cache/<game>.uidcache), the ubershaders and the EFB copy
  // pipelines compile before the first frame. The compilation mode and thread count are the
  // player's (the app's Graphics settings), within what a session allows: ForcedConfigLoader
  // refuses the modes that compile on the emulation thread. See ORCA.md, "Match start" and
  // "Graphics".
  f(Config::GFX_WAIT_FOR_SHADERS_BEFORE_STARTING, true);

  // Every other graphics setting is the player's: it only changes what this machine draws and how
  // fast (ORCA.md, "Graphics"). The settings below are Dolphin's defaults, pinned so a player's
  // Dolphin.ini or GFX.ini can't change them.
  //
  // Security: no GDB stub. It would serve the game's memory and registers to anyone who connects.
  f(Config::MAIN_GDB_PORT, -1);
  f(Config::MAIN_GDB_SOCKET, std::string());
  // Debugging and the JIT: each of these routes code through the interpreter or changes how the JIT
  // analyses it, a different machine from the one the other player runs.
  f(Config::MAIN_ENABLE_DEBUGGING, false);
  for (const Config::Info<bool>* jit_off :
       {&Config::MAIN_DEBUG_JIT_OFF, &Config::MAIN_DEBUG_JIT_LOAD_STORE_OFF,
        &Config::MAIN_DEBUG_JIT_LOAD_STORE_LXZ_OFF, &Config::MAIN_DEBUG_JIT_LOAD_STORE_LWZ_OFF,
        &Config::MAIN_DEBUG_JIT_LOAD_STORE_LBZX_OFF,
        &Config::MAIN_DEBUG_JIT_LOAD_STORE_FLOATING_OFF,
        &Config::MAIN_DEBUG_JIT_LOAD_STORE_PAIRED_OFF, &Config::MAIN_DEBUG_JIT_FLOATING_POINT_OFF,
        &Config::MAIN_DEBUG_JIT_INTEGER_OFF, &Config::MAIN_DEBUG_JIT_PAIRED_OFF,
        &Config::MAIN_DEBUG_JIT_SYSTEM_REGISTERS_OFF, &Config::MAIN_DEBUG_JIT_BRANCH_OFF,
        &Config::MAIN_DEBUG_JIT_REGISTER_CACHE_OFF, &Config::MAIN_DEBUG_JIT_ENABLE_PROFILING})
  {
    f(*jit_off, false);
  }
  // PauseOnPanic turns on the JIT's memory checks (jo.memcheck): an unresolved access then breaks
  // into a DSI instead of reading 0 and going on, so this player's game would leave the other's.
  f(Config::MAIN_PAUSE_ON_PANIC, false);
  f(Config::MAIN_LOW_DCBZ_HACK, false);
  f(Config::MAIN_PAGE_TABLE_FASTMEM, Config::MAIN_PAGE_TABLE_FASTMEM.GetDefaultValue());
  f(Config::MAIN_FASTMEM_ARENA, Config::MAIN_FASTMEM_ARENA.GetDefaultValue());
  f(Config::MAIN_LARGE_ENTRY_POINTS_MAP, Config::MAIN_LARGE_ENTRY_POINTS_MAP.GetDefaultValue());
  f(Config::MAIN_OVERRIDE_BOOT_IOS, -1);
  f(Config::MAIN_HSP_DEVICE, HSP::HSPDeviceType::None);
  // Pacing: full speed, Dolphin's throttle. A slower speed would stall the other player every
  // frame, and the rest interact with Orca's presentation pacing and rollback re-runs.
  f(Config::MAIN_EMULATION_SPEED, 1.0f);
  // Latency: the throttle sleeps once after each present, so the frame runs from its pad read to
  // its XFB copy at host speed instead of over the same emulated time (LSW1.md, "Rush Frame
  // Presentation"). Host-side only: it moves sleeps, never emulated time. Time sync, re-runs and
  // Smooth Early Presentation still pace from the throttle reference, which it leaves alone.
  f(Config::MAIN_RUSH_FRAME_PRESENTATION, true);
  f(Config::MAIN_MAX_FALLBACK, Config::MAIN_MAX_FALLBACK.GetDefaultValue());
  f(Config::MAIN_TIMING_VARIANCE, Config::MAIN_TIMING_VARIANCE.GetDefaultValue());
  f(Config::MAIN_CORRECT_TIME_DRIFT, Config::MAIN_CORRECT_TIME_DRIFT.GetDefaultValue());
  f(Config::GFX_HACK_CAP_IMMEDIATE_XFB, false);
  // Session audio buffer floor in ms: solo and co-op start low (and scale up for larger host
  // callbacks), grow if repeated underflows or rollback re-runs need it, and shrink slowly with
  // probation backoff (AudioCommon/SessionAudioBuffer.h). CoreTiming's 40 ms throttle-skip cap is
  // kept separate so a smaller audio buffer doesn't alter pacing.
  f(Config::MAIN_AUDIO_BUFFER_SIZE, 24);
  // Drawing-only, but it is a shader host-config bit that flips whenever the internal resolution
  // goes to or from native (VideoConfig::UseVertexRounding). With it on, a live `gfx res` or the
  // switch to Performance would reload every shader on the CPU thread mid-match, with no time
  // limit, and freeze both players.
  f(Config::GFX_HACK_VERTEX_ROUNDING, false);
  // Fairness: drawing-only, but each shows a player more than the game does (the stage past its
  // framing, through fog, through cover) or a free camera.
  f(Config::GFX_WIDESCREEN_HACK, false);
  f(Config::GFX_DISABLE_FOG, false);
  f(Config::GFX_ENABLE_WIREFRAME, false);
  f(Config::GFX_TEXFMT_OVERLAY_ENABLE, false);
  f(Config::FREE_LOOK_ENABLED, false);
}

// The value a setting has from the layers under the forced one, as if Orca forced nothing: the
// first of them that sets it, as Config::Get reads it; nullopt when none sets it.
template <typename T>
std::optional<T> BelowForced(const Config::Info<T>& info)
{
  for (const Config::LayerType type : Config::SEARCH_ORDER)
  {
    if (type >= Config::LayerType::Netplay)
      continue;
    const std::shared_ptr<Config::Layer> layer = Config::GetLayer(type);
    if (!layer)
      continue;
    if (const std::optional<std::string> text = layer->Get<std::string>(info.GetLocation()))
      return Config::detail::TryParse<T>(*text).value_or(info.GetDefaultValue());
  }
  return std::nullopt;
}

class ForcedConfigLoader final : public Config::ConfigLayerLoader
{
public:
  // Reads the layers under this one now, before it is added (Load runs under the config lock).
  explicit ForcedConfigLoader(Profile profile)
      : ConfigLayerLoader(Config::LayerType::Netplay), m_profile(std::move(profile))
  {
    // The player's shader mode and compile threads, within what a session allows, pinned for the
    // run (a launcher's disc brings its own game INI layers in later). Synchronous modes compile
    // on the emulation thread (Synchronous at a pipeline's first draw, which freezes the other
    // player too; SyncUber never compiles specialized shaders, and is heavy on the graphics card),
    // and so do zero compile threads. Set by nobody, they are what sessions forced before the
    // player could choose: AsyncUber (Dolphin's default is Synchronous) and Dolphin's Auto thread
    // count (cores - 3, 1 to 4; Dolphin's default is one thread).
    const std::optional<ShaderCompilationMode> mode =
        BelowForced(Config::GFX_SHADER_COMPILATION_MODE);
    m_shader_mode = mode && SessionShaderModeAllowed(*mode) ?
                        *mode :
                        ShaderCompilationMode::AsynchronousUberShaders;
    const std::optional<int> threads = BelowForced(Config::GFX_SHADER_COMPILER_THREADS);
    m_shader_threads = threads && SessionShaderThreadsAllowed(*threads) ? *threads : -1;
  }

  void Load(Config::Layer* layer) override
  {
    const bool fast_loads =
        m_profile.game_id == "GL5E4F" && (QuickLoads() || EnvIs("PODRACE_FAST_LOADS", "1"));
    ForEachUniversalSetting([layer](const auto& info, auto value) { layer->Set(info, value); },
                            fast_loads);
    layer->Set(Config::GFX_SHADER_COMPILATION_MODE, m_shader_mode);
    layer->Set(Config::GFX_SHADER_COMPILER_THREADS, m_shader_threads);
    for (const auto& [location, value] : m_profile.forced)
      layer->Set(location, value);
    // The session card (see Profile::memory_card_a); every other slot stays empty.
    if (m_profile.memory_card_a)
    {
      layer->Set(Config::GetInfoForEXIDevice(ExpansionInterface::Slot::A),
                 ExpansionInterface::EXIDeviceType::MemoryCard);
    }
  }

  void Save(Config::Layer*) override {}

private:
  Profile m_profile;
  ShaderCompilationMode m_shader_mode = ShaderCompilationMode::AsynchronousUberShaders;
  int m_shader_threads = -1;
};
}  // namespace

std::string GetEnv(const char* name)
{
#ifdef _WIN32
  const wchar_t* value = _wgetenv(UTF8ToWString(name).c_str());
  return value ? WStringToUTF8(value) : std::string();
#else
  const char* value = std::getenv(name);
  return value ? value : std::string();
#endif
}

namespace
{
enum SessionEnvFlag : int
{
  SESSION_ACTIVE = 1 << 0,
  SOLO_RUN = 1 << 1,
  TEST_FULL_SNAPSHOTS = 1 << 2,
  TEST_SKIP_RENDER = 1 << 3,
};

std::atomic<int> s_session_env_flags{-1};

bool HasSessionEnvFlag(SessionEnvFlag flag)
{
  int flags = s_session_env_flags.load(std::memory_order_relaxed);
  if (flags < 0)
  {
    flags = (EnvIs("ORCA_SESSION", "1") ? SESSION_ACTIVE : 0) |
            (EnvIs("ORCA_SOLO", "1") ? SOLO_RUN : 0) |
            (EnvIs("ORCA_TEST_FULL_SNAPSHOTS", "1") ? TEST_FULL_SNAPSHOTS : 0) |
            (EnvIs("ORCA_TEST_SKIP_RENDER", "1") ? TEST_SKIP_RENDER : 0);
    s_session_env_flags.store(flags, std::memory_order_relaxed);
  }
  return (flags & flag) != 0;
}
}  // namespace

void InvalidateSessionEnvironmentCache()
{
  s_session_env_flags.store(-1, std::memory_order_relaxed);
}

bool SessionActive()
{
  return HasSessionEnvFlag(SESSION_ACTIVE);
}

bool SoloRun()
{
  return SessionActive() && HasSessionEnvFlag(SOLO_RUN);
}

std::string LinkCodesFile()
{
  // A link or solo run, or a recorded one played back (ORCA_LINK_REPLAY, or YG_LOOPBACK for a
  // render; ORCA.md "Recording a run").
  if (!SessionActive() || !(EnvIs("ORCA_LINK", "1") || SoloRun() ||
                            !GetEnv("ORCA_LINK_REPLAY").empty() || !GetEnv("YG_LOOPBACK").empty()))
    return {};
  return GetEnv("ORCA_LINK_GECKO");
}

bool HarnessInputActive()
{
  return !GetEnv("YG_INPUT").empty() || EnvIs("ORCA_TEST_COMMANDS", "1");
}

int TestPads()
{
  return SessionActive() && EnvIs("ORCA_TEST_PADS", "4") ? 4 : 0;
}

bool TestSkipRender()
{
  return SessionActive() && HasSessionEnvFlag(TEST_SKIP_RENDER);
}

std::optional<int> TestNetDelayMs()
{
  const std::string value = GetEnv("ORCA_TEST_NET_DELAY_MS");
  if (!SessionActive())
    return std::nullopt;
  if (value.empty())
    return std::nullopt;
  return std::clamp(std::atoi(value.c_str()), 0, 1000);
}

int TestNetJitterMs()
{
  const std::string value = GetEnv("ORCA_TEST_NET_JITTER_MS");
  return TestNetDelayMs() && !value.empty() ? std::clamp(std::atoi(value.c_str()), 0, 1000) : 0;
}

bool QuickLoads()
{
  static const bool quick =
      EnvIs("PODRACE_FAST_LOADS", "2") || EnvIs("PODRACE_FAST_LOADS", "3");
  return quick && SessionActive();
}

bool QuietLoads()
{
  static const bool quiet = EnvIs("PODRACE_FAST_LOADS", "3");
  return quiet && SessionActive();
}

int OldDiscTiming()
{
  static const int old = EnvIs("PODRACE_OLD_DISC_TIMING", "1") ? 1 :
                         EnvIs("PODRACE_OLD_DISC_TIMING", "2") ? 2 :
                                                                 0;
  return SessionActive() ? old : 0;
}

bool OldNametags()
{
  static const bool old = EnvIs("PODRACE_OLD_NAMETAGS", "1");
  return old && SessionActive();
}

int TestSnapshotEvery()
{
  const std::string value = GetEnv("ORCA_TEST_SNAPSHOT_EVERY");
  if (!SessionActive() || value.empty())
    return 0;
  return std::clamp(std::atoi(value.c_str()), 1, Net::MAX_SNAPSHOT_EVERY);
}

bool TestFullSnapshots()
{
  return SessionActive() && HasSessionEnvFlag(TEST_FULL_SNAPSHOTS);
}

std::optional<PowerPC::CPUCore> TestCpuCore()
{
  const std::string value = GetEnv("ORCA_TEST_CPUCORE");
  if (!SessionActive() || value.empty())
    return std::nullopt;
  switch (std::atoi(value.c_str()))
  {
  case static_cast<int>(PowerPC::CPUCore::Interpreter):
    return PowerPC::CPUCore::Interpreter;
  case static_cast<int>(PowerPC::CPUCore::CachedInterpreter):
    return PowerPC::CPUCore::CachedInterpreter;
  default:
    return std::nullopt;
  }
}

bool TestNoAfp()
{
  // Read at CPU detection (Common/ArmCPUDetect.cpp), which clears cpu_info.bAFP. Only ARM builds
  // have anything to clear, but the key counts it everywhere.
  return EnvIs("ORCA_TEST_NO_AFP", "1");
}

int TestDualCore()
{
  const std::string value = GetEnv("ORCA_TEST_DUAL_CORE");
  if (!SessionActive() || value.empty())
    return 0;
  return value == "sync" ? 2 : value == "1" ? 1 : 0;
}

int SessionDualCore()
{
  // Outside a session (tools, tests, a plain run) the engine stays single core.
  if (!SessionActive())
    return 0;
  if (!GetEnv("ORCA_TEST_DUAL_CORE").empty())
    return TestDualCore();
  static const int dual = [] {
    // Sessions stay single core by default until Windows pacing is verified (upstream saw slow
    // frames on Windows Gate B); YG_DUAL_CORE=1 opts into next-gen deterministic dual core.
    const bool on = GetEnv("YG_DUAL_CORE") == "1";
    NOTICE_LOG_FMT(CORE, "Orca: sessions run {}",
                   on ? "dual core (YG_DUAL_CORE=1)" : "single core");
    return on ? 1 : 0;
  }();
  return dual;
}

bool SessionDualCoreNG()
{
  if (SessionDualCore() == 0)
    return false;
  static const bool ng = [] {
    const bool on = GetEnv("ORCA_DUALCORE_NG") != "0";
    NOTICE_LOG_FMT(CORE, "Orca: dual core {}", on ? "next gen" : "legacy (ORCA_DUALCORE_NG=0)");
    return on;
  }();
  return ng;
}

bool DualCoreReadWait()
{
  static const bool on = [] {
    const bool wait = GetEnv("ORCA_DUALCORE_READWAIT") != "0";
    if (!wait)
      NOTICE_LOG_FMT(CORE, "Orca: next-gen dual core without the draw-done wait");
    return wait;
  }();
  return on;
}

bool DualCoreStallGiveUp()
{
  static const bool on = [] {
    const bool give_up = GetEnv("ORCA_DUALCORE_STALL_GIVEUP") == "1";
    if (give_up)
      NOTICE_LOG_FMT(CORE, "Orca: next-gen dual core stalls give up after 10 s (test rig)");
    return give_up;
  }();
  return on;
}

std::optional<int> TestShaderWaitMs()
{
  const std::string value = GetEnv("ORCA_TEST_SHADER_WAIT_MS");
  if (!SessionActive() || value.empty())
    return std::nullopt;
  return std::clamp(std::atoi(value.c_str()), 0, 600'000);
}

std::optional<int> ShaderWaitLimitS()
{
  const std::string value = GetEnv("ORCA_SHADER_WAIT_S");
  if (!SessionActive() || value.empty())
    return std::nullopt;
  return std::clamp(std::atoi(value.c_str()), 60, 900);
}

std::optional<u32> TestFxcFlags()
{
  const std::string value = GetEnv("ORCA_TEST_FXC_FLAGS");
  if (!SessionActive() || value.empty())
    return std::nullopt;
  return static_cast<u32>(std::strtoul(value.c_str(), nullptr, 16));
}

bool TestOverridesActive()
{
  return TestPads() != 0 || TestSkipRender() || TestNetDelayMs().has_value() ||
         TestSnapshotEvery() != 0 || TestFullSnapshots() || TestNoAfp() ||
         TestCpuCore().has_value() || TestDualCore() != 0;
}

const Sram* SessionSram()
{
  static const Sram sram = [] {
    Sram s;
    InitSRAM(&s, "");  // no file: Dolphin's built-in default
    return s;
  }();
  return &sram;
}

namespace
{
std::optional<Profile> s_active_profile;
}  // namespace

void SetActiveProfile(std::optional<Profile> profile)
{
  s_active_profile = std::move(profile);
}

const Profile* ActiveProfile()
{
  return s_active_profile ? &*s_active_profile : nullptr;
}

std::optional<Profile> LoadProfile(const std::string& game_id, u16 revision, std::string* error)
{
  return LoadProfileFrom(File::GetSysDirectory(), game_id, revision, error);
}

std::optional<Profile> LoadProfileFrom(const std::string& sys_directory, const std::string& game_id,
                                       u16 revision, std::string* error)
{
  const std::string path = sys_directory + "Orca/" + game_id + ".ini";
  // OpenFStream, because the path is UTF-8 and std::ifstream would read it in the ANSI code page on
  // Windows.
  std::ifstream in;
  File::OpenFStream(in, path, std::ios_base::in);
  if (!in)
  {
    *error = fmt::format("Podrace has no profile for {} ({})", game_id, path);
    return std::nullopt;
  }

  Profile profile;
  profile.game_id = game_id;
  std::optional<u16> profile_revision;
  std::string section, line;
  int line_number = 0;
  const auto fail = [&](std::string_view why) {
    *error = fmt::format("Orca profile {} line {}: {}", path, line_number, why);
    return std::nullopt;
  };
  while (std::getline(in, line))
  {
    ++line_number;
    // Comments start a line or follow whitespace.
    if (const size_t hash = line.find('#');
        hash == 0 || (hash != std::string::npos && (line[hash - 1] == ' ' || line[hash - 1] == '\t')))
    {
      line.resize(hash);
    }
    line = std::string(StripWhitespace(line));
    if (line.empty())
      continue;
    if (line.front() == '[' && line.back() == ']')
    {
      section = line.substr(1, line.size() - 2);
      if (section != "Profile" && section != "Forced")
        return fail(fmt::format("unknown section [{}]", section));
      continue;
    }
    const size_t eq = line.find('=');
    if (eq == std::string::npos)
      return fail("expected <key> = <value>");
    const std::string key(StripWhitespace(line.substr(0, eq)));
    const std::string value(StripWhitespace(line.substr(eq + 1)));
    if (key.empty() || value.empty())
      return fail("empty key or value");

    if (section == "Profile" && key == "MemoryCard")
    {
      if (value != "A")
        return fail("MemoryCard must be A");
      profile.memory_card_a = true;
    }
    else if (section == "Profile")
    {
      u32 number = 0;
      if (!ParseNumber(value, &number))
        return fail(fmt::format("{} is not a number", value));
      if (key == "Revision")
        profile_revision = static_cast<u16>(number);
      else if (key == "FrameHook")
        profile.frame_hook = number;
      else if (key == "FrameHookWord")
        profile.frame_hook_word = number;
      else
        return fail(fmt::format("unknown key {}", key));
    }
    else if (section == "Forced")
    {
      // <System>.<Section>.<Key>, as on the command line.
      const size_t dot1 = key.find('.');
      const size_t dot2 = dot1 == std::string::npos ? dot1 : key.find('.', dot1 + 1);
      if (dot2 == std::string::npos)
        return fail(fmt::format("{} is not <System>.<Section>.<Key>", key));
      const std::optional<Config::System> system = Config::GetSystemFromName(key.substr(0, dot1));
      if (!system)
        return fail(fmt::format("unknown system in {}", key));
      profile.forced.emplace_back(Config::Location{*system, key.substr(dot1 + 1, dot2 - dot1 - 1),
                                                   key.substr(dot2 + 1)},
                                  value);
    }
    else
    {
      return fail("setting outside a section");
    }
  }

  if (!profile_revision)
  {
    *error = fmt::format("Orca profile {} has no Revision", path);
    return std::nullopt;
  }
  if (*profile_revision != revision)
  {
    *error = fmt::format("This disc is {} revision {}; Podrace's profile is for revision {}",
                         game_id, revision, *profile_revision);
    return std::nullopt;
  }
  profile.revision = *profile_revision;
  return profile;
}

std::unique_ptr<Config::ConfigLayerLoader> GenerateConfigLoader(const Profile& profile)
{
  return std::make_unique<ForcedConfigLoader>(profile);
}

bool SessionShaderModeAllowed(ShaderCompilationMode mode)
{
  return mode == ShaderCompilationMode::AsynchronousUberShaders ||
         mode == ShaderCompilationMode::AsynchronousSkipRendering;
}

bool SessionShaderThreadsAllowed(int threads)
{
  // Auto, or 1 to 4 compile threads (the app's choices): never 0 (the emulation thread), and never
  // hundreds of threads from a hand-edited GFX.ini.
  return threads == -1 || (threads >= 1 && threads <= 4);
}

std::vector<Config::Location> UniversalForcedLocations()
{
  std::vector<Config::Location> locations;
  ForEachUniversalSetting(
      [&locations](const auto& info, auto) { locations.push_back(info.GetLocation()); });
  return locations;
}

std::optional<std::string> VerifyForcedSettings(const Profile& profile)
{
  // The shader settings are the player's, but only within what a session allows.
  if (const ShaderCompilationMode mode = Config::Get(Config::GFX_SHADER_COMPILATION_MODE);
      !SessionShaderModeAllowed(mode))
  {
    return fmt::format("Orca: shader compilation mode {} is not allowed in a session",
                       static_cast<int>(mode));
  }
  if (const int threads = Config::Get(Config::GFX_SHADER_COMPILER_THREADS);
      !SessionShaderThreadsAllowed(threads))
  {
    return fmt::format("Orca: {} shader compiler threads is not allowed in a session", threads);
  }

  std::vector<Config::Location> locations = UniversalForcedLocations();
  for (const auto& [location, value] : profile.forced)
    locations.push_back(location);

  for (const Config::Location& location : locations)
  {
    const Config::LayerType active = Config::GetActiveLayerForConfig(location);
    if (active != Config::LayerType::Netplay)
    {
      return fmt::format("Orca: {}.{}.{} is overridden by another config layer ({})",
                         Config::GetSystemName(location.system), location.section, location.key,
                         static_cast<int>(active));
    }
  }
  return std::nullopt;
}

std::string DescribeForcedSettings(const Profile& profile)
{
  return fmt::format("Orca: profile {} rev {}{}: CPUThread={} CPUCore={} FMA={} RTC={}:{} "
                     "FastDiscSpeed={} SI={},{},{},{} SlotA={} EFBToTexture={} XFBToTexture={} EFBAccess={} BBox={} "
                     "ImmediateXFB={} VSync={} SmoothEarlyPresentation={} RushFramePresentation={} AudioBufferSize={} "
                     "ShaderCompilationMode={} WaitForShaders={} ShaderCompilerThreads={} "
                     "GFXBackend={}",
                     profile.game_id, profile.revision,
                     TestOverridesActive() ? " (TEST overrides active, not for real sessions)" : "",
                     Config::Get(Config::MAIN_CPU_THREAD),
                     static_cast<int>(Config::Get(Config::MAIN_CPU_CORE)),
                     Config::Get(Config::SESSION_USE_FMA), Config::Get(Config::MAIN_CUSTOM_RTC_ENABLE),
                     Config::Get(Config::MAIN_CUSTOM_RTC_VALUE),
                     Config::Get(Config::MAIN_FAST_DISC_SPEED),
                     static_cast<int>(Config::Get(Config::GetInfoForSIDevice(0))),
                     static_cast<int>(Config::Get(Config::GetInfoForSIDevice(1))),
                     static_cast<int>(Config::Get(Config::GetInfoForSIDevice(2))),
                     static_cast<int>(Config::Get(Config::GetInfoForSIDevice(3))),
                     static_cast<int>(
                         Config::Get(Config::GetInfoForEXIDevice(ExpansionInterface::Slot::A))),
                     Config::Get(Config::GFX_HACK_SKIP_EFB_COPY_TO_RAM),
                     Config::Get(Config::GFX_HACK_SKIP_XFB_COPY_TO_RAM),
                     Config::Get(Config::GFX_HACK_EFB_ACCESS_ENABLE),
                     Config::Get(Config::GFX_HACK_BBOX_ENABLE),
                     Config::Get(Config::GFX_HACK_IMMEDIATE_XFB), Config::Get(Config::GFX_VSYNC),
                     Config::Get(Config::MAIN_SMOOTH_EARLY_PRESENTATION),
                     Config::Get(Config::MAIN_RUSH_FRAME_PRESENTATION),
                     Config::Get(Config::MAIN_AUDIO_BUFFER_SIZE),
                     static_cast<int>(Config::Get(Config::GFX_SHADER_COMPILATION_MODE)),
                     Config::Get(Config::GFX_WAIT_FOR_SHADERS_BEFORE_STARTING),
                     Config::Get(Config::GFX_SHADER_COMPILER_THREADS),
                     Config::Get(Config::MAIN_GFX_BACKEND));
}

std::string DescribeGraphics()
{
  const int resolution = Config::Get(Config::GFX_EFB_SCALE);
  return fmt::format(
      "Orca: graphics: GFXBackend={} Adapter={} InternalResolution={} MaxInternalResolution={} "
      "MSAA={} SSAA={} MaxAnisotropy={} ForceTextureFiltering={} OutputResampling={} "
      "EFBScaledCopy={} ShaderCompilationMode={} ShaderCompilerThreads={} GPUTextureDecoding={} "
      "CPUCull={} BackendMultithreading={} PostProcessingShader=\"{}\"",
      Config::Get(Config::MAIN_GFX_BACKEND), Config::Get(Config::GFX_ADAPTER),
      resolution == 0 ? std::string("auto") : fmt::format("{}x", resolution),
      Config::Get(Config::GFX_MAX_EFB_SCALE), Config::Get(Config::GFX_MSAA),
      Config::Get(Config::GFX_SSAA),
      static_cast<int>(Config::Get(Config::GFX_ENHANCE_MAX_ANISOTROPY)),
      static_cast<int>(Config::Get(Config::GFX_ENHANCE_FORCE_TEXTURE_FILTERING)),
      static_cast<int>(Config::Get(Config::GFX_ENHANCE_OUTPUT_RESAMPLING)),
      Config::Get(Config::GFX_HACK_COPY_EFB_SCALED),
      static_cast<int>(Config::Get(Config::GFX_SHADER_COMPILATION_MODE)),
      Config::Get(Config::GFX_SHADER_COMPILER_THREADS),
      Config::Get(Config::GFX_ENABLE_GPU_TEXTURE_DECODING), Config::Get(Config::GFX_CPU_CULL),
      Config::Get(Config::GFX_BACKEND_MULTITHREADING),
      Config::Get(Config::GFX_ENHANCE_POST_SHADER));
}
}  // namespace Orca
