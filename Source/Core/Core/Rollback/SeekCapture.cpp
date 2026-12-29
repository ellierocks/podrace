// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/SeekCapture.h"

#include <algorithm>
#include <cstring>
#include <memory>
#include <span>

#include <xxh3.h>

#include "Core/HW/DSP.h"
#include "Core/HW/Memmap.h"
#include "Core/Rollback/Cow.h"
#include "Core/State.h"
#include "Core/System.h"
#include "VideoCommon/Fifo.h"

namespace Rollback
{
namespace
{
constexpr u32 MEM2_PHYSICAL = 0x10000000u;
constexpr u32 FAKE_VMEM_PHYSICAL = 0x7E000000u;
constexpr u32 MEM1_SECTION = 1;
constexpr u32 MEM2_SECTION = 2;
constexpr u32 BESIDE_SECTION = 4;

// The savestate, without RAM or what is listed in `beside`.
bool CaptureState(Core::System& system, Common::UniqueBuffer<u8>* scratch, MachineImage* image,
                  SeekLayout* layout)
{
  // The video thread must have done all that the game asked for until now.
  if (system.IsDualCoreMode())
    system.GetFifo().SyncGPU(Fifo::SyncGPUReason::Other, true);
  std::size_t size;
  {
    const SnapshotScope scope;
    const BesideScope beside_scope(layout);
    size = State::SaveToBufferForRollback(system, *scratch);
  }
  if (size == 0)
    return false;
  image->state.assign(scratch->data(), scratch->data() + size);
  image->host_only = layout->host_only;
  auto& memory = system.GetMemory();
  image->l1_cache.assign(memory.GetL1Cache(), memory.GetL1Cache() + memory.GetL1CacheSize());
  return true;
}

void CopyMemories(Core::System& system, const std::vector<BesideRegion>& beside, MachineImage* image)
{
  auto& memory = system.GetMemory();
  image->mem1.assign(memory.GetRAM(), memory.GetRAM() + memory.GetRamSize());
  if (memory.GetEXRAM())
    image->mem2.assign(memory.GetEXRAM(), memory.GetEXRAM() + memory.GetExRamSize());
  else
    image->mem2.clear();
  std::size_t total = 0;
  for (const BesideRegion& region : beside)
    total += region.size;
  image->beside.resize(total);
  u8* out = image->beside.data();
  for (const BesideRegion& region : beside)
  {
    std::memcpy(out, region.data, region.size);
    out += region.size;
  }
}
}  // namespace

std::array<const std::vector<u8>*, SEEK_SECTIONS> SeekSections(const MachineImage& image)
{
  return {&image.state, &image.mem1, &image.mem2, &image.l1_cache, &image.beside};
}

std::array<std::vector<u8>*, SEEK_SECTIONS> SeekSections(MachineImage& image)
{
  return {&image.state, &image.mem1, &image.mem2, &image.l1_cache, &image.beside};
}

bool CaptureSeekImage(Core::System& system, MachineImage* image, Common::UniqueBuffer<u8>* scratch)
{
  Common::UniqueBuffer<u8> own;
  SeekLayout layout;
  if (!CaptureState(system, scratch ? scratch : &own, image, &layout))
    return false;
  CopyMemories(system, layout.beside, image);
  return true;
}

u64 GameHash(const MachineImage& image)
{
  const std::unique_ptr<XXH3_state_t, decltype(&XXH3_freeState)> hash(XXH3_createState(),
                                                                      &XXH3_freeState);
  XXH3_64bits_reset(hash.get());
  // They are in the order in which they were saved.
  std::size_t at = 0;
  for (const auto& part : image.host_only)
  {
    XXH3_64bits_update(hash.get(), image.state.data() + at, part.offset - at);
    at = std::size_t{part.offset} + part.size;
  }
  XXH3_64bits_update(hash.get(), image.state.data() + at, image.state.size() - at);
  for (const auto* section : {&image.mem1, &image.mem2, &image.l1_cache, &image.beside})
    XXH3_64bits_update(hash.get(), section->data(), section->size());
  return XXH3_64bits_digest(hash.get());
}

void SeekTracker::Reset(Core::System& system)
{
  Cow::Disarm(this);
  if (m_aram_id != 0)
    system.GetDSP().ResetARAMSnapshots();
  m_cow_id = m_aram_id = 0;
}

void SeekTracker::Snapshot(Core::System& system)
{
  const u64 old_cow = m_cow_id;
  const u64 old_aram = m_aram_id;
  m_cow_id = Cow::Snapshot();
  if (old_cow != 0)
    Cow::Drop(old_cow);
  auto& dsp = system.GetDSP();
  m_aram_id = dsp.SnapshotARAM();
  if (old_aram != 0)
    dsp.DropARAMSnapshot(old_aram);
}

bool SeekTracker::Capture(Core::System& system, SeekChange* change)
{
  change->pages.clear();
  change->bytes.clear();
  const std::vector<BesideRegion> before = m_layout.beside;
  if (!CaptureState(system, &m_scratch, &change->image, &m_layout))
    return false;
  change->whole = m_cow_id == 0 || before != m_layout.beside || !CaptureChange(system, change);
  if (change->whole)
  {
    change->pages.clear();
    change->bytes.clear();
    CopyMemories(system, m_layout.beside, &change->image);
    Reset(system);
    if (Cow::ArmForSystem(system, this))
      Snapshot(system);
    m_untracked.clear();
    const u8* const aram = system.GetDSP().GetARAMPtr();
    const u8* from = change->image.beside.data();
    for (const BesideRegion& region : m_layout.beside)
    {
      const bool tracked =
          (region.data == system.GetMemory().GetFakeVMEM() && Cow::TracksFakeVMem()) ||
          (region.data == aram && m_aram_id != 0);
      if (!tracked)
        m_untracked.insert(m_untracked.end(), from, from + region.size);
      from += region.size;
    }
    return true;
  }
  change->image.mem1.clear();
  change->image.mem2.clear();
  change->image.beside.clear();
  Snapshot(system);
  return true;
}

bool SeekTracker::CaptureChange(Core::System& system, SeekChange* change)
{
  const auto add = [change](u32 section, std::size_t offset, const u8* data, std::size_t size) {
    for (std::size_t at = 0; at < size; at += SEEK_PAGE)
    {
      change->pages.push_back({section, static_cast<u32>((offset + at) / SEEK_PAGE)});
      change->bytes.insert(change->bytes.end(), data + at, data + at + SEEK_PAGE);
    }
  };
  const auto& dsp = system.GetDSP();
  const u8* const aram = dsp.GetARAMPtr();
  const u8* const fake_vmem = system.GetMemory().GetFakeVMEM();
  std::size_t fake_vmem_offset = 0;
  std::size_t offset = 0;
  std::size_t untracked = 0;
  for (const BesideRegion& region : m_layout.beside)
  {
    if (region.size % SEEK_PAGE != 0)
      return false;
    if (region.data == fake_vmem && Cow::TracksFakeVMem())
    {
      fake_vmem_offset = offset;
    }
    else if (region.data == aram && m_aram_id != 0)
    {
      if (!dsp.ForEachWrittenARAMPage(m_aram_id, [&](std::size_t page) {
            add(BESIDE_SECTION, offset + page * SEEK_PAGE, aram + page * SEEK_PAGE, SEEK_PAGE);
          }))
      {
        return false;
      }
    }
    else
    {
      if (region.size > m_untracked.size() - untracked)
        return false;
      for (std::size_t at = 0; at < region.size; at += SEEK_PAGE)
      {
        u8* const last = m_untracked.data() + untracked + at;
        if (std::memcmp(last, region.data + at, SEEK_PAGE) == 0)
          continue;
        std::memcpy(last, region.data + at, SEEK_PAGE);
        add(BESIDE_SECTION, offset + at, last, SEEK_PAGE);
      }
      untracked += region.size;
    }
    offset += region.size;
  }
  return Cow::ForEachChange(m_cow_id, [&](u32 physical, const u8* live, u32 length) {
    if (physical >= FAKE_VMEM_PHYSICAL)
      add(BESIDE_SECTION, fake_vmem_offset + (physical - FAKE_VMEM_PHYSICAL), live, length);
    else if (physical >= MEM2_PHYSICAL)
      add(MEM2_SECTION, physical - MEM2_PHYSICAL, live, length);
    else
      add(MEM1_SECTION, physical, live, length);
  });
}
}  // namespace Rollback
