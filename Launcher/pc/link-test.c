// SPDX-License-Identifier: GPL-2.0-or-later
#include <assert.h>
#include "connect.h"
#include "link.h"
#include "lockstep.h"
#include "paths.h"
#include "stun.h"

static void history(void) {
    assert(choose_delay(0, 0, 0) == 1);
    assert(choose_delay(0, 60, 0) == 2);
    assert(choose_delay(0, 500, 0) == 6);
    assert(choose_delay(3, 500, 0) == 3 && choose_delay(3, 500, 6) == 3);
    Packet local = {.magic = 1, .run = "0123456789abcde", .delay = 6, .hold = 6};
    Packet peer = {0}, sent = local;
    const uint32_t key[] = {123, 456};
    memcpy(sent.token, key, sizeof(key));
    sent.delay = sent.hold = 2;
    assert(accept_packet(&sent, &local, &peer, key));
    ++sent.run[3];
    assert(!accept_packet(&sent, &local, &peer, key));
    --sent.run[3];
    ++sent.token[1];
    assert(!accept_packet(&sent, &local, &peer, key));
    --sent.token[1];
    sent.last = 8;
    assert(!accept_packet(&sent, &local, &peer, key));
    sent.last = 0;
    sent.input[0] = 0xfe0f; // Past the stick's grid.
    assert(!accept_packet(&sent, &local, &peer, key));
    sent.input[0] = 0;
    peer = sent;
    for (unsigned f = 1; f < 1000; ++f) {
        local.last = sent.last = f;
        sent.input[f % HISTORY] = f % 512;
        sent.hash[f % HISTORY] = 3 * f;
        if (!(f % 4)) {
            // Two lost packets must stall the third frame until it arrives.
            assert(!ready(&peer, f - 2));
            assert(accept_packet(&sent, &local, &peer, key));
            Packet old = peer;
            peer = sent;
            assert(!accept_packet(&old, &local, &peer, key));
        } else if ((f % 4) == 1) {
            peer = sent;
        }
        uint32_t index = pad_index(&peer, 0, f, 0);
        assert(ready(&peer, index));
        assert(pad_at(&peer, index, index) == (f <= 2 ? 0 : (f - 2) % 512));
        if (f > 2)
            assert(peer.hash[(f - 2) % HISTORY] == 3 * (f - 2));
    }
}

// Even with maximum delay on both seats, a peer at the far edge of the
// accepted window must still have the input and hash we're about to use.
static void maximum_lead(void) {
    Packet local = {.last = 24, .delay = MAX_DELAY, .hold = MAX_HOLD};
    Packet peer = {.delay = MAX_DELAY, .hold = MAX_HOLD};
    Packet sent = peer;
    unsigned needed = pad_index(&peer, 0, local.last, 1);
    assert(needed == local.last - MAX_HOLD);
    assert(!ready(&peer, needed));
    for (unsigned f = 1; f <= local.last + MAX_HOLD + 1; ++f) {
        sent.last = f;
        sent.input[f % HISTORY] = f;
        sent.hash[f % HISTORY] = f * 11;
    }
    assert(accept_packet(&sent, &local, &peer, local.token));
    assert(ready(&sent, needed));
    assert(pad_at(&sent, needed, needed) == needed);
    assert(sent.hash[needed % HISTORY] == needed * 11);
    ++sent.last;
    assert(!accept_packet(&sent, &local, &peer, local.token));
    sent = peer;
    sent.hold = MAX_HOLD + 1;
    assert(!accept_packet(&sent, &local, &peer, local.token));
    sent.hold = MAX_DELAY - 1;
    assert(!accept_packet(&sent, &local, &peer, local.token));
}

