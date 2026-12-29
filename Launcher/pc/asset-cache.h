// SPDX-License-Identifier: GPL-2.0-or-later
// Lazily allocated, hash-indexed, circular-ring asset cache with optional
// background pre-read for immutable loose files.
#pragma once

#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <windows.h>

enum {
    ASSET_CACHE_PATH_MAX = 260,
    ASSET_CACHE_PREREAD_MAX_DEPTH = 8,
    ASSET_CACHE_PREREAD_MAX_FILE = 1024 * 1024,
    ASSET_CACHE_MISS = 0,
    ASSET_CACHE_HIT = 1,
    ASSET_CACHE_TOO_SMALL = 2,
};

#define ASSET_CACHE_EMPTY UINT32_MAX

typedef struct {
    uint32_t hash;
    uint32_t offset;
    uint32_t size;
    uint16_t path_len;
    char path[ASSET_CACHE_PATH_MAX];
} AssetCacheEntry;

typedef struct {
    SRWLOCK lock;
    uint32_t byte_cap;
    uint32_t slot_cap;
    uint32_t table_cap;
    BYTE *data;
    AssetCacheEntry *entries;
    uint32_t *table;
    uint32_t write_pos;
    uint32_t head;
    uint32_t tail;
    uint32_t count;

    volatile LONG preread_started;
    volatile LONG preread_stop;
    volatile LONG preread_done;
    HANDLE preread_thread;
    uint32_t preread_budget;
    uint32_t preread_bytes;
    uint32_t preread_files;
    size_t preread_key_offset;
    char preread_root[ASSET_CACHE_PATH_MAX];
    char preread_ext[16];
} AssetCache;

#define ASSET_CACHE_INIT(bytes, slots) \
    { .lock = SRWLOCK_INIT, .byte_cap = (bytes), .slot_cap = (slots) }

static inline BOOL asset_path_has_prefix(const char *path, const char *prefix) {
    if (!path || !prefix)
        return FALSE;
    for (; *prefix; ++path, ++prefix) {
        unsigned char a = (unsigned char)*path;
        unsigned char b = (unsigned char)*prefix;
        if (!a)
            return FALSE;
        if (a == '/')
            a = '\\';
        if (b == '/')
            b = '\\';
        if (a >= 'A' && a <= 'Z')
            a = (unsigned char)(a - 'A' + 'a');
        if (b >= 'A' && b <= 'Z')
            b = (unsigned char)(b - 'A' + 'a');
        if (a != b)
            return FALSE;
    }
    return TRUE;
}

static inline BOOL asset_path_has_suffix(const char *path, const char *suffix) {
    if (!path || !suffix || !suffix[0])
        return TRUE;
    size_t plen = strlen(path), slen = strlen(suffix);
    if (plen < slen)
        return FALSE;
    const char *p = path + (plen - slen);
    for (size_t i = 0; i < slen; ++i) {
        unsigned char a = (unsigned char)p[i];
        unsigned char b = (unsigned char)suffix[i];
        if (a >= 'A' && a <= 'Z')
            a = (unsigned char)(a - 'A' + 'a');
        if (b >= 'A' && b <= 'Z')
            b = (unsigned char)(b - 'A' + 'a');
        if (a != b)
            return FALSE;
    }
    return TRUE;
}

static inline size_t asset_normalize_path(const char *in, char *out, size_t cap,
                                          uint32_t *hash_out) {
    if (!in || !in[0] || cap < 2)
        return 0;
    uint32_t h = 2166136261u;
    size_t len = 0;
    for (const unsigned char *p = (const unsigned char *)in; *p; ++p) {
        if (len + 1 >= cap)
            return 0;
        unsigned char c = *p;
        if (c == '/')
            c = '\\';
        else if (c >= 'A' && c <= 'Z')
            c = (unsigned char)(c - 'A' + 'a');
        out[len++] = (char)c;
        h = (h ^ c) * 16777619u;
    }
    out[len] = '\0';
    if (hash_out)
        *hash_out = h;
    return len;
}

