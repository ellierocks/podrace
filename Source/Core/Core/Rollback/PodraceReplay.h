// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <condition_variable>
#include <cstddef>
#include <deque>
#include <functional>
#include <future>
#include <map>
#include <memory>
#include <mutex>
#include <optional>
#include <set>
#include <span>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/IOFile.h"
#include "Core/Orca/Session/Session.h"
#include "Core/Rollback/ConsoleReplay.h"
#include "Core/Rollback/DiscRefs.h"
#include "Core/Rollback/Loopback.h"
#include "Core/Rollback/Rollback.h"

namespace Core
{
class System;
}

// Single-file binary replay format (.podrace v2, or v3 for files with a DISC_STATE chunk, which
// older readers can't play):
//   Header (8 bytes): "PODR" + u16 version (2 or 3) + u16 flags (0)
//   Chunk stream:     u8 tag + u32 len (little-endian) + payload[len]
//     0x01 META:   UTF-8 JSON metadata written by the launcher before the run starts
//     0x02 CODES:  optional UTF-8 Gecko codes INI written by the launcher
//     0x03 FRAMES: u32 first_frame + u16 frame_count + u8 ports + u8 checksum_count +
//                  zstd-compressed (XOR-delta transposed pads + (u16 offset, u64 checksum)[])
//     0x04 FOOTER: u32 total_frames + "ENDR" (written on clean close; optional on crash)
//     0x05 STATE:  optional starting MachineImage for runs split mid-session (u32 state_size +
//                  u32 mem1_size + u32 mem2_size + u32 l1_size + zstd-compressed image)
//     0x06 DISC_STATE: a STATE whose disc copies are stored as references (DiscRefs.h):
//                  u32 state_size + u32 mem1_size + u32 mem2_size + u32 l1_size +
//                  u64 XXH3 of the whole image + u32 ref_count + u16 disc_id_len + disc_id +
//                  zstd(ref_count * (u64 image_offset, u64 disc_offset, u32 length) + the image
//                  with those ranges zeroed). Playing it reads the ranges back from the disc.
//     0x07 PROGRESS: u8 flags (1: the file starts at a New Game) + s32 furthest LSW1 level index
//                  reached (-1: none yet). Appended whenever it changes; the last one counts.
//     0x08 MARKERS:  one or more 12-byte timeline markers (u32 frame + u8 kind + u8 flags +
//                  u16 reserved + s32 value) for level changes, loads, pauses and desyncs, and for
//                  what the launcher checks a run with: the save table's chapters and Free Play.
//                  Optional; older readers skip it.
//     0x09 ROOMS:    one or more variable-length room-split records (u32 start_frame +
//                  u32 end_frame + s32 level + u8 kind + u8 flags + u8 name_len + u8 reserved +
//                  char name[name_len]) for per-room times, New Game start, Continue and Run End.
//                  Optional; older readers skip it.
//
// Compression and file I/O run on a single worker thread so recording and run splits never stall
// emulation. Each FRAMES chunk is self-contained and flushed once per second so even an abrupt
// crash or kill leaves a playable single-file replay up to the last flushed chunk.
namespace Rollback::PodraceReplay
{
constexpr char kMagic[4] = {'P', 'O', 'D', 'R'};
constexpr u16 kVersion = 2;
constexpr u16 kDiscStateVersion = 3;

constexpr u8 kTagMeta = 0x01;
constexpr u8 kTagCodes = 0x02;
constexpr u8 kTagFrames = 0x03;
constexpr u8 kTagFooter = 0x04;
constexpr u8 kTagState = 0x05;
constexpr u8 kTagDiscState = 0x06;
constexpr u8 kTagProgress = 0x07;
constexpr u8 kTagMarkers = 0x08;
constexpr u8 kTagRooms = 0x09;
constexpr u8 kTagStates = 0x0a;  // RecordedStates.h
constexpr u8 kTagConsole = 0x43;      // One PAD1 sector following its FRAMES chunk.
constexpr u8 kTagConsoleSave = 0x44;  // Optional starting Slot A card_mbits + GL5E GCI records.

constexpr u8 kMarkerLevel = 1;
// `flags` is 1 when a load starts. It is 0 when the level comes into the picture, `value` being
// that level, which is when Free Play runs are timed from.
constexpr u8 kMarkerLoad = 2;
constexpr u8 kMarkerPause = 3;
constexpr u8 kMarkerDesync = 4;
// What the game's own save table has for a chapter, whenever that changes. `flags` is the chapter's
// place in the table, and `value` is as in Lsw1Progress::chapters.
constexpr u8 kMarkerChapter = 5;
// `value` is 1 when a level starts in Free Play, and 0 when one no longer does.
constexpr u8 kMarkerFreePlay = 6;
// Only in a ReplayCache: everything from `frame` to `value` was played to find markers and rooms.
constexpr u8 kMarkerSeen = 7;
// The console's clock: `frame` began `value` milliseconds after the recording's first frame, and
// the frames from there on take `flags` screen refreshes each until the next of these. A frame is
// one step of the game, which takes none for its movies and parts of a reset, and a few refreshes
// more or fewer around a load.
constexpr u8 kMarkerClock = 8;
// Only in a cache of states (ReplayCache.h): a part of the run, from `frame` to `value`, was played
// on its own. flags: 1 if it led to exactly the state that the next part began from, 0 if not.
constexpr u8 kMarkerStretch = 9;
// Only in a cache of states: the game keeps a picture here for a wipe within a level, where no load
// begins (KeptPictureMarker).
constexpr u8 kMarkerKeptPicture = 10;
// Its `flags` where the game stops showing any such picture, also one from a pause or a load.
constexpr u8 kKeptPictureGone = 1;
// Only in a cache of states: with `flags` 1 the game draws nothing from here on, so that the picture
// from before stays on screen, as in most of a load. With 0 it draws again.
constexpr u8 kMarkerFrozen = 11;

constexpr u8 kRoomSplit = 1;
constexpr u8 kRoomChapterEnd = 2;
constexpr u8 kRoomNewGame = 3;
constexpr u8 kRoomRunEnd = 4;
constexpr u8 kRoomContinue = 5;

constexpr u8 kRoomFlagAnyPercent = 1;
constexpr u8 kRoomFlagMaulEnd = 2;

struct Marker
{
  u32 frame = 0;
  u8 kind = 0;
  u8 flags = 0;
  s32 value = 0;
};

// Whether `frame` is from between a desync and the repair that came of it. `repairs` has the frames
// that the repairs' markers are at. Until then the guest's file has the checksums of its own game,
// which the repair threw away (LSW1.md, "Recovering a GameCube co-op run").
bool IsRepairedAfter(std::span<const u32> repairs, u32 frame);

// When a pause or a load begins, the game keeps a picture of the frame before. It shows that behind
// its menu, or as the old room while it wipes to the next one (Lsw1Progress::shows_kept_picture).
// Some wipes stay in the level, as when play goes on from a checkpoint (kMarkerKeptPicture).
// Only the graphics card has it. This is the frame of the marker that the picture at `frame` came
// with.
std::optional<u32> KeptPictureMarker(std::span<const Marker> markers, u32 frame);
// Since when the game draws nothing at `frame` (kMarkerFrozen). `markers` are in order.
std::optional<u32> FrozenSince(std::span<const Marker> markers, u32 frame);

struct RoomSplit
{
  u32 start_frame = 0;
  u32 end_frame = 0;
  s32 level = -1;
  u8 kind = kRoomSplit;
  u8 flags = 0;
  std::string name;
};

// Flush a self-contained compressed block once per second (60 frames).
constexpr int kBlockFrames = 60;

// Recordings shorter than one second with no play are dropped on clean close / split.
constexpr int kMinKeepFrames = 60;

struct Loaded
{
  ConsoleReplay console;
  std::vector<Loopback::RecordedFrame> frames;
  std::optional<Rollback::MachineImage> initial_state;
  std::vector<Marker> markers;
  std::vector<RoomSplit> rooms;
  // Why a starting state couldn't be loaded (e.g. it needs the disc), for the player.
  std::string error;
};

constexpr size_t kLsw1SaveChapters = 22;
constexpr u16 kChapterUnlocked = 1;
constexpr u16 kChapterComplete = 2;
// 4: True Jedi.
constexpr u16 kChapterMinikit = 8;

// LSW1's current level-table index, pending (loading) level, pause flag and room-split signals
// matching ellierocks767/autosplitters (lsw1).
struct Lsw1Progress
{
  s32 level = -1;
  s32 pending = -1;
  bool paused = false;
  // KeptPictureMarker says which.
  bool shows_kept_picture = false;
  // What the game does with the memory card (NGCCARD_STATE_*).
  u32 card = 0;
  u32 free_play = 0;
  bool status_skip = false;
  u32 scene_playing = 0;
  u32 scene = 0;
  bool scene_music = false;
  std::string door;
  // The save table: six chapters and an ending for Episodes I and III, five and one for Episode II,
  // then A New Hope and the Diner. Each has kChapter* bits, and its minikit canisters from bit 8.
  std::array<u16, kLsw1SaveChapters> chapters{};
  // The console's clock. States hold it, so a replay has the times that the run had.
  u64 clock_us = 0;
};
std::optional<Lsw1Progress> ReadLsw1Progress(Core::System& system);
// Level indices from here up are the Diner and the title screen, not story progress.
constexpr s32 kLsw1Title = 124;
constexpr u32 kLsw1CardLoad = 12;
constexpr s32 kLsw1FirstHubLevel = 123;
// Human-readable name for an LSW1 level index (story chapter, hub, title, ending, credits).
const char* Lsw1LevelName(s32 level);

// Notes what changes in the save table and Free Play, from a table with nothing in it, and when
// each load ends.
class Lsw1ProgressMarkers
{
public:
  void Reset() { *this = {}; }
  void Update(u32 frame, const Lsw1Progress& cur, std::vector<Marker>* out);

private:
  std::array<u16, kLsw1SaveChapters> m_chapters{};
  bool m_free_play = false;
  bool m_loading = false;
};

// Notes kMarkerClock often enough that no frame is off by more than one refresh, and right on the
// frames that a run is timed by.
class FrameClock
{
public:
  void Reset() { *this = {}; }
  // `us`: the console's clock on the recording's first frame. Update does this if it hasn't been.
  void Start(u64 us);
  // The next frame doesn't follow the last one.
  void Jumped() { m_jumped = true; }
  // `exact`: a run is timed by this frame. Changes of the level always are.
  void Update(u32 frame, const Lsw1Progress& cur, bool exact, std::vector<Marker>* out);
  // Notes the last frame.
  void Finish(std::vector<Marker>* out);

private:
  void Note(u32 frame, u64 us, s64 tolerance_us, std::vector<Marker>* out);

