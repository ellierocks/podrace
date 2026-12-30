# PC release plan

**Goal:** Podrace 1.0, when the list under priority 10 is done, for the GameCube and PC versions. On PC, two players with the Japanese 1.0 PC
release of *LEGO Star Wars* open a room, link over ordinary home connections, and play Episode I in
co-op from a new game to the end on Windows. No desync stops the run, neither player feels the link, and
the replay file is enough to verify the run, now and years from now.

**Who decides:** Ellie. She moderates the game, has run it for eight years and owns its Discord. What
belongs in Podrace, what is right for the game and what counts on the leaderboard are her calls.
Agents bring her facts and a recommendation when something is borderline, and build what she rules.

Updated 28 December 2026, after 0.9.9. Measurements are in [pc-measurements.md](pc-measurements.md).

## The way to 1.0

| Release | What it's for |
|---|---|
| **0.8.0** | The first stable release with PC support |
| **0.8.x** | Fixes for what players report, a first PC session between two homes, and full PC runs |
| **0.9.0** | Much better replays (priority 5), and a mod framework and manager for the PC version (priority 6) |
| **0.9.x** | The launcher overhaul and fixes, then the freeze: one beta is named the release candidate |
| **1.0.0** | The release candidate once priority 10 holds, with any blockers fixed |

0.9.0 was meant to be the candidate, but co-op changed after it: `LINK_COMPAT` went from 152 to 166 by
29 December 2026. What was tested on 0.9.0 has to hold again on the candidate.

There is no date for 1.0. Most of what is left needs real players, and 0.8.0 already gives everyone a
stable version. Ellie asked for replays and PC mods before 1.0 on 24 December, and for both in 0.9.0 on
25 December: mods are useful for practice. The two are built at the same time, by different agents.

## Where we are

Runners played full runs on the GameCube version before 0.8.0, with great feedback. Its rollback, sound,
input delay, desync recovery and loads have changed since, so it needs a full co-op run again. The PC version has seemed
good so far, but nobody has tested it in full runs yet.

The features are built: rooms, direct link with reconnect, rollback up to 8 steps, live desync
repair, saves for both players, restart, replays, controllers, steady display, and logs that explain
a failure. On one AMD machine, long simulated runs show no differences between the two games.

On 29 December 2026 the automated co-op tests went through the PC version again, two games on one PC under Wine:

- **Episode I:** the sync test in every room and from each room into the next, saves and loads, and a repair forced
  from each seat in every room.
- **Episodes II and III:** the sync test only, once, in every room and into the next. No forced repairs.
- **GameCube:** the sync test on the first two levels and Darth Maul with both players, and an episode's end
  with its save, a reset and a load.

The sync tests found no differences. The repairs and saves found three bugs, all fixed: a menu press that arrived
late stopped every later repair, loading a character could freeze the game, and a number that looked like an
address stopped a repair in the Podrace. Those tests have to pass once more on the candidate.

Ellie reports that testing the current build on Windows is mostly done. What isn't recorded yet:

| Unknown | Why it matters |
|---|---|
| No link between two real home networks | Nobody has checked that ordinary home routers work |
| No Intel machine against an AMD one | Every sync result comes from one AMD CPU |
| No full run has been played on the PC version. Each room has had about 25 automated seconds, bosses included | The later parts of rooms and later saves could desync or crash |
| No hour-long replay has been played on another machine | Playback is only proven on runs of about a minute, on the PC that made them |

### The final co-op pass

One full pass of the automated co-op tests, on the exact build that becomes the candidate. Ellie put it on hold on
29 December 2026, until everything she wants in 1.0 is merged. Nothing else is merged while it runs.

**What to run**, with the packages players would get, in one `heavy` slot (about 1.5 to 2 hours):

- `checks.py`: `quick`, `saves`, `rooms1` to `rooms3`, `ends1` to `ends3` and `repairs1`.
- `pair.py` at normal speed with `--latency 60 --loss 1`: the tour with and without `--synctest 8`, rooms 27, 28, 35
  and 45, and a random run (`--soak`) with the sync test, which needs `--timeout 900`.
