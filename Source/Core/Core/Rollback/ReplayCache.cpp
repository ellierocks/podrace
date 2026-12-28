// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/ReplayCache.h"

#include <algorithm>
#include <cstring>
#include <filesystem>
#include <future>
#include <iterator>
#include <numeric>
#include <span>

#ifndef _WIN32
#include <sys/file.h>
#endif

#include <fmt/format.h>
#include <xxh3.h>
#include <zstd.h>

#include "Common/CommonPaths.h"
#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Common/StringUtil.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr char kMagic[4] = {'P', 'R', 'S', 'C'};
constexpr u32 kVersion = 2;
constexpr size_t kHeaderSize = 32;
constexpr size_t kRecordHeaderSize = 5;
constexpr u8 kRecordMarker = 2;
constexpr u8 kRecordBlock = 3;
constexpr u8 kRecordState = 4;
constexpr u8 kRecordComplete = 5;
constexpr u8 kRecordDistrust = 6;
constexpr u8 kRecordRooms = 7;
constexpr size_t kMarkerSize = 12;
constexpr size_t kStateFixedSize = 32;
constexpr size_t kHashedChunkSize = 20;

constexpr int kZstdLevel = 1;
constexpr size_t kPageSize = 4096;
constexpr size_t kMinChunk = 2048;
constexpr size_t kMaxChunk = 16384;
constexpr size_t kBlockSize = 256 << 10;
constexpr size_t kMaxImageBytes = 256ull << 20;
constexpr u32 kMaxChunks = kMaxImageBytes / kMinChunk + 8;
constexpr size_t kMaxQueue = 3;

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

// Exists while the states in the file at `path` are known to be wrong. Whoever writes the file next
// drops them; until then nobody reads it. A file of its own, as only one process may write `path`.
std::string DistrustPath(const std::string& path)
{
  return path + ".distrusted";
}

// The sections of an image, in the order they are stored.
std::array<const std::vector<u8>*, 4> Sections(const Rollback::MachineImage& image)
{
  return {&image.state, &image.mem1, &image.mem2, &image.l1_cache};
}

std::array<std::vector<u8>*, 4> Sections(Rollback::MachineImage& image)
{
  return {&image.state, &image.mem1, &image.mem2, &image.l1_cache};
}

