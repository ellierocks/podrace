// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <winsock2.h>
#include <windows.h>

// Marks what the socket sends to this address as urgent, so that Wi-Fi and the PC send it before downloads.
// Returns at once. Another address takes the place of the last one.
void priority_follow(SOCKET socket, const SOCKADDR *to, int length);
// For the test: waits until the last address is marked, and says whether it was.
BOOL priority_marked(DWORD wait_ms);