- **GameCube:** `YG_SYNCTEST=7` with `Tools/orca/inputs/lsw1-story.txt` and `lsw1-episode-save-reset.txt`.
- **Watching live:** the launcher's ignored test `a_rooms_runs_are_watched_through_resets`, once for each game, and once
  more on GameCube with a forced desync.

The scripts for it on Star, with a guide, are in `~/.local/share/podrace-final-pass`.

**Where it stood on 29 December 2026**

| Part | `6b35696a3f`, just before 0.9.24 | 0.9.24 (`d685dd9828`) |
|---|---|---|
| Quick checks, saves, Episode I's rooms and endings | Passed | Not run |
| Forced repairs in every room of Episode I | Passed | Not run |
| Episodes II and III | Spoiled by the test's sound outputs (#395) | No differences, but two games hung while closing |
| Normal speed, tour and rooms | Passed | Passed |
| Normal speed, random run with the sync test | No differences in 16,500 frames, then out of time | Not run |
| GameCube sync test | Passed | Not run |
| Watching live | Passed | Not run |

**Fixed: a game sometimes hung while closing.** The game had closed. `podrace-pc.exe`, which watches it, was what hung.
It looks up the game's modules with `VirtualQueryEx`, and Wine 11.23 has the game itself answer that. If the game ends
halfway through an answer, Wine never wakes the caller. A hung one's stack showed exactly that wait, and it happens
without the game or a graphics driver too. The watching now has its own thread, which the runner drops a second after
the game is gone (`watch_run()` in `watch.c`). Closing rooms 96 and 97 hung in 4 of 304 closes before, and in 0 of 240
after. With a test runner that asks constantly, the old code hung in 8 of 48, and the new one in 0 of 48, after 6 lost
answers. `watch-test.exe` recreates it under Wine. Real Windows answers without the game, so it isn't affected.

The old plan finished performance first and made everything else wait. That order is gone: what
remains of performance can't be settled under Wine, and it was holding up the unknowns that could
stop 1.0.

## Rules until 1.0

- **Feature freeze.** The launcher overhaul is the last big change. Apart from it, only fixes for
  problems found in testing. A new idea goes under *After 1.0*. Ellie asked for priorities 11 and 12 in
  1.0 on 29 December 2026.
- **Co-op freeze.** Once the candidate is named, only a blocker may change what the games run in co-op.
- **Few co-op breaks.** A `LINK_COMPAT` bump makes both testers update. Batch them, and never merge
  one while a test session is planned or running.
- **Testers stay on one version.** Merging doesn't publish anything: put out a beta before a
  session (`Tools/podrace/publish-beta.sh`) and name its version.
- **A fix restarts only what it touches.** A change to co-op code needs the sync test and a soak again.
  A launcher text change doesn't.
- **Every problem gets an issue** with both logs, the version and the frame number.

## Priorities

5 and 6 shipped in 0.9.0. What is open in the others is needed for 1.0 only where priority 10 says so.

### 1. Prove the current build (agent)

Finish what #210 stopped, on `main` as it is now:

- [x] 8-step sync test through the tour.
- [x] 36,000-frame soak at 100 ms with 2% loss, with `--stick`.
- [ ] Windows against Wine at 107 ms with 2% loss.
- [x] A save and load, and restarts in a row from either seat. (27 December 2026: a save then two loads at 40 ms
  with 1% loss, and ten restarts between two launchers, five from each seat.)
- [x] A refused repair.
- [x] `input-test` and `snapshot-test` run in CI.

**Done when:** no differences, and that version is named as the one for the first session.

### 2. First real session (Ellie and someone from the Discord)

Ellie has mostly finished testing the current build on Windows. Tick what that covered; the rest still
stands.

