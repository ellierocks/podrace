// SPDX-License-Identifier: GPL-2.0-or-later
#include <winsock2.h>
#include <windows.h>
#include "show-input.h"
#include "volume.h"

#include <stdlib.h>
#include <string.h>

// The launcher reads these in Launcher/podrace/src/input_window.rs, and Dolphin sends the same
// (Source/Core/Core/Rollback/ShowInput.cpp).
enum { REPEAT = 15 };

static SOCKET out = INVALID_SOCKET;
static struct sockaddr_in to;

void show_input_init(void) {
    char text[16];
    WSADATA data;
    u_long yes = 1;
    DWORD length = GetEnvironmentVariableA("PODRACE_INPUT_PORT", text, sizeof(text));
    unsigned long port = length && length < sizeof(text) ? strtoul(text, NULL, 10) : 0;
    if (!port || port > 65535 || WSAStartup(MAKEWORD(2, 2), &data))
        return;
    to = (struct sockaddr_in){.sin_family = AF_INET, .sin_port = htons((u_short)port),
                              .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    out = socket(AF_INET, SOCK_DGRAM, IPPROTO_UDP);
    // A readout never holds the game up.
    if (out != INVALID_SOCKET && ioctlsocket(out, FIONBIO, &yes)) {
        closesocket(out);
        out = INVALID_SOCKET;
    }
}

static void put(uint8_t *at, PadWord pad) {
    unsigned x, y;
    if (!pad_stick_bytes(pad, &x, &y)) {
        x = pad & 1 ? 0 : pad & 2 ? 255 : 128;
        y = pad & 4 ? 0 : pad & 8 ? 255 : 128;
    }
    at[0] = (uint8_t)((pad >> 4 & 0x1f) | (pad & PAD_LEFT ? 0x20 : 0) | (pad & PAD_RIGHT ? 0x40 : 0));
    at[1] = (uint8_t)x;
    at[2] = (uint8_t)y;
}

// The launcher answers with the volume its player has chosen, so that moving its slider is heard at once.
static void hear(void) {
    uint8_t told[8];
    int size;
    while ((size = recv(out, (char *)told, sizeof(told), 0)) >= 0)
        if (size == 5 && !memcmp(told, "PVOL", 4))
            volume_set(told[4]);
}

void show_input(const PadWord pads[2]) {
    static uint8_t last[10];
    static unsigned since;
    uint8_t now[10] = {'P', 'I', 'N', '1'};
    if (out == INVALID_SOCKET)
        return;
    hear();
    put(now + 4, pads[0]);
    put(now + 7, pads[1]);
    // Again now and then, for a window opened since and one that missed a change.
    if (!memcmp(now, last, sizeof(now)) && ++since < REPEAT)
        return;
    since = 0;
    memcpy(last, now, sizeof(now));
    sendto(out, (const char *)now, sizeof(now), 0, (struct sockaddr *)&to, sizeof(to));
}
