# Release plan for 1.0

**Goal:** Podrace 1.0, when the list under priority 10 is done, for the GameCube and PC versions. On PC, two players with the Japanese 1.0 PC
release of *LEGO Star Wars* open a room, link over ordinary home connections, and play Episode I in
co-op from a new game to the end on Windows. No desync stops the run, neither player feels the link, and
the replay file is enough to verify the run, now and years from now.

**Who decides:** Ellie. She moderates the game, has run it for eight years and owns its Discord. What
belongs in Podrace, what is right for the game and what counts on the leaderboard are her calls.
Agents bring her facts and a recommendation when something is borderline, and build what she rules.

Updated 30 December 2026, after 0.9.26. Measurements are in [pc-measurements.md](pc-measurements.md).

## What 1.0 still needs

**Podrace 1.0.0 has been the stable release since 30 December 2026.** It is the 1.0.0 beta's files, promoted after
Ellie said to release it if it was ready. Still to do: post the announcement, and look at the room server and new
issues that evening. Both are hers. The rest of this section is how it got there.

Everything that ships in 1.0 is built. On 30 December 2026 an audit compared this plan with the code and the guides,
and Ellie ruled on what was left:

- **Features.** What priorities 12 to 15 asked for and isn't built moves to [after 1.0](#after-10). She asked whether
  any of it was really needed; none is, and each section below says what ships and what moved. Hers to overrule.
