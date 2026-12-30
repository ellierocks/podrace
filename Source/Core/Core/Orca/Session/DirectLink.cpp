// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/DirectLink.h"

#include <algorithm>
#include <atomic>
#include <condition_variable>
#include <cstdlib>
#include <deque>
#include <map>
#include <mutex>
#include <thread>

#include <fmt/format.h>
#include <juice/juice.h>

#include "Common/Logging/Log.h"
#include "Common/Random.h"
#include "Common/SocketContext.h"
#include "Core/Orca/Profile.h"
#include "Core/Orca/Session/DirectPath.h"
#include "Core/Orca/Session/IceCandidates.h"
#include "Core/Orca/Session/IceHost.h"

namespace Orca::Net
{
namespace
{
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

// DSCP EF (46) in the traffic-class byte, as Slippi marks its socket (IP_TOS 0xB8), so Wi-Fi puts
// it in the voice queue.
constexpr int TOS_EXPEDITED = 0xB8;

// A link is up while an authenticated datagram arrived this recently. Idle links send keepalives,
// so an up link never looks down between inputs.
constexpr auto UP_WINDOW = 500ms;
constexpr auto KEEPALIVE_EVERY = 200ms;
// Probe RTT quickly right after ICE selects a pair so Auto input delay starts from a measured link.
constexpr auto INITIAL_RTT_PROBE_EVERY = 25ms;
constexpr size_t INITIAL_RTT_SAMPLES = 3;
// Rebuild rules. libjuice never re-nominates once it picks a pair and only fails one after 30 s
// without consent, so Orca rebuilds when: an offer gets no answer in time; there is no path after
// both descriptions; a link that was up goes quiet (a changed interface, an expired NAT mapping);
// or, once, a relayed or reflexive pair connects two machines on one LAN (OneLan). Backoff between
// failure rebuilds: 2, 4, 8, 10 s, reset after 30 s up.
constexpr auto ANSWER_TIMEOUT = 5s;
constexpr auto CONNECT_TIMEOUT = 10s;
constexpr auto SILENT_LIMIT = 3s;
constexpr auto UPGRADE_AFTER = 10s;
constexpr auto STABLE_AFTER = 30s;
// Every link reports how many packets it sent and received this often (in a keepalive), so a link
// whose small datagrams arrive while the game's packets don't (an MTU black hole, a tunnel that
// mangles them) is seen: over NO_DATA_WINDOW, the peer said it sent at least NO_DATA_MIN_SENT and
// fewer than a tenth arrived. Then it falls back: IPv4 only if it ran over IPv6, else TURN.
constexpr auto REPORT_EVERY = 500ms;
constexpr auto NO_DATA_WINDOW = 3s;
constexpr u64 NO_DATA_MIN_SENT = 30;
constexpr int FIRST_BACKOFF_S = 2;
// Rebuilds back off to every 10 s at most, so a link lost mid-run gets several tries within
// LinkMatch's minute of waiting.
constexpr int MAX_BACKOFF_S = 10;
// How often at most to answer an offer refused for an old generation with this side's (`dlr`).
constexpr auto REFUSAL_ANSWER_GAP = 1s;
// Candidates go out in batches at most this often (the room server limits messages).
constexpr auto TRICKLE_EVERY = 100ms;
constexpr size_t MAX_CANDIDATES_IN_MESSAGE = 16;
constexpr size_t MAX_REMOTE_CANDIDATES = 32;
constexpr size_t MAX_DESCRIPTION = 4096;
constexpr size_t MAX_INBOX = 1024;

std::string Hex(const u8* data, size_t size)
{
  static constexpr char digits[] = "0123456789abcdef";
  std::string out;
  out.reserve(size * 2);
  for (size_t i = 0; i < size; ++i)
  {
    out += digits[data[i] >> 4];
    out += digits[data[i] & 15];
  }
  return out;
}

bool FromHex(std::string_view hex, u8* out, size_t size)
{
  if (hex.size() != size * 2)
    return false;
  const auto digit = [](char c) {
    return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
  };
  for (size_t i = 0; i < size; ++i)
  {
    const int high = digit(hex[2 * i]), low = digit(hex[2 * i + 1]);
    if (high < 0 || low < 0)
      return false;
    out[i] = static_cast<u8>(high << 4 | low);
  }
  return true;
}

std::string Str(const picojson::object& o, const std::string& key)
{
  const auto it = o.find(key);
  return it != o.end() && it->second.is<std::string>() ? it->second.get<std::string>() : "";
}

std::optional<int> Int(const picojson::object& o, const std::string& key, int lo, int hi)
{
  const auto it = o.find(key);
  if (it == o.end() || !it->second.is<double>())
    return std::nullopt;
  const double v = it->second.get<double>();
  if (!(v >= lo && v <= hi) || v != static_cast<double>(static_cast<int>(v)))
    return std::nullopt;
  return static_cast<int>(v);
}
}  // namespace

DirectOptions DirectOptionsFromEnv()
{
  DirectOptions options;
  options.force = GetEnv("ORCA_DIRECT_FORCE");
  if (options.force != "turn" && options.force != "srflx")
    options.force.clear();
  options.loopback = GetEnv("ORCA_DIRECT_LOOPBACK") == "1";
  options.loss_percent = std::clamp(std::atoi(GetEnv("ORCA_DIRECT_LOSS").c_str()), 0, 100);
  options.blocked = GetEnv("ORCA_DIRECT_BLOCK") == "1";
  options.net_delay_ms = TestNetDelayMs();
  options.net_jitter_ms = TestNetJitterMs();
  return options;
}

struct DirectLink::Impl
{
  // The other player and the signalling with them; link thread only.
  struct Peer
  {
    // This side has the lower connection id, so it offers.
    bool low = false;
    u16 generation = 0;
    std::shared_ptr<DirectPath> link;
    DirectCrypto::Key my_half{};
    bool answered = false;  // both descriptions are in
    std::vector<std::string> early_candidates;
    bool early_done = false;
    size_t remote_candidates = 0;
    std::vector<std::string> my_hosts, their_hosts;
    // Public addresses seen by STUN (server-reflexive candidates): machines behind one NAT share
    // one.
    std::vector<std::string> my_srflx, their_srflx;
    // Candidates to trickle, and whether gathering is done (sent with the last batch).
    std::vector<std::string> trickle;
    bool trickle_done = false;
    Clock::time_point last_trickle{};
    Clock::time_point started_at{}, built_at{}, answered_at{};
    std::optional<Clock::time_point> connected_at, up_since;
    std::string pair;
    // The selected pair's address family ("IPv4", "IPv6"; "" until selected).
    std::string family;
    bool turn = false;
    // Whether this pair's links leave IPv6 out: set once one over IPv6 lost the game's packets or
    // went quiet. Either side may set it (an offer's or `dlr`'s "f"); never cleared.
    bool v4_only = false;
    // When this side last sent a report on the link, and the counts the no-data check started from.
    Clock::time_point last_report{};
    std::optional<Clock::time_point> data_check_at;
    u64 check_peer_sent = 0, check_received = 0;
    // Whether this pair's links use the TURN server. Set once a link to this peer never
    // came up; the answering side follows the offer, the offering side follows `dlr` "t" requests,
    // and an upgrade clears it.
    bool with_turn = false;
    bool was_up = false;
    // This link was up at some point (a link that never came up isn't "silent").
    bool ever_up = false;
    bool upgrade_tried = false;
    Clock::time_point next_rebuild{};
    int backoff_s = FIRST_BACKOFF_S;
    int builds = 0;
    std::string reason;
    // Offering side: a build to start once the last is half a second old (the answering side said
    // it holds a newer generation).
    std::string pending_build;
    // Answering side: when it last answered a refused offer with its generation.
    Clock::time_point refusal_answered_at{};
  };

