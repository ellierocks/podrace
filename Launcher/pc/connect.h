// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stdint.h>
#include <stdio.h>
#include <string.h>

// Why two games haven't linked, from what this side can see. The players read it, so it says
// what to try. Addresses are in host byte order, but an IPv6 one, which has 0 for `ip`, is in the network's.
typedef struct Address {
    uint32_t ip;
    uint16_t port;
    uint8_t six[16];
} Address;

static int same_address(const Address *a, const Address *b) {
    return a->ip == b->ip && a->port == b->port && (a->ip || !memcmp(a->six, b->six, sizeof(a->six)));
}

// One that the internet can reach, and not through Teredo (2001::/32) or 6to4 (2002::/16), which are slow
// and lose packets.
static int public_six(const uint8_t *six) {
    static const uint8_t teredo[4] = {0x20, 0x01};
    return six[0] >> 5 == 1 && memcmp(six, teredo, 4) && !(six[0] == 0x20 && six[1] == 0x02);
}

// Two digits a byte.
static void write_hex(char *text, const uint8_t *bytes, unsigned count) {
    for (unsigned i = 0; i < count; ++i)
        snprintf(text + 2 * i, 3, "%02x", bytes[i]);
}

static int read_hex(const char *text, uint8_t *bytes, unsigned count) {
    unsigned value;
    if (strlen(text) != 2 * count)
        return 0;
    for (unsigned i = 0; i < count; ++i) {
        if (sscanf(text + 2 * i, "%2x", &value) != 1)
            return 0;
        bytes[i] = (uint8_t)value;
    }
    return 1;
}

// In a signal to the partner, 8 digits are an IPv4 address and 32 an IPv6 one.
static void write_address(char text[33], const Address *at) {
    if (at->ip)
        snprintf(text, 33, "%08x", (unsigned)at->ip);
    else
        write_hex(text, at->six, sizeof(at->six));
}

static int read_address(const char *text, Address *at) {
    unsigned value;
    if (strlen(text) == 8) {
        if (sscanf(text, "%8x", &value) != 1)
            return 0;
        at->ip = value;
        return value && value < 0xe0000000u;
    }
    at->ip = 0;
    return read_hex(text, at->six, sizeof(at->six)) && public_six(at->six);
}

typedef struct Attempt {
    int offered;  // The partner's game sent its addresses through the room.
    int heard;    // One of its packets arrived.
    int answered; // It had heard one of ours.
    const Address *ours, *theirs; // Ours as STUN servers saw them, and everything it offered.
    unsigned our_count, their_count;
} Attempt;

// Home routers' and VPNs' own ranges, which don't say which network a PC is on.
static int public_ip(uint32_t ip) {
    return ip >> 24 != 0 && ip >> 24 != 10 && ip >> 24 != 127 && ip >> 22 != 0x64400000u >> 22 &&
           ip >> 16 != 0xa9fe && ip >> 20 != 0xac1 && ip >> 16 != 0xc0a8 && ip < 0xe0000000u;
}

// The same socket on two public ports: the router picks a port for each destination, so the one
// a STUN server saw isn't the one the partner has to reach.
static int port_varies(const Address *list, unsigned count) {
    for (unsigned i = 0; i < count; ++i)
        for (unsigned j = 0; public_ip(list[i].ip) && j < i; ++j)
            if (list[i].ip == list[j].ip && list[i].port != list[j].port)
                return 1;
    return 0;
}

static int same_network(const Attempt *a) {
    for (unsigned i = 0; i < a->our_count; ++i)
        for (unsigned j = 0; j < a->their_count; ++j)
            if (public_ip(a->ours[i].ip) && a->ours[i].ip == a->theirs[j].ip)
                return 1;
    return 0;
}

// Goes into the launcher's JSON as it is: no quotes or backslashes.
static const char *connect_problem(const Attempt *a) {
    if (!a->offered)
        return "Your partner's game hasn't started. It may still be setting up, or have shown an "
               "error on their side";
    if (a->heard && !a->answered)
        return "Your partner's game reaches yours, but yours can't reach theirs. Ask them to allow "
               "LegoStarwars.exe through their firewall and turn off any VPN";
    if (a->heard)
        return "The two games reach each other, but the connection is too poor to start. Try a "
               "cable instead of Wi-Fi, or start again";
    if (!a->our_count)
        return "Your firewall, VPN or network seems to block the game. Allow LegoStarwars.exe "
               "through the firewall, turn off any VPN, or try another network";
    if (same_network(a))
        return "You and your partner are on the same network, but it keeps the two PCs apart. Allow "
               "LegoStarwars.exe through the firewall on both, and don't use guest Wi-Fi";
    int ours = port_varies(a->ours, a->our_count), theirs = port_varies(a->theirs, a->their_count);
    if (ours && theirs)
        return "Neither of your networks allows direct connections. Use Tailscale on both PCs, or "
               "have one of you try another network";
    if (ours)
        return "Your network makes direct connections hard. Turn off any VPN, try another network, "
               "or use Tailscale on both PCs";
    if (theirs)
        return "Your partner's network makes direct connections hard. They can turn off any VPN or "
               "try another network, or you can both use Tailscale";
    return "Nothing from your partner's game gets through. Allow LegoStarwars.exe through the "
           "firewall on both PCs and turn off any VPN. If that doesn't help, use Tailscale on both";
}
