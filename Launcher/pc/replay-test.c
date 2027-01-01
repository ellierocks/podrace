// SPDX-License-Identifier: GPL-2.0-or-later
// cc -O2 -Wall -Wextra -Werror Launcher/pc/replay-test.c -o replay-test
// The bytes here are what released files hold. A change that breaks this test breaks those files.
#include <assert.h>
#include <stdio.h>
#include "replay-format.h"
#include "splits.c"

static uint8_t file[1 << 16];
static size_t length;
static uint32_t crc;

static void begin(unsigned version) {
    memset(file, 0, sizeof(file));
    memcpy(file, "PODP", 4);
    file[4] = (uint8_t)version;
    length = PODP_HEADER_SIZE;
    crc = podp_crc(0, file, length);
}

static void add(uint8_t tag, const void *data, uint32_t size) {
    uint8_t *head = file + length;
    head[0] = tag;
    put_u32(head + 1, size);
    if (size)
        memcpy(head + PODP_CHUNK_HEAD, data, size);
    crc = podp_crc(crc, head, PODP_CHUNK_HEAD + size);
    length += PODP_CHUNK_HEAD + size;
    if (file[4] >= PODP_CHECKED) {
        put_u32(file + length, crc);
        length += PODP_CHUNK_TAIL;
    }
}

static unsigned count(PodpReader *r, size_t size) {
    PodpChunk c;
    unsigned chunks = 0;
    assert(podp_open(r, file, size));
    while (podp_next(r, &c))
        ++chunks;
    return chunks;
}

// The launcher's tests hold the same bytes.
static void bytes(void) {
    assert(podp_crc(0, "123456789", 9) == 0xcbf43926u);
    assert(podp_crc(podp_crc(0, "1234", 4), "56789", 5) == 0xcbf43926u);
    static const uint8_t expected[] = {
        'P', 'O', 'D', 'P', 4, 0, 0, 0,                   // Header.
        1, 2, 0, 0, 0, '{', '}', 0x62, 0x71, 0x31, 0xb6,  // META.
        4, 0, 0, 0, 0, 0x90, 0x34, 0xe5, 0x94,            // FOOTER, empty here.
    };
    begin(4);
    add(PODP_META, "{}", 2);
    add(PODP_FOOTER, NULL, 0);
    if (length != sizeof(expected) || memcmp(file, expected, length)) {
        for (size_t i = 0; i < length; ++i)
            fprintf(stderr, "0x%02x, ", file[i]);
        assert(!"the file's bytes changed");
    }
}

static void versions(void) {
    PodpReader r;
    for (unsigned version = 1; version <= 4; ++version) {
        begin(version);
        add(PODP_META, "{}", 2);
        add(0x7f, "from a newer Podrace", 20);
        add(PODP_FOOTER, "12345678", 8);
        assert(count(&r, length) == 3 && !r.cut && r.version == version);
    }
    begin(5);
    assert(!podp_open(&r, file, length) && r.version == 5);
    begin(0);
    assert(!podp_open(&r, file, length));
    begin(4);
    file[3] = 'R';
    assert(!podp_open(&r, file, length));
    assert(!podp_open(&r, file, 7));
}

// Wherever it was cut or damaged, everything before that is good.
static void damage(void) {
    PodpReader r;
    size_t ends[4] = {PODP_HEADER_SIZE};
    begin(4);
    for (unsigned i = 1; i < 4; ++i) {
        add(PODP_FRAMES, "some steps", 10);
        ends[i] = length;
    }
    for (size_t size = PODP_HEADER_SIZE; size <= length; ++size) {
        unsigned whole = 0;
        while (whole < 3 && ends[whole + 1] <= size)
            ++whole;
        assert(count(&r, size) == whole && r.cut == (size != ends[whole]) && !r.damaged);
    }
    for (size_t at = PODP_HEADER_SIZE; at < length; ++at) {
        unsigned whole = 0;
        while (ends[whole + 1] <= at)
            ++whole;
        file[at] ^= 0x10;
        assert(count(&r, length) == whole && r.cut);
        // Damage to a length can look like a file that was cut off.
        size_t in = at - ends[whole];
        assert(r.damaged || (in >= 1 && in <= 4));
        file[at] ^= 0x10;
    }
    // A chunk taken out, or two in the wrong order, shows too.
    memmove(file + ends[1], file + ends[2], length - ends[2]);
    assert(count(&r, length - (ends[2] - ends[1])) == 1 && r.damaged);
}

