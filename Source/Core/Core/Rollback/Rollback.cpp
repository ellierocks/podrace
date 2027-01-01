// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/Rollback.h"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstring>
#include <optional>
#include <span>
#include <tuple>
#include <unordered_set>

#include <xxh3.h>

#if defined(_M_X86_64) || defined(__x86_64__)
#include <xmmintrin.h>
#elif defined(_MSC_VER) && (defined(_M_ARM64) || defined(_M_ARM64EC))
#include <intrin.h>
#endif

#include "Common/ChunkFile.h"
#include "Common/Config/Config.h"
#include "Common/FPURoundMode.h"
#include "Common/Logging/Log.h"
#include "Core/Config/MainSettings.h"
#include "Core/CoreTiming.h"
#include "Core/HW/DSP.h"
#include "Core/HW/EXI/EXI_DeviceMemoryCard.h"
#include "Core/HW/GCPad.h"
#include "Core/HW/Memmap.h"
#include "Core/HW/ProcessorInterface.h"
#include "Core/HW/SI/SI.h"
#include "Core/HW/SI/SI_Device.h"
#include "Core/HW/SystemTimers.h"
#include "Core/HW/VideoInterface.h"
#include "Core/Orca/Games/Lsw1/ChapterLoad.h"
#include "Core/Orca/Games/Lsw1/GameMods.h"
#include "Core/Orca/Games/Lsw1/Nameplates.h"
#include "Core/Orca/Games/Lsw1/PadClamp.h"
#include "Core/Orca/JitWarm.h"
#include "Core/Orca/Profile.h"
#include "Core/Orca/RunProfile.h"
#include "Core/Orca/Session/Events.h"
#include "Core/Orca/Session/PadCodec.h"
#include "Core/Orca/Status.h"
#include "Core/Orca/UX/GamePatches.h"
#include "Core/PowerPC/JitCommon/JitBase.h"
#include "Core/PowerPC/JitInterface.h"
#include "Core/PowerPC/PowerPC.h"
#include "Core/Rollback/Cow.h"
#include "Core/Rollback/Diag.h"
#include "Core/Rollback/Harness.h"
#include "Core/Rollback/LinkMatch.h"
#include "Core/Rollback/LinkReplay.h"
#include "Core/Rollback/SessionPort.h"
#include "Core/Rollback/ShowInput.h"
#include "Core/Rollback/SoloRun.h"
#include "Core/State.h"
#include "Core/System.h"
#include "InputCommon/ControlReference/ControlReference.h"
#include "InputCommon/ControllerInterface/ControllerInterface.h"
#include "InputCommon/GCAdapter.h"
#include "InputCommon/LocalInput.h"
#include "VideoCommon/Fifo.h"
#include "VideoCommon/Present.h"
#include "VideoCommon/VideoState.h"

