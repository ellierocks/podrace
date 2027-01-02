// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/SharedFile.h"

#include <algorithm>
#include <cstdio>
#include <cstring>

#ifdef _WIN32
#include <Windows.h>
#else
#include <sys/file.h>
#include <sys/mman.h>
#endif

#include "Common/FileUtil.h"
#include "Common/StringUtil.h"

namespace Rollback
{
#ifdef _WIN32
// As in memory_file.rs.
constexpr std::string_view kPrefix = "memory:";
constexpr size_t kDataAt = 64 << 10;

static std::wstring NameOf(const std::string& place)
{
  return UTF8ToWString(place.substr(kPrefix.size()));
}

static std::wstring WriterOf(const std::string& place)
{
  return NameOf(place) + L"-writer";
}

// Part of a mapping.
class View
{
public:
  View(HANDLE mapping, u64 offset, size_t size)
  {
    const u64 from = kDataAt + offset;
    const size_t skip = from % kDataAt;
    m_view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, static_cast<DWORD>((from - skip) >> 32),
                           static_cast<DWORD>(from - skip), skip + size);
    data = m_view ? static_cast<u8*>(m_view) + skip : nullptr;
  }
  ~View()
  {
    if (m_view)
      UnmapViewOfFile(m_view);
  }
  View(const View&) = delete;
  View& operator=(const View&) = delete;

  u8* data;

private:
  void* m_view;
};

bool SharedFile::OpenMapping(const std::string& place)
{
  m_mapping = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, NameOf(place).c_str());
  if (!m_mapping)
    return false;
  void* const start = MapViewOfFile(m_mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, kDataAt);
  if (!start)
  {
    Close();
    return false;
  }
  m_length = static_cast<std::atomic<u64>*>(start);
  return true;
}
#endif

SharedFile::~SharedFile()
{
  Close();
}

bool SharedFile::OpenReader(const std::string& place)
{
  Close();
#ifdef _WIN32
  if (place.starts_with(kPrefix))
    return OpenMapping(place);
#endif
  if (!m_file.Open(place, "rb", File::SharedAccess::ReadWrite))
    return false;
  std::setvbuf(m_file.GetHandle(), nullptr, _IONBF, 0);
  return true;
}

bool SharedFile::OpenWriter(const std::string& place)
{
  Close();
#ifdef _WIN32
  if (place.starts_with(kPrefix))
  {
    // Gone with the process that has it, however that ends.
    m_writing = CreateMutexW(nullptr, FALSE, WriterOf(place).c_str());
    const bool other = GetLastError() == ERROR_ALREADY_EXISTS;
    if (m_writing && !other && OpenMapping(place))
      return true;
    Close();
    return false;
  }
#endif
  if (!File::Exists(place))
    File::IOFile(place, "ab", File::SharedAccess::ReadWrite);
  // Windows lets only one process write. Elsewhere the lock does that.
  m_file.Open(place, "r+b", File::SharedAccess::Read);
#ifndef _WIN32
  if (m_file.IsOpen() && flock(fileno(m_file.GetHandle()), LOCK_EX | LOCK_NB) != 0)
    m_file.Close();
#endif
  if (!m_file.IsOpen())
  {
    m_file.ClearError();
    return false;
  }
  std::setvbuf(m_file.GetHandle(), nullptr, _IONBF, 0);
  return true;
}

void SharedFile::Close()
{
  m_file.Close();
  m_file.ClearError();
#ifdef _WIN32
  if (m_length)
    UnmapViewOfFile(m_length);
  if (m_mapping)
    CloseHandle(m_mapping);
  if (m_writing)
    CloseHandle(m_writing);
  m_length = nullptr;
  m_mapping = m_writing = nullptr;
#endif
}

bool SharedFile::IsOpen() const
{
#ifdef _WIN32
  if (m_mapping)
    return true;
#endif
  return m_file.IsOpen();
}

bool SharedFile::IsBeingWritten(const std::string& place)
{
#ifdef _WIN32
  if (place.starts_with(kPrefix))
  {
    const HANDLE writing = OpenMutexW(SYNCHRONIZE, FALSE, WriterOf(place).c_str());
    if (writing)
      CloseHandle(writing);
    return writing != nullptr;
  }
#endif
  return File::Exists(place) && !SharedFile().OpenWriter(place);
}

