// SPDX-License-Identifier: GPL-2.0-or-later
#include <assert.h>
#include <stdio.h>
#include "repair-wire.h"

static uint32_t rng = 1;
static uint32_t roll(void) {
    rng ^= rng << 13;
    rng ^= rng >> 17;
    return rng ^= rng << 5;
}

// Sends a message with `loss` percent of the packets lost each way and checks that it arrives.
// Returns the milliseconds it took.
static double transfer(uint32_t total, unsigned loss, double one_way) {
    enum { FLYING = 4096 };
    static struct {
        double at;
        uint32_t size;
        union {
            RepairData data;
            RepairReport report;
        } packet;
    } flying[FLYING];
    static RepairSender sender;
    static RepairReceiver receiver;
    memset(flying, 0, sizeof(flying));
    uint8_t *data = malloc(total);
    for (uint32_t i = 0; i < total; ++i)
        data[i] = roll();
    repair_send(&sender, data, total, 0);
    double now = 0, window = 0;
    uint32_t sent_in_window = 0;
    for (; !repair_complete(&receiver); now += 0.5) {
        assert(now < 60000);
        for (unsigned i = 0; i < FLYING; ++i) {
            if (!flying[i].size || flying[i].at > now)
                continue;
            if (flying[i].packet.data.head.kind == REPAIR_DATA) {
                assert(repair_chunk(&receiver, &flying[i].packet, flying[i].size));
                if (roll() % 100 >= loss) {
                    RepairReport r = {.phase = REPAIR_RECEIVING, .count = receiver.count};
                    memcpy(r.held, receiver.have, sizeof(receiver.have));
                    assert(repair_valid_report(&r, sizeof(r)));
                    flying[i].packet.report = r;
                    flying[i].size = sizeof(r);
                    flying[i].at = now + one_way;
                    continue;
                }
            } else {
                repair_acked(&sender, &flying[i].packet.report);
            }
            flying[i].size = 0;
        }
        RepairData out = {.head = {.kind = REPAIR_DATA}};
        uint32_t burst = 0;
        for (uint32_t size; (size = repair_next(&sender, now, 40 + 3 * one_way, &out));) {
            burst += size;
            sent_in_window += size;
            if (roll() % 100 < loss)
                continue;
            unsigned slot = 0;
            while (flying[slot].size)
                assert(++slot < FLYING);
            flying[slot].packet.data = out;
            flying[slot].size = size;
            flying[slot].at = now + one_way;
        }
        assert(burst <= REPAIR_BURST + sizeof(RepairData));
        if (now - window >= 100) {
            // The rate leaves room for the pads, whatever is lost.
            assert(sent_in_window <= REPAIR_RATE * 100 * 1.1 + REPAIR_BURST);
            window = now;
            sent_in_window = 0;
        }
    }
    assert(receiver.total == total && !memcmp(receiver.data, data, total));
    assert(repair_hash(receiver.data, total) == receiver.check);
    repair_forget(&receiver);
    free(data);
    return now;
}

static void bad_chunks(void) {
    static uint8_t bytes[2000];
    RepairSender sender;
    RepairReceiver receiver = {0};
    RepairData good, bad;
    repair_send(&sender, bytes, sizeof(bytes), 0);
    uint32_t size = repair_next(&sender, 0, 40, &good);
    assert(size == sizeof(good) && good.index == 0);
    assert(!repair_chunk(&receiver, &good, size - 1) && !repair_chunk(&receiver, &good, 20));
#define REJECT(change)                                                                             \
    bad = good;                                                                                    \
    change;                                                                                        \
    assert(!repair_chunk(&receiver, &bad, size))
    REJECT(bad.index = 3);
    REJECT(bad.index = 0xffffffffu);
    REJECT(bad.length = 899);
    REJECT(bad.length = 0xffffffffu);
    REJECT(bad.total = 0);
    REJECT(bad.total = REPAIR_MAX + 1);
    REJECT(bad.total = 0xffffffffu);
    assert(!receiver.data && repair_chunk(&receiver, &good, size) && receiver.held == 1);
    assert(repair_chunk(&receiver, &good, size) && receiver.held == 1); // Again.
    // Once a message has started, a chunk of another one changes nothing.
    REJECT(bad.total = 1900);
    REJECT(++bad.check);
    REJECT(bad.index = 2); // The last is shorter.
    assert(receiver.held == 1);
    RepairReport report = {.phase = REPAIR_RECEIVING, .count = REPAIR_CHUNKS + 1};
    assert(!repair_valid_report(&report, sizeof(report)));
    report.count = 2; // Another message's.
    memset(report.held, 255, sizeof(report.held));
    repair_acked(&sender, &report);
    assert(!sender.held);
    report.phase = 5;
    assert(!repair_valid_report(&report, sizeof(report)) && !repair_valid_report(&report, 50));
    repair_forget(&receiver);
}