  struct Command
  {
    // A signalling message, or a test command when `test` is set.
    picojson::object message;
    std::string test;
  };

  struct Event
  {
    enum class Kind
    {
      State,
      Candidate,
      GatheringDone,
    } kind;
    u64 serial;
    int state = 0;
    std::string candidate;
  };

  // A datagram held by a test delay: on the way out, or on the way in before it is opened, so the
  // measured round trip includes the delay both ways.
  struct Held
  {
    Clock::time_point due;
    std::shared_ptr<DirectPath> link;
    std::vector<u8> datagram;
  };

  // Keeps Winsock up for the link thread's name lookups (no-op elsewhere).
  Common::SocketContext socket_context;
  DirectOptions options;
  std::thread thread;
  std::atomic<bool> started{false};
  std::atomic<bool> stopping{false};

  // Lock order (never hold one while taking another except as listed): send_mutex, then a link's m;
  // libjuice's own lock (held around its callbacks, taken by a send through TURN), then a link's m,
  // inbox_mutex or cmd_mutex. Nothing waits on send_mutex while holding cmd_mutex.
  //
  // Commands in, signals out, and the link thread's wake-up (under cmd_mutex).
  std::mutex cmd_mutex;
  std::condition_variable wake;
  std::deque<Command> commands;
  std::deque<Event> events;
  std::vector<picojson::object> signals;
  DirectStats stats;

  // The path datagrams go out on (under send_mutex), and datagrams held by a test delay.
  std::mutex send_mutex;
  std::shared_ptr<DirectPath> sending;
  std::deque<Held> held_out;
  bool stopped = false;
  u32 jitter_count = 0;

  // Received packets (under inbox_mutex).
  std::mutex inbox_mutex;
  std::condition_variable inbox_cv;
  std::deque<std::string> inbox;
  std::deque<Held> held_in;
  u32 inbound_jitter_count = 0;

  std::atomic<bool> block_in{false}, block_out{false};
  std::atomic<u32> loss_state{0x9e3779b9};

  // Owned by the link thread.
  Peer peer;
  std::map<std::string, std::pair<std::string, Clock::time_point>> resolved;

  ~Impl() { Stop(); }

  // ---- Any thread ----

  void Post(Command command)
  {
    {
      std::lock_guard lock(cmd_mutex);
      if (commands.size() < 4096)
        commands.push_back(std::move(command));
    }
    wake.notify_all();
  }

  void Stop()
  {
    if (stopping.exchange(true))
    {
      if (thread.joinable() && thread.get_id() != std::this_thread::get_id())
        thread.join();
      return;
    }
    wake.notify_all();
    inbox_cv.notify_all();
    if (thread.joinable())
      thread.join();
    // The thread destroyed its links on the way out (or never started).
    std::lock_guard lock(send_mutex);
    stopped = true;
    sending.reset();
    held_out.clear();
  }

  Clock::time_point Hold(u32* count)
  {
    const int jitter = options.net_jitter_ms;
    const u32 extra = jitter > 0 ? (++*count * 2654435761u) % static_cast<u32>(jitter + 1) : 0;
    return Clock::now() + std::chrono::milliseconds(*options.net_delay_ms + static_cast<int>(extra));
  }

  bool Lose()
  {
    if (options.loss_percent <= 0)
      return false;
    // xorshift: cheap, lock-free, good enough to drop a share of datagrams.
    u32 x = loss_state.load();
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    loss_state.store(x);
    return static_cast<int>(x % 100) < options.loss_percent;
  }

  void SendOn(DirectPath& link, const std::vector<u8>& datagram)
  {
    // Under send_mutex, so the agent is alive.
    if (!link.agent)
      return;
#ifdef _WIN32
    // libjuice can't mark traffic on Windows (that would need qWAVE, as Slippi uses).
    juice_send(link.agent, reinterpret_cast<const char*>(datagram.data()), datagram.size());
#else
    juice_send_diffserv(link.agent, reinterpret_cast<const char*>(datagram.data()),
                        datagram.size(), TOS_EXPEDITED);
#endif
  }

