// SPDX-License-Identifier: GPL-2.0-or-later
// cc -O2 -Wall -Wextra -Werror find-text-test.c -o /tmp/t && /tmp/t
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include "find-text.h"

// 0x4cde30, instruction for instruction.
static const char *game_find(const char *text, const char *name) {
    if (!*text)
        return NULL;
    do {
        const char *want = name, *at = text;
        for (; *want; ++want, ++at) {
            uint8_t here = (uint8_t)*at, there = (uint8_t)*want;
            if (!here)
                break;
            if ((here >= 0x61 && here <= 0x7a) || here >= 0xe0)
                here += 0xe0;
            if ((there >= 0x61 && there <= 0x7a) || there >= 0xe0)
                there += 0xe0;
            if (here != there)
                break;
        }
        if (!*want)
            return text;
    } while (*++text);
    return NULL;
}

static uint32_t next(void) {
    static uint32_t s = 1;
    s ^= s << 13;
    s ^= s >> 17;
    return s ^= s << 5;
}

int main(void) {
    // A text that ends right before a page that can't be read.
    enum { PAGE = 4096 };
    char *pages = mmap(NULL, 2 * PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    assert(pages != MAP_FAILED && !mprotect(pages + PAGE, PAGE, PROT_NONE));
    static const char letters[] = "aAbB \xe0\xc0\xff\xdf@[`{z";
    for (unsigned round = 0; round < 2000000; ++round) {
        unsigned kind = round % 4, span = kind == 3 ? 255 : 2 + next() % (sizeof(letters) - 2);
        unsigned size = next() % (kind ? 40 : 200), wanted = next() % (kind == 2 ? 12 : 4);
        char *text = pages + PAGE - 1 - size, name[16];
        for (unsigned i = 0; i < size; ++i)
            text[i] = kind == 3 ? (char)(1 + next() % span) : letters[next() % span];
        text[size] = 0;
        for (unsigned i = 0; i < wanted; ++i)
            name[i] = kind == 3 ? (char)(1 + next() % span) : letters[next() % span];
        name[wanted] = 0;
        // Most names of some length are nowhere, so take many from the text itself.
        if (size > wanted && next() % 2)
            memcpy(name, text + next() % (size - wanted), wanted);
        assert(find_text(text, name) == game_find(text, name));
    }
    puts("find-text: ok");
}
