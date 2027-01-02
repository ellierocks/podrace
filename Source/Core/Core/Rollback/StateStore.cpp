// SPDX-License-Identifier: GPL-2.0-or-later

// A file, or memory, of seek states for one replay (ReplayCache.h).

#include "Core/Rollback/ReplayCache.h"

#include <algorithm>
#include <cstring>
#include <future>
#include <iterator>
#include <numeric>
#include <span>

#ifndef _WIN32
#include <sys/file.h>
#endif

#include <xxh3.h>
// For ZSTD_d_stableOutBuffer, which unpacks straight to where it is needed.
#define ZSTD_STATIC_LINKING_ONLY
#include <zstd.h>

#include "Common/FileUtil.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr char kMagic[4] = {'P', 'R', 'S', 'C'};
constexpr u32 kVersion = 4;
constexpr size_t kHeaderSize = 32;
constexpr size_t kRecordHeaderSize = 5;
constexpr u8 kRecordMarker = 2;
constexpr u8 kRecordPieces = 3;
constexpr u8 kRecordState = 4;
constexpr u8 kRecordComplete = 5;
constexpr u8 kRecordDistrust = 6;
constexpr u8 kRecordRooms = 7;
constexpr u8 kRecordCheck = 8;
constexpr u8 kRecordRest = 9;
constexpr size_t kMarkerSize = 12;
constexpr size_t kCheckSize = 12;
constexpr size_t kPiecesFixedSize = 33;
constexpr size_t kStateFixedSize = 25 + SEEK_SECTIONS * 4;
constexpr u8 kStateFullList = 1;
constexpr u8 kStateLeavesOut = 2;
// For a piece of nothing but zeros, instead of how many parts of it are on the disc.
constexpr u16 kZeros = 0xffff;

constexpr size_t kMinChunk = 2048;
constexpr size_t kMaxChunk = 16384;
constexpr size_t kMaxBlock = 8 << 20;
constexpr size_t kMaxImageBytes = 256ull << 20;
constexpr u32 kMaxChunks = kMaxImageBytes / kMinChunk + 8;
// A shorter copy of something on the disc costs more to point to than to keep.
constexpr u32 kMinDiscCopy = 32;
// A list of pieces builds on the one before it, but for every this many.
constexpr size_t kListsPerFull = 16;
// A hard disk reads a megabyte in a row in the time it takes to go elsewhere. So what lies between
// two parts of the disc is read too if it is no longer than that. Parts that come to less than this
// in such a run are kept in the file instead, or a jump would take seconds from there.
constexpr u64 kDiscGap = 1 << 20;
constexpr u64 kDiscRun = 8 << 20;
constexpr size_t kMinDiscRun = 128 << 10;

struct Packing
{
  int level;
  size_t block;
  int window_log;
};
// While someone plays or watches, and for good.
constexpr Packing kQuick{1, 1 << 20, 0};
constexpr Packing kTight{12, kMaxBlock, 23};

void PutU16(std::vector<u8>* out, u16 v)
{
  out->push_back(static_cast<u8>(v));
  out->push_back(static_cast<u8>(v >> 8));
}

void PutU32(std::vector<u8>* out, u32 v)
{
  for (int i = 0; i < 4; ++i)
    out->push_back(static_cast<u8>(v >> (i * 8)));
}

void PutU64(std::vector<u8>* out, u64 v)
{
  PutU32(out, static_cast<u32>(v));
  PutU32(out, static_cast<u32>(v >> 32));
}

u16 GetU16(const u8* p)
{
  return static_cast<u16>(p[0] | (p[1] << 8));
}

u32 GetU32(const u8* p)
{
  return static_cast<u32>(p[0]) | (static_cast<u32>(p[1]) << 8) | (static_cast<u32>(p[2]) << 16) |
         (static_cast<u32>(p[3]) << 24);
}

u64 GetU64(const u8* p)
{
  return GetU32(p) | (static_cast<u64>(GetU32(p + 4)) << 32);
}

void PutRecord(std::vector<u8>* out, u8 type, size_t length)
{
  out->push_back(type);
  PutU32(out, static_cast<u32>(length));
}

// Seven bits a byte, the lowest first. All but the last have the top bit.
void PutNumber(std::vector<u8>* out, u32 v)
{
  for (; v >= 128; v >>= 7)
    out->push_back(static_cast<u8>(v | 128));
  out->push_back(static_cast<u8>(v));
}

bool GetNumber(std::span<const u8>* in, u32* v)
{
  *v = 0;
  for (int shift = 0; shift < 35; shift += 7)
  {
    if (in->empty())
      return false;
    const u8 byte = in->front();
    *in = in->subspan(1);
    *v |= static_cast<u32>(byte & 127) << shift;
    if (byte < 128)
      return true;
  }
  return false;
}

bool Compress(std::span<const u8> in, int level, std::vector<u8>* out)
{
  const size_t at = out->size();
  out->resize(at + ZSTD_compressBound(in.size()));
  const size_t written =
      ZSTD_compress(out->data() + at, out->size() - at, in.data(), in.size(), level);
  if (ZSTD_isError(written))
    return false;
  out->resize(at + written);
  return true;
}

// False if it isn't exactly as long as `out` once unpacked.
bool Decompress(std::span<const u8> in, std::span<u8> out)
{
  return ZSTD_decompress(out.data(), out.size(), in.data(), in.size()) == out.size();
}

constexpr std::array<u64, 256> MakeGear()
{
  std::array<u64, 256> gear{};
  u64 x = 0x9E3779B97F4A7C15ull;
  for (u64& value : gear)
  {
    x += 0x9E3779B97F4A7C15ull;
    u64 z = x;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    value = z ^ (z >> 31);
  }
  return gear;
}
constexpr std::array<u64, 256> kGear = MakeGear();

// Where the next chunk of a savestate ends. The bytes themselves decide, so when a part near the
// start grows by a few bytes, the megabytes after it still give the same chunks.
size_t NextCut(std::span<const u8> data)
{
  if (data.size() <= kMinChunk)
    return data.size();
  const size_t end = std::min(data.size(), kMaxChunk);
  u64 hash = 0;
  // The hash depends on the last 64 bytes only.
  for (size_t i = kMinChunk - 64; i < end; ++i)
  {
    hash = (hash << 1) + kGear[data[i]];
    if (i >= kMinChunk && (hash >> 52) == 0)
      return i;
  }
  return end;
}
}  // namespace

// Not in the namespace above, as Identity is StateStore's.
static std::vector<u8> MakeHeader(const StateStore::Identity& identity)
{
  std::vector<u8> header(kMagic, kMagic + sizeof(kMagic));
  PutU32(&header, kVersion);
  PutU64(&header, identity.compat);
  PutU64(&header, identity.replay_hash);
  PutU64(&header, identity.replay_size);
  return header;
}

static bool HasHeader(File::IOFile& file, const StateStore::Identity& identity)
{
  std::vector<u8> header(kHeaderSize);
  return file.IsOpen() && file.ReadBytes(header.data(), header.size()) &&
         header == MakeHeader(identity);
}

std::string StateStore::DistrustPath(const std::string& path)
{
  return path + ".distrusted";
}