  bool m_started = false;
  bool m_jumped = true;
  u64 m_base_us = 0;
  u32 m_frame = 0;
  u64 m_us = 0;
  s32 m_level = -1;
  s32 m_pending = -1;
  // Refreshes that the last frame took, and whether the one before it took as many.
  u8 m_step = 1;
  bool m_steady = false;
  // The last one noted.
  u32 m_noted_frame = 0;
  u64 m_noted_us = 0;
  u8 m_noted_step = 1;
};

// Tracks per-room splits, New Game start, Continue and Darth Maul / Vader / ANH run end across
// LSW1 frames using the exact autosplitters/lsw1 rules plus fallback on other level loads.
class Lsw1RoomTracker
{
public:
  void Reset();
  void Update(u32 frame, const Lsw1Progress& cur, std::vector<RoomSplit>* out);
  u8 TitleChoice(const Lsw1Progress& cur) const;
  void Finish(u32 frame, std::vector<RoomSplit>* out);

private:
  bool m_has_prev = false;
  Lsw1Progress m_prev;
  // A save was read since the title screen came up.
  bool m_loaded = false;
  u64 m_taken = 0;
  u8 m_laps = 0;
  std::optional<s32> m_chapter_ended;
  bool m_run_ended = false;
  bool m_active = false;
  u32 m_active_start = 0;
  s32 m_active_level = -1;
  u8 m_active_flags = 0;
  std::string m_active_name;
};

// Captures a self-contained MachineImage at the current frame boundary, syncing the GPU thread
// when dual core is enabled.
bool CaptureState(Core::System& system, Rollback::MachineImage* image,
                  Common::UniqueBuffer<u8>* scratch = nullptr);

// Current UTC Unix timestamp in seconds.
u64 NowUnix();

class Writer
{
public:
  Writer() = default;
  ~Writer();

