// SPDX-License-Identifier: GPL-2.0-or-later
// How a freeze or crash explains itself. The game (crash.c) only fills in memory it shares with
// podrace-pc.exe, with the list of its modules. The runner (watch.c) reads the game from outside and writes the
// log, so a report never needs the game's heap, loader or CRT locks.
#pragma once
#include <stdint.h>
#include <stdio.h>
#include <windows.h>

#define WATCH_STACK_BYTES 0x4000

typedef struct {
    DWORD code, flags, address, thread, tick;
    DWORD access, access_address; // for 0xc0000005 and 0xc0000006: 0 read, 1 write, 8 run
    DWORD eax, ebx, ecx, edx, esi, edi, ebp, esp, eip, eflags;
    DWORD stack_bytes;
    BYTE stack[WATCH_STACK_BYTES]; // from esp up
} Fault;

enum { WATCH_PARTNER = 1, WATCH_RESET = 2, WATCH_LOAD = 4, WATCH_ROOM = 8 };

// Code of a module in the game. The game keeps the list (crash.c). Wine lets nobody look through another
// program's memory without stopping it: it answers each question itself, and one look asks thousands.
typedef struct {
    DWORD start, end, base; // nothing if start == end
    char name[40];          // only the file's: a path can hold the player's
} WatchCode;
enum { WATCH_CODE = 1024 };

typedef struct {
    volatile LONG main_thread; // 0 until the first frame
    volatile LONG shown;       // pictures from the main thread
    volatile LONG others;      // pictures from other threads, as loading screens and movies can be
    volatile LONG skipped;     // frames without a picture: catch-up, a lost device, minimized
    volatile LONG flags;       // WATCH_*
    volatile LONG exceptions;  // seen so far; most are handled and harmless
    volatile LONG unhandled;   // 1 once `crash` holds an exception nothing handled
    volatile LONG resumed;     // the game's own filter let it go on after that
    DWORD pointers;            // that exception's EXCEPTION_POINTERS in the game
    volatile LONG summary;     // which text below is whole, from 1; 0 once the game wrote its own
    char summaries[2][16384];
    volatile LONG code_count; // how many of these are filled in
    WatchCode code[WATCH_CODE];
    Fault last, crash;
} Watch;

// How a return address is told from other numbers on a stack: whether a call ends right after `b`, the seven
// bytes before it.
static inline BOOL watch_after_call(const BYTE b[7]) {
    if (b[2] == 0xe8)
        return TRUE;
    // call r/m32: ff /2, then an optional SIB byte and displacement.
    static const BYTE sizes[] = {2, 3, 4, 6, 7};
    for (unsigned i = 0; i < ARRAYSIZE(sizes); ++i) {
        const BYTE *op = b + 7 - sizes[i];
        if (op[0] != 0xff || (op[1] & 0x38) != 0x10)
            continue;
        BYTE mode = op[1] >> 6, rm = op[1] & 7;
        BOOL sib = mode != 3 && rm == 4;
        DWORD size = 2 + sib + (mode == 1 ? 1 : mode == 2 || (!mode && rm == 5) ? 4 : 0);
        if (!mode && sib && (op[2] & 7) == 5)
            size += 4;
        if (size == sizes[i])
            return TRUE;
    }
    return FALSE;
}

static inline const WatchCode *watch_code(const WatchCode *code, LONG count, DWORD address) {
    for (LONG i = 0; i < count; ++i)
        if (address >= code[i].start && address < code[i].end)
            return &code[i];
    return NULL;
}

static inline const char *watch_place(const WatchCode *in, DWORD address, char *out, size_t size) {
    if (in)
        snprintf(out, size, "%.39s+0x%lx", in->name, address - in->base);
    else
        snprintf(out, size, "0x%08lx", address);
    return out;
}

// In the game.
void crash_install(void); // does nothing unless podrace-pc.exe is watching
BOOL crash_watched(void);
void crash_frame(BOOL shown);
void crash_other_picture(void);
void crash_state(LONG flag, BOOL on);
// What the thread at `at` with these words on its stack was doing: `at`, then the places it returns to, no more than
// two in a row in one module. Some may be left over from earlier calls.
void crash_calls(DWORD at, const DWORD *stack, DWORD words, uint32_t *calls, unsigned most);
const char *crash_place(DWORD address, char *out, size_t size);
void crash_summary(const char *text); // for the runner to log if the game ends without one; NULL: it did

static inline void watch_name(WCHAR *name, DWORD process, const WCHAR *what) {
    wsprintfW(name, L"Local\\podrace-pc-%lu-%ls", process, what);
}

// Swaps one import of the running program. Returns what it called before.
static inline void *replace_import(const char *dll, const char *function, void *hook) {
    BYTE *base = (BYTE *)GetModuleHandleW(NULL);
    IMAGE_NT_HEADERS *nt = (void *)(base + ((IMAGE_DOS_HEADER *)base)->e_lfanew);
    DWORD rva = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT].VirtualAddress;
    if (!rva)
        return NULL;
    for (IMAGE_IMPORT_DESCRIPTOR *imports = (void *)(base + rva); imports->Name; ++imports) {
        if (lstrcmpiA((char *)(base + imports->Name), dll))
            continue;
        IMAGE_THUNK_DATA *name =
            (void *)(base + (imports->OriginalFirstThunk ? imports->OriginalFirstThunk : imports->FirstThunk));
        void **slot = (void **)(base + imports->FirstThunk);
        for (; name->u1.AddressOfData && *slot; ++name, ++slot) {
            if (IMAGE_SNAP_BY_ORDINAL(name->u1.Ordinal) ||
                lstrcmpA((char *)((IMAGE_IMPORT_BY_NAME *)(base + name->u1.AddressOfData))->Name, function))
                continue;
            DWORD old;
            void *before = *slot;
            if (before == hook || !VirtualProtect(slot, sizeof(void *), PAGE_READWRITE, &old))
                return NULL;
            *slot = hook;
            VirtualProtect(slot, sizeof(void *), old, &old);
            return before;
        }
    }
    return NULL;
}
