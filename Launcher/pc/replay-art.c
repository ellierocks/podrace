// SPDX-License-Identifier: GPL-2.0-or-later
#include "replay-art.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

enum { SHEET = 1024, LEVELS = 4, SPACE = 1 << LEVELS, FONT = 1024, FACE = 128, STUD = 32, SIGN = 64 };

// Who a chapter is known by, as its place among the textures of things.nup.
static const struct {
    short first, last, texture;
} chapters[] = {
    {0, 6, 112},     // Qui-Gon Jinn
    {7, 13, 108},    // Jar Jar Binks
    {14, 22, 107},   // Queen Amidala
    {23, 32, 122},   // Anakin as a boy
    {33, 43, 110},   // Captain Panaka
    {44, 50, 148},   // Darth Maul
    {52, 61, 124},   // Obi-Wan Kenobi
    {62, 71, 120},   // C-3PO
    {72, 75, 129},   // Mace Windu
    {76, 78, 134},   // Yoda
    {79, 83, 157},   // Count Dooku
    {86, 87, 113},   // R2-D2
    {88, 97, 150},   // Chancellor Palpatine
    {98, 99, 146},   // General Grievous
    {100, 104, 127}, // Chewbacca
    {105, 110, 130}, // Obi-Wan Kenobi, older
    {111, 115, 126}, // Darth Vader
    {119, 122, 174}, // Princess Leia
};
enum { STUD_TEXTURE = 94 };

static uint32_t *sheet; // Outside the heaps, which the kept moments of a replay expect as they were.
static IDirect3DTexture9 *texture;
static ArtPiece pieces[ART_PIECES], letters[128], faces[ARRAYSIZE(chapters)];
static int next_x, next_y, row;

typedef struct {
    BYTE *data;
    DWORD size;
} File;

