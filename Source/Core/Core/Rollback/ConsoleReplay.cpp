// SPDX-License-Identifier: GPL-2.0-or-later
#include "Core/Rollback/ConsoleReplay.h"

#include <algorithm>
#include <atomic>
#include <fmt/format.h>

#include "Common/Hash.h"
#include "Common/Logging/Log.h"
#include "Common/Swap.h"
#include "Core/HW/Memmap.h"
#include "Core/Orca/Games/Lsw1/Nameplates.h"
#include "Core/Orca/Profile.h"
#include "Core/PowerPC/JitInterface.h"
#include "Core/System.h"

namespace Rollback
{
static std::atomic<bool> s_playing{false};

bool ConsoleReplay::Playing()
{
  return s_playing.load(std::memory_order_relaxed);
}

void ConsoleReplay::SetPlaying(bool playing)
{
  s_playing.store(playing, std::memory_order_relaxed);
}

bool ConsoleReplay::Append(std::span<const u8> sector, size_t frames)
{
  const auto word = [&](size_t p) { return Common::swap32(sector.data() + p); };
  if (sector.size() != 512 || word(0) != 0x50414431 || !word(4) || (m_run && word(4) != m_run) ||
      word(8) != m_samples.size() || word(12) != m_length || word(496) == 0 || word(496) > 1024 ||
      frames != size_t(m_length) + word(496) || sector[44] == 0 || sector[44] > 16 ||
      word(48) != m_length || word(508) != Common::ComputeCRC32(sector.data(), 508))
    return false;
  for (size_t i = 0; i < sector[44]; ++i)
  {
    const size_t at = 48 + 28 * i;
    if (word(at) >= frames || (i && word(at) <= word(at - 28)))
      return false;
  }
  if (sector[47] & 2)
  {
    for (size_t i = 0; i < sector[44]; ++i)
    {
      const size_t at = 48 + 28 * i;
      m_events.push_back({word(at), sector[at + 10], sector[at + 11]});
    }
  }
  m_samples.push_back(
      {m_length,
       {word(20), word(28), word(32), word(36), word(500), word(504), sector[24], sector[25]}});
  m_run = word(4);
  m_length = static_cast<u32>(frames);
  return true;
}

namespace
{
bool IsGame()
{
  const auto* profile = Orca::ActiveProfile();
  return profile && profile->game_id == Orca::UX::Lsw1::GAME_ID;
}

// Low memory the game never uses, below the first page it does.
constexpr u32 STUBS = 0x80002c00;
constexpr u32 HELD_JOB = 0x80002e80;      // the loader's job that may not finish yet
constexpr u32 RETRACES_LEFT = 0x80002e84; // before a held loader goes on anyway
constexpr u32 LAG = 0x80002e88;
constexpr u32 HOLD_MODEL = 0x80002e8c;    // a streamed character's model may not appear yet
constexpr u32 RESET_START = 0x80038610;
constexpr u32 RESET_STATE = 0x804080f8;
constexpr u32 LAG_CAP = 0x800a1558;

void PutCode(Core::System& system, u32 at, std::span<const u32> code)
{
  for (size_t i = 0; i < code.size(); ++i)
    system.GetMemory().Write_U32(code[i], at + static_cast<u32>(4 * i));
  system.GetJitInterface().InvalidateICache(at, static_cast<u32>(4 * code.size()), true);
}

constexpr u32 Branch(u32 from, u32 to)
{
  return 0x48000000u | ((to - from) & 0x03fffffc);
}

// The game loads on a second thread. Playback's drive answers at once, so a load is ready early, and
// this thread waits where it would tell the game, until the step the console's did. Each place has
// already saved LR, and needs none of r0, r9 to r11 and cr0 after it. Nothing from the file is ever
// code or an address.
void InstallHolds(Core::System& system)
{
  auto& mem = system.GetMemory();
  struct Site
  {
    u32 hook, original;
    bool model;
  };
  constexpr Site sites[] = {
      {0x8009d490, 0x812dabe4, false},  // any job, before its done()
      {0x8009cfc4, 0x3800ffff, false},  // a level is loaded
      {0x800ca488, 0x38000001, false},  // a crawl is ready
      {0x800ac8a8, 0x812d963c, false},  // a streamed character is loaded
      {0x80092d94, 0xb2bc0000, true},   // its model goes into the table, before that
  };
  u32 stub = STUBS;
  for (const auto& [hook, original, model] : sites)
  {
    if (mem.Read_U32(hook) == original)
    {
      const u32 code[] = {
          0x3d208000,                                    // lis r9,0x8000
          model ? 0x814d963cu : 0x81492e80u,             // lwz r10,streaming / HELD_JOB
          model ? 0x81692e8cu : 0x816dabe4u,             // lwz r11,HOLD_MODEL / the running job
          model ? 0x7d4a5b79u : 0x7c0a5800u,             // or. r10,r10,r11 / cmpw r10,r11
          model ? 0x4180001cu : 0x4082001cu,             // blt / bne resume
          0x81492e84,                                    // lwz r10,RETRACES_LEFT
          0x354affff,                                    // addic. r10,r10,-1
          0x40810010,                                    // ble resume
          0x91492e84,                                    // stw r10,RETRACES_LEFT
          Branch(stub + 36, 0x8016c918) | 1,             // bl VIWaitForRetrace
          Branch(stub + 40, stub),
          original,
          Branch(stub + 48, hook + 4),
      };
      PutCode(system, stub, code);
      PutCode(system, hook, std::array{Branch(hook, stub)});
    }
    stub += 64;
  }
  // The main loop counts the retraces its last frame took, caps the count at 2 and makes the next
  // step that much longer. Give it the console's count there.
  if (mem.Read_U32(LAG_CAP) == 0x800d9570)
  {
    PutCode(system, LAG_CAP,
            std::array{0x3d208000u,    // lis r9,0x8000
                       0x80092e88u,    // lwz r0,LAG
                       0x60000000u, 0x60000000u});
  }
}
}  // namespace

void ConsoleReplay::Apply(Core::System& system, u32 frame)
{
  auto it = std::upper_bound(m_events.begin(), m_events.end(), frame,
                             [](u32 f, const Event& e) { return f < e.frame; });
  if (it == m_events.begin() || !IsGame())
    return;
  auto& mem = system.GetMemory();
  if (std::getenv("PODRACE_TRACE_PC"))
    mem.Write_U32(frame + 1, 0x80002798);
  const auto& now = *(it - 1);
  const auto& next = it != m_events.end() && it->frame == frame + 1 ? *it : now;
  InstallHolds(system);
  const bool busy = next.load & 1;
  mem.Write_U32(0x802d5d94 + 1048 * (busy ? (next.load >> 2) & 15 : 16), HELD_JOB);
  // Negative lets the model through (see the stub's or).
  mem.Write_U32(busy && !(next.timing & 8) ? 0 : 0x80000000, HOLD_MODEL);
  // Two seconds without a step means the game waits for the loader itself.
  mem.Write_U32(120, RETRACES_LEFT);
  // A timer interrupt looks at the reset button, so which step a reset starts in is chance. Only the
  // console's own step counts, and the fade and the reboot follow from there.
  if (mem.Read_U32(RESET_START) == 0x912d86b8)
    PutCode(system, RESET_START, std::array{0x60000000u});
  if ((next.timing >> 4) && !(now.timing >> 4) && mem.Read_U32(RESET_STATE) == 0)
    mem.Write_U32(1, RESET_STATE);
  // The game counts just before this boundary and caps just after it.
  mem.Write_U32(now.load >> 6, LAG);
  mem.Write_U32((now.timing >> 1) & 3, 0x8040a3f0);
}

ConsoleReplay::Sampled ConsoleReplay::Check(Core::System& system, u32 frame, std::string* why)
{
  const auto sample = std::lower_bound(m_samples.begin(), m_samples.end(), frame,
                                       [](const Sample& s, u32 f) { return s.frame < f; });
  if (sample == m_samples.end() || sample->frame != frame)
    return Sampled::Nothing;
  auto& mem = system.GetMemory();
  const auto read = [&](u32 addr) { return mem.Read_U32(addr); };
  std::array<u32, 8> actual = {
      read(0x804093ac), read(0x80407b40), read(0x80407b48), read(0x80409134), 0, 0, 255, 255};
  for (u32 i = 0; i < 2; ++i)
  {
    const u32 obj = read(0x801d5338 + 4 * i);
    if (obj < 0x80003100 || obj > 0x817ff000 || (obj & 3))
      continue;
    actual[4 + i] = read(obj + 0x6c) ^ read(obj + 0x70) ^ read(obj + 0x74);
    const u32 owner = read(obj + 0xeec);
    if (owner >= 0x80003100 && owner <= 0x817ff800 && !(owner & 3))
      actual[6 + i] = mem.Read_U8(owner + 0x7d7);
  }
  constexpr const char* labels[] = {"level",       "NuRandInt",   "NuRand",    "seed",
                                    "P1 position", "P2 position", "P1 hearts", "P2 hearts"};
  for (size_t i = 0; i < actual.size(); ++i)
  {
    if (actual[i] == sample->values[i])
      continue;
    *why = fmt::format("differs from the console at frame {}: {} {:08x} here, {:08x} there", frame,
                       labels[i], actual[i], sample->values[i]);
    NOTICE_LOG_FMT(ROLLBACK, "Console: {}", *why);
    if (Differs())
      return Sampled::Nothing;
    m_difference = *why;
    return Sampled::FirstDifference;
  }
  return Sampled::Match;
}
}  // namespace Rollback