size_t StateStore::FreeZstd(ZSTD_DCtx_s* zstd)
{
  return ZSTD_freeDCtx(zstd);
}

size_t StateStore::FreeZstd(ZSTD_CCtx_s* zstd)
{
  return ZSTD_freeCCtx(zstd);
}

StateStore::StateStore() = default;

StateStore::~StateStore()
{
  Close();
}

void StateStore::Close()
{
  std::scoped_lock lock(m_mutex, m_data_mutex);
  ClearIndex();
  m_last_pages = {};
  m_rest = {};
  m_path.clear();
  m_in_memory = m_writes = false;
  m_end = 0;
  m_reader.Close();
  m_writer.Close();
  m_memory = {};
}

void StateStore::ClearIndex()
{
  static std::atomic<u64> s_index_number{0};
  m_index_number = ++s_index_number;
  m_blocks.clear();
  m_chunks.clear();
  m_disc_parts.clear();
  m_lists.clear();
  m_states.clear();
  m_checks.clear();
  m_rests.clear();
  m_markers.clear();
  m_rooms.clear();
  m_complete_to.reset();
  m_was_distrusted = false;
  m_known = {};
  m_last_ids.clear();
  m_lists_since_full = kListsPerFull;
  m_block_full = true;
}

void StateStore::OpenMemory(size_t budget)
{
  Close();
  m_budget = budget;
  m_in_memory = m_writes = true;
  m_tight = false;
}

void StateStore::OpenReader(const std::string& path, const Identity& identity)
{
  Close();
  Open(path, identity);
}

void StateStore::Open(const std::string& path, const Identity& identity)
{
  m_path = path;
  m_identity = identity;
  Poll();
}

static bool LockForWriting([[maybe_unused]] File::IOFile& file)
{
#ifndef _WIN32
  return flock(fileno(file.GetHandle()), LOCK_EX | LOCK_NB) == 0;
#else
  return true;
#endif
}

bool StateStore::IsBeingWritten(const std::string& path)
{
  if (!File::Exists(path))
    return false;
  File::IOFile file;
  file.Open(path, "r+b", File::SharedAccess::Read);
  return !file.IsOpen() || !LockForWriting(file);
}

bool StateStore::OpenWriter(const std::string& path, const Identity& identity, size_t budget,
                            bool tight)
{
  Close();
  m_tight = tight;
  if (!File::Exists(path))
    File::IOFile(path, "ab", File::SharedAccess::ReadWrite);
  // Windows lets only one process write. Elsewhere the lock below does that. What is there is read
  // only after that, as another process may have been adding to it until now.
  m_writer.Open(path, "r+b", File::SharedAccess::Read);
  if (!m_writer.IsOpen())
    return false;
  if (!LockForWriting(m_writer))
  {
    m_writer.Close();
    return false;
  }
  Open(path, identity);
  m_budget = budget;
  // Both start over. If it was only damaged, the states in it weren't wrong.
  const bool distrusted = File::Exists(DistrustPath(path));
  const bool damaged = m_reader.IsOpen() && (distrusted || !m_complete_to) && !IsUndamaged();
  const bool wrong = m_reader.IsOpen() && distrusted && !damaged;
  if (wrong || damaged)
  {
    std::scoped_lock lock(m_mutex, m_data_mutex);
    ClearIndex();
    m_reader.Close();
  }
  const u64 end = m_end;
  if (m_reader.IsOpen())
  {
    // What another process was writing when it stopped may end in half a record.
    if (!m_writer.Resize(end) || !m_writer.Seek(static_cast<s64>(end), File::SeekOrigin::Begin))
      return false;
    for (u32 id = 0; id < m_chunks.size(); ++id)
      m_known.emplace(m_chunks[id].hash, id);
  }
  else
  {
    std::vector<u8> header = MakeHeader(identity);
    if (wrong)
      PutRecord(&header, kRecordDistrust, 0);
    if (!m_writer.Resize(0) || !m_writer.WriteBytes(header.data(), header.size()) ||
        !m_writer.Flush())
    {
      return false;
    }
    Poll();
  }
  m_writes = m_reader.IsOpen();
  if (m_writes && distrusted)
    File::Delete(DistrustPath(path));
  return m_writes;
}

bool StateStore::Adopt(const std::string& from, const Identity& identity, const std::string& to,
                       const Identity& new_identity)
{
  if (!File::Exists(from))
    return false;
  {
    File::IOFile file(from, "r+b");
    const std::vector<u8> header = MakeHeader(new_identity);
    if (!HasHeader(file, identity) || !file.Seek(0, File::SeekOrigin::Begin) ||
        !file.WriteBytes(header.data(), header.size()) || !file.Flush())
    {
      return false;
    }
  }
  return File::Rename(from, to);
}

bool StateStore::ReadHeader()
{
  m_reader.Open(m_path, "rb", File::SharedAccess::ReadWrite);
  if (HasHeader(m_reader, m_identity))
  {
    m_end = kHeaderSize;
    return true;
  }
  m_reader.Close();
  m_reader.ClearError();
  return false;
}

bool StateStore::Poll()
{
  if (m_in_memory || m_path.empty())
    return false;
  std::scoped_lock lock(m_mutex, m_data_mutex);
  if (!m_reader.IsOpen())
  {
    const bool writer = m_writer.IsOpen();
    if ((!writer && File::Exists(DistrustPath(m_path))) || !ReadHeader())
      return false;
  }
  else if (!m_writer.IsOpen() && File::Exists(DistrustPath(m_path)))
  {
    // It is read again once whoever writes it has dropped them.
    ClearIndex();
    m_reader.Close();
    m_end = 0;
    return true;
  }
  else if (!m_writer.IsOpen() && m_reader.GetSize() < m_end)
  {
    // Whoever writes it had to start over.
    ClearIndex();
    m_reader.Close();
    m_end = 0;
    return true;
  }
  const u64 before = m_end;
  ReadRecords();
  return m_end != before;
}