u64 SharedFile::Size() const
{
#ifdef _WIN32
  if (m_length)
    return m_length->load(std::memory_order_acquire);
#endif
  return m_file.IsOpen() ? m_file.GetSize() : 0;
}

bool SharedFile::ReadAt(u64 offset, void* out, size_t size)
{
#ifdef _WIN32
  if (m_mapping)
  {
    const u64 length = Size();
    if (size > length || offset > length - size)
      return false;
    if (size == 0)
      return true;
    const View view(m_mapping, offset, size);
    if (view.data)
      std::memcpy(out, view.data, size);
    return view.data != nullptr;
  }
#endif
  m_file.ClearError();
  return m_file.Seek(static_cast<s64>(offset), File::SeekOrigin::Begin) &&
         m_file.ReadBytes(out, size);
}

bool SharedFile::Append(const void* data, size_t size)
{
#ifdef _WIN32
  if (m_mapping)
  {
    if (size == 0)
      return true;
    const u64 length = Size();
    // Fails past what the launcher made room for.
    const View view(m_mapping, length, size);
    if (!view.data || !VirtualAlloc(view.data, size, MEM_COMMIT, PAGE_READWRITE))
      return false;
    std::memcpy(view.data, data, size);
    m_length->store(length + size, std::memory_order_release);
    return true;
  }
#endif
  return m_file.Seek(0, File::SeekOrigin::End) && m_file.WriteBytes(data, size) && m_file.Flush();
}

bool SharedFile::Shorten(u64 size)
{
#ifdef _WIN32
  if (m_mapping)
  {
    m_length->store(std::min(size, Size()), std::memory_order_release);
    return true;
  }
#endif
  return m_file.Resize(size);
}

std::optional<std::vector<u8>> SharedFile::ReadAll(const std::string& place)
{
  SharedFile file;
  if (!file.OpenReader(place))
    return std::nullopt;
  std::vector<u8> bytes(file.Size());
  if (!file.ReadAt(0, bytes.data(), bytes.size()))
    return std::nullopt;
  return bytes;
}

SharedNumbers::~SharedNumbers()
{
  Close();
}

bool SharedNumbers::Open(const std::string& place)
{
  Close();
  void* view = nullptr;
#ifdef _WIN32
  HANDLE file = INVALID_HANDLE_VALUE;
  HANDLE mapping;
  u64 at = 0;
  if (place.starts_with(kPrefix))
  {
    at = kDataAt;
    mapping = OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, NameOf(place).c_str());
  }
  else
  {
    file = CreateFileW(UTF8ToWString(place).c_str(), GENERIC_READ | GENERIC_WRITE,
                       FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_ALWAYS,
                       FILE_ATTRIBUTE_NORMAL, nullptr);
    mapping = file == INVALID_HANDLE_VALUE ?
                  nullptr :
                  CreateFileMappingW(file, nullptr, PAGE_READWRITE, 0, kBytes, nullptr);
  }
  if (mapping)
  {
    view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, static_cast<DWORD>(at), kBytes);
    // Zeros until somebody writes there.
    if (view && at != 0 && !VirtualAlloc(view, kBytes, MEM_COMMIT, PAGE_READWRITE))
    {
      UnmapViewOfFile(view);
      view = nullptr;
    }
    CloseHandle(mapping);
  }
  if (file != INVALID_HANDLE_VALUE)
    CloseHandle(file);
#else
  if (!File::Exists(place))
    File::IOFile(place, "ab");
  File::IOFile file(place, "r+b");
  if (file.IsOpen() && (file.GetSize() >= kBytes || file.Resize(kBytes)))
  {
    view = mmap(nullptr, kBytes, PROT_READ | PROT_WRITE, MAP_SHARED, fileno(file.GetHandle()), 0);
    if (view == MAP_FAILED)
      view = nullptr;
  }
#endif
  if (view)
    m_all = {static_cast<std::atomic<u32>*>(view), kBytes / sizeof(u32)};
  return view != nullptr;
}

void SharedNumbers::Close()
{
  if (m_all.empty())
    return;
#ifdef _WIN32
  UnmapViewOfFile(m_all.data());
#else
  munmap(m_all.data(), kBytes);
#endif
  m_all = {};
}
}  // namespace Rollback
