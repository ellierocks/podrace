// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stdint.h>
#include <string.h>
#include "connect.h"

// Which of the partner's addresses to play over. The host picks, once it has timed every one that
// answers for a moment: the first answer often comes over a VPN, whose address is known at once,
// while a STUN server still has to be asked for the public one. Times are the link's milliseconds.
enum {
    MAX_PATHS = 16,
    PATH_SETTLE_MS = 1000,
    PATH_RESETTLE_MS = 200, // After a drop, when both games stand still.
    PATH_VPN_FACTOR = 2,    // Wait this many times as long before a VPN is all there is.
    PATH_FRESH_MS = 500,    // One that stopped answering is out.
    PATH_NEAR_MS = 2,       // Nothing to gain by waiting for a better one.
    PATH_SAMPLES = 8,       // About a third of a second.
};

typedef struct Path {
    Address at;
    uint32_t rtt, heard; // The lowest of the last samples, so that one good moment doesn't count for ever.
    uint32_t samples[PATH_SAMPLES];
    unsigned sampled;
} Path;

typedef struct Paths {
    Path list[MAX_PATHS];
    unsigned count;
    uint32_t since; // The first answer.
} Paths;

// Tailscale, Hamachi and Radmin VPN, as in the GameCube link's TunnelAddress(). They can answer and
// still lose the game's packets, so they're for when nothing else connects.
static int vpn_ip(uint32_t ip) {
    return ip >> 22 == 0x64400000u >> 22 || ip >> 24 == 25 || ip >> 24 == 26;
}

// Of IPv6 only the public addresses are offered. Any other is a VPN's.
static int vpn_address(const Address *at) {
    return at->ip ? vpn_ip(at->ip) : !public_six(at->six);
}

// For the log, which may not have addresses.
static const char *path_kind(const Address *at) {
    uint32_t ip = at->ip;
    return vpn_address(at) ? "vpn" : !ip ? "ipv6" : ip >> 24 == 127 ? "same-pc" : public_ip(ip) ? "internet" : "lan";
}

static void path_heard(Paths *paths, Address at, uint32_t rtt, uint32_t now) {
    if (!paths->count)
        paths->since = now;
    Path *path = NULL, *stalest = paths->list;
    for (unsigned i = 0; i < paths->count; ++i) {
        Path *p = &paths->list[i];
        if (same_address(&p->at, &at))
            path = p;
        if (now - p->heard > now - stalest->heard)
            stalest = p;
    }
    if (!path) {
        path = paths->count < MAX_PATHS ? &paths->list[paths->count++] : stalest;
        *path = (Path){.at = at};
    } else if (now - path->heard > PATH_FRESH_MS) {
        path->sampled = 0; // It went away and came back.
    }
    path->heard = now;
    path->samples[path->sampled++ % PATH_SAMPLES] = rtt;
    path->rtt = rtt;
    for (unsigned i = 0; i < PATH_SAMPLES && i < path->sampled; ++i)
        if (path->samples[i] < path->rtt)
            path->rtt = path->samples[i];
}

// The host picked path `ours`, and the guest should know of it by `due`. As long as its packets still name an older
// one, `theirs`, what the host sends on that path doesn't arrive.
static int path_untaken(uint32_t theirs, uint32_t ours, uint32_t due, uint32_t now) {
    return theirs < ours && (int32_t)(now - due) >= 0;
}

// The path to play over, or NULL while a better one may still answer.
static const Path *path_choose(const Paths *paths, uint32_t now, int again) {
    const Path *best = NULL;
    for (unsigned i = 0; i < paths->count; ++i) {
        const Path *p = &paths->list[i];
        if (now - p->heard > PATH_FRESH_MS)
            continue;
        int vpn = vpn_address(&p->at), best_vpn = best && vpn_address(&best->at);
        if (!best || vpn < best_vpn || (vpn == best_vpn && p->rtt < best->rtt))
            best = p;
    }
    if (!best)
        return NULL;
    int vpn = vpn_address(&best->at);
    if (!vpn && best->rtt <= PATH_NEAR_MS)
        return best;
    uint32_t settle = (again ? PATH_RESETTLE_MS : PATH_SETTLE_MS) * (vpn ? PATH_VPN_FACTOR : 1);
    return now - paths->since >= settle ? best : NULL;
}