enum { PAGES = 6 };
static const uint32_t sizes[PAGES] = {4096, 4096, 4096, 2720, 4, 4096};
static uint32_t size_of_page(uint32_t page) {
    assert(page < PAGES);
    return sizes[page];
}

static uint32_t pack(uint8_t *out, const RepairWords *runs, const RepairFix *fixes, uint32_t count) {
    RepairImage image = {.pages = PAGES, .runs = runs->used, .fixes = count};
    memcpy(out, &image, sizeof(image));
    memcpy(out + sizeof(image), runs->words, runs->used * 4);
    memcpy(out + sizeof(image) + runs->used * 4, fixes, count * sizeof(*fixes));
    return sizeof(image) + runs->used * 4 + count * sizeof(*fixes);
}

static int parses(const uint8_t *data, uint32_t total) {
    const uint32_t *runs;
    const RepairFix *fixes;
    return repair_parse(data, total, repair_hash(data, total), PAGES, size_of_page, &runs, &fixes) != NULL;
}

// Writes a parsed message as repair.c does, with an assertion where a write would leave a page.
static void replay(const uint8_t *data, uint32_t total, uint32_t (*memory)[REPAIR_WORDS]) {
    const uint32_t *runs;
    const RepairFix *fixes;
    const RepairImage *image =
        repair_parse(data, total, repair_hash(data, total), PAGES, size_of_page, &runs, &fixes);
    if (!image)
        return;
    for (uint32_t i = 0; i < image->runs;) {
        uint32_t head = runs[i++], count = (head & 127) + 1;
        for (uint32_t n = 0; n < count; ++n) {
            uint32_t place = (head >> 7) + n, page = place / REPAIR_WORDS;
            assert(page < PAGES && place % REPAIR_WORDS < sizes[page] / 4 && i < image->runs);
            memory[page][place % REPAIR_WORDS] = runs[i++];
        }
    }
    for (uint32_t i = 0; i < image->fixes; ++i) {
        uint32_t page = fixes[i].place / REPAIR_WORDS;
        assert(page < PAGES && fixes[i].place % REPAIR_WORDS < sizes[page] / 4);
        assert(fixes[i].kind != FIX_ALIAS || (fixes[i].from / REPAIR_WORDS < PAGES &&
                                              fixes[i].from % REPAIR_WORDS <
                                                  sizes[fixes[i].from / REPAIR_WORDS] / 4));
        memory[page][fixes[i].place % REPAIR_WORDS] = fixes[i].value;
    }
}

static void messages(void) {
    static uint32_t before[PAGES][REPAIR_WORDS], now[PAGES][REPAIR_WORDS], other[PAGES][REPAIR_WORDS];
    static uint8_t data[1 << 17];
    RepairWords runs = {0};
    uint32_t run = 0;
    for (unsigned page = 0; page < PAGES; ++page) {
        for (unsigned word = 0; word < sizes[page] / 4; ++word) {
            before[page][word] = now[page][word] = roll();
            // All of page 1, to cross into page 2 and past the longest run.
            if (page == 1 || (page == 2 && word < 3) || roll() % 5 == 0)
                now[page][word] = roll();
            if (now[page][word] != before[page][word])
                repair_change(&runs, &run, page * REPAIR_WORDS + word, now[page][word]);
        }
    }
    assert(!runs.full);
    RepairFix fixes[2] = {{.place = 3 * REPAIR_WORDS, .kind = FIX_ALIAS, .from = 4 * REPAIR_WORDS, .value = 9},
                          {.place = 4 * REPAIR_WORDS, .kind = FIX_OWN, .value = 8}};
    uint32_t total = pack(data, &runs, fixes, 2);
    now[3][0] = 9;
    now[4][0] = 8;
    memcpy(other, before, sizeof(other));
    replay(data, total, other);
    assert(!memcmp(other, now, sizeof(now)));

    // One thing wrong at a time.
    const uint32_t *r;
    const RepairFix *f;
    assert(!repair_parse(data, total, repair_hash(data, total) + 1, PAGES, size_of_page, &r, &f));
    assert(!repair_parse(data, total, repair_hash(data, total), PAGES + 1, size_of_page, &r, &f));
    assert(!parses(data, total - 4) && !parses(data, total - 1) && !parses(data, 8) && !parses(data, 0));
    const uint32_t bad_runs[][2] = {
        {(PAGES * REPAIR_WORDS) << 7, 1},          // No such page.
        {0xffffffffu, 1},                          //
        {(3 * REPAIR_WORDS + 680) << 7, 1},        // Past a short block.
        {(4 * REPAIR_WORDS + 1) << 7, 1},          //
        {(0 * REPAIR_WORDS + 1023) << 7 | 1, 1},   // Runs into the next page.
        {5, 1},                                    // More words than there are.
    };
    for (unsigned i = 0; i < sizeof(bad_runs) / sizeof(bad_runs[0]); ++i) {
        RepairWords one = {.words = (uint32_t *)bad_runs[i], .used = 2};
        assert(!parses(data, pack(data, &one, fixes, 0)));
    }
    const uint32_t good_run[2] = {(3 * REPAIR_WORDS + 679) << 7, 1};
    RepairWords one = {.words = (uint32_t *)good_run, .used = 2};
    assert(parses(data, pack(data, &one, fixes, 2)));
    RepairImage *image = (RepairImage *)data;
    image->fixes = 0x40000002u; // Times sixteen, this wraps to 32.
    assert(!parses(data, total));
    const RepairFix bad_fixes[] = {
        {.place = PAGES * REPAIR_WORDS, .kind = FIX_OWN},
        {.place = 3 * REPAIR_WORDS + 680, .kind = FIX_OWN},
        {.place = 0, .kind = 0},
        {.place = 0, .kind = FIX_OWN + 1},
        {.place = 0, .kind = FIX_ALIAS, .from = 0xffffffffu},
        {.place = 0, .kind = FIX_ALIAS, .from = 4 * REPAIR_WORDS + 1},
    };
    for (unsigned i = 0; i < sizeof(bad_fixes) / sizeof(bad_fixes[0]); ++i)
        assert(!parses(data, pack(data, &one, &bad_fixes[i], 1)));

    // Random damage either fails to parse or stays inside the pages.
    unsigned accepted = 0;
    static uint8_t damaged[sizeof(data)];
    total = pack(data, &runs, fixes, 2);
    for (unsigned i = 0; i < 20000; ++i) {
        memcpy(damaged, data, total);
        for (unsigned n = 1 + roll() % 4; n; --n) {
            uint32_t at = roll() % 3 ? roll() % total : roll() % sizeof(RepairImage);
            damaged[at] = roll();
        }
        accepted += parses(damaged, total);
        replay(damaged, total, other);
    }
    assert(accepted);
    free(runs.words);
}

