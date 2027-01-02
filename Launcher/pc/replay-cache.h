// SPDX-License-Identifier: GPL-2.0-or-later
// Moments of a replay, kept in memory while it's watched so that going to any of them is quick. An unseen game adds them as
// it plays the replay through (PODRACE_PC_REPLAY_PREPARE), and others read along. The memory is the launcher's
// (memory-file.h), and nothing of it is on the disk.
#pragma once
#include "replay-graphics.h"
#include <windows.h>

enum { REPLAY_CACHE_EVERY = 120 };
// How many of the steps before one that is shown are drawn at most, for what shines in it.
enum { REPLAY_REFLECTED = 4 };
// A game that makes a video only goes to the moment that its part starts after, and adds nothing.
typedef enum { CACHE_WATCH, CACHE_PREPARE, CACHE_FILM } CacheUse;
// Moments of each step played in turn, and starts of rooms that a game went to by the recording's own states.
enum { FILL, ROOMS, LANES };

// Each part of the run, in order, with the place for it or NULL. This game plays `part` as it starts, and can go
// on to another once there is something for that one.
BOOL replay_cache_add(const WCHAR *place, unsigned frames);
BOOL replay_cache_install(unsigned part, CacheUse use);
BOOL replay_cache_has(unsigned part);
BOOL replay_cache_waiting(unsigned part); // It may have soon, as this game has only just started.
BOOL replay_cache_go(unsigned part, unsigned lane); // From here on, moments are added to and loaded from that one.
void replay_cache_scout(void); // The game that prepares adds starts of rooms next, until replay_cache_go().
BOOL replay_cache_scouting(void);
// At each step where saving works. Adds the moment if it's this game's job and it's due, or `needed`. `hash`: of the
// game's state, or 0 if that isn't as recorded. `hopped`: this game, which keeps its own, hasn't played every step.
void replay_cache_step(unsigned frame, int flag, uint32_t hash, BOOL needed, BOOL hopped);
BOOL replay_cache_due(unsigned frame); // Whether it will, needed or not.
// What another game has added since. Cheap enough for each step.
void replay_cache_poll(void);
unsigned replay_cache_nearest(unsigned part, unsigned lane, unsigned target); // The last moment up to this frame, or 0.
unsigned replay_cache_first(unsigned part);
unsigned replay_cache_last(void); // Of those played in turn, in the part that this game is in.
BOOL replay_cache_load(unsigned frame, int *flag); // In the lane that it went to. Doesn't return if it can't be read.
uint32_t replay_cache_hash(unsigned frame); // What replay_cache_step() was given, or 0 if there is none.
BOOL replay_cache_alone(void); // This game keeps its own, so no other game is ahead of it.
// What was playing at the moment that was loaded last, for replay_audio_go_on(). It lasts until the next call.
BOOL replay_cache_sound(GraphicsContent *content);
// What the game froze at a step to show from then on, for a pause or a wipe. No moment has the picture, so the game makes
// it again on the way to a place that shows it.
void replay_cache_freeze(unsigned step);
unsigned replay_cache_shows(unsigned part, unsigned step); // The step that froze what this one may show, or 0.
unsigned replay_cache_asset_froze(unsigned asset);         // The step that froze this asset, or 0.
void replay_cache_made(unsigned step, const GraphicsContent *content); // NULL if that can't be.
BOOL replay_cache_frozen(unsigned part, unsigned step, GraphicsContent *content); // FALSE if it wasn't made again yet.
BOOL replay_cache_starts(unsigned part, unsigned after, unsigned until); // A room, or something put right.
// What replay_graphics_exposures() had at the first moment from this step on, or at the last one.
BOOL replay_cache_exposures(unsigned step, GraphicsContent *content);
void replay_cache_shiny(unsigned part, unsigned step, BOOL *before, BOOL *after); // Something was in view at the moments around it.
BOOL replay_cache_ahead(double ms); // Gets what was kept ready to show. FALSE once all is.
// The game's pages were put back to an earlier step some other way, so they no longer have what was last kept of them.
void replay_cache_undone(void);
void replay_cache_device_reset(BOOL done); // Around the game's reset of a lost device.
void replay_cache_finish(void); // The replay was played to its end.
// What a moment holds besides snapshot.c's ranges: copied to or from `kept` if that isn't NULL. Returns its size.
unsigned replay_cache_rest(BYTE *kept, BOOL put_back);
