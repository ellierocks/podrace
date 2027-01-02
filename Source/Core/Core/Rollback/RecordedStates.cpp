// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/RecordedStates.h"

#include <algorithm>
#include <array>
#include <cstring>
#include <functional>
#include <future>
#include <limits>
#include <memory>
#include <thread>

#include <lzma.h>

#include "Common/Logging/Log.h"
#include "Core/Rollback/DiscRefs.h"
#include "Core/Rollback/PodraceReplay.h"
#include "Core/Rollback/ReplayCache.h"
#include "Core/Rollback/SeekCapture.h"

namespace Rollback::LinkReplay::RecordedStates
{
namespace
{
constexpr u8 kFormat = 1;
// A dual core run plays at little more than half the speed of a console's or a single core one.
constexpr int kFramesForEach = 30 * 60;
constexpr int kFramesForEachDualCore = 20 * 60;
constexpr u16 kWords = 0xffff;
constexpr u8 kLeavesOut = 1;
constexpr u32 kMinDiscCopy = 64;
// Each group is packed by itself, so that several threads can, and no thread needs much memory.
constexpr size_t kGroupBytes = 16 << 20;
constexpr u32 kMaxUnpacked = 256 << 20;
constexpr u32 kMaxSection = 256 << 20;
// Each section begins at its index times this in a page's number.
constexpr int kSectionShift = 24;

void PutU16(std::vector<u8>* out, u16 v)
{
  out->push_back(static_cast<u8>(v));
  out->push_back(static_cast<u8>(v >> 8));
}

void PutU32(std::vector<u8>* out, u32 v)
{
  PutU16(out, static_cast<u16>(v));
  PutU16(out, static_cast<u16>(v >> 16));
}

void PutU64(std::vector<u8>* out, u64 v)
{
  PutU32(out, static_cast<u32>(v));
  PutU32(out, static_cast<u32>(v >> 32));
}

// Takes from the start of something. Once there isn't enough, it gives zeros and isn't `ok`.
struct Taker
{
  std::span<const u8> rest;
  bool ok = true;

  std::span<const u8> Bytes(size_t size)
  {
    if (size > rest.size())
    {
      ok = false;
      rest = {};
      return {};
    }
    const auto taken = rest.first(size);
    rest = rest.subspan(size);
    return taken;
  }
  u64 Number(size_t size)
  {
    u64 v = 0;
    int shift = 0;
    for (const u8 byte : Bytes(size))
      v |= u64{byte} << std::exchange(shift, shift + 8);
    return v;
  }
  u8 U8() { return static_cast<u8>(Number(1)); }
  u16 U16() { return static_cast<u16>(Number(2)); }
  u32 U32() { return static_cast<u32>(Number(4)); }
  u64 U64() { return Number(8); }
};

// `aligned`: it is 4-byte words.
std::vector<u8> Compress(std::span<const u8> in, bool aligned)
{
  lzma_options_lzma options;
  lzma_lzma_preset(&options, 9 | LZMA_PRESET_EXTREME);
  options.dict_size = std::clamp<u32>(static_cast<u32>(in.size()), LZMA_DICT_SIZE_MIN, 64 << 20);
  if (aligned)
  {
    options.lc = 0;
    options.lp = 2;
    options.pb = 2;
  }
  lzma_filter filters[] = {{LZMA_FILTER_LZMA2, &options}, {LZMA_VLI_UNKNOWN, nullptr}};
  std::vector<u8> out(lzma_stream_buffer_bound(in.size()));
  size_t size = 0;
  const auto result = lzma_stream_buffer_encode(filters, LZMA_CHECK_CRC32, nullptr, in.data(),
                                                in.size(), out.data(), &size, out.size());
  out.resize(result == LZMA_OK ? size : 0);
  return out;
}

bool Decompress(std::span<const u8> in, std::span<u8> out)
{
  u64 memory = std::numeric_limits<u64>::max();
  size_t read = 0;
  size_t written = 0;
  // Never null, as an empty part is packed too.
  u8 nothing = 0;
  return lzma_stream_buffer_decode(&memory, 0, nullptr, in.data(), &read, in.size(),
                                   out.empty() ? &nothing : out.data(), &written,
                                   out.size()) == LZMA_OK &&
         read == in.size() && written == out.size();
}

// What the pages of one group have. In the order they are stored.
struct Group
{
  enum
  {
    Pages,
    Masks,
    Words,
    Rest,
  };
  u32 states = 0;
  std::array<std::vector<u8>, 4> parts;