// With m_mutex held. `record`: its contents, of which there need only be the start up to the end of
// its table. `length` and `at`: how long they are and where in the file.
bool StateStore::IndexPieces(std::span<const u8> record, size_t length, u64 at)
{
  if (record.size() < kPiecesFixedSize)
    return false;
  const bool starts_block = record[0] != 0;
  const u32 count = GetU32(record.data() + 1);
  const u32 raw = GetU32(record.data() + 5);
  const u32 part_count = GetU32(record.data() + 9);
  const u32 table_size = GetU32(record.data() + 13);
  const u64 table_hash = GetU64(record.data() + 17);
  const u64 packed_hash = GetU64(record.data() + 25);
  const auto rest = record.subspan(kPiecesFixedSize);
  const u32 base = starts_block || m_blocks.empty() ? 0 : m_blocks.back().raw;
  if (table_size > rest.size() || raw > kMaxBlock - base || (m_blocks.empty() && !starts_block) ||
      count > kMaxChunks || part_count > kMaxImageBytes / kMinDiscCopy ||
      XXH3_64bits(rest.data(), table_size) != table_hash)
  {
    return false;
  }
  // Each piece's size, in how many parts it is on the disc, each of those, and the hashes.
  const size_t parts_at = size_t{count} * 4;
  const size_t hashes_at = parts_at + size_t{part_count} * 8;
  std::vector<u8> table(hashes_at + size_t{count} * 8);
  if (!Decompress(rest.first(table_size), table))
    return false;

  const size_t first_chunk = m_chunks.size();
  const size_t first_part = m_disc_parts.size();
  const auto give_up = [&] {
    m_chunks.resize(first_chunk);
    m_disc_parts.resize(first_part);
    return false;
  };
  const u32 block = static_cast<u32>(m_blocks.size()) - (starts_block ? 0 : 1);
  u32 offset = base;
  size_t part = 0;
  u32 disc = 0;
  for (u32 i = 0; i < count; ++i)
  {
    Chunk chunk{.hash = GetU64(table.data() + hashes_at + size_t{i} * 8),
                .block = block,
                .offset = offset,
                .size = GetU16(table.data() + i * 2)};
    const u16 parts = GetU16(table.data() + size_t{count} * 2 + i * 2);
    if (chunk.size == 0 || chunk.size > kMaxChunk)
      return give_up();
    u32 left = chunk.size;
    if (parts == kZeros)
    {
      chunk.zeros = true;
      left = 0;
    }
    else if (parts != 0)
    {
      if (parts > part_count - part)
        return give_up();
      chunk.first_part = static_cast<u32>(m_disc_parts.size());
      chunk.parts = parts;
      u32 end = 0;
      for (u32 j = 0; j < parts; ++j, ++part)
      {
        const u8* const p = table.data() + parts_at;
        DiscPart found{disc + GetU32(p + part * 4), GetU16(p + size_t{part_count} * 4 + part * 2),
                       GetU16(p + size_t{part_count} * 6 + part * 2)};
        if (found.at < end || found.size == 0 || found.size > chunk.size - found.at)
          return give_up();
        end = u32{found.at} + found.size;
        disc = found.disc + found.size;
        left -= found.size;
        m_disc_parts.push_back(found);
      }
    }
    if (left > base + raw - offset)
      return give_up();
    offset += left;
    m_chunks.push_back(chunk);
  }
  if (offset != base + raw || part != part_count)
    return give_up();
  if (starts_block)
    m_blocks.emplace_back();
  m_blocks.back().raw = offset;
  m_blocks.back().pieces.push_back({at + kPiecesFixedSize + table_size,
                                    static_cast<u32>(length - kPiecesFixedSize - table_size),
                                    offset, packed_hash});
  return true;
}

// With m_mutex held
bool StateStore::IndexState(std::span<const u8> record)
{
  if (record.size() < kStateFixedSize)
    return false;
  State state;
  const int frame = static_cast<s32>(GetU32(record.data()));
  for (size_t i = 0; i < state.sizes.size(); ++i)
    state.sizes[i] = GetU32(record.data() + 4 + i * 4);
  const u8* const p = record.data() + 4 + state.sizes.size() * 4;
  const u8 flags = p[0];
  state.leaves_out = (flags & kStateLeavesOut) != 0;
  state.game = GetU64(p + 1);
  state.hash = GetU64(p + 9);
  state.count = GetU32(p + 17);
  state.list = static_cast<u32>(m_lists.size());
  const bool full = (flags & kStateFullList) != 0;
  const u64 total = std::accumulate(state.sizes.begin(), state.sizes.end(), u64{0});
  if (frame < 0 || total > kMaxImageBytes || state.count > kMaxChunks || (m_lists.empty() && !full))
  {
    return false;
  }
  // Kept here, as they are small and all over the file.
  const auto list = record.subspan(kStateFixedSize);
  m_lists.push_back({{list.begin(), list.end()}, state.count, full});
  m_states[frame] = state;
  return true;
}

void StateStore::ReadRecords()
{
  const u64 file_size = m_reader.GetSize();
  std::vector<u8> data;
  // Read from start to end, packed pieces and all. Going from table to table takes a hard disk far
  // longer, and this way the system has the file in memory for the jumps.
  std::vector<u8> window;
  u64 window_at = 0;
  const auto read = [&](u64 offset, size_t size) {
    if (offset < window_at || offset + size > window_at + window.size())
    {
      window.resize(std::min<u64>(std::max<u64>(size, 1 << 20), file_size - offset));
      window_at = offset;
      m_reader.ClearError();
      if (size > window.size() ||
          !m_reader.Seek(static_cast<s64>(offset), File::SeekOrigin::Begin) ||
          !m_reader.ReadBytes(window.data(), window.size()))
      {
        window.clear();
        return false;
      }
    }
    const auto from = window.begin() + (offset - window_at);
    data.assign(from, from + size);
    return true;
  };
  u64 end = m_end;
  while (end + kRecordHeaderSize <= file_size && read(end, kRecordHeaderSize))
  {
    const u8 type = data[0];
    const u32 length = GetU32(data.data() + 1);
    const u64 body = end + kRecordHeaderSize;
    // Not all of it is there yet.
    if (length > file_size - body)
      break;
    const bool pieces = type == kRecordPieces && length >= kPiecesFixedSize;
    if (pieces)
    {
      // What is packed waits until it is needed.
      if (!read(body, kPiecesFixedSize))
        break;
      const size_t needed = kPiecesFixedSize + size_t{GetU32(data.data() + 13)};
      if (needed > length || !read(body, needed))
        break;
    }
    else if (!read(body, length))
    {
      break;
    }
    if (type == kRecordMarker && length == kMarkerSize)
    {
      m_markers.push_back(
          {GetU32(data.data()), data[4], data[5], static_cast<s32>(GetU32(data.data() + 8))});
    }
    else if (type == kRecordRooms)
    {
      std::ranges::move(PodraceReplay::DecodeRooms(data), std::back_inserter(m_rooms));
    }
    else if (type == kRecordComplete && length == 4)
    {
      m_complete_to = static_cast<s32>(GetU32(data.data()));
    }
    else if (type == kRecordCheck && length == kCheckSize)
    {
      m_checks[static_cast<s32>(GetU32(data.data()))] = GetU64(data.data() + 4);
    }
    else if (type == kRecordRest && length > 4)
    {
      m_rests[static_cast<s32>(GetU32(data.data()))] = {body + 4, length - 4};
    }
    else if (type == kRecordDistrust && length == 0)
    {
      ForgetIndexed();
      m_was_distrusted = true;
    }
    else if (!(pieces && IndexPieces(data, length, body)) &&
             !(type == kRecordState && IndexState(data)))
    {
      break;
    }
    end = body + length;
    m_end = end;
  }
  m_reader.ClearError();
}

bool StateStore::ReadAt(u64 offset, u8* out, size_t size)
{
  std::lock_guard lock(m_data_mutex);
  if (m_in_memory)
  {
    while (size != 0)
    {
      const auto next = m_memory.upper_bound(offset);
      if (next == m_memory.begin())
        return false;
      const auto& [start, data] = *std::prev(next);
      if (offset - start >= data.size())
        return false;
      const size_t here = std::min<size_t>(size, data.size() - (offset - start));
      std::memcpy(out, data.data() + (offset - start), here);
      offset += here;
      out += here;
      size -= here;
    }
    return true;
  }
  m_reader.ClearError();
  return m_reader.Seek(static_cast<s64>(offset), File::SeekOrigin::Begin) &&
         m_reader.ReadBytes(out, size);
}