  Writer(const Writer&) = delete;
  Writer& operator=(const Writer&) = delete;

  // Opens `path` for recording. If the launcher already wrote a PODR header (with META/CODES),
  // caches that metadata/codes for future run splits and appends FRAMES chunks after it;
  // otherwise creates a fresh PODR v2 file.
  bool Open(const std::string& path);
  bool IsOpen() const { return m_open; }

  // Sample before running the frame. Only commit once its pads are final.
  void Sample(int frame, const Lsw1Progress& progress,
              const std::function<bool(MachineImage*)>& capture);
  void DiscardFrom(int frame);
  bool Commit(int frame, const Orca::Net::Pads& pads, u64 checksum, bool repaired,
              std::string* next);
  int Frames() const { return m_recorded; }

  // Records `frame` (sequentially from 0 within the current replay file). Queues compressed
  // chunks every `kBlockFrames` frames to the worker thread.
  bool WriteFrame(int frame, const Orca::Net::Pads& pads, u64 checksum);

  // The game's progress at the start of the next frame to be written. The furthest level
  // reached since the file began (ignoring whatever level was current when it began, until that
  // changes) is stored in the file for the launcher to tell runs from resets.
  void NoteProgress(const Lsw1Progress& progress);
  // The current (first) file's run starts at a New Game, though it didn't split.
  void NoteNewGame();
  // The next frame starts from a repaired game. Queue before its pads, even on a crash.
  void NoteRepair();

