// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once
#include <stdint.h>
#include <string.h>
#include "pad-word.h"
#include "window.h"

// One packet covers both peers' maximum lead, the prediction window and
// the oldest hash still awaiting acknowledgement, even after packet loss.
// path_id increases on each nomination to reject stale paths after reconnect.
enum {
    MAX_DELAY = 6,
    MAX_HOLD = 12,
    HISTORY = 64,
    PACKET_MAGIC = 0x37435050,
    PKT_FLAG_RECONNECT = 1,
    // A change of delay is for this many steps after the last pad in the packet that first tells of it.
    // Without that packet the other game can't run more than MAX_HOLD + WINDOW steps past the pad before.
    CHANGE_LEAD = MAX_HOLD + WINDOW + 2,
    // Until the next change. Neither game can still replay a step from before the last one by then.
    CHANGE_APART = 2 * HISTORY,
};
typedef struct Packet {
    uint32_t magic;
    char run[16];
    uint32_t token[2];
    uint32_t sent, echo, last, delay, hold, rollback, confirmed, checked, observed;
    uint32_t path_id, flags;
    // `delay` and `hold` count from step `from`, and these before it. The host picks them for both.
    uint32_t from, old_delay, old_hold;
    uint32_t reach; // How many steps this PC can correct without showing it: comfortable_steps().
    PadWord input[HISTORY];
    uint32_t hash[HISTORY];
    uint16_t audit[HISTORY];
} Packet;
_Static_assert(sizeof(Packet) == 728, "Packet layout must stay packed across platforms");

// One-way transit in steps at 60 Hz, rounded up with a little jitter allowance.
static unsigned transit_steps(uint32_t rtt) {
    return 1 + ((rtt < 1000 ? rtt : 1000) * 30 + 150) / 1000;
}

// Corrections hide the trip for `reach` steps, 0 in lockstep. The delay covers the rest.
static unsigned choose_delay(unsigned requested, uint32_t rtt, unsigned reach) {
    if (requested)
        return requested;
    unsigned steps = transit_steps(rtt);
    steps = steps > reach ? steps - reach : 1;
    return steps > MAX_DELAY ? MAX_DELAY : steps;
}

// Corrections longer than this take so much of a 16.7 ms step that pictures come late. Two steps of the
// window are left for a packet that is lost or late.
static unsigned comfortable_steps(double ms_per_step) {
    double steps = 10.0 / (ms_per_step > 0.1 ? ms_per_step : 0.1);
    return steps >= WINDOW - 2 ? WINDOW - 2 : steps < 1 ? 1 : (unsigned)steps;
}

// The opening menus, loads and the last step out of a room can't be rewound, so they
// wait for the partner's pads. Give those frames enough extra delay to cover the trip at
// full speed: transit, a quarter frame of jitter and a frame of clock offset.
static unsigned choose_hold(unsigned delay, uint32_t rtt) {
    unsigned hold = rtt >= 360 ? MAX_HOLD : 1 + (rtt * 30 + 1249) / 1000;
    return hold < delay ? delay : hold > MAX_HOLD ? MAX_HOLD : hold;
}

// Follows what the link asks for: up soon, as a delay that is too short stops the game, and down only once
// that has been safe for a while. `wanted` is what the link needs now, and `relaxed` what it would need
// with a little to spare, so that a ping on the edge between two doesn't go back and forth.
enum { RISE_MS = 750, FALL_MS = 10000, SPARE_RTT_MS = 10 };
typedef struct Follow {
    double rising, falling; // Since when, or 0.
    unsigned low, high;
} Follow;

static unsigned follow(Follow *f, unsigned current, unsigned wanted, unsigned relaxed, double now) {
    if (wanted <= current) {
        f->rising = 0;
    } else {
        if (!f->rising || wanted < f->low)
            f->low = wanted;
        if (!f->rising)
            f->rising = now;
        if (now - f->rising >= RISE_MS)
            return f->low;
    }
    if (relaxed >= current) {
        f->falling = 0;
    } else {
        if (!f->falling || relaxed > f->high)
            f->high = relaxed;
        if (!f->falling)
            f->falling = now;
        if (now - f->falling >= FALL_MS)
            return f->high;
    }
    return current;
}

// Host: puts a change into the packet that is the first to carry pad `p->last`.
static int change_delay(Packet *p, unsigned delay, unsigned hold) {
    if ((delay == p->delay && hold == p->hold) || (p->from && p->last < p->from + CHANGE_APART))
        return 0;
    p->old_delay = p->delay;
    p->old_hold = p->hold;
    p->delay = delay;
    p->hold = hold;
    p->from = p->last + CHANGE_LEAD;
    return 1;
}

// Guest: takes the host's over as they are.
static void copy_delay(Packet *to, const Packet *from) {
    to->delay = from->delay;
    to->hold = from->hold;
    to->from = from->from;
    to->old_delay = from->old_delay;
    to->old_hold = from->old_hold;
}

