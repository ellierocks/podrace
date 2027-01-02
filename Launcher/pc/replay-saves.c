// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-saves.h"
#include "crash.h"
#include <stdio.h>
#include <string.h>

enum { SLOTS = 6, FILES = 1 + 2 * SLOTS, LARGEST = 532 }; // JP looks at lsw_0 to lsw_5.

typedef struct {
    DWORD there; // A bit for each.
    BYTE data[512 + SLOTS * (LARGEST + 4)];
} Saves;
static Saves saves;

// Each file's name, and its place among the data.
static unsigned place(unsigned i, char name[24], unsigned *size) {
    if (!i) {
        strcpy(name, "SWLEGO.BIN");
        *size = 512;
        return 0;
    }
    unsigned slot = (i - 1) / 2, code = (i - 1) % 2;
    snprintf(name, 24, "lsw_%u\\%s", slot, code ? "code.bin" : "lsw.bin");
    *size = code ? 4 : LARGEST;
    return 512 + slot * (LARGEST + 4) + code * LARGEST;
}

// Returns a bit for each that is there without being whole, or while another program keeps it from being read. Those
// last ones count as they did before.
static DWORD read_all(Saves *to) {
    DWORD others = 0;
    for (unsigned i = 0; i < FILES; ++i) {
        char name[24];
        unsigned size, at = place(i, name, &size);
        const DWORD bit = 1u << i;
        HANDLE file = CreateFileA(name, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL);
        const DWORD why = file == INVALID_HANDLE_VALUE ? GetLastError() : 0;
        if (why && why != ERROR_FILE_NOT_FOUND && why != ERROR_PATH_NOT_FOUND) {
            others |= bit;
            continue;
        }
        DWORD got = 0;
        if (!why && GetFileSize(file, NULL) == size && ReadFile(file, to->data + at, size, &got, NULL) && got == size) {
            to->there |= bit;
        } else {
            memset(to->data + at, 0, size);
            to->there &= ~bit;
            others |= why ? 0 : bit;
        }
        if (!why)
            CloseHandle(file);
    }
    return others;
}

static SRWLOCK lock;
static volatile LONG restored, written; // How many times.

static void failed(const char *name) {
    static LONG told;
    if (told != restored)
        fprintf(stderr, "Podrace PC: replay saves: couldn't put %s back (%lu)\n", name, GetLastError());
    told = restored;
}

static BOOL write_all(void) {
    static Saves now;
    BOOL good = TRUE;
    const DWORD others = read_all(&now);
    for (unsigned i = 0; i < FILES; ++i) {
        char name[24];
        unsigned size, at = place(i, name, &size);
        BOOL want = saves.there >> i & 1, other = others >> i & 1, have = now.there >> i & 1 && !other;
        if (!want && (have || other) && !DeleteFileA(name)) {
            failed(name);
            good = FALSE;
        }
        if (!want || (have && !memcmp(saves.data + at, now.data + at, size)))
            continue;
        if (i) {
            char folder[24];
            strcpy(folder, name);
            *strchr(folder, '\\') = 0;
            CreateDirectoryA(folder, NULL);
        }
        // Over what is there. Emptying a file first makes some file systems wait for the disk.
        HANDLE file = CreateFileA(name, GENERIC_WRITE, FILE_SHARE_READ, NULL, OPEN_ALWAYS, 0, NULL);
        DWORD done = 0;
        if (file == INVALID_HANDLE_VALUE || !WriteFile(file, saves.data + at, size, &done, NULL) || done != size ||
            !SetEndOfFile(file)) {
            failed(name);
            good = FALSE;
        }
        if (file != INVALID_HANDLE_VALUE)
            CloseHandle(file);
    }
    return good;
}

// Writing them takes longer than all the rest of going to a moment, and the game seldom looks at them. So they
// wait until it's about to, which can be in its loading thread while the next moment is put back.
static BOOL catch_up(void) {
    if (written == restored)
        return TRUE;
    AcquireSRWLockExclusive(&lock);
    if (written != restored && write_all())
        written = restored;
    BOOL good = written == restored;
    ReleaseSRWLockExclusive(&lock);
    return good;
}

static HANDLE WINAPI create_file(const char *name, DWORD access, DWORD share, SECURITY_ATTRIBUTES *security, DWORD how,
                                 DWORD flags, HANDLE like) {
    catch_up();
    return CreateFileA(name, access, share, security, how, flags, like);
}
static HANDLE WINAPI find_first_file(const char *name, WIN32_FIND_DATAA *found) {
    catch_up();
    return FindFirstFileA(name, found);
}
static DWORD WINAPI file_attributes(const char *name) {
    catch_up();
    return GetFileAttributesA(name);
}
static BOOL WINAPI delete_file(const char *name) {
    catch_up();
    return DeleteFileA(name);
}
static BOOL WINAPI move_file(const char *from, const char *to) {
    catch_up();
    return MoveFileA(from, to);
}
static BOOL WINAPI create_directory(const char *name, SECURITY_ATTRIBUTES *security) {
    catch_up();
    return CreateDirectoryA(name, security);
}

BOOL replay_saves_install(void) {
    static const struct {
        const char *name;
        void *with;
    } calls[] = {{"CreateFileA", create_file}, {"FindFirstFileA", find_first_file}, {"GetFileAttributesA", file_attributes},
                 {"DeleteFileA", delete_file}, {"MoveFileA", move_file}, {"CreateDirectoryA", create_directory}};
    for (unsigned i = 0; i < ARRAYSIZE(calls); ++i)
        if (!replace_import("kernel32.dll", calls[i].name, calls[i].with))
            return FALSE;
    return TRUE;
}

BYTE *replay_saves(unsigned *size) {
    *size = sizeof(saves);
    return (BYTE *)&saves;
}

void replay_saves_read(void) {
    if (catch_up())
        read_all(&saves);
}

void replay_saves_restoring(void) { AcquireSRWLockExclusive(&lock); }
void replay_saves_restored(void) {
    ++restored;
    ReleaseSRWLockExclusive(&lock);
}