  size_t Bytes() const
  {
    size_t bytes = 0;
    for (const auto& part : parts)
      bytes += part.size();
    return bytes;
  }
};

// Runs each of them, on a few threads.
void InParallel(const std::vector<std::function<void()>>& work, unsigned int threads)
{
  std::atomic<size_t> next{0};
  const auto run = [&] {
    for (size_t i; (i = next.fetch_add(1)) < work.size();)
      work[i]();
  };
  std::vector<std::future<void>> others;
  for (unsigned int i = 1; i < std::min<size_t>(threads, work.size()); ++i)
    others.push_back(std::async(std::launch::async, run));
  run();
}

struct Page
{
  u32 number;
  const u8* now;
  const u8* before;
  u32 size;
};

// What differs between two states goes to `group`. True if it did.
u32 PutPages(const std::vector<Page>& changed, const DiscRefs::Index* index, Group* group)
{
  // All together, as a copy of the disc may go on in the next page.
  std::vector<u8> all;
  for (const Page& page : changed)
    all.insert(all.end(), page.now, page.now + page.size);
  std::vector<DiscRefs::Ref> refs;
  if (index)
  {
    refs = index->Find(all.data(), all.size(), 0, kMinDiscCopy);
    std::erase_if(
        refs, [](const DiscRefs::Ref& ref) { return ref.disc_offset + ref.length > 0xffffffff; });
    DiscRefs::DropScattered(&refs);
  }
  size_t at = 0;
  auto ref = refs.begin();
  for (const Page& page : changed)
  {
    struct Part
    {
      u32 disc;
      u16 at;
      u16 size;
    };
    std::vector<Part> parts;
    size_t kept = page.size;
    const size_t end = at + page.size;
    for (; ref != refs.end() && ref->image_offset < end; ++ref)
    {
      const size_t from = std::max<size_t>(ref->image_offset, at);
      const size_t to = std::min<size_t>(ref->image_offset + ref->length, end);
      if (to > from && to - from >= 16)
      {
        parts.push_back({static_cast<u32>(ref->disc_offset + (from - ref->image_offset)),
                         static_cast<u16>(from - at), static_cast<u16>(to - from)});
        kept -= to - from;
      }
      // It goes on in the next page.
      if (ref->image_offset + ref->length > end)
        break;
    }
    at = end;

    std::vector<u8> mask((page.size / 4 + 7) / 8);
    std::vector<u8> words;
    for (u32 i = 0; i + 4 <= page.size; i += 4)
    {
      if (std::memcmp(page.now + i, page.before + i, 4) == 0)
        continue;
      mask[i / 32] |= static_cast<u8>(1 << (i / 4 % 8));
      words.insert(words.end(), page.now + i, page.now + i + 4);
    }
    auto& [pages, masks, all_words, rest] = group->parts;
    PutU32(&pages, page.number);
    if (page.size % 4 == 0 && words.size() + mask.size() / 4 <= kept + parts.size() * 8)
    {
      PutU16(&pages, kWords);
      masks.insert(masks.end(), mask.begin(), mask.end());
      all_words.insert(all_words.end(), words.begin(), words.end());
      continue;
    }
    PutU16(&pages, static_cast<u16>(parts.size()));
    u32 from = 0;
    for (const Part& part : parts)
    {
      PutU32(&pages, part.disc);
      PutU16(&pages, part.at);
      PutU16(&pages, part.size);
      rest.insert(rest.end(), page.now + from, page.now + part.at);
      from = u32{part.at} + part.size;
    }
    rest.insert(rest.end(), page.now + from, page.now + page.size);
  }
  return static_cast<u32>(changed.size());
}

// Every frame with a check, in order.
struct Table
{
  std::vector<PodraceReplay::Marker> markers;
  std::vector<PodraceReplay::RoomSplit> rooms;
  std::vector<std::pair<int, u64>> checks;
};

struct State
{
  int frame = 0;
  std::array<u32, SEEK_SECTIONS> sizes{};
  u8 flags = 0;
  u64 game = 0;
  u32 pages = 0;
  std::vector<MachineImage::HostOnly> host_only;
};

void PutState(std::vector<u8>* out, const State& state)
{
  PutU32(out, static_cast<u32>(state.frame));
  for (const u32 size : state.sizes)
    PutU32(out, size);
  out->push_back(state.flags);
  PutU64(out, state.game);
  PutU32(out, state.pages);
  PutU16(out, static_cast<u16>(state.host_only.size()));
  for (const auto& part : state.host_only)
  {
    PutU32(out, part.offset);
    PutU32(out, part.size);
  }
}

State TakeState(Taker* from)
{
  State state;
  state.frame = static_cast<s32>(from->U32());
  for (u32& size : state.sizes)
    size = from->U32();
  state.flags = from->U8();
  state.game = from->U64();
  state.pages = from->U32();
  state.host_only.resize(from->U16());
  for (auto& part : state.host_only)
    part = {from->U32(), from->U32()};
  return state;
}

struct Opened
{
  int last_frame = 0;
  Table table;
  std::vector<State> states;
  std::span<const u8> groups;
};

std::optional<Opened> Open(std::span<const u8> packed, std::optional<u64> compat_hash)
{
  Taker head{packed};
  Opened opened;
  const u8 format = head.U8();
  const u64 compat = head.U64();
  opened.last_frame = static_cast<s32>(head.U32());
  const u32 size = head.U32();
  const u32 unpacked = head.U32();
  const auto body = head.Bytes(size);
  if (!head.ok || format != kFormat || (compat_hash && compat != *compat_hash) ||
      opened.last_frame < 0 || unpacked > kMaxUnpacked)
  {
    return std::nullopt;
  }
  std::vector<u8> bytes(unpacked);
  if (!Decompress(body, bytes))
    return std::nullopt;
  Taker table{bytes};
  for (u32 left = table.U32(); left != 0 && table.ok; --left)
  {
    const u32 frame = table.U32();
    const u8 kind = table.U8();
    const u8 flags = table.U8();
    opened.table.markers.push_back({frame, kind, flags, static_cast<s32>(table.U32())});
  }
  opened.table.rooms = PodraceReplay::DecodeRooms(table.Bytes(table.U32()));
  const u32 checks = table.U32();
  if (checks > table.rest.size() / 12)
    return std::nullopt;
  opened.table.checks.resize(checks);
  for (auto& check : opened.table.checks)
    check.first = static_cast<s32>(table.U32());
  for (auto& check : opened.table.checks)
    check.second = table.U64();
  for (u32 left = table.U32(); left != 0 && table.ok; --left)
    opened.states.push_back(TakeState(&table));
  if (!table.ok || opened.states.empty() || opened.states[0].frame != 0)
    return std::nullopt;
  for (const State& state : opened.states)
  {
    if (std::ranges::any_of(state.sizes, [](u32 section) { return section > kMaxSection; }))
      return std::nullopt;
  }
  opened.groups = head.rest;
  return opened;
}

// Turns the last state's sections into the next one's, and notes the pages that changed. The parts
// that are on the disc are filled in by ReadParts after that.
bool TakePages(const State& state, std::array<Taker, 4>* from,
               std::array<std::vector<u8>, SEEK_SECTIONS>* sections,
               std::vector<SeekChange::Page>* changed, std::vector<DiscRefs::Part>* on_disc)
{
  for (size_t i = 0; i < sections->size(); ++i)
    (*sections)[i].resize(state.sizes[i]);
  auto& [pages, masks, words, rest] = *from;
  for (u32 left = state.pages; left != 0; --left)
  {
    const u32 number = pages.U32();
    const u16 kind = pages.U16();
    const u32 section = number >> kSectionShift;
    const u64 place = u64{number & ((1u << kSectionShift) - 1)} * SEEK_PAGE;
    if (!pages.ok || section >= sections->size() || place >= (*sections)[section].size())
      return false;
    u8* const page = (*sections)[section].data() + place;
    const u32 size =
        static_cast<u32>(std::min<u64>(SEEK_PAGE, (*sections)[section].size() - place));
    changed->push_back({section, static_cast<u32>(place / SEEK_PAGE)});
    if (kind == kWords)
    {
      const auto mask = masks.Bytes((size / 4 + 7) / 8);
      if (!masks.ok || size % 4 != 0)
        return false;
      for (u32 i = 0; i < size; i += 4)
      {
        if ((mask[i / 32] >> (i / 4 % 8) & 1) == 0)
          continue;
        const auto word = words.Bytes(4);
        if (!words.ok)
          return false;
        std::memcpy(page + i, word.data(), 4);
      }
      continue;
    }
    u32 at = 0;
    const auto keep = [&](u32 end) {
      const auto bytes = rest.Bytes(end - at);
      if (rest.ok && !bytes.empty())
        std::memcpy(page + at, bytes.data(), bytes.size());
      return rest.ok;
    };
    for (u16 i = 0; i < kind; ++i)
    {
      const u32 disc = pages.U32();
      const u32 begin = pages.U16();
      const u32 length = pages.U16();
      if (!pages.ok || begin < at || length > size || begin > size - length || !keep(begin))
        return false;
      on_disc->push_back({disc, length, page + begin});
      at = begin + length;
    }
    if (!keep(size))
      return false;
  }
  return true;
}
}  // namespace

std::vector<int> Choose(const std::vector<std::pair<int, u32>>& states, size_t most)
{
  std::vector<int> chosen;
  if (states.empty())
    return chosen;
  // So that no state needs more than `limit` from the one before it.
  const auto choose = [&](u64 limit) {
    chosen = {states[0].first};
    u64 since = 0;
    for (size_t i = 1; i < states.size(); ++i)
    {
      since += states[i].second;
      const u64 next = i + 1 < states.size() ? states[i + 1].second : 0;
      if (since + next <= limit)
        continue;
      chosen.push_back(states[i].first);
      since = 0;
    }
    return chosen.size() <= most;
  };
  u64 low = 0;
  u64 high = 1;
  for (const auto& [frame, cost] : states)
    high += cost;
  while (high - low > 1)
  {
    const u64 middle = low + (high - low) / 2;
    (choose(middle) ? high : low) = middle;
  }
  choose(high);
  return chosen;
}

std::vector<u8> Pack(ReplayCache& cache, u64 compat_hash, int last_frame, bool dual_core)
{
  const auto index = [] {
    const std::string disc = DiscRefs::BootDisc();
    return disc.empty() ? nullptr : DiscRefs::Index::Open(disc);
  }();
  std::vector<std::pair<int, u32>> there;
  u32 skipped = 0;
  for (const int frame : cache.Frames())
  {
    if (frame > last_frame)
      break;
    // One with all of the memory is for checking the run, and larger than it needs to be.
    const u32 cost = cache.Cost(frame) + std::exchange(skipped, 0);
    if (frame != 0 && !cache.LeavesOut(frame))
      skipped = cost;
    else
      there.emplace_back(frame, cost);
  }
  if (there.empty() || there[0].first != 0)
    return {};

  const size_t most =
      static_cast<size_t>(last_frame / (dual_core ? kFramesForEachDualCore : kFramesForEach)) + 1;
  std::vector<State> states;
  std::vector<std::unique_ptr<Group>> groups;
  std::array<std::vector<u8>, SEEK_SECTIONS> before;
  for (const int frame : Choose(there, most))
  {
    const MachineImage* const image = cache.Load(frame);
    if (!image)
      return {};
    State state{.frame = frame, .host_only = image->host_only};
    state.flags = cache.LeavesOut(frame) ? kLeavesOut : 0;
    state.game = GameHash(*image);
    const auto sections = SeekSections(*image);
    std::vector<Page> changed;
    for (size_t s = 0; s < sections.size(); ++s)
    {
      const std::vector<u8>& now = *sections[s];
      state.sizes[s] = static_cast<u32>(now.size());
      before[s].resize(now.size());
      for (size_t at = 0; at < now.size(); at += SEEK_PAGE)
      {
        const u32 size = static_cast<u32>(std::min(SEEK_PAGE, now.size() - at));
        if (std::memcmp(now.data() + at, before[s].data() + at, size) != 0)
        {
          changed.push_back({static_cast<u32>(s << kSectionShift | at / SEEK_PAGE), now.data() + at,
                             before[s].data() + at, size});
        }
      }
    }
    if (groups.empty() || groups.back()->Bytes() > kGroupBytes)
      groups.push_back(std::make_unique<Group>());
    state.pages = PutPages(changed, index.get(), groups.back().get());
    ++groups.back()->states;
    for (size_t s = 0; s < sections.size(); ++s)
      before[s] = *sections[s];
    states.push_back(std::move(state));
  }

  std::vector<u8> table;
  std::vector<PodraceReplay::Marker> markers = cache.Markers();
  std::erase_if(markers, [](const PodraceReplay::Marker& marker) {
    return marker.kind == PodraceReplay::kMarkerSeen ||
           marker.kind == PodraceReplay::kMarkerStretch;
  });
  PutU32(&table, static_cast<u32>(markers.size()));
  for (const auto& marker : markers)
  {
    PutU32(&table, marker.frame);
    table.insert(table.end(), {marker.kind, marker.flags});
    PutU32(&table, static_cast<u32>(marker.value));
  }
  std::vector<u8> rooms;
  for (const auto& room : cache.Rooms())
    PodraceReplay::EncodeRoom(room, &rooms);
  PutU32(&table, static_cast<u32>(rooms.size()));
  table.insert(table.end(), rooms.begin(), rooms.end());
  const auto checks = cache.Checks();
  PutU32(&table, static_cast<u32>(checks.size()));
  for (const auto& [frame, hash] : checks)
    PutU32(&table, static_cast<u32>(frame));
  for (const auto& [frame, hash] : checks)
    PutU64(&table, hash);
  PutU32(&table, static_cast<u32>(states.size()));
  for (const State& state : states)
    PutState(&table, state);

  // The games that play the rest need some of the computer too.
  const unsigned int threads = std::clamp(std::thread::hardware_concurrency() / 2, 1u, 8u);
  std::vector<std::array<std::vector<u8>, 4>> packed(groups.size());
  std::vector<std::array<u32, 4>> sizes(groups.size());
  std::vector<std::function<void()>> work;
  for (size_t i = 0; i < groups.size(); ++i)
  {
    for (size_t part = 0; part < 4; ++part)
    {
      work.push_back([&, i, part] {
        std::vector<u8>& bytes = groups[i]->parts[part];
        sizes[i][part] = static_cast<u32>(bytes.size());
        packed[i][part] = Compress(bytes, part == Group::Words);
        bytes = {};
      });
    }
  }
  InParallel(work, threads);

  std::vector<u8> out{kFormat};
  PutU64(&out, compat_hash);
  PutU32(&out, static_cast<u32>(last_frame));
  const std::vector<u8> packed_table = Compress(table, false);
  if (packed_table.empty())
    return {};
  PutU32(&out, static_cast<u32>(packed_table.size()));
  PutU32(&out, static_cast<u32>(table.size()));
  out.insert(out.end(), packed_table.begin(), packed_table.end());
  for (size_t i = 0; i < groups.size(); ++i)
  {
    PutU32(&out, groups[i]->states);
    for (size_t part = 0; part < 4; ++part)
    {
      if (packed[i][part].empty())
        return {};
      PutU32(&out, static_cast<u32>(packed[i][part].size()));
      PutU32(&out, sizes[i][part]);
    }
    for (const auto& part : packed[i])
      out.insert(out.end(), part.begin(), part.end());
  }
  return out;
}

std::optional<u64> FirstHash(std::span<const u8> packed, u64 compat_hash)
{
  const auto opened = Open(packed, compat_hash);
  return opened ? std::optional<u64>(opened->states[0].game) : std::nullopt;
}

bool Unpack(std::span<const u8> packed, StateStore* to, int wanted)
{
  const auto opened = Open(packed, std::nullopt);
  if (!opened)
    return false;
  for (const auto& marker : opened->table.markers)
    to->AppendMarker(marker);
  for (const auto& room : opened->table.rooms)
    to->AppendRoom(room);
  for (const auto& [frame, hash] : opened->table.checks)
    to->AppendCheck(frame, hash);

  struct Packed
  {
    u32 states = 0;
    std::array<std::span<const u8>, 4> parts;
    std::array<std::vector<u8>, 4> bytes;
    std::array<std::promise<bool>, 4> done;
    std::array<std::shared_future<bool>, 4> ready;
  };
  std::vector<std::unique_ptr<Packed>> groups;
  std::vector<std::function<void()>> work;
  for (Taker from{opened->groups}; !from.rest.empty();)
  {
    auto group = std::make_unique<Packed>();
    group->states = from.U32();
    std::array<u32, 4> packed_sizes;
    std::array<u32, 4> sizes;
    for (size_t i = 0; i < 4; ++i)
    {
      packed_sizes[i] = from.U32();
      sizes[i] = from.U32();
    }
    for (size_t i = 0; i < 4; ++i)
      group->parts[i] = from.Bytes(packed_sizes[i]);
    if (!from.ok || std::ranges::any_of(sizes, [](u32 size) { return size > kMaxUnpacked; }))
      return false;
    for (size_t i = 0; i < 4; ++i)
    {
      group->ready[i] = group->done[i].get_future().share();
      work.push_back([group = group.get(), i, size = sizes[i]] {
        group->bytes[i].resize(size);
        group->done[i].set_value(Decompress(group->parts[i], group->bytes[i]));
      });
    }
    groups.push_back(std::move(group));
  }
  // In the background, so that the first states are there while the last are still packed.
  const auto unpacking = std::async(std::launch::async, [&work] {
    InParallel(work, std::clamp(std::thread::hardware_concurrency(), 1u, 8u));
  });

  const auto reader = DiscRefs::BootReader();
  std::array<std::vector<u8>, SEEK_SECTIONS> sections;
  size_t next = 0;
  // Each group's parts, once they are unpacked. False if they are damaged.
  const auto take = [](Packed& group, std::array<Taker, 4>* from) {
    bool ok = true;
    for (size_t i = 0; i < 4; ++i)
    {
      ok = group.ready[i].get() && ok;
      (*from)[i].rest = group.bytes[i];
    }
    return ok;
  };
  // Storing them all takes most of the time, and nobody has to wait for that to go to one of them.
  const auto after = std::ranges::upper_bound(opened->states, wanted, {}, &State::frame);
  const size_t first = after - opened->states.begin();
  if (first > 1)
  {
    for (const auto& group : groups)
    {
      std::array<Taker, 4> from;
      if (next == first || !take(*group, &from))
        break;
      std::vector<SeekChange::Page> changed;
      std::vector<DiscRefs::Part> on_disc;
      for (u32 left = group->states; left != 0 && next < first; --left, ++next)
      {
        on_disc.clear();
        if (!TakePages(opened->states[next], &from, &sections, &changed, &on_disc) ||
            (!on_disc.empty() && (!reader || !DiscRefs::ReadParts(*reader, std::move(on_disc)))))
        {
          return false;
        }
      }
    }
    const State& state = opened->states[first - 1];
    SeekChange change;
    change.whole = true;
    change.image.host_only = state.host_only;
    if (state.flags & kLeavesOut)
      change.image.left_out.emplace_back();
    const auto image = SeekSections(change.image);
    for (size_t i = 0; i < sections.size(); ++i)
      *image[i] = std::exchange(sections[i], {});
    if (next != first || GameHash(change.image) != state.game ||
        !to->Append(state.frame, change, state.game))
    {
      return false;
    }
    next = 0;
  }
  for (const auto& group : groups)
  {
    std::array<Taker, 4> from;
    if (!take(*group, &from))
      return false;
    for (u32 left = group->states; left != 0; --left, ++next)
    {
      if (next >= opened->states.size())
        return false;
      const State& state = opened->states[next];
      const bool whole = next == 0;
      if (!whole && !std::equal(state.sizes.begin() + 1, state.sizes.end(),
                                opened->states[0].sizes.begin() + 1))
      {
        return false;
      }
      std::vector<SeekChange::Page> changed;
      std::vector<DiscRefs::Part> on_disc;
      if (!TakePages(state, &from, &sections, &changed, &on_disc) ||
          (!on_disc.empty() && (!reader || !DiscRefs::ReadParts(*reader, std::move(on_disc)))))
      {
        return false;
      }
      SeekChange change;
      change.whole = whole;
      change.image.host_only = state.host_only;
      if (state.flags & kLeavesOut)
        change.image.left_out.emplace_back();
      const auto image = SeekSections(change.image);
      for (size_t i = 0; i < sections.size(); ++i)
      {
        if (whole || i == 0 || image[i] == &change.image.l1_cache)
          *image[i] = sections[i];
      }
      for (const auto& page : changed)
      {
        if (whole || page.section == 0 || image[page.section] == &change.image.l1_cache)
          continue;
        const u8* const bytes = sections[page.section].data() + size_t{page.index} * SEEK_PAGE;
        if ((size_t{page.index} + 1) * SEEK_PAGE > sections[page.section].size())
          return false;
        change.pages.push_back(page);
        change.bytes.insert(change.bytes.end(), bytes, bytes + SEEK_PAGE);
      }
      // What the disc gave may be something else than it was, so it counts only if all is right.
      if (whole && GameHash(change.image) != state.game)
        return false;
      if (!to->Append(state.frame, change, state.game))
        return false;
    }
    for (auto& bytes : group->bytes)
      bytes = {};
  }
  if (next != opened->states.size())
    return false;
  to->AppendComplete(opened->last_frame);
  return true;
}
}  // namespace Rollback::LinkReplay::RecordedStates