[#171](https://github.com/ellierocks/podrace/issues/171), with the [checklist](pc-windows-check.md).
Keep it to about 45 minutes, because its job is to find problems while there is time to fix them.
Don't wait for priority 1 if a partner is free sooner. Ask the Discord for runners with the Japanese
1.0 PC release, noting their CPU and region, and keep the others for priorities 7 and 9.

- [ ] Windows on both sides if possible, otherwise Star on Windows and Surface on Linux. Use two
  separate networks; two machines in one home don't count.
- [ ] One Intel CPU against one AMD.
- [ ] Stock timing first on the same PC: the frame rate and the loads in the checklist.
- [ ] *Negotiations*, a pause, a restart, a 5-second disconnect, then swap hosts.

**Done when:** both networks connected without router changes, and every problem has an issue.

### 3. Account for every desync (agent)

The two games must stay the same by design. Use lsw1-decomp and its PC symbol map to go from "no
test has differed" to "we know why it can't". Write the result in `docs/pc-determinism.md`.

- [x] List everything a game step reads that could differ between two PCs: clocks, both random
  generators, controller state, file loads finishing, sound and movie positions, floating point,
  uninitialised memory, addresses, and settings such as resolution. Name the function for each, and
  how Podrace makes it the same.
- [x] List every writable global and heap block a step writes. Each is saved for rollback, rebuilt, or
  never read by the game's logic, with the decomp function that shows it. `snapshot.c` picks its
  ranges by hand today, so check each gap between them.
- [x] Fix what the lists turn up, in as few `LINK_COMPAT` breaks as possible.
- [ ] Test what the lists don't cover hardest in priority 7: see *What isn't covered* in
  [pc-determinism.md](pc-determinism.md).
- [x] Make repair a fallback that can be trusted. Force one in every kind of room, on both seats,
  during cutscenes and next to loads and saves. (29 December 2026, in every room of Episode I. A desync on
  a status screen or in the crawl is repaired as the next room begins. After three repairs within a minute, a
  fourth desync isn't repaired.)
- [ ] Treat every repair in real play as a bug, with an issue that ends in a cause.

**Done when:** both lists have no unexplained row, and every forced repair recovers or has a written
reason it can't.

### 4. A replay file to verify runs with (agent)

The replay file is the proof of a run, so its format has to be settled before 1.0. It is
written down in [pc-replay-format.md](pc-replay-format.md).

**The file**

- [x] **Describes itself:** Podrace version and commit, game hash, both players' settings, whether
  practice tools were on, and every desync and repair.
- [x] **Keeps states, not only inputs:** the game's state in each room and every 30 seconds, using the
  words repair already sends. About 10 to 20 MB an hour, judging by one-minute runs.
- [x] **Can be read without the game:** level, position, action and health of both players through the
  run, plus the real time of each level change, load, pause and wait. Runs are timed in real time,
  and counting game steps leaves out loads.
- [x] **Shows damage:** a checksum per chunk and for the whole file. A file cut short by a crash still
  plays up to that point.
- [x] **Is written down:** a spec in `docs/`, where unknown chunks are skipped and old meanings never
  change. Every later Podrace opens every 1.0 file, and none are ever deleted by an update.
- [x] Solo runs are recorded too, with **Save solo runs** on.

**Playback**

- [x] On a difference, say where, load the next saved state and carry on.
- [x] Give one of three results: **Verified** (the inputs alone reproduced the whole run), **Played with
  corrections** (with each place listed), or **Failed**. Corrected playback is for watching, and
  never reads as verified.
- [x] Find why playback differs from the live run, starting with the lists from priority 3: load
  timing, frame waits and settings.
- [x] If the game's behaviour has changed since the recording, offer the Podrace release that made the
  file. Releases stay on GitHub, so exact playback stays possible. A recording that says it won't play
  here as it was played has **Get Podrace** with its version under that, which opens the release's page.
- [ ] Keep a set of reference replays, played before every release. One that stops verifying blocks
  the release unless the change was meant to do that.

The file's contents have to be final in 0.9.0. If seeking needs anything new in the file, add it
before then, along with the list of mods that priority 6 needs. The mods work adds that list. Both kinds of
work touch the file, so agree on one format change in the pull requests instead of making two.

**Done when:** an hour-long co-op replay verifies on Windows and on Wine, on a machine that didn't
record it, and a damaged or altered file is caught.

### 5. Replays that are good to watch (agent, for 0.9.0)

Finding a moment in a run should be quick, and both versions should have the same controls. Before 0.9.0:

- **PC:** playback only has **Stop**. There is no pause, seeking or speed.
- **GameCube:** the bar has **Pause**, **Stop** and a timeline you click. Seeking forward plays
  everything in between, even past a point already saved. Seeking back starts from one of about 12
  points spread over the run, up to 10 minutes apart in a two-hour run. Those points are made while
  watching and lost when the window closes. There are no keys, and the bar always covers the bottom of
  the picture.

**Controls, the same in both versions**

- [x] Play and pause, back and forward by a few seconds, one frame at a time, and slow and fast speeds.
- [x] Keys for all of these, and a controller if it's cheap.
- [x] A timeline to drag, with the time under the pointer and marks for levels, loads, pauses and
  desyncs. Jump to the next or previous level.
- [x] Every control answers at once: the bar, the picture and the time react in the same frame, even while a
  seek is still working.
- [x] The controls hide by themselves, and never cover the picture while a run plays.
- [x] Start from a chosen level or time on the Replays page.

**Seeking**

- [x] **GameCube:** use the nearest saved point in both directions, and keep many more of them
  within a memory limit. Measure first what one costs. Then see whether they can be made ahead of
  the viewer, or kept on disk for the next time.
- [x] **PC, inside and between rooms** — keep local checkpoints with their graphics across loads.
  Restore in either direction, then play the last inputs unseen. Hold the last picture and show
  progress on a first visit. See [PC measurements](pc-measurements.md) for timings and the
  difference from loading a file state into a new room.
- [ ] **PC, outside the cache** — the opening sequence and evicted rooms can still require a
  restart. An unseen room still has to load. A hidden game now stores moments of the whole run on disk,
  after a run, on import and while watching, so this is only about a replay it hasn't finished. See
  [PC measurements](pc-measurements.md) for why that can't be made several times faster.
- [x] **Verified** still requires uninterrupted playback from the beginning with every hash
  matching. A viewing that jumped reports that it was not verified.
- [x] The rule about whose states may be loaded still holds. States made on this PC while watching are
  fine for any file.

**Done when:** in a two-hour GameCube run and an hour-long PC run, a jump to anywhere shows the right
picture, dragging the timeline feels smooth, and Ellie is happy with the controls. Seeking should feel
instant if that's possible: aim for a tenth of a second near a saved state and never more than two seconds.
These are targets until the first measurements. If one can't be met, say what limits it.

### 6. A mod framework and manager for the PC version (agent, for 0.9.0)

The GameCube version has Gecko codes and Dolphin's texture packs, which anyone can make. The PC version
has nothing like them. Anyone should be able to point an agent at this repository, describe a mod for the
Japanese 1.0 PC release, and get one that works, holds up in co-op and can be contributed.

[Making a mod for the PC version](pc-modding.md) is the guide. Two things turned out differently from the plan:

- **Textures are replaced by content**, as Dolphin does. Nearly all the art sits inside packed scenes, so replacing
  files as the game opens them would have meant shipping the game's own files with changes in them.
- **Every mod that ships is built into `podrace-pc.dll`**, not into a DLL of its own. Nothing extra has to be
  installed or found, and both players have the same mods when they have the same Podrace.

**Making a mod**

- [x] One folder per mod, `Launcher/pc/mods/<name>/`: a manifest (name, author, version, what it does, and
  whether it changes the game or only how it looks), its source, and its evidence.
- [x] **Real code patches come first:** C that replaces or wraps a game function, not a list of bytes to
  poke. Each one names the function in [lsw1-decomp](https://github.com/ellierocks/lsw1-decomp), its
  PC address and how sure the match is (`confirmed`, `strong`, `partial` or `unverified`, from
  `tools/pc_jp_symbols.py`). Anything below `strong` is read in the PC game first, and the finding goes
  back to lsw1-decomp through the pull request.
- [x] Changed bytes only where one instruction or value is really all there is to it, and replaced files
  or textures where the change is only art. Try both ways of replacing textures before choosing: the
  game's own files as it opens them, or by content, as Dolphin does.
- [x] A small, versioned interface: start, one call per game step, both players' inputs, drawing, and the
  memory the mod keeps. Podrace saves that memory with every rollback state, repair and replay state.
- [x] A template, one small example of each kind, and `docs/pc-modding.md`, linked from `AGENTS.md`. The
  guide takes an agent from finding the function to a pull request, with one command to build and one to
  test.
- [x] Move the baby menu onto it first. If that needs a special case, the interface is wrong.

**Playing with mods**

- [x] A **Mods** page for the PC version: a switch for each mod, who made it, and what it does.
- [x] In a room the host picks the mods that change the game, and both games run the same version of each.
  A guest who lacks one is told which. Mods that only change the look are each player's own choice.
- [x] A mod that doesn't fit the game, or two that change the same place, stop the run before it starts
  and are named. Nothing is skipped silently.
- [x] The replay lists every mod that was on, with its version, for both players. The Replays page shows the
  list, and it can be read without the game. Playback turns on the same ones, or says which is missing.
- [x] Players can add a mod from a file, one they made or got from another player, without waiting for it to be
  merged. Ellie asked for this on 25 December 2026.
- [x] A mod can have options of its own, with a menu on the Mods page, for both versions. The host's count in a room
  and replays keep them. Ellie asked for this before 1.0 on 29 December 2026, during the feature freeze.

**Rules for mods**

- [x] **Off means stock.** With no mods on, the game runs exactly as it does without the framework.
- [x] **Safe in co-op.** No clocks, no randomness from outside the game, no files read during a step. CI
  builds every mod, and each one that changes the game passes the sync test before it's merged. CI has no copy
  of the game, so whoever makes the mod runs `modkit.py test` and puts the result in the pull request.
- [x] **Safe to install.** A code mod can do anything on a player's PC, so Podrace ships only mods whose
  source was reviewed and merged here. The launcher never downloads a mod or passes one on. The only others it
  runs are files that the player picked, after a warning if the file has code.
- [x] **No game files in the repository.** Art mods hold only what their author made.
- **Podrace shows evidence, and moderators judge.** Ellie ruled on 25 December 2026 that no mod is blocked or
  marked as not counting. On 27 December she asked for replays to check whether a run is complete and for which
  category. So a replay says what the recording shows, what that rests on, or that it can't tell. It names
  the mods that change the game, and moderators on speedrun.com still verify runs.
  She agreed the same day that a run which loads a save it didn't make stays "Can't tell", that Free Play is
  timed from entering the first level as an estimate, and that 100% doesn't separate Normal from No Shop
  Requirement, as recordings don't show purchases.

**Done when:** someone who hasn't worked on Podrace gives an agent only this repository, and gets a new code
mod that passes the sync test and plays in a room. Then the same for a texture mod.

**Done on 25 December 2026.** A new agent with only this repository made a stud magnet and new pillars for the
diner. Both passed `modkit.py test`, and both played in a room between two launchers, added as files, without a
desync. An agent from the same setup started it, so someone from outside trying the guide is still worth having.

### 7. Cover all of Episode I (agent and players)

- [x] Extend `pair.py` to load every Episode I level, move both players and run the sync test there.
  `--rooms` does this for every playable room of the game.
- [x] Cover the story transitions between levels, cutscenes, and continuing from a save. `pair.py`'s
  `--room-frames` and `--saves` do this.
- [ ] Record the slowest replay in each level. Look only at levels where it causes a visible hitch.

**Done when:** every Episode I level has passed a sync test and a short soak. If a level can't be
automated, two people have played it through.

### 8. Say why a connection failed (agent)

- [x] Tell the players when their networks can't reach each other directly, and what to try.
- [ ] Try a few real pairs. If two ordinary home networks can't connect, look for a bug in the link.

There will be no hosted relay. Ellie ruled on 28 December 2026 that she won't pay for one because of some
players' providers. Pairs whose networks block direct connections can use Tailscale, and GameCube
players can enter a TURN server of their own.

### 9. Release candidate (everyone, 0.9.x)

- [x] Promote 0.9.0 to stable.
- [ ] Finish the launcher overhaul: guided setup, a room that says the next step, and simpler Replays.
- [ ] Name one beta as the candidate and freeze `main` except for fixes to blockers. The replay format is
  final from then on.
- [ ] Two or three more pairs from the Discord play it, on different PCs and networks.
- [ ] One full Episode I co-op run from a new game, on Windows, between two networks.
- [x] Full GameCube runs by runners, before 0.8.0.
- [ ] One full GameCube co-op run on the candidate, between two networks.
- [x] [#165](https://github.com/ellierocks/podrace/issues/165) was the test, not a link fault (#223).
- [x] [A guide](PC-GUIDE.md) for setup, the firewall prompt, controllers, what differs from stock, and
  how to send logs.

### 10. Decide and release (Ellie)

Ship 1.0 only if all of these hold:

- [ ] The full Episode I run on PC finished with no repair, crash or freeze.
- [ ] A full GameCube co-op run finished with no desync, crash or freeze.
- [ ] At least three pairs connected and played for an hour with nothing unexplained.
- [ ] At least one of those pairs was Intel against AMD.
- [ ] Priority 7 has no level left out.
- [ ] Priority 3's lists have no unexplained row.
- [ ] The full run's replay verifies on a third machine, and the file format is final.
- [ ] No open blocker: a desync, crash, freeze, lost save, or failed connection on normal networks.
- [ ] Someone has watched a whole run live, on GameCube and on PC (priority 11).
- [ ] A whole run has been saved as a video, on GameCube and on PC (priority 12).
- [ ] The guides match the candidate, and it installs and updates cleanly on Windows and Linux. Linux was
  checked on 29 December 2026 with 0.9.22: a clean install set up both games, and 0.9.0 updated to it in one
  click with its replays, saves, mods and codes unchanged. Windows is for the testers.

Then merge a `chore(release):` commit for 1.0.0, publish it as a beta, install that beta from its release page, play one
linked level, and run `Tools/podrace/promote-release.sh`. If the build is bad after promotion,
promote a fixed 1.0.1; players already on 1.0 won't go back to an older release by themselves.

**If a box is empty,** the release candidate stays the stable release and 1.0 waits.

### 11. Watch a run live with a code (agent, for 1.0)

Someone who isn't playing enters a code, and their own copy of the game plays the run as it happens. Solo and
co-op, GameCube and PC. Only the inputs are sent, never video, so a watcher needs the game and Podrace.

Ellie ruled on 29 December 2026 that watchers join and ready up before the first start. Joining a run that has
started is out of scope, and watching carries on through every reset.

**How it should work**

- The launcher reads the replay file while the game writes it, and sends what is new to the room server once a
  second. The game doesn't know about it, so a watcher can't slow it down or change it.
- The room server passes it on to everyone watching and doesn't store it. Watchers and players never connect to
  each other, so neither sees the other's IP address.
- The game's saved states are left out: they're most of the file, and a watcher shouldn't load a stranger's.
- A reset needs nothing from a watcher. On GameCube the game goes on in one stream, memory card included. On PC
  the player's game starts again, and so does the watcher's, from the saves that the new recording begins with.
- After the first start nobody new can join, and they're told so. A watcher whose connection drops gets what
  they missed for as long as the run goes on. The players never wait.
- Watching is off until a player turns it on. In a room only the host can, and their partner reads it in the chat
  before they ready up, whatever version they have. It has a code of its own: with the room's code a watcher could
  take the partner's place.
- A player can add a delay, for races. The launcher holds the run back, so nobody can get around it.
- No splits, timers or comparisons for watchers, and no in-between frames.

**Steps**

- [x] A stream of a run in progress from the launcher, with a test that a dead or slow server changes nothing for
  the game.
- [x] Watching through a save, a reset and Continue, tested on GameCube (at the end of an episode) and PC (in the
  Diner).
- [x] The room server's side, on Cloudflare and in `podrace-server`, with a daily limit so that watching can never
  use up what rooms need.
- [x] Playing a run that is still growing on PC.
- [x] Playing a run that is still growing on GameCube.
- [x] Turning it on, the code, the delay and the list of watchers in the launcher.
- [x] Remove GameCube spectator mode once this covers it. Rooms with players on 0.9.0 keep working, and
  replays made with it still play.

### 12. Save a run as a video (agent, for 1.0)

A player picks a replay, or one chapter or moment of it, and gets a video file at the resolution they choose.
Nobody has to record while they play. GameCube and PC, and runs made of several recordings.

Ellie agreed to this on 29 December 2026, and asked that it be good and extremely fast.

**How it should work**

- The game plays the replay out of sight, as fast as it can, and hands every picture and its sound to the
  launcher, which writes the file. Nothing is captured from the screen, so the video doesn't depend on the
  player's monitor, their settings or what else is running.
- The video is the run in real time. Loads, resets, movies and the PC game's start are all in it, and nothing is
  cut or shortened.
- 60 frames a second, from the game's own frames. No in-between frames, even as an option.
- No splits, timers or comparisons: that's what LiveSplit is for.
- Speed is a goal of its own. It's measured as a multiple of real time and kept in
  [pc-measurements.md](pc-measurements.md).

**Steps**

- [x] A proof on each game: half a minute with picture and sound, checked for sync and for dropped frames.
- [x] Ellie's choice of encoder, with its licence and whether anything has to be downloaded: FFmpeg comes with
      Podrace (29 December 2026), built by `Tools/podrace/build-ffmpeg.sh` with x264 under the GPL, as H.264
      and AAC in an MP4. Nothing is downloaded. It uses an NVIDIA or AMD card's encoder, and the processor
      otherwise, Intel's graphics included.
- [x] Saving a whole replay from the Replays page, at a chosen resolution, on GameCube and PC.
- [x] Saving one chapter or one moment: a chapter by name, or from one time to another.
- [x] Runs made of several recordings, with the PC game's start between them: a PC run's recordings, and a
      combined run of either game from **Video…** in its row.
- [x] The speed measured, and whatever limits it removed: pictures go to the encoder as it takes them, and a
      long run is shared between up to three games on both. What is left is in
      [pc-measurements.md](pc-measurements.md), with what a PC with its cores free still has to show.

## Cut from 1.0

| Cut | Why |
|---|---|
| Making replays cheaper still | Typical 8-step replays take 4.6 ms. Reopen only for a hitch someone sees |
| Exact targets for 75, 144 and 165 Hz | Solo at 165 Hz already felt right. Record what testers see |
| "One refresh less input delay than stock" as a gate | Runners judge it by feel; the logs back them up |
| A leaderboard mode and on-screen version display | The replay file does this job |
| 99% of linked frames within 1 ms under Wine | Judge pacing by real Windows logs and what players feel |
| Overlapping room waits with loading | 25–125 ms per load, and risky to change now |
| Tuning Auto delay | Measured; it stays at 1 frame |

## Main risks

| Risk | Sign | Answer |
|---|---|---|
| A PC room can't be loaded from a replay | The first try in priority 5 fails | Seek inside a room, and play fast and unseen to reach another. Tell Ellie what that costs before going on |
| Replay work breaks verification | A reference replay stops verifying | Fix it before merging. Proof comes before comfort |
| Mods hold up 1.0 | The play tests are done and priority 6 isn't | Ask Ellie whether to ship 1.0 without mods, and mods as 1.1 |
| Mods break co-op | A sync test differs only with a mod on | The mod isn't merged. If the interface let it happen, fix that |
| No partner for PC sessions | No session between two homes by the time priority 5 is done | Post in the Discord; hold 1.0 rather than skip the test |
| Intel and AMD differ | Repairs or audit differences in session 1 | Drop other work and find the first part that differs |
| Home networks don't connect | One normal pair fails | Find the bug. A hosted relay isn't an option |
| Late fixes break sync | A co-op change after 0.9.0 | Repeat priority 1 before 1.0 |

## What a change may do

Podrace PC is for real speedruns, so a change must be felt by runners without changing what they run.

- **Yes:** lower input delay, steadier frames, better presentation, faster recovery from a slow
  frame, less waiting for the partner.
- **Never:** skip or shorten any part of the game, including fades, cutscenes and loading screens.
- **Only as a mod (priority 6):** anything that changes the game itself, such as the Baby menu. Off unless a
  player turns it on, and listed in the replay.
- **Solo and co-op alike** where possible, so the two don't play differently.

Podrace ships with these differences from the stock game. Ellie ruled on them on 22 December 2026, and
extended the ruling to recorded solo runs on 26 December 2026:

| Difference | Where | Ruling |
|---|---|---|
| The opening Nvidia movie doesn't play | Only unrecorded solo runs with **Skip intro** on (off by default) | It was fine for co-op and recorded runs too until 28 December 2026. PC runs are timed in real time with the boot and intro in them, so those play it, and a button skips it as in the stock game |
| The title screen's own movie, for someone who leaves it alone, doesn't play | Co-op, recorded solo runs and replays | Fine |
| Level music and ambience play as output; the simulation still leaves those streams closed | Co-op only | Each PC uses its own Music setting |
| Some loads finish at once instead of in the background | Co-op, recorded solo runs and replays | Fine, even if it makes loads faster: they're near instant on a PC anyway, and SSDs keep improving (27 December 2026). Matching a real console's loads is only for the GameCube version |
| A repaired desync | Co-op only | The run counts, as long as repair is robust and stays a fallback |
| A slow frame never makes one step move things further, so tricks that need lag act differently | Solo and co-op | Stays; no ruling yet. Co-op rollback needs it |
| A stick pushed fully to a corner runs, where stock can drop to a walk. No faster than keys, and players already do it with Steam Input or DS4Windows | Solo and co-op | Stays; no ruling yet |
| 60 fps is held where stock may run slower | Solo and co-op | Stays; no ruling yet |

## How the launcher and the game talk

The PC runner uses the same contract as the emulator, so rooms treat both alike.

- The launcher starts `podrace-pc.exe` with `PODRACE_PC_LINK=1`, `PODRACE_PC_SEAT` (0 host, 1 guest),
  `PODRACE_PC_RUN` (the run id from `Start`), `PODRACE_PC_ME` and `PODRACE_PC_PEER` (the ids `Joined`
  and `Peer` gave), and `PODRACE_PC_DELAY` (0 adaptive, 1–6 fixed). Display and input variables stay
  as they are. Without `PODRACE_PC_LINK` the game plays solo, as today.
- The runner writes `lk <json>` lines on stdout: `{"signal": …}` for the other game's link (the
  launcher forwards it through the room unread and keeps it out of logs), and
  `{"status": "connecting" | "playing" | "ended", "detail": …}`.
- The launcher writes `lk {"signal": …}` lines on stdin with the other game's signals, and
  `lk {"stop": "<reason>"}` to end the run. The runner passes these to the DLL.
- A room only starts when both players run the same game: the PC page sends
  `PlayerInfo.game = "pc-jp-1.0"`, and the lobby refuses a GameCube player and a PC player together.

## After 1.0

- Signed Windows builds. SignPath signs open source projects for free, but each signing needs a manual
  approval, and a project has to be accepted first.
- Lightsaber colours, as a mod with options.
- Profile pictures: a player's own picture in the circle in place of their character's icon. Podrace
  sends it to the other player in the room, which Ellie allowed on 29 December 2026 for pictures only, with a size
  limit and a switch to hide other people's. Mods are still never sent. In a GameCube room both games need the same
  pictures in memory. Work on it starts once mod options are out.
- Both are free for everyone, like the rest of Podrace. Donations go through Ko-fi, and unlock nothing. Ellie asked for
  these on 29 December 2026.
- Everything under *Cut from 1.0*.

## Notes for contributors

- Podrace's PC support ships under GPL-2.0-or-later. Cantina is Ellie's, so its code may be ported
  into Podrace. Each PR names what it ported, and third-party code keeps its own notice.
- The PC symbol map comes from lsw1-decomp (`tools/pc_jp_symbols.py`).
- A change to what the PC game runs in co-op bumps `LINK_COMPAT` once in the same PR.
- Tests and how to run them: [Launcher/README.md](../Launcher/README.md).