  // On the current path, or not at all when `only` is set and is no longer it.
  void Send(std::string_view payload, u8 kind = KIND_PACKET, const DirectPath* only = nullptr)
  {
    if (payload.size() > DirectLink::MAX_PAYLOAD)
      return;
    std::lock_guard lock(send_mutex);
    const std::shared_ptr<DirectPath>& link = sending;
    if (stopped || !link || (only && link.get() != only) || !link->Selected())
      return;
    const auto start = Clock::now();
    const auto datagram = link->Seal(kind, payload);
    if (!datagram || block_out || Lose() || (kind == KIND_PACKET && link->blackhole.load()))
      return;
    if (options.net_delay_ms)
    {
      held_out.push_back({Hold(&jitter_count), link, *datagram});
      wake.notify_all();
      return;
    }
    SendOn(*link, *datagram);
    const int us = static_cast<int>(
        std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - start).count());
    std::lock_guard link_lock(link->m);
    link->max_send_us = std::max(link->max_send_us, us);
    link->send_us_total += static_cast<u64>(us);
    ++link->sends_timed;
    link->slow_sends += us > 1000;
  }

  bool WaitForPacket(std::chrono::microseconds timeout)
  {
    std::unique_lock lock(inbox_mutex);
    if (!inbox.empty() || stopping.load(std::memory_order_relaxed))
      return !inbox.empty();
    inbox_cv.wait_for(lock, timeout, [this] {
      return !inbox.empty() || stopping.load(std::memory_order_relaxed);
    });
    return !inbox.empty();
  }

  std::vector<std::string> Receive()
  {
    std::lock_guard lock(inbox_mutex);
    std::vector<std::string> out(std::make_move_iterator(inbox.begin()),
                                 std::make_move_iterator(inbox.end()));
    inbox.clear();
    return out;
  }

  // ---- libjuice's thread (callbacks: never call into juice or touch the link thread's state) ----

  static void OnState(juice_agent_t*, juice_state_t state, void* user)
  {
    auto* link = static_cast<DirectPath*>(user);
    link->state = static_cast<int>(state);
    link->owner->PushEvent({Event::Kind::State, link->serial, static_cast<int>(state), {}});
  }

  static void OnCandidate(juice_agent_t*, const char* sdp, void* user)
  {
    auto* link = static_cast<DirectPath*>(user);
    link->owner->PushEvent({Event::Kind::Candidate, link->serial, 0, sdp ? sdp : ""});
  }

  static void OnGatheringDone(juice_agent_t*, void* user)
  {
    auto* link = static_cast<DirectPath*>(user);
    link->owner->PushEvent({Event::Kind::GatheringDone, link->serial, 0, {}});
  }

  static void OnRecv(juice_agent_t*, const char* data, size_t size, void* user)
  {
    auto* link = static_cast<DirectPath*>(user);
    link->owner->OnDatagram(*link, reinterpret_cast<const u8*>(data), size);
  }

  void PushEvent(Event event)
  {
    {
      std::lock_guard lock(cmd_mutex);
      if (events.size() < 4096)
        events.push_back(std::move(event));
    }
    wake.notify_all();
  }

  void OnDatagram(DirectPath& link, const u8* data, size_t size)
  {
    if (block_in)
      return;
    if (options.net_delay_ms)
    {
      {
        std::lock_guard lock(inbox_mutex);
        if (held_in.size() >= MAX_INBOX)
          held_in.pop_front();
        Clock::time_point due = Hold(&inbound_jitter_count);
        if (!held_in.empty())
          due = std::max(due, held_in.back().due);
        // The shared pointer keeps the link alive past its agent's callbacks.
        held_in.push_back({due, link.shared_from_this(), std::vector<u8>(data, data + size)});
      }
      wake.notify_all();
      return;
    }
    Deliver(link, data, size);
  }

  void Deliver(DirectPath& link, const u8* data, size_t size)
  {
    u8 kind = 0;
    auto payload = link.Open(data, size, &kind);
    if (!payload || kind != KIND_PACKET)
      return;
    std::lock_guard lock(inbox_mutex);
    if (!link.TakeToken(Clock::now()))
    {
      if (link.flood_drops++ == 0)
      {
        WARN_LOG_FMT(
            NETPLAY,
            "Orca direct link: the peer sends over {} packets a second; the rest are dropped "
            "(link {})",
            DirectPath::FLOOD_RATE, link.generation);
      }
      return;
    }
    if (inbox.size() >= MAX_INBOX)
      inbox.pop_front();
    inbox.push_back(std::move(*payload));
    inbox_cv.notify_one();
  }

  void DeliverHeld()
  {
    std::vector<Held> due;
    {
      const auto now = Clock::now();
      std::lock_guard lock(inbox_mutex);
      while (!held_in.empty() && held_in.front().due <= now)
      {
        due.push_back(std::move(held_in.front()));
        held_in.pop_front();
      }
    }
    for (Held& in : due)
      Deliver(*in.link, in.datagram.data(), in.datagram.size());
  }

  // ---- The link thread ----

  void Run()
  {
    Orca::PrioritizeThread(Orca::LatencyThread::Room);
    SetUpJuiceLogging();
    PrimeFirewall();
    peer.low = options.me < options.peer;
    peer.started_at = Clock::now();
    if (peer.low)
      Build("new", nullptr);
    while (!stopping)
    {
      std::deque<Command> cmds;
      std::deque<Event> evs;
      // Before taking cmd_mutex: NextWait takes the send and inbox locks, and libjuice's thread
      // takes cmd_mutex from a callback while holding its own lock, which a send through TURN waits
      // for under the send lock.
      const auto wait = NextWait();
      {
        std::unique_lock lock(cmd_mutex);
        wake.wait_for(lock, wait, [this] {
          return stopping.load() || !commands.empty() || !events.empty();
        });
        cmds.swap(commands);
        evs.swap(events);
      }
      if (stopping)
        break;
      for (Command& command : cmds)
        Handle(command);
      for (Event& event : evs)
        Handle(event);
      Timers();
      SendHeld();
      DeliverHeld();
      PublishStats();
    }
    DestroyLink();
  }

  std::chrono::milliseconds NextWait()
  {
    std::optional<Clock::time_point> next;
    {
      std::lock_guard lock(send_mutex);
      if (!held_out.empty())
        next = held_out.front().due;
    }
    {
      std::lock_guard lock(inbox_mutex);
      if (!held_in.empty())
        next = std::min(next.value_or(held_in.front().due), held_in.front().due);
    }
    if (!next)
      return 10ms;
    return std::clamp(std::chrono::duration_cast<std::chrono::milliseconds>(*next - Clock::now()),
                      0ms, 10ms);
  }

