# Release plan for 1.0

**Goal:** Podrace 1.0, when the list under priority 10 is done, for the GameCube and PC versions. On PC, two players with the Japanese 1.0 PC
release of *LEGO Star Wars* open a room, link over ordinary home connections, and play Episode I in
co-op from a new game to the end on Windows. No desync stops the run, neither player feels the link, and
the replay file is enough to verify the run, now and years from now.

**Who decides:** Ellie. She moderates the game, has run it for eight years and owns its Discord. What
belongs in Podrace, what is right for the game and what counts on the leaderboard are her calls.
Agents bring her facts and a recommendation when something is borderline, and build what she rules.

Updated 29 December 2026, after 0.9.25. Measurements are in [pc-measurements.md](pc-measurements.md).

## What goes into 1.0

Start with the wait between finishing a run and getting a video worth sharing. Then make it easy to check the
recording, compare it with a PB and keep it safe. A runner should be able to leave the room, queue a video and
start another run without losing either one.

| Order | Work through release | Where to track it |
|---|---|---|
| 1 | Accurate clips, faster exports and a queue that survives interruptions | [Video](#12-video-export) |
| 2 | Check a run on either platform and share the result with a moderator | [Verification](#13-verification-and-submission) |
| 3 | Compare two runs, keep favourites and undo a deletion | [Run library](#14-run-library) |
| 4 | Make a failed session easy to report from both ends | [Co-op](#15-after-a-co-op-run) |
| 5 | Finish the guides, freeze the build and repeat the final tests | [Final pass](#the-final-co-op-pass) and [release decision](#10-decide-and-release-ellie) |

The unchecked items in 12–15 define the remaining feature work. The experiments and speed targets in 12
guide engineering decisions. They don't decide whether to ship. Keep recruiting pairs and collecting
reference recordings while this work goes on. The [release checklist](#10-decide-and-release-ellie)
still needs evidence from the candidate itself.

There is no release date. 0.9.0 stays stable while 0.9.x betas go to testers at Ellie's request.
Co-op changed after 0.9.0 (`LINK_COMPAT` went from 152 to 166 by 29 December 2026), so earlier runs
can't clear the candidate.

## Where we are

Runners played full runs on the GameCube version before 0.8.0, with great feedback. Its rollback, sound,
input delay, desync recovery and loads have changed since, so it needs a full co-op run again. The PC version has seemed
good so far, but nobody has tested it in full runs yet.

Both games already have rooms, reconnects, rollback, replays and failure logs. On one AMD machine, long simulated runs show no differences between the two games.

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

- **Scope until the candidate.** Finish the work above and fix problems found in testing. Put other ideas
  under [After 1.0](#after-10). Update each player guide with the change it describes. Once the final pass
  starts, hold merges. After naming the candidate, only blocker fixes go in.
- **Co-op freeze.** Once the candidate is named, only a blocker may change what the games run in co-op.
- **Few co-op breaks.** A `LINK_COMPAT` bump makes both testers update. Batch them, and never merge
  one while a test session is planned or running.
- **Testers stay on one version.** Merging doesn't publish anything: put out a beta before a
  session (`Tools/podrace/publish-beta.sh`) and name its version.
- **A fix restarts only what it touches.** A change to co-op code needs the sync test and a soak again.
  A launcher text change doesn't.
- **Every problem gets an issue** with both logs, the version and the frame number.

## Priorities

The numbers are stable references. Follow the order above. Priorities 1–9 and 11 keep the earlier decisions,
results and open testing questions. Priority 10 is the final decision.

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

Track the reference recordings and their expected results in [priority 13](#13-verification-and-submission).

**Done when:** an hour-long co-op replay verifies on Windows and on Wine, on a machine that didn't
record it, and a damaged or altered file is caught.

### 5. Replays that are good to watch (done in 0.9.0)

Both games have the same controls, a timeline that answers at once, and jumps of about a tenth of a second wherever a hidden game
has filled it in. [The guide](REPLAYS.md) has what players see, and [the measurements](pc-measurements.md) what limits it. What stays
true:

- **Verified** needs playback from the beginning with every hash matching. A viewing that jumped says that it wasn't verified.
- **Watch** never loads the states in somebody else's file. States made on this PC while watching are fine for any file.
- [ ] **PC, outside the cache:** a jump in a replay that the hidden game hasn't finished can still need a restart, and an unseen
  room has to load. The measurements say why that can't be made several times faster.

### 6. Mods for the PC version (done in 0.9.0)

Anyone can point an agent at this repository, describe a mod, and get one that works and holds up in co-op.
[The guide](pc-modding.md) covers making one, and [the PC guide](PC-GUIDE.md#mods) playing with them. On 25 December 2026 a new agent
with only this repository made a code mod and a texture mod that both played in a room. Someone from outside trying the guide is still
worth having.

The rules:

- **Off means stock.** With no mods on, the game runs exactly as it does without the framework.
- **Safe in co-op.** No clocks, no randomness from outside the game, no files read during a step. CI builds every mod but has no copy
  of the game, so whoever makes one runs `modkit.py test` and puts the result in the pull request.
- **Safe to install.** Podrace ships only mods whose source was reviewed and merged here, built into `podrace-pc.dll`. The launcher
  never downloads a mod or passes one on. It adds a file only when the player picks it, after a warning if it has code.
- **Nothing is skipped silently.** A mod that doesn't fit, or two that change the same place, stop the run and are named.
- **No game files in the repository.** Textures are replaced by content, as Dolphin does, so a mod holds only what its author made.
- **Podrace shows evidence, and moderators judge.** Ellie ruled on 25 December 2026 that no mod is blocked or
  marked as not counting. On 27 December she asked for replays to check whether a run is complete and for which
  category. So a replay says what the recording shows, what that rests on, or that it can't tell. It names
  the mods that change the game, and moderators on speedrun.com still verify runs.
  She agreed the same day that a run which loads a save it didn't make stays "Can't tell", that Free Play is
  timed from entering the first level as an estimate, and that 100% doesn't separate Normal from No Shop
  Requirement, as recordings don't show purchases.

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
- [x] Finish the launcher overhaul: guided setup, a room that says the next step, and simpler Replays.
- [ ] Name one beta as the candidate and freeze `main` except for fixes to blockers. The replay format is
  final from then on.
- [ ] Two or three more pairs from the Discord play it, on different PCs and networks.
- [ ] One full Episode I co-op run from a new game, on Windows, between two networks.
- [x] Full GameCube runs by runners, before 0.8.0.
- [ ] One full GameCube co-op run on the candidate, between two networks.
- [x] [#165](https://github.com/ellierocks/podrace/issues/165) was the test, not a link fault (#223).
- [x] [Guides](README.md) for both games, co-op, replays, watching live, the Wii recorder and problems.

### 10. Decide and release (Ellie)

Record the build, machines, results and links to any issues as each check passes. Ship 1.0 only if all of these hold:

- [ ] Priorities 12–15 are complete and their guides match the build.
- [ ] The [final co-op pass](#the-final-co-op-pass) passed on the candidate and the reference recordings
  gave their expected results. Repeat affected checks after any blocker fix.
- [ ] The full Episode I run on PC finished with no repair, crash or freeze.
- [ ] A full GameCube co-op run finished with no desync, crash or freeze.
- [ ] At least three pairs connected and played for an hour with nothing unexplained.
- [ ] At least one of those pairs was Intel against AMD.
- [ ] Priority 7 has no level left out.
- [ ] Priority 3's lists have no unexplained row.
- [ ] The full run's replay verifies on a third machine, and the file format is final.
- [ ] No open blocker: a desync, crash, freeze, lost save, or failed connection on normal networks.
- [ ] Someone has watched a whole run live, on GameCube and on PC (priority 11).
- [ ] Export a whole run from each game with the packaged build. Record elapsed time, encoder and output size.
  Check the start, loads, resets, joins, sound sync near the finish and final frame against the replay.
- [ ] The guides match the candidate, and it installs and updates cleanly on Windows and Linux. Linux was
  checked on 29 December 2026 with 0.9.22: a clean install set up both games, and 0.9.0 updated to it in one
  click with its replays, saves, mods and codes unchanged. Windows is for the testers.

Then merge a `chore(release):` commit for 1.0.0, publish it as a beta, install that beta from its release page, play one
linked level, and run `Tools/podrace/promote-release.sh`. If the build is bad after promotion,
promote a fixed 1.0.1; players already on 1.0 won't go back to an older release by themselves.

**If a box is empty,** keep the existing stable release and hold 1.0.

### 11. Watch a run live with a code (built for 1.0)

Someone who isn't playing enters a code, and their own copy of the game plays the run as it happens
([guide](STREAMING.md)). Priority 10 still needs somebody to watch a whole run on each game.

- The launcher reads the replay file while the game writes it, and sends what is new to the room server once a second. The game doesn't
  know about it, so a watcher can't slow it down or change it.
- The room server passes it on without storing it. Watchers and players never connect to each other.
- The game's saved states are left out: they're most of the file, and a watcher shouldn't load a stranger's.
- Ellie ruled on 29 December 2026 that watchers join and ready up before the first start, and that watching goes on through every reset.
  Joining a run that has started is out of scope.
- Watching is off until a player turns it on, and only the host can in a room. It has a code of its own, as somebody with the room's
  code could take the partner's place.
- No splits, timers or comparisons for watchers, and no in-between frames.

### 12. Video export

Today [Save as video](REPLAYS.md#save-it-as-a-video) renders out of sight, splits long recordings across
up to three games and joins the encoded pictures without encoding them again. Keep bundled FFmpeg, H.264,
AAC, automatic hardware selection and the x264 fallback. Keep the game's own pictures at 60 fps on PC
and 60000/1001 on GameCube. No interpolation, timer or split overlays.

#### Get the timeline right first

- [ ] Map typed times, clip boundaries and chapter labels to the exported clock. Test a late GameCube clip,
  a PC load, a reset and an attempt that starts partway through a recording. Include the existing chapter
  padding and clamp it to the attempt. Show the resulting duration before saving.
- [ ] Keep boot, movies, loads, waits and resets in real time. PC currently shows at most 15 seconds of a
  break between separate sittings. Disclose that before saving and in the guide. Keep the original elapsed
  time for judging the run. Check that the next chapter lands at its actual position in the MP4.
- [ ] Offer **Copy YouTube chapters** with names and times relative to the saved video, including for
  combined recordings and clips. Start at zero and leave out chapters outside the selection.

#### Make it faster

- [ ] Establish a baseline with the existing `saves_a_real_run_as_a_video` test. Compare the same files,
  settings and hardware before and after. Include a short clip, a long single recording and an uneven
  set of recordings. Record startup, time waiting for pictures and encoders, joining and total elapsed
  time in [measurements](pc-measurements.md#saving-a-run-as-a-video). Include the worker count, cache
  state and whether the machine was shared.
- [ ] Ship the changes that measurably reduce end-to-end time. Compare against one worker on both games.
  Check frame order, duration, colour, sound across joins and sync at the end. Keep the existing failure
  on divergent playback. Exercise software encoding as well as hardware.

The earlier shared Linux measurements reached about 3× on GameCube and 3.4× on PC at 1080p.
Try for 5–8× on an otherwise idle Star. Those short runs don't predict a full run or Windows performance.

Try these in order, measuring each change separately.

1. Skip unnecessary encoder probes for short clips. Balance workers by predicted finish time, including
   the time a PC game spends getting to its piece. Schedule expensive independent parts early and join
   in recording order. Compare CPU and encoder limits before raising the three-game cap.
2. On PC, measure GPU readback, conversion and blocked writes separately. Try a bounded queue for sending
   NV12 frames, then shared memory if copies still dominate. Preserve audio order and cancellation.
3. On GameCube, measure emulation and the cost of reaching each part with and without local cached states.
   PC seek states don't reproduce everything a video needs. Keep playing up to the cut there.

#### Make the wait manageable

- [ ] Queue multiple videos, remember the destination and resolution, and show the chosen encoder,
  progress, estimated time left and a separate finishing stage. Offer **Play video** and **Show in folder**.
- [ ] Save the queue across launcher restarts. Let a new game take priority. Keep finished parts for retry
  only when the source, build and export settings still match. Restart an incomplete part. Test interruption
  during rendering and joining, cancellation, a missing source and a failed encoder.
- [ ] Estimate peak space for parts, temporary audio and the final file on the destination drive. Warn
  before starting, handle a full disk and clean up cancelled work. Keep any previous output intact on failure.

[slp2mp4](https://github.com/davisdude/slp2mp4) is a useful reference for resource scheduling, queued
work and timestamps. Podrace can use its own chapter markers and knows which recordings belong together.

### 13. Verification and submission

- [ ] Give both games an explicit **Check** action for the whole recording, including every part of a
  combined run. Show completion, continuity between saves and exact playback as separate results.
  Never load untrusted saved states during a check. A jump, correction or damaged file can't earn Verified.
- [ ] Keep the local result across restarts, tied to the recording contents, game and playback build.
  Invalidate stale results. Importing somebody else's summary never counts as a local check.
- [ ] **Copy submission details** includes category evidence, players, platform, timing, version, mods,
  codes, fast loads, practice tools, repairs and playback result where known. Mark unknowns. Moderators
  decide eligibility. Leave out local paths, network addresses and room codes.
- [ ] Keep reference recordings for both games with expected outcomes. Cover solo and co-op, saves and
  resets, combined runs, mods, repairs, an older build, truncation and a known mismatch. Play them before
  every release. Investigate any changed result before shipping and document intentional changes.

### 14. Run library

- [ ] Compare a run with a PB or another compatible run. Show chapter and cumulative differences,
  expand to rooms and jump to the relevant recording. Keep the existing best individual chapters separate.
  Test repeated chapters, different orders and unfinished runs. Leave unmatched splits blank.
- [ ] Star, name and filter local favourites without modifying the recording or invalidating a check.
- [ ] Make local deletion reversible. Restore a multi-file PC run as a unit, handle name collisions and
  prove that a failed move loses no parts. Keep an explicit warning for an only copy on a Wii SD card.

### 15. After a co-op run

- [ ] Make the result easy to act on from the room. Show whether the replay was saved and offer to queue
  its video for when the game and room are closed. Keep **Play again** available.
- [ ] Put the same run identifier in both players' reports and show the failure frame or time where known.
  Check that a pair can match reports across a restart without sharing a room code or credentials.
  Reuse the existing run identifier. Keep the link protocol unchanged.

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
| Mods break co-op | A sync test differs only with a mod on | The mod isn't merged. If the interface let it happen, fix that |
| No partner for PC sessions | No session between two homes by the time everything else is done | Post in the Discord; hold 1.0 rather than skip the test |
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

Keep these out of the candidate so the new queue, timing and verification paths get tested first.

- **Video** — automatic exports for PBs or completed runs, quality presets, in-player clip marks,
  embedded chapters, Intel Quick Sync packaging, direct GPU encoding and exact PC export checkpoints.
- **Library** — notes, bookmarks, side-by-side playback, LiveSplit export and session statistics.
- **Co-op** — a connection test using the real game transport, a readiness checklist and more watcher
  diagnostics. Investigate failed connections on ordinary networks immediately under priority 8.
- **Maintenance** — storage management and user-facing save backups. Any actual loss of saves blocks 1.0.

Earlier decisions still stand.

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
- Tests and how to run them: [the launcher](../Launcher/README.md#testing) and [the PC runner](../Launcher/pc/README.md#build-and-test).