namespace Rollback
{
namespace
{
std::atomic<bool> s_in_snapshot{false};
std::atomic<bool> s_in_ring_snapshot{false};
std::atomic<bool> s_ring_cow_fake_vmem{false};
std::atomic<bool> s_ring_aram_undo{false};
std::atomic<bool> s_resimulating{false};
std::atomic<u64> s_resimulation_count{0};
std::atomic<bool> s_link_held{false};
// Whether the frame now running is rendered. CPU thread only.
bool s_frame_shown = true;
// Emulated ticks and host time when the frame now running began (after any load at its boundary),
// ticks 0 if unknown; how long the game held the shown frame that just ended (Events::GameHeldMs).
// CPU thread only.
u64 s_frame_start_ticks = 0;
std::chrono::steady_clock::time_point s_frame_start_wall{};
// Fast loads in solo and linked runs: the emulated tick past which no boundary means a load
// (IsFastLoad), never while it is the maximum. Set at boundaries, read by the throttle on any
// thread.
std::atomic<u64> s_fast_load_after{~u64{0}};
std::atomic<bool> s_in_fast_load{false};
double s_frame_held_ms = 0;

// Until when this player's sampled pads carry PAD_SYNCED_RESET (host time; set from any thread,
// read on the CPU thread). Host time is fine: whatever is sampled is sent and replayed as input.
constexpr std::chrono::milliseconds SYNCED_RESET_HOLD{500};
std::atomic<std::chrono::steady_clock::rep> s_reset_until{0};

bool LocalResetHeld()
{
  return std::chrono::steady_clock::now().time_since_epoch().count() <
         s_reset_until.load(std::memory_order_relaxed);
}

// Holds the reset button while any port's pad for the next frame carries PAD_SYNCED_RESET. Runs at
// every boundary, first runs and re-runs alike, after the pads are final, so the line follows the
// synced input and nothing else.
void ApplySyncedReset(Core::System& system)
{
  if (!Orca::SessionActive() && !Orca::HarnessInputActive())
    return;
  bool held = false;
  for (int port = 0; port < Orca::Net::MAX_SEATS; ++port)
  {
    const auto pad = RawInputOverride(port);
    if (pad && pad->isConnected && (pad->button & Orca::Net::PAD_SYNCED_RESET))
      held = true;
  }
  auto& pi = system.GetProcessorInterface();
  if (pi.ResetButtonHeld() == held)
    return;
  pi.SetSyncedResetButton(held);
  NOTICE_LOG_FMT(ROLLBACK, "Synced reset button {}", held ? "held" : "released");
}

// The emulated length of the frame that just ended, past one video frame, if it was shown.
void TimeEndedFrame(Core::System& system)
{
  s_frame_held_ms = 0;
  const u64 ticks = system.GetCoreTiming().GetTicks();
  if (!s_frame_shown || s_frame_start_ticks == 0 || ticks <= s_frame_start_ticks)
    return;
  const double rate = system.GetVideoInterface().GetTargetRefreshRate();
  const double frame_ms = 1000 / (rate > 0 ? rate : 59.94);
  const double emulated_ms = static_cast<double>(ticks - s_frame_start_ticks) * 1000 /
                             system.GetSystemTimers().GetTicksPerSecond();
  const double wall_ms = std::chrono::duration<double, std::milli>(
                             std::chrono::steady_clock::now() - s_frame_start_wall)
                             .count();
  s_frame_held_ms = Orca::Events::GameHeldMs(emulated_ms, wall_ms, frame_ms);
}

constexpr std::size_t RESTORE_PAGE = 4096;
constexpr u32 MEM1_VIRTUAL = 0x80000000u;
constexpr u32 MEM2_VIRTUAL = 0x90000000u;
// Effective to physical for MEM1/MEM2 and their uncached mirrors (0x8/0xC -> 0x0, 0x9/0xD -> 0x1).
constexpr u32 PHYSICAL_MASK = 0x1FFFFFFFu;

// Copies saved RAM back one page at a time, skipping pages that already match. Only changed
// 32-byte code lines have their JIT blocks invalidated; clearing the whole JIT (as a normal state
// load does) would recompile hot code after every rollback.
std::size_t RestoreRam(Core::System& system, u8* live, const std::vector<u8>& saved,
                       u32 virtual_base, std::vector<u32>& changed_code_lines)
{
  auto& jit = system.GetJitInterface();
  auto* jit_base = static_cast<JitBase*>(jit.GetCore());
  const ValidBlockBitSet* valid_blocks =
      jit_base ? &jit_base->GetBlockCache()->GetValidBlockBitSet() : nullptr;
  const std::size_t size = saved.size();
  std::size_t restored_pages = 0;
  for (std::size_t offset = 0; offset < size; offset += RESTORE_PAGE)
  {
    const std::size_t length = std::min(RESTORE_PAGE, size - offset);
    if (std::memcmp(live + offset, saved.data() + offset, length) == 0)
      continue;
    const u32 address = virtual_base + static_cast<u32>(offset);
    const u32 physical = address & PHYSICAL_MASK;
    if (!valid_blocks)
    {
      std::memcpy(live + offset, saved.data() + offset, length);
      jit.InvalidateICache(address, static_cast<u32>(length), true);
    }
    else if (length == RESTORE_PAGE && valid_blocks->AnyIn4KPage(physical))
    {
      const std::size_t first_line = changed_code_lines.size();
      for (u32 line = 0; line < RESTORE_PAGE; line += 32)
      {
        if (valid_blocks->Test((physical + line) / 32) &&
            std::memcmp(live + offset + line, saved.data() + offset + line, 32) != 0)
        {
          changed_code_lines.push_back(physical + line);
        }
      }
      std::memcpy(live + offset, saved.data() + offset, length);
      for (std::size_t i = first_line; i < changed_code_lines.size(); ++i)
        jit.InvalidateICache(changed_code_lines[i] | MEM1_VIRTUAL, 32, true);
    }
    else
    {
      std::memcpy(live + offset, saved.data() + offset, length);
    }
    ++restored_pages;
  }
  return restored_pages;
}

// Forget learned facts only for the changed code lines, preserving the facts for unchanged
// instructions even when their page also holds data.
void ForgetLearnedJitAddresses(Core::System& system, std::vector<u32>& changed_code_lines)
{
  // JitInterface only holds a JitBase (null for the interpreter). static_cast because MSVC builds
  // have RTTI off.
  auto* jit = static_cast<JitBase*>(system.GetJitInterface().GetCore());
  if (!jit || changed_code_lines.empty())
    return;
  if (jit->js.fifoWriteAddresses.empty() && jit->js.pairedQuantizeAddresses.empty() &&
      jit->js.noSpeculativeConstantsAddresses.empty())
  {
    return;
  }
  std::sort(changed_code_lines.begin(), changed_code_lines.end());
  const auto in_changed_line = [&changed_code_lines](u32 address) {
    const u32 physical = address < 0x80000000u ? address : address & PHYSICAL_MASK;
    return std::binary_search(changed_code_lines.begin(), changed_code_lines.end(),
                              physical & ~31u);
  };
  std::erase_if(jit->js.fifoWriteAddresses, in_changed_line);
  std::erase_if(jit->js.pairedQuantizeAddresses, in_changed_line);
  std::erase_if(jit->js.noSpeculativeConstantsAddresses, in_changed_line);
}
}  // namespace

u64 RamChecksum(std::span<const u8> mem1, std::span<const u8> mem2)
{
  XXH3_state_t* const state = XXH3_createState();
  XXH3_64bits_reset(state);
  XXH3_64bits_update(state, mem1.data(), mem1.size());
  XXH3_64bits_update(state, mem2.data(), mem2.size());
  const u64 hash = XXH3_64bits_digest(state);
  XXH3_freeState(state);
  return hash;
}

bool InSnapshotDoState()
{
  return s_in_snapshot.load(std::memory_order_relaxed);
}

bool InRingSnapshotDoState()
{
  return s_in_ring_snapshot.load(std::memory_order_relaxed);
}

bool InRingSnapshotWithCowFakeVMem()
{
  return s_ring_cow_fake_vmem.load(std::memory_order_relaxed);
}

bool InRingSnapshotWithAram()
{
  return s_ring_aram_undo.load(std::memory_order_relaxed);
}

bool IsResimulating()
{
  return s_resimulating.load(std::memory_order_relaxed);
}

void SetResimulating(bool resimulating)
{
  const bool prev = s_resimulating.exchange(resimulating, std::memory_order_relaxed);
  if (resimulating && !prev)
    s_resimulation_count.fetch_add(1, std::memory_order_relaxed);
}

u64 ResimulationCount()
{
  return s_resimulation_count.load(std::memory_order_relaxed);
}

bool IsLinkHeld()
{
  return s_link_held.load(std::memory_order_relaxed);
}

void SetLinkHeld(bool held)
{
  s_link_held.store(held, std::memory_order_relaxed);
}

bool IsFastLoad(u64 ticks)
{
  const bool loading = ticks >= s_fast_load_after.load(std::memory_order_acquire);
  s_in_fast_load.store(loading, std::memory_order_relaxed);
  return loading;
}

bool IsFastLoad()
{
  return s_in_fast_load.load(std::memory_order_acquire);
}

SnapshotScope::SnapshotScope(bool ring, bool cow_fake_vmem, bool aram_undo, u64 tmem_snapshot)
{
  s_in_snapshot.store(true, std::memory_order_relaxed);
  s_in_ring_snapshot.store(ring, std::memory_order_relaxed);
  s_ring_cow_fake_vmem.store(ring && cow_fake_vmem, std::memory_order_relaxed);
  s_ring_aram_undo.store(ring && aram_undo, std::memory_order_relaxed);
  // In a session, host GPU state (EFB, texture cache, bounding box) never reaches emulated RAM, so
  // snapshots skip it: no GPU readback on save, no texture-cache reload on load.
  VideoCommon_SetRollbackSnapshot(true, tmem_snapshot);
}

SnapshotScope::~SnapshotScope()
{
  VideoCommon_SetRollbackSnapshot(false);
  s_ring_aram_undo.store(false, std::memory_order_relaxed);
  s_ring_cow_fake_vmem.store(false, std::memory_order_relaxed);
  s_in_ring_snapshot.store(false, std::memory_order_relaxed);
  s_in_snapshot.store(false, std::memory_order_relaxed);
}

// CPU thread only.
static SeekLayout* s_seek_save = nullptr;
static const std::vector<u8>* s_beside_load = nullptr;
static std::size_t s_beside_offset = 0;

BesideScope::BesideScope(SeekLayout* save)
{
  save->beside.clear();
  save->host_only.clear();
  s_seek_save = save;
}

BesideScope::BesideScope(const std::vector<u8>& beside)
{
  s_beside_load = &beside;
  s_beside_offset = 0;
}

BesideScope::~BesideScope()
{
  s_seek_save = nullptr;
  s_beside_load = nullptr;
}

bool KeepBeside(PointerWrap& p, u8* data, u32 size)
{
  if (s_seek_save)
  {
    // Saving starts over if its buffer was too small.
    auto& regions = s_seek_save->beside;
    const auto same = [&](const BesideRegion& region) { return region.data == data; };
    if (std::ranges::none_of(regions, same))
      regions.push_back({data, size});
    return true;
  }
  if (!s_beside_load || !p.IsReadMode())
    return false;
  if (size > s_beside_load->size() - s_beside_offset)
  {
    p.SetVerifyMode();
    return true;
  }
  std::memcpy(data, s_beside_load->data() + s_beside_offset, size);
  s_beside_offset += size;
  return true;
}

HostOnlyScope::HostOnlyScope(PointerWrap& p) : m_p(p), m_begin(p.GetOffset())
{
}

HostOnlyScope::~HostOnlyScope()
{
  MarkHostOnly(m_p, m_begin, m_p.GetOffset() - m_begin);
}

void MarkHostOnly(const PointerWrap& p, u32 offset, u32 size)
{
  if (!s_seek_save || !p.IsWriteMode())
    return;
  // Saving starts over if its buffer was too small.
  auto& all = s_seek_save->host_only;
  std::erase_if(all, [offset](const auto& other) { return other.offset >= offset; });
  all.push_back({offset, size});
}

SnapshotRing::SnapshotRing(std::size_t slots) : m_slots(std::max<std::size_t>(slots, 2))
{
}

SnapshotRing::~SnapshotRing()
{
  for (const Slot& slot : m_slots)
  {
    if (slot.tmem_id != 0)
      VideoCommon_DropTmemSnapshot(slot.tmem_id);
  }
  Cow::Disarm(this);
}

void SnapshotRing::Forget(Slot* slot, Core::System* system)
{
  if (slot->cow_id != 0)
    Cow::Drop(slot->cow_id);
  if (slot->aram_id != 0)
  {
    if (Core::System* sys = system ? system : m_system)
      sys->GetDSP().DropARAMSnapshot(slot->aram_id);
  }
  slot->cow_id = 0;
  if (slot->tmem_id != 0)
    VideoCommon_DropTmemSnapshot(slot->tmem_id);
  slot->tmem_id = 0;
  slot->aram_id = 0;
  slot->ring_state = false;
  slot->cow_fake_vmem = false;
  slot->aram_undo = false;
  slot->frame = -1;
}

bool SnapshotRing::UseCow(Core::System& system, bool* armed_now)
{
  *armed_now = false;
  // If tracking stopped under us (emulation stopped, or an unsupported RAM mapping), the
  // copy-on-write snapshots are gone.
  if (m_cow.value_or(false) && !Cow::IsArmedFor(this))
  {
    for (Slot& slot : m_slots)
    {
      if (slot.cow_id != 0)
        Forget(&slot, &system);
    }
    m_cow.reset();
  }
  if (m_cow.value_or(false) && Cow::IsPausedFor(this))
  {
    if (Cow::ResumeForSystem(system, this))
    {
      *armed_now = true;
      return true;
    }
    m_cow.reset();
  }
  if (!m_cow)
  {
    m_cow = Orca::SessionActive() && !Orca::TestFullSnapshots() && Cow::ArmForSystem(system, this);
    *armed_now = *m_cow;
  }
  return *m_cow;
}

SnapshotRing::Slot* SnapshotRing::Find(s64 frame)
{
  for (Slot& slot : m_slots)
  {
    if (slot.frame == frame)
      return &slot;
  }
  return nullptr;
}

const SnapshotRing::Slot* SnapshotRing::Find(s64 frame) const
{
  for (const Slot& slot : m_slots)
  {
    if (slot.frame == frame)
      return &slot;
  }
  return nullptr;
}

bool SnapshotRing::Has(s64 frame) const
{
  const Slot* slot = Find(frame);
  return slot && (slot->cow_id == 0 || Cow::Has(slot->cow_id));
}

void SnapshotRing::Reset(Core::System& system)
{
  for (Slot& slot : m_slots)
  {
    slot.frame = -1;
    slot.cow_id = 0;
    if (slot.tmem_id != 0)
      VideoCommon_DropTmemSnapshot(slot.tmem_id);
    slot.tmem_id = 0;
    slot.aram_id = 0;
    slot.ring_state = false;
    slot.cow_fake_vmem = false;
    slot.aram_undo = false;
    slot.stream = false;
  }
  Cow::Disarm(this);
  system.GetDSP().ResetARAMSnapshots();
  m_cow.reset();
  m_next = 0;
  m_system = nullptr;
  // A worker checksum still running is abandoned with the snapshots; a later session's frame of
  // the same number must not take its result.
  m_checksum_cow_id = 0;
  m_checksum_frame = -1;
}

void SnapshotRing::Pause(Core::System& system)
{
  for (Slot& slot : m_slots)
  {
    slot.frame = -1;
    slot.cow_id = 0;
    if (slot.tmem_id != 0)
      VideoCommon_DropTmemSnapshot(slot.tmem_id);
    slot.tmem_id = 0;
    slot.aram_id = 0;
    slot.ring_state = false;
    slot.cow_fake_vmem = false;
    slot.aram_undo = false;
    slot.stream = false;
  }
  Cow::Pause(this);
  system.GetDSP().ResetARAMSnapshots();
  m_next = 0;
  m_checksum_cow_id = 0;
  m_checksum_frame = -1;
}

bool SnapshotRing::Save(Core::System& system, s64 frame)
{
  m_system = &system;
  // Re-saving a frame after a rewind reuses its slot; otherwise take the next one.
  Slot* slot = Find(frame);
  if (!slot)
  {
    slot = &m_slots[m_next];
    m_next = (m_next + 1) % m_slots.size();
  }
  m_last = static_cast<std::size_t>(slot - m_slots.data());
  Forget(slot, &system);
  bool armed_now;
  const bool cow = UseCow(system, &armed_now);
  bool cow_fake_vmem = cow && Cow::TracksFakeVMem();
  const bool aram_undo = system.GetDSP().CanSnapshotARAM();
  const auto buffers = [slot] {
    return std::tuple{slot->state.data(), slot->mem1.capacity(), slot->mem2.capacity()};
  };
  const auto buffers_before = buffers();

  // In legacy dual core the video thread must finish the FIFO before the machine is copied.
  // Next-gen dual core captures the video thread's side in the command stream instead.
  if (system.IsDualCoreMode() && !system.GetFifo().DualCoreNG())
    system.GetFifo().SyncGPU(Fifo::SyncGPUReason::Other, true);

  // Non-RAM state first, so anything DoState writes into RAM is in the RAM snapshot.
  const auto t0 = std::chrono::steady_clock::now();
  {
    SnapshotScope scope(true, cow_fake_vmem, aram_undo);
    VideoCommon_SetStreamSnapshotSlot(slot);
    slot->stream = VideoCommon_IsStreamSnapshot();
    slot->state_size = State::SaveToBufferForRollback(system, slot->state);
    VideoCommon_SetStreamSnapshotSlot(nullptr);
  }
  const auto t1 = std::chrono::steady_clock::now();
  const auto ms = [](auto from, auto to) {
    return std::chrono::duration<double, std::milli>(to - from).count();
  };

  auto& memory = system.GetMemory();
  // Copy-on-write: write-protect RAM again and open this snapshot's undo log. A 0 id means
  // tracking stopped, so fall back to a full copy.
  if (cow)
    slot->cow_id = Cow::Snapshot();
  if (cow_fake_vmem && slot->cow_id == 0)
  {
    // Tracking stopped before Cow::Snapshot: re-serialize state with FakeVMEM included.
    cow_fake_vmem = false;
    SnapshotScope scope(true, false, aram_undo);
    VideoCommon_SetStreamSnapshotSlot(slot);
    slot->stream = VideoCommon_IsStreamSnapshot();
    slot->state_size = State::SaveToBufferForRollback(system, slot->state);
    VideoCommon_SetStreamSnapshotSlot(nullptr);
  }
  if (aram_undo)
    slot->aram_id = system.GetDSP().SnapshotARAM();
  slot->tmem_id = slot->stream ? 0 : VideoCommon_SnapshotTmem();
  slot->ring_state = true;
  slot->cow_fake_vmem = cow_fake_vmem;
  slot->aram_undo = slot->aram_id != 0;
  if (slot->cow_id != 0)
  {
    if (Diag::SnapTime())
      Diag::AddCowSave(ms(t0, t1), ms(t1, std::chrono::steady_clock::now()));
  }
  else
  {
    Diag::CopyRam(&slot->mem1, memory.GetRAM(), memory.GetRamSize());
    const auto t2 = std::chrono::steady_clock::now();
    if (memory.GetEXRAM())
      Diag::CopyRam(&slot->mem2, memory.GetEXRAM(), memory.GetExRamSize());
    else
      slot->mem2.clear();
    if (Diag::SnapTime())
      Diag::AddSnapshotSave(ms(t0, t1), ms(t1, t2), ms(t2, std::chrono::steady_clock::now()));
  }
  slot->l1_cache.assign(memory.GetL1Cache(), memory.GetL1Cache() + memory.GetL1CacheSize());
  slot->frame = frame;
  // Arming write-protects all of RAM once; that one-off cost counts as an allocation.
  return armed_now || buffers() != buffers_before;
}

bool SnapshotRing::Load(Core::System& system, s64 frame)
{
  Slot* slot = Find(frame);
  if (!slot || slot->state_size == 0)
  {
    ERROR_LOG_FMT(CORE, "Rollback: no snapshot for frame {}", frame);
    return false;
  }

  if (slot->ring_state && !slot->stream && !VideoCommon_HasTmemSnapshot(slot->tmem_id))
  {
    ERROR_LOG_FMT(CORE, "Rollback: the TMEM snapshot for frame {} is gone", frame);
    return false;
  }
  if (system.IsDualCoreMode() && !system.GetFifo().DualCoreNG())
    system.GetFifo().SyncGPU(Fifo::SyncGPUReason::Other, true);
  // Restore RAM before device state, so a device that reads RAM while loading sees the snapshot's.
  // The device-state load writes no RAM in a session, since EFB copies stay on the GPU.
  const auto start = std::chrono::steady_clock::now();
  auto& memory = system.GetMemory();
  std::vector<u32> changed_code_lines;
  std::size_t restored_pages = 0;
  if (slot->cow_id != 0)
  {
    // The undo logs of this snapshot and every newer one list exactly the pages written since.
    // Check ValidBlockBitSet before overwriting so pure data pages skip JIT invalidation and mixed
    // code+data pages only invalidate changed 32-byte code lines.
    auto& jit = system.GetJitInterface();
    auto* jit_base = static_cast<JitBase*>(jit.GetCore());
    const ValidBlockBitSet* valid_blocks =
        jit_base ? &jit_base->GetBlockCache()->GetValidBlockBitSet() : nullptr;
    if (!Cow::RestoreWithDiff(
            slot->cow_id, [&](u32 physical, const u8* live, const u8* pre_image, u32 length) {
              for (u32 offset = 0; offset < length; offset += static_cast<u32>(RESTORE_PAGE))
              {
                const u32 page_phys = physical + offset;
                ++restored_pages;
                if (!valid_blocks || !valid_blocks->AnyIn4KPage(page_phys))
                  continue;
                for (u32 line = 0; line < RESTORE_PAGE; line += 32)
                {
                  if (valid_blocks->Test((page_phys + line) / 32) &&
                      std::memcmp(live + offset + line, pre_image + offset + line, 32) != 0)
                  {
                    changed_code_lines.push_back(page_phys + line);
                  }
                }
              }
            }))
    {
      ERROR_LOG_FMT(CORE, "Rollback: the copy-on-write snapshot for frame {} is gone", frame);
      return false;
    }
    // MEM1 is at 0x80000000 and MEM2 at 0x90000000: both are physical | 0x80000000.
    // FakeVMEM sits at 0x7E000000 (not OR'd with MEM1_VIRTUAL).
    for (const u32 physical : changed_code_lines)
    {
      const u32 virtual_addr = physical < 0x20000000u ? (physical | MEM1_VIRTUAL) : physical;
      jit.InvalidateICache(virtual_addr, 32, true);
    }
  }
  else
  {
    restored_pages =
        RestoreRam(system, memory.GetRAM(), slot->mem1, MEM1_VIRTUAL, changed_code_lines);
    if (memory.GetEXRAM() && !slot->mem2.empty())
      restored_pages +=
          RestoreRam(system, memory.GetEXRAM(), slot->mem2, MEM2_VIRTUAL, changed_code_lines);
  }
  if (slot->aram_id != 0 && !system.GetDSP().RestoreARAM(slot->aram_id))
  {
    ERROR_LOG_FMT(CORE, "Rollback: the ARAM snapshot for frame {} is gone", frame);
    return false;
  }
  std::memcpy(memory.GetL1Cache(), slot->l1_cache.data(), slot->l1_cache.size());
  ForgetLearnedJitAddresses(system, changed_code_lines);

  bool ok;
  {
    SnapshotScope scope(slot->ring_state, slot->cow_fake_vmem, slot->aram_undo, slot->tmem_id);
    VideoCommon_SetStreamSnapshotSlot(slot->stream ? slot : nullptr);
    ok = State::LoadFromBufferForRollback(
        system, std::span<u8>(slot->state.data(), slot->state_size));
    VideoCommon_SetStreamSnapshotSlot(nullptr);
  }
  if (!ok)
  {
    ERROR_LOG_FMT(CORE, "Rollback: snapshot for frame {} did not load", frame);
    return false;
  }
  // Later frames are about to be re-run and re-saved, so drop their snapshots.
  for (Slot& other : m_slots)
  {
    if (other.frame > frame || (other.cow_id != 0 && !Cow::Has(other.cow_id)))
      Forget(&other, &system);
  }
  m_next = (static_cast<std::size_t>(slot - m_slots.data()) + 1) % m_slots.size();
  if (Diag::SnapTime())
  {
    Diag::AddRingLoad(
        std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - start).count(),
        restored_pages);
  }
  return true;
}

