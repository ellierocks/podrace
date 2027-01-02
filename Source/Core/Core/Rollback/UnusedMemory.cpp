// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/UnusedMemory.h"

#include <algorithm>
#include <cstring>
#include <memory>
#include <optional>
#include <span>

#include <xxh3.h>

#include "Common/Swap.h"
#include "Core/HW/GPFifo.h"
#include "Core/HW/Memmap.h"
#include "Core/Orca/Games/Lsw1/Nameplates.h"
#include "Core/Orca/Profile.h"
#include "Core/System.h"
#include "VideoCommon/BPMemory.h"
#include "VideoCommon/CPMemory.h"
#include "VideoCommon/CommandProcessor.h"
#include "VideoCommon/Fifo.h"
#include "VideoCommon/OpcodeDecoding.h"
#include "VideoCommon/VertexLoader_Color.h"
#include "VideoCommon/VertexLoader_Normal.h"
#include "VideoCommon/VertexLoader_Position.h"
#include "VideoCommon/VertexLoader_TextCoord.h"

namespace Rollback
{
namespace
{
// The render stream: two halves, filled in turn, a frame each (nustream.c of the decompilation).
constexpr u32 HALVES = 0x8040A368;  // The address of each
constexpr u32 FILLING = 0x80407ED0;
constexpr u32 HALF_SIZE = 0x80407ED4;
constexpr u32 CURSOR = 0x8040AD00;  // Where it is written next, in the half being filled

constexpr u32 MEM1_BASE = 0x80000000;
constexpr u32 BURST = 32;

struct Ring
{
  u32 base = 0;
  u32 end = 0;
  // What the chip hasn't read yet. It may go on at the base.
  u32 read = 0;
  u32 waiting = 0;
};

std::optional<Ring> CommandRing(Core::System& system, bool drawn)
{
  const auto& fifo = system.GetCommandProcessor().GetFifo();
  Ring ring{.base = fifo.CPBase.load(std::memory_order_relaxed)};
  // Of the last burst in the ring.
  const u32 last = fifo.CPEnd.load(std::memory_order_relaxed);
  if (ring.base % BURST != 0 || last % BURST != 0 || last <= ring.base ||
      last + BURST > system.GetMemory().GetRamSizeReal())
  {
    return std::nullopt;
  }
  ring.end = last + BURST;
  ring.read = ring.base;
  if (!drawn)
    return ring;
  // Otherwise the game is writing commands to somewhere else.
  if (fifo.bFF_GPLinkEnable.load(std::memory_order_relaxed) == 0)
    return std::nullopt;
  ring.waiting = fifo.CPReadWriteDistance.load(std::memory_order_relaxed);
  if (ring.waiting == 0)
    return ring;
  ring.read = fifo.CPReadPointer.load(std::memory_order_relaxed);
  if (ring.read < ring.base || ring.read >= ring.end || ring.waiting > ring.end - ring.base)
    return std::nullopt;
  return ring;
}

// Finds what commands that the chip hasn't run yet will read from memory: lists of more commands,
// vertices and matrices.
class WaitingCommands final : public OpcodeDecoder::Callback
{
public:
  WaitingCommands(std::span<const u8> ram, std::span<const MemoryRange> stream)
      : m_ram(ram), m_stream(stream), m_cp(g_main_cp_state)
  {
    for (u32 unit = 0; unit < 8; ++unit)
      Texture(bpmem.tex.GetUnit(unit).texImage3.hex);
    Texture(bpmem.tmem_config.tlut_src);
    Texture(bpmem.tmem_config.preload_addr);
  }

  // False if it isn't known what all of them read.
  bool Run(std::span<const u8> commands)
  {
    const u32 size = static_cast<u32>(commands.size());
    return OpcodeDecoder::Run(commands.data(), size, *this) == size && m_known;
  }
  const std::vector<MemoryRange>& Reads() const { return m_reads; }

