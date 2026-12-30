// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <optional>
#include <string>

// What the direct link (DirectLink.h) needs from this machine besides libjuice's own sockets.
namespace Orca::Net
{
// libjuice's lines go to Dolphin's log, never stdout (the launcher parses that), with addresses and
// credentials removed, since logs get uploaded.
void SetUpJuiceLogging();

// Resolves a server name to one IPv4 address, so libjuice needs no resolver thread whose join could
// delay an agent's teardown. Cached for the life of the link thread.
std::optional<std::string> Resolve(const std::string& host);

// Binds and closes a UDP socket on every interface, IPv4 and IPv6: the first such bind is what
// makes Windows ask whether Orca may use the network.
void PrimeFirewall();
}  // namespace Orca::Net
