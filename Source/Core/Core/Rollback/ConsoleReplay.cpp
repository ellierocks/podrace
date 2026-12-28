// SPDX-License-Identifier: GPL-2.0-or-later
#include "Core/Rollback/ConsoleReplay.h"

#include <algorithm>
#include <atomic>
#include <cstring>
#include <fmt/format.h>

#include "Common/Hash.h"
#include "Common/Logging/Log.h"
#include "Common/Swap.h"
#include "Core/HW/GCMemcard/GCMemcard.h"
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

u16 ConsoleReplay::ClampCardMbits(u16 mbits)
{
  constexpr std::array<u16, 6> valid = {
      Memcard::MBIT_SIZE_MEMORY_CARD_59,   Memcard::MBIT_SIZE_MEMORY_CARD_123,
      Memcard::MBIT_SIZE_MEMORY_CARD_251,  Memcard::MBIT_SIZE_MEMORY_CARD_507,
      Memcard::MBIT_SIZE_MEMORY_CARD_1019, Memcard::MBIT_SIZE_MEMORY_CARD_2043,
  };
  for (const u16 size : valid)
  {
    if (mbits <= size)
      return size;
  }
  return valid.back();
}

std::optional<ConsoleReplay::StartingSave>
ConsoleReplay::ParseStartingSave(std::span<const u8> payload)
{
  if (payload.size() < 4)
    return std::nullopt;
  const u16 card_mbits = static_cast<u16>(payload[0]) | (static_cast<u16>(payload[1]) << 8);
  const u16 flags = static_cast<u16>(payload[2]) | (static_cast<u16>(payload[3]) << 8);
  if (flags != 0)
    return std::nullopt;
  StartingSave out;
  out.card_mbits = card_mbits;
  size_t off = 4;
  if (card_mbits == 0)
  {
    if (off != payload.size())
      return std::nullopt;
    return out;
  }
  const u16 max_blocks =
      static_cast<u16>(Memcard::MbitToFreeBlocks(Memcard::MBIT_SIZE_MEMORY_CARD_2043));
  while (off < payload.size())
  {
    if (out.files.size() >= Memcard::DIRLEN || payload.size() - off < Memcard::DENTRY_SIZE)
      return std::nullopt;
    StartingSave::File file;
    std::memcpy(file.dentry.data(), payload.data() + off, Memcard::DENTRY_SIZE);
    off += Memcard::DENTRY_SIZE;
    if (std::memcmp(file.dentry.data(), "GL5E", 4) != 0)
      return std::nullopt;
    const u16 block_count = Common::swap16(file.dentry.data() + 0x38);
    if (block_count == 0 || block_count > max_blocks)
      return std::nullopt;
    const size_t data_bytes = static_cast<size_t>(block_count) * Memcard::BLOCK_SIZE;
    if (payload.size() - off < data_bytes)
      return std::nullopt;
    file.data.assign(payload.data() + off, payload.data() + off + data_bytes);
    off += data_bytes;
    out.files.push_back(std::move(file));
  }
  return out;
}

bool ConsoleReplay::SetStartingSave(std::span<const u8> payload)
{
  auto parsed = ParseStartingSave(payload);
  if (!parsed)
    return false;
  m_starting_save = std::move(*parsed);
  return true;
}