static void prediction(void) {
    Packet local = {.delay = 1, .hold = 1, .rollback = 1, .last = 150, .confirmed = 146};
    Packet peer = {.delay = 1, .hold = 1, .rollback = 1};
    local.observed = 146;
    peer.last = 146;
    peer.observed = 142;
    assert(lead(&local, &peer) == 0);
    peer.observed = 144;
    assert(lead(&local, &peer) == 2 && lead(&peer, &local) == -2);
    peer.last = peer.observed = 0;
    peer.input[0] = 7;
    assert(!predict(&peer, 0, 1));
    peer.last = 149;
    peer.input[149 % HISTORY] = 32;
    assert(ready(&peer, 149) && predict(&peer, 148, 149) == 32);
    for (unsigned i = 150; i <= 149 + WINDOW; ++i)
        assert(!ready(&peer, i) && predict(&peer, i - 1, i) == 32);
    Packet sent = peer;
    sent.last = 150 + 1 + WINDOW + 1;
    sent.input[150 % HISTORY] = 16;
    assert(accept_packet(&sent, &local, &peer, local.token));
    assert(predict(&sent, 149, 150) == 16 && predict(&peer, 149, 150) == 32);
    ++sent.last;
    assert(!accept_packet(&sent, &local, &peer, local.token));
    sent = peer;
    sent.input[149 % HISTORY] = 0;
    assert(!accept_packet(&sent, &local, &peer, local.token));
    sent = peer;
    sent.confirmed = sent.checked = 147;
    assert(!accept_packet(&sent, &local, &peer, local.token));
    sent.checked = 146;
    assert(accept_packet(&sent, &local, &peer, local.token));
    sent.rollback = 0;
    assert(!accept_packet(&sent, &local, &peer, local.token));
}

// Steps after CONFIRMED ran on predicted pads.
enum { CONFIRMED = 99, LIVE = 104 };
static Packet partner;
static PadWord ran_on[HISTORY];

static StepVerdict judge(unsigned frame) {
    uint32_t index = pad_index(&partner, 0, frame, 0);
    if (!ready(&partner, index))
        return STEP_UNKNOWN;
    return pad_at(&partner, index, index) == ran_on[frame % HISTORY] ? STEP_RIGHT : STEP_WRONG;
}

static void early_correction(void) {
    Packet local = {.delay = 1, .hold = 1, .rollback = 1, .last = LIVE};
    partner = (Packet){.delay = 1, .hold = 1, .rollback = 1, .last = 98};
    partner.input[98 % HISTORY] = 16;
    for (unsigned f = CONFIRMED; f <= LIVE; ++f)
        ran_on[f % HISTORY] = predict(&partner, f - 2, f - 1);
    unsigned right;
    // Nothing new, and nothing left to check.
    assert(!first_wrong(CONFIRMED, LIVE + 1, judge, &right) && right == CONFIRMED);
    assert(!first_wrong(LIVE, LIVE + 1, judge, &right) && right == LIVE);
    // Pads that match confirm their steps and no more.
    Packet sent = partner;
    sent.last = 101;
    sent.input[99 % HISTORY] = sent.input[100 % HISTORY] = sent.input[101 % HISTORY] = 16;
    assert(accept_packet(&sent, &local, &partner, local.token));
    partner = sent;
    assert(!first_wrong(CONFIRMED, LIVE + 1, judge, &right) && right == 102);
    // The step just shown is checked too, though not until it has run.
    sent.last = 103;
    sent.input[102 % HISTORY] = 16;
    sent.input[103 % HISTORY] = 32;
    assert(accept_packet(&sent, &local, &partner, local.token));
    partner = sent;
    assert(!first_wrong(CONFIRMED, LIVE, judge, &right) && right == LIVE - 1);
    assert(first_wrong(CONFIRMED, LIVE + 1, judge, &right) == LIVE && right == LIVE - 1);
    // Whatever arrives before the game goes back, that step stays wrong, and nothing after it counts.
    sent.input[103 % HISTORY] = 16;
    assert(!accept_packet(&sent, &local, &partner, local.token));
    for (unsigned f = 104; f <= 108; ++f) {
        sent = partner;
        sent.last = f;
        sent.input[f % HISTORY] = f % 2 ? 16 : 32;
        assert(accept_packet(&sent, &local, &partner, local.token));
        partner = sent;
        assert(first_wrong(CONFIRMED, LIVE + 1, judge, &right) == LIVE && right == LIVE - 1);
    }
    // Replayed on the real pad, it's settled.
    ran_on[LIVE % HISTORY] = predict(&partner, 102, 103);
    assert(!first_wrong(CONFIRMED, LIVE + 1, judge, &right) && right == LIVE);
}