static int state(const uint32_t *words, uint32_t size) {
    uint8_t data[256];
    StateHead head;
    for (uint32_t i = 0; i < size / 4; ++i)
        put_u32(data + i * 4, words[i]);
    PodpChunk c = {PODP_STATE, size, data};
    return podp_state(&c, &head);
}

static void states(void) {
    assert(STATE_HEAD_WORDS == 11 && SUMMARY_BYTES == 80 && WORD_PLAYERS + 2 * PLAYER_WORDS == STATE_WORDS);
    uint32_t words[] = {90, 30, STATE_PLAY, 2, 0x1234, 1, 0, 0, 0, 7, 1, // The head.
                        0x700000, 2, 5, 6, PLACE_ARENA, 1, 7,            // Two runs.
                        0x700004, 0, 0};                                // One fix.
    uint32_t size = sizeof(words);
    assert(state(words, size));
    assert(!state(words, size - 4) && !state(words, 40) && !state(words, size - 1));
    words[1] = 90;
    assert(!state(words, size)); // It has to come after its base.
    words[1] = 30;
    words[12] = 6;
    assert(!state(words, size)); // A run past the end of the runs.
    words[12] = 0;
    assert(!state(words, size));
    words[12] = 2;
    words[9] = 0xffffffff;
    assert(!state(words, size));
    words[9] = 7;
    words[10] = 0x55555556; // Three times this is 2 more than a u32 holds.
    assert(!state(words, size));
}

static void room_splits_test(void) {
    SplitTracker t;
    splits_init(&t);
    SplitSample s;
    memset(&s, 0, sizeof(s));
    s.level = 124;
    s.request = s.slot = -1;
    s.title = 1;
    s.currscene = 124;
    splits_step(&t, 1, &s);

    // Press A on New Game at frame 10.
    s.start = 1;
    splits_step(&t, 10, &s);
    // Enter Diner.
    s.level = 123;
    s.title = 0;
    s.currscene = 123;
    splits_step(&t, 30, &s);
    // Enter Negotiations Room 1 at frame 60, Hangar at 150, chapter end at 240.
    s.level = 0;
    s.currscene = 0;
    splits_step(&t, 60, &s);
    strcpy(s.door, "door_to_hangar");
    splits_step(&t, 150, &s);
    // The chapter ends as the game asks for the outro, not again in it or at the status screen.
    s.request = 5;
    splits_step(&t, 240, &s);
    splits_step(&t, 250, &s);
    s.level = 5;
    s.request = -1;
    splits_step(&t, 260, &s);
    s.request = 6;
    splits_step(&t, 270, &s);
    s.level = 6;
    s.request = -1;
    s.status = 18;
    splits_step(&t, 280, &s);
    // Enter Darth Maul Boss at 300, last hit before outro cutscene at 420.
    s.status = 0;
    s.level = 44;
    strcpy(s.levelpath, "levels\\episode_i\\chapter_07\\Maul_F");
    strcpy(s.door, "door_8");
    splits_step(&t, 300, &s);
    s.cutscene = 1;
    splits_step(&t, 420, &s);
    // The outro goes on, and then Darth Vader's, as runs take the episodes in any order.
    splits_step(&t, 421, &s);
    s.cutscene = 0;
    s.level = 114;
    strcpy(s.levelpath, "levels\\episode_iii\\chapter_07\\Vader_E");
    strcpy(s.door, "door_fight");
    splits_step(&t, 430, &s);
    s.cutscene = 1;
    splits_step(&t, 440, &s);
    splits_step(&t, 441, &s);
    splits_finish(&t, 450);

    assert(t.records[t.count - 1].kind == ROOM_KIND_RUN_END && t.records[t.count - 1].level == 114 &&
           t.records[t.count - 1].start_frame == 440);
    while (t.records[t.count - 1].level == 114)
        --t.count;
    assert(t.count >= 5);
    assert(t.records[0].kind == ROOM_KIND_NEW_GAME && t.records[0].start_frame == 10);
    assert(t.records[1].kind == ROOM_KIND_SPLIT && t.records[1].start_frame == 60 &&
           t.records[1].end_frame == 150);
    assert(t.records[2].kind == ROOM_KIND_CHAPTER_END && t.records[2].start_frame == 150 &&
           t.records[2].end_frame == 240);
    assert(t.records[t.count - 1].kind == ROOM_KIND_RUN_END &&
           t.records[t.count - 1].start_frame == 420 &&
           (t.records[t.count - 1].flags & ROOM_FLAG_MAUL_END));

    uint8_t *enc = NULL;
    uint32_t sz = splits_encode(&t, &enc);
    assert(sz > 0 && enc != NULL);
    // Verify record framing decodes cleanly.
    uint32_t off = 0, decoded = 0;
    while (off + 16 <= sz) {
        uint8_t nlen = enc[off + 14];
        assert(off + 16 + nlen <= sz);
        off += 16 + nlen;
        ++decoded;
    }
    assert(off == sz && decoded == t.count);
    free(enc);
    splits_free(&t);
}

