// SPDX-License-Identifier: GPL-2.0-or-later
#include <winsock2.h>
#include <ws2tcpip.h>
#include <qos2.h>
#include <stdio.h>
#include <string.h>
#include "priority.h"

// Windows ignores IP_TOS. Its own way is qWAVE, which Wine and some Windows Servers don't have, so it's
// loaded by hand. It asks a Windows service, which can take a moment to start, so it has a thread of its own.
static SRWLOCK guard = SRWLOCK_INIT;
static HANDLE wake, settled;
static struct {
    SOCKET socket;
    SOCKADDR_STORAGE to;
    int length;
} wanted;
static volatile LONG marked;

static DWORD WINAPI worker(void *unused) {
    (void)unused;
    HMODULE library = LoadLibraryExW(L"qwave.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32);
    __typeof__(&QOSCreateHandle) create = library ? (void *)GetProcAddress(library, "QOSCreateHandle") : NULL;
    __typeof__(&QOSAddSocketToFlow) add = library ? (void *)GetProcAddress(library, "QOSAddSocketToFlow") : NULL;
    __typeof__(&QOSRemoveSocketFromFlow) drop =
        library ? (void *)GetProcAddress(library, "QOSRemoveSocketFromFlow") : NULL;
    QOS_VERSION version = {1, 0};
    HANDLE qos = NULL;
    DWORD error = ERROR_PROC_NOT_FOUND;
    if (create && add && drop && !create(&version, &qos)) {
        error = GetLastError();
        qos = NULL;
    }
    QOS_FLOWID flow = 0;
    SOCKET last = INVALID_SOCKET;
    for (BOOL said = FALSE;; said = TRUE) {
        WaitForSingleObject(wake, INFINITE);
        AcquireSRWLockExclusive(&guard);
        __typeof__(wanted) now = wanted;
        ReleaseSRWLockExclusive(&guard);
        BOOL done = FALSE;
        if (qos) {
            if (flow)
                drop(qos, last, flow, 0);
            flow = 0; // Has to be 0 to get a new flow.
            last = now.socket;
            // Not adaptive: Windows would send packets of its own to measure the connection.
            done = add(qos, now.socket, (SOCKADDR *)&now.to, QOSTrafficTypeVoice, QOS_NON_ADAPTIVE_FLOW, &flow);
            if (!done) {
                error = GetLastError();
                flow = 0;
            }
        }
        InterlockedExchange(&marked, done);
        if (!said) {
            if (done)
                fprintf(stderr, "Podrace PC: network priority: on\n");
            else
                fprintf(stderr, "Podrace PC: network priority: not available (%lu)\n", error);
            fflush(stderr);
        }
        SetEvent(settled);
    }
}

void priority_follow(SOCKET socket, const SOCKADDR *to, int length) {
    AcquireSRWLockExclusive(&guard);
    if (!wake) {
        wake = CreateEventW(NULL, FALSE, FALSE, NULL);
        settled = CreateEventW(NULL, FALSE, FALSE, NULL);
        HANDLE thread = wake && settled ? CreateThread(NULL, 0, worker, NULL, 0, NULL) : NULL;
        if (thread)
            CloseHandle(thread);
    }
    // Reconnecting mostly finds the same address again.
    if (wake && length <= (int)sizeof(wanted.to) &&
        (wanted.socket != socket || wanted.length != length || memcmp(&wanted.to, to, length))) {
        wanted.socket = socket;
        wanted.length = length;
        memcpy(&wanted.to, to, length);
        SetEvent(wake);
    }
    ReleaseSRWLockExclusive(&guard);
}

BOOL priority_marked(DWORD wait_ms) {
    return settled && WaitForSingleObject(settled, wait_ms) == WAIT_OBJECT_0 && marked;
}
