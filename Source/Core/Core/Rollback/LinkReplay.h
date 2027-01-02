// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <functional>
#include <optional>

#include "Common/CommonTypes.h"
#include "Core/Rollback/ConsoleReplay.h"
#include "InputCommon/GCPadStatus.h"

namespace Core
{
class System;
}

// Plays back a Podrace run the launcher recorded (ORCA_LINK_RECORD, LinkMatch.h): both seats'
// recorded pads at each frame boundary, checking
// the run's own RAM checksums so a replay that drifts says so instead of playing on wrong.
//
// The launcher starts Orca with the run's disc and Gecko codes (ORCA_LINK_GECKO) and:
//   ORCA_SESSION=1
//   ORCA_LINK_REPLAY=<file>       the recording
//   ORCA_LINK_REPLAY_START=<frame> first frame on the clip timeline (default 0)
//   ORCA_LINK_REPLAY_FROM=<frame> frames before it run unseen, silent and unthrottled (default 0).
//                                 For a video (VideoExport.h) it says "seeking" as long as that
//                                 lasts
//   ORCA_LINK_REPLAY_TO=<frame>   close the game after this frame (default: the recording's end)
//   ORCA_LINK_REPLAY_VIEW=<hold|close> someone is watching: hold where the replay stops matching
//   the
//                                 run and, with "hold", on the last frame, instead of closing there
//   ORCA_LINK_REPLAY_PREPARE=1    nobody is: play it unseen as fast as possible, only to store
//   states
//                                 to seek to (ReplayCache.h), then close. Closes when stdin does.
//                                 It says what happened in the run as "lk" lines too: "seen" is a
//                                 marker and "room" a room split (PodraceReplay.h), also those that
//                                 an earlier viewing found
//   ORCA_LINK_REPLAY_CHECK=1      with that, for a replay that was prepared: play from each stored
//                                 state to the next and compare them (StateCheck.h). Or 2
//   ORCA_LINK_REPLAY_HELPERS=<n>  with that: this many more may share the work. If the run was
//                                 recorded with states in it, "helpers" in an "lk" line says how
//                                 many to start
//   ORCA_LINK_REPLAY_HELPER=<k>   one of those, from 1. It plays parts until none are left
//   ORCA_LINK_REPLAY_FOLLOW=1     another process prepares this replay; use its states as they come
//   ORCA_LINK_REPLAY_STATES=<places> where its processes share the states, in memory that the
//                                 launcher made (ReplayPlaces in ReplayCache.h). Without it none
//                                 are kept
//   ORCA_LINK_REPLAY_USE_RECORDED=1  the recording's own states may be used (RecordedStates.h).
//                                 The launcher says so only for states that were made here
//   ORCA_LINK_REPLAY_STATES_OUT=<place>  with _PREPARE: put states for the recording there
//   ORCA_LINK_REPLAY_LIVE=1       the run is still going and the file grows: play it a little
//   behind
//                                 what is there, without controls or stored states, until its
//                                 FOOTER. "failed" only says that it stopped matching the run
//   ORCA_LINK_REPLAY_ART=<disc>   the player's copy of the game, for the controls' pictures
//   ORCA_LINK_WATCH, ORCA_LINK_WATCH_OUT  as in a link run (RamWatch.h): logs the replay's RAM, to
//                                 split a recording made without it
// and reads its status on stdout as LinkMatch's "lk" lines: "seeking" (detail
// "<begin>/<frame>/<target>", a few times a second), "playing", "paused", "finished" and "failed"
// with the reason while the last frame is held, and "ended" with the reason before the game closes.
namespace Rollback::LinkReplay
{
enum class ReplayKey
{
  Space,
  K,
  J,
  L,
  Left,
  Right,
  Comma,
  Period,
  Minus,
  Plus,
  Zero,
  N,
  P,
  PageUp,
  PageDown,
  Home,
  End,
  H,
  Q,
  Escape,
};

// ORCA_LINK_REPLAY is set in a session that isn't a link run.
bool Enabled();

// Starting Slot A memory card state carried by a console replay (read before hardware init), if
// any.
const std::optional<ConsoleReplay::StartingSave>& StartingConsoleSave();

// The controls of a replay. The PC game's (Launcher/pc/replay-ui.c) look, show and hide by the same
// rules. Change both together.

// Before each picture, on the video thread: decides whether the controls show, with the window's
// size.
void UpdateControls(int width, int height);
// How much of the window's height the picture keeps, so that the controls never cover the run.
float PictureShare();
void DrawControls();
// The mouse pointer comes and goes with the controls.
bool HidesPointer();

// Pointer events with coordinates as fractions [0, 1] of the window size.
// Returns true if the replay bar consumed the event.
bool PointerMove(float x, float y);
void PointerLeave();
bool PointerButton(float x, float y, bool down);

// Keyboard shortcut event in replay mode. Returns true if consumed.
bool KeyEvent(ReplayKey key, bool repeat = false);

// Present an occasional frame during fast-forward so the timeline can display progress.
bool ShowSeekPreview();

// Skip rendering intermediate frames during fast playback (>1x) so VSync does not cap speed.
bool SkipRenderFrame();

// Mute audio while paused, seeking, or playing too fast or slow to make sense of it.
bool MuteAudio();
// How fast sound comes in, for the mixer. 1 outside a replay.
double AudioSpeed();

// What a stored state depends on besides the replay, so that one is only used where it fits.
// `has_initial_state`: the replay starts from a state in its file.
u64 CacheCompatHash(Core::System& system, bool has_initial_state);

// A run that is still going (ORCA_LINK_REPLAY_LIVE).
bool Live();

// This process only stores states for another one that is watched (ORCA_LINK_REPLAY_PREPARE).
bool Preparing();

// Controls also work while the game is loading, when no frame boundary comes for seconds. Called on
// the CPU thread before it waits for real time. Rushing: don't wait, a control needs a boundary.
void OnThrottle(Core::System& system);
bool Rushing();

// At each frame boundary, on the CPU thread, like LinkMatch::OnBoundary.
std::optional<int> OnBoundary(Core::System& system,
                              const std::function<GCPadStatus()>& read_local_pad = {});
}  // namespace Rollback::LinkReplay