bool SnapshotRing::Capture(Core::System& system, MachineImage* image,
                           Common::UniqueBuffer<u8>* scratch)
{
  Common::UniqueBuffer<u8> own;
  Common::UniqueBuffer<u8>& state = scratch ? *scratch : own;
  std::size_t state_size;
  {
    SnapshotScope scope;
    state_size = State::SaveToBufferForRollback(system, state);
  }
  if (state_size == 0)
    return false;
  image->state.assign(state.data(), state.data() + state_size);
  auto& memory = system.GetMemory();
  image->mem1.assign(memory.GetRAM(), memory.GetRAM() + memory.GetRamSize());
  if (memory.GetEXRAM())
    image->mem2.assign(memory.GetEXRAM(), memory.GetEXRAM() + memory.GetExRamSize());
  else
    image->mem2.clear();
  image->l1_cache.assign(memory.GetL1Cache(), memory.GetL1Cache() + memory.GetL1CacheSize());
  return true;
}

bool SnapshotRing::RestoreImage(Core::System& system, const MachineImage& image)
{
  auto& memory = system.GetMemory();
  if (image.state.empty() || image.mem1.size() != memory.GetRamSize() ||
      image.mem2.size() != (memory.GetEXRAM() ? memory.GetExRamSize() : 0) ||
      image.l1_cache.size() != memory.GetL1CacheSize())
  {
    ERROR_LOG_FMT(CORE, "Rollback: a stored state doesn't fit this machine");
    return false;
  }
  Reset(system);
  if (system.IsDualCoreMode())
    system.GetFifo().SyncGPU(Fifo::SyncGPUReason::Other, true);
  // In Load's order, for the reasons it gives.
  std::vector<u32> changed_code_lines;
  RestoreRam(system, memory.GetRAM(), image.mem1, MEM1_VIRTUAL, changed_code_lines);
  if (memory.GetEXRAM())
    RestoreRam(system, memory.GetEXRAM(), image.mem2, MEM2_VIRTUAL, changed_code_lines);
  std::memcpy(memory.GetL1Cache(), image.l1_cache.data(), image.l1_cache.size());
  ForgetLearnedJitAddresses(system, changed_code_lines);
  SnapshotScope scope;
  std::optional<BesideScope> beside;
  if (!image.beside.empty())
    beside.emplace(image.beside);
  VideoCommon_SetSnapshotRedisplays(true);
  // Loading only reads the buffer.
  const bool ok = State::LoadFromBufferForRollback(
      system, std::span<u8>(const_cast<u8*>(image.state.data()), image.state.size()));
  VideoCommon_SetSnapshotRedisplays(false);
  return ok;
}