  // Finishes the current replay file and opens a fresh sibling `.podrace` file starting from
  // `state` (with frame numbering reset to 0 and metadata `started` updated to `started_unix`).
  // Returns the new file path, or empty string on failure.
  std::string Split(u64 started_unix, Rollback::MachineImage state);

  // Flushes any buffered frames, writes the FOOTER chunk (or deletes files under a second
  // with no play), joins the worker thread, and closes the file.
  bool Close();

  const std::string& CurrentPath() const { return m_current_path; }
  // The current file's metadata, as it is in the file.
  const std::string& CurrentMeta() const { return m_current_meta; }

private:
  struct Sampled
  {
    Lsw1Progress progress;
    bool saw_title = false;
    bool played = false;
    u64 started = 0;
    std::unique_ptr<MachineImage> image;
  };
  std::map<int, Sampled> m_samples;
  // Only these signals affect the recording on the title screen.
  struct TitleFrame
  {
    Orca::Net::Pads pads;
    u64 checksum;
    bool repaired;
    s32 pending;
    bool paused;
    std::array<u16, kLsw1SaveChapters> chapters;
    u64 clock_us;
  };
  struct Title
  {
    bool Keep(const TitleFrame& frame);
    bool Replay(Writer& writer);

    std::unique_ptr<MachineImage> image;
    u64 started = 0;
    u64 clock_us = 0;
    size_t count = 0;
    std::vector<TitleFrame> frames;
    // The frames before those, packed.
    std::vector<std::vector<u8>> packed;
  };
  std::unique_ptr<Title> m_title;
  std::optional<u64> m_session_us;

  struct FrameBlock
  {
    int first_frame = 0;
    std::vector<Orca::Net::Pads> pads;
    std::vector<std::pair<u16, u64>> checksums;
  };

  struct SplitOp
  {
    std::string next_path;
    std::string meta_json;
    std::vector<u8> codes;
    Rollback::MachineImage state;
    std::shared_future<std::shared_ptr<const DiscRefs::Index>> disc_index;
  };