bool StateStore::Write(const std::vector<u8>& data)
{
  if (!m_writes || m_end + data.size() > m_budget)
    return false;
  std::lock_guard lock(m_data_mutex);
  if (m_in_memory)
  {
    m_memory.emplace(m_end, data);
  }
  else if (!m_writer.WriteBytes(data.data(), data.size()) || !m_writer.Flush())
  {
    // Such as a full disk. What is stored so far still works.
    m_writes = false;
    return false;
  }
  m_end += data.size();
  return true;
}

void StateStore::AppendMarker(const PodraceReplay::Marker& marker)
{
  std::vector<u8> data;
  PutRecord(&data, kRecordMarker, kMarkerSize);
  PutU32(&data, marker.frame);
  data.insert(data.end(), {marker.kind, marker.flags, 0, 0});
  PutU32(&data, static_cast<u32>(marker.value));
  if (!Write(data))
    return;
  std::lock_guard lock(m_mutex);
  m_markers.push_back(marker);
}

void StateStore::AppendRoom(const PodraceReplay::RoomSplit& room)
{
  std::vector<u8> payload;
  PodraceReplay::EncodeRoom(room, &payload);
  std::vector<u8> data;
  PutRecord(&data, kRecordRooms, payload.size());
  data.insert(data.end(), payload.begin(), payload.end());
  if (!Write(data))
    return;
  std::lock_guard lock(m_mutex);
  m_rooms.push_back(room);
}

void StateStore::AppendComplete(int last_frame)
{
  std::vector<u8> data;
  PutRecord(&data, kRecordComplete, 4);
  PutU32(&data, static_cast<u32>(last_frame));
  if (!Write(data))
    return;
  std::lock_guard lock(m_mutex);
  m_complete_to = last_frame;
}

void StateStore::AppendCheck(int frame, u64 hash)
{
  if (Check(frame))
    return;
  std::vector<u8> data;
  PutRecord(&data, kRecordCheck, kCheckSize);
  PutU32(&data, static_cast<u32>(frame));
  PutU64(&data, hash);
  if (!Write(data))
    return;
  std::lock_guard lock(m_mutex);
  m_checks[frame] = hash;
}

void StateStore::AppendRest()
{
  const LeftOut rest = std::exchange(m_rest, {});
  if (rest.ranges.empty())
    return;
  std::vector<u8> raw;
  PutU32(&raw, static_cast<u32>(rest.ranges.size()));
  for (const MemoryRange& range : rest.ranges)
  {
    PutU32(&raw, range.offset);
    PutU32(&raw, range.size);
  }
  raw.insert(raw.end(), rest.bytes.begin(), rest.bytes.end());
  std::vector<u8> body;
  PutU32(&body, static_cast<u32>(raw.size()));
  PutU64(&body, XXH3_64bits(raw.data(), raw.size()));
  if (!Compress(raw, kTight.level, &body))
    return;
  std::vector<u8> data;
  PutRecord(&data, kRecordRest, 4 + body.size());
  PutU32(&data, static_cast<u32>(m_rest_frame));
  const u64 at = m_end + data.size();
  data.insert(data.end(), body.begin(), body.end());
  if (!Write(data))
    return;
  std::lock_guard lock(m_mutex);
  m_rests[m_rest_frame] = {at, static_cast<u32>(body.size())};
}

std::optional<StateStore::LeftOut> StateStore::Rest(int frame)
{
  std::pair<u64, u32> place;
  {
    std::lock_guard lock(m_mutex);
    const auto it = m_rests.find(frame);
    if (it == m_rests.end())
      return std::nullopt;
    place = it->second;
  }
  std::vector<u8> body(place.second);
  if (body.size() < 12 || !ReadAt(place.first, body.data(), body.size()))
    return std::nullopt;
  const u32 size = GetU32(body.data());
  if (size < 4 || size > kMaxImageBytes)
    return std::nullopt;
  std::vector<u8> raw(size);
  if (!Decompress(std::span(body).subspan(12), raw) ||
      XXH3_64bits(raw.data(), raw.size()) != GetU64(body.data() + 4))
  {
    return std::nullopt;
  }
  LeftOut rest;
  size_t at = 4 + size_t{GetU32(raw.data())} * 8;
  size_t total = at;
  for (size_t i = 4; i < at && at <= raw.size(); i += 8)
  {
    rest.ranges.push_back({GetU32(raw.data() + i), GetU32(raw.data() + i + 4)});
    total += rest.ranges.back().size;
  }
  if (total != raw.size())
    return std::nullopt;
  rest.bytes.assign(raw.begin() + at, raw.end());
  return rest;
}

bool StateStore::AppendDistrust()
{
  std::vector<u8> data;
  PutRecord(&data, kRecordDistrust, 0);
  if (!Write(data))
    return false;
  ForgetAll();
  std::lock_guard lock(m_mutex);
  m_was_distrusted = true;
  return true;
}

bool StateStore::WasDistrusted() const
{
  std::lock_guard lock(m_mutex);
  return m_was_distrusted;
}

// Adds to the block that is being filled, or begins a new one.
bool StateStore::Pack(std::span<const u8> bytes, bool starts_block, std::vector<u8>* out)
{
  const Packing& packing = m_tight ? kTight : kQuick;
  if (!m_packer)
    m_packer.reset(ZSTD_createCCtx());
  ZSTD_CCtx* const zstd = m_packer.get();
  if (starts_block)
  {
    ZSTD_CCtx_reset(zstd, ZSTD_reset_session_and_parameters);
    ZSTD_CCtx_setParameter(zstd, ZSTD_c_compressionLevel, packing.level);
    ZSTD_CCtx_setParameter(zstd, ZSTD_c_contentSizeFlag, 0);
    if (packing.window_log != 0)
      ZSTD_CCtx_setParameter(zstd, ZSTD_c_windowLog, packing.window_log);
  }
  ZSTD_inBuffer in{bytes.data(), bytes.size(), 0};
  for (size_t left = 1; left != 0;)
  {
    const size_t at = out->size();
    out->resize(at + ZSTD_compressBound(bytes.size() - in.pos) + 64);
    ZSTD_outBuffer to{out->data() + at, out->size() - at, 0};
    left = ZSTD_compressStream2(zstd, &to, &in, ZSTD_e_flush);
    out->resize(at + to.pos);
    if (ZSTD_isError(left))
      return false;
  }
  return true;
}

// Whether a jump would read both in one go: what it reads from `begin` to `end`, and another part.
static bool IsInRun(u64 begin, u64 end, u64 disc, u64 size)
{
  return disc <= end + kDiscGap && disc + size - begin <= kDiscRun;
}