// Run the production capture and encoder with a sparse, relocatable snapshot.
#define REPAIR_TEST
#include "replay-format.h"
typedef int BOOL;
typedef uint8_t BYTE;
typedef uint32_t DWORD;
enum { FALSE, TRUE };
typedef struct StateCapture StateCapture;
typedef struct { BOOL readable; } Region;
typedef struct { Region last; } RegionCache;
enum { ALIAS = 0x50000000, OBJECT = 0x51000000, TERRAIN = 0x60000000 };
static const Region *find_region(RegionCache *cache, DWORD v) {
    cache->last.readable = v == ALIAS || v == OBJECT;
    return &cache->last;
}
static BOOL system_object_in(RegionCache *cache, DWORD v) {
    (void)cache;
    return v == OBJECT;
}
static const uintptr_t replay_seeds[ROOM_SEEDS] = {0x76b024};
static BOOL audit_counter(DWORD at) { return at == 0x76b028; }
static BOOL audit_counter_overlaps(DWORD start, DWORD end) { return start <= 0x76b028 && end > 0x76b028; }
static unsigned snapshot_pages(void);
static int snapshot_view(unsigned frame, const BYTE **pages);
static DWORD page_start(unsigned page);
static uint32_t page_size(unsigned page);
#include "repair.c"

static const BYTE *view[MAX_TOUCHED];
static DWORD starts[] = {0x20000000, 0, 0, 0x76b000, CONSOLE - 4, TERRAIN, TERRAIN + PAGE};
static unsigned snapshot_pages(void) { return base_pages; }
static int snapshot_view(unsigned frame, const BYTE **pages) {
    memcpy(pages, view, base_pages * sizeof(*pages));
    return frame + 1;
}
static DWORD page_start(unsigned page) { return starts[page]; }
static uint32_t page_size(unsigned page) { return page == 6 ? 19 : PAGE; }

static void objects(void) {
    enum { AT = 0x20000100, NUMBER = 0x98720008 };
    RegionCache cache = {0};
    DWORD value;
    // The guest's own object wins, whatever the host sent.
    assert(own_object(&cache, AT, OBJECT, 0x51000008, 0x20000000, 1, &value) && value == OBJECT);
    // A number that happened to be an object's address in the host's game.
    assert(own_object(&cache, AT, NUMBER, OBJECT + 8, 0x20000000, 1, &value) && value == OBJECT + 8);
    // Readable here, but still no object.
    assert(own_object(&cache, AT, ALIAS, OBJECT + 8, 0x20000000, 1, &value) && value == OBJECT + 8);
    // Never the host's address where this game holds nothing.
    assert(!own_object(&cache, AT, 0, OBJECT + 8, 0x20000000, 1, &value));
    assert(own_object(&cache, PIECES + 12, 0, OBJECT + 8, 0x20000000, 1, &value) && !value);
    // Files from before the word was kept.
    assert(own_object(&cache, AT, ALIAS, 0, 0x20000000, 1, &value) && value == ALIAS);
    assert(!own_object(&cache, AT, NUMBER, 0, 0x20000000, 1, &value));
}

