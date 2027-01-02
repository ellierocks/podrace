// SPDX-License-Identifier: GPL-2.0-or-later
// What the launcher gives this game to read or to fill that is never on the disk (podrace/src/memory_file.rs). On Linux
// its place is a path under /proc, which opens as any file does. On Windows it's shared memory with a name, which begins
// with how many bytes it has. Any other path is a file.
#pragma once
#include <windows.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

enum { MEMORY_DATA_AT = 64 << 10 }; // Where the bytes begin on Windows. Views begin at multiples of it.

typedef struct {
    HANDLE file;               // Or NULL.
    HANDLE mapping;            // On Windows, or while a part of a file is mapped.
    volatile LONG64 *length;   // On Windows.
} MemoryFile;

static inline BOOL memory_file_is_open(const MemoryFile *f) { return f->file || f->mapping; }

static inline void memory_file_close(MemoryFile *f) {
    if (f->length)
        UnmapViewOfFile((const void *)f->length);
    if (f->mapping)
        CloseHandle(f->mapping);
    if (f->file)
        CloseHandle(f->file);
    *f = (MemoryFile){0};
}

static inline BOOL memory_file_open(MemoryFile *f, const WCHAR *place, BOOL write) {
    static const WCHAR shared[] = L"memory:";
    const unsigned begins = ARRAYSIZE(shared) - 1;
    *f = (MemoryFile){0};
    if (wcsncmp(place, shared, begins)) {
        HANDLE file = CreateFileW(place, GENERIC_READ | (write ? GENERIC_WRITE : 0), FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                  NULL, write ? OPEN_ALWAYS : OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
        if (file != INVALID_HANDLE_VALUE)
            f->file = file;
        return f->file != NULL;
    }
    const DWORD access = FILE_MAP_READ | FILE_MAP_WRITE;
    if (!(f->mapping = OpenFileMappingW(access, FALSE, place + begins)))
        return FALSE;
    if (!(f->length = MapViewOfFile(f->mapping, access, 0, 0, sizeof(*f->length))))
        memory_file_close(f);
    return f->mapping != NULL;
}

// Memory of this game's own, which it has until it closes it. It can't tell another game of it.
static inline BOOL memory_file_make(MemoryFile *f, uint64_t most) {
    most += MEMORY_DATA_AT;
    *f = (MemoryFile){0};
    f->mapping = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE | SEC_RESERVE, (DWORD)(most >> 32), (DWORD)most, NULL);
    if (f->mapping && ((f->length = MapViewOfFile(f->mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(*f->length))) == NULL ||
                       !VirtualAlloc((void *)f->length, sizeof(*f->length), MEM_COMMIT, PAGE_READWRITE)))
        memory_file_close(f);
    return f->mapping != NULL;
}

static inline uint64_t memory_file_length(const MemoryFile *f) {
    LARGE_INTEGER length = {0};
    if (f->length)
        return (uint64_t)InterlockedCompareExchange64((volatile LONG64 *)f->length, 0, 0);
    return f->file && GetFileSizeEx(f->file, &length) ? (uint64_t)length.QuadPart : 0;
}

// Part of it that stays in view until memory_file_unmap(). `at` is a multiple of MEMORY_DATA_AT, and all of it is there.
static inline void *memory_file_map(const MemoryFile *f, uint64_t at, uint32_t size) {
    if (f->length) {
        at += MEMORY_DATA_AT;
        return MapViewOfFile(f->mapping, FILE_MAP_READ | FILE_MAP_WRITE, (DWORD)(at >> 32), (DWORD)at, size);
    }
    HANDLE mapping = CreateFileMappingW(f->file, NULL, PAGE_READONLY, 0, 0, NULL);
    void *view = mapping ? MapViewOfFile(mapping, FILE_MAP_READ, (DWORD)(at >> 32), (DWORD)at, size) : NULL;
    if (mapping)
        CloseHandle(mapping);
    return view;
}

static inline void memory_file_unmap(const void *view) { UnmapViewOfFile(view); }

static inline BOOL memory_file_read(const MemoryFile *f, uint64_t at, void *to, uint32_t size) {
    if (!size)
        return TRUE;
    if (!f->length) {
        OVERLAPPED where = {.Offset = (DWORD)at, .OffsetHigh = (DWORD)(at >> 32)};
        DWORD got;
        return ReadFile(f->file, to, size, &got, &where) && got == size;
    }
    const uint64_t length = memory_file_length(f);
    if (at > length || size > length - at)
        return FALSE;
    const uint32_t skip = at % MEMORY_DATA_AT;
    const BYTE *view = memory_file_map(f, at - skip, skip + size);
    if (!view)
        return FALSE;
    memcpy(to, view + skip, size);
    UnmapViewOfFile(view);
    return TRUE;
}

// At its end or before that. FALSE if there is no room.
static inline BOOL memory_file_write(const MemoryFile *f, uint64_t at, const void *from, uint32_t size) {
    if (!size)
        return TRUE;
    if (!f->length) {
        OVERLAPPED where = {.Offset = (DWORD)at, .OffsetHigh = (DWORD)(at >> 32)};
        DWORD done;
        return WriteFile(f->file, from, size, &done, &where) && done == size;
    }
    const uint32_t skip = at % MEMORY_DATA_AT;
    BYTE *view = memory_file_map(f, at - skip, skip + size);
    if (!view)
        return FALSE;
    // The launcher only reserved it.
    BOOL good = VirtualAlloc(view + skip, size, MEM_COMMIT, PAGE_READWRITE) != NULL;
    if (good)
        memcpy(view + skip, from, size);
    UnmapViewOfFile(view);
    if (good && at + size > memory_file_length(f))
        InterlockedExchange64(f->length, (LONG64)(at + size));
    return good;
}

// All of what is there, to free(), or NULL. Ends with a 0 that `size` doesn't count.
static inline uint8_t *memory_file_all(const WCHAR *place, uint32_t most, uint32_t *size) {
    MemoryFile f;
    if (!memory_file_open(&f, place, FALSE))
        return NULL;
    const uint64_t length = memory_file_length(&f);
    uint8_t *all = length <= most ? malloc((size_t)length + 1) : NULL;
    if (all && !memory_file_read(&f, 0, all, (uint32_t)length)) {
        free(all);
        all = NULL;
    }
    if (all) {
        all[length] = 0;
        *size = (uint32_t)length;
    }
    memory_file_close(&f);
    return all;
}
