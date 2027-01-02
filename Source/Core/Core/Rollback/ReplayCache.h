// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <deque>
#include <functional>
#include <future>
#include <map>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <string>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/IOFile.h"
#include "Core/Rollback/DiscRefs.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/Rollback.h"
#include "Core/Rollback/SeekCapture.h"

struct ZSTD_CCtx_s;
struct ZSTD_DCtx_s;

namespace Rollback::LinkReplay
{
// Game states of one replay, stored so that each different piece of memory is kept once: two states
// a few seconds apart share nearly everything. A piece that is on the disc is read from there, and
// the rest is packed in large blocks, so that what a state brings is packed along with what the
// states before it brought. A solo run takes some 4 to 6 MB a minute, a co-op one 2 and a console
// one 1. The data is a list of records that only grows, in a file or in memory:
//
//   Header (32 bytes): "PRSC" + u32 version + u64 compat + u64 replay hash + u64 replay size
//   Records:           u8 type + u32 length + payload
//     2 Marker:   u32 frame + u8 kind + u8 flags + u16 reserved + s32 value
//     3 Pieces:   u8 whether they begin a block + u32 count + u32 bytes of them in the block +
//                 u32 parts on the disc + u32 table size + u64 hash of the table + u64 hash of what
//                 follows it + zstd(table) + the next bytes of the block's zstd frame, flushed.
//                 Pieces are numbered in the order they are stored.
//       Table:    count * u16 size, count * u16 parts on the disc (0xffff: it is all zeros),
//                 parts * u32 disc offset from the end of the part before, parts * u16 place in the
//                 piece, parts * u16 size, and a u32 of the hash of each piece that has any.
//                 The block has what isn't on the disc, one piece after the other.
//     4 State:    u32 frame + u32 section sizes[5] + u8 flags (1: the list doesn't build on the one
//                 before it, 2: it leaves out memory, see UnusedMemory.h) + u64 GameHash, or 0 if
//                 nobody asked for it + u64 hash of the piece numbers and the sizes + u32 count +
//                 u32 list size + zstd(list)
//       List:     how many pieces are the same as in the list before, then the number of one that
//                 isn't, from the last such number. Both again until none differ.
//     5 Complete: u32 last frame. The states cover the whole replay.
//     7 Rooms:    a ROOMS chunk's payload (PodraceReplay.h), for a replay that has none itself.
//     6 Distrust: nothing. The states so far, but for the one at frame 0, turned out wrong.
//     8 Check:    u32 frame + u64 UsedRamHash there, when the whole memory matched the recording.
//     9 Rest:     u32 frame + u32 size + u64 hash + zstd(what the state at that frame leaves out:
//                 u32 count + count * (u32 offset + u32 size) + the bytes). Where preparing
//                 stopped, so that it can go on from there and check the whole memory.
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

  // Where pieces of memory can be read from instead of keeping them.
  struct Disc
  {
    std::shared_ptr<DiscRefs::Reader> reader;
    // Finds them. Only whoever writes a file has this. Null while the index isn't there.
    std::function<const DiscRefs::Index*()> index;
  };

  struct Piece
  {
    u32 id = 0;
    u32 size = 0;
    bool operator==(const Piece&) const = default;
  };
  // A block that is unpacked up to somewhere, by one thread.
  struct Unpacked
  {
    u32 block = ~u32{0};
    size_t pieces = 0;
    u32 done = 0;
    std::vector<u8> bytes;
    std::unique_ptr<ZSTD_DCtx_s, size_t (*)(ZSTD_DCtx_s*)> zstd{nullptr, FreeZstd};
  };
  static size_t FreeZstd(ZSTD_DCtx_s* zstd);
  static size_t FreeZstd(ZSTD_CCtx_s* zstd);
  // What a state leaves out of main memory.
  struct LeftOut
  {
    std::vector<MemoryRange> ranges;
    std::vector<u8> bytes;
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

    // Whose pieces those are: the numbers mean something else in another file.
    u64 index_number = 0;
    // The list that was read last, as the next one may build on it.
    u32 list = 0;
    std::vector<u32> list_ids;
    // One for each thread. They keep the last blocks, as a drag often goes back to the same ones.
    std::array<Unpacked, 4> unpacked;
  };

