// SPDX-License-Identifier: GPL-2.0-or-later
// While a replay is watched, the game holds stand-ins for its textures and buffers. They sit at the same
// addresses every time that replay is played, so memory saved by one game fits another, and going to
// another moment is only a copy. The real object behind a stand-in is looked up as it is used.
#pragma once
#include <d3d9.h>
#include <stdint.h>

// What a picture or buffer holds, by the number that its creation had.
typedef struct {
    const BYTE *data;
    unsigned size;
    uint64_t key;    // Two with the same key are the same.
    DWORD about[5]; // What kind of object it's for.
} GraphicsContent;

BOOL replay_graphics_install(void);                      // Before the game makes its device.
void replay_graphics_device(IDirect3DDevice9 *device);   // Before anything else hooks it.
// Part of the game's state: `objects` bytes of them, then the collision workspaces. NULL if not installed.
BYTE *replay_graphics_workspace(unsigned i, unsigned *size); // Each that the game has asked for.
BYTE *replay_graphics_memory(unsigned *size, unsigned *objects);
void replay_graphics_reset(BOOL done);                   // Around the game's reset of a lost device.
void replay_graphics_restored(BOOL moment);              // That memory is a moment's now, or an earlier step's.
// Makes what was kept before something shows it, for a few milliseconds, up to this asset. FALSE once all is there.
BOOL replay_graphics_ahead(unsigned count, double ms);
// Calls back for each object in use whose contents haven't been kept. FALSE from it tries again later.
// `froze`: the step at which the game froze it, or 0 for one with contents.
typedef BOOL (*GraphicsKeep)(unsigned asset, const GraphicsContent *content, unsigned froze);
BOOL replay_graphics_keep(GraphicsKeep keep);
void replay_graphics_keep_again(void); // Nothing has been kept in the place where it goes from now on.
// Finds what was kept: only its key, or with `data` all of it, which lasts until the next call.
typedef BOOL (*GraphicsFind)(unsigned asset, GraphicsContent *content, BOOL data);
void replay_graphics_source(GraphicsFind find);
void replay_graphics_started(BOOL prepares); // The first moment is here. Only the game that prepares adds to them.
BOOL replay_graphics_frozen(void); // The game shows a picture that it froze, as it does behind a menu.
// The number of that picture, or 0. `right`: it's there, and as the game draws it for someone who plays.
unsigned replay_graphics_shows(BOOL *right);
unsigned replay_graphics_froze(void); // The step at which it did, or 0 if that isn't known.
BOOL replay_graphics_put_frozen(const GraphicsContent *content); // That picture, as it should be.
void replay_graphics_hopped(void); // The game went on without playing. What it froze meanwhile isn't here.
// What shiny characters reflect next: the picture of the last step that had any. That was the one before this one.
unsigned replay_graphics_mirrored(void);
BOOL replay_graphics_mirror(GraphicsContent *content);
BOOL replay_graphics_put_mirror(unsigned step, GraphicsContent *content);
BOOL replay_graphics_shiny(unsigned step); // There were some not long before it, or after.
BOOL replay_graphics_adapts(void); // This step's exposure comes from the last one's.
BOOL replay_graphics_exposures(GraphicsContent *content); // Those up to here. FALSE if not known, or kept already.
void replay_graphics_forget(void);  // What was made here means nothing to the state that comes next.
