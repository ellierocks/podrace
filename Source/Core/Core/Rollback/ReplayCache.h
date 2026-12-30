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
#include "Core/Rollback/SeekCapture.h"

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
//     4 State:    u32 frame + u32 section sizes[5] + u64 hash of the sizes and of every chunk's
//     hash +
//                 u64 GameHash, or 0 if nobody asked for it + u32 count +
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

  struct Hash
  {
    u64 low = 0;
    u64 high = 0;
    bool operator==(const Hash&) const = default;
  };
  struct Piece
  {
    Hash hash;
    u64 size = 0;
    bool operator==(const Piece&) const = default;
  };
  // The state that was put together last. The next one, from whichever file, is made by changing
  // it.
  struct Loaded
  {
    MachineImage image;
    std::vector<u8> spare_state;
    std::vector<Piece> pieces;
    size_t state_pieces = 0;
    std::array<u32, SEEK_SECTIONS> sizes{};

    // A drag often revisits blocks from the previous room. Indexed by immutable block number
    // modulo the slot count. At most 128 * 272 KiB, allocated on demand.
    struct Decoded
    {
      const StateStore* store = nullptr;
      u64 offset = 0;
      std::vector<u8> bytes;
    };
    std::array<Decoded, 128> decoded{};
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
  static bool IsBeingWritten(const std::string& path);
  // This file exists while the states in the one at `path` are known to be wrong. Whoever writes
  // that next drops them; until then nobody reads it. A file of its own, as only one process may
  // write `path`.
  static std::string DistrustPath(const std::string& path);
  // Reads `path` as another process writes it. It doesn't have to exist yet: see Poll.
  void OpenReader(const std::string& path, const Identity& identity);
  void Close();
  // Turns the closed file at `from` into one at `to` for another identity, without its states
  // changing. False, with both as they were, if `from` isn't there or isn't for `identity`.
  static bool Adopt(const std::string& from, const Identity& identity, const std::string& to,
                    const Identity& new_identity);

  // Reader: takes in what was appended since. True if there is anything new.
  bool Poll();

  // Writer thread only. A change is one since the state that was appended before it, so all must
  // arrive in order; after one that couldn't be stored, it waits for a whole state. `start`: note
  // the GameHash too.
  bool Append(int frame, const SeekChange& change, bool start = false);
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
  // The states that have a GameHash, with it.
  std::vector<std::pair<int, u64>> Starts() const;
  size_t Bytes() const { return m_end.load(std::memory_order_relaxed); }
  size_t Budget() const { return m_budget.load(std::memory_order_relaxed); }
  void SetBudget(size_t budget) { m_budget.store(budget, std::memory_order_relaxed); }

  // The state at `frame`, or null if it is missing or damaged. It is `loaded`'s image, so it stays
  // valid only until the next one.
  const Rollback::MachineImage* Load(int frame, Loaded* loaded);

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
    std::array<u32, SEEK_SECTIONS> sizes{};
    u64 hash = 0;
    u64 game = 0;
    u32 count = 0;
    u64 offset = 0;
    u32 compressed = 0;
  };
  struct HashOfHash
  {
    size_t operator()(const Hash& hash) const { return static_cast<size_t>(hash.low); }
  };

  void Open(const std::string& path, const Identity& identity, bool keep_hashes);
  void ForgetIndexed();  // With m_mutex held
  void ClearIndex();     // The same
  bool ReadHeader();
  void ReadRecords();
  bool ReadAt(u64 offset, u8* out, size_t size);
  bool Write(const std::vector<u8>& data);
  bool Assemble(const State& state, const std::vector<u32>& ids, Loaded* loaded);
  static u64 HashPieces(const std::vector<Piece>& pieces,
                        const std::array<u32, SEEK_SECTIONS>& sizes);

  mutable std::mutex m_mutex;  // The index below
  std::vector<Block> m_blocks;
  std::vector<Chunk> m_chunks;
  std::vector<Hash> m_hashes;  // Of each chunk
  std::map<int, State> m_states;
  std::vector<PodraceReplay::Marker> m_markers;
  std::vector<PodraceReplay::RoomSplit> m_rooms;
  std::optional<int> m_complete_to;
  // Which chunk has these bytes. For a writer only, on its thread once open.
  std::unordered_map<Hash, u32, HashOfHash> m_known;
  // Writer thread: which chunk each page of memory was in the last state, by section. Empty if the
  // next state must be whole.
  std::array<std::vector<u32>, SEEK_SECTIONS> m_last_pages;
  std::array<u32, SEEK_SECTIONS> m_last_sizes{};

  Identity m_identity;
  std::string m_path;
  std::atomic<size_t> m_budget{0};
  bool m_in_memory = false;
  bool m_writes = false;
  bool m_keep_hashes = false;
  std::atomic<u64> m_end{0};
  std::mutex m_data_mutex;  // The data itself. Taken after m_mutex when both are needed.
  File::IOFile m_reader;
  File::IOFile m_writer;
  std::map<u64, std::vector<u8>> m_memory;  // Offset -> what was appended there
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
    // Plays a part of the replay for the one that writes (LinkReplay's Preparing), into a file of
    // its own. Everybody else reads that too.
    Help,
  };
  static constexpr int kMaxHelpers = 3;

  ReplayCache() = default;
  ~ReplayCache();
  ReplayCache(const ReplayCache&) = delete;
  ReplayCache& operator=(const ReplayCache&) = delete;

  void Init(const std::string& replay_path, const std::string& cache_dir, u64 compat_hash,
            Role role = Role::Write, size_t ram_budget = kDefaultRamBudget,
            size_t disk_budget = kDefaultDiskBudget, int helper = 0);
  // For a run while it is recorded, whose file has only this metadata so far. Init finds these states
  // when that replay is first played.
  void InitRecording(const std::string& replay_path, const std::string& meta,
                     const std::string& cache_dir, u64 compat_hash,
                     size_t disk_budget = kDefaultDiskBudget);
  // Finishes queued work and joins the worker thread.
  void Close();
  // Whether new states go to the file.
  bool WritesFile() const { return m_writes_file; }
  // Leaves room on the disk for what helpers have stored, or may if there is more to come.
  void MakeRoomForHelpers(bool more_to_come);

  // Queues `image` for storing. Dropped if the worker is too far behind.
  void StoreAsync(int frame, Rollback::MachineImage image);
  // The same for a SeekTracker's, one after the other. Waits for the worker, as each is what
  // changed since the one before.
  void Store(int frame, SeekChange change);
  // Buffers that can be reused for the next capture.
  SeekChange TakeSpare();
  void KeepSpare(SeekChange change);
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
  std::optional<int> CompleteTo() const;
  // States that were stored while the run was recorded, with their GameHash.
  std::vector<std::pair<int, u64>> Starts() const { return m_files[0].Starts(); }
  size_t FileBytes() const { return m_own->Bytes(); }
  size_t FileBudget() const { return m_own->Budget(); }

  // For sharing the work of preparing a replay. True for the first process that asks for `frame`.
  bool Claim(int frame) const;
  // Without `more_to_come`, nothing can be claimed any more.
  void ForgetClaims(bool more_to_come) const;
  // Whether a helper is at work.
  bool HasHelper() const;
  // The parts of the replay whose frames are at most `reach` past a state, in order.
  std::vector<std::pair<int, int>> Covered(int reach) const;

  // Identity of a replay file (size, head and tail) for naming its cache.
  static u64 HashReplayFile(const std::string& path, u64* out_size = nullptr);

private:
  void WorkerLoop();
  void PruneCacheDirectory(const std::string& dir, const std::string& keep, size_t budget) const;
  void StartWorker();
  void Queue(int frame, SeekChange change);  // With m_mutex held

  // On disk, each written here or by another process: the main one, and then the helpers'.
  std::array<StateStore, 1 + kMaxHelpers> m_files;
  std::array<std::string, 1 + kMaxHelpers> m_paths;
  StateStore m_memory;  // This process's own, when it doesn't write a file
  StateStore* m_own = &m_memory;
  std::array<const StateStore*, 2 + kMaxHelpers> All() const;
  bool m_writes_file = false;
  bool m_recording = false;
  size_t m_disk_budget = 0;
  bool m_distrusted = false;

  mutable std::mutex m_mutex;
  std::condition_variable m_cv;
  std::condition_variable m_done_cv;
  std::deque<std::function<void()>> m_queue;
  std::map<int, int> m_queued_frames;  // Frame -> how many times it is queued
  SeekChange m_spare;
  StateStore::Loaded m_loaded;
  bool m_running = false;
  std::thread m_worker;
};
}  // namespace Rollback::LinkReplay
