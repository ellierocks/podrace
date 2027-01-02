// SPDX-License-Identifier: GPL-2.0-or-later
// Packs the memory that replay-cache.c keeps. Blocks are in LZ4's format, which unpacks at the speed of a
// copy, and most are only the difference from an earlier copy of the same page.
#pragma once
#include <emmintrin.h>
#include <stdint.h>
#include <string.h>

typedef struct {
    uint64_t low, high;
} PackHash;

static inline uint64_t pack_mix(uint64_t v) {
    v = (v ^ v >> 33) * 0xff51afd7ed558ccdull;
    v = (v ^ v >> 33) * 0xc4ceb9fe1a85ec53ull;
    return v ^ v >> 33;
}

// Tells contents apart. Not made to withstand anyone who wants two to match.
static inline PackHash pack_hash(const void *data, uint32_t size) {
    const uint8_t *p = data;
    const __m128i step = _mm_set_epi32(0x27d4eb2f, 0x165667b1, (int)0x9e3779b1, (int)0x85ebca77);
    __m128i key = _mm_set_epi32((int)0xb8fe6c39, 0x23a44bbe, 0x7c01812c, (int)0xf721ad1c);
    __m128i a = _mm_setr_epi32((int)size, 1, 2, 3), b = _mm_setr_epi32(4, 5, 6, (int)size);
    uint8_t rest[32];
    for (uint32_t at = 0; at < size; at += 32) {
        const uint8_t *from = p + at;
        if (size - at < 32) {
            memset(rest, 0, sizeof(rest));
            memcpy(rest, from, size - at);
            from = rest;
        }
        __m128i x = _mm_loadu_si128((const __m128i *)from), y = _mm_loadu_si128((const __m128i *)(from + 16));
        __m128i kx = _mm_xor_si128(x, key), ky = _mm_xor_si128(y, _mm_shuffle_epi32(key, 0x4e));
        a = _mm_add_epi64(a, _mm_add_epi64(_mm_mul_epu32(kx, _mm_srli_epi64(kx, 32)), _mm_shuffle_epi32(y, 0x4e)));
        b = _mm_add_epi64(b, _mm_add_epi64(_mm_mul_epu32(ky, _mm_srli_epi64(ky, 32)), _mm_shuffle_epi32(x, 0x4e)));
        a = _mm_xor_si128(a, _mm_srli_epi64(a, 29));
        b = _mm_xor_si128(b, _mm_srli_epi64(b, 31));
        key = _mm_add_epi32(key, step);
    }
    uint64_t v[4];
    _mm_storeu_si128((__m128i *)v, a);
    _mm_storeu_si128((__m128i *)(v + 2), b);
    return (PackHash){pack_mix(v[0] + pack_mix(v[1] ^ pack_mix(v[2] + pack_mix(v[3])))),
                      pack_mix(v[3] ^ pack_mix(v[2] + pack_mix(v[1] ^ pack_mix(v[0] + 0x9e3779b97f4a7c15ull))))};
}

static inline uint32_t pack_bound(uint32_t size) { return size + size / 255 + 16; }

static inline uint8_t *pack_length(uint8_t *out, uint32_t length) {
    for (; length >= 255; length -= 255)
        *out++ = 255;
    *out++ = (uint8_t)length;
    return out;
}

static inline uint8_t *pack_run(uint8_t *out, const uint8_t *from, uint32_t literals, uint32_t match) {
    *out++ = (uint8_t)((literals < 15 ? literals : 15) << 4 | (match < 15 ? match : 15));
    if (literals >= 15)
        out = pack_length(out, literals - 15);
    memcpy(out, from, literals);
    return out + literals;
}

