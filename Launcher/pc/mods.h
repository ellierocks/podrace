// SPDX-License-Identifier: GPL-2.0-or-later
// Runs the mods that are turned on: PODRACE_PC_MODS holds their ids, with commas between. A mod that the
// player added from a file is there as id@hash. PODRACE_PC_MOD_OPTIONS holds what the player set, as
// id=0a000000...: the whole ModOptions of a mod whose options aren't all at their defaults.
#pragma once
#include <stdint.h>
#include <windows.h>
#include "mod.h"
#include "pad-word.h"
#include "textures.h"

// mods.py writes this list from mods/ when it builds them. It ends with an entry without a mod.
typedef struct {
    const Mod *mod;
    const char *id, *name;
    BOOL changes_game;
    const ModTexture *textures;
    unsigned texture_count;
    // Where its code has the pointer to its options, or NULL, and how many bytes those are.
    const void **options;
    unsigned options_size;
} ModEntry;
extern const ModEntry mod_entries[];

// What a mod can call, which mods.py writes too. It ends with a call without a name.
typedef struct {
    const char *name;
    void *call;
} ModCall;
extern const ModCall mod_calls[];

// Why this Podrace can't run a mod that was made for another one, to go after its name, or NULL if it can.
// The mod is NULL if its code asked for a function that isn't in mod_calls.
const char *mod_wrong_version(const Mod *mod);

// Last of all the changes to the game. FALSE if it must not run, once the launcher has been told why.
BOOL mods_install(void);
enum { MODS_REFUSED = 5 }; // The game's exit code then, so that runner.c adds no reason of its own.
BOOL mods_step_wanted(void); // Whether any that is on needs mods_step().
void mods_step(unsigned frame, const PadWord pads[2]);

// The mods that change the game keep their memory at the end of the game's own, so whatever saves,
// compares, repairs or restores that covers them too. 0 when none of them keeps any.
unsigned mods_shared_size(void); // In bytes.
void mods_place(BYTE *memory);   // Where it goes, before the first step.
uint32_t mods_hash(uint32_t hash);

// The others can differ between the two games of a room, so theirs is kept apart.
void mods_save(unsigned frame);
void mods_load(unsigned frame);
BYTE *mods_local(unsigned *size);