std::optional<u64> SnapshotRing::RamChecksum(s64 frame) const
{
  const Slot* slot = Find(frame);
  if (!slot || slot->state_size == 0)
    return std::nullopt;
  // Copy-on-write snapshots keep no full copy: rebuild RAM from live RAM plus the undo logs.
  if (slot->cow_id != 0)
    return Cow::Checksum(slot->cow_id);
  return Rollback::RamChecksum(slot->mem1, slot->mem2);
}

std::optional<u64> SnapshotRing::RamChecksumAsync(s64 frame)
{
  if (m_checksum_cow_id != 0)
  {
    u64 hash = 0;
    const Cow::ChecksumProgress progress = Cow::TakeChecksum(m_checksum_cow_id, &hash);
    if (progress == Cow::ChecksumProgress::Running)
      return std::nullopt;
    const s64 hashed = m_checksum_frame;
    m_checksum_cow_id = 0;
    m_checksum_frame = -1;
    if (progress == Cow::ChecksumProgress::Done && hashed == frame)
      return hash;
    // Abandoned, or another frame's: start over for this one.
  }
  const Slot* slot = Find(frame);
  if (!slot || slot->state_size == 0)
    return std::nullopt;
  if (slot->cow_id == 0 || !Cow::StartChecksum(slot->cow_id))
    return RamChecksum(frame);
  m_checksum_cow_id = slot->cow_id;
  m_checksum_frame = frame;
  return std::nullopt;
}