  void SendHeld()
  {
    const auto now = Clock::now();
    std::lock_guard lock(send_mutex);
    while (!held_out.empty() && held_out.front().due <= now)
    {
      SendOn(*held_out.front().link, held_out.front().datagram);
      held_out.pop_front();
    }
  }

  void Signal(picojson::object message)
  {
    std::lock_guard lock(cmd_mutex);
    if (signals.size() < 256)
      signals.push_back(std::move(message));
  }

  void Handle(Command& command)
  {
    if (command.test.empty())
      OnSignal(command.message);
    else if (command.test == "rebuild")
      Rebuild("test", true);
    else if (command.test == "blackhole" && peer.link)
      peer.link->blackhole = true;
  }

  void Handle(Event& event)
  {
    if (!peer.link || peer.link->serial != event.serial)
      return;  // the link was destroyed since
    switch (event.kind)
    {
    case Event::Kind::State:
      if (event.state == JUICE_STATE_CONNECTED || event.state == JUICE_STATE_COMPLETED)
      {
        if (!peer.connected_at)
          peer.connected_at = Clock::now();
        ReadPair();
      }
      else if (event.state == JUICE_STATE_FAILED)
      {
        INFO_LOG_FMT(NETPLAY, "Orca direct link: found no path (link {})", peer.generation);
      }
      break;
    case Event::Kind::Candidate:
    {
      const auto c = ParseCandidate(event.candidate);
      if (c && c->type == "srflx")
        peer.my_srflx.push_back(c->address);
      // Host candidates already went out with the description.
      if (!c || c->type == "host" || !Usable(*c, options.force, peer.v4_only) ||
          event.candidate.size() > MAX_CANDIDATE_LENGTH)
      {
        break;
      }
      peer.trickle.push_back(event.candidate);
      break;
    }
    case Event::Kind::GatheringDone:
      peer.trickle_done = true;
      break;
    }
  }

  // The selected pair's candidate types. libjuice reports a pair sent from the agent's socket with
  // its first local candidate, normally "host", so the remote half is what tells a LAN path from a
  // NAT's.
  void ReadPair()
  {
    if (!peer.link || !peer.link->Selected())
      return;
    char local[JUICE_MAX_CANDIDATE_SDP_STRING_LEN] = {};
    char remote[JUICE_MAX_CANDIDATE_SDP_STRING_LEN] = {};
    if (juice_get_selected_candidates(peer.link->agent, local, sizeof(local), remote,
                                      sizeof(remote)) != 0)
    {
      return;
    }
    const std::string pair = TypeOf(local) + "/" + TypeOf(remote);
    if (pair == peer.pair)
      return;
    peer.pair = pair;
    peer.turn = TypeOf(local) == "relay" || TypeOf(remote) == "relay";
    const auto r = ParseCandidate(remote);
    const int family = r ? FamilyOf(r->address) : 0;
    peer.family = family == 4 ? "IPv4" : family == 6 ? "IPv6" : "";
    NOTICE_LOG_FMT(NETPLAY, "Orca direct link: selected {}{}{} (link {})", pair,
                   peer.family.empty() ? "" : " over ", peer.family, peer.generation);
  }

  void OnSignal(const picojson::object& message)
  {
    const std::string kind = Str(message, "k");
    const auto generation = Int(message, "g", 0, 0xFFFF);
    if (!generation)
      return;
    if (kind == "dl")
    {
      DirectCrypto::Key half{};
      const std::string description = Str(message, "desc");
      if (Int(message, "v", 1, 1) != 1 || *generation == 0 ||
          !FromHex(Str(message, "key"), half.data(), half.size()) || description.empty() ||
          description.size() > MAX_DESCRIPTION)
      {
        return;
      }
      if (!peer.low)
      {
        // An offer: build a new link, unless this side already answered it or one came less than
        // half a second ago (an honest peer offers at most once a second and re-offers if
        // unanswered).
        if (*generation < peer.generation)
        {
          // Older than this side's newest link: the offering side started over (unlinked and
          // relinked) and counts from 1 again. Tell it where this side is so its next offer comes
          // after (`dlr` below).
          const auto now = Clock::now();
          if (now - peer.refusal_answered_at >= REFUSAL_ANSWER_GAP)
          {
            peer.refusal_answered_at = now;
            INFO_LOG_FMT(NETPLAY,
                         "Orca direct link: the peer offered link {}, older than link {}: asking "
                         "for a newer one",
                         *generation, peer.generation);
            picojson::object d;
            d["k"] = picojson::value("dlr");
            d["g"] = picojson::value(static_cast<double>(peer.generation));
            d["t"] = picojson::value(peer.with_turn ? 1.0 : 0.0);
            d["f"] = picojson::value(peer.v4_only ? 1.0 : 0.0);
            Signal(std::move(d));
          }
          return;
        }
        if ((*generation == peer.generation && peer.link) ||
            (peer.link && Clock::now() - peer.built_at < 500ms))
        {
          return;
        }
        peer.generation = static_cast<u16>(*generation);
        Build("offer", &message);
        return;
      }
      // The answer to this side's offer.
      if (*generation != peer.generation || !peer.link || peer.answered)
        return;
      Answered(half, description);
      return;
    }
    if (kind == "dlc")
    {
      if (*generation != peer.generation || !peer.link)
        return;
      const auto c = message.find("c");
      if (c != message.end() && c->second.is<picojson::array>())
      {
        size_t taken = 0;
        for (const picojson::value& v : c->second.get<picojson::array>())
        {
          if (++taken > MAX_CANDIDATES_IN_MESSAGE)
            break;
          if (!v.is<std::string>() || v.get<std::string>().size() > MAX_CANDIDATE_LENGTH)
            continue;
          AddRemoteCandidate(v.get<std::string>());
        }
      }
      if (message.count("done") && message.at("done").evaluate_as_boolean())
      {
        if (peer.answered)
          juice_set_remote_gathering_done(peer.link->agent);
        else
          peer.early_done = true;
      }
      return;
    }
    if (kind == "dlr" && peer.low)
    {
      // Whether the next offer includes TURN, as the answering side asks: it found no path without
      // (1), or its upgrade wants a link without (0).
      if (const auto t = Int(message, "t", 0, 1); t && (*t == 1) != peer.with_turn)
      {
        peer.with_turn = *t == 1;
        NOTICE_LOG_FMT(NETPLAY, "Orca direct link: the peer asks for a link {} TURN",
                       peer.with_turn ? "with" : "without");
      }
      if (Int(message, "f", 0, 1) == 1 && !peer.v4_only)
      {
        peer.v4_only = true;
        NOTICE_LOG_FMT(NETPLAY, "Orca direct link: the peer asks for links over IPv4 only");
      }
      if (*generation > peer.generation)
      {
        // The answering side holds a newer generation than this side's newest: this side started
        // over and the other refuses anything older. The next offer skips past it once the last
        // build is half a second old.
        if (*generation == 0xFFFF)
          return;
        INFO_LOG_FMT(NETPLAY, "Orca direct link: the peer is at link {}, past this side's {}",
                     *generation, peer.generation);
        DestroyLink();
        peer.generation = static_cast<u16>(*generation);
        peer.pending_build = "behind";
        return;
      }
      // The answering side wants a new link: its rules found this one dead, or it has none
      // (generation 0). Not twice in a second, since both sides' rules may fire together. An older
      // generation is a stale request from before this side's newest build.
      if ((*generation == peer.generation || *generation == 0) &&
          Clock::now() - peer.built_at >= 1s)
      {
        Build("asked", nullptr);
      }
    }
  }