// Drops the copies on the disc that it would take a hard disk longer to go to than to have in the
// file.
static void DropScattered(std::vector<DiscRefs::Ref>* refs)
{
  std::ranges::sort(*refs, {}, &DiscRefs::Ref::disc_offset);
  auto kept = refs->begin();
  for (auto it = refs->begin(); it != refs->end();)
  {
    const auto first = it;
    u64 end = first->disc_offset;
    size_t used = 0;
    // One that is longer than a run is one by itself.
    do
    {
      end = std::max(end, it->disc_offset + it->length);
      used += it->length;
      ++it;
    } while (it != refs->end() && IsInRun(first->disc_offset, end, it->disc_offset, it->length));
    if (used >= kMinDiscRun)
      kept = std::move(first, it, kept);
  }
  refs->erase(kept, refs->end());
  std::ranges::sort(*refs, {}, &DiscRefs::Ref::image_offset);
}

// Records of the pieces, each of which goes on with the block before it or begins one.
bool StateStore::PutPieces(const std::vector<std::span<const u8>>& pieces,
                           const std::vector<u64>& hashes, std::vector<u8>* data)
{
  // Of what the disc has, where it is.
  std::vector<std::vector<DiscPart>> on_disc(pieces.size());
  std::vector<u8> all;
  std::vector<size_t> starts;
  for (const auto& piece : pieces)
  {
    starts.push_back(all.size());
    all.insert(all.end(), piece.begin(), piece.end());
  }
  if (const auto index = m_tight && m_disc.index ? m_disc.index() : nullptr)
  {
    auto refs = index->Find(all.data(), all.size(), 0, kMinDiscCopy);
    std::erase_if(
        refs, [](const DiscRefs::Ref& ref) { return ref.disc_offset + ref.length > 0xffffffff; });
    DropScattered(&refs);
    for (const DiscRefs::Ref& ref : refs)
    {
      // It may go on in the next pieces.
      size_t at = ref.image_offset;
      const size_t end = at + ref.length;
      for (size_t i = std::ranges::upper_bound(starts, at) - starts.begin() - 1; at < end; ++i)
      {
        const size_t stop = std::min(end, starts[i] + pieces[i].size());
        if (stop - at >= kMinDiscCopy)
        {
          on_disc[i].push_back({static_cast<u32>(ref.disc_offset + (at - ref.image_offset)),
                                static_cast<u16>(at - starts[i]), static_cast<u16>(stop - at)});
        }
        at = stop;
      }
    }
  }

  const size_t block_size = m_tight ? kTight.block : kQuick.block;
  std::vector<u8> rest;
  std::vector<u8> packed;
  for (size_t first = 0; first < pieces.size();)
  {
    const bool starts_block = m_block_full || m_block_raw >= block_size;
    if (starts_block)
      m_block_raw = 0;
    m_block_full = false;
    std::vector<u8> sizes, counts, discs, ats, lengths, table_hashes;
    u32 disc = 0;
    u32 part_count = 0;
    rest.clear();
    size_t last = first;
    for (; last < pieces.size(); ++last)
    {
      const auto& piece = pieces[last];
      // One byte compared with the next, all the way.
      const bool zeros =
          piece[0] == 0 && std::memcmp(piece.data(), piece.data() + 1, piece.size() - 1) == 0;
      size_t left = piece.size();
      for (const DiscPart& part : on_disc[last])
        left -= part.size;
      if (!zeros && m_block_raw + rest.size() + left > block_size)
        break;
      PutU16(&sizes, static_cast<u16>(piece.size()));
      PutU16(&counts, zeros ? kZeros : static_cast<u16>(on_disc[last].size()));
      PutU64(&table_hashes, hashes[last]);
      if (zeros)
        continue;
      size_t at = 0;
      for (const DiscPart& part : on_disc[last])
      {
        PutU32(&discs, part.disc - disc);
        PutU16(&ats, part.at);
        PutU16(&lengths, part.size);
        disc = part.disc + part.size;
        rest.insert(rest.end(), piece.begin() + at, piece.begin() + part.at);
        at = size_t{part.at} + part.size;
        ++part_count;
      }
      rest.insert(rest.end(), piece.begin() + at, piece.end());
    }
    if (last == first)
    {
      // The next block has room for it.
      m_block_full = true;
      continue;
    }
    for (const auto* more : {&counts, &discs, &ats, &lengths, &table_hashes})
      sizes.insert(sizes.end(), more->begin(), more->end());
    packed.clear();
    if (!Compress(sizes, m_tight ? kTight.level : kQuick.level, &packed))
      return false;
    const u32 table_size = static_cast<u32>(packed.size());
    if (!rest.empty() || starts_block)
    {
      if (!Pack(rest, starts_block, &packed))
        return false;
    }
    m_block_raw += rest.size();
    PutRecord(data, kRecordPieces, kPiecesFixedSize + packed.size());
    data->push_back(starts_block ? 1 : 0);
    PutU32(data, static_cast<u32>(last - first));
    PutU32(data, static_cast<u32>(rest.size()));
    PutU32(data, part_count);
    PutU32(data, table_size);
    PutU64(data, XXH3_64bits(packed.data(), table_size));
    PutU64(data, XXH3_64bits(packed.data() + table_size, packed.size() - table_size));
    data->insert(data->end(), packed.begin(), packed.end());
    first = last;
  }
  return true;
}

u64 StateStore::HashState(const std::vector<u32>& ids, const std::array<u32, SEEK_SECTIONS>& sizes)
{
  return XXH3_64bits_withSeed(ids.data(), ids.size() * sizeof(u32),
                              XXH3_64bits(sizes.data(), sizeof(sizes)));
}

