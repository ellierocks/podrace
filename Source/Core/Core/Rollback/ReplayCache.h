// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <deque>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/IOFile.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/Rollback.h"

namespace Rollback::LinkReplay
{
// Game states of one replay, stored so that each different piece of memory is kept once: two states
// a few seconds apart share nearly everything, so a state costs about half a megabyte instead of
// ten. The data is a list of records that only grows, in a file or in memory:
//
//   Header (32 bytes): "PRSC" + u32 version + u64 compat + u64 replay hash + u64 replay size
//   Records:           u8 type + u32 length + payload
//     2 Marker:   u32 frame + u8 kind + u8 flags + u16 reserved + s32 value
//     3 Block:    u32 count + u32 raw size + count * (u64 hash low + u64 hash high + u32 size) +
//                 zstd(the chunks). Chunks are numbered in the order they are stored.
//     4 State:    u32 frame + u32 section sizes[4] + u64 hash of the whole image + u32 count +
//                 zstd(count * u32 chunk numbers, each as the difference from the one before)
//     5 Complete: u32 last frame. The states cover the whole replay.
//     7 Rooms:    a ROOMS chunk's payload (PodraceReplay.h), for a replay that has none itself.
//     6 Distrust: nothing. The states so far, but for the one at frame 0, turned out wrong.
//
// One process may append to a file while another reads it.
class StateStore
{
public:
  struct Identity
  {
    u64 compat = 0;
    u64 replay_hash = 0;
    u64 replay_size = 0;
  };

  StateStore();
  ~StateStore();
  StateStore(const StateStore&) = delete;
  StateStore& operator=(const StateStore&) = delete;

  // Keeps everything in memory, up to `budget` bytes.
  void OpenMemory(size_t budget);
  // Appends to `path`, keeping what is there if it is for this replay and starting over if not.
  // False if it can't be written, or another process is writing it.
  bool OpenWriter(const std::string& path, const Identity& identity, size_t budget);
  // Reads `path` as another process writes it. It doesn't have to exist yet: see Poll.
  void OpenReader(const std::string& path, const Identity& identity);
  void Close();
  // Turns the closed file at `from` into one at `to` for another identity, without its states
  // changing. False, with both as they were, if `from` isn't there or isn't for `identity`.
  static bool Adopt(const std::string& from, const Identity& identity, const std::string& to,
                    const Identity& new_identity);

  // Reader: takes in what was appended since. True if there is anything new.
  bool Poll();

  // Writer thread only.
  bool Append(int frame, const Rollback::MachineImage& image);
  void AppendMarker(const PodraceReplay::Marker& marker);
  void AppendRoom(const PodraceReplay::RoomSplit& room);
  void AppendComplete(int last_frame);
  // Makes every reader forget the states so far, now and later.
  bool AppendDistrust();

  std::vector<int> Frames() const;
  bool Has(int frame) const;
  std::optional<int> Nearest(int target) const;
  void Forget(int frame);
  // Every state but the one at frame 0.
  void ForgetAll();
  std::vector<PodraceReplay::Marker> Markers() const;
  std::vector<PodraceReplay::RoomSplit> Rooms() const;
  std::optional<int> CompleteTo() const;
  size_t Bytes() const { return m_end.load(std::memory_order_relaxed); }

  // The state at `frame`, or null if it is missing or damaged. It is made by changing the state
  // of the previous call in place, so it stays valid only until the next one.
  const Rollback::MachineImage* Load(int frame);

private:
  struct Block
  {
    u64 offset = 0;
    u32 compressed = 0;
    u32 raw = 0;
  };
  struct Chunk
  {
    u32 block = 0;
    u32 offset = 0;
    u32 size = 0;
  };
  struct State
  {
    std::array<u32, 4> sizes{};
    u64 hash = 0;
    u32 count = 0;
    u64 offset = 0;
    u32 compressed = 0;
  };
  struct Hash
  {
    u64 low = 0;
    u64 high = 0;
    bool operator==(const Hash&) const = default;
  };
  struct HashOfHash
  {
    size_t operator()(const Hash& hash) const { return static_cast<size_t>(hash.low); }
  };

  void Open(const std::string& path, const Identity& identity, bool keep_hashes);
  void ForgetIndexed();  // With m_mutex held
  bool ReadHeader();
  void ReadRecords();
  bool ReadAt(u64 offset, u8* out, size_t size);
  bool Write(const std::vector<u8>& data);
  bool Assemble(const State& state, const std::vector<u32>& ids);

  mutable std::mutex m_mutex;  // The index below
  std::vector<Block> m_blocks;
  std::vector<Chunk> m_chunks;
  std::map<int, State> m_states;
  std::vector<PodraceReplay::Marker> m_markers;
  std::vector<PodraceReplay::RoomSplit> m_rooms;
  std::optional<int> m_complete_to;
  // Which chunk has these bytes. For a writer only, on its thread once open.
  std::unordered_map<Hash, u32, HashOfHash> m_known;

