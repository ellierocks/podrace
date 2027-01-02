// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/Config/Config.h"

namespace PowerPC
{
enum class CPUCore;
}
enum class ShaderCompilationMode : int;

struct Sram;

// Orca per-game profiles and the settings every rollback session forces. Both players must run
// identical emulated machines, so every setting that can change what the game sees is pinned: the
// universal ones in code (ForcedConfigLoader), the game-specific ones in
// Data/Sys/Orca/<GameID>.ini, which also names the disc revision and the frame boundary.
namespace Orca
{
struct Profile
{
  // The disc's game ID, which also names its files in Data/Sys/Orca.
  std::string game_id;
  // The disc's revision.
  u16 revision = 0;
  // The instruction at the end of each frame of the game's loop, where a session's boundary runs.
  std::optional<u32> frame_hook;
  // Instruction word expected at frame_hook, checked before installing the hook.
  std::optional<u32> frame_hook_word;
  // A memory card in slot A (MemoryCard = A), for games whose runs save mid-session. The card is
  // blank at boot or has the saves in ORCA_LINK_CARD, built in memory identically on every machine
  // (CEXIMemoryCard's session card), never read from or written to the player's own cards, and
  // part of every rollback snapshot.
  bool memory_card_a = false;
  // Game-specific additions to the universal settings, as <System>.<Section>.<Key> = <Value>.
  std::vector<std::pair<Config::Location, std::string>> forced;
};

// An environment variable as UTF-8; empty when unset. On Windows std::getenv uses the ANSI code
// page, which can't represent every path or name, and Dolphin's file functions expect UTF-8.
std::string GetEnv(const char* name);

// True when this process runs an Orca rollback session: ORCA_SESSION=1, which the launcher
// sets.
bool SessionActive();
// Call after changing a session environment flag in-process, before starting emulation or in tests.
void InvalidateSessionEnvironmentCache();

// A Podrace solo run: a session the launcher starts with no link (ORCA_SOLO=1), for one player on
// their own. It reads the GameCube adapter and plays the launcher's Gecko codes, as a link run
// does.
bool SoloRun();

// The Gecko codes a Podrace link or solo run plays with (ORCA_LINK_GECKO): an INI with [Gecko] and
// [Gecko_Enabled] that the launcher wrote, the same on both machines in a link run (its lobby
// compares a hash of the enabled codes), or a recorded run played back (ORCA_LINK_REPLAY or
// YG_LOOPBACK). Empty otherwise or when no file is named: cheats then stay off. The player's own
// GameSettings codes are never used in a session.
std::string LinkCodesFile();

// Gives the calling thread, which is on the input path, interactive scheduling so a busy machine
// neither delays it nor moves it to an efficiency core: raised
// priority and no EcoQoS on Windows. Sessions only. See ORCA.md, "Input latency". ORCA_THREAD_QOS=0
// disables it; =1 also raises the CPU thread in a scripted harness run. Scheduling never changes
// what a thread computes, so this is host-side only.
enum class LatencyThread
{
  Cpu,          // emulation, the frame hook, the session
  Room,         // the link's network threads
};
void PrioritizeThread(LatencyThread thread);
// Has the GPU do what other programs ask for first, where the system can (Windows): for a game that
// nobody sees.
void GiveWayOnGpu();

// Test-only overrides for harness runs, honoured only inside a session.
//   ORCA_TEST_SKIP_RENDER=1  skip host rendering for the whole run
//   ORCA_TEST_NET_DELAY_MS=N the link holds every message N ms (0-1000) each way, plus
//   ORCA_TEST_NET_JITTER_MS=J a deterministic 0..J ms more per message, order kept.
//   ORCA_TEST_SNAPSHOT_EVERY=K  snapshot every K-th predicted frame (1-4) instead of choosing from
//                            the measured save time; the synctest (YG_SYNCTEST) then loads only
//                            multiples of K. Peers may differ in K.
//   ORCA_TEST_FULL_SNAPSHOTS=1  snapshots copy all of RAM instead of copy-on-write
//                            (Rollback/Cow.h), for comparison.
//   ORCA_TEST_NO_AFP=1       an ARM CPU with FEAT_AFP (M4 and later) behaves as one without:
//                            FPCR.AH is never set and the JIT takes its no-AFP paths. Read at CPU
//                            detection (Common/ArmCPUDetect.cpp), so it applies outside sessions
//                            too; on x86-64 it only marks the key.
//   ORCA_TEST_CPUCORE=N      run CPU core N instead of the JIT: 0 interpreter, 5 cached interpreter
// Scripted pads, including the stdio test driver before its first snapshot arrives.
bool HarnessInputActive();
bool TestSkipRender();
std::optional<int> TestNetDelayMs();
int TestNetJitterMs();
// PODRACE_FAST_LOADS=1: the disc drive answers at once (HW/DVD/DVDInterface.cpp), and
// <game>.fastloads.patches, .quickloads.patches and .quietloads.patches apply.
bool FastLoads();
int TestSnapshotEvery();  // 0: unset
bool TestFullSnapshots();
bool TestNoAfp();
std::optional<PowerPC::CPUCore> TestCpuCore();
// YG_DUAL_CORE=1: a session runs dual core instead of single core. False outside a session. It is
// next-gen deterministic dual core: the video thread never changes emulated state (see
// FifoManager::DualCoreNG).
bool SessionDualCore();
// ORCA_SHADER_WAIT_S: how long the app lets a session's boot wait for shaders, in seconds (60-900).
// Set by an app that keeps a boot alive while `orca shaders` lines arrive; otherwise the boot waits
// at most 60 s.
std::optional<int> ShaderWaitLimitS();
bool TestOverridesActive();

// Loads a game's profile; nullopt and a reason when there is none, the revision differs or a line
// is malformed.
std::optional<Profile> LoadProfile(const std::string& game_id, u16 revision, std::string* error);
// The same, from another Sys folder (with trailing slash; tests read the source tree's).
std::optional<Profile> LoadProfileFrom(const std::string& sys_directory, const std::string& game_id,
                                       u16 revision, std::string* error);

// The running session's profile, set at boot; null outside a session. The rollback core reads the
// frame boundary from it.
void SetActiveProfile(std::optional<Profile> profile);
const Profile* ActiveProfile();
// A config layer forcing the universal session settings plus the profile's. Uses the Netplay layer
// type: Orca never runs Dolphin's own netplay, and refuses to start a session while it does.
std::unique_ptr<Config::ConfigLayerLoader> GenerateConfigLoader(const Profile& profile);

// The SRAM every session boots with (Dolphin's built-in default), instead of each player's own.
const Sram* SessionSram();

// After every other boot-time config change: an error if anything outranks a forced setting, or
// if the shader settings (the player's, see below) are outside what a session allows.
std::optional<std::string> VerifyForcedSettings(const Profile& profile);

// One line naming the effective values of the main forced settings, for the boot log.
std::string DescribeForcedSettings(const Profile& profile);

// Graphics settings are the player's (the app passes them with -C), except the few the universal
// list forces: see ORCA.md, "Graphics". Two have a range a session allows. The shader compilation
// mode must be one of the asynchronous ones (AsyncUber or AsyncSkip): the others compile on the
// emulation thread, which stalls the other player. The compile thread count is -1 (Dolphin's
// Auto) or 1 to 4: never 0 (the emulation thread). ForcedConfigLoader pins the player's value for
// the run, or AsyncUber or -1 in place of one outside the range or of none, and
// VerifyForcedSettings checks the effective values.
bool SessionShaderModeAllowed(ShaderCompilationMode mode);
bool SessionShaderThreadsAllowed(int threads);
// Every setting the universal list forces, for tests and the `gfx` command's check.
std::vector<Config::Location> UniversalForcedLocations();
// One line naming the graphics settings in use, for the boot log.
std::string DescribeGraphics();
}  // namespace Orca
