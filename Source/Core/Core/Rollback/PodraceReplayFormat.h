// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <cstring>
#include <string>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/IOFile.h"
#include "Core/Orca/Session/Session.h"
#include "Core/Rollback/PodraceReplay.h"

// A replay file's layout, for its writer (PodraceReplayWriter.cpp) and reader (PodraceReplay.cpp).
// Only those two include this.
namespace Rollback::PodraceReplay
{
constexpr size_t kHeaderSize = 8;
constexpr size_t kChunkHeaderSize = 5;
constexpr size_t kFramesPrefixSize = 8;
constexpr size_t kStatePrefixSize = 16;
constexpr size_t kPadBytes = sizeof(Orca::Net::Pad);
constexpr char kFooterMagic[4] = {'E', 'N', 'D', 'R'};
constexpr int kZstdLevel = 3;
// MEM1 (24 MiB) + ARAM (16 MiB) + FakeVMEM (32 MiB) + device state is well under 256 MiB.
constexpr size_t kMaxStateRawBytes = 256ull << 20;
// Packed GL5E GCI records from Slot A fit comfortably well under 4 MiB.
constexpr size_t kMaxConsoleSaveBytes = 4ull << 20;

inline void AppendU16(std::vector<u8>& out, u16 value)
{
  out.push_back(static_cast<u8>(value & 0xff));
  out.push_back(static_cast<u8>((value >> 8) & 0xff));
}

inline void AppendU32(std::vector<u8>& out, u32 value)
{
  out.push_back(static_cast<u8>(value & 0xff));
  out.push_back(static_cast<u8>((value >> 8) & 0xff));
  out.push_back(static_cast<u8>((value >> 16) & 0xff));
  out.push_back(static_cast<u8>((value >> 24) & 0xff));
}

inline void AppendU64(std::vector<u8>& out, u64 value)
{
  for (int i = 0; i < 8; ++i)
    out.push_back(static_cast<u8>((value >> (i * 8)) & 0xff));
}

inline u16 ReadU16(const u8* data)
{
  return static_cast<u16>(data[0]) | (static_cast<u16>(data[1]) << 8);
}

inline u32 ReadU32(const u8* data)
{
  return static_cast<u32>(data[0]) | (static_cast<u32>(data[1]) << 8) |
         (static_cast<u32>(data[2]) << 16) | (static_cast<u32>(data[3]) << 24);
}

inline u64 ReadU64(const u8* data)
{
  u64 value = 0;
  for (int i = 0; i < 8; ++i)
    value |= static_cast<u64>(data[i]) << (i * 8);
  return value;
}

// Whether `path` is a replay file, as opposed to an old text recording.
bool HasMagic(const std::string& path);
// Reads the initial META and CODES chunks from a launcher-created PODR v2 file.
void ReadHeaderMetadata(const std::string& path, std::string* meta_json, std::vector<u8>* codes);
}  // namespace Rollback::PodraceReplay
