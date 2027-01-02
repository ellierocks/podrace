// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/PodraceReplay.h"

#include <algorithm>
#include <cstring>
#include <iterator>
#include <utility>
#include <vector>

#include <fmt/format.h>
#include <xxh3.h>
#include <zstd.h>

#include "Common/FileUtil.h"
#include "Core/Rollback/SharedFile.h"
#include "Common/Logging/Log.h"
#include "Core/Rollback/PodraceReplayFormat.h"

namespace Rollback::PodraceReplay
{
namespace
{
// Adds a FRAMES chunk's frames, which have to follow the ones in `frames`. `raw` is only kept for
// its memory.
bool DecodeFrames(std::span<const u8> payload, std::vector<u8>* raw,
                  std::vector<Loopback::RecordedFrame>* frames)
{
  if (payload.size() < kFramesPrefixSize)
    return false;
  const u32 first_frame = ReadU32(payload.data());
  const u16 frame_count = ReadU16(payload.data() + 4);
  const u8 ports = payload[6];
  const u8 checksum_count = payload[7];
  if (frame_count == 0 || (ports != 2 && ports != 4) || first_frame != frames->size())
    return false;

  const size_t lanes = static_cast<size_t>(ports) * kPadBytes;
  const size_t expected_raw =
      static_cast<size_t>(frame_count) * lanes + static_cast<size_t>(checksum_count) * 10;
  raw->resize(expected_raw);
  const size_t decompressed =
      ZSTD_decompress(raw->data(), raw->size(), payload.data() + kFramesPrefixSize,
                      payload.size() - kFramesPrefixSize);
  if (ZSTD_isError(decompressed) || decompressed != expected_raw)
    return false;

  const size_t base = frames->size();
  frames->resize(base + frame_count);
  std::vector<u8> prev(lanes, 0);
  for (size_t f = 0; f < frame_count; ++f)
  {
    Loopback::RecordedFrame& dst = (*frames)[base + f];
    for (u8 p = 0; p < Orca::Net::MAX_SEATS; ++p)
      dst.pads[p] = Orca::Net::UNPLUGGED_PAD;
    for (u8 p = 0; p < ports; ++p)
    {
      for (size_t b = 0; b < kPadBytes; ++b)
      {
        const size_t lane = static_cast<size_t>(p) * kPadBytes + b;
        const u8 val = (*raw)[lane * frame_count + f] ^ prev[lane];
        prev[lane] = val;
        dst.pads[p][b] = val;
      }
    }
  }
  const u8* cs = raw->data() + static_cast<size_t>(frame_count) * lanes;
  for (u8 i = 0; i < checksum_count; ++i)
  {
    const u16 offset = ReadU16(cs + i * 10);
    if (offset < frame_count)
      (*frames)[base + offset].checksum = ReadU64(cs + i * 10 + 2);
  }
  return true;
}

void DecodeMarkers(std::span<const u8> payload, std::vector<Marker>* markers)
{
  for (size_t off = 0; off + 12 <= payload.size(); off += 12)
  {
    Marker m;
    m.frame = ReadU32(payload.data() + off);
    m.kind = payload[off + 4];
    m.flags = payload[off + 5];
    m.value = static_cast<s32>(ReadU32(payload.data() + off + 8));
    markers->push_back(m);
  }
}

bool KnownVersion(u16 version)
{
  return version == kVersion || version == kDiscStateVersion;
}

}  // namespace

bool IsRepairedAfter(std::span<const u32> repairs, u32 frame)
{
  // The players compare a checksum within a second or two, and the repair follows at once.
  constexpr u32 SOON = 300;
  return std::ranges::any_of(repairs, [&](u32 at) { return at > frame && at - frame <= SOON; });
}

std::optional<u32> KeptPictureMarker(std::span<const Marker> markers, u32 frame)
{
  std::optional<u32> last;
  for (const Marker& m : markers)
  {
    const bool begins = m.kind == kMarkerPause || (m.kind == kMarkerLoad && m.flags != 0) ||
                        (m.kind == kMarkerKeptPicture && m.flags != kKeptPictureGone);
    if (begins && m.frame <= frame && m.frame >= last.value_or(0))
      last = m.frame;
  }
  return last;
}

std::optional<u32> FrozenSince(std::span<const Marker> markers, u32 frame)
{
  std::optional<u32> since;
  for (const Marker& m : markers)
  {
    if (m.kind != kMarkerFrozen)
      continue;
    if (m.frame > frame)
      break;
    // Whoever starts in the middle of it notes that again.
    if (m.flags == 0)
      since.reset();
    else if (!since)
      since = m.frame;
  }
  return since;
}

bool HasMagic(const std::string& path)
{
  SharedFileCursor probe(path);
  if (!probe.IsOpen())
    return false;
  u8 magic[4]{};
  return probe.ReadBytes(magic, sizeof(magic)) && std::memcmp(magic, kMagic, 4) == 0;
}

void ReadHeaderMetadata(const std::string& path, std::string* meta_json, std::vector<u8>* codes)
{
  meta_json->clear();
  codes->clear();
  SharedFileCursor file(path);
  if (!file.IsOpen())
    return;
  const u64 file_size = file.GetSize();
  if (file_size < kHeaderSize)
    return;
  u8 header[kHeaderSize]{};
  if (!file.ReadBytes(header, sizeof(header)) || std::memcmp(header, kMagic, 4) != 0 ||
      !KnownVersion(ReadU16(header + 4)))
  {
    return;
  }
  u64 pos = kHeaderSize;
  while (pos + kChunkHeaderSize <= file_size)
  {
    u8 ch[kChunkHeaderSize]{};
    if (!file.ReadBytes(ch, sizeof(ch)))
      break;
    const u8 tag = ch[0];
    const u32 len = ReadU32(ch + 1);
    pos += kChunkHeaderSize;
    if (len > file_size - pos)
      break;
    if (tag == kTagMeta)
    {
      meta_json->resize(len);
      if (len > 0 && !file.ReadBytes(meta_json->data(), len))
        meta_json->clear();
      pos += len;
    }
    else if (tag == kTagCodes)
    {
      codes->resize(len);
      if (len > 0 && !file.ReadBytes(codes->data(), len))
        codes->clear();
      pos += len;
    }
    else
    {
      break;
    }
  }
}

std::string ReadMeta(const std::string& path)
{
  std::string meta;
  std::vector<u8> codes;
  ReadHeaderMetadata(path, &meta, &codes);
  return meta;
}

void EncodeRoom(const RoomSplit& room, std::vector<u8>* out)
{
  const size_t length = std::min<size_t>(room.name.size(), 63);
  AppendU32(*out, room.start_frame);
  AppendU32(*out, room.end_frame);
  AppendU32(*out, static_cast<u32>(room.level));
  out->insert(out->end(), {room.kind, room.flags, static_cast<u8>(length), 0});
  out->insert(out->end(), room.name.data(), room.name.data() + length);
}

std::vector<RoomSplit> DecodeRooms(std::span<const u8> payload)
{
  std::vector<RoomSplit> rooms;
  while (payload.size() >= 16)
  {
    const size_t length = payload[14];
    if (payload.size() - 16 < length)
      break;
    rooms.push_back({ReadU32(payload.data()), ReadU32(payload.data() + 4),
                     static_cast<s32>(ReadU32(payload.data() + 8)), payload[12], payload[13],
                     std::string(reinterpret_cast<const char*>(payload.data() + 16), length)});
    payload = payload.subspan(16 + length);
  }
  return rooms;
}

std::vector<u8> ReadStates(const std::string& path)
{
  SharedFileCursor file(path);
  const u64 size = file.GetSize();
  std::vector<u8> states;
  for (u64 pos = kHeaderSize; pos + kChunkHeaderSize <= size;)
  {
    u8 head[kChunkHeaderSize]{};
    if (!file.Seek(pos) || !file.ReadBytes(head, sizeof(head)))
      break;
    const u32 length = ReadU32(head + 1);
    pos += kChunkHeaderSize;
    if (length > size - pos)
      break;
    // The launcher's signature, and the frame at which the console was turned on. This file begins
    // there, so others are for a later part of it, which the launcher would have cut out.
    constexpr u32 kSignature = 32;
    u8 boot[4]{};
    if (head[0] == kTagStates && length > kSignature + sizeof(boot) &&
        file.Seek(pos + kSignature) && file.ReadBytes(boot, sizeof(boot)) && ReadU32(boot) == 0)
    {
      states.resize(length - kSignature - sizeof(boot));
      if (!file.ReadBytes(states.data(), states.size()))
        return {};
    }
    pos += length;
  }
  return states;
}

Loaded Load(const std::string& path)
{
  Loaded loaded;
  if (!HasMagic(path))
  {
    std::vector<u32> repairs;
    loaded.frames = Loopback::LoadRecording(path, &repairs);
    for (const u32 frame : repairs)
      loaded.markers.push_back({frame, kMarkerDesync, 1, 0});
    return loaded;
  }

  SharedFileCursor file(path);
  if (!file.IsOpen())
    return loaded;

  u8 header[kHeaderSize]{};
  if (!file.ReadBytes(header, sizeof(header)))
    return loaded;
  if (std::memcmp(header, kMagic, 4) != 0 || !KnownVersion(ReadU16(header + 4)))
    return loaded;

  const u64 file_size = file.GetSize();
  u64 pos = kHeaderSize;
  std::vector<u8> payload;
  std::vector<u8> raw;

  while (pos + kChunkHeaderSize <= file_size)
  {
    u8 chunk_hdr[kChunkHeaderSize]{};
    if (!file.ReadBytes(chunk_hdr, sizeof(chunk_hdr)))
      break;
    const u8 tag = chunk_hdr[0];
    const u32 len = ReadU32(chunk_hdr + 1);
    pos += kChunkHeaderSize;
    if (len > file_size - pos)
      break;  // Truncated trailing chunk from a crash: keep all complete chunks before it.

    if (tag == kTagState)
    {
      if (len < kStatePrefixSize)
      {
        loaded.frames.clear();
        loaded.initial_state.reset();
        return loaded;
      }
      payload.resize(len);
      if (!file.ReadBytes(payload.data(), len))
      {
        loaded.frames.clear();
        loaded.initial_state.reset();
        return loaded;
      }
      pos += len;

      const u32 state_size = ReadU32(payload.data());
      const u32 mem1_size = ReadU32(payload.data() + 4);
      const u32 mem2_size = ReadU32(payload.data() + 8);
      const u32 l1_size = ReadU32(payload.data() + 12);
      const u64 total = static_cast<u64>(state_size) + mem1_size + mem2_size + l1_size;
      if (total == 0 || total > kMaxStateRawBytes)
      {
        loaded.frames.clear();
        loaded.initial_state.reset();
        return loaded;
      }
      raw.resize(static_cast<size_t>(total));
      const size_t decompressed = ZSTD_decompress(
          raw.data(), raw.size(), payload.data() + kStatePrefixSize, len - kStatePrefixSize);
      if (ZSTD_isError(decompressed) || decompressed != raw.size())
      {
        ERROR_LOG_FMT(ROLLBACK, "Replay: corrupt state chunk in {}", path);
        loaded.frames.clear();
        loaded.initial_state.reset();
        return loaded;
      }
      Rollback::MachineImage image;
      const u8* cursor = raw.data();
      image.state.assign(cursor, cursor + state_size);
      cursor += state_size;
      image.mem1.assign(cursor, cursor + mem1_size);
      cursor += mem1_size;
      image.mem2.assign(cursor, cursor + mem2_size);
      cursor += mem2_size;
      image.l1_cache.assign(cursor, cursor + l1_size);
      loaded.initial_state = std::move(image);
      continue;
    }

    if (tag == kTagDiscState)
    {
      const auto fail = [&](std::string error) {
        ERROR_LOG_FMT(ROLLBACK, "Replay: {} ({})", error, path);
        loaded.frames.clear();
        loaded.initial_state.reset();
        loaded.error = std::move(error);
        return loaded;
      };
      constexpr size_t kFixed = 16 + 8 + 4 + 2;
      payload.resize(len);
      if (len < kFixed || !file.ReadBytes(payload.data(), len))
        return fail("its starting state is damaged");
      pos += len;
      const u32 state_size = ReadU32(payload.data());
      const u32 mem1_size = ReadU32(payload.data() + 4);
      const u32 mem2_size = ReadU32(payload.data() + 8);
      const u32 l1_size = ReadU32(payload.data() + 12);
      const u64 image_hash = ReadU64(payload.data() + 16);
      const u32 ref_count = ReadU32(payload.data() + 24);
      const u16 id_len = ReadU16(payload.data() + 28);
      const u64 total = static_cast<u64>(state_size) + mem1_size + mem2_size + l1_size;
      const u64 refs_size = static_cast<u64>(ref_count) * 20;
      if (total == 0 || total > kMaxStateRawBytes || refs_size > kMaxStateRawBytes ||
          len < kFixed + id_len)
      {
        return fail("its starting state is damaged");
      }
      const std::string disc_id(reinterpret_cast<const char*>(payload.data() + kFixed), id_len);
      raw.resize(static_cast<size_t>(refs_size + total));
      const size_t body = kFixed + id_len;
      const size_t decompressed =
          ZSTD_decompress(raw.data(), raw.size(), payload.data() + body, len - body);
      if (ZSTD_isError(decompressed) || decompressed != raw.size())
        return fail("its starting state is damaged");

      std::vector<DiscRefs::Ref> refs(ref_count);
      for (u32 i = 0; i < ref_count; ++i)
      {
        const u8* at = raw.data() + static_cast<size_t>(i) * 20;
        refs[i] = {ReadU64(at), ReadU64(at + 8), ReadU32(at + 16)};
      }
      u8* image_data = raw.data() + refs_size;
      if (!DiscRefs::Restore(DiscRefs::BootDisc(), refs, image_data, static_cast<size_t>(total)) ||
          XXH3_64bits(image_data, static_cast<size_t>(total)) != image_hash)
      {
        return fail(
            fmt::format("its starting state needs the disc it was recorded with ({})", disc_id));
      }

      Rollback::MachineImage image;
      const u8* cursor = image_data;
      image.state.assign(cursor, cursor + state_size);
      cursor += state_size;
      image.mem1.assign(cursor, cursor + mem1_size);
      cursor += mem1_size;
      image.mem2.assign(cursor, cursor + mem2_size);
      cursor += mem2_size;
      image.l1_cache.assign(cursor, cursor + l1_size);
      loaded.initial_state = std::move(image);
      continue;
    }

    if (tag == kTagMarkers)
    {
      payload.resize(len);
      if (len > 0 && !file.ReadBytes(payload.data(), len))
        break;
      pos += len;
      DecodeMarkers(payload, &loaded.markers);
      continue;
    }

    if (tag == kTagRooms)
    {
      payload.resize(len);
      if (len > 0 && !file.ReadBytes(payload.data(), len))
        break;
      pos += len;
      std::ranges::move(DecodeRooms(payload), std::back_inserter(loaded.rooms));
      continue;
    }

    if (tag == kTagConsoleSave)
    {
      if (len > kMaxConsoleSaveBytes)
      {
        loaded.frames.clear();
        loaded.error = "damaged console save data";
        return loaded;
      }
      payload.resize(len);
      if ((len > 0 && !file.ReadBytes(payload.data(), len)) ||
          !loaded.console.SetStartingSave(payload))
      {
        loaded.frames.clear();
        loaded.error = "damaged console save data";
        return loaded;
      }
      pos += len;
      continue;
    }

    if (tag == kTagConsole)
    {
      std::array<u8, 512> sector{};
      if (len != sector.size() || !file.ReadBytes(sector.data(), len) ||
          !loaded.console.Append(sector, loaded.frames.size()))
      {
        loaded.frames.clear();
        loaded.error = "damaged console timing data";
        return loaded;
      }
      pos += len;
      continue;
    }
    if (tag != kTagFrames)
    {
      pos += len;
      if (!file.Seek(pos))
        break;
      continue;
    }

    if (len < kFramesPrefixSize)
      break;
    payload.resize(len);
    if (!file.ReadBytes(payload.data(), len))
      break;
    pos += len;

    if (!DecodeFrames(payload, &raw, &loaded.frames))
    {
      ERROR_LOG_FMT(ROLLBACK, "Replay: corrupt frames chunk after frame {} in {}",
                    loaded.frames.size(), path);
      break;
    }
  }
  if (!loaded.console.Empty() && loaded.console.Length() != loaded.frames.size())
  {
    loaded.frames.clear();
    loaded.error = "missing console timing data";
  }
  return loaded;
}

bool Follower::Open(const std::string& path)
{
  u8 header[kHeaderSize]{};
  m_at = kHeaderSize;
  // Someone else has it open to write to.
  return m_file.Open(path, "rb", File::SharedAccess::ReadWrite) &&
         m_file.ReadBytes(header, sizeof(header)) && std::memcmp(header, kMagic, 4) == 0 &&
         KnownVersion(ReadU16(header + 4));
}

Follower::State Follower::Poll(std::vector<Loopback::RecordedFrame>* frames,
                               std::vector<Marker>* markers)
{
  if (m_state != State::Going)
    return m_state;
  const u64 size = m_file.GetSize();
  while (m_at + kChunkHeaderSize <= size)
  {
    u8 head[kChunkHeaderSize]{};
    // Seeking also makes the C library look at the file again, after it saw the end of it.
    if (!m_file.Seek(static_cast<s64>(m_at), File::SeekOrigin::Begin) ||
        !m_file.ReadBytes(head, sizeof(head)))
    {
      return m_state = State::Broken;
    }
    const u32 len = ReadU32(head + 1);
    if (len > size - m_at - kChunkHeaderSize)
      break;  // The rest of it isn't there yet.
    m_at += kChunkHeaderSize + len;
    const u8 tag = head[0];
    if (tag == kTagFooter)
      return m_state = State::Over;
    // It has to play from the inputs alone. A saved state could hold anything.
    if (tag == kTagState || tag == kTagDiscState)
      return m_state = State::Broken;
    if (tag != kTagFrames && tag != kTagMarkers)
      continue;
    m_payload.resize(len);
    if (len > 0 && !m_file.ReadBytes(m_payload.data(), len))
      return m_state = State::Broken;
    if (tag == kTagMarkers)
      DecodeMarkers(m_payload, markers);
    else if (!DecodeFrames(m_payload, &m_raw, frames))
      return m_state = State::Broken;
  }
  return m_state;
}

std::optional<ConsoleReplay::StartingSave> LoadConsoleSave(const std::string& path)
{
  SharedFileCursor file(path);
  if (!file.IsOpen())
    return std::nullopt;

  u8 header[kHeaderSize]{};
  if (!file.ReadBytes(header, sizeof(header)) || std::memcmp(header, kMagic, 4) != 0 ||
      !KnownVersion(ReadU16(header + 4)))
  {
    return std::nullopt;
  }

  const u64 file_size = file.GetSize();
  u64 pos = kHeaderSize;
  while (pos + kChunkHeaderSize <= file_size)
  {
    u8 chunk_hdr[kChunkHeaderSize]{};
    if (!file.ReadBytes(chunk_hdr, sizeof(chunk_hdr)))
      break;
    const u8 tag = chunk_hdr[0];
    const u32 len = ReadU32(chunk_hdr + 1);
    pos += kChunkHeaderSize;
    if (len > file_size - pos)
      break;
    if (tag == kTagConsoleSave)
    {
      if (len > kMaxConsoleSaveBytes)
        return std::nullopt;
      std::vector<u8> payload(len);
      if (len > 0 && !file.ReadBytes(payload.data(), len))
        return std::nullopt;
      return ConsoleReplay::ParseStartingSave(payload);
    }
    if (tag == kTagFrames)
      break;
    pos += len;
    if (!file.Seek(pos))
      break;
  }
  return std::nullopt;
}
}  // namespace Rollback::PodraceReplay