bool StateStore::Append(int frame, const SeekChange& change, bool start)
{
  if (!m_writes)
    return false;
  auto pages = std::exchange(m_last_pages, {});
  if (!change.whole && pages[1].empty())
    return false;
  std::vector<u64> added_hashes;
  std::vector<std::span<const u8>> added;
  const u32 first_id = static_cast<u32>(m_chunks.size());
  const auto add = [&](std::span<const u8> data) {
    const u64 hash = XXH3_64bits(data.data(), data.size());
    const auto [it, is_new] = m_known.try_emplace(hash, first_id + static_cast<u32>(added.size()));
    if (is_new)
    {
      added_hashes.push_back(hash);
      added.push_back(data);
    }
    return it->second;
  };
  std::array<u32, SEEK_SECTIONS> sizes{};
  const auto sections = SeekSections(change.image);
  std::vector<u32> ids;
  sizes[0] = static_cast<u32>(sections[0]->size());
  for (std::span<const u8> rest = *sections[0]; !rest.empty();)
  {
    const size_t cut = NextCut(rest);
    ids.push_back(add(rest.first(cut)));
    rest = rest.subspan(cut);
  }
  // Memory never moves, so fixed pages do.
  bool ok = true;
  for (size_t s = 1; s < sections.size(); ++s)
  {
    // The L1 cache is so small that it always comes whole.
    if (!change.whole && sections[s] != &change.image.l1_cache)
    {
      sizes[s] = m_last_sizes[s];
      continue;
    }
    sizes[s] = static_cast<u32>(sections[s]->size());
    pages[s].clear();
    for (std::span<const u8> rest = *sections[s]; !rest.empty();)
    {
      const size_t size = std::min(SEEK_PAGE, rest.size());
      pages[s].push_back(add(rest.first(size)));
      rest = rest.subspan(size);
    }
  }
  for (size_t i = 0; i < change.pages.size(); ++i)
  {
    const auto [section, index] = change.pages[i];
    ok = ok && section < pages.size() && index < pages[section].size() &&
         (index + 1) * SEEK_PAGE <= sizes[section];
    if (ok)
      pages[section][index] = add(std::span(change.bytes).subspan(i * SEEK_PAGE, SEEK_PAGE));
  }
  for (const auto& section : pages)
    ids.insert(ids.end(), section.begin(), section.end());

  std::vector<u8> data;
  ok = ok && PutPieces(added, added_hashes, &data);

  // The list of pieces: how many are the same as in the list before, one that isn't, and so on.
  const bool full = m_lists_since_full >= kListsPerFull;
  if (full)
    m_last_ids.clear();
  std::vector<u8> list;
  u32 same = 0;
  u32 previous = 0;
  for (size_t i = 0; i < ids.size(); ++i)
  {
    if (i < m_last_ids.size() && m_last_ids[i] == ids[i])
    {
      ++same;
      continue;
    }
    PutNumber(&list, std::exchange(same, 0));
    const s32 step = static_cast<s32>(ids[i] - std::exchange(previous, ids[i]));
    PutNumber(&list, (static_cast<u32>(step) << 1) ^ static_cast<u32>(step >> 31));
  }
  std::vector<u8> body;
  PutU32(&body, static_cast<u32>(frame));
  for (const u32 size : sizes)
    PutU32(&body, size);
  body.push_back(static_cast<u8>((full ? kStateFullList : 0) |
                                 (change.image.left_out.empty() ? 0 : kStateLeavesOut)));
  PutU64(&body, start && change.whole ? GameHash(change.image) : 0);
  PutU64(&body, HashState(ids, sizes));
  PutU32(&body, static_cast<u32>(ids.size()));
  PutU32(&body, static_cast<u32>(list.size()));
  ok = ok && Compress(list, m_tight ? kTight.level : kQuick.level, &body);
  PutRecord(&data, kRecordState, body.size());
  data.insert(data.end(), body.begin(), body.end());

  const u64 base = m_end;
  if (!ok || !Write(data))
  {
    for (const u64 hash : added_hashes)
      m_known.erase(hash);
    // The packer is ahead of what was written.
    m_block_full = true;
    m_lists_since_full = kListsPerFull;
    return false;
  }
  m_last_pages = std::move(pages);
  m_last_sizes = sizes;
  m_last_ids = std::move(ids);
  m_lists_since_full = full ? 1 : m_lists_since_full + 1;
  m_rest = {change.image.left_out, change.left_out};
  m_rest_frame = frame;
  std::lock_guard lock(m_mutex);
  for (size_t at = 0; at < data.size();)
  {
    const u32 length = GetU32(data.data() + at + 1);
    const auto record = std::span<const u8>(data).subspan(at + kRecordHeaderSize, length);
    const u64 place = base + at + kRecordHeaderSize;
    if (data[at] == kRecordPieces)
      IndexPieces(record, length, place);
    else
      IndexState(record);
    at += kRecordHeaderSize + length;
  }
  return true;
}

// Writer, before it goes on with the file: whether what is packed in it is as it was written. That
// reads the file from start to end, which is quick, and needs neither the disc nor unpacking.
bool StateStore::IsUndamaged()
{
  std::vector<u8> packed;
  for (const Block& block : m_blocks)
  {
    for (const Packed& piece : block.pieces)
    {
      packed.resize(piece.size);
      if (!ReadAt(piece.offset, packed.data(), packed.size()) ||
          XXH3_64bits(packed.data(), packed.size()) != piece.hash)
      {
        return false;
      }
    }
  }
  return true;
}

std::vector<int> StateStore::Frames() const
{
  std::lock_guard lock(m_mutex);
  std::vector<int> frames;
  frames.reserve(m_states.size());
  for (const auto& [frame, state] : m_states)
    frames.push_back(frame);
  return frames;
}

bool StateStore::Has(int frame) const
{
  std::lock_guard lock(m_mutex);
  return m_states.contains(frame);
}

std::optional<int> StateStore::Nearest(int target) const
{
  std::lock_guard lock(m_mutex);
  const auto it = m_states.upper_bound(target);
  if (it == m_states.begin())
    return std::nullopt;
  return std::prev(it)->first;
}

std::optional<int> StateStore::NearestWhole(int target) const
{
  std::lock_guard lock(m_mutex);
  for (auto it = m_states.upper_bound(target); it != m_states.begin();)
  {
    --it;
    if (!it->second.leaves_out || m_rests.contains(it->first))
      return it->first;
  }
  return std::nullopt;
}

bool StateStore::LeavesOut(int frame) const
{
  std::lock_guard lock(m_mutex);
  const auto it = m_states.find(frame);
  return it != m_states.end() && it->second.leaves_out;
}

std::optional<u64> StateStore::Check(int frame) const
{
  std::lock_guard lock(m_mutex);
  const auto it = m_checks.find(frame);
  return it == m_checks.end() ? std::nullopt : std::optional<u64>(it->second);
}

void StateStore::Forget(int frame)
{
  std::lock_guard lock(m_mutex);
  m_states.erase(frame);
}

void StateStore::ForgetAll()
{
  std::lock_guard lock(m_mutex);
  ForgetIndexed();
}

void StateStore::ForgetIndexed()
{
  std::erase_if(m_states, [](const auto& state) { return state.first != 0; });
  std::erase_if(m_markers, [](const PodraceReplay::Marker& m) {
    return m.kind == PodraceReplay::kMarkerSeen || m.kind == PodraceReplay::kMarkerStretch;
  });
  m_checks.clear();
  m_rests.clear();
  m_complete_to.reset();
}

std::vector<PodraceReplay::Marker> StateStore::Markers() const
{
  std::lock_guard lock(m_mutex);
  return m_markers;
}

std::vector<PodraceReplay::RoomSplit> StateStore::Rooms() const
{
  std::lock_guard lock(m_mutex);
  return m_rooms;
}

std::optional<int> StateStore::CompleteTo() const
{
  std::lock_guard lock(m_mutex);
  return m_complete_to;
}

std::vector<std::pair<int, u64>> StateStore::Starts() const
{
  std::lock_guard lock(m_mutex);
  std::vector<std::pair<int, u64>> starts;
  for (const auto& [frame, state] : m_states)
  {
    if (state.game != 0)
      starts.emplace_back(frame, state.game);
  }
  return starts;
}