static void checkpoints(void) {
    static DWORD before[7][REPAIR_WORDS], now[7][REPAIR_WORDS];
    static BYTE *baseline[MAX_TOUCHED];
    epoch = 10;
    arena_pages = 3;
    base_pages = 7;
    touched = 2;
    base = baseline;
    for (unsigned i = 0; i < base_pages; ++i) {
        base[i] = i == 1 ? NULL : (BYTE *)before[i];
        view[i] = (BYTE *)now[i];
    }
    now[0][0] = 11;
    now[0][1] = 12;
    now[0][2] = TERRAIN + PAGE + 7;
    now[0][3] = ALIAS;
    now[0][4] = OBJECT;
    before[2][5] = now[2][5] = ALIAS; // Only present on an unchanged page.
    before[3][9] = now[3][9] = 42;
    before[3][10] = now[3][10] = 43;
    now[4][0] = 99;
    before[4][1] = ALIAS; // The later alias and both changes inside the console are ignored.
    now[4][2] = 33;
    uint8_t *sync, *async;
    uint32_t size, bytes;
    StateCapture *cap = state_capture(70, STATE_REPAIR, 5, 123);
    assert(cap && cap->count == 6 && cap->pages[1].number == 2);
    assert(cap->pages[1].now == cap->pages[1].then && cap->pages[2].now != cap->pages[2].then);
    StateCapture *second = state_capture(71, STATE_PLAY, 6, 456);
    assert(second && !state_capture(72, STATE_PLAY, 7, 789));
    assert(state_build(70, STATE_REPAIR, 5, 123, &sync, &size)); // Fallback at the slot limit.
    state_capture_free(second);
    memset(before, 0, sizeof(before));
    memset(now, 0, sizeof(now));
    starts[5] = 0;
    epoch = base_pages = arena_pages = 0;
    assert(state_encode(cap, &async, &bytes) && bytes == size && !memcmp(sync, async, size));
    StateHead head;
    assert(podp_state(&(PodpChunk){PODP_STATE, bytes, async}, &head));
    assert(head.frame == 70 && head.base == 10 && head.reason == STATE_REPAIR && head.flag == 71);
    assert(head.level == 5 && head.hash == 123 && head.runs == 11 && head.fixes == 3);
    const uint32_t expected[] = {
        PLACE_ARENA, 2, 11, 12, 0x76b024, 2, 42, 43, CONSOLE - 4, 1, 99,
        PLACE_ARENA + 8, FIX_BLOCK, PLACE_BLOCKS + PAGE + 7,
        PLACE_ARENA + 12, FIX_ALIAS, PLACE_ARENA + 2 * PAGE + 20,
        PLACE_ARENA + 16, FIX_OWN, OBJECT,
    };
    assert(size == sizeof(head) + sizeof(expected) && !memcmp(async + sizeof(head), expected, sizeof(expected)));
    free(sync);
    free(async);
    state_capture_free(cap);
    assert(!state_capture_pending() && !atomic_load(&capture_bytes));

    // Charge a copy for each page even when the test reuses the same source.
    epoch = 10;
    for (unsigned i = 0; i < MAX_TOUCHED; ++i) {
        base[i] = (BYTE *)before[0];
        view[i] = (BYTE *)now[0];
    }
    touched = base_pages = arena_pages = CAPTURE_BYTES / PAGE;
    assert(!state_capture(70, STATE_PLAY, 0, 0)); // Page table takes it over the per-capture cap.
    touched = base_pages = arena_pages = IN_FLIGHT_BYTES / (2 * PAGE);
    cap = state_capture(70, STATE_PLAY, 0, 0);
    assert(cap && !state_capture(71, STATE_PLAY, 0, 0)); // Under the slot limit but over total bytes.
    state_capture_free(cap);
    assert(!state_capture_pending() && !atomic_load(&capture_bytes));
}

int main(void) {
    objects();
    checkpoints();
    bad_chunks();
    messages();
    transfer(1, 0, 10);
    transfer(REPAIR_CHUNK, 0, 10);
    transfer(REPAIR_CHUNK + 1, 50, 10);
    transfer(REPAIR_MAX, 10, 50);
    printf("60 KB one way at 25 ms: %.0f ms, 5%% loss %.0f ms, 20%% loss %.0f ms\n",
           transfer(60000, 0, 25), transfer(60000, 5, 25), transfer(60000, 20, 25));
    return 0;
}
