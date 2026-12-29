// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/VideoExport.h"

#include <array>
#include <atomic>
#include <cstdio>
#include <deque>
#include <mutex>
#include <optional>
#include <span>
#include <vector>

#include <SFML/Network/IpAddress.hpp>
#include <SFML/Network/TcpSocket.hpp>

#include "AudioCommon/Mixer.h"
#include "Common/Logging/Log.h"
#include "Common/Swap.h"
#include "Core/Core.h"
#include "Core/CoreTiming.h"
#include "Core/HW/SystemTimers.h"
#include "Core/HW/VideoInterface.h"
#include "Core/Orca/Profile.h"
#include "Core/Rollback/Nv12.h"
#include "Core/System.h"

namespace Rollback::VideoExport
{
namespace
{
constexpr u32 VERSION = 3;
constexpr u8 PICTURE = 1;
constexpr u8 NV12 = 2;
constexpr u8 SOUND = 2;
constexpr u8 END = 3;
constexpr std::size_t SOUND_BLOCK = 512;

struct Wish
{
  u16 port = 0;
  Size size;
};

const std::optional<Wish>& TheWish()
{
  static const std::optional<Wish> s_wish = []() -> std::optional<Wish> {
    unsigned port = 0;
    Wish wish;
    if (std::sscanf(Orca::GetEnv("PODRACE_VIDEO").c_str(), "%u:%dx%d", &port, &wish.size.width,
                    &wish.size.height) != 3 ||
        port == 0 || port > 0xffff || wish.size.width < 16 || wish.size.height < 16 ||
        wish.size.width > 16384 || wish.size.height > 16384)
    {
      return std::nullopt;
    }
    wish.port = static_cast<u16>(port);
    return wish;
  }();
  return s_wish;
}

// Sounds of one stream that follow each other.
struct Pending
{
  std::vector<s16> samples;
  u32 divisor = 0;
  u64 ticks = 0;
};

std::atomic<bool> s_active{false};
std::array<Pending, 2> s_pending;
// What each stream played last before the video began, a tenth of a second or so.
std::array<std::deque<Pending>, 2> s_early;
constexpr std::size_t EARLY_SAMPLES = 8192;
// Where the pictures stop, if the game plays on a little after them. 0: where it ends.
std::atomic<u64> s_quiet_ticks{0};
// The socket's, as pictures and sounds come from different threads.
std::mutex s_mutex;
std::optional<sf::TcpSocket> s_socket;

void Put(std::vector<u8>* out, const void* data, std::size_t size)
{
  const u8* const bytes = static_cast<const u8*>(data);
  out->insert(out->end(), bytes, bytes + size);
}

// With s_mutex. The launcher going away ends the video, and so the game.
void Send(std::span<const u8> bytes)
{
  if (!s_socket || s_socket->send(bytes.data(), bytes.size()) == sf::Socket::Status::Done)
    return;
  ERROR_LOG_FMT(ROLLBACK, "Video: the launcher stopped listening");
  s_active.store(false);
  s_socket.reset();
  Core::QueueHostJob([](Core::System& system) { Core::Stop(system); });
}

u64 Nanoseconds(u64 ticks)
{
  const u64 per_second = Core::System::GetInstance().GetSystemTimers().GetTicksPerSecond();
  return ticks / per_second * 1'000'000'000 + ticks % per_second * 1'000'000'000 / per_second;
}

std::vector<u8> Head(u8 kind, u8 stream, std::size_t payload, u64 ticks)
{
  const u64 ns = Nanoseconds(ticks);
  const u32 size = static_cast<u32>(payload);
  std::vector<u8> head{kind, stream, 0, 0};
  Put(&head, &size, sizeof(size));
  Put(&head, &ns, sizeof(ns));
  return head;
}

void SendSound(int stream)
{
  Pending& p = s_pending[stream];
  if (p.samples.empty())
    return;
  const std::array<u32, 2> rate{static_cast<u32>(Mixer::FIXED_SAMPLE_RATE_DIVIDEND), p.divisor};
  const std::size_t bytes = p.samples.size() * sizeof(s16);
  std::vector<u8> record =
      Head(SOUND, static_cast<u8>(stream), sizeof(rate) + bytes, p.ticks);
  Put(&record, rate.data(), sizeof(rate));
  Put(&record, p.samples.data(), bytes);
  p.samples.clear();
  std::lock_guard lock(s_mutex);
  Send(record);
}
}  // namespace

bool Wanted()
{
  return TheWish().has_value();
}

bool Active()
{
  return s_active.load(std::memory_order_acquire);
}

Size PictureSize()
{
  return TheWish() ? TheWish()->size : Size{};
}

void Begin(u64 ticks)
{
  if (!Wanted() || Active())
    return;
  std::lock_guard lock(s_mutex);
  s_socket.emplace();
  if (s_socket->connect(sf::IpAddress::LocalHost, TheWish()->port, sf::seconds(10)) !=
      sf::Socket::Status::Done)
  {
    ERROR_LOG_FMT(ROLLBACK, "Video: no launcher at port {}", TheWish()->port);
    s_socket.reset();
    Core::QueueHostJob([](Core::System& system) { Core::Stop(system); });
    return;
  }
  // A picture for each field, so that many a second.
  const auto& vi = Core::System::GetInstance().GetVideoInterface();
  const std::array<u32, 2> rate{vi.GetTargetRefreshRateNumerator(),
                                vi.GetTargetRefreshRateDenominator()};
  const u64 begins = Nanoseconds(ticks);
  std::vector<u8> hello{'P', 'O', 'D', 'V'};
  Put(&hello, &VERSION, sizeof(VERSION));
  Put(&hello, rate.data(), sizeof(rate));
  Put(&hello, &begins, sizeof(begins));
  Send(hello);
  // Then what played just before, as far back as it has no gap: the launcher brings the sound to
  // another rate, and its first samples depend on these.
  const u64 per_second = Core::System::GetInstance().GetSystemTimers().GetTicksPerSecond();
  for (std::size_t stream = 0; stream < s_early.size(); ++stream)
  {
    std::deque<Pending>& early = s_early[stream];
    std::size_t first = early.size();
    while (first > 0)
    {
      const Pending& before = early[first - 1];
      if (first < early.size())
      {
        const Pending& after = early[first];
        const u64 lasts = before.samples.size() / 2 * per_second * before.divisor /
                          Mixer::FIXED_SAMPLE_RATE_DIVIDEND;
        const u64 between = after.ticks - before.ticks;
        if (before.divisor != after.divisor || between + 1000 < lasts || between > lasts + 1000)
          break;
      }
      --first;
    }
    Pending& p = s_pending[stream];
    p.samples.clear();
    for (std::size_t i = first; i < early.size(); ++i)
    {
      if (i == first)
        p.divisor = early[i].divisor, p.ticks = early[i].ticks;
      p.samples.insert(p.samples.end(), early[i].samples.begin(), early[i].samples.end());
    }
    early.clear();
  }
  s_active.store(true, std::memory_order_release);
  NOTICE_LOG_FMT(ROLLBACK, "Video: began at tick {}", ticks);
}

void Quiet(u64 ticks)
{
  if (Active() && s_quiet_ticks.load() == 0)
    s_quiet_ticks.store(ticks);
}

void End(u64 ticks, bool whole)
{
  if (!s_active.exchange(false))
    return;
  SendSound(0);
  SendSound(1);
  std::lock_guard lock(s_mutex);
  const u64 quiet = s_quiet_ticks.load();
  Send(Head(END, whole ? 0 : 1, 0, quiet ? quiet : ticks));
  s_socket.reset();
}

void Picture(const u8* rgba, int width, int height, int stride, u64 ticks)
{
  if (const u64 quiet = s_quiet_ticks.load(); quiet && ticks >= quiet)
    return;
  // NV12 has a sample of colour for every four pixels.
  width &= ~1;
  height &= ~1;
  // Only the frame dumper's thread comes here.
  static std::vector<u8> s_nv12;
  s_nv12.resize(static_cast<std::size_t>(width) * height * 3 / 2);
  Nv12::From(rgba, stride, width, height, 0, 2, s_nv12.data());
  const std::array<u32, 2> size{static_cast<u32>(width), static_cast<u32>(height)};
  std::vector<u8> head = Head(PICTURE, NV12, sizeof(size) + s_nv12.size(), ticks);
  Put(&head, size.data(), sizeof(size));
  std::lock_guard lock(s_mutex);
  Send(head);
  Send(s_nv12);
}

void Sound(int stream, const s16* samples, std::size_t count, u32 rate_divisor, int left_volume,
           int right_volume)
{
  if (!Wanted())
    return;
  const auto add = [&](Pending* to) {
    for (std::size_t i = 0; i < count; ++i)
    {
      const auto sample = [&](std::size_t at, int volume) {
        return static_cast<s16>(static_cast<s16>(Common::swap16(static_cast<u16>(samples[at]))) *
                                volume / 256);
      };
      to->samples.push_back(sample(i * 2 + 1, left_volume));
      to->samples.push_back(sample(i * 2, right_volume));
    }
  };
  if (!Active())
  {
    // Before the video, or after it. Before it, Begin sends the last of these.
    std::deque<Pending>& early = s_early[stream];
    early.emplace_back();
    early.back().divisor = rate_divisor;
    early.back().ticks = Core::System::GetInstance().GetCoreTiming().GetTicks();
    add(&early.back());
    std::size_t kept = 0;
    for (const Pending& one : early)
      kept += one.samples.size();
    for (; kept > EARLY_SAMPLES * 2 && early.size() > 1; early.pop_front())
      kept -= early.front().samples.size();
    return;
  }
  Pending& p = s_pending[stream];
  if (p.divisor != rate_divisor)
    SendSound(stream);
  if (p.samples.empty())
  {
    p.divisor = rate_divisor;
    p.ticks = Core::System::GetInstance().GetCoreTiming().GetTicks();
  }
  add(&p);
  if (p.samples.size() >= SOUND_BLOCK * 2)
    SendSound(stream);
  // The other one may have stopped with a part of a block left. It mustn't wait for more.
  Pending& other = s_pending[1 - stream];
  const u64 now = Core::System::GetInstance().GetCoreTiming().GetTicks();
  if (!other.samples.empty() &&
      now - other.ticks > Core::System::GetInstance().GetSystemTimers().GetTicksPerSecond() / 20)
  {
    SendSound(1 - stream);
  }
}
}  // namespace Rollback::VideoExport