// Leaving the title screen with a save is a Continue, however often a run goes back there.
static void loads_test(void) {
    SplitTracker t;
    splits_init(&t);
    uint32_t frame = 0;
    const int32_t slots[] = {-1, 0, 2, -1, 0};
    for (unsigned i = 0; i < 5; ++i) {
        SplitSample s = {.level = 124, .request = -1, .slot = -1, .title = 1, .currscene = 124};
        splits_step(&t, ++frame, &s);
        s.start = 1;
        s.slot = slots[i];
        splits_step(&t, ++frame, &s);
        s = (SplitSample){.level = 123, .request = -1, .slot = slots[i], .currscene = 123};
        splits_step(&t, ++frame, &s);
    }
    assert(t.count == 5);
    for (unsigned i = 0; i < 5; ++i)
        assert(t.records[i].kind == (slots[i] < 0 ? ROOM_KIND_NEW_GAME : ROOM_KIND_CONTINUE));
    splits_free(&t);
}

static uint32_t ref_crc(uint32_t init, const void *data, size_t size) {
    const uint8_t *p = data;
    uint32_t c = ~init;
    while (size--) {
        c ^= *p++;
        for (int bit = 0; bit < 8; ++bit)
            c = c >> 1 ^ (c & 1 ? 0xedb88320u : 0);
    }
    return ~c;
}

// Exhaustively check slicing-by-8 CRC against bit-by-bit reference across alignments, lengths and splits.
static void crc_slicing(void) {
    assert(podp_crc(0, NULL, 0) == 0);
    assert(podp_crc(0x12345678u, NULL, 0) == 0x12345678u);
    assert(podp_crc(0, "123456789", 9) == 0xcbf43926u);

    uint8_t buf[4128];
    for (size_t i = 0; i < sizeof(buf); ++i)
        buf[i] = (uint8_t)(i * 131u + 17u);

    for (size_t off = 0; off < 16; ++off) {
        for (size_t len = 0; len <= 96; ++len) {
            uint32_t expect = ref_crc(0, buf + off, len);
            assert(podp_crc(0, buf + off, len) == expect);
            if (len > 0) {
                size_t mid = len / 2;
                uint32_t inc = podp_crc(podp_crc(0, buf + off, mid), buf + off + mid, len - mid);
                assert(inc == expect);
            }
        }
        // Larger unaligned buffer with irregular multi-chunk incremental CRC.
        size_t big = 4097;
        uint32_t expect_big = ref_crc(0, buf + off, big);
        assert(podp_crc(0, buf + off, big) == expect_big);
        uint32_t acc = 0;
        size_t pos = 0;
        const size_t steps[] = {1, 3, 7, 8, 9, 15, 16, 17, 63, 64, 65, 255, 513};
        for (size_t s = 0; pos < big; ++s) {
            size_t step = steps[s % (sizeof(steps) / sizeof(steps[0]))];
            if (pos + step > big)
                step = big - pos;
            acc = podp_crc(acc, buf + off + pos, step);
            pos += step;
        }
        assert(acc == expect_big);
    }
}

