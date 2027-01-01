// SPDX-License-Identifier: GPL-2.0-or-later
#include "late.h"
#include "crash.h"
#include "pacing.h"

#include <math.h>
#include <stdatomic.h>
#include <stdio.h>

enum {
    STACK_BYTES = 8192,
    MOST_LOOKS = 24, // at one delay. A load or a freeze goes on for longer
    LOOKS_A_SECOND = 20,
    LOOKS_SAVED = 60,
};

static HANDLE game_thread;
static const NT_TIB *game_stack;
static BOOL expecting;        // only for the game's thread
static _Atomic(LONG) due;     // when it will be further along, in 0.01 ms. 0 when that can't be said
static _Atomic(LONG) picture; // the one being made

static SRWLOCK seen_lock = SRWLOCK_INIT;
static struct {
    LateLooks sum;
    LatePlace at[LATE_KEPT];
} seen;

static LONG clock_at(double ms) { return (LONG)(uint32_t)(int64_t)(ms * 100.0); }

static void look(LONG late_since) {
    static DWORD stack[STACK_BYTES / sizeof(DWORD)];
    static DWORD before[7];
    CONTEXT at = {.ContextFlags = CONTEXT_CONTROL | CONTEXT_INTEGER};
    LONG making = atomic_load(&picture);
    double begin = pacing_now_ms();
    if (SuspendThread(game_thread) == (DWORD)-1)
        return;
    // The game's thread may hold any lock, such as the heap's or the loader's, so nothing here may take one until
    // it goes on.
    double asked = pacing_now_ms();
    BOOL stopped = GetThreadContext(game_thread, &at);
    double end = pacing_now_ms();
    DWORD bytes = 0;
    if (stopped && at.Esp >= (DWORD)game_stack->StackLimit && at.Esp < (DWORD)game_stack->StackBase) {
        bytes = min((DWORD)game_stack->StackBase - at.Esp, (DWORD)sizeof(stack));
        memcpy(stack, (const void *)at.Esp, bytes);
    }
    BOOL still = atomic_load(&due) == late_since;
    ResumeThread(game_thread);
    if (!stopped || !still)
        return;
    uint32_t calls[LATE_CALLS] = {0};
    DWORD now[ARRAYSIZE(before)] = {at.Eip, at.Esp, at.Eax, at.Ecx, at.Edx, at.Esi, at.Edi};
    crash_calls(at.Eip, stack, bytes / sizeof(*stack), calls, LATE_CALLS);
    AcquireSRWLockExclusive(&seen_lock);
    if (atomic_load(&picture) == making) {
        if (seen.sum.looks++ && memcmp(before, now, sizeof(before)))
            ++seen.sum.moved;
        seen.sum.ask_ms = fmaxf(seen.sum.ask_ms, (float)(asked - begin));
        seen.sum.stop_ms = fmaxf(seen.sum.stop_ms, (float)(end - asked));
        late_count(seen.at, calls);
    }
    ReleaseSRWLockExclusive(&seen_lock);
    memcpy(before, now, sizeof(before));
}

static DWORD WINAPI watcher(void *unused) {
    (void)unused;
    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    LONG late_since = 0;
    unsigned looks = 0;
    double allowed = LOOKS_SAVED, last = pacing_now_ms();
    for (;;) {
        LONG until = atomic_load(&due);
        double now = pacing_now_ms();
        LONG left = until - clock_at(now);
        if (!until || left > 0) {
            pacing_doze(until ? left / 100.0 : 50.0);
            continue;
        }
        if (until != late_since) {
            late_since = until;
            looks = 0;
        }
        allowed = fmin(LOOKS_SAVED, allowed + (now - last) * LOOKS_A_SECOND / 1000.0);
        last = now;
        if (looks < MOST_LOOKS && allowed >= 1.0) {
            ++looks;
            allowed -= 1.0;
            look(until);
        }
        pacing_doze(looks < 8 ? 1.0 : looks < 16 ? 2.0 : 8.0);
    }
}

static void start(void) {
    static BOOL tried;
    if (tried || !crash_watched())
        return;
    tried = TRUE;
    game_stack = (const NT_TIB *)NtCurrentTeb();
    HANDLE self = GetCurrentProcess();
    if (!DuplicateHandle(self, GetCurrentThread(), self, &game_thread, 0, FALSE, DUPLICATE_SAME_ACCESS))
        return;
    HANDLE thread = CreateThread(NULL, 64 * 1024, watcher, NULL, 0, NULL);
    if (thread)
        CloseHandle(thread);
    else
        game_thread = NULL;
}

void late_play(BOOL playing) {
    if (playing && !game_thread)
        start();
    expecting = playing && game_thread;
    if (!expecting)
        atomic_store(&due, 0);
}

void late_expect(double ms) {
    if (!expecting)
        return;
    LONG at = clock_at(ms);
    atomic_store(&due, ms > 0.0 && !at ? 1 : at);
}

void late_take(LateLooks *out) {
    memset(out, 0, sizeof(*out));
    if (!game_thread)
        return;
    AcquireSRWLockExclusive(&seen_lock);
    atomic_fetch_add(&picture, 1);
    if (seen.sum.looks) {
        *out = seen.sum;
        memcpy(out->at, seen.at, sizeof(out->at));
        memset(&seen, 0, sizeof(seen));
    }
    ReleaseSRWLockExclusive(&seen_lock);
}

size_t late_format(char *text, size_t cap, const LateLooks *looks) {
    if (!looks->looks || !cap)
        return 0;
    size_t used = (size_t)snprintf(text, cap, " looks=%u moved=%u ask_ms=%.2f stop_ms=%.2f at=", looks->looks,
                                   looks->moved, looks->ask_ms, looks->stop_ms);
    for (unsigned i = 0; i < LATE_PLACES && looks->at[i].times; ++i) {
        for (unsigned j = 0; j < LATE_CALLS && looks->at[i].calls[j] && used < cap; ++j) {
            char place[64];
            crash_place(looks->at[i].calls[j], place, sizeof(place));
            used += (size_t)snprintf(text + used, cap - used, "%s%s", j ? "<" : i ? "|" : "", place);
        }
        if (used < cap)
            used += (size_t)snprintf(text + used, cap - used, "*%u", looks->at[i].times);
    }
    return min(used, cap - 1);
}
