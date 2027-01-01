// SPDX-License-Identifier: GPL-2.0-or-later
// The game's side of crash and freeze reports. See crash.h.
#include "crash.h"
#include "stock.h"
#include <winternl.h>

// How long a crashing game waits for the runner to write its report.
#define REPORT_WAIT_MS 15000

static Watch *watch;
static BOOL wine;
static HANDLE crashed, reported;
static LPTOP_LEVEL_EXCEPTION_FILTER volatile game_filter;

// Runs inside a crash: only system calls, no heap, no locks and little stack.
static void capture(Fault *fault, const EXCEPTION_POINTERS *info) {
    const EXCEPTION_RECORD *record = info->ExceptionRecord;
    const CONTEXT *c = info->ContextRecord;
    fault->tick = GetTickCount();
    fault->thread = GetCurrentThreadId();
    fault->code = record->ExceptionCode;
    fault->flags = record->ExceptionFlags;
    fault->address = (DWORD)(ULONG_PTR)record->ExceptionAddress;
    BOOL access = (record->ExceptionCode == EXCEPTION_ACCESS_VIOLATION ||
                   record->ExceptionCode == EXCEPTION_IN_PAGE_ERROR) &&
                  record->NumberParameters >= 2;
    fault->access = access ? (DWORD)record->ExceptionInformation[0] : 0;
    fault->access_address = access ? (DWORD)record->ExceptionInformation[1] : 0;
    fault->eax = c->Eax;
    fault->ebx = c->Ebx;
    fault->ecx = c->Ecx;
    fault->edx = c->Edx;
    fault->esi = c->Esi;
    fault->edi = c->Edi;
    fault->ebp = c->Ebp;
    fault->esp = c->Esp;
    fault->eip = c->Eip;
    fault->eflags = c->EFlags;
    // Up to the stack's end. Unlike a plain copy, this can't fault on a bad esp.
    DWORD size = WATCH_STACK_BYTES;
    MEMORY_BASIC_INFORMATION region;
    if (!VirtualQuery((void *)c->Esp, &region, sizeof(region)) || region.State != MEM_COMMIT)
        size = 0;
    else if ((DWORD)region.BaseAddress + region.RegionSize - c->Esp < size)
        size = (DWORD)region.BaseAddress + region.RegionSize - c->Esp;
    fault->stack_bytes = 0;
    if (size && ReadProcessMemory(GetCurrentProcess(), (void *)c->Esp, fault->stack, size, NULL))
        fault->stack_bytes = size;
}

// Direct3D, drivers and the C++ runtime raise exceptions they handle themselves, so this only keeps
// the last one. The runner logs it if the game then ends or freezes.
static LONG CALLBACK first_chance(EXCEPTION_POINTERS *info) {
    static volatile LONG busy;
    if ((info->ExceptionRecord->ExceptionCode & 0xc0000000u) != 0xc0000000u)
        return EXCEPTION_CONTINUE_SEARCH;
    DWORD error = GetLastError();
    if (!InterlockedExchange(&busy, 1)) {
        capture(&watch->last, info);
        InterlockedExchange(&busy, 0);
    }
    InterlockedIncrement(&watch->exceptions);
    SetLastError(error);
    return EXCEPTION_CONTINUE_SEARCH;
}

