// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/DirectPacket.h"

#include <algorithm>
#include <array>
#include <bit>
#include <map>
#include <span>
#include <string_view>
#include <utility>
#include <vector>

#include "Core/Orca/Session/DirectLink.h"

namespace Orca::Net
{
namespace
{
// Bounds on what a packet may claim, checked before anything uses it.
constexpr int MAX_FRAME = 1 << 30;
constexpr int MAX_RESIMULATED = 1 << 20;
constexpr int MAX_STALLS = 1 << 20;
constexpr int MAX_ADVANTAGE = 1 << 20;
constexpr int MAX_RTT = 1 << 20;

namespace DirectWire
{
// V1: tag, 24 little-endian flag bits (low four select acks), sender, sequence, first and
// current frame, then the selected fields in bit order. Integers use unsigned LEB128 except
// fixed-width flags, checksum (LE64), seat IDs and counts (bytes). Pads are opaque SI bytes.
constexpr char VERSION = 1;
enum Flag : u32
{
  Resimulated = 1 << 4,
  Stalls = 1 << 5,
  Hitches = 1 << 6,
  Spared = 1 << 7,
  Overruns = 1 << 8,
  Advantage = 1 << 9,
  Rtt = 1 << 10,
  ChecksumFrame = 1 << 11,
  Checksum = 1 << 12,
  Roster = 1 << 13,
  Groups = 1 << 14,
  StartGate = 1 << 15,
  HistoryAck = 1 << 16,
  ValuesAck = 1 << 17,
  Leaving = 1 << 18,
  Park = 1 << 19,
  ParkWant = 1 << 20,
  ParkWake = 1 << 21,
  ParkWakePad = 1 << 22,
  TightOverruns = 1 << 23,
};
constexpr size_t MAX_STREAMS = MAX_SEATS + (MAX_SEATS - 1);
static_assert(MAX_SEATS == 4 && MAX_STREAMS <= 8 && MAX_PADS_IN_PACKET <= 127);

class Reader
{
public:
  explicit Reader(std::string_view bytes) : m_bytes(bytes) {}

  u8 Byte()
  {
    if (m_bytes.empty())
    {
      m_valid = false;
      return 0;
    }
    const u8 value = static_cast<u8>(m_bytes.front());
    m_bytes.remove_prefix(1);
    return value;
  }

  // Reject overlong encodings, overflow and out-of-range fields. No untrusted value returned
  // after an error is used as a size or index without a separate bounds check.
  int Number(int maximum = MAX_FRAME, int minimum = 0)
  {
    u64 value = 0;
    for (int shift = 0; shift <= 28; shift += 7)
    {
      const u8 byte = Byte();
      value |= static_cast<u64>(byte & 0x7f) << shift;
      if (byte < 0x80)
      {
        if ((shift == 0 || byte != 0) && value >= static_cast<u64>(minimum) &&
            value <= static_cast<u64>(maximum))
          return static_cast<int>(value);
        break;
      }
    }
    m_valid = false;
    return 0;
  }

  Pad Input()
  {
    Pad pad{};
    if (m_bytes.size() < pad.size())
      m_valid = false;
    else
    {
      std::copy_n(m_bytes.begin(), pad.size(), pad.begin());
      m_bytes.remove_prefix(pad.size());
    }
    return pad;
  }

