// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/ReplayCache.h"

#include <algorithm>
#include <chrono>
#include <cstring>
#include <filesystem>
#include <iterator>

#ifndef _WIN32
#include <sys/file.h>
#endif

#include <fmt/format.h>
#include <xxh3.h>

#include "Common/CommonPaths.h"
#include "Common/FileUtil.h"
#include "Common/Logging/Log.h"
#include "Common/StringUtil.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr size_t kMaxQueue = 3;
// Of the disk budget, for each helper.
constexpr size_t kHelperShare = 4;

}  // namespace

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
  for (int i = 0; i < 8; ++i)
    data.push_back(static_cast<u8>(size >> (8 * i)));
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

std::array<const StateStore*, 3 + ReplayCache::kMaxHelpers> ReplayCache::All() const
{
  return {&m_files[0], &m_files[1], &m_files[2], &m_files[3], &m_files[4], &m_memory};
}

StateStore::Disc ReplayCache::OpenDisc()
{
  StateStore::Disc disc;
  disc.reader = DiscRefs::Reader::Open(DiscRefs::BootDisc());
  disc.index = [this, waited = false]() mutable -> const DiscRefs::Index* {
    if (!m_disc_index.valid())
      return nullptr;
    // Making it takes some seconds, once for each disc. The first state has the most in it that is
    // on the disc, so it is worth waiting for.
    const auto limit = std::chrono::seconds(std::exchange(waited, true) ? 0 : 10);
    return m_disc_index.wait_for(limit) == std::future_status::ready ? m_disc_index.get().get() :
                                                                       nullptr;
  };
  return disc;
}

// They are of no more use once all of the replay has been prepared.
void ReplayCache::DeleteStarts() const
{
  for (const std::string& path : {m_paths[kStart], StateStore::DistrustPath(m_paths[kStart])})
    File::Delete(path, File::IfAbsentBehavior::NoConsoleWarning);
}