// Drive the real FIFO and shutdown path deterministically. The fake Windows wait
// runs the consumer only when the game reaches a barrier.
#define REPLAY_WRITE_TEST
#define WINAPI
#include "pad-word.h"
typedef int HANDLE, BOOL;
typedef unsigned long DWORD;
enum { FALSE, TRUE, WAIT_OBJECT_0 = 0, INFINITE = -1 };
typedef struct {
    SplitSample split;
    uint16_t chapters[SAVE_CHAPTERS];
    uint8_t free_play;
} RunProgress;
typedef struct {
    unsigned confirmed, cursor, length;
    const PadWord (*used)[2];
    const uint32_t *hashes;
    const uint32_t (*states)[STATE_WORDS];
    const double *times;
    const RunProgress *progress;
} ReplayHistory;

typedef StateHead StateCapture;
static unsigned pending, waits, builds;
static BOOL snapshot_has(unsigned frame) { return frame > 0; }
static unsigned state_base(void) { return 1; }
static double pacing_now_ms(void) { return 0; }
static StateCapture *state_capture(unsigned frame, uint32_t reason, uint32_t level, uint32_t hash) {
    if (pending == 2)
        return NULL;
    StateCapture *cap = malloc(sizeof(*cap));
    *cap = (StateHead){.frame = frame, .base = 1, .reason = reason, .level = level, .hash = hash};
    ++pending;
    return cap;
}
static BOOL state_capture_pending(void) { return pending != 0; }
static void state_capture_free(StateCapture *cap) {
    assert(pending);
    --pending;
    free(cap);
}
static BOOL state_encode(const StateCapture *cap, uint8_t **data, uint32_t *size) {
    if (cap->frame == 65)
        return FALSE;
    *size = sizeof(*cap);
    *data = memcpy(malloc(*size), cap, *size);
    return TRUE;
}
static BOOL state_build(unsigned frame, uint32_t reason, uint32_t level, uint32_t hash,
                        uint8_t **data, uint32_t *size) {
    assert(reason == STATE_LEAVING ? !pending : pending == 2);
    ++builds;
    StateHead head = {.frame = frame, .base = 1, .reason = reason, .level = level, .hash = hash};
    return state_encode(&head, data, size);
}
static BOOL write_all(const void *data, DWORD size) {
    assert(length + size <= sizeof(file));
    memcpy(file + length, data, size);
    length += size;
    return TRUE;
}
static void CloseHandle(void *f) { assert(f == file); }
static void FlushFileBuffers(void *f) { assert(f == file); }
static void SetEvent(HANDLE event) { (void)event; }
static DWORD WaitForSingleObject(HANDLE event, int timeout);
#include "replay-write.c"

static BOOL write_end_saves(void) {
    assert(!pending && blob_tail == blob_head);
    return write_chunk(PODP_END_SAVES, (const uint8_t *)"{}", 2);
}
static DWORD WaitForSingleObject(HANDLE event, int timeout) {
    if (event == encoded) {
        assert(timeout == INFINITE && pending);
        ++waits;
        if (stopping)
            writer(NULL);
        else
            assert(drain_blobs(TRUE));
    } else if (event == thread) {
        assert(timeout == 5000 && stopping && !producing);
        writer(NULL);
        assert(!pending && written_steps == 67);
    } else {
        assert(event == wake && timeout == 500);
    }
    return WAIT_OBJECT_0;
}

