// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/LinkRepair.h"

#include <algorithm>
#include <bit>
#include <cstring>
#include <utility>

#include <xxh3.h>
#include <zstd.h>

#include "Common/Logging/Log.h"
#include "Core/Orca/Session/DirectLink.h"

namespace Rollback::LinkMatch
{
namespace
{
using namespace std::chrono_literals;
constexpr size_t BLOCK = 32 * 1024;
constexpr size_t CHUNK = 1100;
constexpr size_t MAX_TRANSFER = 1024 * 1024;
constexpr size_t MAX_PATCH = 8 * 1024 * 1024;
constexpr size_t HEADER = 3 + 2 * sizeof(u32);
static_assert(HEADER + CHUNK <= Orca::Net::DirectLink::MAX_PAYLOAD);
static_assert(std::endian::native == std::endian::little);

template <typename T>
void Append(std::string& out, T value)
{
  out.append(reinterpret_cast<const char*>(&value), sizeof(value));
}

template <typename T>
T Read(std::string_view bytes, size_t offset)
{
  T value;
  std::memcpy(&value, bytes.data() + offset, sizeof(value));
  return value;
}
}  // namespace

LinkRepair::LinkRepair(bool host, Send send, Capture capture, Finish finish)
    : m_host(host), m_send(std::move(send)), m_capture(std::move(capture)),
      m_finish(std::move(finish))
{
}

void LinkRepair::Mismatch(int frame, u64 local, u64 remote)
{
  if (m_mismatch >= 0 || frame <= m_last)
    return;
  ERROR_LOG_FMT(ROLLBACK, "Link: Desync at frame {}: {:016x} here, {:016x} there", frame, local,
                remote);
  pending = true;
  m_mismatch = frame;
  m_local = local;
}

// R, attempt, kind, index, size. Offers name a proposed boundary and repeat the
// original checksum in case the other direction's one-shot checksum was lost.
void LinkRepair::SendPacket(char kind, u32 index, std::string_view data)
{
  std::string packet{TAG, static_cast<char>(m_count + 1), kind};
  Append(packet, index);
  Append(packet, static_cast<u32>(kind == 'D' ? m_out.size() : data.size()));
  packet.append(data);
  m_send(packet);
}

void LinkRepair::Receive(std::string_view packet)
{
  if (packet.size() < HEADER || packet.front() != TAG)
    return;
  const int attempt = static_cast<u8>(packet[1]);
  const char kind = packet[2];
  const u32 index = Read<u32>(packet, 3);
  const u32 size = Read<u32>(packet, 7);
  packet.remove_prefix(HEADER);
  // A lost release must not strand the guest. Answer its repeated completion even
  // after the host has gone back to exchanging normal input packets.
  if (m_host && kind == 'C' && attempt == m_count && m_last >= 0 && index == u32(m_last))
  {
    std::string release{TAG, static_cast<char>(attempt), 'G'};
    Append(release, index);
    Append(release, 0u);
    m_send(release);
    return;
  }
  if (attempt != m_count + 1)
    return;
  if (kind == 'O' && packet.size() == 12 && index < Orca::Net::NEVER)
  {
    const u32 mismatch = Read<u32>(packet, 0);
    if (mismatch > index || int(mismatch) <= m_last || m_peer_proposal >= 0)
      return;
    m_peer_proposal = int(index);
    m_peer_mismatch = int(mismatch);
    m_peer_hash = Read<u64>(packet, 4);
    pending = true;
    return;
  }
  if (!pending)
    return;
  if (kind == 'F')
  {
    error = "The other game could not finish the repair";
    return;
  }
  // The guest can send its fingerprints immediately after its offer. Keep them
  // even if the host is still finishing a rollback to the agreed frame.
  if (m_blocks.empty() && !(m_host && kind == 'D'))
    return;
  const int target = std::max(m_proposal, m_peer_proposal);
  if (kind == 'C' && m_host && index == u32(target) && !m_out.empty() && packet.size() == 8 &&
      Read<u64>(packet, 0) == m_digest)
    m_done = true;
  if (kind == 'G' && !m_host && index == u32(target) && m_loaded)
    m_done = true;
  if (kind == 'A' && index < m_retry.size())
    m_retry[index] = Clock::time_point::max();
  if (kind != 'D' || !size || size > MAX_TRANSFER || index >= (size + CHUNK - 1) / CHUNK ||
      packet.size() != std::min(CHUNK, size - index * CHUNK))
    return;
  if (m_in.empty())
  {
    m_in.resize(size);
    m_missing = (size + CHUNK - 1) / CHUNK;
    m_received.resize(m_missing);
  }
  if (size != m_in.size())
    return;
  if (!m_received[index])
  {
    m_received[index] = true;
    --m_missing;
    std::memcpy(m_in.data() + index * CHUNK, packet.data(), packet.size());
  }
  SendPacket('A', index);
}

// A short burst fits the link's token bucket. Pace larger transfers and retry
// individual missing datagrams without blocking the session's input/stop pump.
void LinkRepair::Transmit(Clock::time_point now)
{
  if (m_out.empty() || now < m_next_send)
    return;
  const bool first = m_retry.empty();
  if (first)
    m_retry.resize((m_out.size() + CHUNK - 1) / CHUNK);
  int budget = first ? 24 : 1;
  for (size_t i = 0; i < m_retry.size(); ++i)
  {
    if (now < m_retry[i])
      continue;
    SendPacket('D', static_cast<u32>(i), std::string_view(m_out).substr(i * CHUNK, CHUNK));
    m_retry[i] = now + 120ms;
    m_next_send = now + 7ms;
    if (!--budget)
      break;
  }
}

void LinkRepair::Fingerprint()
{
  m_hashes.clear();
  for (const auto block : m_blocks)
    Append(m_hashes, XXH3_64bits(block.data(), block.size()));
  m_digest = XXH3_64bits(m_hashes.data(), m_hashes.size());
}

bool LinkRepair::MakePatch()
{
  if (m_in.size() != m_hashes.size())
    return false;
  std::string patch;
  Append(patch, m_digest);
  for (size_t i = 0; i < m_blocks.size(); ++i)
  {
    if (Read<u64>(m_hashes, i * 8) == Read<u64>(m_in, i * 8))
      continue;
    Append(patch, static_cast<u32>(i));
    patch.append(reinterpret_cast<const char*>(m_blocks[i].data()), m_blocks[i].size());
    if (patch.size() > MAX_PATCH)
      return false;
  }
  m_out.resize(MAX_TRANSFER);
  const size_t size = ZSTD_compress(m_out.data(), m_out.size(), patch.data(), patch.size(), 1);
  if (ZSTD_isError(size))
    return false;
  m_out.resize(size);
  return true;
}

bool LinkRepair::ApplyPatch()
{
  const auto size = ZSTD_getFrameContentSize(m_in.data(), m_in.size());
  if (size < 8 || size > MAX_PATCH)
    return false;
  std::string patch(size, '\0');
  if (ZSTD_decompress(patch.data(), size, m_in.data(), m_in.size()) != size)
    return false;
  const u64 expected = Read<u64>(patch, 0);
  std::string_view rest(patch);
  rest.remove_prefix(8);
  size_t next = 0;
  std::vector<std::pair<size_t, const char*>> changes;
  while (!rest.empty())
  {
    if (rest.size() < 4)
      return false;
    const u32 index = Read<u32>(rest, 0);
    rest.remove_prefix(4);
    if (index < next || index >= m_blocks.size() || rest.size() < m_blocks[index].size())
      return false;
    next = index + 1;
    changes.emplace_back(index, rest.data());
    const u64 hash = XXH3_64bits(rest.data(), m_blocks[index].size());
    std::memcpy(m_hashes.data() + index * sizeof(hash), &hash, sizeof(hash));
    rest.remove_prefix(m_blocks[index].size());
  }
  // The machine is held, so the unchanged block hashes are still current. Check the whole
  // candidate before writing any of it, including the temporary memory card.
  m_digest = XXH3_64bits(m_hashes.data(), m_hashes.size());
  if (m_digest != expected)
    return false;
  for (const auto& [index, data] : changes)
    std::memcpy(m_blocks[index].data(), data, m_blocks[index].size());
  return true;
}

LinkRepair::Action LinkRepair::Fail(std::string reason)
{
  error = std::move(reason);
  SendPacket('F');
  return Action::Failed;
}

LinkRepair::Action LinkRepair::Poll(int frame, int final, const std::map<int, u64>& checksums)
{
  return PollAt(frame, final, checksums, Clock::now());
}

LinkRepair::Action LinkRepair::PollAt(int frame, int final, const std::map<int, u64>& checksums,
                                      Clock::time_point now)
{
  if (!error.empty())
    return Action::Failed;
  if (m_start == Clock::time_point{})
    m_start = now;
  if (now - m_start >= 10s)
    return Fail("Timed out matching the games after a desync");
  if (m_mismatch < 0)
  {
    const auto mine = checksums.find(m_peer_mismatch);
    if (mine == checksums.end())
      return frame <= m_peer_mismatch ? Action::Advance : Action::Hold;
    if (mine->second == m_peer_hash)
      return Fail("The games disagreed about the desync");
    Mismatch(m_peer_mismatch, mine->second, m_peer_hash);
  }
  if (m_count >= 2 || (m_last >= 0 && m_mismatch - m_last < 600))
    return Fail("The games keep going out of sync");
  if (m_proposal < 0)
    m_proposal = frame;
  if (now >= m_next_offer)
  {
    std::string offer;
    Append(offer, static_cast<u32>(m_mismatch));
    Append(offer, m_local);
    SendPacket('O', m_proposal, offer);
    m_next_offer = now + 50ms;
  }
  if (m_peer_proposal < 0)
    return Action::Hold;
  const int target = std::max(m_proposal, m_peer_proposal);
  if (target - m_proposal > Orca::Net::MAX_FRAMES_AHEAD || frame > target)
    return Fail("Could not agree on a frame to match the games");
  if (frame < target)
    return Action::Advance;
  if (final != frame)
    return Action::Hold;
  if (m_blocks.empty())
  {
    for (auto region : m_capture())
    {
      while (!region.empty())
      {
        const size_t length = std::min(BLOCK, region.size());
        m_blocks.push_back(region.first(length));
        region = region.subspan(length);
      }
    }
    if (m_blocks.empty())
      return Fail("Could not read the game for repair");
    Fingerprint();
    if (!m_host)
      m_out = m_hashes;
  }
  if (!m_in.empty() && !m_missing)
  {
    if (m_host && m_out.empty() && !MakePatch())
      return Fail("The games differed too much to repair");
    if (!m_host && !m_loaded)
    {
      if (!ApplyPatch())
        return Fail("The game still differed after loading the host's state");
      m_loaded = true;
      m_next_send = {};
    }
  }
  if (m_loaded)
  {
    if (now >= m_next_send)
    {
      std::string digest;
      Append(digest, m_digest);
      SendPacket('C', frame, digest);
      m_next_send = now + 50ms;
    }
  }
  else
  {
    Transmit(now);
  }
  if (!m_done)
    return Action::Hold;
  if (m_host)
    SendPacket('G', frame);
  const int ms = static_cast<int>(
      std::chrono::duration_cast<std::chrono::milliseconds>(now - m_start).count());
  NOTICE_LOG_FMT(ROLLBACK, "Link: matched desync {} at frame {} in {} ms, state {:016x}, {} bytes",
                 m_mismatch, frame, ms, m_digest, m_host ? m_out.size() : m_in.size());
  m_finish(frame, ms);
  ++m_count;
  m_last = frame;
  m_proposal = m_peer_proposal = m_mismatch = -1;
  m_start = m_next_offer = m_next_send = {};
  m_blocks.clear();
  m_in.clear();
  m_out.clear();
  m_retry.clear();
  m_received.clear();
  m_loaded = m_done = pending = false;
  return Action::Restored;
}
}  // namespace Rollback::LinkMatch