// Menus and room changes run at the longer delay, play at the shorter one.
static void held_stretch(void) {
    assert(choose_hold(1, 0) == 2 && choose_hold(1, 20) == 2);
    assert(choose_hold(1, 60) == 4 && choose_hold(1, 120) == 5);
    assert(choose_hold(3, 0) == 3 && choose_hold(1, 5000) == MAX_HOLD);
    Packet p = {.delay = 1, .hold = 5, .last = 63};
    p.input[24] = 0x101 | PAD_LEFT; // A tap and a direction, right where the delay shortens.
    uint32_t index = 0, starts = 0;
    for (unsigned f = 1; f <= 40; ++f) {
        int held = f >= 11 && f <= 25;
        uint32_t previous = index;
        index = pad_index(&p, previous, f, held);
        assert(index >= previous);
        if (f <= 10)
            assert(index == f - 1);
        else if (f <= 14)
            assert(index == 9); // Keep the last pad until the delay grows.
        else if (held)
            assert(index == f - 5);
        else
            assert(index == f - 1);
        PadWord mask = pad_at(&p, previous, index);
        assert(!(mask & 1));
        starts += mask == (0x100 | PAD_LEFT);
    }
    assert(starts == 1);
}

// Corrections hide an ordinary trip, so only a long one, or a PC that is slow to correct, adds delay.
static void delay_for_link(void) {
    assert(choose_delay(0, 30, 6) == 1 && choose_delay(0, 200, 6) == 1);
    assert(choose_delay(0, 300, 6) == 4 && choose_delay(0, 5000, 6) == MAX_DELAY);
    assert(choose_delay(0, 200, 3) == 4 && choose_delay(0, 30, 3) == 1);
    assert(comfortable_steps(0) == 6 && comfortable_steps(1.5) == 6);
    assert(comfortable_steps(2.5) == 4 && comfortable_steps(4) == 2 && comfortable_steps(50) == 1);

    // Up within a second and to the least that was asked for. A single spike doesn't count.
    Follow f = {0};
    assert(follow(&f, 2, 7, 7, 1000) == 2 && follow(&f, 2, 2, 2, 1500) == 2);
    assert(follow(&f, 2, 9, 9, 2000) == 2 && follow(&f, 2, 5, 5, 2500) == 2);
    assert(follow(&f, 2, 8, 8, 2000 + RISE_MS) == 5);
    // Down after a while, to the most asked for meanwhile, and not when it's on the edge.
    f = (Follow){0};
    for (double t = 1000; t < 1000 + FALL_MS; t += 500)
        assert(follow(&f, 6, 2, t == 3000 ? 4 : 3, t) == 6);
    assert(follow(&f, 6, 2, 3, 1000 + FALL_MS) == 4);
    f = (Follow){0};
    for (double t = 1000; t < 5 * FALL_MS; t += 500)
        assert(follow(&f, 6, 5, (int)t % 5000 ? 5 : 6, t) == 6);
}

static uint32_t random_state = 1;
static uint32_t random_below(uint32_t n) {
    random_state = random_state * 1664525 + 1013904223;
    return (random_state >> 8) % n;
}

