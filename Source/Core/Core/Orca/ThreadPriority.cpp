// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

// Orca::PrioritizeThread (Profile.h): raises the priority of the threads on the input path. Kept
// out of Profile.cpp so the platform headers stay out of there.

#include "Core/Orca/Profile.h"

#if defined(_WIN32)
#include <windows.h>
#include <processthreadsapi.h>
#elif defined(__linux__)
#include <cerrno>
#include <sys/resource.h>
#endif

#include "Common/Logging/Log.h"
#include "Core/Rollback/Diag.h"
#include "Core/Rollback/Harness.h"
#include "Core/Rollback/LinkMatch.h"
#include "Core/Rollback/LinkReplay.h"
#include "Core/Rollback/VideoExport.h"

namespace Orca
{
namespace
{
[[maybe_unused]] const char* Name(LatencyThread thread)
{
  switch (thread)
  {
  case LatencyThread::Cpu:
    return "CPU";
  case LatencyThread::Room:
    return "link";
  }
  return "?";
}

bool Wanted(LatencyThread thread)
{
  // A game that nobody sees is in no hurry, and the launcher started it at a lower priority.
  if (!SessionActive() || Rollback::LinkReplay::Preparing() || Rollback::VideoExport::Wanted())
    return false;
  const std::string knob = GetEnv("ORCA_THREAD_QOS");
  if (knob == "0")
    return false;
  if (knob == "1" || thread != LatencyThread::Cpu)
    return true;
  // An unpaced harness run (no link, no YG_THROTTLE) runs flat out, so it must not hold a
  // core at interactive priority.
  return !Rollback::Harness::Active() || Rollback::LinkMatch::Enabled() ||
         Rollback::Diag::KeepThrottle();
}
}  // namespace

void PrioritizeThread(LatencyThread thread)
{
  if (!Wanted(thread))
    return;
#if defined(_WIN32)
  // The CPU thread runs flat out, so one notch up; the network threads mostly wait and should wake
  // at once. EcoQoS is also turned off per thread.
  const bool ok = SetThreadPriority(GetCurrentThread(), thread == LatencyThread::Cpu ?
                                                            THREAD_PRIORITY_ABOVE_NORMAL :
                                                            THREAD_PRIORITY_HIGHEST) != 0;
  THREAD_POWER_THROTTLING_STATE throttling{};
  throttling.Version = THREAD_POWER_THROTTLING_CURRENT_VERSION;
  throttling.ControlMask = THREAD_POWER_THROTTLING_EXECUTION_SPEED;
  throttling.StateMask = 0;
  SetThreadInformation(GetCurrentThread(), ThreadPowerThrottling, &throttling, sizeof(throttling));
  NOTICE_LOG_FMT(CORE, "Orca: {} thread at raised priority{}", Name(thread),
                 ok ? "" : " (refused)");
#elif defined(__linux__)
  // Opportunistically raise priority when RLIMIT_NICE permits (e.g. under gamemoderun or
  // configured audio/realtime limits); silently stay at default priority if unprivileged.
  const int target = thread == LatencyThread::Cpu ? -4 : -8;
  errno = 0;
  if (setpriority(PRIO_PROCESS, 0, target) == 0)
    NOTICE_LOG_FMT(CORE, "Orca: {} thread at nice {}", Name(thread), target);
#endif
}

void GiveWayOnGpu()
{
#if defined(_WIN32)
  using SetClass = LONG(WINAPI*)(HANDLE, int);
  constexpr int BELOW_NORMAL = 1;  // D3DKMT_SCHEDULINGPRIORITYCLASS_BELOW_NORMAL
  const HMODULE gdi = LoadLibraryExW(L"gdi32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
  const auto set = reinterpret_cast<SetClass>(
      gdi ? GetProcAddress(gdi, "D3DKMTSetProcessSchedulingPriorityClass") : nullptr);
  const LONG result = set ? set(GetCurrentProcess(), BELOW_NORMAL) : -1;
  NOTICE_LOG_FMT(CORE, "Orca: below others on the GPU{}", result == 0 ? "" : " (refused)");
#endif
}
}  // namespace Orca