static File read_file(const char *path) {
    File file = {0};
    HANDLE from = CreateFileA(path, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    if (from == INVALID_HANDLE_VALUE)
        return file;
    DWORD size = GetFileSize(from, NULL), got = 0;
    if (size && size < 64 << 20)
        file.data = VirtualAlloc(NULL, size, MEM_COMMIT | MEM_RESERVE | MEM_TOP_DOWN, PAGE_READWRITE);
    if (file.data && ReadFile(from, file.data, size, &got, NULL))
        file.size = got;
    CloseHandle(from);
    return file;
}

static void let_go(File *file) {
    if (file->data)
        VirtualFree(file->data, 0, MEM_RELEASE);
}

static uint32_t word(const BYTE *at) {
    uint32_t value;
    memcpy(&value, at, 4);
    return value;
}

// Room for a piece, away from the others so that the smaller copies don't mix them.
static uint32_t *place(ArtPiece *piece, int width, int height) {
    if (next_x + width + SPACE > SHEET) {
        next_x = 0;
        next_y += (row + SPACE + SPACE - 1) / SPACE * SPACE;
        row = 0;
    }
    if (next_y + height + SPACE > SHEET)
        return NULL;
    int x = next_x + SPACE / 2, y = next_y + SPACE / 2;
    next_x += (width + SPACE + SPACE - 1) / SPACE * SPACE;
    row = max(row, height);
    *piece = (ArtPiece){(float)x / SHEET, (float)y / SHEET, (float)(x + width) / SHEET, (float)(y + height) / SHEET,
                        (float)width, (float)height};
    return sheet + y * SHEET + x;
}

static uint32_t colour(float red, float green, float blue, float alpha) {
    return (uint32_t)(alpha * 255 + 0.5f) << 24 | (uint32_t)(red * alpha * 255 + 0.5f) << 16 |
           (uint32_t)(green * alpha * 255 + 0.5f) << 8 | (uint32_t)(blue * alpha * 255 + 0.5f);
}

static BOOL is_dds(const File *file, size_t at, uint32_t width, uint32_t height) {
    return at + 128 <= file->size && !memcmp(file->data + at, "DDS \x7c\0\0", 8) && word(file->data + at + 12) == height &&
           word(file->data + at + 16) == width;
}

// The largest copy in the DXT3 texture at `at`, a square of this size.
static BOOL dxt3(const File *file, size_t at, int size, float brighter, ArtPiece *piece) {
    uint32_t *out;
    if (!is_dds(file, at, size, size) || memcmp(file->data + at + 84, "DXT3", 4) ||
        at + 128 + size * size > file->size || !(out = place(piece, size, size)))
        return FALSE;
    const BYTE *block = file->data + at + 128;
    for (int top = 0; top < size; top += 4)
        for (int left = 0; left < size; left += 4, block += 16) {
            float mix[4][3];
            for (int c = 0; c < 2; ++c) {
                unsigned packed = block[8 + 2 * c] | block[9 + 2 * c] << 8;
                mix[c][0] = (packed >> 11) / 31.0f;
                mix[c][1] = (packed >> 5 & 63) / 63.0f;
                mix[c][2] = (packed & 31) / 31.0f;
            }
            for (int c = 0; c < 3; ++c) {
                mix[2][c] = (mix[0][c] * 2 + mix[1][c]) / 3;
                mix[3][c] = (mix[0][c] + mix[1][c] * 2) / 3;
            }
            uint32_t picks = word(block + 12);
            for (int i = 0; i < 16; ++i) {
                const float *c = mix[picks >> 2 * i & 3];
                float alpha = (block[i / 2] >> (i & 1) * 4 & 15) / 15.0f;
                out[(top + i / 4) * SHEET + left + i % 4] = colour(
                    fminf(c[0] * brighter, 1), fminf(c[1] * brighter, 1), fminf(c[2] * brighter, 1), alpha);
            }
        }
    return TRUE;
}

static void load_letters(void) {
    File font = read_file("lego_data\\Stuff\\JAP_LEGO_FONT_01.QFN");
    File picture = read_file("lego_data\\Stuff\\jap_lego_font_01.dds");
    // Where its letters are in the picture, and which of them each character is.
    DWORD places = font.size >= 96 ? word(font.data + 0x34) : 0, map = font.size >= 96 ? word(font.data + 0x38) : 0;
    if (places && map && is_dds(&picture, 0, FONT, FONT) && word(picture.data + 88) == 16 &&
        picture.size >= 128 + FONT * FONT * 2) {
        const BYTE *texels = picture.data + 128;
        for (DWORD at = map; at < font.size && font.size - at >= 4; at += 4) {
            unsigned character = font.data[at] | font.data[at + 1] << 8, glyph = font.data[at + 2] | font.data[at + 3] << 8;
            float from[3];
            if (character <= ' ' || character >= ARRAYSIZE(letters) || letters[character].width ||
                places + (glyph + 1) * 12 > font.size)
                continue;
            memcpy(from, font.data + places + glyph * 12, sizeof(from));
            int x = (int)from[0], y = (int)from[1], width = (int)from[2];
            uint32_t *out;
            if (!(from[0] >= 0 && from[1] >= 0 && from[2] >= 1 && from[2] <= 64) || x + width > FONT ||
                y + ART_LINE > FONT || !(out = place(&letters[character], width, ART_LINE)))
                continue;
            for (int v = 0; v < ART_LINE; ++v)
                for (int u = 0; u < width; ++u) {
                    const BYTE *texel = texels + ((y + v) * FONT + x + u) * 2; // A4R4G4B4.
                    out[v * SHEET + u] = colour((texel[1] & 15) / 15.0f, (texel[0] >> 4) / 15.0f, (texel[0] & 15) / 15.0f,
                                                (texel[1] >> 4) / 15.0f);
                }
        }
    }
    let_go(&font);
    let_go(&picture);
}

static void load_faces(void) {
    File things = read_file("lego_data\\Stuff\\things.nup");
    int index = 0;
    for (DWORD at = 0; at + 128 <= things.size; ++at) {
        if (things.data[at] != 'D' || memcmp(things.data + at, "DDS \x7c\0\0", 8))
            continue;
        for (unsigned i = 0; i < ARRAYSIZE(chapters); ++i)
            if (chapters[i].texture == index)
                dxt3(&things, at, FACE, 1, &faces[i]);
        if (index == STUD_TEXTURE)
            dxt3(&things, at, STUD, 1.6f, &pieces[ART_STUD]); // The game lights it too.
        ++index;
    }
    let_go(&things);
}

static float box(float x, float y, float left, float right, float half) {
    return fmaxf(fmaxf(left - x, x - right), fabsf(y) - half);
}

// How far a place is outside a sign, which points to the right.
static float outside(int sign, float x, float y) {
    if (sign == ART_PAUSE)
        return fminf(box(x, y, -18, -5, 21), box(x, y, 5, 18, 21));
    float left = sign == ART_PLAY ? -17 : -21, right = sign == ART_PLAY ? 21 : 9, half = sign == ART_PLAY ? 22 : 17;
    float length = sqrtf((right - left) * (right - left) + half * half);
    float triangle = fmaxf(left - x, ((x - right) * half + fabsf(y) * (right - left)) / length);
    return sign == ART_PLAY ? triangle : fminf(triangle, box(x, y, 12, 19, 17));
}

// White with the letters' black edge.
static void draw_signs(void) {
    for (int sign = ART_PLAY; sign <= ART_SKIP; ++sign) {
        uint32_t *out = place(&pieces[sign], SIGN, SIGN);
        for (int i = 0; out && i < SIGN * SIGN; ++i) {
            float off = outside(sign, i % SIGN - SIGN / 2 + 0.5f, i / SIGN - SIGN / 2 + 0.5f);
            float face = fminf(fmaxf(0.5f - off, 0), 1), all = fminf(fmaxf(4.5f - off, 0), 1);
            float shade = all > 0 ? face / all : 0;
            out[i / SIGN * SHEET + i % SIGN] = colour(shade, shade, shade, all);
        }
    }
    uint32_t *out = place(&pieces[ART_WHITE], SPACE, SPACE);
    for (int i = 0; out && i < SPACE * SPACE; ++i)
        out[i / SPACE * SHEET + i % SPACE] = ~0u;
    // Only its middle, so that its edges stay sharp.
    ArtPiece *white = &pieces[ART_WHITE];
    white->u0 = white->u1 = (white->u0 + white->u1) / 2;
    white->v0 = white->v1 = (white->v0 + white->v1) / 2;
}

void replay_art_load(void) {
    if (sheet)
        return;
    sheet = VirtualAlloc(NULL, SHEET * SHEET * 4, MEM_COMMIT | MEM_RESERVE | MEM_TOP_DOWN, PAGE_READWRITE);
    if (!sheet)
        return;
    draw_signs();
    load_letters();
    load_faces();
    if (!letters['0'].width || !pieces[ART_STUD].width)
        fprintf(stderr, "Podrace PC: the game's lettering or portraits can't be read, so the replay controls lack them\n");
}

IDirect3DTexture9 *replay_art(IDirect3DDevice9 *device) {
    if (texture || !sheet)
        return texture;
    if (FAILED(device->lpVtbl->CreateTexture(device, SHEET, SHEET, LEVELS, 0, D3DFMT_A8R8G8B8, D3DPOOL_MANAGED, &texture,
                                             NULL)))
        return texture = NULL;
    for (int level = 0; level < LEVELS; ++level) {
        D3DLOCKED_RECT to;
        if (FAILED(texture->lpVtbl->LockRect(texture, level, &to, NULL, 0))) {
            replay_art_lost();
            return NULL;
        }
        int across = 1 << level;
        for (int y = 0; y < SHEET >> level; ++y)
            for (int x = 0; x < SHEET >> level; ++x) {
                unsigned sum[4] = {0};
                for (int i = 0; i < across * across; ++i) {
                    uint32_t from = sheet[(y * across + i / across) * SHEET + x * across + i % across];
                    for (int c = 0; c < 4; ++c)
                        sum[c] += from >> 8 * c & 255;
                }
                uint32_t mixed = 0;
                for (int c = 0; c < 4; ++c)
                    mixed |= (sum[c] + across * across / 2) / (across * across) << 8 * c;
                ((uint32_t *)((BYTE *)to.pBits + y * to.Pitch))[x] = mixed;
            }
        texture->lpVtbl->UnlockRect(texture, level);
    }
    return texture;
}

void replay_art_lost(void) {
    if (texture)
        texture->lpVtbl->Release(texture);
    texture = NULL;
}

const ArtPiece *replay_art_piece(int piece) { return &pieces[piece]; }

const ArtPiece *replay_art_letter(char letter) {
    unsigned char c = (unsigned char)letter;
    return c < ARRAYSIZE(letters) && letters[c].width ? &letters[c] : NULL;
}

const ArtPiece *replay_art_face(int level) {
    for (unsigned i = 0; i < ARRAYSIZE(chapters); ++i)
        if (level >= chapters[i].first && level <= chapters[i].last)
            return faces[i].width ? &faces[i] : NULL;
    return NULL;
}
