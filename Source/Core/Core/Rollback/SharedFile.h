// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <atomic>
#include <cstddef>
#include <optional>
#include <span>
#include <string>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/IOFile.h"

// What the launcher and its emulators hand each other for a replay is only in memory, so that the
// recording is the one file there ever is. The launcher makes it and gives its place, and the
// system frees it once the last of them is gone (Launcher/podrace/src/memory_file.rs).
//
// On Linux that is a file without a name, which opens as any other under /proc. On Windows it is
// shared memory with a name, "memory:NAME", which begins with its length (kDataAt bytes). A place
// can be an ordinary file too.
namespace Rollback
{
class SharedFile
{
public:
  SharedFile() = default;
  ~SharedFile();
  SharedFile(const SharedFile&) = delete;
  SharedFile& operator=(const SharedFile&) = delete;

  bool OpenReader(const std::string& place);
  // Only one process at a time can have it open for writing.
  bool OpenWriter(const std::string& place);
  void Close();
  bool IsOpen() const;
  static bool IsBeingWritten(const std::string& place);

  u64 Size() const;
  bool ReadAt(u64 offset, void* out, size_t size);
  // Writer: after what is there.
  bool Append(const void* data, size_t size);
  // Writer: drops what is after `size`.
  bool Shorten(u64 size);

  static std::optional<std::vector<u8>> ReadAll(const std::string& place);

private:
  mutable File::IOFile m_file;
#ifdef _WIN32
  bool OpenMapping(const std::string& place);
  void* m_mapping = nullptr;
  void* m_writing = nullptr;
  std::atomic<u64>* m_length = nullptr;
  u64 m_most = 0;
#endif
};

// Reads one from start to end, in place of an IOFile.
class SharedFileCursor
{
public:
  explicit SharedFileCursor(const std::string& place) { m_file.OpenReader(place); }
  bool IsOpen() const { return m_file.IsOpen(); }
  u64 GetSize() const { return m_file.Size(); }
  bool Seek(u64 offset)
  {
    m_at = offset;
    return true;
  }
  bool ReadBytes(void* out, size_t size)
  {
    if (!m_file.ReadAt(m_at, out, size))
      return false;
    m_at += size;
    return true;
  }

private:
  SharedFile m_file;
  u64 m_at = 0;
};

// Numbers that several processes see and change at once, at a place of their own.
class SharedNumbers
{
public:
  SharedNumbers() = default;
  ~SharedNumbers();
  SharedNumbers(const SharedNumbers&) = delete;
  SharedNumbers& operator=(const SharedNumbers&) = delete;

  // All are 0 in a new one.
  bool Open(const std::string& place);
  void Close();
  // Empty while it isn't open.
  std::span<std::atomic<u32>> All() const { return m_all; }

  static constexpr size_t kBytes = 64 << 10;

private:
  std::span<std::atomic<u32>> m_all;
};
}  // namespace Rollback