// Two games over a link that loses and delays packets, while the host keeps changing both delays by as
// much as it can. However far ahead either runs, both must use the same pads on every step.
static void changing_delays(void) {
    enum { STEPS = 20000, FLIGHT = 64 };
    static uint32_t chosen[2][STEPS + 1][2];
    unsigned changes = 0, shifted = 0;
    for (unsigned seed = 1; seed <= 40; ++seed) {
        random_state = seed;
        memset(chosen, 0, sizeof(chosen));
        Packet own[2], seen[2], sent[2][FLIGHT];
        unsigned sent_count[2] = {0}, arrived[2] = {0}, live[2] = {0};
        unsigned loss = random_below(60), limit = STEPS / 20;
        for (unsigned s = 0; s < 2; ++s) {
            own[s] = (Packet){.delay = 1, .hold = MAX_HOLD, .rollback = 1};
            seen[s] = own[s];
        }
        while (live[0] < limit || live[1] < limit) {
            unsigned s = random_below(2);
            // Whether the last step begun can run. Loads, which wait for the real pads, are the same steps
            // in both games.
            int held = live[s] / 37 % 3 == 0;
            uint32_t index = chosen[s][live[s]][1 - s];
            if (live[s] < limit && (!live[s] || can_advance(&own[s], &seen[s], index, !held)) &&
                live[s] < seen[s].last + HISTORY) {
                unsigned f = ++live[s];
                own[s].last = f;
                own[s].input[f % HISTORY] = f % 256;
                if (!s && random_below(3) == 0) {
                    unsigned delay = 1 + random_below(MAX_DELAY);
                    changes += change_delay(&own[0], delay, delay + random_below(MAX_HOLD - delay + 1));
                }
                held = f / 37 % 3 == 0;
                for (unsigned p = 0; p < 2; ++p)
                    chosen[s][f][p] = pad_index(&own[s], chosen[s][f - 1][p], f, held);
                shifted += f == own[s].from;
            }
            sent[s][sent_count[s]++ % FLIGHT] = own[s];
            // The other game hears some of them, in order, late by up to all that are on their way.
            unsigned other = 1 - s;
            if (sent_count[other] - arrived[other] > FLIGHT - 1)
                arrived[other] = sent_count[other] - (FLIGHT - 1);
            while (arrived[other] < sent_count[other] && random_below(4)) {
                const Packet *p = &sent[other][arrived[other]++ % FLIGHT];
                if (random_below(100) < loss)
                    continue;
                assert(accept_packet(p, &own[s], &seen[s], own[s].token));
                if (s && p->from > own[1].from) {
                    assert(p->from > live[1]); // In time for the step it's for.
                    copy_delay(&own[1], p);
                }
                seen[s] = *p;
            }
        }
        assert(!memcmp(chosen[0], chosen[1], sizeof(chosen[0])));
    }
    assert(changes > 100 && shifted > 100);

    Packet host = {.delay = 1, .hold = 3, .last = 50}, guest = host;
    assert(!change_delay(&host, 1, 3) && change_delay(&host, 2, 6) && host.from == 50 + CHANGE_LEAD);
    assert(accept_packet(&host, &guest, &guest, guest.token));
    // Not without a step that it's for, nor back again.
    Packet wrong = host;
    wrong.from = 0;
    assert(!accept_packet(&wrong, &guest, &guest, guest.token));
    assert(!accept_packet(&guest, &host, &host, guest.token));
    wrong = host;
    wrong.old_hold = MAX_HOLD + 1;
    assert(!accept_packet(&wrong, &guest, &guest, guest.token));
    // One at a time.
    host.last = host.from + CHANGE_APART - 1;
    assert(!change_delay(&host, 1, 3));
    ++host.last;
    assert(change_delay(&host, 1, 3) && host.old_delay == 2 && host.old_hold == 6);
}

static void binding_response(void) {
    uint8_t request[20] = {0, 1, 0, 0, 0x21, 0x12, 0xa4, 0x42, 0xab};
    uint8_t reply[40] = {1, 1, 0, 20};
    memcpy(reply + 4, request + 4, 16);
    const uint8_t attributes[] = {0x80, 0x22, 0, 1, 42, 0, 0, 0,
                                  0, 0x20, 0, 8, 0, 1, 0x21, 0x13, 0x5e, 0x12, 0xa4, 0x43};
    memcpy(reply + 20, attributes, sizeof(attributes));
    uint32_t ip;
    uint16_t port;
    assert(mapped_address(request, reply, sizeof(reply), &ip, &port));
    assert(!memcmp(&ip, "\x7f\0\0\1", 4) && port == 1);
    assert(!mapped_address(request, reply, 39, &ip, &port));
    ++reply[8];
    assert(!mapped_address(request, reply, sizeof(reply), &ip, &port));
    --reply[8];
    reply[23] = 100;
    assert(!mapped_address(request, reply, sizeof(reply), &ip, &port));
}

