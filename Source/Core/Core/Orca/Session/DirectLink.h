// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <chrono>
#include <memory>
#include <optional>
#include <string>
#include <vector>

#include <picojson.h>

#include "Common/CommonTypes.h"

// The direct link between the two players: one UDP path, so inputs go straight to the other
// machine.
//
// Like Slippi, the data path is plain UDP with inputs repeated until acknowledged. Podrace connects
// with ICE (libjuice): host candidates on every interface, the public address from STUN, and a TURN
// server as a last resort when one is set up. Signalling rides the launchers' room as messages.
// Every datagram is sealed with ChaCha20-Poly1305 under keys both players contribute to. A link
// that fails is rebuilt on its own.
//
// DirectPath is one built path, DirectCrypto its keys and datagrams, IceCandidates the addresses it
// may use, and IceHost what libjuice needs from this machine.
namespace Orca::Net
{
// One STUN server and one TURN server over UDP.
struct IceConfig
{
  std::string stun_host = "stun.cloudflare.com";
  u16 stun_port = 3478;
  // Empty: no TURN.
  std::string turn_host;
  u16 turn_port = 3478;
  std::string turn_user;
  std::string turn_pass;
  bool operator==(const IceConfig&) const = default;
};

// How the other player's inputs reach this machine.
enum class LinkKind
{
  None = 0,    // the link isn't up
  Direct = 1,  // a direct path (host, server- or peer-reflexive candidates)
  Turn = 2,    // a direct link through a TURN server
};

struct DirectStats
{
  LinkKind kind = LinkKind::None;
  // Median of recent round trips measured on the link's own datagrams (-1: none yet).
  int rtt_ms = -1;
  int rtt_samples = 0;
  // Candidate types of the selected pair, local/remote ("host/host"; "" until selected), and its
  // address family ("IPv4", "IPv6"; "" until selected).
  std::string pair;
  std::string family;
  // Whether links leave IPv6 out, after one over IPv6 lost the game's packets.
  bool v4_only = false;
  std::string test_local_address;
  int generation = 0;
  u64 sent = 0;
  u64 received = 0;
  // Datagrams that failed authentication or were replays, plus authentic packets dropped for
  // arriving faster than an honest peer sends.
  u64 auth_drops = 0;
  u64 replays = 0;
  u64 floods = 0;
  // The game's packets on this link: sent and received here, and the counts the peer last reported
  // (0 before its first report).
  u64 packets_sent = 0;
  u64 packets_received = 0;
  u64 peer_sent = 0;
  u64 peer_received = 0;
  // One-way loss of the game's packets over the last two seconds or so, in permille (-1: not
  // measured yet): the peer's packets lost on the way here, and this side's lost on the way there
  // (as the peer measured it; -1 with a peer from before Podrace 0.6.1).
  int loss_in_permille = -1;
  int loss_out_permille = -1;
  // The longest a send took on the caller's thread, in microseconds.
  int max_send_us = 0;
  // Links built, and the latest reason ("new", "failed", "silent", "upgrade", ...).
  int builds = 0;
  std::string reason;
};

struct DirectOptions
{
  // Both players' connection ids and the room, all bound into the link keys. The lower id offers;
  // the other answers.
  std::string me;
  std::string peer;
  std::string room;
  IceConfig ice;

  // Test knobs (ORCA_DIRECT_*): use only relay candidates ("turn") or no host candidates ("srflx");
  // also offer loopback candidates (two games on one machine); drop a percentage of sent datagrams;
  // start with every datagram dropped (as `Test("off")`).
  std::string force;
  bool loopback = false;
  // Tests only: rank the IPv6 loopback candidate first.
  bool loopback_v6_first = false;
  int loss_percent = 0;
  bool blocked = false;
  // ORCA_TEST_NET_DELAY_MS / ORCA_TEST_NET_JITTER_MS, every datagram waits
  // this long (plus 0..jitter) on the way out and again on the way in.
  std::optional<int> net_delay_ms;
  int net_jitter_ms = 0;
};

// Options from the environment.
DirectOptions DirectOptionsFromEnv();

class DirectLink
{
public:
  DirectLink();
  ~DirectLink();
  DirectLink(const DirectLink&) = delete;
  DirectLink& operator=(const DirectLink&) = delete;

  // Starts the link thread and the first link. It binds a throwaway UDP socket at once, so a
  // firewall prompt (Windows Defender Firewall) appears now, before the game starts. False when the
  // thread is already started.
  bool Start(DirectOptions options);
  // A signalling message (`dl`, `dlc`, `dlr`) from the other player.
  void OnSignal(const picojson::object& message);
  // Messages to send to the other player through the launchers.
  std::vector<picojson::object> TakeSignals();

  // Sends on the link if it is open, immediately on the caller's thread. At most MAX_PAYLOAD bytes.
  void Send(const std::string& payload);
  // Packets received since the last call.
  std::vector<std::string> Receive();
  // Sleeps until at least one packet is queued in Receive(), Stop() is called, or `timeout`
  // elapses. Returns true if a packet is waiting.
  bool WaitForPacket(std::chrono::microseconds timeout);
  // How the link is doing.
  DirectStats Stats() const;
  // Tests: "off", "in" or "out" drops all, incoming or outgoing datagrams and "on" none;
  // "rebuild" builds a new link now; "blackhole" loses the game's packets on the current one.
  void Test(const std::string& command);
  // Closes the link and stops the thread (the destructor does too). Send and Receive do nothing
  // afterwards.
  void Stop();

  // At most 1200 bytes on the wire: IPv6's minimum MTU of 1280 less IP, UDP and TURN channel
  // headers. The payload limit subtracts the header and tag.
  static constexpr size_t MAX_DATAGRAM = 1200;
  static constexpr size_t HEADER_SIZE = 18;
  static constexpr size_t TAG_SIZE = 16;
  static constexpr size_t MAX_PAYLOAD = MAX_DATAGRAM - HEADER_SIZE - TAG_SIZE;

  struct Impl;

private:
  std::unique_ptr<Impl> m_impl;
};

}  // namespace Orca::Net