// The pad a seat consumes on a frame; 0 is a neutral pad before its first one.
// Entering a held stretch keeps the last pad until the longer delay catches up,
// so a press is never consumed twice (Start would close the menu it opened).
static uint32_t pad_index(const Packet *p, uint32_t previous, uint32_t frame, int held) {
    uint32_t delay = frame < p->from ? (held ? p->old_hold : p->old_delay) : held ? p->hold : p->delay;
    uint32_t index = frame > delay ? frame - delay : 0;
    return index > previous ? index : previous;
}

static int fresh_echo(uint32_t echo, uint32_t probe_start, uint32_t now, uint32_t timeout_ms) {
    if (!echo)
        return 0;
    uint32_t elapsed = now - probe_start;
    if (elapsed >= 0x80000000u)
        return 0;
    return (uint32_t)(echo - probe_start) <= elapsed && (uint32_t)(now - echo) < timeout_ms;
}

static int valid_delay(const Packet *p, const Packet *peer) {
    if (p->delay > MAX_DELAY || p->hold < p->delay || p->hold > MAX_HOLD || p->reach > WINDOW)
        return 0;
    if (p->from && (!p->delay || !p->old_delay || p->old_delay > MAX_DELAY || p->old_hold < p->old_delay ||
                    p->old_hold > MAX_HOLD))
        return 0;
    // They only change together with `from`, which only grows.
    return !peer->delay || p->from > peer->from ||
           (p->from == peer->from && p->delay == peer->delay && p->hold == peer->hold);
}

// Either may not know of the other's newest yet.
static uint32_t longest_hold(const Packet *a, const Packet *b) {
    uint32_t hold = a->hold > b->hold ? a->hold : b->hold;
    if (a->from && a->old_hold > hold)
        hold = a->old_hold;
    return b->from && b->old_hold > hold ? b->old_hold : hold;
}

static int accept_packet(const Packet *p, const Packet *local, const Packet *peer,
                         const uint32_t token[2]) {
    if (!valid_delay(p, peer))
        return 0;
    uint32_t hold = longest_hold(p, local);
    if (p->magic != local->magic || memcmp(p->run, local->run, sizeof(p->run)) ||
        memcmp(p->token, token, sizeof(p->token)) ||
        (p->flags & ~PKT_FLAG_RECONNECT) || p->path_id < peer->path_id ||
        (p->last && !p->delay) || p->rollback > 1 ||
        (peer->delay && p->rollback != peer->rollback) || p->confirmed > p->last ||
        p->confirmed < peer->confirmed || p->confirmed > local->last + hold + 1 ||
        p->checked > p->confirmed || p->checked > local->confirmed || p->checked < peer->checked ||
        p->observed > local->last || p->observed < peer->observed || p->last < peer->last ||
        p->last > local->last + hold + 1 + (local->rollback && p->rollback ? WINDOW : 0))
        return 0;
    for (int i = 0; i < HISTORY; ++i)
        if (!pad_valid(p->input[i]))
            return 0;
    // Already submitted pad samples cannot change, even on retransmission.
    for (unsigned age = p->last - peer->last; age < HISTORY && age < p->last; ++age) {
        unsigned i = (p->last - age) % HISTORY;
        if (p->input[i] != peer->input[i])
            return 0;
    }
    return 1;
}

// These take a pad_index(), not a frame.
static int ready(const Packet *p, uint32_t index) {
    return p->delay && index <= p->last;
}

// Probes can carry newer pads before the host has nominated a return path.
// Keep the game stalled until both seats have acknowledged that path.
static int can_advance(const Packet *local, const Packet *peer, uint32_t index, int predict_ok) {
    if (((local->flags | peer->flags) & PKT_FLAG_RECONNECT) || local->path_id != peer->path_id)
        return 0;
    return ready(peer, index) ||
           (predict_ok && peer->delay && index <= peer->last + WINDOW);
}

// Leaving a held stretch skips the pads the shorter delay jumps over. Their
// buttons still count, so a short tap there isn't lost; directions don't.
static PadWord pad_at(const Packet *p, uint32_t previous, uint32_t index) {
    PadWord mask = index ? p->input[index % HISTORY] : 0;
    for (uint32_t i = previous + 1; i < index; ++i)
        mask |= p->input[i % HISTORY] & PAD_BUTTONS;
    return mask;
}

static PadWord predict(const Packet *p, uint32_t previous, uint32_t index) {
    return ready(p, index) ? pad_at(p, previous, index) : pad_at(p, p->last, p->last);
}

// Compare how many pads each seat was ahead at submission, without assuming
// synchronized clocks. Equal network transit cancels in the difference.
static int lead(const Packet *local, const Packet *peer) {
    return (int)(local->last - local->observed) - (int)(peer->last - peer->observed);
}
