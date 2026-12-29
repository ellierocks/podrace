// SPDX-License-Identifier: GPL-2.0-or-later
// What the replay controls are drawn with: the game's own lettering, portraits and stud, read from the
// player's copy of the game, and the few signs it has none of. All of it is one texture. Reading it
// touches nothing of the running game's.
#pragma once
#include <d3d9.h>
#include <windows.h>

typedef struct {
    float u0, v0, u1, v1;
    float width, height; // In the texture's pixels.
} ArtPiece;

enum { ART_WHITE, ART_PLAY, ART_PAUSE, ART_SKIP, ART_STUD, ART_PIECES };
enum { ART_LINE = 48 }; // The height of a line of the lettering.

void replay_art_load(void);                        // Once, before anything is drawn.
IDirect3DTexture9 *replay_art(IDirect3DDevice9 *); // Its colours are multiplied by its alpha. NULL if there's none.
void replay_art_lost(void);
const ArtPiece *replay_art_piece(int piece);
const ArtPiece *replay_art_letter(char letter); // NULL for a space and what the game has no letter for.
const ArtPiece *replay_art_face(int level);     // The character a level is known by, or NULL.
