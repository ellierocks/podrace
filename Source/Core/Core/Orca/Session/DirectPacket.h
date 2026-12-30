// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <string>

#include "Core/Orca/Session/Session.h"

// A session packet as it travels over the direct link (DirectLink.h). Changing the format breaks
// co-op with other versions: bump LINK_COMPAT (Launcher/proto).
namespace Orca::Net
{
// Keeps the oldest frames that fit in one datagram, for every local seat. Empty for malformed input
// streams.
std::string EncodeDirectPacket(const Packet& packet);
// Accepts a packet only for the link's own seat.
bool DecodeDirectPacket(const std::string& payload, int slot, Packet* packet);
}  // namespace Orca::Net
