// SPDX-License-Identifier: GPL-2.0-or-later
#define _WIN32_WINNT 0x0a00
#include "game-start.h"
#include "stock.h"
#include <stdio.h>

// Keep the game's own thread on the fast cores of a processor that also has slow ones. Windows may
// move it to a slow one, above all while its window isn't in front.
//
// The usual fix for old games is a single core. JP 1.0 doesn't need it: its four clock reads take
// Podrace's clock (hooks.c), its file worker waits for an event and its sound worker sleeps. A game
// that has to wait for one core while others are free only stutters: held to one, linked games on
// busy PCs drew 19 late pictures in play, up to 211 ms, against none and 23 ms when free to move.

// The IDs of the fastest processors, or 0 if all are as fast, or too few are to choose from.
static ULONG fast_cpus(const BYTE *info, DWORD size, WORD group, ULONG *ids, ULONG most) {
    BYTE best = 0;
    ULONG count = 0, all = 0;
    for (DWORD at = 0; at < size;) {
        const SYSTEM_CPU_SET_INFORMATION *set = (const void *)(info + at);
        if (size - at < sizeof(*set) || set->Size < sizeof(*set) || set->Size > size - at)
            return 0;
        at += set->Size;
        if (set->Type != CpuSetInformation || set->CpuSet.Group != group ||
            (set->CpuSet.Allocated && !set->CpuSet.AllocatedToTargetProcess))
            continue;
        ++all;
        if (set->CpuSet.EfficiencyClass > best) {
            best = set->CpuSet.EfficiencyClass;
            count = 0;
        }
        if (set->CpuSet.EfficiencyClass == best && count < most)
            ids[count++] = set->CpuSet.Id;
    }
    return count > 1 && count < all ? count : 0;
}

// Sets *count to how many processors the game's thread was kept to.
static const char *keep_to_fast(ULONG *count) {
    HANDLE game = GetCurrentProcess(), thread = GetCurrentThread();
    HMODULE kernel = GetModuleHandleW(L"kernel32.dll");
    typedef BOOL(WINAPI * Get)(HANDLE, ULONG *, ULONG, ULONG *);
    typedef BOOL(WINAPI * Set)(HANDLE, const ULONG *, ULONG);
    typedef BOOL(WINAPI * Query)(SYSTEM_CPU_SET_INFORMATION *, ULONG, ULONG *, HANDLE, ULONG);
    // Not in Windows 8 or older Wine.
    Get chosen = (void *)GetProcAddress(kernel, "GetProcessDefaultCpuSets");
    Set choose = (void *)GetProcAddress(kernel, "SetThreadSelectedCpuSets");
    Query query = (void *)GetProcAddress(kernel, "GetSystemCpuSetInformation");
    GROUP_AFFINITY affinity;
    DWORD_PTR process, system;
    ULONG ids[256], size = 0, already = 0;
    if (on_wine() || !chosen || !choose || !query)
        return "left to the system";
    if (!GetThreadGroupAffinity(thread, &affinity) || !GetProcessAffinityMask(game, &process, &system))
        return "unknown";
    if (process != system || !chosen(game, NULL, 0, &already) || already)
        return "chosen by the player";
    query(NULL, 0, &size, game, 0);
    BYTE *info = size ? malloc(size) : NULL;
    if (info && query((void *)info, size, &size, game, 0))
        *count = fast_cpus(info, size, affinity.Group, ids, ARRAYSIZE(ids));
    free(info);
    if (!*count)
        return "all alike";
    return choose(thread, ids, *count) ? "the fast ones" : "could not be chosen";
}

// D3DKMT_SCHEDULINGPRIORITYCLASS. Higher needs an administrator.
enum { GPU_BELOW_NORMAL = 1, GPU_ABOVE_NORMAL = 3 };
static LONG gpu_priority(int priority) {
    typedef LONG(WINAPI * SetGpuClass)(HANDLE, int);
    SetGpuClass set = (void *)GetProcAddress(GetModuleHandleW(L"gdi32.dll"), "D3DKMTSetProcessSchedulingPriorityClass");
    return set ? set(GetCurrentProcess(), priority) : -1;
}

// Another program that wants the processor or the GPU in the few milliseconds between a step's start and
// its picture makes that picture late. Windows' own scheduler for games lets this thread go first. It
// sleeps most of each frame, so it holds nothing else up.
static void go_first(void) {
    if (on_wine())
        return;
    typedef HANDLE(WINAPI * Join)(LPCWSTR, DWORD *);
    HMODULE avrt = LoadLibraryExW(L"avrt.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    Join join = avrt ? (void *)GetProcAddress(avrt, "AvSetMmThreadCharacteristicsW") : NULL;
    DWORD task = 0;
    const char *how = "Games";
    if (!join || !join(L"Games", &task))
        how = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) ? "refused, priority HIGHEST"
                                                                             : "refused";
    LONG gpu = gpu_priority(GPU_ABOVE_NORMAL);
    fprintf(stderr, "Podrace PC: scheduling: mmcss=%s gpu_priority=%s(0x%08lx)\n", how,
            gpu ? "refused" : "above normal", (unsigned long)gpu);
}

// A game that plays for a video, or ahead of one that is watched, is in no hurry. Its whole process has a lower
// priority already (replay.c).
static void go_last(void) {
    if (on_wine())
        return;
    LONG gpu = gpu_priority(GPU_BELOW_NORMAL);
    fprintf(stderr, "Podrace PC: scheduling: gpu_priority=%s(0x%08lx)\n", gpu ? "refused" : "below normal",
            (unsigned long)gpu);
}

void game_affinity(BOOL shown) {
    ULONG count = 0;
    const char *result = keep_to_fast(&count);
    fprintf(stderr, "Podrace PC: processors for the game: %s (%lu)\n", result, count);
    if (shown)
        go_first();
    else
        go_last();
}
