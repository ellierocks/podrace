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
#include "Core/Rollback/DiscRefs.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/Rollback.h"
#include "Core/Rollback/SeekCapture.h"
#include "Core/Rollback/SharedFile.h"

struct ZSTD_CCtx_s;
struct ZSTD_DCtx_s;

namespace Rollback::LinkReplay
{
// Game states of one replay, stored so that each different piece of memory is kept once: two states
// a few seconds apart share nearly everything. A piece that is on the disc is read from there, and
// the rest is packed in large blocks, so that what a state brings is packed along with what the
// states before it brought. A solo run takes some 5 to 8 MB a minute, a co-op one 2 and a console
// one 1. The data is a list of records that only grows, in memory:
//
//   Header (40 bytes): "PRSC" + u32 version + u64 compat + u64 replay hash + u64 replay size + u64
//                      random number, so that a reader sees when the file was started over
//   Records:           u8 type + u32 length + payload
//     2 Marker:   u32 frame + u8 kind + u8 flags + u16 reserved + s32 value
//     3 Pieces:   u8 whether they begin a block + u32 count + u32 bytes of them in the block +
//                 u32 parts on the disc + u32 table size + u64 hash of the table + u64 hash of what
//                 follows it + zstd(table) + the next bytes of the block's zstd frame, flushed.
//                 Pieces are numbered in the order they are stored.
//       Table:    count * u16 size, count * u16 parts on the disc (0xffff: it is all zeros),
//                 parts * u32 disc offset from the end of the part before, parts * u16 place in the
//                 piece, parts * u16 size, count * u64 hash of the piece.
//                 The block has what isn't on the disc, one piece after the other.
//     4 State:    u32 frame + u32 section sizes[5] + u8 flags (1: the list doesn't build on the one
//                 before it, 2: it leaves out memory, see UnusedMemory.h) + u64 GameHash, or 0 if
//                 nobody asked for it + u64 hash of the piece numbers and the sizes + u32 cost +
//                 u16 how many host-only parts + u32 count + u32 offset and u32 size of each such
//                 part + u32 list size + zstd(list)
//       List:     how many pieces are the same as in the list before, then the number of one that
//                 isn't, from the last such number. Both again until none differ.
//     5 Complete: u32 last frame. The states cover the whole replay.
//     7 Rooms:    a ROOMS chunk's payload (PodraceReplay.h), for a replay that has none itself.
//     6 Distrust: nothing. The states so far, but for the one at frame 0, turned out wrong.
//     8 Check:    u32 frame + u64 UsedRamHash there, when the whole memory matched the recording.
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
  // `wrong`: a number that isn't 0 while the states at the writer's path are known to be wrong.
  // Whoever writes there next drops them, and until then nobody reads them.
  void UseFlag(std::atomic<u32>* wrong) { m_wrong = wrong; }
  // Reads `path` as another process writes it. It doesn't have to exist yet: see Poll.
  void OpenReader(const std::string& path, const Identity& identity);
  void Close();

  // Reader: takes in what was appended since. True if there is anything new.
  bool Poll();

  // Writer thread only. A change is one since the state that was appended before it, so all must
  // arrive in order; after one that couldn't be stored, it waits for a whole state. `game`: its
  // GameHash, if that is to be noted too.
  bool Append(int frame, const SeekChange& change, u64 game = 0);
  void AppendMarker(const PodraceReplay::Marker& marker);
  void AppendRoom(const PodraceReplay::RoomSplit& room);
  void AppendComplete(int last_frame);
  void AppendCheck(int frame, u64 hash);
  // Makes every reader forget the states so far, now and later.
  bool AppendDistrust();
  // Whether states in it have ever turned out wrong.
  bool WasDistrusted() const;

  std::vector<int> Frames() const;
  bool Has(int frame) const;
  std::optional<int> Nearest(int target) const;
  // The same, but one that leaves nothing out.
  std::optional<int> NearestWhole(int target) const;
  bool LeavesOut(int frame) const;
  std::optional<u64> Check(int frame) const;
  std::map<int, u64> Checks() const;
  // For one that is damaged.
  void Forget(int frame);
  // Every state but the one at frame 0.
  void ForgetAll();
  std::vector<PodraceReplay::Marker> Markers() const;
  std::vector<PodraceReplay::RoomSplit> Rooms() const;
  std::optional<int> CompleteTo() const;
  // SeekChange::cost
  u32 Cost(int frame) const;
  // The states that have a GameHash, with it.
  std::vector<std::pair<int, u64>> Starts() const;
  size_t Bytes() const { return m_end.load(std::memory_order_relaxed); }
  size_t Budget() const { return m_budget.load(std::memory_order_relaxed); }
  void SetBudget(size_t budget) { m_budget.store(budget, std::memory_order_relaxed); }