static void queued_states(void) {
    begin(PODP_VERSION);
    active = TRUE;
    wake = 1;
    thread = 2;
    encoded = 3;
    blob_head = blob_tail = UINT32_MAX - 1;
    splits_init(&room_splits);
    RunProgress progress = {.split = {.level = 2, .request = -1}, .chapters = {1}};
    // Player 1 jumps with the stick right and a little up, the whole way. Player 2 holds switch right.
    const PadWord tilted = pad_fine(STICK_FULL, -35) | 0x10, other = pad_fine(-5, 35) | PAD_RIGHT;
    ReplayHistory h = {61, 61, 1, (PadWord[1][2]){{tilted, other}}, (uint32_t[]){17},
                       (uint32_t[1][STATE_WORDS]){{2}}, (double[]){0}, &progress};
    replay_confirm(&h);
    assert(pending == 1 && state_from == 1 && state_at == 61 && !written_states);
    post_words(PODP_EVENT, (uint32_t[]){22}, 1);
    for (unsigned frame = 62; frame <= 63; ++frame) {
        repaired_at = h.confirmed = h.cursor = frame;
        replay_confirm(&h);
        assert(!repaired_at && state_at == frame);
    }
    assert(pending == 2 && builds == 1); // The third state was synchronous, still queued last.
    replay_leave(&h); // Duplicate frame still waits for the preceding captures.
    assert(waits == 1 && !pending && written_states == 3 && builds == 1);
    h.confirmed = h.cursor = 64;
    replay_leave(&h);
    assert(builds == 2 && !pending);
    // A failed async STATE_REPAIR encode (frame 65) flags a retry on the next confirmed frame.
    repaired_at = h.confirmed = h.cursor = 65;
    replay_confirm(&h);
    assert(pending == 1 && !repaired_at);
    replay_flush_states();
    assert(waits == 2 && !pending && written_states == 4);
    // Frame 66 is within STATE_EVERY, yet retries STATE_REPAIR automatically without waiting 1800 frames.
    progress.split.request = 2;
    h.confirmed = h.cursor = 66;
    replay_confirm(&h);
    assert(pending == 1);
    progress.split.request = -1;
    progress.chapters[0] = 0x0a0f;
    progress.free_play = 1;
    h.confirmed = h.cursor = 67;
    replay_confirm(&h);
    replay_close(); // Always joins and flushes pending states, steps, rooms, end_saves, footer.
    assert(!active && !pending && written_states == 5 && written_steps == 67);
    const unsigned tags[] = {PODP_STATE, PODP_EVENT, PODP_STATE, PODP_STATE, PODP_STATE, PODP_STATE,
                             PODP_FRAMES, PODP_SWITCHES, PODP_STICKS, PODP_SUMMARY, PODP_PROGRESS, PODP_ROOMS, PODP_END_SAVES, PODP_FOOTER};
    const unsigned frames[] = {61, 62, 63, 64, 66}; // Failed encode of 65 left CRC untouched & retried at 66.
    const unsigned reasons[] = {STATE_PLAY, STATE_REPAIR, STATE_REPAIR, STATE_LEAVING, STATE_REPAIR};
    PodpReader r;
    PodpChunk c;
    assert(podp_open(&r, file, length));
    unsigned n = 0;
    for (unsigned i = 0; i < sizeof(tags) / sizeof(*tags); ++i) {
        assert(podp_next(&r, &c) && c.tag == tags[i]);
        if (c.tag == PODP_FRAMES) {
            // The nearest cell of the old grid, which is all that 16 bits hold: right, 6 of 22 steps up.
            assert(get_u32(c.data) == 1 && get_u16(c.data + 4) == 67);
            assert(get_u16(c.data + 8) == (pad_direction(STICK_STEPS, -6) | 0x10));
        }
        if (c.tag == PODP_SWITCHES) {
            // Only the switches, and a byte more, unlike before 1.1.1.
            assert(c.size == 67 * 5 + 1 && get_u32(c.data) == 1 && c.data[4] == 8 && c.data[66 * 5 + 4] == 8);
        }
        if (c.tag == PODP_STICKS) {
            // The two bytes the game read, for each frame with a stick.
            assert(c.size == 67 * 8 && get_u32(c.data) == 1 && get_u32(c.data + 66 * 8) == 67);
            assert(c.data[4] == 255 && c.data[5] == 128 - 35 && c.data[6] == pad_byte(-5) && c.data[7] == 128 + 35);
        }
        if (c.tag == PODP_PROGRESS) {
            // All of it at first, with nothing in most places, and then what changed.
            const uint8_t *last = c.data + c.size - 3 * PROGRESS_BYTES;
            assert(c.size == (SAVE_CHAPTERS + 4) * PROGRESS_BYTES);
            assert(get_u32(c.data) == 1 && c.data[4] == PROGRESS_CHAPTER && !c.data[5] && get_u16(c.data + 6) == 1);
            assert(get_u32(last) == 67 && last[4] == PROGRESS_CHAPTER && !last[5] && get_u16(last + 6) == 0x0a0f);
            assert(get_u32(last + 8) == 67 && last[12] == PROGRESS_FREE_PLAY && get_u16(last + 14) == 1);
            assert(get_u32(last + 16) == 67 && last[20] == PROGRESS_SHOWN && get_u16(last + 22) == 2);
        }
        if (c.tag == PODP_STATE) {
            StateHead head;
            assert(podp_state(&c, &head) && head.frame == frames[n] && head.reason == reasons[n]);
            ++n;
        }
    }
    assert(!podp_next(&r, &c) && !r.cut && !r.damaged);
}