static void reconnect_protocol(void) {
    // Fresh echo validation: normal, long blackout, stale pre-probe, and 32-bit wraparound.
    assert(!fresh_echo(0, 1000, 1020, 30000));
    assert(fresh_echo(1000, 1000, 1020, 30000));
    assert(fresh_echo(11500, 1500, 11520, 30000));
    assert(!fresh_echo(1499, 1500, 11520, 30000));
    assert(!fresh_echo(11521, 1500, 11520, 30000));
    assert(!fresh_echo(1000, 1000, 31000, 30000));
    assert(fresh_echo(0x00000010u, 0xfffffff0u, 0x00000020u, 30000));
    assert(!fresh_echo(0xffffffe0u, 0xfffffff0u, 0x00000020u, 30000));

    // Monotonic path_id, reconnect flag, and stalled-frame resume without desync.
    Packet local = {.magic = PACKET_MAGIC, .run = "0123456789abcde", .delay = 2, .hold = 2, .last = 100, .path_id = 1};
    Packet peer = {.magic = PACKET_MAGIC, .run = "0123456789abcde", .delay = 2, .hold = 2, .last = 98, .path_id = 1};
    const uint32_t key[] = {7, 9};
    memcpy(peer.token, key, sizeof(key));

    Packet probe = peer;
    probe.flags = PKT_FLAG_RECONNECT;
    assert(accept_packet(&probe, &local, &peer, key));
    assert(!can_advance(&local, &probe, 98, 1));
    assert(!can_advance(&probe, &local, 98, 1));
    assert(can_advance(&local, &peer, 98 + WINDOW, 1));
    assert(!can_advance(&local, &peer, 98 + WINDOW + 1, 1));
    assert(!can_advance(&local, &peer, 99, 0));

    // Unknown flags must be rejected.
    probe.flags = 2;
    assert(!accept_packet(&probe, &local, &peer, key));
    probe.flags = 0;

    // Higher path_id advances peer; stale lower path_id is then rejected.
    probe.path_id = 2;
    probe.last = 99;
    probe.input[99 % HISTORY] = 0x12;
    probe.hash[99 % HISTORY] = 0xdeadbeefu;
    assert(accept_packet(&probe, &local, &peer, key));
    peer = probe;
    probe.path_id = 1;
    assert(!accept_packet(&probe, &local, &peer, key));

    // After resuming on path_id = 2, frame 101 consumes frame 99 cleanly.
    assert(!can_advance(&local, &peer, 99, 1));
    local.path_id = 2;
    assert(can_advance(&local, &peer, 99, 0));
    assert(ready(&peer, 99));
    assert(pad_at(&peer, 98, 99) == 0x12);
    assert(peer.hash[99 % HISTORY] == 0xdeadbeefu);
}

#define FOUR(ip, port) {ip, port, {0}}

