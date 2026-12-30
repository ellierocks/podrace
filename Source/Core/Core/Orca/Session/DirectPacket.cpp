// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/DirectPacket.h"

#include <algorithm>
#include <string_view>
#include <utility>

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
// The inputs come last: their count, two zero bytes, then for each frame a 1 and its pad, or a 0
// when it repeats the one before. The zero bytes and bits 13 to 18 are reserved.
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
  Reserved = 0x3f << 13,
  Park = 1 << 19,
  ParkWant = 1 << 20,
  ParkWake = 1 << 21,
  ParkWakePad = 1 << 22,
  TightOverruns = 1 << 23,
};
static_assert(MAX_SEATS == 4 && MAX_PADS_IN_PACKET <= 127);
// Every field at its longest is under 200 bytes, so a packet always fits in one datagram.
static_assert(200 + MAX_PADS_IN_PACKET * (1 + sizeof(Pad)) <= DirectLink::MAX_PAYLOAD);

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
  if ((flags & Reserved) || p.seat >= MAX_SEATS || p.seat != slot)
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

  const size_t count = in.Byte();
  if (in.Byte() != 0 || in.Byte() != 0 || !in.Valid() || count > MAX_PADS_IN_PACKET)
    return false;
  p.pads.resize(count);
  for (size_t i = 0; i < count; ++i)
  {
    const u8 changed = in.Byte();
    if (changed > 1 || (changed == 0 && i == 0))
      return false;
    p.pads[i] = changed ? in.Input() : p.pads[i - 1];
    if (!in.Valid())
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
  if (p.seat < 0 || p.seat >= MAX_SEATS)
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

  const size_t count = std::min<size_t>(p.pads.size(), MAX_PADS_IN_PACKET);
  byte(static_cast<u8>(count));
  byte(0);
  byte(0);
  for (size_t i = 0; i < count; ++i)
  {
    const bool changed = i == 0 || p.pads[i] != p.pads[i - 1];
    byte(changed ? 1 : 0);
    if (changed)
      input(p.pads[i]);
  }
  return out;
}

bool DecodeDirectPacket(const std::string& payload, int slot, Packet* packet)
{
  return DirectWire::Read(payload, packet, slot);
}
}  // namespace Orca::Net
