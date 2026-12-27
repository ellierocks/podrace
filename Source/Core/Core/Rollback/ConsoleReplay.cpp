// SPDX-License-Identifier: GPL-2.0-or-later
#include "Core/Rollback/ConsoleReplay.h"

#include <algorithm>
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
// The first three jobs signal completion in done(). Later jobs publish a
// flag inside run() before returning. Yield there until the recorded swap.
// These four sites have already saved LR and reload all volatile registers
// they need after the wait. No code or addresses come from the recording.
void Schedule(Core::System& system, u32 job)
{
  auto& mem = system.GetMemory();
  constexpr auto branch = [](u32 from, u32 to) { return 0x48000000u | ((to - from) & 0x03fffffc); };
  struct Site
  {
    u32 hook, original;
  };
  constexpr Site sites[] = {
      {0x8009d490, 0x812dabe4},  // worker before done()
      {0x8009cfc4, 0x3800ffff},  // level loaded
      {0x800ca488, 0x38000001},  // crawl ready
      {0x800ac8a8, 0x812d963c},  // streamed character loaded
  };
  u32 stub = 0x80002c00;
  for (const auto& [hook, original] : sites)
  {
    if (mem.Read_U32(hook) == original)
    {
      const u32 code[] = {0x3d208000,  // lis r9,0x8000
                          0x81492e80,  // lwz r10,0x2e80(r9)   outstanding job pointer
                          0x816dabe4,  // lwz r11,lbl_8040A624
                          0x7c0a5800,  // cmpw r10,r11
                          0x4082001c,  // bne resume
                          0x81492e84,  // lwz r10,0x2e84(r9)
                          0x354affff,  // addic. r10,r10,-1
                          0x40810010,  // ble resume if no swaps for eight retraces
                          0x91492e84,  // stw r10,0x2e84(r9)
                          branch(stub + 36, 0x8016c918) | 1,  // bl VIWaitForRetrace
                          branch(stub + 40, stub),
                          original,
                          branch(stub + 48, hook + 4)};
      for (size_t i = 0; i < std::size(code); ++i)
        mem.Write_U32(code[i], stub + static_cast<u32>(4 * i));
      mem.Write_U32(branch(hook, stub), hook);
      system.GetJitInterface().InvalidateICache(stub, sizeof(code), true);
      system.GetJitInterface().InvalidateICache(hook, 4, true);
    }
    stub += 64;
  }
  mem.Write_U32(0x802d5d94 + 1048 * job, 0x80002e80);
  mem.Write_U32(8, 0x80002e84);
}
}  // namespace

void ConsoleReplay::OnBoundary(Core::System& system, u32 frame)
{
  if (Empty())
    return;
  const auto* profile = Orca::ActiveProfile();
  if (!profile || profile->game_id != Orca::UX::Lsw1::GAME_ID)
  {
    m_difference = "Unsupported console game";
    return;
  }
  auto& mem = system.GetMemory();
  if (!m_events.empty())
  {
    auto it = std::upper_bound(m_events.begin(), m_events.end(), frame,
                               [](u32 f, const Event& e) { return f < e.frame; });
    if (it != m_events.begin())
    {
      const auto& now = *(it - 1);
      const auto& next = it != m_events.end() && it->frame == frame + 1 ? *it : now;
      Schedule(system, (next.load & 1) ? (next.load >> 2) & 15 : 16);
      mem.Write_U32(now.load >> 6, 0x80408fb0);
      mem.Write_U32((now.timing >> 1) & 3, 0x8040a3f0);
    }
  }
  const auto sample = std::lower_bound(m_samples.begin(), m_samples.end(), frame,
                                       [](const Sample& s, u32 f) { return s.frame < f; });
  if (sample == m_samples.end() || sample->frame != frame)
    return;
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
    const auto why = fmt::format("Console mismatch at frame {} in {} (expected {:08x}, got {:08x})",
                                 frame, labels[i], sample->values[i], actual[i]);
    if (m_difference.empty())
      m_difference = why;
    NOTICE_LOG_FMT(ROLLBACK, "{}", why);
    return;
  }
  ++m_matched;
}

std::string ConsoleReplay::Result(bool seeked) const
{
  if (!m_difference.empty())
    return m_difference;
  if (seeked || m_matched != m_samples.size())
    return "Console playback incomplete or seeked, unverified";
  return fmt::format("Console samples matched ({})", m_matched);
}
}  // namespace Rollback