  void AddRemoteCandidate(const std::string& line)
  {
    const auto c = ParseCandidate(line);
    if (!c)
      return;
    if (c->type == "host" && c->address != "127.0.0.1" && c->address != "::1" &&
        !TunnelAddress(c->address))
    {
      peer.their_hosts.push_back(c->address);
    }
    if (c->type == "srflx")
      peer.their_srflx.push_back(c->address);
    if (!Usable(*c, options.force, peer.v4_only))
      return;
    if (!peer.answered)
    {
      if (peer.early_candidates.size() < MAX_REMOTE_CANDIDATES)
        peer.early_candidates.push_back(line);
      return;
    }
    if (peer.remote_candidates >= MAX_REMOTE_CANDIDATES)
      return;
    ++peer.remote_candidates;
    juice_add_remote_candidate(peer.link->agent, line.c_str());
  }

  void Answered(const DirectCrypto::Key& their_half, const std::string& description)
  {
    // Keys from both halves, the lower id's first; each direction has its own.
    const bool low = peer.low;
    const auto [low_key, high_key] = DirectCrypto::DeriveKeys(
        low ? peer.my_half : their_half, low ? their_half : peer.my_half, options.room,
        peer.generation, low ? options.me : options.peer, low ? options.peer : options.me);
    {
      std::lock_guard lock(peer.link->m);
      peer.link->keyed = peer.link->tx_cipher.SetKey(low ? low_key : high_key) &&
                         peer.link->rx_cipher.SetKey(low ? high_key : low_key);
    }
    peer.their_hosts.clear();
    peer.their_srflx.clear();
    const std::string remote = FilterDescription(description, options.force, &peer.their_hosts,
                                                 &peer.their_srflx, peer.v4_only);
    if (juice_set_remote_description(peer.link->agent, remote.c_str()) != JUICE_ERR_SUCCESS)
    {
      WARN_LOG_FMT(NETPLAY, "Orca direct link: the peer sent a description libjuice refused");
      return;
    }
    peer.answered = true;
    peer.answered_at = Clock::now();
    for (const std::string& line : std::exchange(peer.early_candidates, {}))
      AddRemoteCandidate(line);
    if (std::exchange(peer.early_done, false))
      juice_set_remote_gathering_done(peer.link->agent);
  }

  void DestroyLink()
  {
    std::shared_ptr<DirectPath> link = std::move(peer.link);
    if (!link)
      return;
    {
      std::lock_guard lock(link->m);
      NOTICE_LOG_FMT(
          NETPLAY,
          "Orca direct link: link {} closed: {} sent, {} received, {} refused, "
          "{} replayed, {} over the rate; packets {} sent ({}), {} received ({}); "
          "sends {:.1f} us on average, longest {} us, {} over 1 ms",
          link->generation, link->sent, link->received, link->auth_drops, link->replays,
          link->flood_drops.load(), link->packets_sent,
          link->peer_received ? fmt::format("the peer got {}", *link->peer_received) : "no report",
          link->packets_received,
          link->peer_sent ? fmt::format("the peer sent {}", *link->peer_sent) : "no report",
          link->sends_timed ?
              static_cast<double>(link->send_us_total) / static_cast<double>(link->sends_timed) :
              0.0,
          link->max_send_us, link->slow_sends);
    }
    juice_agent_t* agent;
    {
      std::lock_guard lock(send_mutex);
      if (sending == link)
        sending.reset();
      agent = std::exchange(link->agent, nullptr);
    }
    // Once this returns, libjuice runs no more callbacks for it (it holds the registry lock while
    // calling back).
    if (agent)
      juice_destroy(agent);
    peer.answered = false;
    peer.early_candidates.clear();
    peer.early_done = false;
    peer.remote_candidates = 0;
    peer.trickle.clear();
    peer.trickle_done = false;
    peer.connected_at.reset();
    peer.pair.clear();
    peer.family.clear();
    peer.data_check_at.reset();
    peer.last_report = {};
    peer.turn = false;
    peer.ever_up = false;
  }

  std::optional<std::string> ResolveCached(const std::string& host)
  {
    if (host.empty())
      return std::nullopt;
    const auto now = Clock::now();
    if (const auto it = resolved.find(host); it != resolved.end() && now - it->second.second < 10min)
      return it->second.first;
    const auto address = Resolve(host);
    if (!address)
    {
      WARN_LOG_FMT(NETPLAY, "Orca direct link: couldn't resolve {}", host);
      return std::nullopt;
    }
    resolved[host] = {*address, now};
    return address;
  }