bool ConsoleReplay::Append(std::span<const u8> sector, size_t frames)
{
  const auto word = [&](size_t p) { return Common::swap32(sector.data() + p); };
  if (sector.size() != 512 || word(0) != 0x50414431 || !word(4) || (m_run && word(4) != m_run) ||
      word(8) != m_samples.size() || word(12) != m_length || word(496) == 0 || word(496) > 250 ||
      frames != size_t(m_length) + word(496) || sector[44] == 0 || !(sector[47] & 2) ||
      word(508) != Common::ComputeCRC32(sector.data(), 508))
  {
    return false;
  }
  // The events of one block, as in Tools/podrace/dol/journal.h.
  constexpr size_t END = 496;
  std::array<u8, 31> step{};
  std::vector<Event> events;
  bool loading = false;
  size_t at = 48;
  for (size_t i = 0; i < sector[44]; ++i)
  {
    if (at + 5 > END)
      return false;
    const u32 offset = sector[at];
    const u32 mask = word(at + 1);
    at += mask >> 31 ? 9 : 5;
    for (size_t lane = 0; lane < step.size(); ++lane)
    {
      if (!(mask >> lane & 1))
        continue;
      if (at >= END)
        return false;
      step[lane] = sector[at++];
    }
    if (!i)
      loading = step[0] == step[1];  // The game still asks for the level it is in.
    const u32 frame = m_length + offset;
    if (at > END || frame >= frames || (i ? frame <= events.back().frame : mask != 0xffffffff || offset))
      return false;
    events.push_back({frame, step[2], step[3], static_cast<u16>(step[20] << 8 | step[21]), step[22],
                      Common::swap64(step.data() + 23)});
  }
  m_events.insert(m_events.end(), events.begin(), events.end());
  m_samples.push_back(
      {m_length,
       {word(20), word(28), word(32), word(36), word(500), word(504), sector[24], sector[25]},
       loading});
  m_run = word(4);
  m_title_movies = !(sector[47] & 4);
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
constexpr u32 MODEL_READY = 0x80002e8c;   // a streamed character's model may appear
constexpr u32 ANIMATIONS = 0x80002e94;    // the newest texture animation, see below
constexpr u32 CUTSCENE = 0x80002e90;      // a waiting cutscene may start
constexpr u32 CUTSCENE_STUB = 0x80002e00;
constexpr u32 CUTSCENE_READY = 0x8011d968;
constexpr u32 RESET_START = 0x80038610;
constexpr u32 RESET_STATE = 0x804080f8;
constexpr u32 RESET_POLL = 0x80009e04;
constexpr u32 PUSHES = 0x80002e98;  // which characters may be pushed aside
constexpr u32 PUSHES_STUB = 0x80002e10;
constexpr u32 LAG_CAP = 0x800a1558;
constexpr u32 CARD = 0x80002ea0;  // what the memory card does after the next step
constexpr u32 CARD_STUB = 0x80002ec0;
constexpr u32 CARD_STEP = 0x800427b4;
constexpr u32 MOVIE_STUB = 0x80002f20;
constexpr u32 PLAY_MOVIE = 0x8010ca18;
constexpr u32 ROOM_STUB = 0x80002dc0;
constexpr u32 ROOM_CANCELLED = 0x80002e4c;
constexpr u32 ROOM_LOADED = 0x800cb8bc;
constexpr u32 REMOVE_STUB = 0x80002f88;
constexpr u32 REMOVE_ANIMATION = 0x80015e58;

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
  // Each condition ends by skipping the wait.
  using Condition = std::array<u32, 6>;
  static constexpr Condition job = {
      0x60000000,
      0x3d208000,  // lis r9,0x8000
      0x81492e80,  // lwz r10,HELD_JOB
      0x816dabe4,  // lwz r11,the running job
      0x7c0a5800,  // cmpw r10,r11
      0x40820020,  // bne resume
  };
  static constexpr Condition model = {
      0x60000000,
      0x3d208000,  // lis r9,0x8000
      0x814d963c,  // lwz r10,the character streamed in, or -1
      0x81692e8c,  // lwz r11,MODEL_READY
      0x7d4a5b79,  // or. r10,r10,r11
      0x41800020,  // blt resume
  };
  static constexpr Condition animations = {
      0x3d208000,  // lis r9,0x8000
      0x81492e94,  // lwz r10,ANIMATIONS
      0x816d81b4,  // lwz r11,the newest texture animation
      0x556be43e,  // rlwinm r11,r11,28,16,31
      0x7c0a5800,  // cmpw r10,r11
      0x40820020,  // bne resume
  };
  struct Site
  {
    u32 hook, original;
    const Condition& held;
  };
  static constexpr Site sites[] = {
      {0x8009d490, 0x812dabe4, job},  // any job, before its done()
      {0x8009cfc4, 0x3800ffff, job},  // a level is loaded
      {0x800ca488, 0x38000001, job},  // a crawl is ready
      {0x800ac8a8, 0x812d963c, job},  // a streamed character is loaded
      {0x80092d94, 0xb2bc0000, model},
      {0x8002b1f4, 0x807b0074, animations},
      {0x80028694, 0x812da924, animations},
  };
  u32 stub = STUBS;
  for (const auto& [hook, original, held] : sites)
  {
    if (mem.Read_U32(hook) == original)
    {
      PutCode(system, stub, held);
      const u32 wait = stub + 24;
      PutCode(system, wait,
              std::array{0x3d208000u,  // lis r9,0x8000
                         0x81492e84u,  // lwz r10,RETRACES_LEFT
                         0x354affffu,  // addic. r10,r10,-1
                         0x40810010u,  // ble resume
                         0x91492e84u,  // stw r10,RETRACES_LEFT
                         Branch(wait + 20, 0x8016c918) | 1,  // bl VIWaitForRetrace
                         Branch(wait + 24, stub),
                         original,  // resume
                         Branch(wait + 32, hook + 4)});
      PutCode(system, hook, std::array{Branch(hook, stub)});
    }
    stub += 64;
  }
  // The game reads which overlapping characters may be pushed aside from a list on its stack that it
  // never fills in. Fill it with what the console's stack held. Both callers have saved LR, need r1, r4
  // and r9 kept, and want the list in r6.
  if (mem.Read_U32(0x80129c48) == 0x80c10430 && mem.Read_U32(0x80129c68) == 0x80c10430)
  {
    PutCode(system, PUSHES_STUB,
            std::array{0x80c10430u,   // lwz r6,1072(r1)
                       0x2c040000u,   // cmpwi r4,0
                       0x4c810020u,   // blelr
                       0x7c8903a6u,   // mtctr r4
                       0x3d408000u,   // lis r10,0x8000
                       0x810a2e98u,   // lwz r8,PUSHES
                       0x80ea2e9cu,   // lwz r7,PUSHES + 4
                       0x3946fffcu,   // addi r10,r6,-4
                       0x54e007feu,   // clrlwi r0,r7,31
                       0x940a0004u,   // stwu r0,4(r10)
                       0x54e7f87eu,   // srwi r7,r7,1
                       0x5107f800u,   // rlwimi r7,r8,31,0,0
                       0x5508f87eu,   // srwi r8,r8,1
                       0x4200ffecu,   // bdnz
                       0x4e800020u}); // blr
    for (const u32 hook : {0x80129c48u, 0x80129c68u})
      PutCode(system, hook, std::array{Branch(hook, PUSHES_STUB) | 1});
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

// A job that replaces a level or a character first removes the old texture animations, some of
// which draw random numbers. Before the loader's thread removes the newest one, wait for the step
// in which another became the newest on the console.
void InstallRemovalHold(Core::System& system)
{
  if (system.GetMemory().Read_U32(REMOVE_ANIMATION) != 0x812d80dc)
    return;
  constexpr u32 wait = REMOVE_STUB + 28;
  constexpr u32 resume = REMOVE_STUB + 96;
  PutCode(system, REMOVE_STUB,
          std::array{0x7c7f1b78u,  // mr r31,r3 (saved by now)
                     0x3d208000u,  // lis r9,0x8000
                     0x814900e4u,  // lwz r10,the current thread
                     0x3d60802du,  // lis r11,the loader's thread
                     0x616b56f8u,  // ori r11,r11,the loader's thread
                     0x7c0a5800u,  // cmpw r10,r11
                     0x40820048u,  // bne resume
                     0x814d81b4u,  // wait: lwz r10,the newest one's entry
                     0x2c0a0000u,  // cmpwi r10,0
                     0x4182003cu,  // beq resume
                     0x816a0000u,  // lwz r11,0(r10)
                     0x7c0bf800u,  // cmpw r11,r31
                     0x40820030u,  // bne resume
                     0x3d208000u,  // lis r9,0x8000
                     0x81692e94u,  // lwz r11,ANIMATIONS
                     0x554ae43eu,  // rlwinm r10,r10,28,16,31
                     0x7c0a5800u,  // cmpw r10,r11
                     0x4082001cu,  // bne resume
                     0x81492e84u,  // lwz r10,RETRACES_LEFT
                     0x354affffu,  // addic. r10,r10,-1
                     0x40810010u,  // ble resume
                     0x91492e84u,  // stw r10,RETRACES_LEFT
                     Branch(REMOVE_STUB + 88, 0x8016c918) | 1,  // bl VIWaitForRetrace
                     Branch(REMOVE_STUB + 92, wait),
                     0x7fe3fb78u,  // resume: mr r3,r31
                     0x812d80dcu,  // lwz r9,the function that locks the list
                     Branch(resume + 8, REMOVE_ANIMATION + 4)});
  PutCode(system, REMOVE_ANIMATION, std::array{Branch(REMOVE_ANIMATION, REMOVE_STUB)});
}

// The game loads the next room as a player nears its door, and cancels that if they turn back. The
// loader looks for that between files, and then frees the room itself. Playback has read them all by
// then, so keep looking until the step in which the console's loader was done.
void InstallRoomHold(Core::System& system)
{
  if (system.GetMemory().Read_U32(ROOM_LOADED) != 0x38000001)
    return;
  PutCode(system, ROOM_CANCELLED, std::array{Branch(ROOM_CANCELLED, ROOM_LOADED + 12)});
  constexpr u32 resume = ROOM_STUB + 56;
  PutCode(system, ROOM_STUB,
          std::array{0x3d208000u,  // lis r9,0x8000
                     0x81492e80u,  // lwz r10,HELD_JOB
                     0x816dabe4u,  // lwz r11,the running job
                     0x7c0a5800u,  // cmpw r10,r11
                     0x40820028u,  // bne resume
                     0x800db5b0u,  // lwz r0,the load is cancelled
                     0x2c000000u,  // cmpwi r0,0
                     0x40820000u | (ROOM_CANCELLED - (ROOM_STUB + 28)),  // bne
                     0x81492e84u,                                        // lwz r10,RETRACES_LEFT
                     0x354affffu,                                        // addic. r10,r10,-1
                     0x40810010u,                                        // ble resume
                     0x91492e84u,                                        // stw r10,RETRACES_LEFT
                     Branch(ROOM_STUB + 48, 0x8016c918) | 1,             // bl VIWaitForRetrace
                     Branch(ROOM_STUB + 52, ROOM_STUB),
                     0x38000001u,  // resume: li r0,1
                     Branch(resume + 4, ROOM_LOADED + 4)});
  PutCode(system, ROOM_LOADED, std::array{Branch(ROOM_LOADED, ROOM_STUB)});
}

// The game takes a save, a load or a check of the memory card one state at a time, and waits in some of
// them for the card. A console's card takes its own time, above all to write, so leave a state only in
// the step the console did. The states above 20 are errors, which stay as they are.
void InstallCardHold(Core::System& system)
{
  if (system.GetMemory().Read_U32(CARD_STEP) != 0x800da9f4)
    return;
  constexpr u32 resume = CARD_STUB + 80;
  const auto skip = [](u32 branch, u32 from) { return branch | (resume - (CARD_STUB + from)); };
  PutCode(system, CARD_STUB,
          std::array{0x3d208000u,            // lis r9,0x8000
                     0x800da9f4u,            // lwz r0,the state
                     0x81692ea0u,            // lwz r11,CARD
                     0x28000014u,            // cmplwi r0,20
                     skip(0x41810000, 16),   // bgt resume
                     0x7c005800u,            // cmpw r0,r11
                     0x4082000cu,            // bne 1f
                     0x3800000bu,            // li r0,11 (ready, which does nothing)
                     Branch(CARD_STUB + 32, resume),
                     0x2c000002u,            // 1: cmpwi r0,2
                     skip(0x40810000, 40),   // ble resume
                     0x814daa04u,            // lwz r10,the card's answer is in
                     0x2c0a0000u,            // cmpwi r10,0
                     skip(0x40820000, 52),   // bne resume
                     0x81492e84u,            // lwz r10,RETRACES_LEFT
                     0x354affffu,            // addic. r10,r10,-1
                     skip(0x40810000, 64),   // ble resume
                     0x91492e84u,            // stw r10,RETRACES_LEFT
                     Branch(CARD_STUB + 72, 0x8016c918) | 1,  // bl VIWaitForRetrace
                     Branch(CARD_STUB + 76, CARD_STUB),
                     Branch(resume, CARD_STEP + 4)});
  PutCode(system, CARD_STEP, std::array{Branch(CARD_STEP, CARD_STUB)});
}

// Podrace's patches make the title screen's movie return at once. On a console it played, and then
// the game drew two frames, which are two of the recording's steps. Do what the game does around
// the movie, without the movie.
void InstallMovieSteps(Core::System& system)
{
  constexpr u32 draw_frames = 0x800a1c70;
  const auto call = [](u32 word, u32 to) { return Branch(MOVIE_STUB + 4 * word, to) | 1; };
  for (const u32 site : {0x800a0ae0u, 0x800a116cu, 0x800b0f70u, 0x800b32a0u})
  {
    if (system.GetMemory().Read_U32(site) != (Branch(site, PLAY_MOVIE) | 1))
      continue;
    PutCode(
        system, MOVIE_STUB,
        std::array{0x9421fff0u,            // stwu r1,-16(r1)
                   0x7c0802a6u,            // mflr r0
                   0x93e1000cu,            // stw r31,12(r1)
                   0x90010014u,            // stw r0,20(r1)
                   0x38000000u,            // li r0,0
                   0x900db80cu,            // stw r0,a button skipped the movie
                   0x800d8ca8u,            // lwz r0,the game has no sound
                   0x2c000000u,            // cmpwi r0,0
                   0x4082000cu,            // bne 1f
                   call(9, 0x80044d20),    // bl (stops the sounds)
                   call(10, 0x80044d4c),   // bl (stops the music)
                   0x800d9458u,            // 1: lwz r0,the length of one frame
                   0x900d945cu,            // stw r0,the length of this step
                   0x83ed9490u,            // lwz r31,a loading screen is up
                   0x38600001u,            // li r3,1
                   call(15, draw_frames),  // clears the loading screen's flag
                   0x93ed9490u,            // stw r31,a loading screen is up
                   call(17, 0x800a1bd4),   // bl (reads the buttons, as in each frame of the movie)
                   0x38600001u,            // li r3,1
                   call(19, draw_frames),
                   0x80010014u,    // lwz r0,20(r1)
                   0x83e1000cu,    // lwz r31,12(r1)
                   0x7c0803a6u,    // mtlr r0
                   0x38210010u,    // addi r1,r1,16
                   0x4e800020u});  // blr
    PutCode(system, site, std::array{Branch(site, MOVIE_STUB) | 1});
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
  const auto& now = *(it - 1);
  const auto& next = it != m_events.end() && it->frame == frame + 1 ? *it : now;
  InstallHolds(system);
  InstallRemovalHold(system);
  InstallRoomHold(system);
  InstallCardHold(system);
  if (m_title_movies)
    InstallMovieSteps(system);
  mem.Write_U32(next.card, CARD);
  const bool busy = next.load & 1;
  mem.Write_U32(0x802d5d94 + 1048 * (busy ? (next.load >> 2) & 15 : 16), HELD_JOB);
  // The next step's newest animation: one the loader may not add to. No animation is all ones.
  mem.Write_U32(busy ? next.animations : 0xffffffff, ANIMATIONS);
  // Negative lets it through (see the condition's or).
  mem.Write_U32(busy && !(next.timing & 8) ? 0 : 0x80000000, MODEL_READY);
  mem.Write_U32(static_cast<u32>(next.pushes >> 32), PUSHES);
  mem.Write_U32(static_cast<u32>(next.pushes), PUSHES + 4);
  // A cutscene starts once its music has come in from the disc.
  if (mem.Read_U32(CUTSCENE_READY) == 0x2c030000)
  {
    PutCode(system, CUTSCENE_STUB,
            std::array{0x3c608000u,  // lis r3,0x8000
                       0x80632e90u,  // lwz r3,CUTSCENE
                       0x2c030000u, Branch(CUTSCENE_STUB + 12, CUTSCENE_READY + 4)});
    PutCode(system, CUTSCENE_READY, std::array{Branch(CUTSCENE_READY, CUTSCENE_STUB)});
  }
  mem.Write_U32(next.timing >> 7 ? 0 : 1, CUTSCENE);
  // Two seconds without a step means the game waits for the loader itself.
  mem.Write_U32(120, RETRACES_LEFT);
  // A timer interrupt looks at the reset button, so which step a reset starts in is chance. Only the
  // console's own step counts, and the fade and the reboot follow from there.
  if (mem.Read_U32(RESET_START) == 0x912d86b8)
    PutCode(system, RESET_START, std::array{0x60000000u});
  if (((next.timing >> 4) & 7) && !((now.timing >> 4) & 7) && mem.Read_U32(RESET_STATE) == 0)
    mem.Write_U32(1, RESET_STATE);
  // The fade also advances on every poll of a disc read, so on the console it ended as soon as the
  // music's next read came. It reboots in the console's step instead.
  const bool reboots = ((now.timing >> 4) & 7) && !((next.timing >> 4) & 7);
  if (reboots)
    mem.Write_U32(3, RESET_STATE);
  const u32 fade = Branch(RESET_POLL, 0x80038210) | 1;
  const u32 poll = reboots ? fade : 0x60000000;
  if (const u32 code = mem.Read_U32(RESET_POLL); code != poll && (code == fade || code == 0x60000000))
    PutCode(system, RESET_POLL, std::array{poll});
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
    // Behind a loading screen, the loader is still making the characters.
    if (i >= 4 && sample->loading)
      break;
    // Before the first level the loader clears a bit of the seed, at a point the drive decides. The
    // game sets it again before it uses it.
    if (actual[i] == sample->values[i] || (i == 3 && actual[0] == 0xffffffff))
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