  // The state at `frame`, or null if it is missing or damaged. It is `loaded`'s image, so it stays
  // valid only until the next one.
  const Rollback::MachineImage* Load(int frame, Loaded* loaded);

private:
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
    u64 hash = 0;
    u32 block = 0;
    u32 offset = 0;
    u32 first_part = 0;  // In m_disc_parts
    u16 size = 0;
    u16 parts = 0;
    bool zeros = false;
  };
  struct List
  {
    std::vector<u8> data;
    u32 count = 0;
    bool full = false;
  };
  struct State
  {
    std::array<u32, SEEK_SECTIONS> sizes{};
    u64 hash = 0;
    u64 game = 0;
    u32 cost = 0;
    u32 count = 0;
    u32 list = 0;
    bool leaves_out = false;
    std::vector<MachineImage::HostOnly> host_only;
  };
  void Open(const std::string& path, const Identity& identity);
  void ForgetIndexed();  // With m_mutex held
  void ClearIndex();     // The same
  bool ReadHeader();
  bool IsSameFile();
  bool IsDistrusted() const { return m_wrong && m_wrong->load() != 0; }
  void ReadRecords();
  bool ReadAt(u64 offset, u8* out, size_t size);
  bool Write(const std::vector<u8>& data);
  bool IndexPieces(std::span<const u8> record, size_t length, u64 at);
  bool IndexState(std::span<const u8> record);
  bool Pack(std::span<const u8> bytes, bool starts_block, std::vector<u8>* out);
  bool PutPieces(const std::vector<std::span<const u8>>& pieces, const std::vector<u64>& hashes,
                 std::vector<u8>* data);
  bool IsUndamaged();
  static std::pair<u64, size_t> PackedPlace(const Block& block, u32 end, size_t from);
  static bool Unpack(u32 number, const Block& block, u32 end, std::span<const u8> packed, u64 place,
                     Unpacked* to);
  static void PlacePiece(const Chunk& chunk, const std::vector<DiscPart>& parts, const u8* from,
                         u8* to);
  static bool IsPiece(const Chunk& chunk, const u8* bytes);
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
  std::map<int, u64> m_checks;
  std::vector<PodraceReplay::Marker> m_markers;
  std::vector<PodraceReplay::RoomSplit> m_rooms;
  std::optional<int> m_complete_to;
  // Which chunk has these bytes. For a writer only, on its thread once open.
  std::unordered_map<u64, u32> m_known;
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

  Disc m_disc;
  bool m_tight = false;
  // Another one each time the index starts over.
  u64 m_index_number = 0;
  // Another one each time the file does.
  u64 m_file_number = 0;
  std::atomic<u32>* m_wrong = nullptr;
  Identity m_identity;
  std::string m_path;
  std::atomic<size_t> m_budget{0};
  bool m_in_memory = false;
  bool m_writes = false;
  std::atomic<u64> m_end{0};
  std::mutex m_data_mutex;  // The data itself. Taken after m_mutex when both are needed.
  SharedFile m_reader;
  SharedFile m_writer;
  std::map<u64, std::vector<u8>> m_memory;  // Offset -> what was appended there
};

// Where the processes of one replay share its states: the launcher makes these (SharedFile.h).
struct ReplayPlaces
{
  static constexpr int kMaxHelpers = 3;
  // The main process's, the helpers', and the states to start from.
  static constexpr size_t kStart = 1 + kMaxHelpers;
  std::array<std::string, 2 + kMaxHelpers> stores;
  std::string numbers;

  // ORCA_LINK_REPLAY_STATES: the stores and then the numbers, with a | between. Nullopt if it has
  // something else.
  static std::optional<ReplayPlaces> Parse(const std::string& list);
};

// The states a GameCube replay can jump to, all in memory. Compression runs on a worker thread, so
// storing one never stalls the game. They are only ever those of this viewing, of the run that was
// just recorded here, or of the recording itself once the launcher has found that this PC put them
// there (RecordedStates.h).
class ReplayCache
{
public:
  // For this process alone.
  static constexpr size_t kOwnBudget = 128ull << 20;
  // For all the others together, and less where little memory is free.
  static constexpr size_t kSharedBudget = 512ull << 20;
  // For the states of a run while it is recorded.
  static constexpr size_t kRecordingBudget = 256ull << 20;