// `out` has pack_bound(size) bytes. Returns how many it used.
static inline uint32_t pack(const uint8_t *in, uint32_t size, uint8_t *out) {
    enum { BITS = 12, LAST = 12, END = 5 };
    uint32_t seen[1 << BITS];
    memset(seen, 0, sizeof(seen)); // One past each place.
    uint8_t *start = out;
    uint32_t at = 0, kept = 0, misses = 0;
    while (size > LAST && at < size - LAST) {
        uint32_t word, other;
        memcpy(&word, in + at, 4);
        uint32_t *slot = &seen[word * 2654435761u >> (32 - BITS)], from = *slot;
        *slot = at + 1;
        if (from--)
            memcpy(&other, in + from, 4);
        if (from == UINT32_MAX || at - from > 65535 || other != word) {
            at += 1 + (misses++ >> 6);
            continue;
        }
        misses = 0;
        uint32_t length = 4;
        while (at + length < size - END && in[at + length] == in[from + length])
            ++length;
        while (at > kept && from && in[at - 1] == in[from - 1])
            --at, --from, ++length;
        out = pack_run(out, in + kept, at - kept, length - 4);
        *out++ = (uint8_t)(at - from);
        *out++ = (uint8_t)((at - from) >> 8);
        if (length - 4 >= 15)
            out = pack_length(out, length - 4 - 15);
        kept = at += length;
    }
    return (uint32_t)(pack_run(out, in + kept, size - kept, 0) - start);
}

static inline void copy_16(uint8_t *to, const uint8_t *from) {
    _mm_storeu_si128((__m128i *)to, _mm_loadu_si128((const __m128i *)from));
}

// Exactly `size` bytes, which are all there before they are needed: `from` is another block, or at least 16
// bytes back in this one.
static inline void copy_run(uint8_t *to, const uint8_t *from, uint32_t size) {
    if (size >= 16) {
        for (uint32_t at = 0; at + 16 < size; at += 16)
            copy_16(to + at, from + at);
        copy_16(to + size - 16, from + size - 16);
    } else {
        for (uint32_t i = 0; i < size; ++i)
            to[i] = from[i];
    }
}

// 0 if it isn't exactly `size` bytes of packed data. Never reads or writes outside either block.
static inline int unpack(const uint8_t *in, uint32_t packed, uint8_t *out, uint32_t size) {
    const uint8_t *const end = in + packed;
    uint8_t *to = out, *const stop = out + size;
    while (in < end) {
        // Nine in ten are a few bytes, then a few from further back. With room to spare, both can be copied
        // without looking at how many.
        while (end - in >= 1 + 16 + 2 && stop - to >= 15 + 20) {
            uint32_t token = *in, literals = token >> 4, match = token & 15;
            const uint8_t *next = in + 1 + literals;
            uint32_t back = next[0] | next[1] << 8;
            if (literals == 15 || match == 15 || back < 16 || back > (uint32_t)(to - out) + literals)
                break;
            copy_16(to, in + 1);
            to += literals;
            copy_16(to, to - back);
            memcpy(to + 16, to + 16 - back, 4);
            to += match + 4;
            in = next + 2;
        }
        uint32_t token = *in++, literals = token >> 4, match = token & 15, more;
        if (literals == 15)
            do {
                if (in == end)
                    return 0;
                literals += more = *in++;
            } while (more == 255);
        if (literals > (uint32_t)(end - in) || literals > (uint32_t)(stop - to))
            return 0;
        copy_run(to, in, literals);
        to += literals;
        in += literals;
        if (in == end)
            return to == stop;
        if (end - in < 2)
            return 0;
        uint32_t back = in[0] | in[1] << 8;
        in += 2;
        if (match == 15)
            do {
                if (in == end)
                    return 0;
                match += more = *in++;
            } while (more == 255);
        match += 4;
        if (!back || back > (uint32_t)(to - out) || match > (uint32_t)(stop - to))
            return 0;
        // What repeats after a few bytes also does after several times as many.
        for (uint32_t once = back; back < 16 && match; back += once)
            for (uint32_t i = 0; i < once && match; ++i, --match, ++to)
                *to = *(to - once);
        copy_run(to, to - back, match);
        to += match;
    }
    return 0;
}

static inline void pack_difference(uint8_t *out, const uint8_t *a, const uint8_t *b, uint32_t size) {
    uint32_t i = 0;
    for (; i + 16 <= size; i += 16)
        _mm_storeu_si128((__m128i *)(out + i), _mm_xor_si128(_mm_loadu_si128((const __m128i *)(a + i)),
                                                             _mm_loadu_si128((const __m128i *)(b + i))));
    for (; i < size; ++i)
        out[i] = a[i] ^ b[i];
}