// The disk is held up while every step waits for the partner. As long as the steps fit, nothing is lost.
static void notes_of_waits(void) {
    active = TRUE;
    stopping = 0;
    for (uint32_t frame = 1; frame <= RING; ++frame)
        for (uint32_t kind = EVENT_WAIT; kind <= EVENT_WAITED; kind += EVENT_WAITED - EVENT_WAIT)
            post_words(PODP_EVENT, (uint32_t[]){kind, frame, 0}, EVENT_WORDS);
    assert(!lost && blob_head - blob_tail == 2 * RING);
    drain_blobs(FALSE);
    active = FALSE;
}

// Every input goes through the recorder and then the player's own reader, and has to come out as it was.
typedef unsigned short WCHAR;
typedef long LONG;
enum { DESYNC_WORDS = 6, MAX_DESYNCS = 64 };
// As in replay.h, which needs Windows.
enum { REPLAY_MARKER_LEVEL = 1, REPLAY_MARKER_LOAD, REPLAY_MARKER_PAUSE, REPLAY_MARKER_DESYNC };
enum { REPLAY_DESYNC = 1, REPLAY_REPAIRED, REPLAY_GAVE_UP };
typedef struct {
    uint32_t frame;
    uint8_t kind;
    int32_t value;
} ReplayMarker;
typedef struct {
    uint32_t start_frame, end_frame;
    int32_t level;
    uint8_t kind, flags;
    char name[64];
} ReplayRoom;
#ifndef max
#define max(a, b) ((a) > (b) ? (a) : (b))
#endif
#define say(...) fprintf(stderr, __VA_ARGS__)
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wunused-function"
#pragma GCC diagnostic ignored "-Wunused-variable"
// The recorder has its own of these names, and in the game each is in a file of its own.
#define room_splits played_rooms
#define repaired_at played_repaired_at
#include "replay-file.h"
#undef room_splits
#undef repaired_at
#pragma GCC diagnostic pop

static PadWord given[MAX_BATCH + BATCH][2];
static uint32_t inputs;

