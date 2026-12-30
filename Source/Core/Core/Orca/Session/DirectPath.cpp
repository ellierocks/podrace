// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/DirectPath.h"

#include <algorithm>

namespace Orca::Net
{
namespace
{
using namespace std::chrono_literals;

constexpr size_t RTT_SAMPLES_KEPT = 16;
// A report: the two counts, then (from Podrace 0.6.1 on) the share of the peer's game packets this
// side lost over the last LOSS_WINDOW, in permille (0xffff: not measured yet), all big-endian.
// Older games read only the counts.
constexpr size_t REPORT_SIZE = 16;
constexpr size_t REPORT_LOSS_SIZE = REPORT_SIZE + 2;
constexpr u16 LOSS_UNKNOWN = 0xffff;
// Loss is measured over at least this long and this many of the peer's packets.
constexpr auto LOSS_WINDOW = 2s;
constexpr u64 LOSS_MIN_PACKETS = 20;

std::atomic<u64> s_serial{0};
}  // namespace

DirectPath::DirectPath() : serial(++s_serial)
{
}

bool DirectPath::TakeToken(Clock::time_point now)
{
  if (tokens_at)
  {
    const double seconds = std::chrono::duration<double>(now - *tokens_at).count();
    tokens = std::min(FLOOD_BURST, tokens + std::max(0.0, seconds) * FLOOD_RATE);
  }
  tokens_at = now;
  if (tokens < 1)
    return false;
  tokens -= 1;
  return true;
}

bool DirectPath::Selected() const
{
  const int s = state.load();
  return s == JUICE_STATE_CONNECTED || s == JUICE_STATE_COMPLETED;
}

std::optional<std::vector<u8>> DirectPath::Seal(u8 kind, std::string_view payload)
{
  std::lock_guard lock(m);
  if (!keyed)
    return std::nullopt;
  const Clock::time_point now = Clock::now();
  DirectCrypto::Header header;
  header.kind = kind;
  header.generation = generation;
  header.counter = ++tx_counter;
  if (echo_counter > 0)
  {
    const auto held = std::chrono::duration_cast<std::chrono::microseconds>(now - echo_at);
    header.echo = static_cast<u32>(echo_counter);
    header.hold = static_cast<u16>(std::clamp<s64>(held.count() / 100, 0, 0xFFFF));
  }
  std::vector<u8> out = tx_cipher.Seal(header, payload);
  if (out.empty())
    return std::nullopt;
  sent_at[header.counter % SENT_RING] = {header.counter, now};
  last_tx = now;
  ++sent;
  packets_sent += kind == KIND_PACKET;
  return out;
}

std::optional<std::string> DirectPath::Open(const u8* data, size_t size, u8* kind)
{
  DirectCrypto::Header header;
  if (!DirectCrypto::PeekHeader(data, size, &header))
    return std::nullopt;
  std::lock_guard lock(m);
  // Keys not in yet (the answer is still travelling through the launchers while the peer's checks
  // already succeeded): nothing to open, and nothing wrong.
  if (!keyed)
    return std::nullopt;
  if (header.generation != generation)
  {
    ++auth_drops;
    return std::nullopt;
  }
  if (!replay.Fresh(header.counter))
  {
    ++replays;
    return std::nullopt;
  }
  auto payload = rx_cipher.Open(data, size, header);
  if (!payload)
  {
    ++auth_drops;
    return std::nullopt;
  }
  replay.Take(header.counter);
  *kind = header.kind;
  const Clock::time_point now = Clock::now();
  if (header.counter > echo_counter)
  {
    echo_counter = header.counter;
    echo_at = now;
  }
  // Our datagram the peer last received, and how long it held it, give the round trip.
  if (header.echo != 0 && header.echo != last_echo_used)
  {
    last_echo_used = header.echo;
    const auto& [sent_counter, sent_time] = sent_at[header.echo % SENT_RING];
    if (static_cast<u32>(sent_counter) == header.echo && sent_counter != 0)
    {
      const s64 rtt =
          std::chrono::duration_cast<std::chrono::microseconds>(now - sent_time).count() -
          s64{header.hold} * 100;
      if (rtt >= 0 && rtt < 10'000'000)
      {
        rtt_us.push_back(static_cast<int>(rtt));
        if (rtt_us.size() > RTT_SAMPLES_KEPT)
          rtt_us.pop_front();
      }
    }
  }
  last_rx = now;
  ++received;
  if (header.kind == KIND_PACKET)
  {
    ++packets_received;
  }
  else if (header.kind == KIND_KEEPALIVE && payload->size() >= REPORT_SIZE)
  {
    // A report: what the peer sent and received, big-endian.
    u64 counts[2] = {};
    for (size_t i = 0; i < REPORT_SIZE; ++i)
      counts[i / 8] = counts[i / 8] << 8 | static_cast<u8>((*payload)[i]);
    peer_sent = counts[0];
    peer_received = counts[1];
    if (payload->size() >= REPORT_LOSS_SIZE)
    {
      const u16 out = static_cast<u16>(static_cast<u8>((*payload)[REPORT_SIZE]) << 8 |
                                       static_cast<u8>((*payload)[REPORT_SIZE + 1]));
      loss_out_permille = out == LOSS_UNKNOWN ? -1 : std::min<int>(out, 1000);
    }
    MeasureLossIn(now);
  }
  return payload;
}

std::string DirectPath::Report()
{
  std::string report(REPORT_LOSS_SIZE, '\0');
  std::lock_guard lock(m);
  const u64 counts[2] = {packets_sent, packets_received};
  for (size_t i = 0; i < REPORT_SIZE; ++i)
    report[i] = static_cast<char>(counts[i / 8] >> (56 - 8 * (i % 8)));
  const u16 loss = loss_in_permille < 0 ? LOSS_UNKNOWN : static_cast<u16>(loss_in_permille);
  report[REPORT_SIZE] = static_cast<char>(loss >> 8);
  report[REPORT_SIZE + 1] = static_cast<char>(loss & 0xff);
  return report;
}

// Under m. At each report: over the last LOSS_WINDOW, the share of what the peer says it sent that
// never arrived here. Packets the peer sent before its report travel ahead of it, so the two counts
// line up.
void DirectPath::MeasureLossIn(Clock::time_point now)
{
  if (!peer_sent)
    return;
  if (!loss_window_at || *peer_sent < loss_window_sent || packets_received < loss_window_received)
  {
    loss_window_at = now;
    loss_window_sent = *peer_sent;
    loss_window_received = packets_received;
    return;
  }
  const u64 sent_now = *peer_sent - loss_window_sent;
  if (now - *loss_window_at < LOSS_WINDOW || sent_now < LOSS_MIN_PACKETS)
    return;
  const u64 arrived = std::min(packets_received - loss_window_received, sent_now);
  loss_in_permille = static_cast<int>((sent_now - arrived) * 1000 / sent_now);
  loss_window_at = now;
  loss_window_sent = *peer_sent;
  loss_window_received = packets_received;
}

int DirectPath::MedianRttMs() const
{
  if (rtt_us.empty())
    return -1;
  std::vector<int> sorted(rtt_us.begin(), rtt_us.end());
  std::nth_element(sorted.begin(), sorted.begin() + (sorted.size() - 1) / 2, sorted.end());
  return (sorted[(sorted.size() - 1) / 2] + 500) / 1000;
}
}  // namespace Orca::Net
