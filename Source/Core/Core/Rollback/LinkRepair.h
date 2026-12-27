// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <chrono>
#include <functional>
#include <map>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "Core/Orca/Session/Session.h"

namespace Rollback::LinkMatch
{
// All calls on the CPU thread. The only writable destinations are fixed-size areas of
// console memory supplied locally, never a peer's serialized Dolphin objects.
class LinkRepair final : public Orca::Net::ChecksumRepair
{
public:
  using Clock = std::chrono::steady_clock;
  using Memory = std::vector<std::span<u8>>;
  using Send = std::function<void(const std::string&)>;
  using Capture = std::function<Memory()>;
  using Finish = std::function<void(int frame, int elapsed_ms)>;

  LinkRepair(bool host, Send send, Capture capture, Finish finish);
  void Mismatch(int frame, u64 local, u64 remote) override;
  Action Poll(int frame, int final, const std::map<int, u64>& checksums) override;
  Action PollAt(int frame, int final, const std::map<int, u64>& checksums, Clock::time_point now);
  void Receive(std::string_view packet);
  static constexpr char TAG = 'R';

private:
  void SendPacket(char kind, u32 index = 0, std::string_view data = {});
  void Transmit(Clock::time_point now);
  void Fingerprint();
  bool MakePatch();
  bool ApplyPatch();
  Action Fail(std::string reason);

  const bool m_host;
  Send m_send;
  Capture m_capture;
  Finish m_finish;
  int m_count = 0;
  int m_last = -1;
  int m_mismatch = -1;
  u64 m_local = 0;
  int m_proposal = -1;
  int m_peer_proposal = -1;
  int m_peer_mismatch = -1;
  u64 m_peer_hash = 0;
  Clock::time_point m_start{}, m_next_offer{}, m_next_send{};
  Memory m_blocks;
  std::string m_hashes;
  u64 m_digest = 0;
  std::string m_out, m_in;
  std::vector<Clock::time_point> m_retry;
  std::vector<bool> m_received;
  size_t m_missing = 0;
  bool m_loaded = false;
  bool m_done = false;
};
}  // namespace Rollback::LinkMatch