  Identity m_identity;
  std::string m_path;
  size_t m_budget = 0;
  bool m_in_memory = false;
  bool m_writes = false;
  bool m_keep_hashes = false;
  std::atomic<u64> m_end{0};
  std::mutex m_data_mutex;  // The data itself. Taken after m_mutex when both are needed.
  File::IOFile m_reader;
  File::IOFile m_writer;
  std::map<u64, std::vector<u8>> m_memory;  // Offset -> what was appended there

  // A drag often revisits blocks from the previous room. Indexed by immutable block number
  // modulo the slot count. At most 128 * 272 KiB per store, allocated on demand.
  struct Decoded
  {
    u64 offset = 0;
    std::vector<u8> bytes;
  };
  std::array<Decoded, 128> m_decoded{};

  // The last state Load gave out, and which chunks it is made of.
  Rollback::MachineImage m_image;
  std::vector<u8> m_spare_state;
  std::vector<u32> m_image_ids;
  std::array<u32, 4> m_image_sizes{};
};

// The states a GameCube replay can jump to. Compression and file access for new states run on a
// worker thread, so storing one never stalls the game. Only states made on this PC are ever read
// back: the file sits in this user's cache folder, and one for another replay, build or setting is
// ignored.
class ReplayCache
{
public:
  static constexpr size_t kDefaultRamBudget = 512ull << 20;  // 512 MiB
  static constexpr size_t kDefaultDiskBudget = 2ull << 30;   // 2 GiB

  enum class Role
  {
    // Writes the file. If another process already does, or there is no `cache_dir`, keeps new
    // states in memory.
    Write,
    // Another process plays the replay ahead and writes the file (LinkReplay's Preparing). Its
    // states are used as they appear, and this process keeps its own in memory.
    Follow,
  };

  ReplayCache() = default;
  ~ReplayCache();
  ReplayCache(const ReplayCache&) = delete;
  ReplayCache& operator=(const ReplayCache&) = delete;

  void Init(const std::string& replay_path, const std::string& cache_dir, u64 compat_hash,
            Role role = Role::Write, size_t ram_budget = kDefaultRamBudget,
            size_t disk_budget = kDefaultDiskBudget);
  // For a run while it is recorded, whose file has only this metadata so far. Init finds these states
  // when that replay is first played.
  void InitRecording(const std::string& replay_path, const std::string& meta,
                     const std::string& cache_dir, u64 compat_hash,
                     size_t disk_budget = kDefaultDiskBudget);
  // Finishes queued work and joins the worker thread.
  void Close();
  // Whether new states go to the file.
  bool WritesFile() const { return m_writes_file; }

  // Queues `image` for storing. Dropped if the worker is too far behind.
  void StoreAsync(int frame, Rollback::MachineImage image);
  // An image whose buffers can be reused for the next capture.
  Rollback::MachineImage TakeSpare();
  void KeepSpare(Rollback::MachineImage image);
  void StoreMarker(const PodraceReplay::Marker& marker);
  void StoreRoom(const PodraceReplay::RoomSplit& room);
  void MarkComplete(int last_frame);

  // Takes in what the other process stored since. True if there is anything new.
  bool Poll();

  std::vector<PodraceReplay::Marker> Markers() const;
  std::vector<PodraceReplay::RoomSplit> Rooms() const;
  std::vector<int> Frames() const;
  // The parts before `end` that nobody has looked for markers and rooms in, each from a state.
  std::vector<std::pair<int, int>> Unseen(int end) const;
  bool Has(int frame) const;
  // The last state at or before `target`, or nullopt.
  std::optional<int> Nearest(int target) const;
  // The state at `frame`, waiting for it if it is still queued. Null if it is missing or damaged;
  // it is then forgotten. Valid until the next call.
  const Rollback::MachineImage* Load(int frame);
  // Forgets every state but the one at frame 0, after they turned out wrong. Another process's file
  // isn't read again, and the next viewing doesn't trust what is in it now either.
  void Distrust();

  size_t Count() const;
  int LastFrame() const;
  std::optional<int> CompleteTo() const;
  size_t FileBytes() const { return m_file.Bytes(); }
  // The parts of the replay whose frames are at most `reach` past a state, in order.
  std::vector<std::pair<int, int>> Covered(int reach) const;

  // Identity of a replay file (size, head and tail) for naming its cache.
  static u64 HashReplayFile(const std::string& path, u64* out_size = nullptr);

private:
  void WorkerLoop();
  void PruneCacheDirectory(const std::string& dir, const std::string& keep, size_t budget) const;
  void StartWorker();
  StateStore& Own() { return m_writes_file ? m_file : m_memory; }

  StateStore m_file;    // On disk: written here, or by another process
  StateStore m_memory;  // This process's own, when it doesn't write the file
  std::string m_file_path;
  bool m_writes_file = false;
  bool m_distrusted = false;

  mutable std::mutex m_mutex;
  std::condition_variable m_cv;
  std::condition_variable m_done_cv;
  std::deque<std::function<void()>> m_queue;
  std::map<int, int> m_queued_frames;  // Frame -> how many times it is queued
  Rollback::MachineImage m_spare;
  bool m_running = false;
  std::thread m_worker;
};
}  // namespace Rollback::LinkReplay
