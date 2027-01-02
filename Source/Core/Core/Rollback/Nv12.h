// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstring>

#include "Common/CPUDetect.h"
#include "Common/CommonTypes.h"
#include "Common/Intrinsics.h"

// A picture of four bytes a pixel as NV12 for BT.709 video, in the range that video has: a row of
// light for every row, then one of colour for every two, U before V. A video encoder takes that as
// it is, and it is three eighths of the bytes. The same as Launcher/pc/nv12.h.
namespace Rollback::Nv12
{
// From `x` on, a pixel at a time. `red` and `blue`: where those are in a pixel.
inline void Light(const u8* row, int x, int width, int red, int blue, u8* out)
{
  for (; x < width; ++x)
  {
    out[x] = static_cast<u8>((11966 * row[x * 4 + red] + 40254 * row[x * 4 + 1] +
                              4064 * row[x * 4 + blue] + (16 << 16) + 32768) >>
                             16);
  }
}

inline void Colour(const u8* a, const u8* b, int x, int width, int red, int blue, u8* out)
{
  for (; x < width; x += 2)
  {
    const u8* const p = a + x * 4;
    const u8* const q = b + x * 4;
    const int r = p[red] + p[4 + red] + q[red] + q[4 + red];
    const int g = p[1] + p[5] + q[1] + q[5];
    const int bl = p[blue] + p[4 + blue] + q[blue] + q[4 + blue];
    out[x] = static_cast<u8>((-6596 * r - 22188 * g + 28784 * bl + (128 << 18) + (1 << 17)) >> 18);
    out[x + 1] =
        static_cast<u8>((28784 * r - 26145 * g - 2639 * bl + (128 << 18) + (1 << 17)) >> 18);
  }
}

#ifdef _M_X86_64
// Sixteen pixels at a time, with the factors in seven bits, as players' own conversions have them.
// Returns how many pixels of the row it did.
FUNCTION_TARGET_SSSE3 inline int LightFast(const u8* row, int width, int red, u8* out)
{
  const char r = 23, g = 79, b = 8;
  const __m128i k = red ? _mm_setr_epi8(b, g, r, 0, b, g, r, 0, b, g, r, 0, b, g, r, 0) :
                          _mm_setr_epi8(r, g, b, 0, r, g, b, 0, r, g, b, 0, r, g, b, 0);
  const __m128i half = _mm_set1_epi16(64);
  const __m128i black = _mm_set1_epi8(16);
  int x = 0;
  for (; x + 16 <= width; x += 16)
  {
    const __m128i* const p = reinterpret_cast<const __m128i*>(row + x * 4);
    __m128i lo = _mm_hadd_epi16(_mm_maddubs_epi16(_mm_loadu_si128(p), k),
                                _mm_maddubs_epi16(_mm_loadu_si128(p + 1), k));
    __m128i hi = _mm_hadd_epi16(_mm_maddubs_epi16(_mm_loadu_si128(p + 2), k),
                                _mm_maddubs_epi16(_mm_loadu_si128(p + 3), k));
    lo = _mm_srli_epi16(_mm_add_epi16(lo, half), 7);
    hi = _mm_srli_epi16(_mm_add_epi16(hi, half), 7);
    _mm_storeu_si128(reinterpret_cast<__m128i*>(out + x),
                     _mm_add_epi8(_mm_packus_epi16(lo, hi), black));
  }
  return x;
}

FUNCTION_TARGET_SSSE3 inline int ColourFast(const u8* a, const u8* b, int width, int red, u8* out)
{
  const char ur = -13, ug = -43, ub = 56, vr = 56, vg = -51, vb = -5;
  const __m128i ku =
      red ? _mm_setr_epi8(ub, ug, ur, 0, ub, ug, ur, 0, ub, ug, ur, 0, ub, ug, ur, 0) :
            _mm_setr_epi8(ur, ug, ub, 0, ur, ug, ub, 0, ur, ug, ub, 0, ur, ug, ub, 0);
  const __m128i kv =
      red ? _mm_setr_epi8(vb, vg, vr, 0, vb, vg, vr, 0, vb, vg, vr, 0, vb, vg, vr, 0) :
            _mm_setr_epi8(vr, vg, vb, 0, vr, vg, vb, 0, vr, vg, vb, 0, vr, vg, vb, 0);
  const __m128i half = _mm_set1_epi16(64);
  const __m128i middle = _mm_set1_epi8(static_cast<char>(128));
  int x = 0;
  for (; x + 16 <= width; x += 16)
  {
    const __m128i* const p = reinterpret_cast<const __m128i*>(a + x * 4);
    const __m128i* const q = reinterpret_cast<const __m128i*>(b + x * 4);
    // Each pixel with the one under it, then each of those with the one beside it.
    const auto under = [&](int i) {
      return _mm_castsi128_ps(_mm_avg_epu8(_mm_loadu_si128(p + i), _mm_loadu_si128(q + i)));
    };
    const auto beside = [](__m128 left, __m128 right) {
      return _mm_avg_epu8(_mm_castps_si128(_mm_shuffle_ps(left, right, 0x88)),
                          _mm_castps_si128(_mm_shuffle_ps(left, right, 0xdd)));
    };
    const __m128i lo = beside(under(0), under(1));
    const __m128i hi = beside(under(2), under(3));
    __m128i u = _mm_hadd_epi16(_mm_maddubs_epi16(lo, ku), _mm_maddubs_epi16(hi, ku));
    __m128i v = _mm_hadd_epi16(_mm_maddubs_epi16(lo, kv), _mm_maddubs_epi16(hi, kv));
    u = _mm_srai_epi16(_mm_add_epi16(u, half), 7);
    v = _mm_srai_epi16(_mm_add_epi16(v, half), 7);
    _mm_storeu_si128(
        reinterpret_cast<__m128i*>(out + x),
        _mm_add_epi8(_mm_unpacklo_epi8(_mm_packs_epi16(u, u), _mm_packs_epi16(v, v)), middle));
  }
  return x;
}
#endif

// `to` has room for width * height * 3 / 2 bytes. The width and the height are even.
inline void From(const u8* from, int stride, int width, int height, int red, int blue, u8* to)
{
  u8* light = to;
  u8* colour = to + static_cast<std::size_t>(width) * height;
  for (int y = 0; y < height; ++y, light += width)
  {
    const u8* const row = from + static_cast<std::ptrdiff_t>(y) * stride;
    int x = 0;
#ifdef _M_X86_64
    if (cpu_info.bSSSE3)
      x = LightFast(row, width, red, light);
#endif
    Light(row, x, width, red, blue, light);
  }
  for (int y = 0; y < height; y += 2, colour += width)
  {
    const u8* const a = from + static_cast<std::ptrdiff_t>(y) * stride;
    const u8* const b = a + stride;
    int x = 0;
#ifdef _M_X86_64
    if (cpu_info.bSSSE3)
      x = ColourFast(a, b, width, red, colour);
#endif
    Colour(a, b, x, width, red, blue, colour);
  }
}

// What the GPU has made NV12 already. It is copied past the processor's cache, which a picture
// doesn't fit in: that takes half as long, as what was at `to` isn't read first.
inline void Copy(const u8* from, int stride, int width, int height, u8* to)
{
  for (int y = 0; y < height / 2 * 3; ++y, from += stride, to += width)
  {
    std::size_t x = 0;
    const std::size_t size = width;
#ifdef _M_X86_64
    x = std::min<std::size_t>(size, (16 - reinterpret_cast<std::uintptr_t>(to) % 16) % 16);
    std::memcpy(to, from, x);
    for (; x + 16 <= size; x += 16)
    {
      _mm_stream_si128(reinterpret_cast<__m128i*>(to + x),
                       _mm_loadu_si128(reinterpret_cast<const __m128i*>(from + x)));
    }
#endif
    std::memcpy(to + x, from + x, size - x);
  }
#ifdef _M_X86_64
  // All of it is there before anyone hears of it.
  _mm_sfence();
#endif
}
}  // namespace Rollback::Nv12