// The pieces of a state, from the last whole list on, or from the one that was read last.
bool StateStore::ReadIds(const State& state, Loaded* loaded)
{
  std::vector<List> lists;
  u32 from;
  {
    std::lock_guard lock(m_mutex);
    if (state.list >= m_lists.size())
      return false;
    from = state.list;
    while (!m_lists[from].full && from > 0)
      --from;
    if (loaded->index_number != m_index_number)
      loaded->list_ids.clear();
    else if (!loaded->list_ids.empty() && loaded->list >= from && loaded->list <= state.list)
      from = loaded->list + 1;
    lists.assign(m_lists.begin() + from, m_lists.begin() + state.list + 1);
  }
  std::vector<u32>& ids = loaded->list_ids;
  std::vector<u8> raw;
  for (const List& list : lists)
  {
    if (list.full)
      ids.clear();
    const std::span<const u8> body = list.data;
    if (body.size() < 4)
      return false;
    // Two numbers of at most five bytes for each.
    if (GetU32(body.data()) > size_t{list.count} * 10)
      return false;
    raw.resize(GetU32(body.data()));
    if (!Decompress(body.subspan(4), raw))
      return false;
    const size_t had = ids.size();
    ids.resize(list.count);
    std::span<const u8> rest = raw;
    u32 previous = 0;
    size_t at = 0;
    while (!rest.empty())
    {
      u32 same, step;
      if (!GetNumber(&rest, &same) || !GetNumber(&rest, &step) || same >= ids.size() - at)
        return false;
      at += same;
      // There is nothing there that it could be the same as.
      if (same != 0 && at > had)
        return false;
      previous += (step >> 1) ^ (0u - (step & 1));
      ids[at++] = previous;
    }
    if (at < ids.size() && ids.size() > had)
      return false;
  }
  loaded->list = state.list;
  return HashState(ids, state.sizes) == state.hash;
}

const Rollback::MachineImage* StateStore::Load(int frame, Loaded* loaded)
{
  State state;
  u64 index_number;
  {
    std::lock_guard lock(m_mutex);
    const auto it = m_states.find(frame);
    if (it == m_states.end())
      return nullptr;
    state = it->second;
    index_number = m_index_number;
  }
  const bool other_index = loaded->index_number != index_number;
  const bool listed = ReadIds(state, loaded);
  if (!listed)
    loaded->list_ids.clear();
  if (other_index)
  {
    // Its pieces have other numbers.
    loaded->index_number = index_number;
    loaded->pieces.clear();
    loaded->state_pieces = 0;
    for (Unpacked& unpacked : loaded->unpacked)
      unpacked.block = ~u32{0};
  }
  if (!listed)
    return nullptr;
  if (Assemble(state, loaded))
    return &loaded->image;
  // The image is now a mix, so the next one starts from nothing.
  loaded->pieces.clear();
  loaded->state_pieces = 0;
  return nullptr;
}

// The bytes of the file that Unpack needs to go on from where `to` is.
std::pair<u64, size_t> StateStore::PackedPlace(const Block& block, u32 end, size_t from)
{
  size_t last = from;
  for (u32 done = from == 0 ? 0 : block.pieces[from - 1].end; done < end; ++last)
  {
    if (last >= block.pieces.size())
      return {};
    done = block.pieces[last].end;
  }
  if (last == from)
    return {};
  const u64 begin = block.pieces[from].offset;
  return {begin, block.pieces[last - 1].offset + block.pieces[last - 1].size - begin};
}

// Unpacks a block at least as far as `end`. `packed`: what is at PackedPlace, which is at `place`.
bool StateStore::Unpack(u32 number, const Block& block, u32 end, std::span<const u8> packed,
                        u64 place, Unpacked* to)
{
  if (!to->zstd)
    to->zstd.reset(ZSTD_createDCtx());
  if (to->block != number || to->bytes.empty())
  {
    to->block = ~u32{0};
    to->pieces = 0;
    to->done = 0;
    to->bytes.resize(kMaxBlock);
    ZSTD_DCtx_reset(to->zstd.get(), ZSTD_reset_session_and_parameters);
    ZSTD_DCtx_setParameter(to->zstd.get(), ZSTD_d_stableOutBuffer, 1);
  }
  ZSTD_outBuffer out{to->bytes.data(), to->bytes.size(), to->done};
  bool ok = true;
  for (; ok && to->done < end; ++to->pieces)
  {
    if (to->pieces >= block.pieces.size())
    {
      ok = false;
      break;
    }
    const Packed& piece = block.pieces[to->pieces];
    const u64 at = piece.offset - place;
    if (piece.offset < place || at > packed.size() || piece.size > packed.size() - at)
    {
      ok = false;
      break;
    }
    const auto bytes = packed.subspan(at, piece.size);
    ok = XXH3_64bits(bytes.data(), bytes.size()) == piece.hash;
    ZSTD_inBuffer in{bytes.data(), bytes.size(), 0};
    while (ok && (in.pos < in.size || out.pos < piece.end))
    {
      const size_t before = in.pos + out.pos;
      const size_t result = ZSTD_decompressStream(to->zstd.get(), &out, &in);
      ok = !ZSTD_isError(result) && in.pos + out.pos != before;
    }
    ok = ok && out.pos == piece.end;
    to->done = piece.end;
  }
  // Or half a block could pass for a whole one.
  to->block = ok ? number : ~u32{0};
  return ok;
}

// What the file has of a piece, with room for what the disc has.
void StateStore::PlacePiece(const Chunk& chunk, const std::vector<DiscPart>& parts, const u8* from,
                            u8* to)
{
  u32 at = 0;
  for (u32 i = 0; i < chunk.parts; ++i)
  {
    const DiscPart& part = parts[chunk.first_part + i];
    std::memcpy(to + at, from, part.at - at);
    from += part.at - at;
    at = u32{part.at} + part.size;
  }
  std::memcpy(to + at, from, chunk.size - at);
}

// Whether the disc gave what it did when this was stored.
bool StateStore::IsPiece(const Chunk& chunk, const u8* bytes)
{
  return chunk.parts == 0 || XXH3_64bits(bytes, chunk.size) == chunk.hash;
}

bool StateStore::Assemble(const State& state, Loaded* loaded)
{
  const std::vector<u32>& ids = loaded->list_ids;
  std::vector<Piece> pieces(ids.size());
  {
    std::lock_guard lock(m_mutex);
    for (size_t i = 0; i < ids.size(); ++i)
    {
      if (ids[i] >= m_chunks.size())
        return false;
      pieces[i] = {ids[i], m_chunks[ids[i]].size};
    }
  }

  // The savestate's chunks can move. If they did, put it together in the other buffer from the
  // pieces of the old one.
  const std::vector<Piece>& old = loaded->pieces;
  size_t state_pieces = 0;
  for (size_t at = 0; at < state.sizes[0]; ++state_pieces)
  {
    if (state_pieces >= pieces.size())
      return false;
    at += pieces[state_pieces].size;
  }
  bool same_places = !old.empty() && state_pieces == loaded->state_pieces;
  for (size_t i = 0; same_places && i < state_pieces; ++i)
    same_places = pieces[i].size == old[i].size;
  std::unordered_map<u32, size_t> old_places;
  if (!same_places)
  {
    size_t at = 0;
    for (size_t i = 0; i < loaded->state_pieces; ++i)
    {
      old_places.emplace(old[i].id, at);
      at += old[i].size;
    }
    loaded->spare_state.resize(state.sizes[0]);
  }
  // Memory pages stay where they are, whatever the savestate before them does.
  const bool same_memory = !old.empty() && std::equal(state.sizes.begin() + 1, state.sizes.end(),
                                                      loaded->sizes.begin() + 1);

  std::vector<std::pair<u32, u8*>> missing;
  const auto sections = SeekSections(loaded->image);
  size_t next = 0;
  for (size_t s = 0; s < sections.size(); ++s)
  {
    const bool moved = s == 0 && !same_places;
    std::vector<u8>& section = moved ? loaded->spare_state : *sections[s];
    section.resize(state.sizes[s]);
    for (size_t at = 0; at < section.size(); ++next)
    {
      if (next >= pieces.size() || pieces[next].size > section.size() - at)
        return false;
      const auto& [id, size] = pieces[next];
      u8* const to = section.data() + at;
      at += size;
      if (moved)
      {
        if (const auto place = old_places.find(id); place != old_places.end())
          std::memcpy(to, loaded->image.state.data() + place->second, size);
        else
          missing.emplace_back(id, to);
        continue;
      }
      const size_t was = s == 0 ? next : next - state_pieces + loaded->state_pieces;
      if ((s != 0 && !same_memory) || was >= old.size() || old[was] != pieces[next])
        missing.emplace_back(id, to);
    }
  }
  if (next != pieces.size())
    return false;
  if (!same_places)
    std::swap(loaded->image.state, loaded->spare_state);
  loaded->pieces = std::move(pieces);
  loaded->state_pieces = state_pieces;
  loaded->sizes = state.sizes;
  return Fill(std::move(missing), loaded);
}