  StateStore();
  ~StateStore();
  StateStore(const StateStore&) = delete;
  StateStore& operator=(const StateStore&) = delete;

  // Keeps everything in memory, up to `budget` bytes.
  void OpenMemory(size_t budget);
  // Appends to `path`, keeping what is there if it is for this replay and starting over if not.
  // False if it can't be written, or another process is writing it. `tight`: take the time to make
  // it small, which nobody has to spare while they play.
  bool OpenWriter(const std::string& path, const Identity& identity, size_t budget, bool tight);
  // Before it is opened.
  void UseDisc(Disc disc) { m_disc = std::move(disc); }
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
  void AppendCheck(int frame, u64 hash);
  // Keeps what the last state leaves out.
  void AppendRest();
  void ForgetRest() { m_rest = {}; }
  // Makes every reader forget the states so far, now and later.
  bool AppendDistrust();
  // Whether states in it have ever turned out wrong.
  bool WasDistrusted() const;

  std::vector<int> Frames() const;
  bool Has(int frame) const;
  std::optional<int> Nearest(int target) const;
  // The same, but one that has all of its memory, here or with Rest.
  std::optional<int> NearestWhole(int target) const;
  bool LeavesOut(int frame) const;
  std::optional<LeftOut> Rest(int frame);
  std::optional<u64> Check(int frame) const;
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
  struct Hash
  {
    u64 low = 0;
    u64 high = 0;
    bool operator==(const Hash&) const = default;
  };
  // What one record adds to a block. `end`: how much is unpacked after it.
  struct Packed
  {
    u64 offset = 0;
    u32 size = 0;
    u32 end = 0;
    u64 hash = 0;
  };
  struct Block
  {
    std::vector<Packed> pieces;
    u32 raw = 0;
  };
  struct DiscPart
  {
    u32 disc = 0;
    u16 at = 0;  // In the piece
    u16 size = 0;
  };
  struct Chunk
  {
    u32 block = 0;
    u32 offset = 0;
    // In m_disc_parts. After the last one comes one whose `disc` is a hash of the piece.
    u32 first_part = 0;
    u16 size = 0;
    u16 parts = 0;
    bool zeros = false;
  };
  struct List
  {
    u64 offset = 0;
    u32 size = 0;
    u32 count = 0;
    bool full = false;
  };
  struct State
  {
    std::array<u32, SEEK_SECTIONS> sizes{};
    u64 hash = 0;
    u64 game = 0;
    u32 count = 0;
    u32 list = 0;
    bool leaves_out = false;
  };
  struct HashOfHash
  {
    size_t operator()(const Hash& hash) const { return static_cast<size_t>(hash.low); }
  };

  void Open(const std::string& path, const Identity& identity);
  void ForgetIndexed();  // With m_mutex held
  void ClearIndex();     // The same
  bool ReadHeader();
  void ReadRecords();
  bool ReadAt(u64 offset, u8* out, size_t size);
  bool Write(const std::vector<u8>& data);
  bool IndexPieces(std::span<const u8> record, size_t length, u64 at);
  bool IndexState(std::span<const u8> record, u64 at);
  bool Pack(std::span<const u8> bytes, bool starts_block, std::vector<u8>* out);
  bool PutPieces(const std::vector<std::span<const u8>>& pieces, std::vector<u8>* data);
  bool KnowPieces();
  bool Unpack(u32 number, const Block& block, u32 end, Unpacked* to);
  static void PlacePiece(const Chunk& chunk, const std::vector<DiscPart>& parts, const u8* from,
                         u8* to);
  static bool IsPiece(const Chunk& chunk, const std::vector<DiscPart>& parts, const u8* bytes);
  bool ReadIds(const State& state, Loaded* loaded);
  bool Assemble(const State& state, Loaded* loaded);
  bool Fill(std::vector<std::pair<u32, u8*>> missing, Loaded* loaded);
  static u64 HashState(const std::vector<u32>& ids, const std::array<u32, SEEK_SECTIONS>& sizes);

