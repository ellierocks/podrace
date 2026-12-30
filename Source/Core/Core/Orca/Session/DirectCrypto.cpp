// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/DirectCrypto.h"

#include <algorithm>

#include <mbedtls/hkdf.h>
#include <mbedtls/md.h>

#include "Common/Random.h"
#include "Core/Orca/Session/DirectLink.h"

namespace Orca::Net::DirectCrypto
{
namespace
{
// Datagram layout (numbers big-endian):
//   0      'o'
//   1      version << 4 | kind
//   2-3    the link's generation
//   4-11   the sender's counter (the nonce: never reused under one key)
//   12-15  low 32 bits of the newest counter received from the peer (0: none yet)
//   16-17  how long ago that one arrived, in 0.1 ms
//   18..   the payload, sealed with ChaCha20-Poly1305 (the header is associated data)
//   last   the 16-byte tag
// The echo measures the round trip on the inputs' own path without a shared clock, like Slippi's
// pad acknowledgement ping.
constexpr u8 MAGIC = 'o';
constexpr u8 VERSION = 1;

void PutU16(u8* p, u16 v)
{
  p[0] = static_cast<u8>(v >> 8);
  p[1] = static_cast<u8>(v);
}
void PutU32(u8* p, u32 v)
{
  for (int i = 0; i < 4; ++i)
    p[i] = static_cast<u8>(v >> (24 - 8 * i));
}
void PutU64(u8* p, u64 v)
{
  for (int i = 0; i < 8; ++i)
    p[i] = static_cast<u8>(v >> (56 - 8 * i));
}
u16 GetU16(const u8* p)
{
  return static_cast<u16>(p[0] << 8 | p[1]);
}
u32 GetU32(const u8* p)
{
  u32 v = 0;
  for (int i = 0; i < 4; ++i)
    v = v << 8 | p[i];
  return v;
}
u64 GetU64(const u8* p)
{
  u64 v = 0;
  for (int i = 0; i < 8; ++i)
    v = v << 8 | p[i];
  return v;
}
}  // namespace

std::pair<Key, Key> DeriveKeys(const Key& low_half, const Key& high_half, const std::string& room,
                               u16 generation, const std::string& low_id,
                               const std::string& high_id)
{
  std::array<u8, 64> ikm;
  std::copy(low_half.begin(), low_half.end(), ikm.begin());
  std::copy(high_half.begin(), high_half.end(), ikm.begin() + 32);
  std::string info = "orca-dl1";
  info += static_cast<char>(generation >> 8);
  info += static_cast<char>(generation & 0xff);
  info += low_id;
  info += '\0';
  info += high_id;
  std::array<u8, 64> okm{};
  const int result =
      mbedtls_hkdf(mbedtls_md_info_from_type(MBEDTLS_MD_SHA256),
                   reinterpret_cast<const u8*>(room.data()), room.size(), ikm.data(), ikm.size(),
                   reinterpret_cast<const u8*>(info.data()), info.size(), okm.data(), okm.size());
  std::pair<Key, Key> keys{};
  if (result == 0)
  {
    std::copy_n(okm.begin(), 32, keys.first.begin());
    std::copy_n(okm.begin() + 32, 32, keys.second.begin());
  }
  else
  {
    // Never a usable key: both sides' datagrams fail authentication so the link never comes up.
    Common::Random::Generate(keys.first.data(), keys.first.size());
    Common::Random::Generate(keys.second.data(), keys.second.size());
  }
  return keys;
}

bool PeekHeader(const u8* data, size_t size, Header* header)
{
  if (size < DirectLink::HEADER_SIZE + DirectLink::TAG_SIZE || size > DirectLink::MAX_DATAGRAM ||
      data[0] != MAGIC || data[1] >> 4 != VERSION)
  {
    return false;
  }
  header->kind = static_cast<u8>(data[1] & 15);
  header->generation = GetU16(&data[2]);
  header->counter = GetU64(&data[4]);
  header->echo = GetU32(&data[12]);
  header->hold = GetU16(&data[16]);
  return header->counter != 0;
}

std::vector<u8> Cipher::Seal(const Header& header, std::string_view payload)
{
  if (header.counter == 0 || payload.size() > DirectLink::MAX_PAYLOAD)
    return {};
  std::vector<u8> out(DirectLink::HEADER_SIZE + payload.size() + DirectLink::TAG_SIZE);
  out[0] = MAGIC;
  out[1] = static_cast<u8>(VERSION << 4 | (header.kind & 15));
  PutU16(&out[2], header.generation);
  PutU64(&out[4], header.counter);
  PutU32(&out[12], header.echo);
  PutU16(&out[16], header.hold);
  // Each direction of each link has its own key and an ever-growing counter, so a nonce is never
  // reused under one key.
  std::array<u8, 12> nonce{};
  PutU64(&nonce[4], header.counter);
  if (mbedtls_chachapoly_encrypt_and_tag(
          &m_context, payload.size(), nonce.data(), out.data(), DirectLink::HEADER_SIZE,
          reinterpret_cast<const u8*>(payload.data()), out.data() + DirectLink::HEADER_SIZE,
          out.data() + DirectLink::HEADER_SIZE + payload.size()) != 0)
  {
    return {};
  }
  return out;
}

std::optional<std::string> Cipher::Open(const u8* data, size_t size, const Header& header)
{
  const size_t length = size - DirectLink::HEADER_SIZE - DirectLink::TAG_SIZE;
  std::string payload(length, '\0');
  std::array<u8, 12> nonce{};
  PutU64(&nonce[4], header.counter);
  if (mbedtls_chachapoly_auth_decrypt(
          &m_context, length, nonce.data(), data, DirectLink::HEADER_SIZE,
          data + DirectLink::HEADER_SIZE + length, data + DirectLink::HEADER_SIZE,
          reinterpret_cast<u8*>(payload.data())) != 0)
  {
    return std::nullopt;
  }
  return payload;
}

std::vector<u8> Seal(const Key& key, const Header& header, std::string_view payload)
{
  Cipher cipher;
  if (!cipher.SetKey(key))
    return {};
  return cipher.Seal(header, payload);
}

std::optional<std::string> Open(const Key& key, const u8* data, size_t size, Header* header)
{
  if (!PeekHeader(data, size, header))
    return std::nullopt;
  Cipher cipher;
  if (!cipher.SetKey(key))
    return std::nullopt;
  return cipher.Open(data, size, *header);
}

bool ReplayWindow::Fresh(u64 counter) const
{
  if (counter == 0 || counter + 64 <= top)
    return false;
  return counter > top || !((seen >> (top - counter)) & 1);
}

void ReplayWindow::Take(u64 counter)
{
  if (counter > top)
  {
    seen = counter - top >= 64 ? 0 : seen << (counter - top);
    seen |= 1;
    top = counter;
  }
  else
  {
    seen |= u64{1} << (top - counter);
  }
}
}  // namespace Orca::Net::DirectCrypto
