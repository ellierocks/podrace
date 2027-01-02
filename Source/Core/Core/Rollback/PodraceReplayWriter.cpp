// SPDX-License-Identifier: GPL-2.0-or-later

// Records a run (PodraceReplay.h).

#include "Core/Rollback/PodraceReplay.h"

#include <chrono>
#include <cstring>
#include <filesystem>
#include <limits>
#include <utility>
#include <vector>

#include <fmt/format.h>
#include <xxh3.h>
#include <zstd.h>

#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Common/StringUtil.h"
#include "Core/Rollback/PodraceReplayFormat.h"
#include "Core/System.h"
#include "VideoCommon/Fifo.h"

namespace Rollback::PodraceReplay
{
namespace
{
bool HasPodraceExtension(const std::string& path)
{
  constexpr std::string_view ext = ".podrace";
  return path.size() >= ext.size() &&
         std::string_view(path).substr(path.size() - ext.size()) == ext;
}

bool HasActiveUpperPorts(const std::vector<Orca::Net::Pads>& frames)
{
  for (const auto& pads : frames)
  {
    if (pads[2] != Orca::Net::UNPLUGGED_PAD || pads[3] != Orca::Net::UNPLUGGED_PAD)
      return true;
  }
  return false;
}

bool WriteRawChunk(File::IOFile& file, u8 tag, const void* payload, size_t len)
{
  if (len > std::numeric_limits<u32>::max())
    return false;
  u8 header[kChunkHeaderSize];
  header[0] = tag;
  const u32 len32 = static_cast<u32>(len);
  header[1] = static_cast<u8>(len32 & 0xff);
  header[2] = static_cast<u8>((len32 >> 8) & 0xff);
  header[3] = static_cast<u8>((len32 >> 16) & 0xff);
  header[4] = static_cast<u8>((len32 >> 24) & 0xff);
  return file.WriteBytes(header, sizeof(header)) && (len == 0 || file.WriteBytes(payload, len));
}

bool WriteHeader(File::IOFile& file, u16 version = kVersion)
{
  std::vector<u8> header;
  header.reserve(kHeaderSize);
  header.insert(header.end(), kMagic, kMagic + 4);
  AppendU16(header, version);
  AppendU16(header, 0);
  return file.WriteBytes(header.data(), header.size());
}

// Updates `"started":<digits>` in compact JSON metadata without floating-point formatting.
std::string WithStartedTimestamp(const std::string& meta_json, u64 started_unix)
{
  if (meta_json.empty())
    return fmt::format("{{\"started\":{}}}", started_unix);
  const std::string key = "\"started\"";
  const size_t key_pos = meta_json.find(key);
  if (key_pos == std::string::npos)
    return meta_json;
  size_t colon = meta_json.find(':', key_pos + key.size());
  if (colon == std::string::npos)
    return meta_json;
  size_t val_start = colon + 1;
  while (val_start < meta_json.size() &&
         (meta_json[val_start] == ' ' || meta_json[val_start] == '\t'))
  {
    ++val_start;
  }
  size_t val_end = val_start;
  while (val_end < meta_json.size() && meta_json[val_end] >= '0' && meta_json[val_end] <= '9')
    ++val_end;
  if (val_end == val_start)
    return meta_json;
  return meta_json.substr(0, val_start) + fmt::format("{}", started_unix) +
         meta_json.substr(val_end);
}

// Howard Hinnant's civil_from_days: matches Launcher/podrace/src/replays.rs::civil.
std::string FormatUtcFilenameBase(u64 secs)
{
  const s64 days = static_cast<s64>(secs / 86'400);
  const u64 rem = secs % 86'400;
  const s64 z = days + 719'468;
  const s64 era = (z >= 0 ? z : z - 146'096) / 146'097;
  const u64 doe = static_cast<u64>(z - era * 146'097);
  const u64 yoe = (doe - doe / 1460 + doe / 36'524 - doe / 146'096) / 365;
  const s64 y_raw = static_cast<s64>(yoe) + era * 400;
  const u64 doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
  const u64 mp = (5 * doy + 2) / 153;
  const u32 d = static_cast<u32>(doy - (153 * mp + 2) / 5 + 1);
  const u32 m = static_cast<u32>(mp < 10 ? mp + 3 : mp - 9);
  const s64 y = y_raw + (m <= 2 ? 1 : 0);
  const u32 h = static_cast<u32>(rem / 3600);
  const u32 mi = static_cast<u32>(rem / 60 % 60);
  const u32 s = static_cast<u32>(rem % 60);
  return fmt::format("{:04}-{:02}-{:02}_{:02}{:02}{:02}", y, m, d, h, mi, s);
}
}  // namespace

bool CaptureState(Core::System& system, Rollback::MachineImage* image,
                  Common::UniqueBuffer<u8>* scratch)
{
  if (system.IsDualCoreMode())
    system.GetFifo().SyncGPU(Fifo::SyncGPUReason::Other, true);
  return Rollback::SnapshotRing::Capture(system, image, scratch);
}

u64 NowUnix()
{
  const auto now = std::chrono::system_clock::now().time_since_epoch();
  const auto secs = std::chrono::duration_cast<std::chrono::seconds>(now).count();
  return secs > 0 ? static_cast<u64>(secs) : 0;
}

Writer::~Writer()
{
  Close();
}

bool Writer::Open(const std::string& path)
{
  Close();
  m_samples.clear();
  m_title.reset();
  m_session_us.reset();
  m_played = false;
  const bool has_header = HasMagic(path);
  m_text_mode = !has_header && !HasPodraceExtension(path);
  if (has_header)
  {
    ReadHeaderMetadata(path, &m_meta_json, &m_codes);
  }
  else if (!m_text_mode)
  {
    m_meta_json.clear();
    m_codes.clear();
    File::IOFile init(path, "wb", File::SharedAccess::Read);
    if (!init.IsOpen() || !WriteHeader(init) || !init.Flush())
      return false;
  }
  else
  {
    m_meta_json.clear();
    m_codes.clear();
    File::IOFile init(path, "wb", File::SharedAccess::Read);
    if (!init.IsOpen())
      return false;
  }

  m_current_meta = m_meta_json;

  // Verify the file can be opened for append before starting the worker.
  {
    File::IOFile check(path, "ab", File::SharedAccess::Read);
    if (!check.IsOpen())
      return false;
  }

  const std::filesystem::path fs_path = StringToPath(path);
  m_dir = fs_path.has_parent_path() ? PathToString(fs_path.parent_path()) : ".";
  m_current_path = path;
  m_used_paths.clear();
  m_used_paths.insert(path);
  m_recorded = 0;
  m_block_start = 0;
  m_block.clear();
  m_block_checksums.clear();
  m_progress_started = false;
  m_progress_moved = false;
  m_progress_start_level = -1;
  m_furthest_level = -1;
  m_starts_at_new_game = false;
  m_marker_last_level = -1;
  m_marker_loading = false;
  m_marker_paused = false;
  m_pending_markers.clear();
  m_progress_markers.Reset();
  m_clock.Reset();
  m_room_tracker.Reset();
  m_pending_rooms.clear();
  m_worker_ok = true;
  m_open = true;
  // The worker starts on this path. Split() moves m_current_path on, possibly before the worker
  // runs, so the worker mustn't read it.
  m_worker = std::thread([this, path] { WorkerLoop(path); });
  if (!m_text_mode)
    StartDiscIndex();
  return true;
}

void Writer::StartDiscIndex()
{
  if (m_disc_index.valid())
    return;
  const std::string disc = DiscRefs::BootDisc();
  if (disc.empty())
    return;
  m_disc_index = std::async(std::launch::async, [disc] {
                   return std::shared_ptr<const DiscRefs::Index>(DiscRefs::Index::Open(disc));
                 }).share();
}

// Of frames on the title screen.
constexpr size_t kMinute = 60 * kBlockFrames;

bool Writer::Title::Keep(const TitleFrame& frame)
{
  // A player can leave the menu up for hours. Packed, each of those takes some kilobytes.
  if (frames.size() == kMinute)
  {
    const size_t bytes = frames.size() * sizeof(TitleFrame);
    std::vector<u8>& minute = packed.emplace_back(ZSTD_compressBound(bytes));
    const size_t size = ZSTD_compress(minute.data(), minute.size(), frames.data(), bytes, 1);
    if (ZSTD_isError(size))
      return false;
    minute.resize(size);
    minute.shrink_to_fit();
    frames.clear();
  }
  frames.push_back(frame);
  ++count;
  return true;
}

bool Writer::Title::Replay(Writer& writer)
{
  const size_t were_packed = count - frames.size();
  std::vector<TitleFrame> minute(were_packed ? kMinute : 0);
  for (size_t i = 0; i < count; ++i)
  {
    TitleFrame saved;
    if (i < were_packed)
    {
      const size_t bytes = minute.size() * sizeof(TitleFrame);
      const std::vector<u8>& from = packed[i / kMinute];
      if (i % kMinute == 0 &&
          ZSTD_decompress(minute.data(), bytes, from.data(), from.size()) != bytes)
      {
        return false;
      }
      saved = minute[i % kMinute];
    }
    else
    {
      saved = frames[i - were_packed];
    }
    if (saved.repaired)
      writer.NoteRepair();
    Lsw1Progress progress{kLsw1Title, saved.pending, saved.paused};
    progress.chapters = saved.chapters;
    progress.clock_us = saved.clock_us;
    writer.NoteProgress(progress);
    if (!writer.WriteFrame(writer.Frames(), saved.pads, saved.checksum))
      return false;
    if (were_packed && i % kBlockFrames == 0)
    {
      // Don't turn a long wait on disk into a long queue in memory.
      std::unique_lock lock(writer.m_mutex);
      writer.m_cv.wait(lock, [&] { return writer.m_queue.size() < 128; });
    }
  }
  // Live viewers have already seen these whole blocks.
  writer.EnqueueBlock();
  return true;
}

void Writer::DiscardFrom(int frame)
{
  m_samples.erase(m_samples.lower_bound(frame), m_samples.end());
}

void Writer::Sample(int frame, const Lsw1Progress& progress,
                    const std::function<bool(MachineImage*)>& capture)
{
  if (m_text_mode)
    return;
  const Sampled* prev = m_samples.empty() ? nullptr : &m_samples.rbegin()->second;
  auto& sample = m_samples[frame];
  sample.progress = progress;
  sample.saw_title = progress.level == kLsw1Title || (prev && prev->saw_title);
  // The level word can be zero before the game has booted.
  sample.played = prev && (prev->played ||
                           (prev->saw_title && progress.level >= 0 && progress.level < kLsw1Title &&
                            (progress.level != 0 || progress.pending != 0)));
  if (sample.played && progress.level == kLsw1Title && prev->progress.level != kLsw1Title)
  {
    sample.started = NowUnix();
    sample.image = std::make_unique<MachineImage>();
    if (!capture(sample.image.get()))
      sample.image.reset();
  }
}

bool Writer::Commit(int frame, const Orca::Net::Pads& pads, u64 checksum, bool repaired,
                    std::string* next)
{
  // Keep the last final sample so a rollback can run from the next frame again.
  m_samples.erase(m_samples.begin(), m_samples.lower_bound(frame));
  const auto it = m_samples.find(frame);
  if (it != m_samples.end())
  {
    auto& sample = it->second;
    const auto& cur = sample.progress;
    m_played |= sample.played && cur.level >= 0 && cur.level < kLsw1Title;
    if (!m_session_us)
      m_session_us = cur.clock_us;
    if (sample.image && m_played)
    {
      m_title = std::make_unique<Title>();
      m_title->image = std::move(sample.image);
      m_title->started = sample.started;
      m_title->clock_us = cur.clock_us;
    }
    if (cur.level != kLsw1Title || cur.card == kLsw1CardLoad)
      m_title.reset();
    if (m_room_tracker.TitleChoice(cur) == kRoomNewGame)
    {
      if (m_title && m_title->count)
      {
        *next = Split(m_title->started, std::move(*m_title->image));
        if (next->empty() || !m_title->Replay(*this))
          return false;
      }
      else
      {
        NoteNewGame();
      }
      m_title.reset();
    }
    if (m_title && !m_title->Keep({pads, checksum, repaired, cur.pending, cur.paused, cur.chapters,
                                   cur.clock_us}))
    {
      WARN_LOG_FMT(ROLLBACK, "Replay: couldn't keep the title screen, continuing in this file");
      m_title.reset();
    }
    if (repaired)
      NoteRepair();
    NoteProgress(cur);
  }
  else if (repaired)
  {
    NoteRepair();
  }
  return WriteFrame(m_recorded, pads, checksum);
}

void Writer::NoteProgress(const Lsw1Progress& progress)
{
  if (!m_open || m_text_mode)
    return;
  if (!m_progress_started)
  {
    m_progress_started = true;
    m_progress_start_level = progress.level;
  }
  if (progress.level != m_progress_start_level)
    m_progress_moved = true;
  if (m_progress_moved && progress.pending < 0 && progress.level >= 0 &&
      progress.level < kLsw1FirstHubLevel && progress.level > m_furthest_level)
  {
    m_furthest_level = progress.level;
    EnqueueProgress();
  }

  const u32 frame = static_cast<u32>(m_recorded);
  if (progress.level >= 0 && progress.level != m_marker_last_level)
  {
    m_marker_last_level = progress.level;
    m_pending_markers.push_back(Marker{frame, kMarkerLevel, 0, progress.level});
  }
  const bool loading = progress.pending >= 0;
  if (loading != m_marker_loading)
  {
    m_marker_loading = loading;
    if (loading)
      m_pending_markers.push_back(Marker{frame, kMarkerLoad, 1, progress.pending});
  }
  if (progress.paused != m_marker_paused)
  {
    m_marker_paused = progress.paused;
    if (progress.paused)
      m_pending_markers.push_back(Marker{frame, kMarkerPause, 1, 0});
  }
  const size_t markers = m_pending_markers.size();
  const size_t rooms = m_pending_rooms.size();
  m_progress_markers.Update(frame, progress, &m_pending_markers);
  m_room_tracker.Update(frame, progress, &m_pending_rooms);
  m_clock.Update(frame, progress,
                 m_pending_markers.size() != markers || m_pending_rooms.size() != rooms,
                 &m_pending_markers);
}

void Writer::NoteRepair()
{
  if (!m_open)
    return;
  m_pending_markers.push_back({static_cast<u32>(m_recorded), kMarkerDesync, 1, 0});
  EnqueueMarkers();
}

void Writer::EnqueueMarkers()
{
  if (m_pending_markers.empty())
    return;
  Op op;
  op.kind = Op::Kind::Markers;
  op.markers = std::move(m_pending_markers);
  m_pending_markers.clear();
  {
    std::lock_guard lock(m_mutex);
    m_queue.push_back(std::move(op));
  }
  m_cv.notify_one();
}

void Writer::EnqueueRooms()
{
  if (m_pending_rooms.empty() || m_text_mode)
    return;
  Op op;
  op.kind = Op::Kind::Rooms;
  op.rooms = std::move(m_pending_rooms);
  m_pending_rooms.clear();
  {
    std::lock_guard lock(m_mutex);
    m_queue.push_back(std::move(op));
  }
  m_cv.notify_one();
}

void Writer::NoteNewGame()
{
  if (!m_open || m_text_mode || m_starts_at_new_game)
    return;
  m_starts_at_new_game = true;
  EnqueueProgress();
}

void Writer::EnqueueProgress()
{
  // Frames before this point belong in the file first.
  EnqueueBlock();
  Op op;
  op.kind = Op::Kind::Progress;
  op.progress.push_back(m_starts_at_new_game ? 1 : 0);
  AppendU32(op.progress, static_cast<u32>(m_furthest_level));
  {
    std::lock_guard lock(m_mutex);
    m_queue.push_back(std::move(op));
  }
  m_cv.notify_one();
}

bool Writer::WriteFrame(int frame, const Orca::Net::Pads& pads, u64 checksum)
{
  if (!m_open || frame != m_recorded)
    return false;
  {
    std::lock_guard lock(m_mutex);
    if (!m_worker_ok)
    {
      m_open = false;
      return false;
    }
  }
  if (m_block.empty())
    m_block_start = frame;
  const u16 offset = static_cast<u16>(m_block.size());
  m_block.push_back(pads);
  if (checksum != 0)
    m_block_checksums.emplace_back(offset, checksum);
  ++m_recorded;
  if (static_cast<int>(m_block.size()) >= kBlockFrames)
  {
    EnqueueBlock();
    EnqueueMarkers();
    EnqueueRooms();
  }
  return true;
}

void Writer::EnqueueBlock()
{
  if (m_block.empty())
    return;
  Op op;
  op.kind = Op::Kind::Frames;
  op.frames.first_frame = m_block_start;
  op.frames.pads = std::move(m_block);
  op.frames.checksums = std::move(m_block_checksums);
  m_block.clear();
  m_block_checksums.clear();
  {
    std::lock_guard lock(m_mutex);
    m_queue.push_back(std::move(op));
  }
  m_cv.notify_one();
}

std::string Writer::NextSplitPath(u64 started_unix) const
{
  const std::filesystem::path dir = StringToPath(m_dir);
  const std::string base = FormatUtcFilenameBase(started_unix);
  auto taken = [&](const std::string& stem, const std::string& file_path) {
    return m_used_paths.contains(file_path) || File::Exists(file_path) ||
           File::Exists(PathToString(dir / StringToPath(stem)));
  };
  std::string candidate = PathToString(dir / StringToPath(base + ".podrace"));
  if (!taken(base, candidate))
    return candidate;
  for (int n = 2;; ++n)
  {
    const std::string suffixed = fmt::format("{}-{}", base, n);
    candidate = PathToString(dir / StringToPath(suffixed + ".podrace"));
    if (!taken(suffixed, candidate))
      return candidate;
  }
}

std::string Writer::Split(u64 started_unix, Rollback::MachineImage state)
{
  if (!m_open || m_text_mode)
    return {};
  EnqueueBlock();
  m_clock.Finish(&m_pending_markers);
  EnqueueMarkers();
  m_room_tracker.Finish(static_cast<u32>(m_recorded), &m_pending_rooms);
  EnqueueRooms();
  std::string next_path = NextSplitPath(started_unix);
  Op op;
  op.kind = Op::Kind::Split;
  op.played = m_played;
  m_played = false;
  op.split.next_path = next_path;
  op.split.meta_json = WithStartedTimestamp(m_meta_json, started_unix);
  if (m_title)
  {
    const u64 us = m_title->clock_us;
    const u64 ms = (us - std::min(us, *m_session_us) + 500) / 1000;
    const auto brace = op.split.meta_json.find('{');
    if (brace != std::string::npos)
      op.split.meta_json.insert(
          brace + 1, fmt::format("\"lead_in\":{},\"session_ms\":{}{}", m_title->count, ms,
                                 op.split.meta_json.find(':') == std::string::npos ? "" : ","));
  }
  m_current_meta = op.split.meta_json;
  op.split.codes = m_codes;
  op.split.state = std::move(state);
  StartDiscIndex();
  op.split.disc_index = m_disc_index;
  {
    std::lock_guard lock(m_mutex);
    if (!m_worker_ok)
    {
      m_open = false;
      return {};
    }
    m_queue.push_back(std::move(op));
  }
  m_cv.notify_one();
  m_current_path = next_path;
  m_used_paths.insert(next_path);
  m_recorded = 0;
  m_block_start = 0;
  m_progress_started = false;
  m_progress_moved = false;
  m_progress_start_level = -1;
  m_furthest_level = -1;
  m_starts_at_new_game = true;
  m_marker_last_level = -1;
  m_marker_loading = false;
  m_marker_paused = false;
  m_pending_markers.clear();
  m_progress_markers.Reset();
  m_clock.Reset();
  m_room_tracker.Reset();
  m_pending_rooms.clear();
  EnqueueProgress();
  return next_path;
}

bool Writer::Close()
{
  if (!m_worker.joinable())
  {
    m_open = false;
    return true;
  }
  EnqueueBlock();
  m_clock.Finish(&m_pending_markers);
  EnqueueMarkers();
  m_room_tracker.Finish(static_cast<u32>(m_recorded), &m_pending_rooms);
  EnqueueRooms();
  {
    std::lock_guard lock(m_mutex);
    Op op;
    op.kind = Op::Kind::Close;
    op.played = m_played;
    m_queue.push_back(std::move(op));
  }
  m_cv.notify_one();
  m_worker.join();
  m_title.reset();
  m_samples.clear();
  m_open = false;
  m_block.clear();
  m_block_checksums.clear();
  return m_worker_ok;
}

bool Writer::WriteFramesChunk(File::IOFile& file, const FrameBlock& block)
{
  if (!file.IsOpen() || block.pads.empty())
    return true;

  if (m_text_mode)
  {
    std::string out;
    size_t cs_idx = 0;
    for (size_t f = 0; f < block.pads.size(); ++f)
    {
      u64 checksum = 0;
      if (cs_idx < block.checksums.size() && block.checksums[cs_idx].first == f)
      {
        checksum = block.checksums[cs_idx].second;
        ++cs_idx;
      }
      out += Loopback::FormatRecordedFrame(block.first_frame + static_cast<int>(f), block.pads[f],
                                           checksum);
    }
    return file.WriteString(out) && file.Flush();
  }

  const size_t count = block.pads.size();
  const u8 ports = HasActiveUpperPorts(block.pads) ? 4 : 2;
  const size_t lanes = static_cast<size_t>(ports) * kPadBytes;
  const size_t raw_size = count * lanes + block.checksums.size() * 10;

  std::vector<u8> raw;
  raw.resize(count * lanes);
  // XOR-delta each frame against the previous frame in this block, then transpose by byte lane so
  // held buttons, idle sticks and unplugged ports form long runs of zeroes for zstd.
  std::vector<u8> prev(lanes, 0);
  std::vector<u8> xored(count * lanes);
  for (size_t f = 0; f < count; ++f)
  {
    for (u8 p = 0; p < ports; ++p)
    {
      for (size_t b = 0; b < kPadBytes; ++b)
      {
        const size_t lane = static_cast<size_t>(p) * kPadBytes + b;
        const u8 cur = block.pads[f][p][b];
        xored[f * lanes + lane] = cur ^ prev[lane];
        prev[lane] = cur;
      }
    }
  }
  for (size_t lane = 0; lane < lanes; ++lane)
  {
    for (size_t f = 0; f < count; ++f)
      raw[lane * count + f] = xored[f * lanes + lane];
  }
  raw.reserve(raw_size);
  for (const auto& [offset, checksum] : block.checksums)
  {
    AppendU16(raw, offset);
    AppendU64(raw, checksum);
  }

  const size_t bound = ZSTD_compressBound(raw.size());
  std::vector<u8> chunk(kChunkHeaderSize + kFramesPrefixSize + bound);
  const size_t compressed = ZSTD_compress(chunk.data() + kChunkHeaderSize + kFramesPrefixSize,
                                          bound, raw.data(), raw.size(), kZstdLevel);
  if (ZSTD_isError(compressed))
  {
    ERROR_LOG_FMT(ROLLBACK, "Replay: zstd compression failed: {}", ZSTD_getErrorName(compressed));
    return false;
  }

  const u32 payload_len = static_cast<u32>(kFramesPrefixSize + compressed);
  chunk.resize(kChunkHeaderSize + payload_len);
  chunk[0] = kTagFrames;
  chunk[1] = static_cast<u8>(payload_len & 0xff);
  chunk[2] = static_cast<u8>((payload_len >> 8) & 0xff);
  chunk[3] = static_cast<u8>((payload_len >> 16) & 0xff);
  chunk[4] = static_cast<u8>((payload_len >> 24) & 0xff);

  const u32 first = static_cast<u32>(block.first_frame);
  const u16 frame_count = static_cast<u16>(count);
  chunk[5] = static_cast<u8>(first & 0xff);
  chunk[6] = static_cast<u8>((first >> 8) & 0xff);
  chunk[7] = static_cast<u8>((first >> 16) & 0xff);
  chunk[8] = static_cast<u8>((first >> 24) & 0xff);
  chunk[9] = static_cast<u8>(frame_count & 0xff);
  chunk[10] = static_cast<u8>((frame_count >> 8) & 0xff);
  chunk[11] = ports;
  chunk[12] = static_cast<u8>(block.checksums.size());

  return file.WriteBytes(chunk.data(), chunk.size()) && file.Flush();
}

bool Writer::WriteStateChunk(File::IOFile& file, const Rollback::MachineImage& state)
{
  const size_t raw_size =
      state.state.size() + state.mem1.size() + state.mem2.size() + state.l1_cache.size();
  if (raw_size == 0 || raw_size > kMaxStateRawBytes)
    return false;

  std::vector<u8> raw;
  raw.reserve(raw_size);
  raw.insert(raw.end(), state.state.begin(), state.state.end());
  raw.insert(raw.end(), state.mem1.begin(), state.mem1.end());
  raw.insert(raw.end(), state.mem2.begin(), state.mem2.end());
  raw.insert(raw.end(), state.l1_cache.begin(), state.l1_cache.end());

  const size_t bound = ZSTD_compressBound(raw.size());
  std::vector<u8> chunk(kChunkHeaderSize + kStatePrefixSize + bound);
  const size_t compressed = ZSTD_compress(chunk.data() + kChunkHeaderSize + kStatePrefixSize, bound,
                                          raw.data(), raw.size(), kZstdLevel);
  if (ZSTD_isError(compressed))
  {
    ERROR_LOG_FMT(ROLLBACK, "Replay: zstd state compression failed: {}",
                  ZSTD_getErrorName(compressed));
    return false;
  }

  const u32 payload_len = static_cast<u32>(kStatePrefixSize + compressed);
  chunk.resize(kChunkHeaderSize + payload_len);
  chunk[0] = kTagState;
  chunk[1] = static_cast<u8>(payload_len & 0xff);
  chunk[2] = static_cast<u8>((payload_len >> 8) & 0xff);
  chunk[3] = static_cast<u8>((payload_len >> 16) & 0xff);
  chunk[4] = static_cast<u8>((payload_len >> 24) & 0xff);

  const auto put_u32 = [&](size_t at, size_t val) {
    const u32 v = static_cast<u32>(val);
    chunk[at] = static_cast<u8>(v & 0xff);
    chunk[at + 1] = static_cast<u8>((v >> 8) & 0xff);
    chunk[at + 2] = static_cast<u8>((v >> 16) & 0xff);
    chunk[at + 3] = static_cast<u8>((v >> 24) & 0xff);
  };
  put_u32(5, state.state.size());
  put_u32(9, state.mem1.size());
  put_u32(13, state.mem2.size());
  put_u32(17, state.l1_cache.size());

  return file.WriteBytes(chunk.data(), chunk.size()) && file.Flush();
}

bool Writer::WriteDiscStateChunk(File::IOFile& file, const Rollback::MachineImage& state,
                                 const DiscRefs::Index& index)
{
  const size_t raw_size =
      state.state.size() + state.mem1.size() + state.mem2.size() + state.l1_cache.size();
  if (raw_size == 0 || raw_size > kMaxStateRawBytes)
    return false;

  // Each part is searched on its own: disc data sits at the same alignment within MEM1 or ARAM
  // as on the disc, not within the concatenated image.
  std::vector<DiscRefs::Ref> refs;
  u64 base = 0;
  for (const std::vector<u8>* part : {&state.state, &state.mem1, &state.mem2, &state.l1_cache})
  {
    std::vector<DiscRefs::Ref> found = index.Find(part->data(), part->size(), base);
    refs.insert(refs.end(), found.begin(), found.end());
    base += part->size();
  }

  std::vector<u8> raw;
  raw.reserve(refs.size() * 20 + raw_size);
  for (const DiscRefs::Ref& ref : refs)
  {
    AppendU64(raw, ref.image_offset);
    AppendU64(raw, ref.disc_offset);
    AppendU32(raw, ref.length);
  }
  const size_t image_at = raw.size();
  raw.insert(raw.end(), state.state.begin(), state.state.end());
  raw.insert(raw.end(), state.mem1.begin(), state.mem1.end());
  raw.insert(raw.end(), state.mem2.begin(), state.mem2.end());
  raw.insert(raw.end(), state.l1_cache.begin(), state.l1_cache.end());
  const u64 image_hash = XXH3_64bits(raw.data() + image_at, raw_size);
  u64 referenced = 0;
  for (const DiscRefs::Ref& ref : refs)
  {
    std::memset(raw.data() + image_at + ref.image_offset, 0, ref.length);
    referenced += ref.length;
  }

  const std::string& disc_id = index.DiscId();
  std::vector<u8> prefix;
  AppendU32(prefix, static_cast<u32>(state.state.size()));
  AppendU32(prefix, static_cast<u32>(state.mem1.size()));
  AppendU32(prefix, static_cast<u32>(state.mem2.size()));
  AppendU32(prefix, static_cast<u32>(state.l1_cache.size()));
  AppendU64(prefix, image_hash);
  AppendU32(prefix, static_cast<u32>(refs.size()));
  AppendU16(prefix, static_cast<u16>(disc_id.size()));
  prefix.insert(prefix.end(), disc_id.begin(), disc_id.end());

  const size_t bound = ZSTD_compressBound(raw.size());
  std::vector<u8> payload(prefix.size() + bound);
  std::memcpy(payload.data(), prefix.data(), prefix.size());
  const size_t compressed =
      ZSTD_compress(payload.data() + prefix.size(), bound, raw.data(), raw.size(), kZstdLevel);
  if (ZSTD_isError(compressed))
  {
    ERROR_LOG_FMT(ROLLBACK, "Replay: zstd state compression failed: {}",
                  ZSTD_getErrorName(compressed));
    return false;
  }
  payload.resize(prefix.size() + compressed);
  NOTICE_LOG_FMT(ROLLBACK, "Replay: starting state {} bytes, {} read from the disc in {} pieces",
                 payload.size(), referenced, refs.size());
  return WriteRawChunk(file, kTagDiscState, payload.data(), payload.size()) && file.Flush();
}

bool Writer::FinishFile(File::IOFile& file, const std::string& path, int total_frames, bool played)
{
  if (!file.IsOpen())
    return true;
  if (m_text_mode)
    return file.Flush() && file.Close();
  if (!played && total_frames < kMinKeepFrames)
  {
    file.Close();
    File::Delete(path);
    return true;
  }
  std::vector<u8> footer;
  footer.reserve(8);
  AppendU32(footer, static_cast<u32>(total_frames));
  footer.insert(footer.end(), kFooterMagic, kFooterMagic + 4);
  const bool ok = WriteRawChunk(file, kTagFooter, footer.data(), footer.size()) && file.Flush();
  return file.Close() && ok;
}

void Writer::WorkerLoop(std::string path)
{
  // The launcher may be reading it, for people who watch the run live.
  File::IOFile file(path, "ab", File::SharedAccess::Read);
  int file_frames = 0;
  bool ok = file.IsOpen();

  for (;;)
  {
    Op op;
    {
      std::unique_lock lock(m_mutex);
      m_cv.wait(lock, [this] { return !m_queue.empty(); });
      op = std::move(m_queue.front());
      m_queue.pop_front();
      if (m_queue.size() == 127)
        m_cv.notify_all();
    }
    if (op.kind == Op::Kind::Close)
    {
      if (ok && !FinishFile(file, path, file_frames, op.played))
        ok = false;
      else if (file.IsOpen())
        file.Close();
      break;
    }
    if (!ok)
      continue;
    if (op.kind == Op::Kind::Progress)
    {
      if (!m_text_mode && file.IsOpen() &&
          !(WriteRawChunk(file, kTagProgress, op.progress.data(), op.progress.size()) &&
            file.Flush()))
      {
        ok = false;
        file.Close();
        std::lock_guard lock(m_mutex);
        m_worker_ok = false;
      }
    }
    else if (op.kind == Op::Kind::Markers)
    {
      if (m_text_mode && file.IsOpen() && !op.markers.empty())
      {
        if (!file.WriteString(fmt::format("# repair {}\n", op.markers.back().frame)) ||
            !file.Flush())
        {
          ok = false;
          file.Close();
          std::lock_guard lock(m_mutex);
          m_worker_ok = false;
        }
      }
      else if (file.IsOpen() && !op.markers.empty())
      {
        std::vector<u8> payload;
        payload.reserve(op.markers.size() * 12);
        for (const Marker& m : op.markers)
        {
          AppendU32(payload, m.frame);
          payload.push_back(m.kind);
          payload.push_back(m.flags);
          AppendU16(payload, 0);
          AppendU32(payload, static_cast<u32>(m.value));
        }
        if (!(WriteRawChunk(file, kTagMarkers, payload.data(), payload.size()) && file.Flush()))
        {
          ok = false;
          file.Close();
          std::lock_guard lock(m_mutex);
          m_worker_ok = false;
        }
      }
    }
    else if (op.kind == Op::Kind::Rooms)
    {
      if (!m_text_mode && file.IsOpen() && !op.rooms.empty())
      {
        std::vector<u8> payload;
        for (const RoomSplit& r : op.rooms)
        {
          EncodeRoom(r, &payload);
        }
        if (!(WriteRawChunk(file, kTagRooms, payload.data(), payload.size()) && file.Flush()))
        {
          ok = false;
          file.Close();
          std::lock_guard lock(m_mutex);
          m_worker_ok = false;
        }
      }
    }
    else if (op.kind == Op::Kind::Frames)
    {
      if (!WriteFramesChunk(file, op.frames))
      {
        ok = false;
        file.Close();
        std::lock_guard lock(m_mutex);
        m_worker_ok = false;
      }
      else
      {
        file_frames = op.frames.first_frame + static_cast<int>(op.frames.pads.size());
      }
    }
    else if (op.kind == Op::Kind::Split)
    {
      if (!FinishFile(file, path, file_frames, op.played))
      {
        ok = false;
      }
      else
      {
        path = op.split.next_path;
        file_frames = 0;
        const std::shared_ptr<const DiscRefs::Index> index =
            op.split.disc_index.valid() ? op.split.disc_index.get() : nullptr;
        ok = file.Open(path, "wb", File::SharedAccess::Read) &&
             WriteHeader(file, index ? kDiscStateVersion : kVersion) &&
             WriteRawChunk(file, kTagMeta, op.split.meta_json.data(), op.split.meta_json.size()) &&
             (op.split.codes.empty() ||
              WriteRawChunk(file, kTagCodes, op.split.codes.data(), op.split.codes.size())) &&
             (index ? WriteDiscStateChunk(file, op.split.state, *index) :
                      WriteStateChunk(file, op.split.state));
        if (ok)
          NOTICE_LOG_FMT(ROLLBACK, "Replay: started new run file {}", path);
      }
      if (!ok)
      {
        ERROR_LOG_FMT(ROLLBACK, "Replay: couldn't start new run file {}", path);
        file.Close();
        std::lock_guard lock(m_mutex);
        m_worker_ok = false;
      }
    }
  }

  std::lock_guard lock(m_mutex);
  if (!ok)
    m_worker_ok = false;
}
}  // namespace Rollback::PodraceReplay