// Nothing handled this one. The game's own filter still decides what happens.
static LONG WINAPI unhandled(EXCEPTION_POINTERS *info) {
    static volatile LONG reporting;
    LONG self = (LONG)GetCurrentThreadId();
    LONG owner = InterlockedCompareExchange(&reporting, self, 0);
    // A library that put its filter on top of this one can call back into it.
    if (owner == self)
        return EXCEPTION_CONTINUE_SEARCH;
    if (!owner) {
        capture(&watch->crash, info);
        watch->pointers = (DWORD)(ULONG_PTR)info;
        InterlockedExchange(&watch->unhandled, 1);
        ResetEvent(reported);
        SetEvent(crashed);
        WaitForSingleObject(reported, REPORT_WAIT_MS);
    }
    LPTOP_LEVEL_EXCEPTION_FILTER next = game_filter;
    LONG result = next ? next(info) : EXCEPTION_CONTINUE_SEARCH;
    if (!owner) {
        if (result == EXCEPTION_CONTINUE_EXECUTION)
            InterlockedIncrement(&watch->resumed);
        InterlockedExchange(&reporting, 0);
    }
    // Wine otherwise starts its debugger and holds the game (and its
    // saves) open behind a dialog. A filter that recovered still wins.
    if (wine && result == EXCEPTION_CONTINUE_SEARCH)
        return EXCEPTION_EXECUTE_HANDLER;
    return result;
}

// Keeps `unhandled` first. The game's filter runs after it and reads back as if it were alone.
static LPTOP_LEVEL_EXCEPTION_FILTER WINAPI set_filter(LPTOP_LEVEL_EXCEPTION_FILTER filter) {
    return (LPTOP_LEVEL_EXCEPTION_FILTER)InterlockedExchangePointer((void *volatile *)&game_filter,
                                                                    (void *)filter);
}

// Changing it, or reading code that a module which is being unloaded takes with it.
static SRWLOCK code_lock = SRWLOCK_INIT;

static void forget_code(DWORD start, DWORD end) {
    for (LONG i = 0; i < watch->code_count; ++i)
        if (watch->code[i].start < end && watch->code[i].end > start)
            watch->code[i].end = watch->code[i].start;
}

static void note_module(const UNICODE_STRING *path, const BYTE *base) {
    const IMAGE_NT_HEADERS *nt = (const void *)(base + ((const IMAGE_DOS_HEADER *)base)->e_lfanew);
    const IMAGE_SECTION_HEADER *part = IMAGE_FIRST_SECTION(nt);
    WatchCode new = {.base = (DWORD)base};
    const WCHAR *end = path->Buffer + path->Length / sizeof(WCHAR), *name = end;
    while (name > path->Buffer && name[-1] != L'\\')
        --name;
    for (size_t i = 0; name < end && i + 1 < sizeof(new.name); ++i, ++name)
        new.name[i] = *name > 0x20 && *name < 0x7f ? (char)*name : '?';
    AcquireSRWLockExclusive(&code_lock);
    forget_code(new.base, new.base + nt->OptionalHeader.SizeOfImage);
    for (WORD i = 0; i < nt->FileHeader.NumberOfSections; ++i, ++part) {
        if (!(part->Characteristics & IMAGE_SCN_MEM_EXECUTE))
            continue;
        new.start = new.base + part->VirtualAddress;
        new.end = new.start + max(part->Misc.VirtualSize, part->SizeOfRawData);
        LONG at = 0, count = watch->code_count;
        while (at < count && watch->code[at].start != watch->code[at].end)
            ++at;
        if (at == WATCH_CODE)
            break;
        watch->code[at] = new;
        if (at == count)
            InterlockedIncrement(&watch->code_count);
    }
    ReleaseSRWLockExclusive(&code_lock);
}

typedef struct {
    ULONG flags;
    const UNICODE_STRING *path, *name;
    const BYTE *base;
    ULONG size;
} ModuleNotice;

static void CALLBACK module_changed(ULONG reason, const ModuleNotice *module, void *unused) {
    (void)unused;
    if (reason == 1) { // loaded, and none of it has run
        note_module(module->path, module->base);
    } else {
        AcquireSRWLockExclusive(&code_lock);
        forget_code((DWORD)module->base, (DWORD)module->base + module->size);
        ReleaseSRWLockExclusive(&code_lock);
    }
}

static void CALLBACK module_there(const LDR_DATA_TABLE_ENTRY *module, void *unused, BOOLEAN *stop) {
    (void)unused;
    (void)stop;
    note_module(&module->FullDllName, module->DllBase);
}