std::span<const u8> SnapshotRing::LastState() const
{
  const Slot& slot = m_slots[m_last];
  return {slot.state.data(), slot.state_size};
}

std::optional<GCPadStatus> InputOverride(int port)
{
  auto pad = RawInputOverride(port);
  // The reset bit drives the reset line (ApplySyncedReset), never a button the game reads.
  if (pad)
    pad->button &= ~Orca::Net::PAD_SYNCED_RESET;
  return pad;
}

void RequestSyncedReset()
{
  if (!LinkMatch::Enabled() && !Orca::SoloRun())
  {
    WARN_LOG_FMT(ROLLBACK, "Reset ignored: only a link match or a solo run can press it");
    return;
  }
  const auto until = std::chrono::steady_clock::now() + SYNCED_RESET_HOLD;
  s_reset_until.store(until.time_since_epoch().count(), std::memory_order_relaxed);
  NOTICE_LOG_FMT(ROLLBACK, "Reset pressed: sending it with this player's pad");
}

std::optional<GCPadStatus> RawInputOverride(int port)
{
  if (const RingPort* session_port = RingPort::Active())
    return session_port->Pad(port);
  // Before a script, so that the game gets what the recording has.
  if (Orca::SoloRun())
  {
    if (auto pad = SoloRun::Pad(port))
      return pad;
  }
  if (auto pad = Harness::InputOverride(port))
    return pad;
  // In a session, local controllers never reach the game, even during boot before the session
  // supplies pads: the game would latch a host pad's status (its origin, say) and desync later.
  if (Orca::SessionActive())
    return Orca::Net::DecodePad(Orca::Net::Pad{});
  return std::nullopt;
}