u64 HashImage(const Rollback::MachineImage& image)
{
  const std::unique_ptr<XXH3_state_t, decltype(&XXH3_freeState)> state(XXH3_createState(),
                                                                       &XXH3_freeState);
  XXH3_64bits_reset(state.get());
  for (const auto* section : Sections(image))
    XXH3_64bits_update(state.get(), section->data(), section->size());
  return XXH3_64bits_digest(state.get());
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

StateStore::StateStore() = default;

StateStore::~StateStore()
{
  Close();
}

void StateStore::Close()
{
  std::scoped_lock lock(m_mutex, m_data_mutex);
  m_blocks.clear();
  m_chunks.clear();
  m_states.clear();
  m_markers.clear();
  m_rooms.clear();
  m_complete_to.reset();
  m_known = {};
  m_path.clear();
  m_in_memory = m_writes = false;
  m_end = 0;
  m_reader.Close();
  m_writer.Close();
  m_memory = {};
  m_decoded = {};
  m_image = {};
  m_spare_state = {};
  m_image_ids.clear();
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
#ifndef _WIN32
  if (flock(fileno(m_writer.GetHandle()), LOCK_EX | LOCK_NB) != 0)
  {
    m_writer.Close();
    return false;
  }
#endif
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
      for (u32 i = 0; m_keep_hashes && i < count; ++i)
      {
        const u8* at = data.data() + i * kHashedChunkSize;
        m_known.emplace(Hash{GetU64(at), GetU64(at + 8)}, static_cast<u32>(m_chunks.size() + i));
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
      state.hash = GetU64(data.data() + 20);
      state.count = GetU32(data.data() + 28);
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

bool StateStore::Append(int frame, const Rollback::MachineImage& image)
{
  if (!m_writes)
    return false;
  struct New
  {
    Hash hash;
    std::span<const u8> data;
  };
  std::vector<New> added;
  std::vector<u32> ids;
  const u32 first_id = static_cast<u32>(m_chunks.size());
  const auto add = [&](std::span<const u8> data) {
    const XXH128_hash_t h = XXH3_128bits(data.data(), data.size());
    const Hash hash{h.low64, h.high64};
    const auto [it, is_new] = m_known.try_emplace(hash, first_id + static_cast<u32>(added.size()));
    if (is_new)
      added.push_back({hash, data});
    ids.push_back(it->second);
  };
  const auto sections = Sections(image);
  for (std::span<const u8> rest = *sections[0]; !rest.empty();)
  {
    const size_t cut = NextCut(rest);
    add(rest.first(cut));
    rest = rest.subspan(cut);
  }
  // Memory never moves, so fixed pages do.
  for (size_t s = 1; s < sections.size(); ++s)
  {
    for (std::span<const u8> rest = *sections[s]; !rest.empty();)
    {
      const size_t size = std::min(kPageSize, rest.size());
      add(rest.first(size));
      rest = rest.subspan(size);
    }
  }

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
  bool ok = true;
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

  State state;
  for (size_t s = 0; s < sections.size(); ++s)
    state.sizes[s] = static_cast<u32>(sections[s]->size());
  state.hash = HashImage(image);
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
  std::lock_guard lock(m_mutex);
  m_blocks.insert(m_blocks.end(), blocks.begin(), blocks.end());
  m_chunks.insert(m_chunks.end(), chunks.begin(), chunks.end());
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

const Rollback::MachineImage* StateStore::Load(int frame)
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

  if (Assemble(state, ids) && HashImage(m_image) == state.hash)
  {
    m_image_ids = std::move(ids);
    m_image_sizes = state.sizes;
    return &m_image;
  }
  // The image is now a mix, so the next one starts from nothing.
  m_image_ids.clear();
  return nullptr;
}

bool StateStore::Assemble(const State& state, const std::vector<u32>& ids)
{
  struct Need
  {
    Chunk chunk;
    u8* to;
  };
  std::vector<Need> needs;
  std::vector<Block> blocks;
  {
    std::lock_guard lock(m_mutex);
    const auto chunk_size = [&](u32 id) { return id < m_chunks.size() ? m_chunks[id].size : 0; };

    // The savestate's chunks can move. If they did, put it together in the other buffer from the
    // pieces of the old one.
    size_t state_chunks = 0;
    bool same_places = m_image_ids.size() == ids.size() && m_image_sizes == state.sizes;
    for (size_t at = 0; at < state.sizes[0]; ++state_chunks)
    {
      if (state_chunks >= ids.size() || chunk_size(ids[state_chunks]) == 0)
        return false;
      at += chunk_size(ids[state_chunks]);
      same_places =
          same_places && chunk_size(ids[state_chunks]) == chunk_size(m_image_ids[state_chunks]);
    }
    std::unordered_map<u32, size_t> old_places;
    if (!same_places)
    {
      size_t at = 0;
      for (size_t i = 0; i < m_image_ids.size() && at < m_image_sizes[0]; ++i)
      {
        old_places.emplace(m_image_ids[i], at);
        at += chunk_size(m_image_ids[i]);
      }
      m_spare_state.resize(state.sizes[0]);
    }
    const size_t old_state_chunks = old_places.empty() ? 0 : [&] {
      size_t count = 0;
      for (size_t at = 0; count < m_image_ids.size() && at < m_image_sizes[0]; ++count)
        at += chunk_size(m_image_ids[count]);
      return count;
    }();

    std::vector<std::pair<u32, u8*>> missing;
    const auto sections = Sections(m_image);
    size_t next = 0;
    for (size_t s = 0; s < sections.size(); ++s)
    {
      std::vector<u8>& section = s == 0 && !same_places ? m_spare_state : *sections[s];
      section.resize(state.sizes[s]);
      const size_t skipped = same_places ? 0 : state_chunks;
      for (size_t at = 0; at < section.size(); ++next)
      {
        if (next >= ids.size())
          return false;
        const u32 id = ids[next];
        const u32 size = chunk_size(id);
        if (size == 0 || size > section.size() - at)
          return false;
        u8* const to = section.data() + at;
        at += size;
        if (s == 0 && !same_places)
        {
          if (const auto old = old_places.find(id); old != old_places.end())
            std::memcpy(to, m_image.state.data() + old->second, size);
          else
            missing.emplace_back(id, to);
          continue;
        }
        // Memory pages stay where they are, whatever the savestate before them does.
        const size_t old = same_places ? next : next - skipped + old_state_chunks;
        const bool usable = m_image_sizes[1] == state.sizes[1] &&
                            m_image_sizes[2] == state.sizes[2] &&
                            m_image_sizes[3] == state.sizes[3];
        if (!usable || old >= m_image_ids.size() || m_image_ids[old] != id)
          missing.emplace_back(id, to);
      }
    }
    if (next != ids.size())
      return false;
    if (!same_places)
      std::swap(m_image.state, m_spare_state);

    std::ranges::sort(missing);
    needs.reserve(missing.size());
    for (const auto& [id, to] : missing)
    {
      const Chunk& chunk = m_chunks[id];
      if (needs.empty() || needs.back().chunk.block != chunk.block)
        blocks.push_back(m_blocks[chunk.block]);
      needs.push_back({chunk, to});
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
  std::array<bool, std::tuple_size_v<decltype(m_decoded)>> claimed{};
  std::vector<Decoded*> slots(groups.size());
  for (size_t g = 0; g < groups.size(); ++g)
  {
    const size_t index = groups[g].front().chunk.block % m_decoded.size();
    if (!std::exchange(claimed[index], true))
      slots[g] = &m_decoded[index];
  }
  std::atomic<size_t> next_group{0};
  const auto unpack = [&] {
    std::vector<u8> compressed;
    Decoded scratch;
    for (size_t g; (g = next_group.fetch_add(1)) < groups.size();)
    {
      const Block& block = blocks[g];
      Decoded& decoded = slots[g] ? *slots[g] : scratch;
      auto& raw = decoded.bytes;
      if (decoded.offset != block.offset || raw.size() != block.raw)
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
        decoded.offset = block.offset;
      }
      for (const Need& need : groups[g])
        std::memcpy(need.to, raw.data() + need.chunk.offset, need.chunk.size);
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

// Where a run's states are until its replay is played, as a replay's hash is only known at its end.
static std::string RecordedPath(const std::string& cache_dir, const std::string& replay_path)
{
  return cache_dir + DIR_SEP + "recorded-" + PathToString(StringToPath(replay_path).stem()) +
         ".seekcache";
}

static StateStore::Identity RecordedIdentity(u64 compat_hash, const std::string& meta)
{
  return {compat_hash, XXH3_64bits(meta.data(), meta.size()), 0};
}

ReplayCache::~ReplayCache()
{
  Close();
}

u64 ReplayCache::HashReplayFile(const std::string& path, u64* out_size)
{
  File::IOFile file(path, "rb");
  const u64 size = file.IsOpen() ? file.GetSize() : 0;
  if (out_size)
    *out_size = size;
  if (!file.IsOpen())
    return 0;

  constexpr u64 kSample = 64 << 10;
  std::vector<u8> data;
  PutU64(&data, size);
  const size_t head = static_cast<size_t>(std::min(size, kSample * 2));
  data.resize(8 + head);
  const size_t first = size > kSample * 2 ? kSample : head;
  if (!file.ReadBytes(data.data() + 8, first))
    return 0;
  if (first < head && (!file.Seek(static_cast<s64>(size - kSample), File::SeekOrigin::Begin) ||
                       !file.ReadBytes(data.data() + 8 + first, head - first)))
  {
    return 0;
  }
  return XXH3_64bits(data.data(), data.size());
}

void ReplayCache::Init(const std::string& replay_path, const std::string& cache_dir,
                       u64 compat_hash, Role role, size_t ram_budget, size_t disk_budget)
{
  Close();
  StateStore::Identity identity{compat_hash};
  identity.replay_hash = HashReplayFile(replay_path, &identity.replay_size);
  m_writes_file = false;
  m_distrusted = false;
  m_file_path.clear();
  if (!cache_dir.empty() && identity.replay_hash != 0)
  {
    File::CreateFullPath(cache_dir + DIR_SEP);
    const std::string path =
        cache_dir + DIR_SEP + fmt::format("{:016x}.seekcache", identity.replay_hash);
    m_file_path = path;
    if (!File::Exists(path) &&
        StateStore::Adopt(RecordedPath(cache_dir, replay_path),
                          RecordedIdentity(compat_hash, PodraceReplay::ReadMeta(replay_path)), path,
                          identity))
    {
      NOTICE_LOG_FMT(ROLLBACK, "ReplayCache: using the states stored during the run");
    }
    if (role == Role::Write)
    {
      PruneCacheDirectory(cache_dir, path, disk_budget);
      m_writes_file = m_file.OpenWriter(path, identity, disk_budget);
    }
    if (!m_writes_file)
      m_file.OpenReader(path, identity);
  }
  if (!m_writes_file)
    m_memory.OpenMemory(ram_budget);
  StartWorker();
}

void ReplayCache::InitRecording(const std::string& replay_path, const std::string& meta,
                                const std::string& cache_dir, u64 compat_hash, size_t disk_budget)
{
  Close();
  m_distrusted = false;
  File::CreateFullPath(cache_dir + DIR_SEP);
  m_file_path = RecordedPath(cache_dir, replay_path);
  File::Delete(m_file_path, File::IfAbsentBehavior::NoConsoleWarning);
  PruneCacheDirectory(cache_dir, m_file_path, disk_budget);
  m_writes_file =
      m_file.OpenWriter(m_file_path, RecordedIdentity(compat_hash, meta), disk_budget / 4);
  if (m_writes_file)
    StartWorker();
}

void ReplayCache::StartWorker()
{
  m_running = true;
  m_worker = std::thread([this] { WorkerLoop(); });
}

void ReplayCache::Close()
{
  if (m_worker.joinable())
  {
    {
      std::lock_guard lock(m_mutex);
      m_running = false;
    }
    m_cv.notify_all();
    m_worker.join();
  }
  m_file.Close();
  m_memory.Close();
  m_writes_file = false;
  m_spare = {};
}

void ReplayCache::PruneCacheDirectory(const std::string& dir, const std::string& keep,
                                      size_t budget) const
{
  namespace fs = std::filesystem;
  struct Found
  {
    fs::path path;
    u64 size;
    fs::file_time_type time;
  };
  std::error_code ec;
  std::vector<Found> files;
  u64 total = 0;
  for (const auto& entry : fs::directory_iterator(StringToPath(dir), ec))
  {
    if (entry.path().extension() != ".seekcache")
      continue;
    Found file{entry.path(), entry.file_size(ec), entry.last_write_time(ec)};
    if (ec)
      continue;
    total += file.size;
    files.push_back(std::move(file));
  }
  std::ranges::sort(files, {}, &Found::time);
  for (const Found& file : files)
  {
    if (total <= budget)
      break;
    if (file.path != StringToPath(keep) && fs::remove(file.path, ec))
    {
      total -= file.size;
      fs::remove(StringToPath(DistrustPath(PathToString(file.path))), ec);
    }
  }
}

void ReplayCache::WorkerLoop()
{
  std::unique_lock lock(m_mutex);
  for (;;)
  {
    m_cv.wait(lock, [this] { return !m_queue.empty() || !m_running; });
    if (m_queue.empty())
      break;
    const auto work = std::move(m_queue.front());
    m_queue.pop_front();
    lock.unlock();
    work();
    lock.lock();
    m_done_cv.notify_all();
  }
}

void ReplayCache::StoreAsync(int frame, Rollback::MachineImage image)
{
  if (frame < 0 || image.state.empty() || Has(frame))
    return;
  std::lock_guard lock(m_mutex);
  if (!m_running || m_queue.size() >= kMaxQueue)
    return;
  ++m_queued_frames[frame];
  m_queue.push_back(
      [this, frame, image = std::make_shared<Rollback::MachineImage>(std::move(image))] {
        Own().Append(frame, *image);
        std::lock_guard done(m_mutex);
        if (--m_queued_frames[frame] == 0)
          m_queued_frames.erase(frame);
        m_spare = std::move(*image);
      });
  m_cv.notify_one();
}

Rollback::MachineImage ReplayCache::TakeSpare()
{
  std::lock_guard lock(m_mutex);
  return std::exchange(m_spare, {});
}

void ReplayCache::KeepSpare(Rollback::MachineImage image)
{
  std::lock_guard lock(m_mutex);
  m_spare = std::move(image);
}

void ReplayCache::StoreMarker(const PodraceReplay::Marker& marker)
{
  std::lock_guard lock(m_mutex);
  if (!m_running)
    return;
  m_queue.push_back([this, marker] {
    // Every viewing finds the same ones again.
    const auto same = [&](const PodraceReplay::Marker& other) {
      return other.frame == marker.frame && other.kind == marker.kind &&
             other.flags == marker.flags && other.value == marker.value;
    };
    if (std::ranges::none_of(Markers(), same))
      Own().AppendMarker(marker);
  });
  m_cv.notify_one();
}

void ReplayCache::StoreRoom(const PodraceReplay::RoomSplit& room)
{
  std::lock_guard lock(m_mutex);
  if (!m_running)
    return;
  m_queue.push_back([this, room] {
    const auto same = [&](const PodraceReplay::RoomSplit& other) {
      return other.start_frame == room.start_frame && other.kind == room.kind;
    };
    if (std::ranges::none_of(Rooms(), same))
      Own().AppendRoom(room);
  });
  m_cv.notify_one();
}

void ReplayCache::MarkComplete(int last_frame)
{
  std::lock_guard lock(m_mutex);
  if (!m_running)
    return;
  m_queue.push_back([this, last_frame] { Own().AppendComplete(last_frame); });
  m_cv.notify_one();
}

bool ReplayCache::Poll()
{
  return !m_writes_file && !m_distrusted && m_file.Poll();
}

std::vector<PodraceReplay::Marker> ReplayCache::Markers() const
{
  auto markers = m_file.Markers();
  const auto more = m_memory.Markers();
  markers.insert(markers.end(), more.begin(), more.end());
  return markers;
}

std::vector<PodraceReplay::RoomSplit> ReplayCache::Rooms() const
{
  auto rooms = m_file.Rooms();
  std::ranges::move(m_memory.Rooms(), std::back_inserter(rooms));
  return rooms;
}

bool ReplayCache::Has(int frame) const
{
  {
    std::lock_guard lock(m_mutex);
    if (m_queued_frames.contains(frame))
      return true;
  }
  return m_file.Has(frame) || m_memory.Has(frame);
}

std::optional<int> ReplayCache::Nearest(int target) const
{
  std::optional<int> best;
  {
    std::lock_guard lock(m_mutex);
    if (const auto it = m_queued_frames.upper_bound(target); it != m_queued_frames.begin())
      best = std::prev(it)->first;
  }
  return std::max({best, m_file.Nearest(target), m_memory.Nearest(target)});
}

const Rollback::MachineImage* ReplayCache::Load(int frame)
{
  {
    std::unique_lock lock(m_mutex);
    m_done_cv.wait(lock, [&] { return !m_queued_frames.contains(frame); });
  }
  for (StateStore* store : {&m_file, &m_memory})
  {
    if (!store->Has(frame))
      continue;
    if (const auto* image = store->Load(frame))
      return image;
    WARN_LOG_FMT(ROLLBACK, "ReplayCache: the state at frame {} is damaged", frame);
    store->Forget(frame);
  }
  return nullptr;
}

void ReplayCache::Distrust()
{
  {
    std::unique_lock lock(m_mutex);
    m_done_cv.wait(lock, [&] { return m_queued_frames.empty(); });
  }
  m_distrusted = true;
  m_memory.ForgetAll();
  m_file.ForgetAll();
  if (m_file_path.empty())
    return;
  const auto mark = [this] { File::CreateEmptyFile(DistrustPath(m_file_path)); };
  if (!m_writes_file)
  {
    mark();
    return;
  }
  std::lock_guard lock(m_mutex);
  // Before anything stored from now on.
  m_queue.push_back([this, mark] {
    if (!m_file.AppendDistrust())
      mark();
  });
  m_cv.notify_one();
}

std::vector<int> ReplayCache::Frames() const
{
  std::vector<int> frames = m_file.Frames();
  const std::vector<int> more = m_memory.Frames();
  frames.insert(frames.end(), more.begin(), more.end());
  std::ranges::sort(frames);
  const auto repeated = std::ranges::unique(frames);
  frames.erase(repeated.begin(), repeated.end());
  return frames;
}

std::vector<std::pair<int, int>> ReplayCache::Unseen(int end) const
{
  std::vector<std::pair<int, int>> seen;
  for (const auto& m : Markers())
  {
    if (m.kind == PodraceReplay::kMarkerSeen)
      seen.emplace_back(static_cast<int>(m.frame), m.value);
  }
  std::ranges::sort(seen);
  seen.emplace_back(end, end);
  const std::vector<int> frames = Frames();
  std::vector<std::pair<int, int>> unseen;
  int at = 0;
  for (const auto& [from, to] : seen)
  {
    if (from > at)
    {
      // It can only start from a state.
      const auto after = std::ranges::upper_bound(frames, at);
      unseen.emplace_back(after == frames.begin() ? 0 : *std::prev(after), from);
    }
    at = std::max(at, to);
  }
  if (unseen.empty())
    unseen.emplace_back(at, end);
  return unseen;
}

size_t ReplayCache::Count() const
{
  return Frames().size();
}

int ReplayCache::LastFrame() const
{
  const std::vector<int> frames = Frames();
  return frames.empty() ? -1 : frames.back();
}

std::optional<int> ReplayCache::CompleteTo() const
{
  return std::max(m_file.CompleteTo(), m_memory.CompleteTo());
}

std::vector<std::pair<int, int>> ReplayCache::Covered(int reach) const
{
  std::vector<std::pair<int, int>> covered;
  for (const int frame : Frames())
  {
    if (!covered.empty() && frame <= covered.back().second)
      covered.back().second = frame + reach;
    else
      covered.emplace_back(frame, frame + reach);
  }
  return covered;
}
}  // namespace Rollback::LinkReplay
