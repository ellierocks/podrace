// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-saves.h"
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

static void read_all(Saves *to) {
    memset(to, 0, sizeof(*to));
    for (unsigned i = 0; i < FILES; ++i) {
        char name[24];
        unsigned size, at = place(i, name, &size);
        HANDLE file = CreateFileA(name, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL);
        if (file == INVALID_HANDLE_VALUE)
            continue;
        DWORD got = 0;
        if (GetFileSize(file, NULL) == size && ReadFile(file, to->data + at, size, &got, NULL) && got == size)
            to->there |= 1u << i;
        else
            memset(to->data + at, 0, size);
        CloseHandle(file);
    }
}

BYTE *replay_saves(unsigned *size) {
    *size = sizeof(saves);
    return (BYTE *)&saves;
}

void replay_saves_read(void) { read_all(&saves); }

void replay_saves_write(void) {
    static Saves now;
    read_all(&now);
    for (unsigned i = 0; i < FILES; ++i) {
        char name[24];
        unsigned size, at = place(i, name, &size);
        BOOL want = saves.there >> i & 1, have = now.there >> i & 1;
        if (!want && have)
            DeleteFileA(name);
        if (!want || (have && !memcmp(saves.data + at, now.data + at, size)))
            continue;
        if (i) {
            char folder[24];
            strcpy(folder, name);
            *strchr(folder, '\\') = 0;
            CreateDirectoryA(folder, NULL);
        }
        HANDLE file = CreateFileA(name, GENERIC_WRITE, FILE_SHARE_READ, NULL, CREATE_ALWAYS, 0, NULL);
        DWORD done = 0;
        if (file == INVALID_HANDLE_VALUE || !WriteFile(file, saves.data + at, size, &done, NULL) || done != size)
            fprintf(stderr, "Podrace PC: replay saves: couldn't put %s back (%lu)\n", name, GetLastError());
        if (file != INVALID_HANDLE_VALUE)
            CloseHandle(file);
    }
}