  // A new link: as the offering side (`offer` null), or answering `offer`.
  void Build(const std::string& reason, const picojson::object* offer)
  {
    DestroyLink();
    peer.pending_build.clear();
    if (peer.low)
    {
      if (peer.generation == 0xFFFF)
        return;
      ++peer.generation;
    }
    peer.built_at = Clock::now();
    ++peer.builds;
    peer.reason = reason;
    const IceConfig& ice = options.ice;
    const auto stun = ResolveCached(ice.stun_host);
    const auto turn = ResolveCached(ice.turn_host);

    auto link = std::make_shared<DirectPath>();
    link->owner = this;
    link->generation = peer.generation;
    juice_config_t config{};
    config.concurrency_mode = JUICE_CONCURRENCY_MODE_POLL;
    // Tests only: ORCA_DIRECT_STUN=0 leaves the STUN server out of the agent.
    const bool use_stun = GetEnv("ORCA_DIRECT_STUN") != "0";
    // TURN only after a failure: keeping a TURN allocation alongside a working host or STUN path
    // can make some Wi-Fi chipsets drop out periodically, and most pairs never need it. A link
    // includes TURN once one to this peer never came up, or when the other side's offer or request
    // says so. Tests only: ORCA_DIRECT_TURN=0 never, =1 from the first link; a forced TURN path
    // always. See ORCA.md, "TURN only when needed".
    if (offer)
    {
      peer.with_turn = Int(*offer, "t", 0, 1) == 1;
      // IPv4 only once either side asked for it.
      peer.v4_only = peer.v4_only || Int(*offer, "f", 0, 1) == 1;
    }
    const std::string turn_env = GetEnv("ORCA_DIRECT_TURN");
    const bool use_turn =
        turn_env != "0" && (turn_env == "1" || options.force == "turn" || peer.with_turn);
    config.stun_server_host = stun && use_stun ? stun->c_str() : nullptr;
    config.stun_server_port = ice.stun_port;
    juice_turn_server_t turn_server{};
    if (turn && use_turn && !ice.turn_user.empty())
    {
      turn_server.host = turn->c_str();
      turn_server.port = ice.turn_port;
      turn_server.username = ice.turn_user.c_str();
      turn_server.password = ice.turn_pass.c_str();
      config.turn_servers = &turn_server;
      config.turn_servers_count = 1;
    }
    config.cb_state_changed = &OnState;
    config.cb_candidate = &OnCandidate;
    config.cb_gathering_done = &OnGatheringDone;
    config.cb_recv = &OnRecv;
    config.user_ptr = link.get();
    link->agent = juice_create(&config);
    if (!link->agent)
    {
      WARN_LOG_FMT(NETPLAY, "Orca direct link: couldn't create a link");
      return;
    }
    peer.link = link;
    Common::Random::Generate(peer.my_half.data(), peer.my_half.size());

    if (offer)
    {
      // Controlled: the offer's description first, then this side's own candidates.
      DirectCrypto::Key half{};
      FromHex(Str(*offer, "key"), half.data(), half.size());
      Answered(half, Str(*offer, "desc"));
      if (!peer.answered)
      {
        DestroyLink();
        return;
      }
    }
    if (juice_gather_candidates(link->agent) != JUICE_ERR_SUCCESS)
    {
      WARN_LOG_FMT(NETPLAY, "Orca direct link: couldn't open a socket");
      DestroyLink();
      return;
    }
    char description[JUICE_MAX_SDP_STRING_LEN] = {};
    if (juice_get_local_description(link->agent, description, sizeof(description)) !=
        JUICE_ERR_SUCCESS)
    {
      DestroyLink();
      return;
    }
    peer.my_hosts.clear();
    peer.my_srflx.clear();
    std::string mine = FilterDescription(description, options.force, &peer.my_hosts, &peer.my_srflx,
                                         peer.v4_only);
    if (options.loopback && options.force.empty())
    {
      std::string loopback = LoopbackCandidates(description, options.loopback_v6_first);
      if (peer.v4_only && !loopback.empty())
        loopback.erase(loopback.find("a=candidate:10 "));
      mine += loopback;
    }
    {
      std::lock_guard lock(send_mutex);
      sending = link;
    }
    NOTICE_LOG_FMT(NETPLAY, "Orca direct link: {} link {} ({}{}{}{})",
                   peer.low ? "offering" : "answering", peer.generation, reason,
                   config.turn_servers_count > 0 ? ", TURN" : "", peer.v4_only ? ", IPv4 only" : "",
                   options.force.empty() ? "" : ", forced " + options.force);
    picojson::object d;
    d["k"] = picojson::value("dl");
    if (config.turn_servers_count > 0)
      d["t"] = picojson::value(1.0);
    if (peer.v4_only)
      d["f"] = picojson::value(1.0);
    d["v"] = picojson::value(1.0);
    d["g"] = picojson::value(static_cast<double>(peer.generation));
    d["key"] = picojson::value(Hex(peer.my_half.data(), peer.my_half.size()));
    d["desc"] = picojson::value(mine);
    Signal(std::move(d));
    peer.last_trickle = Clock::now();
  }

  // A new link when the rules allow one now (`now` skips the backoff; tests).
  void Rebuild(const std::string& reason, bool now)
  {
    const auto t = Clock::now();
    if (!now && t < peer.next_rebuild)
      return;
    if (reason != "upgrade")
    {
      peer.next_rebuild = t + std::chrono::seconds(peer.backoff_s);
      peer.backoff_s = std::min(peer.backoff_s * 2, MAX_BACKOFF_S);
    }
    if (peer.low)
    {
      Build(reason, nullptr);
      return;
    }
    INFO_LOG_FMT(NETPLAY, "Orca direct link: asking for a new link ({})", reason);
    peer.reason = reason;
    picojson::object d;
    d["k"] = picojson::value("dlr");
    d["g"] = picojson::value(static_cast<double>(peer.generation));
    d["t"] = picojson::value(peer.with_turn ? 1.0 : 0.0);
    d["f"] = picojson::value(peer.v4_only ? 1.0 : 0.0);
    Signal(std::move(d));
  }

