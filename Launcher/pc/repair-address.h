// SPDX-License-Identifier: GPL-2.0-or-later
//
// Tells a system object's address from a number that happens to look like one.
#pragma once
#include <windows.h>

// What the system said about the last places that were asked about. Each answer covers the whole stretch of
// memory around a place, and asking takes as long as comparing a few pages.
enum { REGIONS = 64, TABLES = 32 };
typedef struct {
    DWORD start, end;
    BOOL readable, image, code;
} Region;
typedef struct {
    Region list[REGIONS];
    unsigned count, next, last;
    DWORD tables[TABLES]; // The start of one or more kinds of object each.
    unsigned table_count;
} RegionCache;

static const Region *find_region(RegionCache *cache, DWORD address) {
    static const Region nowhere;
    if (cache->count && address >= cache->list[cache->last].start && address <= cache->list[cache->last].end)
        return &cache->list[cache->last];
    for (unsigned i = 0; i < cache->count; ++i)
        if (address >= cache->list[i].start && address <= cache->list[i].end) {
            cache->last = i;
            return &cache->list[i];
        }
    MEMORY_BASIC_INFORMATION about;
    if (!VirtualQuery((void *)address, &about, sizeof(about)))
        return &nowhere;
    cache->last = cache->next;
    cache->next = (cache->next + 1) % REGIONS;
    if (cache->count < REGIONS)
        ++cache->count;
    Region *r = &cache->list[cache->last];
    r->start = (DWORD)about.BaseAddress;
    r->end = r->start + (about.RegionSize - 1);
    r->readable = about.State == MEM_COMMIT && !(about.Protect & (PAGE_NOACCESS | PAGE_GUARD));
    r->image = about.Type == MEM_IMAGE;
    r->code = r->readable && (about.Protect & (PAGE_EXECUTE | PAGE_EXECUTE_READ |
                                               PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY));
    return r;
}

// Whether a library has an object's methods here: the addresses of QueryInterface, AddRef and Release come first.
static BOOL method_table(RegionCache *cache, DWORD table) {
    DWORD methods[3];
    for (unsigned i = 0; i < cache->table_count; ++i)
        if (cache->tables[i] == table)
            return TRUE;
    const Region *r = find_region(cache, table);
    if (!r->readable || !r->image ||
        !ReadProcessMemory(GetCurrentProcess(), (void *)table, methods, sizeof(methods), NULL))
        return FALSE;
    for (unsigned i = 0; i < ARRAYSIZE(methods); ++i)
        if (!find_region(cache, methods[i])->code)
            return FALSE;
    if (cache->table_count < TABLES)
        cache->tables[cache->table_count++] = table;
    return TRUE;
}

// A Direct3D object is on a heap and starts with the address of a table in a library. The game also packs
// floats at odd places, so a word of one can be any number, including an address inside a library. Everything
// is read through the system, as another thread may be freeing it.
static BOOL system_object_in(RegionCache *cache, DWORD value) {
    DWORD table;
    const Region *r = find_region(cache, value);
    return r->readable && !r->image &&
           ReadProcessMemory(GetCurrentProcess(), (void *)value, &table, sizeof(table), NULL) &&
           method_table(cache, table);
}

// Main-thread address checks. Encoders each have their own cache.
static RegionCache region;
static inline BOOL system_object(DWORD value) { return system_object_in(&region, value); }
