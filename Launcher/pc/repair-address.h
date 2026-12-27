// SPDX-License-Identifier: GPL-2.0-or-later
//
// Tells a system object's address from a number that happens to look like one.
#pragma once
#include <windows.h>

typedef struct {
    DWORD start, end;
    BOOL readable, image, code;
} RegionCache;

static void find_region(RegionCache *cache, DWORD address) {
    if (address >= cache->start && address <= cache->end)
        return;
    MEMORY_BASIC_INFORMATION about;
    memset(cache, 0, sizeof(*cache));
    if (!VirtualQuery((void *)address, &about, sizeof(about)))
        return;
    cache->start = (DWORD)about.BaseAddress;
    cache->end = cache->start + (about.RegionSize - 1);
    cache->readable = about.State == MEM_COMMIT && !(about.Protect & (PAGE_NOACCESS | PAGE_GUARD));
    cache->image = about.Type == MEM_IMAGE;
    cache->code = cache->readable && (about.Protect & (PAGE_EXECUTE | PAGE_EXECUTE_READ |
                                                       PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY));
}

// A Direct3D object is on a heap and starts with the address of a table in a library, which starts
// with the addresses of its QueryInterface, AddRef and Release. The game also packs floats at odd
// places, so a word of one can be any number, including an address inside a library. Everything is
// read through the system, as another thread may be freeing it.
static BOOL system_object_in(RegionCache *cache, DWORD value) {
    DWORD table, methods[3];
    find_region(cache, value);
    if (!cache->readable || cache->image ||
        !ReadProcessMemory(GetCurrentProcess(), (void *)value, &table, sizeof(table), NULL))
        return FALSE;
    find_region(cache, table);
    if (!cache->readable || !cache->image ||
        !ReadProcessMemory(GetCurrentProcess(), (void *)table, methods, sizeof(methods), NULL))
        return FALSE;
    for (unsigned i = 0; i < ARRAYSIZE(methods); ++i) {
        find_region(cache, methods[i]);
        if (!cache->code)
            return FALSE;
    }
    return TRUE;
}

// Main-thread address checks. Encoders each have their own cache.
static RegionCache region;
static inline BOOL system_object(DWORD value) { return system_object_in(&region, value); }
