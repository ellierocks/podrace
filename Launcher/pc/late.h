// SPDX-License-Identifier: GPL-2.0-or-later
// Finds out why a picture is late. The game's thread says by when it will have got further. When it hasn't, another
// thread looks at where it is, every millisecond or so until it has. The log then has those places for each of the
// latest pictures. That is how to tell a slow disk, a driver, wineserver and a busy processor apart.
#pragma once
#include <stdint.h>
#include <string.h>

enum { LATE_CALLS = 8, LATE_PLACES = 3, LATE_KEPT = 8 };

typedef struct {
    uint32_t calls[LATE_CALLS]; // where the thread is, where that returns to, and so on. 0 ends it
    uint32_t times;
} LatePlace;

typedef struct {
    uint32_t looks;
    uint32_t moved;            // looks that found it further along than the one before
    float ask_ms, stop_ms;     // the longest it took to ask for it to stop, and then to stop
    LatePlace at[LATE_PLACES]; // most often first
} LateLooks;

// Counts a look at a thread that's in `calls`. With too many places it drops the last one.
static inline void late_count(LatePlace places[LATE_KEPT], const uint32_t calls[LATE_CALLS]) {
    unsigned i = 0;
    while (i < LATE_KEPT - 1 && places[i].times && memcmp(places[i].calls, calls, sizeof(places[i].calls)))
        ++i;
    if (!places[i].times || memcmp(places[i].calls, calls, sizeof(places[i].calls))) {
        memcpy(places[i].calls, calls, sizeof(places[i].calls));
        places[i].times = 0;
    }
    LatePlace found = places[i];
    ++found.times;
    for (; i && places[i - 1].times < found.times; --i)
        places[i] = places[i - 1];
    places[i] = found;
}

#ifdef _WIN32
#include <windows.h>

// For the game's thread. They do nothing unless podrace-pc.exe is watching.
void late_play(BOOL playing); // only then is every picture expected
void late_expect(double ms);  // it calls this again before then. 0 when it can't say
void late_take(LateLooks *out); // what was seen since the last call
size_t late_format(char *text, size_t cap, const LateLooks *looks); // starts with a space, or is empty
#endif