  OPCODE_CALLBACK(void OnXF(u16 address, u8 count, const u8* data)) {}
  OPCODE_CALLBACK(void OnCP(u8 command, u32 value)) { m_cp.LoadCPReg(command, value); }
  OPCODE_CALLBACK(void OnBP(u8 command, u32 value))
  {
    if ((command & 0xDC) == BPMEM_TX_SETIMAGE3 || command == BPMEM_LOADTLUT0 ||
        command == BPMEM_PRELOAD_ADDR)
    {
      Texture(value);
    }
  }
  OPCODE_CALLBACK(void OnIndexedLoad(CPArray array, u32 index, u16 address, u8 size))
  {
    Reads(m_cp.array_bases[array] + m_cp.array_strides[array] * index, size * sizeof(u32));
  }
  OPCODE_CALLBACK_NOINLINE(void OnPrimitiveCommand(OpcodeDecoder::Primitive primitive, u8 vat,
                                                   u32 vertex_size, u16 num_vertices,
                                                   const u8* vertex_data))
  {
    const TVtxDesc& desc = m_cp.vtx_desc;
    const VAT& attr = m_cp.vtx_attr[vat];
    u32 offset = desc.low.PosMatIdx ? 1 : 0;
    for (const auto index : desc.low.TexMatIdx)
      offset += index ? 1 : 0;
    const auto component = [&](CPArray array, VertexComponentFormat format, u32 size, u32 read_size,
                               u32 indexes = 1) {
      if (IsIndexed(format) && num_vertices != 0)
      {
        const u32 index_size = format == VertexComponentFormat::Index16 ? 2 : 1;
        u32 first = 0xFFFF;
        u32 last = 0;
        for (u32 i = 0; i < num_vertices; ++i)
        {
          for (u32 j = 0; j < indexes; ++j)
          {
            const u8* const at = vertex_data + i * vertex_size + offset + j * index_size;
            const u32 index = index_size == 2 ? Common::swap16(at) : *at;
            // The highest one leaves its vertex out.
            if (array == CPArray::Position && index == (index_size == 2 ? 0xFFFFu : 0xFFu))
              continue;
            first = std::min(first, index);
            last = std::max(last, index);
          }
        }
        const u32 stride = m_cp.array_strides[array];
        if (first <= last)
          Reads(m_cp.array_bases[array] + first * stride, (last - first) * stride + read_size);
      }
      offset += size;
    };
    const auto& g0 = attr.g0;
    component(CPArray::Position, desc.low.Position,
              VertexLoader_Position::GetSize(desc.low.Position, g0.PosFormat, g0.PosElements),
              VertexLoader_Position::GetSize(VertexComponentFormat::Direct, g0.PosFormat,
                                             g0.PosElements));
    component(CPArray::Normal, desc.low.Normal,
              VertexLoader_Normal::GetSize(desc.low.Normal, g0.NormalFormat, g0.NormalElements,
                                           g0.NormalIndex3),
              VertexLoader_Normal::GetSize(VertexComponentFormat::Direct, g0.NormalFormat,
                                           g0.NormalElements, g0.NormalIndex3),
              g0.NormalIndex3 && g0.NormalElements == NormalComponentCount::NTB ? 3 : 1);
    for (u32 i = 0; i < desc.low.Color.Size(); ++i)
    {
      const auto format = attr.GetColorFormat(i);
      component(CPArray::Color0 + i, desc.low.Color[i],
                VertexLoader_Color::GetSize(desc.low.Color[i], format),
                VertexLoader_Color::GetSize(VertexComponentFormat::Direct, format));
    }
    for (u32 i = 0; i < desc.high.TexCoord.Size(); ++i)
    {
      const auto format = attr.GetTexFormat(i);
      const auto elements = attr.GetTexElements(i);
      component(CPArray::TexCoord0 + i, desc.high.TexCoord[i],
                VertexLoader_TextCoord::GetSize(desc.high.TexCoord[i], format, elements),
                VertexLoader_TextCoord::GetSize(VertexComponentFormat::Direct, format, elements));
    }
    m_known = m_known && offset == vertex_size;
  }
  OPCODE_CALLBACK_NOINLINE(void OnDisplayList(u32 address, u32 size))
  {
    const u32 offset = address & 0x3FFFFFFF;
    if (m_in_list || offset > m_ram.size() || size > m_ram.size() - offset)
    {
      m_known = false;
      return;
    }
    Reads(address, size);
    m_in_list = true;
    OpcodeDecoder::Run(m_ram.data() + offset, size, *this);
    m_in_list = false;
  }
  OPCODE_CALLBACK(void OnNop(u32 count)) {}
  OPCODE_CALLBACK(void OnUnknown(u8 opcode, const u8* data))
  {
    // The chip skips these two (RunCommand in OpcodeDecoding.cpp).
    if (opcode != 0x44 && opcode != 0x48)
      m_known = false;
  }
  OPCODE_CALLBACK(void OnCommand(const u8* data, u32 size)) {}
  OPCODE_CALLBACK(CPState& GetCPState()) { return m_cp; }

private:
  void Reads(u32 address, u32 size)
  {
    const u32 offset = address & 0x3FFFFFFF;
    for (const MemoryRange& range : m_stream)
    {
      if (offset < range.offset + range.size && offset + size > range.offset)
      {
        m_reads.push_back({offset, size});
        return;
      }
    }
  }
  // No texture is in the stream, so there is nothing here that finds how large one is.
  void Texture(u32 base)
  {
    const u32 offset = (base & 0xFFFFFF) << 5;
    for (const MemoryRange& range : m_stream)
      m_known = m_known && (offset < range.offset || offset >= range.offset + range.size);
  }