// Gets the pieces that are missing, from the blocks they are in and from the disc. This thread
// reads, in order, as a hard disk can't do two things at once. A few others unpack if there is much
// to do.
bool StateStore::Fill(std::vector<std::pair<u32, u8*>> missing, Loaded* loaded)
{
  // A block up to its last piece that is needed.
  struct Work
  {
    u32 number;
    u32 end;
    size_t first;
    size_t last;
    Block block;
    // Who unpacked some of it already, if anyone.
    size_t whose = 0;
    u64 place = 0;
    std::vector<u8> packed;
  };
  // A part of the disc, and which of `wanted` it has.
  struct Run
  {
    u64 offset;
    u64 end;
    size_t first;
    size_t last;
  };
  struct Wanted
  {
    u64 disc;
    u32 size;
    u8* to;
  };
  std::vector<Chunk> chunks;
  std::vector<DiscPart> parts;
  std::vector<Work> work;
  std::vector<Wanted> wanted;
  std::vector<Run> runs;
  size_t unpack_bytes = 0;
  std::ranges::sort(missing);
  // What is needed of the index is copied, as another thread may add to it meanwhile.
  std::unique_lock lock(m_mutex);
  chunks.reserve(missing.size());
  for (size_t i = 0; i < missing.size(); ++i)
  {
    const auto& [id, to] = missing[i];
    Chunk& chunk = chunks.emplace_back(m_chunks[id]);
    if (chunk.zeros)
    {
      std::memset(to, 0, chunk.size);
      continue;
    }
    u32 kept = chunk.size;
    if (chunk.parts != 0)
    {
      const auto from = m_disc_parts.begin() + chunk.first_part;
      chunk.first_part = static_cast<u32>(parts.size());
      parts.insert(parts.end(), from, from + chunk.parts);
    }
    for (u32 j = 0; j < chunk.parts; ++j)
    {
      const DiscPart& part = parts[chunk.first_part + j];
      wanted.push_back({part.disc, part.size, to + part.at});
      kept -= part.size;
    }
    if (work.empty() || work.back().number != chunk.block)
      work.push_back({chunk.block, 0, i, i, m_blocks[chunk.block]});
    work.back().end = chunk.offset + kept;
    work.back().last = i + 1;
  }
  for (const Work& w : work)
    unpack_bytes += w.end;
  std::ranges::sort(wanted, {}, &Wanted::disc);
  for (size_t i = 0; i < wanted.size(); ++i)
  {
    const u64 end = wanted[i].disc + wanted[i].size;
    if (runs.empty() ||
        !IsInRun(runs.back().offset, runs.back().end, wanted[i].disc, wanted[i].size))
    {
      runs.push_back({wanted[i].disc, end, i, i});
    }
    runs.back().end = std::max(runs.back().end, end);
    runs.back().last = i + 1;
    unpack_bytes += wanted[i].size;
  }
  if (!runs.empty() && !m_disc.reader)
    return false;
  lock.unlock();

  constexpr int READ = 1;
  constexpr int FAILED = 2;
  auto& unpacked = loaded->unpacked;
  std::vector<std::atomic<int>> states(work.size());
  std::vector<std::atomic<bool>> taken(work.size());
  std::vector<std::pair<u64, size_t>> places;
  for (Work& w : work)
  {
    w.whose = std::ranges::find(unpacked, w.number, &Unpacked::block) - unpacked.begin();
    places.push_back(
        PackedPlace(w.block, w.end, w.whose < unpacked.size() ? unpacked[w.whose].pieces : 0));
  }
  std::atomic<bool> ok{true};
  const auto help = [&](size_t me) {
    for (const size_t whose : {me, unpacked.size()})
    {
      for (size_t i = 0; i < work.size(); ++i)
      {
        Work& w = work[i];
        if (w.whose != whose || taken[i].exchange(true))
          continue;
        states[i].wait(0);
        if (!ok || states[i] == FAILED ||
            !Unpack(w.number, w.block, w.end, w.packed, w.place, &unpacked[me]))
        {
          ok = false;
          continue;
        }
        w.packed = {};
        for (size_t j = w.first; j < w.last; ++j)
        {
          if (!chunks[j].zeros)
          {
            PlacePiece(chunks[j], parts, unpacked[me].bytes.data() + chunks[j].offset,
                       missing[j].second);
          }
        }
      }
    }
  };
  std::vector<std::future<void>> helpers;
  const bool many = unpack_bytes >= 1u << 20;
  for (size_t i = 0; many && i < unpacked.size(); ++i)
    helpers.push_back(std::async(std::launch::async, help, i));
  for (size_t i = 0; i < work.size(); ++i)
  {
    work[i].place = places[i].first;
    work[i].packed.resize(places[i].second);
    const bool read = ReadAt(places[i].first, work[i].packed.data(), work[i].packed.size());
    states[i] = read ? READ : FAILED;
    states[i].notify_all();
  }
  std::vector<u8> bytes;
  for (const Run& run : runs)
  {
    bytes.resize(run.end - run.offset);
    if (!ok || !m_disc.reader->Read(run.offset, bytes.size(), bytes.data()))
    {
      ok = false;
      break;
    }
    for (size_t j = run.first; j < run.last; ++j)
      std::memcpy(wanted[j].to, bytes.data() + (wanted[j].disc - run.offset), wanted[j].size);
  }
  for (size_t i = 0; !many && i < unpacked.size(); ++i)
    help(i);
  for (auto& helper : helpers)
    helper.get();
  if (!ok)
    return false;
  for (size_t i = 0; i < missing.size(); ++i)
  {
    if (!IsPiece(chunks[i], missing[i].second))
      return false;
  }
  return true;
}
}  // namespace Rollback::LinkReplay