static inline BOOL asset_cache_alloc_locked(AssetCache *c) {
    if (c->data)
        return TRUE;
    if (!c->byte_cap || !c->slot_cap)
        return FALSE;
    uint32_t table_cap = 16;
    uint32_t need = c->slot_cap <= (UINT32_MAX / 2) ? c->slot_cap * 2 : c->slot_cap;
    while (table_cap < need && table_cap <= (UINT32_MAX / 2))
        table_cap <<= 1;
    if (table_cap <= c->slot_cap)
        return FALSE;

    BYTE *data = VirtualAlloc(NULL, c->byte_cap, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    AssetCacheEntry *entries = VirtualAlloc(NULL, (size_t)c->slot_cap * sizeof(AssetCacheEntry),
                                            MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    uint32_t *table = VirtualAlloc(NULL, (size_t)table_cap * sizeof(uint32_t),
                                   MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
    if (!data || !entries || !table) {
        if (data)
            VirtualFree(data, 0, MEM_RELEASE);
        if (entries)
            VirtualFree(entries, 0, MEM_RELEASE);
        if (table)
            VirtualFree(table, 0, MEM_RELEASE);
        return FALSE;
    }
    for (uint32_t i = 0; i < table_cap; ++i)
        table[i] = ASSET_CACHE_EMPTY;
    c->data = data;
    c->entries = entries;
    c->table = table;
    c->table_cap = table_cap;
    c->write_pos = 0;
    c->head = 0;
    c->tail = 0;
    c->count = 0;
    return TRUE;
}

static inline uint32_t asset_cache_find_locked(const AssetCache *c, uint32_t hash,
                                               const char *norm, size_t len) {
    if (!c->table || !c->count)
        return ASSET_CACHE_EMPTY;
    uint32_t mask = c->table_cap - 1;
    uint32_t pos = hash & mask;
    for (;;) {
        uint32_t idx = c->table[pos];
        if (idx == ASSET_CACHE_EMPTY)
            return ASSET_CACHE_EMPTY;
        const AssetCacheEntry *e = &c->entries[idx];
        if (e->hash == hash && e->path_len == len && memcmp(e->path, norm, len) == 0)
            return idx;
        pos = (pos + 1) & mask;
    }
}

static inline void asset_cache_table_insert_locked(AssetCache *c, uint32_t idx, uint32_t hash) {
    uint32_t mask = c->table_cap - 1;
    uint32_t pos = hash & mask;
    while (c->table[pos] != ASSET_CACHE_EMPTY)
        pos = (pos + 1) & mask;
    c->table[pos] = idx;
}

static inline void asset_cache_table_remove_locked(AssetCache *c, uint32_t idx, uint32_t hash) {
    uint32_t mask = c->table_cap - 1;
    uint32_t pos = hash & mask;
    while (c->table[pos] != ASSET_CACHE_EMPTY) {
        if (c->table[pos] == idx)
            break;
        pos = (pos + 1) & mask;
    }
    if (c->table[pos] != idx)
        return;
    // Backward-shift subsequent cluster entries so deletion leaves no tombstones.
    uint32_t hole = pos;
    for (;;) {
        pos = (pos + 1) & mask;
        uint32_t next = c->table[pos];
        if (next == ASSET_CACHE_EMPTY) {
            c->table[hole] = ASSET_CACHE_EMPTY;
            return;
        }
        uint32_t home = c->entries[next].hash & mask;
        if (((hole - home) & mask) < ((pos - home) & mask)) {
            c->table[hole] = next;
            hole = pos;
        }
    }
}

static inline void asset_cache_evict_head_locked(AssetCache *c) {
    if (c->count == 0)
        return;
    uint32_t idx = c->head;
    asset_cache_table_remove_locked(c, idx, c->entries[idx].hash);
    c->head = (c->head + 1) % c->slot_cap;
    --c->count;
    if (c->count == 0)
        c->write_pos = 0;
}

static inline BOOL asset_cache_contains(AssetCache *c, const char *path) {
    char norm[ASSET_CACHE_PATH_MAX];
    uint32_t hash = 0;
    size_t len = asset_normalize_path(path, norm, sizeof(norm), &hash);
    if (!len)
        return FALSE;
    AcquireSRWLockShared(&c->lock);
    BOOL found = asset_cache_find_locked(c, hash, norm, len) != ASSET_CACHE_EMPTY;
    ReleaseSRWLockShared(&c->lock);
    return found;
}

static inline int asset_cache_get(AssetCache *c, const char *path, void *dst, int capacity,
                                  int *size_out) {
    char norm[ASSET_CACHE_PATH_MAX];
    uint32_t hash = 0;
    size_t len = asset_normalize_path(path, norm, sizeof(norm), &hash);
    if (!len)
        return ASSET_CACHE_MISS;
    AcquireSRWLockShared(&c->lock);
    uint32_t idx = asset_cache_find_locked(c, hash, norm, len);
    if (idx == ASSET_CACHE_EMPTY) {
        ReleaseSRWLockShared(&c->lock);
        return ASSET_CACHE_MISS;
    }
    const AssetCacheEntry *e = &c->entries[idx];
    if (!dst || capacity < 0 || (uint32_t)capacity < e->size) {
        ReleaseSRWLockShared(&c->lock);
        return ASSET_CACHE_TOO_SMALL;
    }
    memcpy(dst, c->data + e->offset, e->size);
    if (size_out)
        *size_out = (int)e->size;
    ReleaseSRWLockShared(&c->lock);
    return ASSET_CACHE_HIT;
}

static inline BOOL asset_cache_put(AssetCache *c, const char *path, const void *src,
                                   uint32_t size) {
    if (!src || !size || size > c->byte_cap)
        return FALSE;
    char norm[ASSET_CACHE_PATH_MAX];
    uint32_t hash = 0;
    size_t len = asset_normalize_path(path, norm, sizeof(norm), &hash);
    if (!len)
        return FALSE;

    AcquireSRWLockExclusive(&c->lock);
    if (!asset_cache_alloc_locked(c)) {
        ReleaseSRWLockExclusive(&c->lock);
        return FALSE;
    }
    if (asset_cache_find_locked(c, hash, norm, len) != ASSET_CACHE_EMPTY) {
        ReleaseSRWLockExclusive(&c->lock);
        return FALSE;
    }

    if (c->count == c->slot_cap)
        asset_cache_evict_head_locked(c);

    // Circular byte-ring allocation: evict only the oldest entries overlapped by
    // the write cursor, never wiping unrelated recent entries.
    if (c->write_pos + size > c->byte_cap) {
        while (c->count > 0 && c->entries[c->head].offset >= c->write_pos)
            asset_cache_evict_head_locked(c);
        c->write_pos = 0;
        while (c->count > 0 && c->entries[c->head].offset < size)
            asset_cache_evict_head_locked(c);
    } else {
        uint32_t end = c->write_pos + size;
        while (c->count > 0 && c->entries[c->head].offset >= c->write_pos &&
               c->entries[c->head].offset < end)
            asset_cache_evict_head_locked(c);
    }

    uint32_t idx = c->tail;
    AssetCacheEntry *e = &c->entries[idx];
    e->hash = hash;
    e->offset = c->write_pos;
    e->size = size;
    e->path_len = (uint16_t)len;
    memcpy(e->path, norm, len + 1);
    memcpy(c->data + c->write_pos, src, size);

    asset_cache_table_insert_locked(c, idx, hash);
    c->write_pos += size;
    c->tail = (c->tail + 1) % c->slot_cap;
    ++c->count;

    ReleaseSRWLockExclusive(&c->lock);
    return TRUE;
}

// The game opens its files to write as well as read. If this didn't share both, the game's own open would fail
// while this reads the same file, and it stops with an error box.
static inline HANDLE asset_open_shared(const char *path) {
    return CreateFileA(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, NULL,
                       OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL | FILE_FLAG_SEQUENTIAL_SCAN, NULL);
}

static inline void asset_cache_preread_walk(AssetCache *c, const char *dir, unsigned depth,
                                            BYTE *scratch, uint32_t *bytes_read,
                                            uint32_t *files_read) {
    if (depth > ASSET_CACHE_PREREAD_MAX_DEPTH ||
        InterlockedCompareExchange(&c->preread_stop, 0, 0) != 0 ||
        *bytes_read >= c->preread_budget || *files_read >= c->slot_cap)
        return;

    char pattern[ASSET_CACHE_PATH_MAX];
    int pn = snprintf(pattern, sizeof(pattern), "%s\\*", dir);
    if (pn <= 0 || (size_t)pn >= sizeof(pattern))
        return;

    WIN32_FIND_DATAA fd;
    HANDLE find = FindFirstFileA(pattern, &fd);
    if (find == INVALID_HANDLE_VALUE)
        return;

    do {
        if (InterlockedCompareExchange(&c->preread_stop, 0, 0) != 0 ||
            *bytes_read >= c->preread_budget || *files_read >= c->slot_cap)
            break;
        if (fd.cFileName[0] == '.' &&
            (fd.cFileName[1] == '\0' || (fd.cFileName[1] == '.' && fd.cFileName[2] == '\0')))
            continue;
        if (fd.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT)
            continue;

        char child[ASSET_CACHE_PATH_MAX];
        int cn = snprintf(child, sizeof(child), "%s\\%s", dir, fd.cFileName);
        if (cn <= 0 || (size_t)cn >= sizeof(child))
            continue;

        if (fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) {
            if (depth < ASSET_CACHE_PREREAD_MAX_DEPTH)
                asset_cache_preread_walk(c, child, depth + 1, scratch, bytes_read, files_read);
            continue;
        }

        if (fd.nFileSizeHigh != 0 || fd.nFileSizeLow == 0 ||
            fd.nFileSizeLow > ASSET_CACHE_PREREAD_MAX_FILE ||
            fd.nFileSizeLow > c->preread_budget - *bytes_read)
            continue;
        if (c->preread_ext[0] && !asset_path_has_suffix(fd.cFileName, c->preread_ext))
            continue;
        if (asset_cache_contains(c, child + c->preread_key_offset))
            continue;

        HANDLE hf = asset_open_shared(child);
        if (hf == INVALID_HANDLE_VALUE)
            continue;

        LARGE_INTEGER fsz;
        if (GetFileSizeEx(hf, &fsz) && fsz.QuadPart > 0 &&
            fsz.QuadPart <= ASSET_CACHE_PREREAD_MAX_FILE &&
            (uint32_t)fsz.QuadPart <= c->preread_budget - *bytes_read) {
            uint32_t expected = (uint32_t)fsz.QuadPart;
            uint32_t total = 0;
            BOOL ok = TRUE;
            while (total < expected) {
                if (InterlockedCompareExchange(&c->preread_stop, 0, 0) != 0) {
                    ok = FALSE;
                    break;
                }
                DWORD got = 0;
                if (!ReadFile(hf, scratch + total, expected - total, &got, NULL) || got == 0) {
                    ok = FALSE;
                    break;
                }
                total += got;
            }
            CloseHandle(hf);
            if (ok && total == expected &&
                InterlockedCompareExchange(&c->preread_stop, 0, 0) == 0) {
                if (asset_cache_put(c, child + c->preread_key_offset, scratch, expected)) {
                    *bytes_read += expected;
                    ++(*files_read);
                }
            }
        } else {
            CloseHandle(hf);
        }
    } while (FindNextFileA(find, &fd));

    FindClose(find);
}

static DWORD WINAPI __attribute__((unused)) asset_cache_preread_thread(LPVOID param) {
    AssetCache *c = (AssetCache *)param;
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);

    BYTE *scratch = VirtualAlloc(NULL, ASSET_CACHE_PREREAD_MAX_FILE, MEM_COMMIT | MEM_RESERVE,
                                 PAGE_READWRITE);
    uint32_t bytes_read = 0;
    uint32_t files_read = 0;
    if (scratch) {
        asset_cache_preread_walk(c, c->preread_root, 0, scratch, &bytes_read, &files_read);
        VirtualFree(scratch, 0, MEM_RELEASE);
    }
    c->preread_bytes = bytes_read;
    c->preread_files = files_read;
    InterlockedExchange(&c->preread_done, 1);
    return 0;
}

// The game looks up assets relative to its data root. Strip that prefix from cache keys only.
static inline BOOL asset_cache_start_preread(AssetCache *c, const char *root_dir,
                                             size_t key_offset, const char *ext_filter, uint32_t budget) {
    if (!c || !c->byte_cap || !c->slot_cap || !root_dir || !root_dir[0] || !budget)
        return FALSE;
    if (InterlockedCompareExchange(&c->preread_started, 0, 0) != 0 ||
        InterlockedCompareExchange(&c->preread_stop, 0, 0) != 0)
        return FALSE;

    AcquireSRWLockExclusive(&c->lock);
    if (c->preread_started || InterlockedCompareExchange(&c->preread_stop, 0, 0) != 0) {
        ReleaseSRWLockExclusive(&c->lock);
        return FALSE;
    }
    size_t len = strlen(root_dir);
    while (len > 0 && (root_dir[len - 1] == '\\' || root_dir[len - 1] == '/'))
        --len;
    if (key_offset >= len || len >= sizeof(c->preread_root)) {
        InterlockedExchange(&c->preread_started, 1);
        InterlockedExchange(&c->preread_done, 1);
        ReleaseSRWLockExclusive(&c->lock);
        return FALSE;
    }
    if (ext_filter && ext_filter[0]) {
        size_t elen = strlen(ext_filter);
        if (elen >= sizeof(c->preread_ext)) {
            InterlockedExchange(&c->preread_started, 1);
            InterlockedExchange(&c->preread_done, 1);
            ReleaseSRWLockExclusive(&c->lock);
            return FALSE;
        }
        memcpy(c->preread_ext, ext_filter, elen + 1);
    } else {
        c->preread_ext[0] = '\0';
    }
    memcpy(c->preread_root, root_dir, len);
    c->preread_root[len] = '\0';
    c->preread_key_offset = key_offset;
    c->preread_budget = budget > c->byte_cap ? c->byte_cap : budget;
    InterlockedExchange(&c->preread_started, 1);

    HANDLE thread = CreateThread(NULL, 0, asset_cache_preread_thread, c, 0, NULL);
    if (!thread) {
        InterlockedExchange(&c->preread_done, 1);
        ReleaseSRWLockExclusive(&c->lock);
        return FALSE;
    }
    SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
    c->preread_thread = thread;
    ReleaseSRWLockExclusive(&c->lock);
    return TRUE;
}

// Safe to call inside DllMain(DLL_PROCESS_DETACH): sets only the atomic stop flag.
static inline void asset_cache_stop_preread(AssetCache *c) {
    if (c)
        InterlockedExchange(&c->preread_stop, 1);
}

static inline BOOL asset_cache_wait_preread(AssetCache *c, DWORD timeout_ms) {
    if (!c)
        return TRUE;
    AcquireSRWLockShared(&c->lock);
    HANDLE thread = c->preread_thread;
    ReleaseSRWLockShared(&c->lock);
    if (!thread)
        return TRUE;
    return WaitForSingleObject(thread, timeout_ms) == WAIT_OBJECT_0;
}

static inline void asset_cache_join_preread(AssetCache *c) {
    if (!c)
        return;
    asset_cache_stop_preread(c);
    AcquireSRWLockExclusive(&c->lock);
    HANDLE thread = c->preread_thread;
    c->preread_thread = NULL;
    ReleaseSRWLockExclusive(&c->lock);
    if (thread) {
        WaitForSingleObject(thread, INFINITE);
        CloseHandle(thread);
    }
}

static inline void asset_cache_destroy(AssetCache *c) {
    if (!c)
        return;
    asset_cache_join_preread(c);
    AcquireSRWLockExclusive(&c->lock);
    if (c->data)
        VirtualFree(c->data, 0, MEM_RELEASE);
    if (c->entries)
        VirtualFree(c->entries, 0, MEM_RELEASE);
    if (c->table)
        VirtualFree(c->table, 0, MEM_RELEASE);
    c->data = NULL;
    c->entries = NULL;
    c->table = NULL;
    c->table_cap = 0;
    c->write_pos = 0;
    c->head = 0;
    c->tail = 0;
    c->count = 0;
    ReleaseSRWLockExclusive(&c->lock);
}