  // Whether the up link loses the game's packets: over the last NO_DATA_WINDOW, the peer
  // reported sending at least NO_DATA_MIN_SENT and under a tenth of them arrived.
  bool NoData(Clock::time_point now)
  {
    std::optional<u64> peer_sent, peer_received;
    u64 received, sent;
    {
      std::lock_guard lock(peer.link->m);
      peer_sent = peer.link->peer_sent;
      peer_received = peer.link->peer_received;
      received = peer.link->packets_received;
      sent = peer.link->packets_sent;
    }
    if (!peer_sent)
      return false;
    if (!peer.data_check_at || *peer_sent < peer.check_peer_sent)
    {
      peer.data_check_at = now;
      peer.check_peer_sent = *peer_sent;
      peer.check_received = received;
      return false;
    }
    if (now - *peer.data_check_at < NO_DATA_WINDOW)
      return false;
    const u64 theirs = *peer_sent - peer.check_peer_sent;
    const u64 arrived = received - peer.check_received;
    peer.data_check_at = now;
    peer.check_peer_sent = *peer_sent;
    peer.check_received = received;
    if (theirs < NO_DATA_MIN_SENT || arrived * 10 >= theirs)
      return false;
    NOTICE_LOG_FMT(
        NETPLAY,
        "Orca direct link: link {} is up but loses the game's packets: {} of the "
        "peer's last {} arrived (in all, {} of its {}; it got {} of this side's {}), {} {}",
        peer.generation, arrived, theirs, received, *peer_sent, peer_received.value_or(0), sent,
        peer.pair, peer.family.empty() ? "?" : peer.family);
    return true;
  }

  // The next setup after a link lost the game's packets ("no data") or went quiet
  // ("silent"): IPv4 only if it ran over IPv6; else, for lost packets, TURN when there is a server.
  void FallBack(const std::string& reason)
  {
    if (!peer.v4_only && peer.family == "IPv6")
    {
      peer.v4_only = true;
      NOTICE_LOG_FMT(NETPLAY, "Orca direct link: {} over IPv6; the next link is IPv4 only", reason);
      return;
    }
    if (reason == "no data" && !peer.with_turn && !peer.turn && GetEnv("ORCA_DIRECT_TURN") != "0" &&
        !options.ice.turn_user.empty())
    {
      peer.with_turn = true;
      NOTICE_LOG_FMT(NETPLAY, "Orca direct link: {}; the next link has TURN", reason);
    }
  }

  void Timers()
  {
    const auto now = Clock::now();
    // Send candidates in batches.
    if ((!peer.trickle.empty() || peer.trickle_done) && peer.link &&
        now - peer.last_trickle >= TRICKLE_EVERY)
    {
      picojson::object d;
      d["k"] = picojson::value("dlc");
      d["g"] = picojson::value(static_cast<double>(peer.generation));
      picojson::array c;
      while (!peer.trickle.empty() && c.size() < MAX_CANDIDATES_IN_MESSAGE)
      {
        c.emplace_back(peer.trickle.front());
        peer.trickle.erase(peer.trickle.begin());
      }
      if (!c.empty())
        d["c"] = picojson::value(c);
      if (peer.trickle.empty() && peer.trickle_done)
      {
        d["done"] = picojson::value(true);
        peer.trickle_done = false;
      }
      Signal(std::move(d));
      peer.last_trickle = now;
    }

    // Up and down, judged from the datagrams themselves. Up: datagrams arrive, and this side has
    // a pair to send on.
    bool up = false;
    if (peer.link && peer.link->Selected())
    {
      std::lock_guard lock(peer.link->m);
      up = peer.link->last_rx && now - *peer.link->last_rx < UP_WINDOW;
    }
    if (up && peer.pair.empty())
      ReadPair();
    if (up != peer.was_up)
    {
      peer.was_up = up;
      if (up)
      {
        peer.ever_up = true;
        peer.up_since = now;
        int rtt;
        {
          std::lock_guard lock(peer.link->m);
          rtt = peer.link->MedianRttMs();
        }
        NOTICE_LOG_FMT(NETPLAY, "Orca direct link: up, {} {}{}{}, round trip {} (link {})",
                       peer.turn ? "TURN" : "direct", peer.pair.empty() ? "?" : peer.pair,
                       peer.family.empty() ? "" : " over ", peer.family,
                       rtt >= 0 ? fmt::format("{} ms", rtt) : "not measured yet", peer.generation);
      }
      else
      {
        peer.up_since.reset();
        u64 refused = 0;
        if (peer.link)
        {
          std::lock_guard lock(peer.link->m);
          refused = peer.link->auth_drops + peer.link->replays;
        }
        NOTICE_LOG_FMT(NETPLAY, "Orca direct link: down (nothing for {} ms; link {}, {} refused)",
                       UP_WINDOW.count(), peer.generation, refused);
      }
    }
    if (up && peer.up_since && now - *peer.up_since > STABLE_AFTER)
      peer.backoff_s = FIRST_BACKOFF_S;

    // Keep an idle link warm (and its round trip measured), and report what it carried.
    if (peer.link && peer.link->Selected())
    {
      bool idle;
      {
        std::lock_guard lock(peer.link->m);
        const auto keepalive_gap = peer.link->rtt_us.size() < INITIAL_RTT_SAMPLES ?
                                       INITIAL_RTT_PROBE_EVERY :
                                       KEEPALIVE_EVERY;
        idle = now - peer.link->last_tx >= keepalive_gap;
      }
      if (idle || now - peer.last_report >= REPORT_EVERY)
      {
        Send(peer.link->Report(), KIND_KEEPALIVE, peer.link.get());
        peer.last_report = now;
      }
    }

    // When to build anew.
    if (!peer.pending_build.empty())
    {
      // A copy: Build clears pending_build before it uses the reason.
      if (now - peer.built_at >= 500ms)
        Build(std::string(peer.pending_build), nullptr);
      return;
    }
    std::string reason;
    const int state = peer.link ? peer.link->state.load() : -1;
    const bool connected = peer.link && peer.link->Selected();
    if (!peer.link)
    {
      if (now - std::max(peer.built_at, peer.started_at) > ANSWER_TIMEOUT)
        reason = peer.low ? "retry" : "no offer";
    }
    else if (state == JUICE_STATE_FAILED)
    {
      reason = "failed";
    }
    else if (peer.low && !peer.answered && now - peer.built_at > ANSWER_TIMEOUT)
    {
      reason = "no answer";
    }
    else if (peer.answered && !connected && now - peer.answered_at > CONNECT_TIMEOUT)
    {
      reason = "no path";
    }
    else if (peer.ever_up && !up)
    {
      std::optional<Clock::time_point> last_rx;
      {
        std::lock_guard lock(peer.link->m);
        last_rx = peer.link->last_rx;
      }
      if (!last_rx || now - *last_rx > SILENT_LIMIT)
        reason = "silent";
    }
    else if (up && NoData(now))
    {
      reason = "no data";
    }
    else if (connected && !peer.upgrade_tried && peer.connected_at &&
             now - *peer.connected_at > UPGRADE_AFTER &&
             (peer.turn || peer.pair.ends_with("/srflx")) && options.force.empty() &&
             OneLan(peer.my_hosts, peer.their_hosts, peer.my_srflx, peer.their_srflx))
    {
      reason = "upgrade";
      peer.upgrade_tried = true;
    }
    // A link that never came up retries with TURN (a strict NAT on either side). One that worked
    // and then failed or went quiet keeps its previous setup. An upgrade to the LAN goes without
    // TURN.
    if ((reason == "failed" || reason == "no path") && !peer.ever_up && !peer.with_turn &&
        GetEnv("ORCA_DIRECT_TURN") != "0" && !options.ice.turn_user.empty())
    {
      peer.with_turn = true;
      NOTICE_LOG_FMT(NETPLAY, "Orca direct link: {} without TURN; the next link has it", reason);
    }
    if (reason == "no data" || reason == "silent")
      FallBack(reason);
    if (reason == "upgrade")
      peer.with_turn = false;
    if (!reason.empty())
      Rebuild(reason, reason == "upgrade");
  }