- **Real play.** Her own testing covers the results from real play that priorities 2, 9 and 10 asked for. They are
  marked *waived* below, and [what isn't proven](#where-we-are) stays written down.
- **The final co-op pass** runs when she says go, after she has tested the beta. Later that day she said to get 1.0
  ready overnight, so it ran on the 1.0.0 beta that night.
- **hidusbf** stays in the Windows package with the credits it has.

| Order | What | Who |
|---|---|---|
| 1 | **Done.** The 1.0.0 commit is merged and its beta published (`podrace-v1.0.0`, built from `0aa27218d6`): that build is the candidate. It has the fixes merged since 0.9.26 (#429 to #443), none of which changed what the games run in co-op. Nothing that does is merged from here on | An agent, 30 December 2026 |
| 2 | **Done.** The [final co-op pass](#the-final-co-op-pass) on the candidate's Linux package: no differences anywhere | An agent, 30 December 2026 |
| 3 | **Done, under Wine for Windows.** 0.9.0 updated itself to the 1.0.0 beta from inside Podrace, from its zip on Linux and from its `.msi` under Wine, with the restart button and by closing. Nobody has done it on real Windows | An agent, 30 December 2026 |
| 4 | **Promoted** on 30 December 2026. The announcement is still to post | An agent promoted it; Ellie announces |

[Release day](#release-day) has the commands.

1.0.0 replaced 0.9.0 as the stable release on 30 December 2026. Co-op changed after 0.9.0 (`LINK_COMPAT` went
from 152 to 167 by 0.9.26), so every player updates, and earlier runs can't clear the candidate.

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

Ellie reports that testing the current build on Windows is mostly done, and ruled on 30 December 2026 that it covers
what 1.0 needs. No result of these is written down, so each stays a thing to look for first if a report comes in:

| Not proven | Why it matters |
|---|---|
| No link between two real home networks | Nobody has checked that ordinary home routers work |
| No Intel machine against an AMD one | Every sync result comes from one AMD CPU |
| No full run has been played on the PC version. Each room has had about 25 automated seconds, bosses included | The later parts of rooms and later saves could desync or crash |
| No hour-long replay has been played on another machine | Playback is only proven on runs of about a minute, on the PC that made them |

### The final co-op pass

One full pass of the automated co-op tests, on the exact build that becomes the candidate. Ellie put it on hold on
29 December 2026, until everything she wants in 1.0 is merged, and it ran on the 1.0.0 beta on 30 December. Nothing
else is merged while it runs.

**What to run**, with the packages players would get, in one `heavy` slot (about 1.5 to 2 hours):

- `checks.py`: `quick`, `saves`, `rooms1` to `rooms3`, `ends1` to `ends3` and `repairs1`.
- `pair.py` at normal speed with `--latency 60 --loss 1`: the tour with and without `--synctest 8`, rooms 27, 28, 35
  and 45, and a random run (`--soak`) with the sync test, which needs `--timeout 900` and `--frames 16500`: its last
  room starts at frame 13,000.
- **GameCube:** `YG_SYNCTEST=7` with `Tools/orca/inputs/lsw1-story.txt` and `lsw1-episode-save-reset.txt`.
- **Watching live:** the launcher's ignored test `a_rooms_runs_are_watched_through_resets`, once for each game, and once
  more on GameCube with a forced desync.

The scripts for it on Star, with a guide, are in `~/.local/share/podrace-final-pass`.

**On the candidate, 30 December 2026.** The 1.0.0 beta's Linux package (`podrace-1.0.0-linux-x64.zip`, commit
`0aa27218d6`, `LINK_COMPAT` 167), with its own `podrace-emu`, `podrace-pc.exe` and `podrace-pc.dll`, on Star under
Wine. The two columns before it are older than the co-op changes in #405, #416, #420, #421 and #422, and don't count.

| Part | `6b35696a3f`, just before 0.9.24 | 0.9.24 (`d685dd9828`) | **1.0.0 beta** |
|---|---|---|---|
| Quick checks, saves, Episode I's rooms and endings | Passed | Not run | **Passed,** 47 of 47 |
| Forced repairs in every room of Episode I | Passed | Not run | **Passed,** 84 of 84 |
| Episodes II and III | Spoiled by the test's sound outputs (#395) | No differences, but two games hung while closing | **Passed,** 35 of 35. No game hung |
| Normal speed, tour and rooms | Passed | Passed | **Passed:** the tour, the tour with the sync test, and rooms 27, 28, 35 and 45 |
| Normal speed, random run with the sync test | No differences in 16,500 frames, then out of time | Not run | **No differences** in 14,040 frames and again in 16,500. The script's last check failed both times: see below |
| GameCube sync test | Passed | Not run | **Passed:** 0 RAM mismatches in all four parts, 91,084 frames run again |
| Watching live | Passed | Not run | **Passed:** PC, GameCube, and GameCube with a forced desync |

**The random run's own check couldn't pass.** Both games agreed on every frame, and the sync test covered play, pauses,
cutscenes, fades and menus in all three rooms. With 14,000 frames the last room gets 1,000, and the random stick kept
one player just under the distance that counts as having moved. With 16,500 that passed, and the script then asked
the sync test for a save, which a random run never makes. `pair.py` no longer asks a random run for one. That fix
is a test script and wasn't run again.

**What this pass doesn't show:** it is Wine on one Linux PC over a simulated connection, at 640 by 480. Real Windows,
two machines, real networks and a full run with people at the controls are Ellie's test of the beta.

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

[#171](https://github.com/ellierocks/podrace/issues/171) (closed on 30 December 2026 without a recorded session), with
the [checklist](pc-windows-check.md). *Waived for 1.0 by Ellie on 30 December 2026: her own testing covers it. The boxes
stay open because no result is written down.*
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
- **A known limit on PC, outside the cache:** a jump in a replay that the hidden game hasn't finished can still need a
  restart, and an unseen room has to load. The measurements say why that can't be made several times faster.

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
- [x] Name one beta as the candidate and freeze `main` except for fixes to blockers. The replay format is
  final from then on.
- [x] Full GameCube runs by runners, before 0.8.0.
- [x] [#165](https://github.com/ellierocks/podrace/issues/165) was the test, not a link fault (#223).
- [x] [Guides](README.md) for both games, co-op, replays, watching live, the Wii recorder and problems.

*Waived for 1.0 by Ellie on 30 December 2026, as her own testing covers them. No result is written down:*

- Two or three more pairs from the Discord play it, on different PCs and networks.
- One full Episode I co-op run from a new game, on Windows, between two networks.
- One full GameCube co-op run on the candidate, between two networks.

### 10. Decide and release (Ellie)

Ship 1.0 when all of these hold. Record the build and the result as each passes.

- [x] Ellie says go. On 30 December 2026 she said to release 1.0 if an agent judged it fully ready. No result of her
  own test of the 1.0.0 beta is written down.
- [x] The [final co-op pass](#the-final-co-op-pass) passed on the candidate (the 1.0.0 beta, `0aa27218d6`, on
  30 December 2026). Repeat affected checks after any blocker fix.
- [x] No open blocker: a desync, crash, freeze, lost save, or failed connection on normal networks. None was known
  on 30 December 2026, and no issue was open.
- [ ] It installs and updates cleanly on Windows, from the installer and from the zip, coming from 0.9.0 and from the
  last beta. Released with this checked under Wine only (see [Release day](#release-day), step 4), not on real
  Windows, and not from the zip or from the last beta. The release build updates an installed 0.9.0 with each new installer and checks every
  file (#434); from inside Podrace it is still for a person. Linux was checked on 29 December 2026 with 0.9.22: a clean install set up both games, and 0.9.0 updated
  to it in one click with its replays, saves, mods and codes unchanged. Windows is for Ellie and the testers.
- [x] The guides match the candidate. An audit on 30 December 2026 checked every guide against the code (#432).
- [x] Priority 3's lists have no unexplained row.
- [x] The file format is final ([pc-replay-format.md](pc-replay-format.md)).
- [x] Priorities 12–15: what ships is built and in the guides, and the rest moved [after 1.0](#after-10).

*Waived for 1.0 by Ellie on 30 December 2026, as her own testing covers them. No result is written down, and reference
recordings still wait for a good full run:*

- The full Episode I run on PC finished with no repair, crash or freeze.
- A full GameCube co-op run finished with no desync, crash or freeze.
- At least three pairs connected and played for an hour with nothing unexplained, one of them Intel against AMD.
- Priority 7 has no level left out by play. Every room has passed the automated sync test.
- The full run's replay verifies on a third machine.
- Someone has watched a whole run live, on GameCube and on PC (priority 11).
- A whole run from each game exported with the packaged build, with its start, loads, resets, joins, sound sync near
  the finish and final frame checked against the replay.

**If a box is empty,** keep the existing stable release and hold 1.0.

### Release day

Each step is Ellie's to start. An agent can run the commands when she says so. Steps 1 to 7 were done on
30 December 2026: 1 to 3 and 5 after she said to get 1.0 ready overnight, and 4, 6 and 7 after she said to release it
if it was fully ready. Steps 8 and 9 are hers.

**The 1.0.0 beta is the candidate.** A build gets its version when it is made, so the build that was tested is only
the one that ships if it was already called 1.0.0. Merge the version first, test that beta, and promote the same
files. If it needs a fix, the next beta is 1.0.1 and that one becomes the first stable release.

1. **Before** (done)**:** no open pull request that should be in, `main`'s checks and its release build green, and
   `Tools/podrace/check-room-server.sh origin/main` says the room server runs `main`'s Worker. Only if it doesn't:
   `npm ci && npm run deploy` in `Launcher/cloudflare`.
2. **Merge [#436](https://github.com/ellierocks/podrace/pull/436), `chore(release): Podrace 1.0.0`** (done). It only raises
   the version in `Launcher/Cargo.toml` and `Cargo.lock`. Add what was fixed since to `docs/releases/1.0.0.md` first,
   and merge nothing after it that isn't a blocker's fix.
3. **`Tools/podrace/publish-beta.sh`** (done) publishes 1.0.0 as a prerelease and tags it `podrace-v1.0.0`. Never push that
   tag by hand: a pushed tag is published as stable at once, with GitHub's list of changes as its notes.
   `gh release view podrace-v1.0.0 --json isPrerelease,assets` should show a prerelease with seven files.
4. **Try that build as a player would,** with **Beta releases** on:
   - **Windows, installed:** a Podrace installed from 0.9.0's `.msi` updates to it from inside Podrace, once with
     **Restart to update** and once by closing it. Afterwards every program starts, and settings, saves, replays,
     mods and codes are as they were. The release build does the installer's part of this by itself since #434: it
     installs 0.9.0's `.msi`, swaps its files as the launcher's own updates do, installs the new `.msi` over it and
     compares every file. A person still has to see it happen from inside Podrace once.
   - **Windows, unzipped,** and **Linux:** the same from 0.9.0's zip. **Linux is done** (an agent, 30 December 2026):
     0.9.0's zip with **Beta releases** on took the 1.0.0 beta both ways, opened as 1.0.0 and kept its settings.
     Each folder then matched a new 1.0.0 unzip, except for three files 1.0.0 no longer has and nothing reads:
     `LICENSES/barlow-fonts.txt`, `Sys/Orca/features.json` and an empty `Sys/Orca/Textures`. All seven files of the
     release match `SHA256SUMS`.
   - **Windows, installed, under Wine** (an agent, 30 December 2026): 0.9.0 installed from its `.msi` downloaded the
     1.0.0 `.msi`, and installed it both ways. With **Restart for 1.0.0** Podrace opened again as 1.0.0; after
     closing the window the installer ran silently. Each time the folder matched the 1.0.0 zip plus
     `installer.txt`, and the settings were kept. Uninstalling 1.0.0 removed the folder. The launcher needs
     software OpenGL there (`LIBGL_ALWAYS_SOFTWARE=1` with Mesa's EGL), and the Wine session has to outlive the
     launcher or the installer never starts. Wine is not Windows: real Windows, the unzipped Windows package, a
     new install and a linked level on the installed build were not tried before release.
   - A new install from the release page, on both.
   - Play one linked level.
5. **The final co-op pass** on that build. Done for the 1.0.0 beta on 30 December 2026.
6. **`git switch main && git pull`, then `Tools/podrace/promote-release.sh 1.0.0`** (done, from `1aeb783184`)**.** Always name the version: without
   one it takes the newest release by date. The notes come from `docs/releases/1.0.0.md` in the checkout it runs
   from, and without that file it only warns. From then on every launcher without **Beta releases** offers 1.0.0.
7. **Check** (done: both did, and a 0.9.0 on Linux without **Beta releases** offered **Restart for 1.0.0**) that
   both of these print `podrace-v1.0.0`, and that a 0.9.0 launcher offers the update:
   - `gh api repos/ellierocks/podrace/releases/latest --jq .tag_name`
   - `curl -sL https://api.github.com/repos/ellierocks767/podrace/releases/latest | jq -r .tag_name`
8. **Post the announcement** from `~/.md/claude/projects/podrace-1.0-announcement.md`, after its own checks.
9. **That evening,** look at the Worker in the Cloudflare dashboard, and at new issues.

**If the build is bad after promotion,** promote a fixed 1.0.1: players already on 1.0 won't go back to an older
release by themselves. Copy the notes to `docs/releases/1.0.1.md` and correct their last link first.

**The old account name has to stay.** Launchers up to 0.9.13, which is every stable player, ask
`ellierocks767/podrace` for updates, and GitHub passes that on to this repository. `ellierocks767` is now an
organization that Ellie owns. Don't delete or rename it, and never make a `podrace` repository in it: that would
end the redirect, and those launchers would update from whatever is there.

**What an update keeps.** Settings, codes, saves, replays, mods and controls are in the same folders in 0.3.0, 0.9.0
and now, outside the installed program. Launchers from 0.3.0 on ask for the same files a release has today and
check them against `SHA256SUMS`, so each can update itself to 1.0.0. Replays recorded by 0.5.1 or older are no
longer listed.

**Room protocol fields that only 0.9.x needed are gone.** `player_ports` in the player and the flags in `joined` stay:
1.0.0 refuses a server without the flags, and a server up to 1.0.0 doesn't swap ports without `player_ports`. They
can go once 1.0.0 needn't work either, in `proto`, `server` and `cloudflare` together, with `PROTOCOL` raised.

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

[Save as video](REPLAYS.md#save-it-as-a-video) renders out of sight, splits long recordings across up to three games
and joins the encoded pictures without encoding them again. It keeps bundled FFmpeg, H.264, AAC, automatic hardware
selection and the x264 fallback, and the game's own pictures at 60 fps on PC and 60000/1001 on GameCube. No
interpolation, timer or split overlays.

**In 1.0** (#371 to #384, #418):

- [x] Typed times and clip boundaries land on the exported clock, with the chapter padding clamped to the attempt.
  Tests cover a late GameCube clip, a PC load, a reset and an attempt that starts partway through a recording.
- [x] Boot, movies, loads, waits and resets stay in real time. The 15 seconds kept of a break between separate PC
  sittings is said before saving and in the guide. The run's own time is separate and unchanged.
- [x] The run's card shows the encoder, speed, time left and a finishing stage, then **Play video** and **Show in
  folder**. The resolution is remembered.
- [x] No encoder probe for one worker or software encoding, and the longest part goes first. Playback that stops
  matching still fails the video.
- [x] The video is built beside its destination and renamed over it only at the end, so a cancelled or failed one
  leaves the previous file and nothing else behind.

**Moved after 1.0:** showing the duration before saving, **Copy YouTube chapters**, a queue of several videos that
survives a restart and lets a new game go first, remembering the destination, keeping finished parts for a retry, a
disk space estimate and warning, and tests for cancelling, a missing source, a failed encoder and a full disk. The
speed experiments below also wait.

**Not measured since #418:** the baseline in [measurements](pc-measurements.md#saving-a-run-as-a-video) predates it and
has no startup or joining columns. The earlier shared Linux measurements reached about 3× on GameCube and 3.4× on PC at
1080p. Nobody has exported a whole run with the packaged build or tried a hardware encoder in a test, and nobody has
saved a video on Windows.

Experiments for later, each measured separately on an otherwise idle Star, aiming for 5–8×:

1. Balance workers by predicted finish time, including the time a PC game spends getting to its piece. Compare CPU
   and encoder limits before raising the three-game cap.
2. On PC, measure GPU readback, conversion and blocked writes separately. Try a bounded queue for sending NV12
   frames, then shared memory if copies still dominate. Preserve audio order and cancellation.
3. On GameCube, measure emulation and the cost of reaching each part with and without local cached states. PC seek
   states don't reproduce everything a video needs. Keep playing up to the cut there.

[slp2mp4](https://github.com/davisdude/slp2mp4) is a useful reference for resource scheduling, queued work and
timestamps.

### 13. Verification and submission

**In 1.0:**

- [x] A viewing that jumped, was corrected or read a damaged file never earns **Verified**, and a check never loads
  the saved states in somebody else's file. Tests cover both.
- [x] Both games play a recording unseen by themselves and say whether it matched. On PC that unseen playback is what
  earns **Verified**, so jumping around while watching doesn't lose it. **Check** exists for GameCube and Wii
  recordings that lack their save table or times.
- [x] A GameCube check's result is kept across restarts.

**Moved after 1.0:** **Check** as a button on every recording, on PC and on each part of a combined run; completion,
continuity and exact playback as three results in one place; keeping a PC result across restarts; tying a kept result
to the file's contents, the game and the build; working out continuity again when a combined run is imported, where
today it shows what the sender's file says; and **Copy submission details**. Reference recordings still wait for a
good full run.

### 14. Run library

**In 1.0:** best individual chapters and their sum, the difference to them beside each chapter, and a warning before
deleting the only copy of a run on a Wii SD card.

**Moved after 1.0:** favourites, and deletion that can be undone. Deleting a PC run of several files stops at the first
file it can't remove, which leaves part of the run: fix that in 1.0.x.

**Ask Ellie again before building:** comparing a run with a PB or another run, chapter by chapter. On 29 December 2026
she ruled that Podrace builds nothing runners would use LiveSplit for, and this looks like that.

### 15. After a co-op run

**In 1.0:** the room says how the run ended and whether its replay was saved, with **Show replay** and **Play again**. A
crash shows its time and a desync its frame. Both players' reports name the run: `about.txt` has the identifier that the
room server gives both launchers, with the time the run started. The GameCube game's log has it too.

**Moved after 1.0:** queueing the run's video from the room (it needs the queue from priority 12), and the run's
identifier in the PC runner's own log. Adding it there changes `Launcher/pc`, so it waits for the next co-op change.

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

### 1.0.x: from the review before 1.0

A second model reviewed the build on 30 December 2026 for what could hurt on release day. Three findings were fixed
at once: an idle PC room could be started from the other seat (#429), a Windows update that failed left no Podrace
installed (#430), and crafted JSON could crash the launcher (#431). The same model then reviewed those fixes, and
found that #429 still let someone who took the seat while the host's game was closing restart the run: a reset now
only counts from the partner the run was played with (#441). These are real and can follow the release:

- **A reset that was accepted waits for the partner without a limit.** The host stays on "Restarting the run…" until
  the partner's launcher readies up, and can only leave the room to get out. Give it a deadline and a way to cancel.
- **A reset in the same moment as the partner's crash is lost:** if the partner's game ends just before this game says
  it was reset, neither launcher starts the next run. Both players ready up by hand.
- **A reset while one launcher has lost the room server is lost too.** The servers keep signals for a player who is
  away, but not that the run ended or that the partner is ready, so the partner waits. Keep both for a held seat and
  send them on the way back in.
- **The servers don't check who a restart is for.** The launcher does since #441, but only once it has heard that the
  partner left. If the partner resets, leaves and someone else joins in the moment before the host hears of it, and the
  host's game closes in that same moment, the host's saves go to the new player. It takes a known room code and a few
  hundredths of a second, and gives away a save of the game. Send the partner's id with the saves, the ready and the
  start, have both servers check it, and only restart by itself on a server that does.

- **Two launchers open at once** each saved all settings and Gecko codes when they closed, so the one closed last undid
  what the other changed. Since #438 a launcher saves only when something was changed in it. It then still writes
  all of its settings, so two windows that both change something undo each other, and each clears the other's
  downloaded update at start: take a lock per profile.
- **A report held the room's chat and its code**, and the home folder in its paths: fixed in #440, except in the games'
  logs and crash dumps, which go in as they are.
- **Room codes could be guessed:** four letters are 331,776 codes, and nothing slowed down someone trying them. Both
  servers now refuse an address's joins for a minute after 10 different wrong codes in a minute (#442), so trying
  them all takes about 23 days from one address at that rate, instead of minutes. What remains: someone with many addresses, such as an
  IPv6 block larger than a /64, gets 10 a minute from each; the Worker keeps the counts in memory and forgets them
  when it sleeps; `podrace-server` behind a proxy on its own machine sees one address for everyone and limits nobody,
  until it can be told to read the proxy's header; and the codes for watching live have no such limit at all. Longer
  codes, or the host letting the second player in, would end it, and both change what launchers and servers say.
- **The room server has no limit on how often a client may send,** and shader lists accept any format number. One
  client could use up the Workers free plan's daily allowance, which stops rooms for everyone until midnight UTC (it
  never costs money). A host's settings are no longer written when they haven't changed (#442). Limit rates, accept
  only the shader formats the launcher reads, and add a switch that turns shader uploads off.
- **Watching live counts a whole hour of its 150 a day for every run that begins,** however short. A few people who
  restart the game often can use it up, and then nobody new can share until midnight UTC. Count in smaller steps.
- **Queues without a limit:** the chat log, and `podrace-server`'s outgoing messages per player. Bound them, and time
  out `podrace-server`'s handshake. The signals that arrive before the game is up are limited since #438.
- **An update that is interrupted halfway** (a crash or power cut while files are swapped) has nothing to recover from,
  and a failed rollback isn't reported. Copy and check beside the destination first, swap last, and keep a journal.
- **Source for what ships:** `SOURCE.txt` names the tag, but GitHub's source archive leaves out the submodules. Publish
  a list of the exact sources (Qt, the submodules at their commits, the build scripts) beside each release.
- **hidusbf** is bundled with SweetLow's credits and no written permission. Ellie ruled on 30 December 2026 to leave it
  as it is.
- **`CODE_OF_CONDUCT.md` and `Contributing.md` were Dolphin's,** and the first sent reports to Dolphin's address. #439
  removed it and wrote a `Contributing.md` for Podrace.

On release day, look at the Worker's numbers in the Cloudflare dashboard (requests, and rows read and written by the
Durable Objects) once in the evening: the free plan's limits are per day and reset at midnight UTC.

### Later

What priorities 12 to 15 moved here is listed in each of them. Beyond that:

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