static void read_back(void) {
    // As the recorder writes them: some at a time, or up to a full batch after it had to wait.
    const uint32_t batches[] = {inputs < BATCH ? inputs : BATCH, inputs < BATCH ? 0 : inputs - BATCH};
    begin(PODP_VERSION);
    written_steps = written_hashes = rooms_written = 0;
    splits_init(&room_splits);
    for (uint32_t i = 0; i < inputs; ++i)
        steps[i] = (Step){.frame = i + 1, .hash = i, .pad = {given[i][0], given[i][1]}, .has_hash = i % HASH_EVERY == 0,
                          .progress.split = {.level = 2, .request = -1}};
    for (uint32_t b = 0, from = 0; b < 2; from += batches[b++])
        assert(!batches[b] || write_steps(from, batches[b]));
    uint8_t footer[4];
    put_u32(footer, inputs);
    assert(write_chunk(PODP_FOOTER, footer, sizeof(footer)));
    splits_free(&room_splits);

    static Recording recording;
    recording = (Recording){.pads = recording.pads, .pads_room = recording.pads_room,
                            .checks = recording.checks, .checks_room = recording.checks_room};
    rec = &recording;
    PodpReader r;
    assert(podp_open(&r, file, length) && load_chunks(&r) == WHOLE && rec->frame_count == inputs);
    for (uint32_t i = 0; i < inputs; ++i)
        for (unsigned p = 0; p < 2; ++p)
            if (rec->pads[i][p] != given[i][p]) {
                fprintf(stderr, "Player %u's %08x came back as %08x, beside %08x\n", p + 1, given[i][p],
                        rec->pads[i][p], given[i][1 - p]);
                abort();
            }
    inputs = 0;
}

static void input(PadWord one, PadWord two) {
    assert(pad_valid(one) && pad_valid(two));
    given[inputs][0] = one;
    given[inputs][1] = two;
    if (++inputs == MAX_BATCH + BATCH)
        read_back();
}

static PadWord buttons_of(unsigned i) { return (i & 31) << 4 | (PadWord)(i >> 5 & 3) << 16; }

static void every_input(void) {
    // All that a player's direction can be: keys, a cell of the old grid, or a stick's two bytes.
    static PadWord all[16 + STICK_SPAN * STICK_SPAN + 65536];
    unsigned count = 0;
    for (PadWord keys = 0; keys < 16; ++keys)
        all[count++] = keys;
    for (int cell = 16; cell < 16 + STICK_SPAN * STICK_SPAN; ++cell)
        all[count++] = (PadWord)(cell >> 4 << 9 | (cell & 15));
    for (unsigned bytes = 0; bytes < 65536; ++bytes)
        if (pad_valid(pad_bytes(bytes >> 8, bytes & 255)))
            all[count++] = pad_bytes(bytes >> 8, bytes & 255);
    // Each of them for either player, beside another one of the other's, with changing buttons.
    for (unsigned i = 0; i < count; ++i)
        input(all[i] | buttons_of(i), all[(i * 7919ull + 31) % count] | buttons_of(i / 128 + i * 5));
    // A few of each kind, with every mix of what both players hold. Even and odd bytes are kept apart.
    const PadWord some[] = {0, 1, 10, pad_direction(3, -7), pad_bytes(255, 118), pad_bytes(123, 163), pad_bytes(0, 1)};
    enum { SOME = sizeof(some) / sizeof(*some) };
    for (unsigned i = 0; i < SOME * SOME; ++i)
        for (unsigned held = 0; held < 128 * 128; ++held)
            input(some[i % SOME] | buttons_of(held & 127), some[i / SOME] | buttons_of(held >> 7));
    if (inputs)
        read_back();
}

int main(void) {
    crc_slicing();
    bytes();
    versions();
    damage();
    states();
    room_splits_test();
    loads_test();
    queued_states();
    notes_of_waits();
    every_input();
    puts("replay tests: ok");
}