  bool Valid() const { return m_valid; }
  bool Done() const { return m_valid && m_bytes.empty(); }

private:
  std::string_view m_bytes;
  bool m_valid = true;
};

bool Read(std::string_view bytes, Packet* packet, int slot)
{
  if (bytes.size() > DirectLink::MAX_PAYLOAD)
    return false;
  Packet p;
  Reader in(bytes);
  if (in.Byte() != VERSION)
    return false;
  u32 flags = 0;
  for (int shift = 0; shift < 24; shift += 8)
    flags |= static_cast<u32>(in.Byte()) << shift;
  p.seat = in.Byte();
  if (flags >= (1u << 24) || p.seat >= MAX_SEATS || p.seat != slot)
    return false;
  p.sequence = in.Number(MAX_FRAME - 1);
  p.first_frame = in.Number();
  p.current_frame = in.Number();
  for (int s = 0; s < MAX_SEATS; ++s)
    if (flags & (1u << s))
      p.ack[s] = in.Number();
  if (flags & Resimulated)
    p.resimulated = in.Number(MAX_RESIMULATED);
  if (flags & Stalls)
    p.stalls = in.Number(MAX_STALLS);
  if (flags & Hitches)
    p.hitches = in.Number(MAX_STALLS);
  if (flags & Spared)
    for (int& n : p.spared.emplace())
      n = in.Number(MAX_STALLS);
  if (flags & Overruns)
    for (int& n : p.overruns.emplace())
      n = in.Number(MAX_STALLS);
  if (flags & TightOverruns)
    for (int& n : p.tight_overruns.emplace())
      n = in.Number(MAX_STALLS);
  if (flags & Advantage)
  {
    const int zigzag = in.Number(2 * MAX_ADVANTAGE);
    p.advantage = (zigzag & 1) ? -(zigzag / 2) - 1 : zigzag / 2;
  }
  if (flags & Rtt)
    p.rtt = in.Number(MAX_RTT);
  if (flags & ChecksumFrame)
    p.checksum_frame = in.Number();
  if (flags & Checksum)
    for (int shift = 0; shift < 64; shift += 8)
      p.checksum |= static_cast<u64>(in.Byte()) << shift;
  if (flags & Roster)
    for (SeatPlan& plan : p.roster.emplace())
      plan = {in.Number(), in.Number(), in.Number()};
  if (flags & Groups)
  {
    if (!p.roster)
      return false;
    for (int& lead : p.groups.emplace())
    {
      lead = in.Byte() - 1;
      if (lead >= MAX_SEATS)
        return false;
    }
  }
  if (flags & StartGate)
  {
    const int from = in.Number(NEVER);
    p.start_gate = {from, in.Number(NEVER, from)};
  }
  if (flags & HistoryAck)
    p.history_ack = in.Number();
  if (flags & ValuesAck)
    p.values_ack = in.Number();
  p.leaving = (flags & Leaving) != 0;
  if (flags & Park)
  {
    ParkPlan& park = p.park.emplace();
    park.epoch = in.Number(MAX_FRAME, 1);
    park.seat = in.Byte();
    park.from = in.Number();
    park.until = in.Number();
    park.wake_frames = in.Byte();
    if (park.seat >= MAX_SEATS || park.wake_frames > 4)
      return false;
    park.wake_pad = in.Input();
  }
  if (flags & ParkWant)
    p.park_want = in.Number(MAX_FRAME, 1);
  if (flags & ParkWake)
    p.park_wake = in.Number(MAX_FRAME, 1);
  if (flags & ParkWakePad)
    p.park_wake_pad = in.Input();

  // One shared live count, ordered co-seat IDs, then independent departed ranges. Each mask
  // bit addresses a stream by position (lead, co-seats, departed), not by seat number.
  const size_t count = in.Byte();
  const size_t co_count = in.Byte();
  if (!in.Valid() || count > MAX_PADS_IN_PACKET || co_count >= MAX_SEATS)
    return false;
  std::array<std::span<Pad>, MAX_STREAMS> streams;
  size_t stream_count = 0;
  p.pads.resize(count);
  streams[stream_count++] = p.pads;
  p.co.reserve(co_count);
  std::array<bool, MAX_SEATS> seen{};
  seen[p.seat] = true;
  for (size_t i = 0; i < co_count; ++i)
  {
    const int seat = in.Byte();
    if (!in.Valid() || seat >= MAX_SEATS || seen[seat])
      return false;
    seen[seat] = true;
    streams[stream_count++] = p.co.emplace_back(seat, std::vector<Pad>(count)).second;
  }
  const size_t departed = in.Byte();
  if (!in.Valid() || departed >= MAX_SEATS)
    return false;
  size_t rows = count;
  for (size_t i = 0; i < departed; ++i)
  {
    const int seat = in.Byte();
    const int from = in.Number();
    const int until = in.Number(MAX_FRAME, from);
    const int first = in.Number(until, from);
    const int size = in.Byte();
    if (!in.Valid() || seat >= MAX_SEATS || p.departed.contains(seat) ||
        size > MAX_PADS_IN_PACKET || size > until - first)
      return false;
    auto& stay = p.departed[seat];
    stay = {from, until, first, std::vector<Pad>(size)};
    streams[stream_count++] = stay.pads;
    rows = std::max(rows, stay.pads.size());
  }

  for (size_t row = 0; row < rows; ++row)
  {
    unsigned changed = in.Byte();
    for (size_t i = 0; i < stream_count; ++i)
    {
      const auto stream = streams[i];
      if (row >= stream.size())
        continue;
      if (changed & (1u << i))
      {
        stream[row] = in.Input();
        changed &= ~(1u << i);
      }
      else if (row != 0)
        stream[row] = stream[row - 1];
      else
        return false;
    }
    if (!in.Valid() || changed != 0)
      return false;
  }
  if (!in.Done())
    return false;
  *packet = std::move(p);
  return true;
}
}  // namespace DirectWire
}  // namespace

std::string EncodeDirectPacket(const Packet& p)
{
  using namespace DirectWire;
  if (p.seat < 0 || p.seat >= MAX_SEATS || p.co.size() >= MAX_SEATS ||
      p.departed.size() >= MAX_SEATS || (p.groups && !p.roster))
    return {};

  std::string out;
  out.reserve(DirectLink::MAX_PAYLOAD);
  const auto byte = [&](u8 value) { out.push_back(static_cast<char>(value)); };
  const auto number = [&](u32 value) {
    while (value >= 0x80)
    {
      byte(static_cast<u8>(value | 0x80));
      value >>= 7;
    }
    byte(static_cast<u8>(value));
  };
  const auto input = [&](const Pad& pad) { out.append(pad.begin(), pad.end()); };

  byte(VERSION);
  out.resize(4);  // Patch flags once all optional fields are known.
  u32 flags = 0;
  const auto field = [&](u32 bit, int value) {
    flags |= bit;
    number(value);
  };
  byte(static_cast<u8>(p.seat));
  number(p.sequence);
  number(p.first_frame);
  number(p.current_frame);
  for (int s = 0; s < MAX_SEATS; ++s)
    if (p.ack[s] >= 0)
      field(1u << s, p.ack[s]);
  if (p.resimulated >= 0)
    field(Resimulated, std::min(p.resimulated, MAX_RESIMULATED));
  if (p.stalls >= 0)
    field(Stalls, std::min(p.stalls, MAX_STALLS));
  if (p.hitches >= 0)
    field(Hitches, std::min(p.hitches, MAX_STALLS));
  if (p.spared)
  {
    flags |= Spared;
    for (int n : *p.spared)
      number(std::clamp(n, 0, MAX_STALLS));
  }
  if (p.overruns)
  {
    flags |= Overruns;
    for (int n : *p.overruns)
      number(std::clamp(n, 0, MAX_STALLS));
  }
  if (p.tight_overruns)
  {
    flags |= TightOverruns;
    for (int n : *p.tight_overruns)
      number(std::clamp(n, 0, MAX_STALLS));
  }
  if (p.advantage)
  {
    flags |= Advantage;
    const u32 bits = static_cast<u32>(std::clamp(*p.advantage, -MAX_ADVANTAGE, MAX_ADVANTAGE));
    number((bits << 1) ^ (0u - (bits >> 31)));
  }
  if (p.rtt)
    field(Rtt, std::clamp(*p.rtt, 0, MAX_RTT));
  if (p.checksum_frame)
    field(ChecksumFrame, *p.checksum_frame);
  if (p.checksum != 0)
  {
    flags |= Checksum;
    for (int shift = 0; shift < 64; shift += 8)
      byte(static_cast<u8>(p.checksum >> shift));
  }
  if (p.roster)
  {
    flags |= Roster;
    for (const SeatPlan& plan : *p.roster)
    {
      number(plan.plug_from);
      number(plan.unplug_from);
      number(plan.live_from);
    }
  }
  if (p.groups)
  {
    flags |= Groups;
    for (int lead : *p.groups)
    {
      if (lead < -1 || lead >= MAX_SEATS)
        return {};
      byte(static_cast<u8>(lead + 1));
    }
  }
  if (p.start_gate)
  {
    field(StartGate, p.start_gate->first);
    number(p.start_gate->second);
  }
  if (p.history_ack >= 0)
    field(HistoryAck, p.history_ack);
  if (p.values_ack >= 0)
    field(ValuesAck, p.values_ack);
  if (p.leaving)
    flags |= Leaving;
  if (p.park)
  {
    const ParkPlan& park = *p.park;
    if (park.seat < 0 || park.seat >= MAX_SEATS || park.wake_frames < 0 || park.wake_frames > 4)
      return {};
    field(Park, park.epoch);
    byte(static_cast<u8>(park.seat));
    number(park.from);
    number(park.until);
    byte(static_cast<u8>(park.wake_frames));
    input(park.wake_pad);
  }
  if (p.park_want)
    field(ParkWant, p.park_want);
  if (p.park_wake)
    field(ParkWake, p.park_wake);
  if (p.park_wake_pad)
  {
    flags |= ParkWakePad;
    input(*p.park_wake_pad);
  }
  for (int i = 0; i < 3; ++i)
    out[1 + i] = static_cast<char>(flags >> (8 * i));

  // A row contains one frame from each stream that still has data. Reserve the counts now,
  // then fill in the actual prefix lengths once we know how many complete rows fit.
  struct Stream
  {
    std::span<const Pad> pads;
    size_t count_offset;
  };
  std::array<Stream, MAX_STREAMS> streams;
  size_t stream_count = 0;
  const size_t live_count = out.size();
  streams[stream_count++] = {p.pads, live_count};
  byte(0);
  byte(static_cast<u8>(p.co.size()));
  std::array<bool, MAX_SEATS> seen{};
  seen[p.seat] = true;
  for (const auto& [seat, pads] : p.co)
  {
    if (seat < 0 || seat >= MAX_SEATS || seen[seat] || pads.size() != p.pads.size())
      return {};
    seen[seat] = true;
    byte(static_cast<u8>(seat));
    streams[stream_count++] = {pads, live_count};
  }
  byte(static_cast<u8>(p.departed.size()));
  size_t rows = p.pads.size();
  for (const auto& [seat, stay] : p.departed)
  {
    if (seat < 0 || seat >= MAX_SEATS)
      return {};
    byte(static_cast<u8>(seat));
    number(stay.from);
    number(stay.until);
    number(stay.first_frame);
    streams[stream_count++] = {stay.pads, out.size()};
    byte(0);
    rows = std::max(rows, stay.pads.size());
  }

  if (out.size() > DirectLink::MAX_PAYLOAD)
    return {};
  size_t row = 0;
  for (; row < std::min<size_t>(rows, MAX_PADS_IN_PACKET); ++row)
  {
    unsigned changed = 0;
    for (size_t i = 0; i < stream_count; ++i)
    {
      const auto pads = streams[i].pads;
      if (row < pads.size() && (row == 0 || pads[row] != pads[row - 1]))
        changed |= 1u << i;
    }
    if (out.size() + 1 + std::popcount(changed) * sizeof(Pad) > DirectLink::MAX_PAYLOAD)
      break;
    byte(static_cast<u8>(changed));
    for (size_t i = 0; i < stream_count; ++i)
      if (changed & (1u << i))
        input(streams[i].pads[row]);
  }
  for (size_t i = 0; i < stream_count; ++i)
    out[streams[i].count_offset] = static_cast<char>(std::min(row, streams[i].pads.size()));
  return out;
}

bool DecodeDirectPacket(const std::string& payload, int slot, Packet* packet)
{
  return DirectWire::Read(payload, packet, slot);
}
}  // namespace Orca::Net