static void connect_reasons(void) {
    // Only addresses that name a network.
    static const uint32_t private_ips[] = {0x0a000001, 0x7f000001, 0x64400001, 0x647fffff, 0xa9fe0101,
                                           0xac100001, 0xac1fffff, 0xc0a80101, 0xe0000001, 0};
    static const uint32_t public_ips[] = {0x08080808, 0x643fffff, 0x64800000, 0xac0fffff, 0xac200000,
                                          0xc0a90001, 0xcb007101};
    for (unsigned i = 0; i < sizeof(private_ips) / sizeof(*private_ips); ++i)
        assert(!public_ip(private_ips[i]));
    for (unsigned i = 0; i < sizeof(public_ips) / sizeof(*public_ips); ++i)
        assert(public_ip(public_ips[i]));

    const Address steady[] = {FOUR(0xcb007101, 5000)}, varies[] = {FOUR(0xcb007101, 5000), FOUR(0xcb007101, 5001)};
    const Address far[] = {FOUR(0xc0a80105, 4000), FOUR(0xc6336401, 6000)};
    // Two adapters' private ports, and one port on two addresses, say nothing about the router.
    const Address far_varies[] = {FOUR(0xc0a80105, 4000), FOUR(0xc6336401, 6000), FOUR(0xc6336401, 6001)};
    const Address lan[] = {FOUR(0xc0a80105, 4000), FOUR(0xc0a80105, 4001), FOUR(0xcb007101, 6000)};
    assert(!port_varies(steady, 1) && port_varies(varies, 2) && !port_varies(far, 2) && !port_varies(lan, 3));

    const struct {
        Attempt attempt;
        const char *says;
    } cases[] = {
        {{0, 0, 0, steady, NULL, 1, 0}, "hasn't started"},
        {{1, 1, 0, steady, far, 1, 2}, "yours can't reach theirs"},
        {{1, 1, 1, steady, far, 1, 2}, "too poor"},
        {{1, 0, 0, NULL, far, 0, 2}, "Your firewall, VPN"},
        {{1, 0, 0, steady, lan, 1, 3}, "same network"},
        {{1, 0, 0, varies, far_varies, 2, 3}, "Neither of your networks"},
        {{1, 0, 0, varies, far, 2, 2}, "Your network makes"},
        {{1, 0, 0, steady, far_varies, 1, 3}, "Your partner's network makes"},
        {{1, 0, 0, steady, far, 1, 2}, "Nothing from your partner"},
    };
    for (unsigned i = 0; i < sizeof(cases) / sizeof(*cases); ++i) {
        const char *reason = connect_problem(&cases[i].attempt);
        assert(strstr(reason, cases[i].says));
        // It goes into JSON as it is, and the launcher ends the sentence.
        assert(!strpbrk(reason, "\"\\\n") && reason[strlen(reason) - 1] != '.' && strlen(reason) < 300);
    }
}

static void best_path(void) {
    const Address vpn = FOUR(0x64501234, 1), home = FOUR(0xc0a80105, 2), internet = FOUR(0xcb007101, 3),
                  other = FOUR(0xcb007101, 4);
    assert(!strcmp(path_kind(&vpn), "vpn") && !strcmp(path_kind(&home), "lan"));
    assert(!strcmp(path_kind(&internet), "internet") && !strcmp(path_kind(&(Address)FOUR(0x7f000001, 1)), "same-pc"));
    assert(vpn_ip(0x19000001) && vpn_ip(0x1a000001) && !vpn_ip(0x643fffff) && !vpn_ip(0x64800000));
    uint32_t start = 0xffffff00u; // The clock may wrap.

    // The VPN answers first and sooner, but the public address wins, at its lowest ping.
    Paths paths = {0};
    assert(!path_choose(&paths, start, 0));
    for (uint32_t t = 0; t <= PATH_SETTLE_MS; t += 40) {
        path_heard(&paths, vpn, 10, start + t);
        if (t >= 200) {
            path_heard(&paths, internet, t == 800 ? 30 : 55, start + t);
            path_heard(&paths, other, 40, start + t);
        }
        const Path *path = path_choose(&paths, start + t, 0);
        assert(t < PATH_SETTLE_MS ? !path : path && path->at.port == internet.port && path->rtt == 30);
    }
    // One that went quiet doesn't.
    path_heard(&paths, vpn, 10, start + 3000);
    assert(path_choose(&paths, start + 3000, 0)->at.port == vpn.port);
    assert(!path_choose(&paths, start + 4000, 0));

    // A VPN alone gets its turn later, and sooner after a drop.
    for (int again = 0; again < 2; ++again) {
        uint32_t wait = PATH_VPN_FACTOR * (again ? PATH_RESETTLE_MS : PATH_SETTLE_MS);
        paths = (Paths){0};
        path_heard(&paths, vpn, 1, start);
        path_heard(&paths, vpn, 1, start + wait - 1);
        assert(!path_choose(&paths, start + wait - 1, again));
        assert(path_choose(&paths, start + wait, again)->at.port == vpn.port);
    }

    // One room, or one PC: nothing better can come.
    paths = (Paths){0};
    path_heard(&paths, vpn, 0, start);
    path_heard(&paths, home, 1, start);
    assert(path_choose(&paths, start, 0)->at.port == home.port);

    // One good moment is forgotten, whether the path was quiet since or not.
    for (int quiet = 0; quiet < 2; ++quiet) {
        paths = (Paths){0};
        for (uint32_t t = 0; t <= PATH_SETTLE_MS; t += 40) {
            path_heard(&paths, internet, 40, start + t);
            if (t == 40 || t >= (quiet ? 640 : 80))
                path_heard(&paths, other, t == 40 ? 10 : 400, start + t);
        }
        const Path *path = path_choose(&paths, start + PATH_SETTLE_MS, 0);
        assert(path->at.port == internet.port && path->rtt == 40);
    }

    // A full list gives up the one that has been quiet longest.
    paths = (Paths){0};
    for (unsigned i = 0; i <= MAX_PATHS; ++i)
        path_heard(&paths, (Address)FOUR(internet.ip, (uint16_t)(100 + i)), 50 + i, start + i);
    assert(paths.count == MAX_PATHS && paths.list[0].at.port == 100 + MAX_PATHS && paths.list[1].at.port == 101);
}

