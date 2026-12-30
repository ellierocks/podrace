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
#include <zstd.h>

#include "Common/FileUtil.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr char kMagic[4] = {'P', 'R', 'S', 'C'};
constexpr u32 kVersion = 3;
constexpr size_t kHeaderSize = 32;
constexpr size_t kRecordHeaderSize = 5;
constexpr u8 kRecordMarker = 2;
constexpr u8 kRecordBlock = 3;
constexpr u8 kRecordState = 4;
constexpr u8 kRecordComplete = 5;
constexpr u8 kRecordDistrust = 6;
constexpr u8 kRecordRooms = 7;
constexpr size_t kMarkerSize = 12;
constexpr size_t kStateFixedSize = 24 + SEEK_SECTIONS * 4;
constexpr size_t kHashedChunkSize = 20;

constexpr int kZstdLevel = 1;
constexpr size_t kMinChunk = 2048;
constexpr size_t kMaxChunk = 16384;
constexpr size_t kBlockSize = 256 << 10;
constexpr size_t kMaxImageBytes = 256ull << 20;
constexpr u32 kMaxChunks = kMaxImageBytes / kMinChunk + 8;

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
  m_path.clear();
  m_in_memory = m_writes = false;
  m_end = 0;
  m_reader.Close();
  m_writer.Close();
  m_memory = {};
}

void StateStore::ClearIndex()
{
  m_blocks.clear();
  m_chunks.clear();
  m_hashes.clear();
  m_states.clear();
  m_markers.clear();
  m_rooms.clear();
  m_complete_to.reset();
  m_known = {};
}

void StateStore::OpenMemory(size_t budget)
{
  Close();
  m_budget = budget;
  m_in_memory = m_writes = true;
}

void StateStore::OpenReader(const std::string& path, const Identity& identity)
{
  Close();
  Open(path, identity, false);
}