  struct Op
  {
    enum class Kind
    {
      Frames,
      Split,
      Progress,
      Markers,
      Rooms,
      Close,
    };
    Kind kind = Kind::Frames;
    bool played = false;
    FrameBlock frames;
    SplitOp split;
    std::vector<u8> progress;
    std::vector<Marker> markers;
    std::vector<RoomSplit> rooms;
  };

  void EnqueueBlock();
  void WorkerLoop(std::string path);
  bool WriteFramesChunk(File::IOFile& file, const FrameBlock& block);
  bool WriteStateChunk(File::IOFile& file, const Rollback::MachineImage& state);
  bool WriteDiscStateChunk(File::IOFile& file, const Rollback::MachineImage& state,
                           const DiscRefs::Index& index);
  void StartDiscIndex();
  void EnqueueProgress();
  void EnqueueMarkers();
  void EnqueueRooms();
  bool FinishFile(File::IOFile& file, const std::string& path, int total_frames, bool played);
  std::string NextSplitPath(u64 started_unix) const;

  bool m_open = false;
  bool m_text_mode = false;
  int m_recorded = 0;
  int m_block_start = 0;
  std::vector<Orca::Net::Pads> m_block;
  std::vector<std::pair<u16, u64>> m_block_checksums;

  std::string m_dir;
  std::string m_current_path;
  std::set<std::string> m_used_paths;
  std::string m_meta_json;
  std::string m_current_meta;
  std::vector<u8> m_codes;

  // Progress of the current file (NoteProgress).
  bool m_progress_started = false;
  s32 m_progress_start_level = -1;
  bool m_progress_moved = false;
  s32 m_furthest_level = -1;
  bool m_played = false;
  bool m_starts_at_new_game = false;

  // Timeline markers and per-room splits accumulated for the current file.
  s32 m_marker_last_level = -1;
  bool m_marker_loading = false;
  bool m_marker_paused = false;
  std::vector<Marker> m_pending_markers;
  Lsw1ProgressMarkers m_progress_markers;
  FrameClock m_clock;
  Lsw1RoomTracker m_room_tracker;
  std::vector<RoomSplit> m_pending_rooms;

  // The disc index for DISC_STATE chunks, built off-thread once the booted disc is known.
  std::shared_future<std::shared_ptr<const DiscRefs::Index>> m_disc_index;

  std::mutex m_mutex;
  std::condition_variable m_cv;
  std::deque<Op> m_queue;
  bool m_worker_ok = true;
  std::thread m_worker;
};

// Loads a replay for LinkReplay: reads PODR v2 binary files directly (including any starting
// STATE chunk), and falls back to Loopback::LoadRecording for legacy text `run.pads` files.
// Stops cleanly at the last complete chunk if the recording was cut off by a crash.
Loaded Load(const std::string& path);
// The payload of the recording's STATES chunk, if it has one.
std::vector<u8> ReadStates(const std::string& path);

// Reads a recording while it's still being written, for someone who watches the run live.
class Follower
{
public:
  enum class State
  {
    Going,
    Over,    // Its FOOTER is there.
    Broken,  // Nothing more can be read.
  };

  bool Open(const std::string& path);
  // Adds what has been written in whole since the last time.
  State Poll(std::vector<Loopback::RecordedFrame>* frames, std::vector<Marker>* markers);

private:
  File::IOFile m_file;
  u64 m_at = 0;
  State m_state = State::Going;
  std::vector<u8> m_payload;
  std::vector<u8> m_raw;
};

// A replay's metadata, or an empty string.
std::string ReadMeta(const std::string& path);

// The layout of a ROOMS chunk.
void EncodeRoom(const RoomSplit& room, std::vector<u8>* out);
std::vector<RoomSplit> DecodeRooms(std::span<const u8> payload);

// Reads only the optional starting Slot A console save chunk (0x44) before hardware init.
std::optional<ConsoleReplay::StartingSave> LoadConsoleSave(const std::string& path);
}  // namespace Rollback::PodraceReplay