namespace
{
// The host's floating-point control register: FPCR on ARM64, MXCSR on x86-64, 0 elsewhere.
u64 HostFloatControl()
{
#if defined(_M_X86_64) || defined(__x86_64__)
  return _mm_getcsr();
#elif defined(_MSC_VER) && (defined(_M_ARM64) || defined(_M_ARM64EC))
  return _ReadStatusReg(ARM64_FPCR);
#elif defined(__aarch64__)
  u64 fpcr;
  __asm__ __volatile__("mrs %0, fpcr" : "=r"(fpcr));
  return fpcr;
#else
  return 0;
#endif
}

// The CPU thread runs in the guest's floating-point mode (rounding, flush-to-zero, and FPCR.AH on
// ARM64), which also affects compiled C++. Under FPCR.AH, FNEG leaves a NaN's sign alone, and clang
// builds some integer constants with MOVI + FNEG, so they come out wrong. The hook therefore runs
// in the host's default mode and restores the guest's from FPSCR on exit (a load may change it).
class HostFloatScope
{
public:
  explicit HostFloatScope(PowerPC::PowerPCState& ppc_state) : m_ppc_state(ppc_state)
  {
    const u64 guest = HostFloatControl();
    Common::FPU::LoadDefaultSIMDState();
    static bool s_logged = false;
    if (!s_logged && guest != HostFloatControl())
    {
      s_logged = true;
      NOTICE_LOG_FMT(ROLLBACK,
                     "Frame hook: the CPU thread arrived in the guest's floating-point mode "
                     "({:#x}); the hook runs in the host's ({:#x})",
                     guest, HostFloatControl());
    }
  }
  ~HostFloatScope() { PowerPC::RoundingModeUpdated(m_ppc_state); }
  HostFloatScope(const HostFloatScope&) = delete;
  HostFloatScope& operator=(const HostFloatScope&) = delete;

private:
  PowerPC::PowerPCState& m_ppc_state;
};

// The local player's own controller. A session forces Standard Controller on every port so the
// emulated device is the same for everyone, so with port 1 set to the GameCube Controller Adapter
// in the player's own settings (the base layer, under the session's), this reads the adapter's
// port 1, as Dolphin's netplay does. Without an adapter, or with nothing in its port 1, it reads
// Dolphin's own mapping (keyboard and gamepads) instead.
GCPadStatus ReadLocalPad()
{
  const bool adapter = ReadsLocalGameCubeAdapter();
  static int s_logged = -1;
  if (s_logged != static_cast<int>(adapter))
  {
    s_logged = static_cast<int>(adapter);
    NOTICE_LOG_FMT(ROLLBACK, "Local pad: {}",
                   adapter ? "the GameCube adapter's port 1" : "Dolphin's port 1 mapping");
  }
  if (adapter)
    return GCAdapter::Input(0);
  g_controller_interface.SetCurrentInputChannel(ciface::InputChannel::SerialInterface);
  g_controller_interface.UpdateInput();
  return Pad::GetStatus(0);
}
}  // namespace