static void one_way_path(void) {
    uint32_t due = 100; // The clock wraps between the pick and this.
    assert(!path_untaken(4, 5, due, 0xffffff00u) && !path_untaken(4, 5, due, due - 1));
    assert(path_untaken(4, 5, due, due) && path_untaken(0, 1, due, due + 60000));
    assert(!path_untaken(5, 5, due, due + 60000) && !path_untaken(6, 5, due, due + 60000));
}

static void ipv6(void) {
    static const struct {
        const char *text;
        int good;
    } cases[] = {
        {"26001701051c09309dfafdeaf8c2ee4f", 1}, {"20010db8000000000000000000000001", 1}, {"c0a80105", 1},
        {"20010000000000000000000000000001", 0}, // Teredo
        {"20020102030400000000000000000001", 0}, // 6to4
        {"fd7a115ca1e00000000000000000782d", 0}, // Tailscale
        {"fe800000000000000000000000000001", 0}, {"00000000000000000000000000000001", 0},
        {"00000000", 0}, {"e0000001", 0}, {"26001701051c0930", 0}, {"", 0},
    };
    for (unsigned i = 0; i < sizeof(cases) / sizeof(*cases); ++i) {
        Address at = {0};
        char text[33];
        assert(read_address(cases[i].text, &at) == cases[i].good);
        if (cases[i].good) {
            write_address(text, &at);
            assert(!strcmp(text, cases[i].text));
        }
    }

    Address six = {.port = 5}, vpn = {.port = 5, .six = {0xfd, 0x7a}};
    assert(read_address(cases[0].text, &six));
    Address same = six, next = six;
    next.six[15]++;
    assert(same_address(&six, &same) && !same_address(&six, &next) && !same_address(&six, &vpn));
    assert(!strcmp(path_kind(&six), "ipv6") && !strcmp(path_kind(&vpn), "vpn"));
    // Whichever is faster, and it says nothing about the router's ports.
    const Address four = FOUR(0xcb007101, 5000);
    for (uint32_t rtt = 20; rtt <= 40; rtt += 20) {
        Paths paths = {0};
        for (uint32_t t = 0; t <= PATH_SETTLE_MS; t += 40) {
            path_heard(&paths, four, 30, t);
            path_heard(&paths, six, rtt, t);
        }
        assert(paths.count == 2);
        assert(same_address(&path_choose(&paths, PATH_SETTLE_MS, 0)->at, rtt < 30 ? &six : &four));
    }
    const Address both[] = {six, next, four};
    assert(!port_varies(both, 3));
}

int main(void) {
    ipv6();
    best_path();
    one_way_path();
    connect_reasons();
    history();
    maximum_lead();
    prediction();
    early_correction();
    held_stretch();
    delay_for_link();
    changing_delays();
    binding_response();
    reconnect_protocol();
    return 0;
}