  void PublishStats()
  {
    const auto now = Clock::now();
    DirectStats s;
    s.generation = peer.generation;
    s.pair = peer.pair;
    s.family = peer.family;
    s.v4_only = peer.v4_only;
    s.builds = peer.builds;
    s.reason = peer.reason;
    if (peer.link)
    {
      const bool selected = peer.link->Selected();
      if (selected && options.loopback)
      {
        char local[JUICE_MAX_ADDRESS_STRING_LEN] = {};
        if (juice_get_selected_addresses(peer.link->agent, local, sizeof(local), nullptr, 0) ==
            JUICE_ERR_SUCCESS)
          s.test_local_address = local;
      }
      std::lock_guard lock(peer.link->m);
      const bool up = selected && peer.link->last_rx && now - *peer.link->last_rx < UP_WINDOW;
      s.kind = !up ? LinkKind::None : peer.turn ? LinkKind::Turn : LinkKind::Direct;
      s.rtt_ms = peer.link->MedianRttMs();
      s.rtt_samples = static_cast<int>(peer.link->rtt_us.size());
      s.sent = peer.link->sent;
      s.received = peer.link->received;
      s.auth_drops = peer.link->auth_drops;
      s.replays = peer.link->replays;
      s.floods = peer.link->flood_drops.load();
      s.max_send_us = peer.link->max_send_us;
      s.packets_sent = peer.link->packets_sent;
      s.packets_received = peer.link->packets_received;
      s.peer_sent = peer.link->peer_sent.value_or(0);
      s.peer_received = peer.link->peer_received.value_or(0);
      s.loss_in_permille = peer.link->loss_in_permille;
      s.loss_out_permille = peer.link->loss_out_permille;
    }
    std::lock_guard lock(cmd_mutex);
    stats = std::move(s);
  }
};

DirectLink::DirectLink() : m_impl(std::make_unique<Impl>())
{
}

DirectLink::~DirectLink() = default;

bool DirectLink::Start(DirectOptions options)
{
  if (m_impl->started.exchange(true))
    return false;
  m_impl->options = std::move(options);
  if (m_impl->options.blocked)
  {
    m_impl->block_in = true;
    m_impl->block_out = true;
  }
  m_impl->thread = std::thread([impl = m_impl.get()] { impl->Run(); });
  return true;
}

void DirectLink::OnSignal(const picojson::object& message)
{
  m_impl->Post({message, {}});
}

std::vector<picojson::object> DirectLink::TakeSignals()
{
  std::lock_guard lock(m_impl->cmd_mutex);
  return std::exchange(m_impl->signals, {});
}

void DirectLink::Send(const std::string& payload)
{
  m_impl->Send(payload);
}

std::vector<std::string> DirectLink::Receive()
{
  return m_impl->Receive();
}

bool DirectLink::WaitForPacket(std::chrono::microseconds timeout)
{
  return m_impl->WaitForPacket(timeout);
}

DirectStats DirectLink::Stats() const
{
  std::lock_guard lock(m_impl->cmd_mutex);
  return m_impl->stats;
}

void DirectLink::Test(const std::string& command)
{
  if (command == "off" || command == "on" || command == "in" || command == "out")
  {
    m_impl->block_in = command == "off" || command == "in";
    m_impl->block_out = command == "off" || command == "out";
    WARN_LOG_FMT(NETPLAY, "Orca direct link: TEST {}", command == "on" ? "datagrams flow" :
                                                           command == "off" ?
                                                                              "dropping every datagram" :
                                                           command == "in" ?
                                                                              "dropping incoming datagrams" :
                                                                              "dropping outgoing datagrams");
  }
  else if (command == "rebuild" || command == "blackhole")
  {
    if (command == "blackhole")
      WARN_LOG_FMT(NETPLAY, "Orca direct link: TEST the current links lose the game's packets");
    m_impl->Post({{}, command});
  }
}

void DirectLink::Stop()
{
  m_impl->Stop();
}
}  // namespace Orca::Net