static void follow_modules(void) {
    typedef LONG(NTAPI * Follow)(ULONG, void *, void *, void **);
    typedef LONG(NTAPI * List)(void *, void *, void *);
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    Follow follow = (Follow)(void *)GetProcAddress(ntdll, "LdrRegisterDllNotification");
    List list = (List)(void *)GetProcAddress(ntdll, "LdrEnumerateLoadedModules");
    void *cookie;
    if (follow && list && follow(0, module_changed, NULL, &cookie) >= 0)
        list(NULL, module_there, NULL);
}

void crash_install(void) {
    WCHAR name[64];
    watch_name(name, GetCurrentProcessId(), L"watch");
    HANDLE memory = OpenFileMappingW(FILE_MAP_WRITE, FALSE, name);
    if (!memory)
        return;
    Watch *view = MapViewOfFile(memory, FILE_MAP_WRITE, 0, 0, sizeof(Watch));
    CloseHandle(memory);
    watch_name(name, GetCurrentProcessId(), L"crashed");
    crashed = OpenEventW(EVENT_MODIFY_STATE, FALSE, name);
    watch_name(name, GetCurrentProcessId(), L"reported");
    reported = OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZE, FALSE, name);
    if (!view || !crashed || !reported)
        return;
    wine = on_wine();
    watch = view;
    follow_modules();
    AddVectoredExceptionHandler(0, first_chance);
    game_filter = SetUnhandledExceptionFilter(unhandled);
    replace_import("kernel32.dll", "SetUnhandledExceptionFilter", (void *)set_filter);
}

BOOL crash_watched(void) { return watch != NULL; }

void crash_calls(DWORD at, const DWORD *stack, DWORD words, uint32_t *calls, unsigned most) {
    unsigned found = 0, row = 1;
    AcquireSRWLockShared(&code_lock);
    const WatchCode *in = watch_code(watch->code, watch->code_count, at);
    DWORD module = in ? in->base : 0;
    calls[found++] = at;
    for (DWORD i = 0; i < words && found < most; ++i) {
        in = watch_code(watch->code, watch->code_count, stack[i]);
        if (!in || stack[i] - in->start < 7 || !watch_after_call((const BYTE *)stack[i] - 7))
            continue;
        row = in->base == module ? row + 1 : 1;
        module = in->base;
        if (row <= 2)
            calls[found++] = stack[i];
    }
    ReleaseSRWLockShared(&code_lock);
}

const char *crash_place(DWORD address, char *out, size_t size) {
    AcquireSRWLockShared(&code_lock);
    watch_place(watch_code(watch->code, watch->code_count, address), address, out, size);
    ReleaseSRWLockShared(&code_lock);
    return out;
}

void crash_frame(BOOL shown) {
    if (!watch)
        return;
    if (!watch->main_thread) {
        // Room to report a stack overflow. It only sets aside more of the stack's end.
        ULONG reserve = 0x8000;
        SetThreadStackGuarantee(&reserve);
        InterlockedExchange(&watch->main_thread, (LONG)GetCurrentThreadId());
    }
    if (wine && (watch->flags & WATCH_PARTNER))
        crash_state(WATCH_PARTNER, FALSE);
    InterlockedIncrement(shown ? &watch->shown : &watch->skipped);
}

void crash_summary(const char *text) {
    if (!watch)
        return;
    LONG next = text ? watch->summary == 1 ? 2 : 1 : 0;
    if (next)
        lstrcpynA(watch->summaries[next - 1], text, sizeof(watch->summaries[0]));
    InterlockedExchange(&watch->summary, next);
}

void crash_other_picture(void) {
    if (watch)
        InterlockedIncrement(&watch->others);
}

void crash_state(LONG flag, BOOL on) {
    if (!watch)
        return;
    if (on)
        InterlockedOr(&watch->flags, flag);
    else
        InterlockedAnd(&watch->flags, ~flag);
}