bool ReadsLocalGameCubeAdapter()
{
  return UsesLocalGameCubeAdapter() && GCAdapter::IsDetected(nullptr) &&
         GCAdapter::DeviceConnected(0);
}

bool UsesLocalGameCubeAdapter()
{
  // The callback can run on the UI thread. Resolve the setting on the next CPU-thread read.
  static std::atomic<u64> generation{1};
  [[maybe_unused]] static const auto callback =
      Config::AddConfigChangedCallback([] { generation.fetch_add(1, std::memory_order_relaxed); });
  static thread_local u64 cached_generation = 0;
  static thread_local bool uses_adapter = false;
  const u64 current_generation = generation.load(std::memory_order_relaxed);
  if (cached_generation != current_generation)
  {
    uses_adapter =
        Config::GetBase(Config::GetInfoForSIDevice(0)) == SerialInterface::SIDEVICE_WIIU_ADAPTER;
    cached_generation = current_generation;
  }
  return uses_adapter;
}

double LastFrameHeldMs()
{
  return s_frame_held_ms;
}

// The pad this player sends: in LSW1, each analog value at the one value the game's PADClamp
// reads it as (Orca/Games/Lsw1/PadClamp.h), so a partner predicts it right whenever the game
// would see no change.
static Orca::Net::Pad SentPad(const Orca::Net::Pad& pad)
{
  const Orca::Profile* profile = Orca::ActiveProfile();
  if (profile && profile->game_id == Orca::UX::Lsw1::GAME_ID)
    return Orca::Lsw1::CanonicalPad(pad);
  return pad;
}

