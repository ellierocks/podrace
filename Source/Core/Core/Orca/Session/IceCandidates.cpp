// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/IceCandidates.h"

#include <algorithm>
#include <sstream>

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#include <arpa/inet.h>
#endif

#include <fmt/format.h>

namespace Orca::Net
{
namespace
{
// Which candidate types a forced test mode allows ("turn": relayed only; "srflx": no host
// candidates).
bool Allowed(const std::string& force, const std::string& type)
{
  if (force == "turn")
    return type == "relay";
  if (force == "srflx")
    return type != "host";
  return true;
}

// Whether two machines share an IPv4 /24 or IPv6 /64 among their host candidates.
bool SameSubnet(const std::vector<std::string>& mine, const std::vector<std::string>& theirs)
{
  const auto prefix = [](const std::string& address) -> std::string {
    in_addr v4{};
    in6_addr v6{};
    if (inet_pton(AF_INET, address.c_str(), &v4) == 1)
    {
      const auto* b = reinterpret_cast<const u8*>(&v4);
      return std::string("4") + std::string(reinterpret_cast<const char*>(b), 3);
    }
    if (inet_pton(AF_INET6, address.c_str(), &v6) == 1)
    {
      const auto* b = reinterpret_cast<const u8*>(&v6);
      return std::string("6") + std::string(reinterpret_cast<const char*>(b), 8);
    }
    return "";
  };
  for (const std::string& a : mine)
  {
    const std::string p = prefix(a);
    if (p.empty())
      continue;
    for (const std::string& b : theirs)
    {
      if (prefix(b) == p)
        return true;
    }
  }
  return false;
}
}  // namespace

int FamilyOf(const std::string& address)
{
  in_addr v4{};
  in6_addr v6{};
  if (inet_pton(AF_INET, address.c_str(), &v4) == 1)
    return 4;
  if (inet_pton(AF_INET6, address.c_str(), &v6) == 1)
    return 6;
  return 0;
}

std::optional<Candidate> ParseCandidate(std::string_view line)
{
  if (line.starts_with("a="))
    line.remove_prefix(2);
  if (!line.starts_with("candidate:"))
    return std::nullopt;
  std::istringstream in{std::string(line)};
  std::string foundation, component, transport, priority, typ;
  Candidate c;
  if (!(in >> foundation >> component >> transport >> priority >> c.address >> c.port >> typ >>
        c.type) ||
      typ != "typ")
  {
    return std::nullopt;
  }
  return c;
}

bool TunnelAddress(const std::string& address)
{
  in_addr v4{};
  in6_addr v6{};
  if (inet_pton(AF_INET, address.c_str(), &v4) == 1)
  {
    const auto* b = reinterpret_cast<const u8*>(&v4);
    return (b[0] == 100 && (b[1] & 0xC0) == 64) || b[0] == 25 || b[0] == 26;
  }
  if (inet_pton(AF_INET6, address.c_str(), &v6) == 1)
  {
    const auto* b = reinterpret_cast<const u8*>(&v6);
    static constexpr u8 TAILSCALE[] = {0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0};
    return std::equal(std::begin(TAILSCALE), std::end(TAILSCALE), b) ||
           (b[0] == 0xfd && b[1] == 0xfd) ||
           (b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && b[3] == 0) ||
           (b[0] == 0x20 && b[1] == 0x02);
  }
  return false;
}

bool Usable(const Candidate& c, const std::string& force, bool v4_only)
{
  if (!Allowed(force, c.type))
    return false;
  if (v4_only && FamilyOf(c.address) == 6)
    return false;
  return !(c.type == "host" && TunnelAddress(c.address));
}

std::string FilterDescription(std::string_view description, const std::string& force,
                              std::vector<std::string>* hosts, std::vector<std::string>* srflx,
                              bool v4_only)
{
  std::string out;
  size_t start = 0;
  while (start < description.size())
  {
    size_t end = description.find('\n', start);
    if (end == std::string_view::npos)
      end = description.size();
    std::string_view line = description.substr(start, end - start);
    start = end + 1;
    if (line.ends_with('\r'))
      line.remove_suffix(1);
    if (line.starts_with("a=candidate:"))
    {
      const auto c = ParseCandidate(line);
      if (!c || line.size() > MAX_CANDIDATE_LENGTH)
        continue;
      if (c->type == "host" && hosts && c->address != "127.0.0.1" && c->address != "::1" &&
          !TunnelAddress(c->address))
      {
        hosts->push_back(c->address);
      }
      if (c->type == "srflx" && srflx)
        srflx->push_back(c->address);
      if (!Usable(*c, force, v4_only))
        continue;
    }
    else if (!line.starts_with("a=ice-ufrag:") && !line.starts_with("a=ice-pwd:") &&
             !line.starts_with("a=ice-options:") && !line.starts_with("a=end-of-candidates"))
    {
      continue;
    }
    out.append(line);
    out += "\r\n";
  }
  return out;
}

std::string LoopbackCandidates(std::string_view description, bool v6_first)
{
  size_t start = 0;
  while (start < description.size())
  {
    size_t end = description.find('\n', start);
    if (end == std::string_view::npos)
      end = description.size();
    const std::string_view line = description.substr(start, end - start);
    start = end + 1;
    const auto c = ParseCandidate(line);
    if (c && c->type == "host")
    {
      return fmt::format("a=candidate:9 1 UDP {} 127.0.0.1 {} typ host\r\n"
                         "a=candidate:10 1 UDP {} ::1 {} typ host\r\n",
                         v6_first ? 2122317822 : 2122317823, c->port,
                         v6_first ? 2122317823 : 2122317822, c->port);
    }
  }
  return "";
}

std::string TypeOf(const char* candidate)
{
  const auto c = ParseCandidate(candidate ? candidate : "");
  return c ? c->type : "?";
}

bool OneLan(const std::vector<std::string>& my_hosts, const std::vector<std::string>& their_hosts,
            const std::vector<std::string>& my_srflx, const std::vector<std::string>& their_srflx)
{
  if (!SameSubnet(my_hosts, their_hosts))
    return false;
  for (const std::string& mine : my_srflx)
  {
    if (std::find(their_srflx.begin(), their_srflx.end(), mine) != their_srflx.end())
      return true;
  }
  return false;
}
}  // namespace Orca::Net
