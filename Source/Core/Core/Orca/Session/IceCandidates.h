// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "Common/CommonTypes.h"

// The addresses ICE offers and tries for the direct link (DirectLink.h), as SDP lines.
namespace Orca::Net
{
constexpr size_t MAX_CANDIDATE_LENGTH = 255;

// "a=candidate:<foundation> <component> <transport> <priority> <address> <port> typ <type> ..."
struct Candidate
{
  std::string address;
  std::string port;
  std::string type;
};
std::optional<Candidate> ParseCandidate(std::string_view line);
// The type alone ("?" if `candidate` isn't one).
std::string TypeOf(const char* candidate);

// 4 or 6 for an IPv4 or IPv6 address, else 0.
int FamilyOf(const std::string& address);

// Whether a host address belongs to a VPN or tunnel adapter rather than the machine's own network:
// Tailscale (100.64.0.0/10, fd7a:115c:a1e0::/48), Hamachi (25.0.0.0/8), Radmin VPN (26.0.0.0/8,
// fdfd::/16), Teredo (2001::/32) and 6to4 (2002::/16). Their paths can pass ICE's small checks and
// still lose the game's packets, and the real interfaces reach the peer anyway, so they are never
// offered or tried.
bool TunnelAddress(const std::string& address);

// Whether a link may use candidate `c`: what `force` allows, IPv4 only when `v4_only`, and no VPN
// or tunnel host addresses.
bool Usable(const Candidate& c, const std::string& force, bool v4_only);

// A description as libjuice writes it, keeping only ICE lines and the candidates `force`, `v4_only`
// allow (Usable). Host candidate addresses go to `hosts` and
// server-reflexive ones to `srflx`, for the one-LAN check; never logged.
std::string FilterDescription(std::string_view description, const std::string& force,
                              std::vector<std::string>* hosts, std::vector<std::string>* srflx,
                              bool v4_only = false);

// Two games on one machine (tests): loopback candidates for the host candidates' socket, which
// libjuice leaves out.
// `v6_first` (tests only) ranks ::1 above 127.0.0.1.
std::string LoopbackCandidates(std::string_view description, bool v6_first);

// Whether two machines are on one LAN, checked before the "upgrade" rule trades
// a working server-reflexive or TURN link for their LAN addresses. A shared host subnet (IPv4 /24
// or IPv6 /64) isn't enough, since many homes use the same router subnet; they must also share a
// public address seen by STUN (any port), which only machines behind one NAT do.
bool OneLan(const std::vector<std::string>& my_hosts, const std::vector<std::string>& their_hosts,
            const std::vector<std::string>& my_srflx, const std::vector<std::string>& their_srflx);
}  // namespace Orca::Net