  enum class Role
  {
    // Stores what others follow. If another process already does, keeps new states to itself.
    Write,
    // Another process plays the replay ahead (LinkReplay's Preparing). Its states are used as they
    // appear, and this process keeps its own to itself.
    Follow,
    // Plays a part of the replay for the one that writes (LinkReplay's Preparing), into a store of
    // its own. Everybody else reads that too.
    Help,
  };
  static constexpr int kMaxHelpers = ReplayPlaces::kMaxHelpers;

  ReplayCache() = default;
  ~ReplayCache();
  ReplayCache(const ReplayCache&) = delete;
  ReplayCache& operator=(const ReplayCache&) = delete;

  // Without `places`, all stays with this process.
  void Init(const std::string& replay_path, const std::optional<ReplayPlaces>& places,
            u64 compat_hash, Role role = Role::Write, size_t shared_budget = kSharedBudget,
            int helper = 0);
  // For a run while it is recorded, whose file has only this metadata so far. They go to `place`,
  // which is where Init finds the states to start from when that replay is first played.
  void InitRecording(const std::string& meta, const std::string& place, u64 compat_hash);
  // Finishes queued work and joins the worker thread.
  void Close();
  // Whether others see new states.
  bool Shares() const { return m_shares; }
  // Whoever watches says when the first picture is there.
  void SetWatching();
  bool Watching() const;
  // Nobody else waits for the states to start from after this.
  void GiveUpStart();
  // Opens the store of the states to start from, for this process to fill. Null if another did.
  StateStore* OpenStart();
  // Leaves room for what helpers have stored, or may if there is more to come.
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
  // Waits until all that was queued is stored.
  void Flush();
  // That the run was right at `frame`, with the UsedRamHash there.
  void StoreCheck(int frame, u64 hash);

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
  // The same without the states to start from.
  std::optional<int> NearestPrepared(int target) const;
  // Or only one that leaves nothing out. Load gives that one if others have the same frame.
  std::optional<int> NearestWhole(int target) const;
  bool LeavesOut(int frame) const;
  // What StoreCheck was told, here or by another process.
  std::optional<u64> Check(int frame) const;
  // All of those.
  std::map<int, u64> Checks() const;
  // The state at `frame`, waiting for it if it is still queued. Null if it is missing or damaged;
  // it is then forgotten. Valid until the next call.
  const Rollback::MachineImage* Load(int frame);
  // Forgets every state but the one at frame 0, after they turned out wrong. Another process's
  // aren't read again either, until it starts over.
  void Distrust();
  // Whether that ever happened for this replay. Then states should leave nothing out, in case that
  // was why.
  bool WasDistrusted() const;

  size_t Count() const;
  std::optional<int> CompleteTo() const;
  // The states to start from, with their GameHash.
  std::vector<std::pair<int, u64>> Starts() const { return m_stores[kStart].Starts(); }
  // Whether they can't be used, which whoever should fill them in also says by this.
  bool NoStarts() const;
  // If those came from the recording, they were stored when all of it was checked up to here.
  std::optional<int> CheckedTo() const { return m_stores[kStart].CompleteTo(); }
  // SeekChange::cost of the state at `frame`.
  u32 Cost(int frame) const;
  size_t OwnBytes() const { return m_own->Bytes(); }
  size_t OwnBudget() const { return m_own->Budget(); }

  // For sharing the work of preparing a replay. True for the first process that asks for `frame`.
  bool Claim(int frame);
  // Without `more_to_come`, nothing can be claimed any more.
  void ForgetClaims(bool more_to_come);
  // Whether a helper is at work.
  bool HasHelper() const;
  // The parts of the replay whose frames are at most `reach` past a state, in order.
  std::vector<std::pair<int, int>> Covered(int reach) const;

private:
  void WorkerLoop();
  void StartWorker();
  void Queue(int frame, SeekChange change);  // With m_mutex held

  StateStore::Disc OpenDisc();
  // In m_numbers: for each store, whether it is known to be wrong, then whether anything can be
  // claimed, whether someone is watching, then what was claimed.
  static constexpr size_t kClaimsOpen = 2 + kMaxHelpers;
  static constexpr size_t kWatching = kClaimsOpen + 1;
  static constexpr size_t kClaims = kWatching + 1;

  static constexpr size_t kStart = ReplayPlaces::kStart;
  SharedNumbers m_numbers;
  std::array<StateStore, 2 + kMaxHelpers> m_stores;
  std::optional<ReplayPlaces> m_places;
  StateStore::Identity m_identity;
  std::shared_future<std::shared_ptr<const DiscRefs::Index>> m_disc_index;
  StateStore m_memory;  // This process's own, when it doesn't share them
  StateStore* m_own = &m_memory;
  std::array<const StateStore*, 3 + kMaxHelpers> All() const;
  bool m_shares = false;
  bool m_recording = false;
  size_t m_shared_budget = 0;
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