  mutable std::mutex m_mutex;  // The index below
  std::vector<Block> m_blocks;
  std::vector<Chunk> m_chunks;
  std::vector<DiscPart> m_disc_parts;
  bool m_was_distrusted = false;
  std::vector<List> m_lists;
  std::map<int, State> m_states;
  std::unordered_map<int, u64> m_checks;
  std::unordered_map<int, std::pair<u64, u32>> m_rests;  // Where they are, and how long
  std::vector<PodraceReplay::Marker> m_markers;
  std::vector<PodraceReplay::RoomSplit> m_rooms;
  std::optional<int> m_complete_to;
  // Which chunk has these bytes. For a writer only, on its thread once open.
  std::unordered_map<Hash, u32, HashOfHash> m_known;
  // Writer thread: which chunk each page of memory was in the last state, by section. Empty if the
  // next state must be whole.
  std::array<std::vector<u32>, SEEK_SECTIONS> m_last_pages;
  std::array<u32, SEEK_SECTIONS> m_last_sizes{};
  // Writer thread: the last list, and how many build on a whole one.
  std::vector<u32> m_last_ids;
  size_t m_lists_since_full = 0;
  // Writer thread: the block being filled.
  std::unique_ptr<ZSTD_CCtx_s, size_t (*)(ZSTD_CCtx_s*)> m_packer{nullptr, FreeZstd};
  size_t m_block_raw = 0;
  bool m_block_full = true;
  LeftOut m_rest;
  int m_rest_frame = 0;

  Disc m_disc;
  bool m_tight = false;
  // Another one each time the index starts over.
  u64 m_index_number = 0;
  Identity m_identity;
  std::string m_path;
  std::atomic<size_t> m_budget{0};
  bool m_in_memory = false;
  bool m_writes = false;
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
  static constexpr size_t kDefaultDiskBudget = 512ull << 20;  // 512 MiB
  // For the states of a run while it is recorded. They take more room, until it is prepared.
  static constexpr size_t kRecordingBudget = 512ull << 20;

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
  // That the run was right at `frame`, with the UsedRamHash there.
  void StoreCheck(int frame, u64 hash);
  // Nobody will go on from the last state that was stored here. Otherwise Close keeps what that
  // leaves out, unless all was prepared.
  void KeepNoRest();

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
  // The same without those that were stored while the run was recorded, which go once it is
  // prepared.
  std::optional<int> NearestPrepared(int target) const;
  // Or only one that leaves nothing out, or has the Rest of it.
  std::optional<int> NearestWhole(int target) const;
  bool LeavesOut(int frame) const;
  std::optional<StateStore::LeftOut> Rest(int frame);
  // What StoreCheck was told, here or by another process.
  std::optional<u64> Check(int frame) const;
  // The state at `frame`, waiting for it if it is still queued. Null if it is missing or damaged;
  // it is then forgotten. Valid until the next call.
  const Rollback::MachineImage* Load(int frame);
  // Forgets every state but the one at frame 0, after they turned out wrong. Another process's file
  // isn't read again, and the next viewing doesn't trust what is in it now either.
  void Distrust();
  // Whether that ever happened for this replay. Then states should leave nothing out, in case that
  // was why.
  bool WasDistrusted() const;

  size_t Count() const;
  std::optional<int> CompleteTo() const;
  // States that were stored while the run was recorded, with their GameHash.
  std::vector<std::pair<int, u64>> Starts() const { return m_files[kStart].Starts(); }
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

  // Nothing to find pieces with for a file that is only read.
  StateStore::Disc OpenDisc(bool finds);
  void DeleteStarts() const;

  // On disk, each written here or by another process: the main one, the helpers', and what was
  // stored while the run was recorded.
  static constexpr size_t kStart = 1 + kMaxHelpers;
  std::array<StateStore, 2 + kMaxHelpers> m_files;
  std::array<std::string, 2 + kMaxHelpers> m_paths;
  // A state in it couldn't be read.
  std::array<bool, 2 + kMaxHelpers> m_damaged{};
  std::shared_future<std::shared_ptr<const DiscRefs::Index>> m_disc_index;
  StateStore m_memory;  // This process's own, when it doesn't write a file
  StateStore* m_own = &m_memory;
  std::array<const StateStore*, 3 + kMaxHelpers> All() const;
  bool m_writes_file = false;
  bool m_recording = false;
  bool m_keep_rest = false;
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
