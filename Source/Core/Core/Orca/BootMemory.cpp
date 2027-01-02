// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/BootMemory.h"

#include <atomic>
#include <cstdio>
#include <new>

#ifdef _WIN32
#include <windows.h>
#endif

#include "Common/CommonTypes.h"
#include "Common/Logging/LogManager.h"
#include "Core/Orca/GpuDiagnostics.h"
#include "Core/Orca/Status.h"

namespace Orca::BootMemory
{
namespace
{
std::atomic<bool> s_first_frame{false};
}

void BeginBoot()
{
  s_first_frame.store(false, std::memory_order_relaxed);
  LogMemory();
#ifdef _WIN32
  GpuDiagnostics::ResetShaderCounts();
#endif
}

void FirstFrame()
{
  s_first_frame.store(true, std::memory_order_relaxed);
}

unsigned long long Available()
{
#ifdef _WIN32
  MEMORYSTATUSEX memory{};
  memory.dwLength = sizeof(memory);
  return GlobalMemoryStatusEx(&memory) ? memory.ullAvailPhys : 0;
#else
  unsigned long long available = 0;
  if (std::FILE* const file = std::fopen("/proc/meminfo", "r"))
  {
    char line[256];
    while (std::fgets(line, sizeof(line), file) &&
           std::sscanf(line, "MemAvailable: %llu kB", &available) != 1)
    {
    }
    std::fclose(file);
  }
  return available * 1024;
#endif
}

void LogMemory()
{
  constexpr u64 MB = 1024 * 1024;
  char line[160];
#ifdef _WIN32
  GpuDiagnostics::LogMemory(true);
  MEMORYSTATUSEX memory{};
  memory.dwLength = sizeof(memory);
  if (!GlobalMemoryStatusEx(&memory))
    return;
  std::snprintf(line, sizeof(line), "memory: total %llu MB, available %llu MB, commit %llu/%llu MB",
                static_cast<unsigned long long>(memory.ullTotalPhys / MB),
                static_cast<unsigned long long>(memory.ullAvailPhys / MB),
                static_cast<unsigned long long>((memory.ullTotalPageFile - memory.ullAvailPageFile) /
                                                MB),
                static_cast<unsigned long long>(memory.ullTotalPageFile / MB));
#else
  u64 total = 0, available = 0;
  std::FILE* const file = std::fopen("/proc/meminfo", "r");
  if (!file)
    return;
  char meminfo_line[256];
  while (std::fgets(meminfo_line, sizeof(meminfo_line), file))
  {
    unsigned long long kb = 0;
    if (std::sscanf(meminfo_line, "MemTotal: %llu kB", &kb) == 1)
      total = kb * 1024;
    else if (std::sscanf(meminfo_line, "MemAvailable: %llu kB", &kb) == 1)
      available = kb * 1024;
  }
  std::fclose(file);
  std::snprintf(line, sizeof(line), "memory: total %llu MB, available %llu MB",
                static_cast<unsigned long long>(total / MB),
                static_cast<unsigned long long>(available / MB));
#endif
  // Boot/error diagnostics go through the normal listeners even with category filtering off.
  if (auto* const logs = Common::Log::LogManager::GetInstance())
  {
    logs->LogWithFullPath(Common::Log::LogLevel::LNOTICE, Common::Log::LogType::ROLLBACK,
                          "Orca/BootMemory.cpp", 0, line);
  }
}

bool Run(void (*step)(void*), void* context)
{
  try
  {
    step(context);
    return true;
  }
  catch (const std::bad_alloc&)
  {
    if (!AllocationFailed())
      throw;
    return false;
  }
}

bool AllocationFailed()
{
  if (s_first_frame.load(std::memory_order_relaxed))
    return false;
  Status::Error("low_memory", "Your PC ran out of memory while starting the game. Close other apps "
                              "first.");
  return true;
}
}  // namespace Orca::BootMemory
