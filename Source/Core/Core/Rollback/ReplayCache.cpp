// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/ReplayCache.h"

#include <algorithm>
#include <chrono>
#include <cstring>
#include <iterator>

#include <xxh3.h>

#include "Common/Logging/Log.h"
#include "Common/StringUtil.h"

namespace Rollback::LinkReplay
{
namespace
{
constexpr size_t kMaxQueue = 3;
// Of the budget, for each helper.
constexpr size_t kHelperShare = 4;

}  // namespace

std::optional<ReplayPlaces> ReplayPlaces::Parse(const std::string& list)
{
  ReplayPlaces places;
  const std::vector<std::string> parts = SplitString(list, '|');
  if (parts.size() != places.stores.size() + 1)
    return std::nullopt;
  std::copy_n(parts.begin(), places.stores.size(), places.stores.begin());
  places.numbers = parts.back();
  return places;
}

ReplayCache::~ReplayCache()
{
  Close();
}

std::array<const StateStore*, 3 + ReplayCache::kMaxHelpers> ReplayCache::All() const
{
  return {&m_stores[0], &m_stores[1], &m_stores[2], &m_stores[3], &m_stores[4], &m_memory};
}

StateStore::Disc ReplayCache::OpenDisc()
{
  StateStore::Disc disc;
  disc.reader = DiscRefs::BootReader();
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

static StateStore::Identity IdentityOf(u64 compat_hash, const std::string& meta)
{
  return {compat_hash, XXH3_64bits(meta.data(), meta.size()), 0};
}

void ReplayCache::Init(const std::string& replay_path, const std::optional<ReplayPlaces>& places,
                       u64 compat_hash, Role role, size_t shared_budget, int helper)
{
  Close();
  m_distrusted = false;
  const StateStore::Disc disc = OpenDisc();
  for (StateStore& store : m_stores)
    store.UseDisc(disc);
  m_places = places;
  if (m_places && m_numbers.Open(m_places->numbers))
  {
    m_identity = IdentityOf(compat_hash, PodraceReplay::ReadMeta(replay_path));
    for (size_t i = 0; i < m_stores.size(); ++i)
      m_stores[i].UseFlag(&m_numbers.All()[i]);
    if (role == Role::Write)
    {
      m_shared_budget = shared_budget;
      m_shares = m_stores[0].OpenWriter(m_places->stores[0], m_identity, shared_budget, true);
    }
    else if (role == Role::Help && helper >= 1 && helper <= kMaxHelpers)
    {
      m_shares = m_stores[helper].OpenWriter(m_places->stores[helper], m_identity,
                                             shared_budget / kHelperShare, true);
    }
    if (m_shares)
    {
      m_own = &m_stores[role == Role::Help ? helper : 0];
      if (disc.reader)
      {
        m_disc_index = std::async(std::launch::async, [path = DiscRefs::BootDisc()] {
                         return std::shared_ptr<const DiscRefs::Index>(DiscRefs::Index::Open(path));
                       }).share();
      }
    }
    for (size_t i = 0; i < m_stores.size(); ++i)
    {
      if (!m_shares || m_own != &m_stores[i])
        m_stores[i].OpenReader(m_places->stores[i], m_identity);
    }
  }
  if (!m_shares)
    m_memory.OpenMemory(kOwnBudget);
  StartWorker();
}

StateStore* ReplayCache::OpenStart()
{
  if (!m_places || m_numbers.All().empty())
    return nullptr;
  StateStore& start = m_stores[kStart];
  if (start.OpenWriter(m_places->stores[kStart], m_identity, kSharedBudget, false))
    return &start;
  start.OpenReader(m_places->stores[kStart], m_identity);
  return nullptr;
}

void ReplayCache::SetWatching()
{
  if (!m_numbers.All().empty())
    m_numbers.All()[kWatching].store(1);
}

bool ReplayCache::Watching() const
{
  return m_numbers.All().empty() || m_numbers.All()[kWatching].load() != 0;
}

void ReplayCache::GiveUpStart()
{
  if (!m_numbers.All().empty())
    m_numbers.All()[kStart].store(1);
}

bool ReplayCache::NoStarts() const
{
  return m_numbers.All().empty() || m_numbers.All()[kStart].load() != 0;
}

void ReplayCache::InitRecording(const std::string& meta, const std::string& place, u64 compat_hash)
{
  Close();
  m_distrusted = false;
  m_shares = m_stores[0].OpenWriter(place, IdentityOf(compat_hash, meta), kRecordingBudget, false);
  if (!m_shares)
    return;
  m_own = &m_stores[0];
  m_recording = true;
  StartWorker();
}

void ReplayCache::MakeRoomForHelpers(bool more_to_come)
{
  size_t theirs = 0;
  for (int i = 1; i <= kMaxHelpers; ++i)
    theirs += more_to_come ? m_shared_budget / kHelperShare : m_stores[i].Bytes();
  m_stores[0].SetBudget(m_shared_budget - std::min(m_shared_budget, theirs));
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
  for (StateStore& store : m_stores)
  {
    store.Close();
    store.UseDisc({});
    store.UseFlag(nullptr);
  }
  m_memory.Close();
  m_numbers.Close();
  m_disc_index = {};
  m_places.reset();
  m_own = &m_memory;
  m_shares = m_recording = false;
  m_spare = {};
  m_loaded = {};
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
    m_own->Append(frame, *change, m_recording ? GameHash(change->image) : 0);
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

void ReplayCache::Flush()
{
  std::unique_lock lock(m_mutex);
  if (!m_running)
    return;
  bool done = false;
  m_queue.push_back([&done] { done = true; });
  m_cv.notify_one();
  m_done_cv.wait(lock, [&done] { return done; });
}

void ReplayCache::StoreCheck(int frame, u64 hash)
{
  std::lock_guard lock(m_mutex);
  if (!m_running)
    return;
  m_queue.push_back([this, frame, hash] { m_own->AppendCheck(frame, hash); });
  m_cv.notify_one();
}

bool ReplayCache::Poll()
{
  if (m_distrusted)
    return false;
  bool any = false;
  for (StateStore& file : m_stores)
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
    if (store != &m_stores[kStart])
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
  return std::ranges::none_of(All(), [frame](const StateStore* store) {
    return store->Has(frame) && !store->LeavesOut(frame);
  });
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

std::map<int, u64> ReplayCache::Checks() const
{
  std::map<int, u64> checks;
  for (const StateStore* store : All())
    checks.merge(store->Checks());
  return checks;
}

const Rollback::MachineImage* ReplayCache::Load(int frame)
{
  {
    std::unique_lock lock(m_mutex);
    m_done_cv.wait(lock, [&] { return !m_queued_frames.contains(frame); });
  }
  const auto load = [&](StateStore& store, bool whole) -> const Rollback::MachineImage* {
    if (!store.Has(frame) || store.LeavesOut(frame) == whole)
      return nullptr;
    if (const auto* image = store.Load(frame, &m_loaded))
      return image;
    WARN_LOG_FMT(ROLLBACK, "ReplayCache: the state at frame {} is damaged", frame);
    store.Forget(frame);
    return nullptr;
  };
  for (const bool whole : {true, false})
  {
    for (StateStore& file : m_stores)
    {
      if (const auto* image = load(file, whole))
        return image;
    }
    if (const auto* image = load(m_memory, whole))
      return image;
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
  for (size_t i = 0; i < m_stores.size(); ++i)
  {
    m_stores[i].ForgetAll();
    if (&m_stores[i] != m_own && !m_numbers.All().empty())
      m_numbers.All()[i].store(1);
  }
  if (!m_shares)
    return;
  std::lock_guard lock(m_mutex);
  // Before anything stored from now on.
  m_queue.push_back([this] { m_own->AppendDistrust(); });
  m_cv.notify_one();
}

bool ReplayCache::WasDistrusted() const
{
  return m_distrusted || std::any_of(m_stores.begin(), m_stores.begin() + kStart,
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

bool ReplayCache::Claim(int frame)
{
  const auto numbers = m_numbers.All();
  if (numbers.empty() || numbers[kClaimsOpen].load() == 0)
    return false;
  for (std::atomic<u32>& claimed : numbers.subspan(kClaims))
  {
    u32 nobody = 0;
    if (claimed.compare_exchange_strong(nobody, static_cast<u32>(frame) + 1))
      return true;
    if (nobody == static_cast<u32>(frame) + 1)
      return false;
  }
  return false;
}

void ReplayCache::ForgetClaims(bool more_to_come)
{
  const auto numbers = m_numbers.All();
  if (numbers.empty())
    return;
  numbers[kClaimsOpen].store(0);
  for (std::atomic<u32>& claimed : numbers.subspan(kClaims))
    claimed.store(0);
  numbers[kClaimsOpen].store(more_to_come ? 1 : 0);
}

bool ReplayCache::HasHelper() const
{
  return m_places && std::any_of(m_places->stores.begin() + 1, m_places->stores.begin() + kStart,
                                 SharedFile::IsBeingWritten);
}

u32 ReplayCache::Cost(int frame) const
{
  for (const StateStore* store : All())
  {
    if (store->Has(frame))
      return store->Cost(frame);
  }
  return 0;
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
  return std::max(m_stores[0].CompleteTo(), m_memory.CompleteTo());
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