void OnFrameBoundary(const Core::CPUThreadGuard& guard)
{
  HostFloatScope host_float(guard.GetSystem().GetPPCState());
  Orca::Status::GameStarted();
  TimeEndedFrame(guard.GetSystem());
  // Inside a JIT block pc and npc are stale, and a snapshot would record and later resume at a
  // wrong address. Pin both to the hook address so every snapshot resumes here; the rest of the
  // block runs normally and updates them on exit.
  if (const Orca::Profile* profile = Orca::ActiveProfile(); profile && profile->frame_hook)
  {
    auto& ppc_state = guard.GetSystem().GetPPCState();
    ppc_state.pc = *profile->frame_hook;
    ppc_state.npc = *profile->frame_hook;
  }

  // The profile's forced game patches (UX/GamePatches.h). On every pass, re-runs too, before the
  // session saves state here: what they write is a pure function of memory, so both games patch the
  // same frame.
  if (LinkMatch::Enabled() || Orca::SoloRun() || LinkReplay::Enabled())
    Orca::UX::ApplyGamePatches(guard);
  // Here and not in the harness, which only runs in tests.
  Orca::Lsw1::GameMods::OnBoundary(guard, IsResimulating());

  Harness::ApplyScriptWrites(guard);

  if (LinkMatch::Enabled())
  {
    // A two-player match: a test script's pad, else the player's own controller
    // (ReadLocalPad), plus this player's reset press.
    const auto local_pad = [](int local_seat) {
      Orca::Net::Pad pad;
      if (const auto scripted = Harness::InputOverride(local_seat, true))
      {
        pad = Orca::Net::EncodePad(*scripted);
      }
      else
      {
        pad = Orca::Net::EncodePad(ReadLocalPad());
      }
      pad = SentPad(pad);
      if (LocalResetHeld() && !Orca::Net::IsUnplugged(pad))
        pad[0] |= static_cast<u8>(Orca::Net::PAD_SYNCED_RESET >> 8);
      return pad;
    };
    if (const auto rewound_to = LinkMatch::OnBoundary(guard.GetSystem(), local_pad))
      Harness::RewindTo(*rewound_to);
  }
  else if (Orca::SoloRun())
  {
    // One player, or two on one adapter, with no link: the pads are read here, once a frame, and
    // reach the game this frame.
    const auto scripted = Harness::InputOverride(0, true);
    SoloRun::OnBoundary(guard.GetSystem(), scripted ? *scripted : ReadLocalPad(), LocalResetHeld());
  }
  else if (LinkReplay::Enabled())
  {
    // A recorded link run played back: every pad comes from the recording.
    if (const auto rewound_to =
            LinkReplay::OnBoundary(guard.GetSystem(), [] { return ReadLocalPad(); }))
      Harness::RewindTo(*rewound_to);
  }

  Harness::OnFrameBoundary(guard);

  if (!IsResimulating())
  {
    ShowInput::OnBoundary();
    if (Orca::SessionActive())
      ExpansionInterface::CEXIMemoryCard::KeepSessionSaves(guard.GetSystem());
  }

  // The SI's last poll ran just before this hook, so relatch now or the game reads the previous
  // frame's pads (a full frame of added latency). Done on every pass, after any snapshot save or
  // load, so every machine relatches the same pads.
  if (Orca::SessionActive())
    guard.GetSystem().GetSerialInterface().RelatchInputs();
  ApplySyncedReset(guard.GetSystem());

  // JIT warm-up: precompile blocks earlier runs needed and record this run's for next time.
  // Only on first runs, and not while catching up, whose frames run back to back.
  if (Orca::SessionActive() && Orca::ActiveProfile() && !IsResimulating() &&
      !(RingPort::Active() && RingPort::Active()->CatchingUp()))
  {
    Orca::JitWarm::OnBoundary(guard);
  }

  // ORCA_PROFILE_OUT: a run's per-frame cost, for tuning the seeds above.
  if (!IsResimulating() && Orca::RunProfile::Enabled())
    Orca::RunProfile::OnBoundary(guard.GetSystem());

  // Skip host rendering for re-run frames. The emulated GPU still runs, so RAM and timing match.
  VideoCommon_SetSkipRender((IsResimulating() && !LinkReplay::ShowSeekPreview()) ||
                            LinkReplay::SkipRenderFrame() || Orca::TestSkipRender());
  s_frame_shown = !IsResimulating();
  s_frame_start_ticks = guard.GetSystem().GetCoreTiming().GetTicks();
  s_frame_start_wall = std::chrono::steady_clock::now();
  // Fast loads: LSW1's loader draws its non-crawl screens by calling the flip itself, so no
  // boundary fires while it loads (LSW1.md, "Loading screens"). Past 100 ms of emulated time
  // without one, the throttle lets go until the next boundary. A chapter's opening crawl runs the
  // frame hook every frame while the background load worker (fn_800CA388) loads characters, so
  // that 100 ms timeout misses it; in a confirmed live solo Fast loads run, bypass host pacing
  // only while chapter crawl loading is active (lbl_804093E4 == 0, before Start is accepted) and
  // restore normal pacing immediately once loading finishes. Never arm during resimulation (which
  // is already unthrottled and muted), normal runs, link runs or replay playback.
  const bool fast_disc_speed = Config::Get(Config::MAIN_FAST_DISC_SPEED);
  const bool allow_fast_load =
      (Orca::SoloRun() || LinkMatch::Enabled()) && !IsResimulating() && fast_disc_speed;
  const bool chapter_fast_load =
      Orca::Lsw1::AllowSoloChapterFastLoad(Orca::SoloRun(), LinkMatch::Enabled(),
                                           LinkReplay::Enabled(), IsResimulating(),
                                           fast_disc_speed) &&
      Orca::Lsw1::InChapterLoad(guard);
  const u64 next_fast_load_after =
      chapter_fast_load ?
          0 :
          (allow_fast_load ?
               s_frame_start_ticks +
                   guard.GetSystem().GetSystemTimers().GetTicksPerSecond() / 10 :
               ~u64{0});
  // Read before updating the threshold so another thread's IsFastLoad(ticks) cannot clear
  // s_in_fast_load before we notice we are leaving a fast load.
  const bool was_fast_load = s_in_fast_load.load(std::memory_order_relaxed);
  s_fast_load_after.store(next_fast_load_after, std::memory_order_release);
  s_in_fast_load.store(chapter_fast_load, std::memory_order_release);
  if (was_fast_load && !chapter_fast_load)
  {
    if (Orca::SoloRun())
      guard.GetSystem().GetCoreTiming().ResetThrottleToNow();
    if (g_presenter)
      g_presenter->ResetPresentPacing();
  }
  else if (!chapter_fast_load && g_presenter && s_frame_held_ms >= 100.0)
  {
    g_presenter->ResetPresentPacing();
  }
}
}  // namespace Rollback