void StateStore::Open(const std::string& path, const Identity& identity, bool keep_hashes)
{
  m_keep_hashes = keep_hashes;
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

bool StateStore::OpenWriter(const std::string& path, const Identity& identity, size_t budget)
{
  Close();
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
  Open(path, identity, true);
  m_budget = budget;
  const u64 end = m_end;
  const bool distrusted = File::Exists(DistrustPath(path));
  if (m_reader.IsOpen())
  {
    // What another process was writing when it stopped may end in half a record.
    if (!m_writer.Resize(end) || !m_writer.Seek(static_cast<s64>(end), File::SeekOrigin::Begin))
      return false;
    m_writes = true;
    if (distrusted && !AppendDistrust())
      return false;
  }
  else
  {
    const std::vector<u8> header = MakeHeader(identity);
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
  const u64 before = m_end;
  ReadRecords();
  return m_end != before;
}

void StateStore::ReadRecords()
{
  const u64 file_size = m_reader.GetSize();
  std::vector<u8> data;
  const auto read = [&](u64 offset, size_t size) {
    data.resize(size);
    m_reader.ClearError();
    return m_reader.Seek(static_cast<s64>(offset), File::SeekOrigin::Begin) &&
           m_reader.ReadBytes(data.data(), size);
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
    if (type == kRecordMarker && length == kMarkerSize && read(body, length))
    {
      m_markers.push_back(
          {GetU32(data.data()), data[4], data[5], static_cast<s32>(GetU32(data.data() + 8))});
    }
    else if (type == kRecordRooms && read(body, length))
    {
      std::ranges::move(PodraceReplay::DecodeRooms(data), std::back_inserter(m_rooms));
    }
    else if (type == kRecordBlock && length > 8 && read(body, 8))
    {
      const u32 count = GetU32(data.data());
      const u32 raw = GetU32(data.data() + 4);
      const u64 table = u64{count} * kHashedChunkSize;
      if (raw > kBlockSize + kMaxChunk || 8 + table >= length || !read(body + 8, table))
        break;
      u32 offset = 0;
      std::vector<Chunk> chunks(count);
      for (u32 i = 0; i < count; ++i)
      {
        const u32 size = GetU32(data.data() + i * kHashedChunkSize + 16);
        // Checked before adding, or many sizes could wrap around to the right total.
        if (size == 0 || size > kMaxChunk || size > raw - offset)
        {
          offset = raw + 1;
          break;
        }
        chunks[i] = {static_cast<u32>(m_blocks.size()), offset, size};
        offset += size;
      }
      if (offset != raw)
        break;
      for (u32 i = 0; i < count; ++i)
      {
        const u8* at = data.data() + i * kHashedChunkSize;
        const Hash hash{GetU64(at), GetU64(at + 8)};
        if (m_keep_hashes)
          m_known.emplace(hash, static_cast<u32>(m_hashes.size()));
        m_hashes.push_back(hash);
      }
      m_chunks.insert(m_chunks.end(), chunks.begin(), chunks.end());
      m_blocks.push_back({body + 8 + table, static_cast<u32>(length - 8 - table), raw});
    }
    else if (type == kRecordState && length > kStateFixedSize && read(body, kStateFixedSize))
    {
      State state;
      const int frame = static_cast<s32>(GetU32(data.data()));
      for (size_t i = 0; i < state.sizes.size(); ++i)
        state.sizes[i] = GetU32(data.data() + 4 + i * 4);
      const u8* at = data.data() + 4 + state.sizes.size() * 4;
      state.hash = GetU64(at);
      state.game = GetU64(at + 8);
      state.count = GetU32(at + 16);
      state.offset = body + kStateFixedSize;
      state.compressed = length - kStateFixedSize;
      const u64 total = std::accumulate(state.sizes.begin(), state.sizes.end(), u64{0});
      if (frame >= 0 && total <= kMaxImageBytes && state.count <= kMaxChunks)
        m_states[frame] = state;
    }
    else if (type == kRecordComplete && length == 4 && read(body, length))
    {
      m_complete_to = static_cast<s32>(GetU32(data.data()));
    }
    else if (type == kRecordDistrust && length == 0)
    {
      ForgetIndexed();
    }
    else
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
    const auto next = m_memory.upper_bound(offset);
    if (next == m_memory.begin())
      return false;
    const auto& [start, data] = *std::prev(next);
    if (offset - start + size > data.size())
      return false;
    std::memcpy(out, data.data() + (offset - start), size);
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

bool StateStore::AppendDistrust()
{
  std::vector<u8> data;
  PutRecord(&data, kRecordDistrust, 0);
  if (!Write(data))
    return false;
  ForgetAll();
  return true;
}

u64 StateStore::HashPieces(const std::vector<Piece>& pieces,
                           const std::array<u32, SEEK_SECTIONS>& sizes)
{
  static_assert(sizeof(Piece) == 24);
  return XXH3_64bits_withSeed(pieces.data(), pieces.size() * sizeof(Piece),
                              XXH3_64bits(sizes.data(), sizeof(sizes)));
}

bool StateStore::Append(int frame, const SeekChange& change, bool start)
{
  if (!m_writes)
    return false;
  auto pages = std::exchange(m_last_pages, {});
  if (!change.whole && pages[1].empty())
    return false;
  struct New
  {
    Hash hash;
    std::span<const u8> data;
  };
  std::vector<New> added;
  const u32 first_id = static_cast<u32>(m_chunks.size());
  const auto add = [&](std::span<const u8> data) {
    const XXH128_hash_t h = XXH3_128bits(data.data(), data.size());
    const Hash hash{h.low64, h.high64};
    const auto [it, is_new] = m_known.try_emplace(hash, first_id + static_cast<u32>(added.size()));
    if (is_new)
      added.push_back({hash, data});
    return it->second;
  };
  State state;
  const auto sections = SeekSections(change.image);
  std::vector<u32> ids;
  state.sizes[0] = static_cast<u32>(sections[0]->size());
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
      state.sizes[s] = m_last_sizes[s];
      continue;
    }
    state.sizes[s] = static_cast<u32>(sections[s]->size());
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
         (index + 1) * SEEK_PAGE <= state.sizes[section];
    if (ok)
      pages[section][index] = add(std::span(change.bytes).subspan(i * SEEK_PAGE, SEEK_PAGE));
  }
  for (const auto& section : pages)
    ids.insert(ids.end(), section.begin(), section.end());

  std::vector<u8> data;
  std::vector<Block> blocks;
  std::vector<Chunk> chunks;
  std::vector<u8> raw;
  std::vector<u8> compressed;
  const auto compress = [&](const u8* src, size_t size) {
    compressed.resize(ZSTD_compressBound(size));
    const size_t written =
        ZSTD_compress(compressed.data(), compressed.size(), src, size, kZstdLevel);
    if (ZSTD_isError(written))
      return false;
    compressed.resize(written);
    return true;
  };
  const u64 base = m_end;
  for (size_t first = 0; first < added.size() && ok;)
  {
    raw.clear();
    size_t last = first;
    for (; last < added.size() && raw.size() < kBlockSize; ++last)
    {
      chunks.push_back({static_cast<u32>(m_blocks.size() + blocks.size()),
                        static_cast<u32>(raw.size()), static_cast<u32>(added[last].data.size())});
      raw.insert(raw.end(), added[last].data.begin(), added[last].data.end());
    }
    ok = compress(raw.data(), raw.size());
    const size_t count = last - first;
    PutRecord(&data, kRecordBlock, 8 + count * kHashedChunkSize + compressed.size());
    PutU32(&data, static_cast<u32>(count));
    PutU32(&data, static_cast<u32>(raw.size()));
    for (; first < last; ++first)
    {
      PutU64(&data, added[first].hash.low);
      PutU64(&data, added[first].hash.high);
      PutU32(&data, static_cast<u32>(added[first].data.size()));
    }
    blocks.push_back(
        {base + data.size(), static_cast<u32>(compressed.size()), static_cast<u32>(raw.size())});
    data.insert(data.end(), compressed.begin(), compressed.end());
  }

  std::vector<Piece> pieces;
  pieces.reserve(ids.size());
  for (const u32 id : ids)
  {
    pieces.push_back(id < first_id ?
                         Piece{m_hashes[id], m_chunks[id].size} :
                         Piece{added[id - first_id].hash, added[id - first_id].data.size()});
  }
  state.hash = HashPieces(pieces, state.sizes);
  state.game = start && change.whole ? GameHash(change.image) : 0;
  state.count = static_cast<u32>(ids.size());
  raw.clear();
  u32 previous = 0;
  for (const u32 id : ids)
    PutU32(&raw, id - std::exchange(previous, id));
  ok = ok && compress(raw.data(), raw.size());
  PutRecord(&data, kRecordState, kStateFixedSize + compressed.size());
  PutU32(&data, static_cast<u32>(frame));
  for (const u32 size : state.sizes)
    PutU32(&data, size);
  PutU64(&data, state.hash);
  PutU64(&data, state.game);
  PutU32(&data, state.count);
  state.offset = base + data.size();
  state.compressed = static_cast<u32>(compressed.size());
  data.insert(data.end(), compressed.begin(), compressed.end());

  if (!ok || !Write(data))
  {
    for (const New& chunk : added)
      m_known.erase(chunk.hash);
    return false;
  }
  m_last_pages = std::move(pages);
  m_last_sizes = state.sizes;
  std::lock_guard lock(m_mutex);
  m_blocks.insert(m_blocks.end(), blocks.begin(), blocks.end());
  m_chunks.insert(m_chunks.end(), chunks.begin(), chunks.end());
  for (const New& chunk : added)
    m_hashes.push_back(chunk.hash);
  m_states[frame] = state;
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

const Rollback::MachineImage* StateStore::Load(int frame, Loaded* loaded)
{
  State state;
  {
    std::lock_guard lock(m_mutex);
    const auto it = m_states.find(frame);
    if (it == m_states.end())
      return nullptr;
    state = it->second;
  }
  std::vector<u8> compressed(state.compressed);
  std::vector<u8> raw(size_t{state.count} * 4);
  if (!ReadAt(state.offset, compressed.data(), compressed.size()) ||
      ZSTD_decompress(raw.data(), raw.size(), compressed.data(), compressed.size()) != raw.size())
  {
    return nullptr;
  }
  std::vector<u32> ids(state.count);
  u32 previous = 0;
  for (size_t i = 0; i < ids.size(); ++i)
    ids[i] = previous += GetU32(raw.data() + i * 4);

  if (Assemble(state, ids, loaded))
    return &loaded->image;
  // The image is now a mix, so the next one starts from nothing.
  loaded->pieces.clear();
  loaded->state_pieces = 0;
  return nullptr;
}

bool StateStore::Assemble(const State& state, const std::vector<u32>& ids, Loaded* loaded)
{
  std::vector<Piece> pieces(ids.size());
  {
    std::lock_guard lock(m_mutex);
    for (size_t i = 0; i < ids.size(); ++i)
    {
      if (ids[i] >= m_chunks.size())
        return false;
      pieces[i] = {m_hashes[ids[i]], m_chunks[ids[i]].size};
    }
  }
  if (HashPieces(pieces, state.sizes) != state.hash)
    return false;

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
  std::unordered_map<Hash, size_t, HashOfHash> old_places;
  if (!same_places)
  {
    size_t at = 0;
    for (size_t i = 0; i < loaded->state_pieces; ++i)
    {
      old_places.emplace(old[i].hash, at);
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
      const auto& [hash, size] = pieces[next];
      u8* const to = section.data() + at;
      at += size;
      if (moved)
      {
        if (const auto place = old_places.find(hash); place != old_places.end())
          std::memcpy(to, loaded->image.state.data() + place->second, size);
        else
          missing.emplace_back(ids[next], to);
        continue;
      }
      const size_t was = s == 0 ? next : next - state_pieces + loaded->state_pieces;
      if ((s != 0 && !same_memory) || was >= old.size() || old[was] != pieces[next])
        missing.emplace_back(ids[next], to);
    }
  }
  if (next != pieces.size())
    return false;
  if (!same_places)
    std::swap(loaded->image.state, loaded->spare_state);
  loaded->pieces = std::move(pieces);
  loaded->state_pieces = state_pieces;
  loaded->sizes = state.sizes;

  struct Need
  {
    Chunk chunk;
    Hash hash;
    u8* to;
  };
  std::vector<Need> needs;
  std::vector<Block> blocks;
  std::ranges::sort(missing);
  needs.reserve(missing.size());
  {
    std::lock_guard lock(m_mutex);
    for (const auto& [id, to] : missing)
    {
      const Chunk& chunk = m_chunks[id];
      if (needs.empty() || needs.back().chunk.block != chunk.block)
        blocks.push_back(m_blocks[chunk.block]);
      needs.push_back({chunk, m_hashes[id], to});
    }
  }

  // Unpack the blocks they are in, on a few threads if there are many.
  std::vector<std::span<const Need>> groups;
  for (size_t i = 0; i < needs.size();)
  {
    size_t j = i;
    while (j < needs.size() && needs[j].chunk.block == needs[i].chunk.block)
      ++j;
    groups.emplace_back(needs.data() + i, j - i);
    i = j;
  }
  // Assign each slot to one group before launching helpers. Collisions use scratch space so
  // two workers can never read and overwrite the same buffer.
  std::array<bool, std::tuple_size_v<decltype(loaded->decoded)>> claimed{};
  std::vector<Loaded::Decoded*> slots(groups.size());
  for (size_t g = 0; g < groups.size(); ++g)
  {
    const size_t index = groups[g].front().chunk.block % loaded->decoded.size();
    if (!std::exchange(claimed[index], true))
      slots[g] = &loaded->decoded[index];
  }
  std::atomic<size_t> next_group{0};
  const auto unpack = [&] {
    std::vector<u8> compressed;
    Loaded::Decoded scratch;
    for (size_t g; (g = next_group.fetch_add(1)) < groups.size();)
    {
      const Block& block = blocks[g];
      Loaded::Decoded& decoded = slots[g] ? *slots[g] : scratch;
      auto& raw = decoded.bytes;
      if (decoded.store != this || decoded.offset != block.offset || raw.size() != block.raw)
      {
        compressed.resize(block.compressed);
        raw.resize(block.raw);
        if (!ReadAt(block.offset, compressed.data(), compressed.size()) ||
            ZSTD_decompress(raw.data(), raw.size(), compressed.data(), compressed.size()) !=
                raw.size())
        {
          raw.clear();  // Or it could pass for the block at offset 0
          return false;
        }
        decoded.store = this;
        decoded.offset = block.offset;
      }
      for (const Need& need : groups[g])
      {
        const u8* const from = raw.data() + need.chunk.offset;
        const XXH128_hash_t h = XXH3_128bits(from, need.chunk.size);
        if (Hash{h.low64, h.high64} != need.hash)
          return false;
        std::memcpy(need.to, from, need.chunk.size);
      }
    }
    return true;
  };
  std::vector<std::future<bool>> helpers;
  const size_t wanted = std::min<size_t>(groups.size() / 16, 3);
  for (size_t i = 0; i < wanted; ++i)
    helpers.push_back(std::async(std::launch::async, unpack));
  bool ok = unpack();
  for (auto& helper : helpers)
    ok = helper.get() && ok;
  return ok;
}
}  // namespace Rollback::LinkReplay
