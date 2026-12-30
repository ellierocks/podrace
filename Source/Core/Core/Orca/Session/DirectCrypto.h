// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <array>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#include <mbedtls/chachapoly.h>

#include "Common/CommonTypes.h"

// The direct link's keys and sealed datagrams (DirectLink.h).
namespace Orca::Net::DirectCrypto
{
using Key = std::array<u8, 32>;
// From each side's contribution and connection id, the room code and the link's generation. The
// first key seals what the lower id sends, the second what the higher id sends.
std::pair<Key, Key> DeriveKeys(const Key& low_half, const Key& high_half, const std::string& room,
                               u16 generation, const std::string& low_id,
                               const std::string& high_id);

// A datagram's header (layout in DirectCrypto.cpp). `counter` is the nonce: starts at 1, never
// reused under one key. `echo` and `hold`: the newest counter received from the peer and how long
// ago, in 0.1 ms, which gives the peer its round trip.
struct Header
{
  u8 kind = 1;
  u16 generation = 0;
  u64 counter = 0;
  u32 echo = 0;
  u16 hold = 0;
};
// The sealed datagram; empty if the payload is too large or the counter is 0.
std::vector<u8> Seal(const Key& key, const Header& header, std::string_view payload);
// Opens a datagram sealed with `key` and fills `header`; nullopt if it isn't one.
std::optional<std::string> Open(const Key& key, const u8* data, size_t size, Header* header);
// Reads the header without authenticating (false: not an Orca datagram).
bool PeekHeader(const u8* data, size_t size, Header* header);
// Counters received: the newest and the 63 before it. Anything older or already seen is a replay.
struct ReplayWindow
{
  u64 top = 0;
  u64 seen = 0;
  bool Fresh(u64 counter) const;
  void Take(u64 counter);
};

// Each one-shot operation restarts the context with the packet's nonce and keeps its key.
class Cipher
{
public:
  Cipher() { mbedtls_chachapoly_init(&m_context); }
  ~Cipher() { mbedtls_chachapoly_free(&m_context); }
  Cipher(const Cipher&) = delete;
  Cipher& operator=(const Cipher&) = delete;

  bool SetKey(const Key& key) { return mbedtls_chachapoly_setkey(&m_context, key.data()) == 0; }
  std::vector<u8> Seal(const Header& header, std::string_view payload);
  // The caller has already parsed and validated the header with PeekHeader.
  std::optional<std::string> Open(const u8* data, size_t size, const Header& header);

private:
  mbedtls_chachapoly_context m_context;
};
}  // namespace Orca::Net::DirectCrypto