void ReplayCache::Init(const std::string& replay_path, const std::string& cache_dir,
                       u64 compat_hash, Role role, size_t ram_budget, size_t disk_budget,
                       int helper)
{
  Close();
  StateStore::Identity identity{compat_hash};
  identity.replay_hash = HashReplayFile(replay_path, &identity.replay_size);
  m_distrusted = false;
  if (!cache_dir.empty() && identity.replay_hash != 0)
  {
    File::CreateFullPath(cache_dir + DIR_SEP);
    const std::string base = cache_dir + DIR_SEP + fmt::format("{:016x}", identity.replay_hash);
    m_paths[0] = base + ".seekcache";
    for (int i = 1; i <= kMaxHelpers; ++i)
      m_paths[i] = fmt::format("{}.part{}.seekcache", base, i);
    m_paths[kStart] = base + ".start.seekcache";
    const std::string& path = m_paths[0];
    if (!File::Exists(path) && !File::Exists(m_paths[kStart]) &&
        StateStore::Adopt(RecordedPath(cache_dir, replay_path),
                          RecordedIdentity(compat_hash, PodraceReplay::ReadMeta(replay_path)),
                          m_paths[kStart], identity))
    {
      NOTICE_LOG_FMT(ROLLBACK, "ReplayCache: using the states stored during the run");
    }
    const StateStore::Disc disc = OpenDisc();
    for (StateStore& file : m_files)
      file.UseDisc(disc);
    if (role == Role::Write)
    {
      PruneCacheDirectory(cache_dir, path, disk_budget);
      m_disk_budget = disk_budget;
      m_writes_file = m_files[0].OpenWriter(path, identity, disk_budget, true);
      if (m_writes_file &&
          (m_files[0].CompleteTo() || File::Exists(StateStore::DistrustPath(m_paths[kStart]))))
      {
        DeleteStarts();
      }
      MakeRoomForHelpers(false);
    }
    else if (role == Role::Help && helper >= 1 && helper <= kMaxHelpers)
    {
      m_writes_file =
          m_files[helper].OpenWriter(m_paths[helper], identity, disk_budget / kHelperShare, true);
    }
    if (m_writes_file)
    {
      m_own = &m_files[role == Role::Help ? helper : 0];
      if (disc.reader && !m_own->CompleteTo())
      {
        m_disc_index = std::async(std::launch::async, [path = DiscRefs::BootDisc()] {
                         return std::shared_ptr<const DiscRefs::Index>(DiscRefs::Index::Open(path));
                       }).share();
      }
    }
    m_keep_rest = m_writes_file;
    for (size_t i = 0; i < m_files.size(); ++i)
    {
      if (!m_writes_file || m_own != &m_files[i])
        m_files[i].OpenReader(m_paths[i], identity);
    }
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
  m_paths[0] = RecordedPath(cache_dir, replay_path);
  File::Delete(m_paths[0], File::IfAbsentBehavior::NoConsoleWarning);
  PruneCacheDirectory(cache_dir, m_paths[0], disk_budget);
  m_writes_file = m_files[0].OpenWriter(m_paths[0], RecordedIdentity(compat_hash, meta),
                                        kRecordingBudget, false);
  if (!m_writes_file)
    return;
  m_own = &m_files[0];
  m_recording = true;
  StartWorker();
}

void ReplayCache::MakeRoomForHelpers(bool more_to_come)
{
  size_t theirs = 0;
  for (int i = 1; i <= kMaxHelpers; ++i)
  {
    theirs += more_to_come             ? m_disk_budget / kHelperShare :
              File::Exists(m_paths[i]) ? static_cast<size_t>(File::GetSize(m_paths[i])) :
                                         0;
  }
  m_files[0].SetBudget(m_disk_budget - std::min(m_disk_budget, theirs));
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
  if (std::exchange(m_keep_rest, false) && !m_own->CompleteTo())
    m_own->AppendRest();
  const bool prepared = m_writes_file && m_own == &m_files[0] && m_files[0].CompleteTo();
  for (size_t i = 0; i < m_files.size(); ++i)
  {
    m_files[i].Close();
    m_files[i].UseDisc({});
    // Made again the next time.
    if (std::exchange(m_damaged[i], false) && File::Exists(m_paths[i]))
      File::CreateEmptyFile(StateStore::DistrustPath(m_paths[i]));
  }
  if (prepared && !m_paths[kStart].empty())
    DeleteStarts();
  m_memory.Close();
  m_disc_index = {};
  m_paths = {};
  m_own = &m_memory;
  m_writes_file = m_recording = false;
  m_spare = {};
  m_loaded = {};
}

// The name that a replay's files share.
static std::string CacheGroup(const std::filesystem::path& path)
{
  std::string name = PathToString(path.stem());
  if (name.ends_with(".start"))
    name.resize(name.size() - 6);
  if (const auto part = name.rfind(".part"); part != std::string::npos && part + 6 == name.size())
    name.resize(part);
  return name;
}

void ReplayCache::PruneCacheDirectory(const std::string& dir, const std::string& keep,
                                      size_t budget) const
{
  namespace fs = std::filesystem;
  // The files of one replay go together, as the parts are of no use without the rest.
  struct Found
  {
    std::vector<fs::path> paths;
    u64 size = 0;
    fs::file_time_type time = fs::file_time_type::min();
  };
  std::error_code ec;
  std::map<std::string, Found> groups;
  u64 total = 0;
  for (const auto& entry : fs::directory_iterator(StringToPath(dir), ec))
  {
    if (entry.path().extension() != ".seekcache")
      continue;
    const u64 size = entry.file_size(ec);
    const auto time = entry.last_write_time(ec);
    if (ec)
      continue;
    Found& group = groups[CacheGroup(entry.path())];
    group.paths.push_back(entry.path());
    group.size += size;
    group.time = std::max(group.time, time);
    total += size;
  }
  groups.erase(CacheGroup(StringToPath(keep)));
  std::vector<Found> files;
  for (auto& [name, group] : groups)
    files.push_back(std::move(group));
  std::ranges::sort(files, {}, &Found::time);
  for (const Found& group : files)
  {
    if (total <= budget)
      break;
    for (const fs::path& path : group.paths)
    {
      const u64 size = fs::file_size(path, ec);
      if (!fs::remove(path, ec))
        continue;
      total -= size;
      fs::remove(StringToPath(StateStore::DistrustPath(PathToString(path))), ec);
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
  SeekChange change;
  change.image = std::move(image);
  Queue(frame, std::move(change));
}

void ReplayCache::Store(int frame, SeekChange change)
{
  std::unique_lock lock(m_mutex);
  m_done_cv.wait(lock, [this] { return m_queue.size() < kMaxQueue; });
  if (m_running)
    Queue(frame, std::move(change));
}

void ReplayCache::Queue(int frame, SeekChange change)
{
  ++m_queued_frames[frame];
  m_queue.push_back([this, frame, change = std::make_shared<SeekChange>(std::move(change))] {
    m_own->Append(frame, *change, m_recording);
    std::lock_guard done(m_mutex);
    if (--m_queued_frames[frame] == 0)
      m_queued_frames.erase(frame);
    m_spare = std::move(*change);
  });
  m_cv.notify_one();
}

SeekChange ReplayCache::TakeSpare()
{
  std::lock_guard lock(m_mutex);
  return std::exchange(m_spare, {});
}

void ReplayCache::KeepSpare(SeekChange change)
{
  std::lock_guard lock(m_mutex);
  m_spare = std::move(change);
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
      m_own->AppendMarker(marker);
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
      m_own->AppendRoom(room);
  });
  m_cv.notify_one();
}

void ReplayCache::MarkComplete(int last_frame)
{
  std::lock_guard lock(m_mutex);
  if (!m_running)
    return;
  m_queue.push_back([this, last_frame] { m_own->AppendComplete(last_frame); });
  m_cv.notify_one();
}

void ReplayCache::StoreCheck(int frame, u64 hash)
{
  std::lock_guard lock(m_mutex);
  if (!m_running)
    return;
  m_queue.push_back([this, frame, hash] { m_own->AppendCheck(frame, hash); });
  m_cv.notify_one();
}

void ReplayCache::KeepNoRest()
{
  m_keep_rest = false;
}

bool ReplayCache::Poll()
{
  if (m_distrusted)
    return false;
  bool any = false;
  for (StateStore& file : m_files)
  {
    if (&file != m_own)
      any = file.Poll() || any;
  }
  return any;
}

std::vector<PodraceReplay::Marker> ReplayCache::Markers() const
{
  std::vector<PodraceReplay::Marker> markers;
  for (const StateStore* store : All())
    std::ranges::move(store->Markers(), std::back_inserter(markers));
  return markers;
}

std::vector<PodraceReplay::RoomSplit> ReplayCache::Rooms() const
{
  std::vector<PodraceReplay::RoomSplit> rooms;
  for (const StateStore* store : All())
    std::ranges::move(store->Rooms(), std::back_inserter(rooms));
  return rooms;
}

bool ReplayCache::Has(int frame) const
{
  {
    std::lock_guard lock(m_mutex);
    if (m_queued_frames.contains(frame))
      return true;
  }
  return std::ranges::any_of(All(), [&](const StateStore* store) { return store->Has(frame); });
}

std::optional<int> ReplayCache::Nearest(int target) const
{
  std::optional<int> best;
  {
    std::lock_guard lock(m_mutex);
    if (const auto it = m_queued_frames.upper_bound(target); it != m_queued_frames.begin())
      best = std::prev(it)->first;
  }
  for (const StateStore* store : All())
    best = std::max(best, store->Nearest(target));
  return best;
}

std::optional<int> ReplayCache::NearestPrepared(int target) const
{
  std::optional<int> best;
  {
    std::lock_guard lock(m_mutex);
    if (const auto it = m_queued_frames.upper_bound(target); it != m_queued_frames.begin())
      best = std::prev(it)->first;
  }
  for (const StateStore* store : All())
  {
    if (store != &m_files[kStart])
      best = std::max(best, store->Nearest(target));
  }
  return best;
}

std::optional<int> ReplayCache::NearestWhole(int target) const
{
  std::optional<int> best;
  for (const StateStore* store : All())
    best = std::max(best, store->NearestWhole(target));
  return best;
}

bool ReplayCache::LeavesOut(int frame) const
{
  // As Load takes the first that has it.
  for (const StateStore* store : All())
  {
    if (store->Has(frame))
      return store->LeavesOut(frame);
  }
  return false;
}

std::optional<StateStore::LeftOut> ReplayCache::Rest(int frame)
{
  for (StateStore& file : m_files)
  {
    if (file.Has(frame))
      return file.Rest(frame);
  }
  return std::nullopt;
}

std::optional<u64> ReplayCache::Check(int frame) const
{
  for (const StateStore* store : All())
  {
    if (const auto hash = store->Check(frame))
      return hash;
  }
  return std::nullopt;
}

const Rollback::MachineImage* ReplayCache::Load(int frame)
{
  {
    std::unique_lock lock(m_mutex);
    m_done_cv.wait(lock, [&] { return !m_queued_frames.contains(frame); });
  }
  const auto load = [&](StateStore& store) -> const Rollback::MachineImage* {
    if (!store.Has(frame))
      return nullptr;
    if (const auto* image = store.Load(frame, &m_loaded))
      return image;
    WARN_LOG_FMT(ROLLBACK, "ReplayCache: the state at frame {} is damaged", frame);
    store.Forget(frame);
    if (&store != &m_memory)
      m_damaged[&store - m_files.data()] = true;
    return nullptr;
  };
  for (StateStore& file : m_files)
  {
    if (const auto* image = load(file))
      return image;
  }
  return load(m_memory);
}

void ReplayCache::Distrust()
{
  {
    std::unique_lock lock(m_mutex);
    m_done_cv.wait(lock, [&] { return m_queued_frames.empty(); });
  }
  m_distrusted = true;
  m_memory.ForgetAll();
  for (size_t i = 0; i < m_files.size(); ++i)
  {
    m_files[i].ForgetAll();
    if (&m_files[i] != m_own && File::Exists(m_paths[i]))
      File::CreateEmptyFile(StateStore::DistrustPath(m_paths[i]));
  }
  if (!m_writes_file)
    return;
  std::lock_guard lock(m_mutex);
  // Before anything stored from now on.
  m_queue.push_back([this, path = m_paths[m_own - m_files.data()]] {
    if (!m_own->AppendDistrust())
      File::CreateEmptyFile(StateStore::DistrustPath(path));
  });
  m_cv.notify_one();
}

bool ReplayCache::WasDistrusted() const
{
  return m_distrusted || std::any_of(m_files.begin(), m_files.begin() + kStart,
                                     [](const StateStore& file) { return file.WasDistrusted(); });
}

std::vector<int> ReplayCache::Frames() const
{
  std::vector<int> frames;
  for (const StateStore* store : All())
    std::ranges::move(store->Frames(), std::back_inserter(frames));
  std::ranges::sort(frames);
  const auto repeated = std::ranges::unique(frames);
  frames.erase(repeated.begin(), repeated.end());
  return frames;
}

// Each claim is a folder, as making one tells whether it was there on every system.
static std::string ClaimsPath(const std::string& path)
{
  return path + ".claims";
}

bool ReplayCache::Claim(int frame) const
{
  std::error_code ec;
  const auto dir = StringToPath(ClaimsPath(m_paths[0]));
  return std::filesystem::create_directory(dir / std::to_string(frame), ec) && !ec;
}

void ReplayCache::ForgetClaims(bool more_to_come) const
{
  std::error_code ec;
  const auto dir = StringToPath(ClaimsPath(m_paths[0]));
  std::filesystem::remove_all(dir, ec);
  if (more_to_come)
    std::filesystem::create_directory(dir, ec);
}

bool ReplayCache::HasHelper() const
{
  return std::any_of(m_paths.begin() + 1, m_paths.begin() + kStart, StateStore::IsBeingWritten);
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

std::optional<int> ReplayCache::CompleteTo() const
{
  return std::max(m_files[0].CompleteTo(), m_memory.CompleteTo());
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