  std::span<const u8> m_ram;
  std::span<const MemoryRange> m_stream;
  CPState m_cp;
  std::vector<MemoryRange> m_reads;
  bool m_in_list = false;
  bool m_known = true;
};

// In order, and those that touch as one.
void Join(std::vector<MemoryRange>* ranges)
{
  std::erase_if(*ranges, [](const MemoryRange& range) { return range.size == 0; });
  std::ranges::sort(*ranges, {}, &MemoryRange::offset);
  std::vector<MemoryRange> joined;
  for (const MemoryRange& range : *ranges)
  {
    if (joined.empty() || range.offset > joined.back().offset + joined.back().size)
    {
      joined.push_back(range);
      continue;
    }
    MemoryRange& before = joined.back();
    before.size = std::max(before.offset + before.size, range.offset + range.size) - before.offset;
  }
  *ranges = std::move(joined);
}

// Both in order. To the byte, as the game leaves some of what lies between unset.
std::vector<MemoryRange> Without(const std::vector<MemoryRange>& ranges,
                                 const std::vector<MemoryRange>& used)
{
  std::vector<MemoryRange> left;
  auto next = used.begin();
  for (const MemoryRange& range : ranges)
  {
    const u32 end = range.offset + range.size;
    u32 at = range.offset;
    while (next != used.end() && next->offset + next->size <= at)
      ++next;
    for (auto it = next; it != used.end() && it->offset < end; ++it)
    {
      if (it->offset > at)
        left.push_back({at, it->offset - at});
      at = it->offset + it->size;
    }
    if (at < end)
      left.push_back({at, end - at});
  }
  return left;
}

// Takes out of the stream what the chip has yet to read there. False if that isn't known.
bool KeepWhatIsDrawnNext(Core::System& system, const Ring& ring, std::vector<MemoryRange>* stream)
{
  // With a video thread the chip has read all of the ring (Fifo::SyncGPU), or it isn't known how
  // far it got.
  if (system.IsDualCoreMode() &&
      (ring.waiting != 0 || !system.GetFifo().UseDeterministicGPUThread()))
  {
    return false;
  }
  auto& memory = system.GetMemory();
  const std::span<const u8> ram{memory.GetRAM(), memory.GetRamSizeReal()};
  const auto begun = system.GetFifo().Undecoded();
  const auto gathered = system.GetGPFifo().Gathered();
  const u32 to_end = std::min(ring.waiting, ring.end - ring.read);
  std::vector<u8> commands(begun.begin(), begun.end());
  const auto add = [&](std::span<const u8> bytes) {
    commands.insert(commands.end(), bytes.begin(), bytes.end());
  };
  add(ram.subspan(ring.read, to_end));
  add(ram.subspan(ring.base, ring.waiting - to_end));
  add(gathered);
  WaitingCommands waiting(ram, *stream);
  if (!waiting.Run(commands))
    return false;
  std::vector<MemoryRange> reads = waiting.Reads();
  Join(&reads);
  Join(stream);
  *stream = Without(*stream, reads);
  return true;
}
}  // namespace

std::vector<MemoryRange> UnusedMemory(Core::System& system, bool drawn)
{
  const Orca::Profile* const profile = Orca::ActiveProfile();
  if (!profile || profile->game_id != Orca::UX::Lsw1::GAME_ID)
    return {};
  auto& memory = system.GetMemory();
  const u8* const ram = memory.GetRAM();
  const u32 ram_size = memory.GetRamSizeReal();
  const auto read = [&](u32 address) {
    u32 value;
    std::memcpy(&value, ram + (address - MEM1_BASE), sizeof(value));
    return Common::swap32(value);
  };

  const std::optional<Ring> ring = CommandRing(system, drawn);
  if (!ring)
    return {};
  std::vector<MemoryRange> ranges;
  const u32 halves[2] = {read(HALVES) - MEM1_BASE, read(HALVES + 4) - MEM1_BASE};
  const u32 size = read(HALF_SIZE);
  const u32 filling = read(FILLING);
  const u32 cursor = read(CURSOR) - MEM1_BASE;
  if (filling < 2 && size != 0 && size < ram_size && halves[0] < ram_size - size &&
      halves[1] < ram_size - size && cursor >= halves[filling] &&
      cursor <= halves[filling] + size &&
      std::max(halves[0], halves[1]) - std::min(halves[0], halves[1]) >= size)
  {
    ranges.push_back({halves[filling ^ 1], size});
    ranges.push_back({cursor, halves[filling] + size - cursor});
    if (drawn && !KeepWhatIsDrawnNext(system, *ring, &ranges))
      ranges.clear();
  }
  const u32 write =
      ring->base + (ring->read - ring->base + ring->waiting) % (ring->end - ring->base);
  if (ring->waiting == 0)
    ranges.push_back({ring->base, ring->end - ring->base});
  else if (write > ring->read)
    ranges.insert(ranges.end(),
                  {{ring->base, ring->read - ring->base}, {write, ring->end - write}});
  else
    ranges.push_back({write, ring->read - write});

  Join(&ranges);
  return ranges;
}

u64 UsedRamHash(Core::System& system)
{
  auto& memory = system.GetMemory();
  const std::unique_ptr<XXH3_state_t, decltype(&XXH3_freeState)> hash(XXH3_createState(),
                                                                      &XXH3_freeState);
  XXH3_64bits_reset(hash.get());
  const auto ranges = UnusedMemory(system, false);
  XXH3_64bits_update(hash.get(), ranges.data(), ranges.size() * sizeof(MemoryRange));
  const u8* const ram = memory.GetRAM();
  std::size_t at = 0;
  for (const MemoryRange& range : ranges)
  {
    XXH3_64bits_update(hash.get(), ram + at, range.offset - at);
    at = std::size_t{range.offset} + range.size;
  }
  XXH3_64bits_update(hash.get(), ram + at, memory.GetRamSize() - at);
  if (memory.GetEXRAM())
    XXH3_64bits_update(hash.get(), memory.GetEXRAM(), memory.GetExRamSize());
  return XXH3_64bits_digest(hash.get());
}
}  // namespace Rollback
