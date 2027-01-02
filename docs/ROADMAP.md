# Roadmap

What comes after 1.0, and what Podrace won't do. Ellie decides both: she moderates the game and owns its Discord. She agreed to
this plan on 30 December 2026. What was planned, tested and ruled for 1.0 is in this repository's history, as
`docs/pc-release-plan.md` at the tag `podrace-v1.0.1`.

On 2 January 2027 she asked for a check of everything Podrace does that costs players something she was never told about, and
for this plan to take in what it found. That is [First](#first-what-is-wrong-today), and it comes before anything new. Its
order is a proposal until she changes it. Nothing in it is a ruling unless it says so with a date.

| Version | Goal |
|---|---|
| **First** | [What is wrong today](#first-what-is-wrong-today): costs nobody asked her about, promises with no proof, and work that isn't finished |
| **1.3** | [Better videos](#13-better-videos), the proof that runners send in |
| **1.4** | [Make it yours](#14-make-it-yours): lightsaber colours and profile pictures |
| **2.0** | [A new room system](#20-a-new-room-system) |

There are no dates. What players report can change the order.

## Rules

- **A release may stop working with older ones when it needs to.** Players are told to keep automatic updates on, and stable releases
  come often. A change that raises `LINK_COMPAT` doesn't have to wait, but its release notes say that both players have to update.
- **2.0 is the only release that may raise `PROTOCOL`,** which stops older launchers and room servers from working.
- **Replays from 1.0.0 on keep playing,** in 2.0 too. Files are never deleted by an update.
- **New ideas go under [Not placed yet](#not-placed-yet)** until Ellie puts them in a version.

## Still to try with people

Players have confirmed these, as Ellie passed on on 1 January 2027: PC co-op between two homes on Windows connects and plays,
a few people finished full co-op runs on PC and said it worked great, a whole run was saved as a video on Windows, and many
people have updated Podrace on Windows.

These are still open. The [Windows check](pc-windows-check.md) is the tester's list.

- Lag and stalls in PC co-op between two homes. One pair had them at a ping of about 100, and the cause isn't known.
- An Intel PC against an AMD one. Star and the Surface can settle it. Every sync test so far ran on one AMD processor.
- The replay of a full co-op run, played on another machine.
- Saving a video on Windows with a graphics card's encoder, if the run above didn't use one.

## First: what is wrong today

In the order to do them. Where a number was worked out and not measured, it says so.

Most of it has one right answer and is plain work. Three things are Ellie's, marked **Ellie decides** below:

| What | Why it's hers | What we'd pick |
|---|---|---|
| Each difference from the stock game, and whether a solo run that isn't recorded is stock ([3](#3-the-game-is-the-stock-one-unless-she-ruled-otherwise)) | She rules on what runners run | Stock for those solo runs. The rest after each is compared with stock |
| A relay, and Cloudflare's paid plan ([5](#5-two-players-can-connect-and-know-why-when-they-cant)) | They cost money each month | A relay only when the direct link fails. Price both first |
| Whether a video keeps the whole break between sittings ([8](#8-videos)) | It is the proof that moderators watch | Ask the moderators |

### 1. Replays as she ruled

She ruled on 2 January 2027 that a replay is one small file, which jumps anywhere at once and has no other files made for it.
`main` doesn't do that yet, and 1.3's faster videos are built on the files she ruled out, so this comes first.

- **Both versions still write jump files.** PC's limit is 1.5 GiB in `pc-seek` and GameCube's 512 MiB in
  `User/Cache/ReplaySeek`. By the code, not measured, they can reach about 6 GiB and 1 GiB for a while: PC counts a file that
  isn't packed yet as a quarter of its size, and GameCube writes a second file while a solo run is played.
- **The Replays page shows the recording's size alone.**
- **Each time a PC replay is played, a copy is unpacked** into the system's temporary folder: about 40 MB for an hour.
- With the design on `main` the three demands can't all hold:

  | Way | An hour's replay | A jump to minute 50 | Other cost |
  |---|---|---|---|
  | No stored states | 10 MB on PC, 1 MB on GameCube | 1 to 1.5 minutes on PC, 10 to 12 on GameCube | None |
  | States in memory only | The same | At once, after each viewing has filled the timeline in again: 1 to 2 minutes an hour on PC, 6 to 8 on GameCube | A few hundred MB of memory |
  | States inside the file | About 165 MB on PC, over 300 MB on GameCube | At once | The file isn't small any more |
  | States that are small enough to keep in the file | Not known | At once | New work in both versions. Nobody has shown that it can be done |

  **Decided on 2 January 2027:** the last row. Ellie was given the numbers and took what was recommended: saved states
  inside the recording, every 30 seconds on GameCube and every 20 for Dual Core runs, with the rest filled in in memory
  while the replay is open. Measured on GameCube in a test build: 7 to 31 MB more for an hour of play, up to 34 MB with
  Dual Core, a first far jump of 1.7 s and 3.5 s at the slowest, then about 0.1 s once the timeline is filled in, which
  takes about 2.4 minutes for an hour and 2.5 GB of memory meanwhile. A PC file stays at about 10 MB an hour. It is
  being built for both versions and isn't on `main` yet. Exact pictures after a GameCube jump and an hour-long run are
  still to prove.

- **Saving a video starts from the same files** (item 6 of [1.3](#13-better-videos)). Without them every hidden PC game
  first plays up to its part, a second or two for each minute before it, and GameCube has no way past about 3 times.
- **#586 packs PC recordings from 1.0.0 to 1.2.1 where they are,** after which only 1.2.2 and later open them. It also
  changed the written rule from "never rewrites" to fit. It stays: the files are a quarter of the size, every byte is
  compared first, and nobody plays on a version that old. The copy in the temporary folder goes: unpack into memory.
- Small files that nobody listed are beside replays: `.checks/<name>.json`, `.index.json` and `.deleted.json`. Deleting one
  attempt frees nothing, and a combined run keeps its recordings twice.

### 2. An update only stops co-op when co-op changed

`LINK_COMPAT` is one number for both games, and `check-link-compat.sh` wants it raised whenever a file of the emulator or the
PC runner changes. Replay, video and display code are in those files too.

- 16 of the 20 releases after 1.0.0 raised it. Of 9 stable updates, 8 stopped co-op with the stable before.
- 8 raises had no GameCube co-op file in them and still locked GameCube pairs out. 3 changed only the emulator and still
  locked PC pairs out.
- A number for each game needs no `PROTOCOL` raise: both room servers pass it on unread.
- After that, raise only when a room between the new build and the last release ends with different checksums.
  `Tools/podrace/link-compat-tested.txt` does this by hand and was used once.
- Live watching is refused by the same number, so it gains from this too.

### 3. The game is the stock one unless she ruled otherwise

`check-game-changes.py` reads mods and Gecko codes. Podrace's own PC runner and the GameCube patches in `Data/Sys/Orca` can
change the game with no check and no list.

- **A solo PC run is never the stock game.** The fixed step goes in for every run, and **Save a replay** is on by default,
  which adds what co-op needs. The stock game is only behind `PODRACE_PC_STOCK=1` at a command prompt. Put that choice
  on **Play**. **Ellie decides** whether a solo run that isn't recorded is stock without being asked: her rule that off
  means stock says yes, and her rule that solo and co-op play alike says no.
- **The differences nobody ruled on** are now in [the table below](#what-a-change-may-do), each marked "No ruling yet".
- None of them was compared with the stock game. Do that with `PODRACE_PC_STOCK`, on Windows too: the one figure for
  "stock may run slower" is from Wine. **Ellie decides** each one then, in one sitting, with what the comparison showed.
- Then the check covers the runner and the GameCube patches as it covers mods.

### 4. Proof that old replays still play

"Replays from 1.0.0 on keep playing" has no test. No real 1.0.0 recording is in the repository or in CI, and `LINK_COMPAT`
has gone from 167 to 183 since.

- Keep real recordings from 1.0.x, of both versions, and play them in the check before a release.
- For the emulator the rule means that nothing in it may change what the game computes. Keep it so. The first fix from
  Dolphin that has to change it keeps the old behaviour for old replays, as mods do with `NOCUTS_VERSION`.

### 5. Two players can connect, and know why when they can't

- **Tailscale doesn't work for the GameCube version.** The emulator never offers or tries its addresses, and the guides
  recommended it until 2 January 2027. PC uses them only when nothing else connects. Do the same, and try it with a real pair.
- **A GameCube processor without FMA desyncs against one that has it,** and nothing says why. Compare it in the room and
  say so, or use the emulator's exact software path on those processors.
- **PC co-op stalled for one pair at a ping of about 100,** and there is no data. Get both players' `pc-run.log` first. PC
  keeps 8 frames where GameCube keeps 12, and its automatic delay doesn't rise on stops as GameCube's does.
- **Intel against AMD** has never been run, in either version. Desync repair on PC was forced in every room of Episode I
  and in none of II and III.
- **On PC a host's repair writes into the guest's game.** The guides say so. A guest can only refuse with
  `PODRACE_PC_REPAIR=0`. Make that a switch in the room.
- **Ellie decides** on a relay, which is [out of scope](#out-of-scope) for "the cost". That never had a number. PC sends
  about 0.36 Mbit/s each way, worked out from its packets: about 330 MB for an hour of one room. Price a small server for
  the rooms that can't connect directly, and ask her with that.
- **Ellie decides** whether to pay for Cloudflare. Podrace's room server is on its free plan: when a day's allowance is
  used up, nobody opens a room until midnight UTC. Look up the price first.

### 6. What the guides promise is measured

- **"Loads as on a Wii"** is measured for the 17 level loads. Against Ellie's Wii, the background load after Negotiations'
  opening is 36 frames shorter and a finished chapter's way back to the Diner 32 longer
  ([LSW1.md](../LSW1.md#loads-against-a-real-wii)). A full recorded Wii run would settle most of it.
- **"About 5 ms from a press to the picture"** on GameCube is emulated time. Nobody has measured from a press to the screen.
- **Podrace for Wii** holds loads to Swiss's times, which are still being checked, and nobody has measured whether the
  Wii's faster processor changes lag in play.
- **No smallest computer is named.** Every number is from one Ryzen 7 3700X.

### 7. See and clear what Podrace keeps

Her rule is that the launcher shows the size of whatever Podrace keeps. On Star the data folder is 5.4 GB and the launcher
shows 73 MB of it, the replays.

- A page that measures each thing and can clear it. This was "a way to see and clear what Podrace stores" under Not placed yet.
- **On Linux Podrace downloads its Wine without a question:** 75 MB, 650 MB on disk, and 700 MB more for Native Wayland.
  The sizes shown are fixed text. When Wine's files can't be shared, it takes twice that and only a log says so. The PC
  game can't run without a Wine, so the download stays. Show what it really takes.
- **`pc-wine` stays** after Podrace has its own Wine: 685 MB on Star. It can hold the game itself, so the page offers to
  delete it only when it doesn't.
- **Wii recordings on an SD card are copied by themselves** while Replays is open, 2 MiB for an hour. That stays.

### 8. Videos

- **Up to eight hidden games start with no look at free memory.** A PC game takes 380 to 480 MB and a GameCube one up to
  about 1 GB, so eight are 3 to 8 GB, worked out and not measured.
- **GameCube videos are made at about 3 times,** an hour's run in about 20 minutes, against 6.4 times on PC and an aim of 5–8.
- **On Windows the pictures go through a file in `%TEMP%`,** up to 600 MB for eight games at 4K. How much of it Windows
  writes to the disk isn't measured.
- **An AMD card on Linux** probably gets x264: the FFmpeg that comes with Podrace has no VAAPI.
- **A video doesn't run in real time across sittings:** at most 15 seconds of a break are kept. **Ellie decides** whether
  that is right for the proof runners send in.

### 9. Tried by people

95 pull requests have a **To try** list, and the repository records answers for four things. Gather what is still open into
the [Windows check](pc-windows-check.md) and lists like it for a real Wii, real controllers and real networks, so one sitting
clears many. [Still to try with people](#still-to-try-with-people) has the ones that block a version.

## 1.3: better videos

Runners submit a video to [speedrun.com](https://www.speedrun.com/lsw), as they always have. Podrace makes that video quick to get from
a replay.

- Done: the size and the disk space needed are shown before saving, with a question when there isn't enough.
- Done: **Copy YouTube chapters**, beside a video that was saved.
- A choice for smaller files.
- Tests for cancelling, a missing source, a failed encoder and a full disk.
- Faster exports. A change to what the games run raises `LINK_COMPAT`, so those go in together.

Experiments for faster exports, each measured separately on an otherwise idle Star, aiming for 5–8×. The first
four, the sixth and the seventh are done ([measurements](pc-measurements.md#pictures-read-where-the-game-left-them)): on half of
Star's processor, one PC game makes 1080p video 6.4 times as fast as played, where 1.1.1 made it 3.0 times as fast.

1. Done: PC pieces that finish together, counting the time a game spends getting to its piece, and one game for
   every three processor threads instead of three at most.
2. Done: pictures through shared memory, lent to the encoder's pipe on Linux, and sent by a thread of their own.
3. Not reached on GameCube: one emulator is as fast as the mode that replays need lets it be, about 3 times, and only more
   emulators help. Each of those has to start from a stored state ([First, 1](#1-replays-as-she-ruled)).
4. Done: the FFmpeg that comes with Podrace reads each picture from the shared memory instead of a pipe, and the
   PC game's records reach the launcher as soon as they are written.
5. Measure an hour-long run on a whole PC, on Windows too, and a GameCube run with stored states.
6. Done: a PC game starts at a [stored moment](pc-measurements.md#parts-that-start-at-a-stored-moment), with the
   sound that was playing there, instead of playing up to its piece. The stored moments are the jump files that were
   ruled out on 2 January 2027, so this waits for [First, 1](#1-replays-as-she-ruled).
7. Done: the graphics card makes the pictures into what the encoder takes, and an NVIDIA card fetches them for its encoder
   itself, so an export takes [far less of the processor](pc-measurements.md#the-same-video-with-less-of-the-processor).
8. Past the graphics card's encoder, which tops out at 7.5 times for 2560×1440 on Star's card, 10.5 times for 1920×1440 and
   16 times for 1440×1080: smaller pictures, or a second encoder.
9. A graphics card's encoder for those who have Intel's alone, who get x264 now, and a faster x264 setting that makes larger
   files. The launcher tries Intel's already, but the FFmpeg that comes with Podrace is built without it.

[slp2mp4](https://github.com/davisdude/slp2mp4) is a useful reference for resource scheduling, queued work and
timestamps.

## 1.4: make it yours

Free for everyone. Donations go through Ko-fi and unlock nothing.

- **Lightsaber colours,** as a mod with options.
- **Profile pictures** in the circle in place of the character's icon. Podrace sends a player's picture to their partner, with a size
  limit and a switch to hide other people's. In a GameCube room both games need the same pictures in memory, so this probably
  raises `LINK_COMPAT`.
- The run's identifier in the PC runner's own log, which waits for a co-op change. So does taking `PODRACE_PC_SKIP_INTRO`
  out of it, which nothing sets any more.

## 2.0: a new room system

- **Safer room codes.** Four letters are 331,776 codes. A server refuses an address after 10 wrong ones in a minute, but someone with many
  addresses gets 10 from each, `podrace-server` behind a proxy on its own machine limits nobody, and codes for watching live have no
  limit. Longer codes, or the host letting the second player in, would end it.
- **The servers don't check who a restart is for.** The launcher does since #441, but only once it has heard that the
  partner left. If the partner resets, leaves and someone else joins in the moment before the host hears of it, and the
  host's game closes in that same moment, the host's saves go to the new player. It takes a known room code and a few
  hundredths of a second, and gives away a save of the game. Send the partner's id with the saves, the ready and the
  start, have both servers check it, and only restart by itself on a server that does.
- **No 1.x leftovers:** `player_ports` in the player and the flags in `joined`, which 1.0.0 and older servers need.
- **People who host their own room server** have to update it. Say so well before.

## Out of scope

Don't build or propose these.

| What | Why |
|---|---|
| Submitting runs, or a replay in place of a video | Runners submit video proof to speedrun.com like normal (30 December 2026). This also ends the plans for **Copy submission details**, a **Check** button on every recording and stored check results. The checks that replays have stay |
| Skipping or shortening any of the game | It would get Podrace banned from the leaderboards |
| An option that skips the PC game's opening movies | Runs are timed with them, and a button skips them as in the stock game. The one for solo runs that aren't recorded got in the way (1 January 2027) |
| Normal GameCube loads faster than the fastest real Wii | They have to be fair. [Fast loads](../LSW1.md#loads-against-a-real-wii) and PC loads may get quicker |
| Anything LiveSplit does: comparing runs, session statistics, a LiveSplit export, more splits | LiveSplit is the standard |
| Frames in between the game's own | Runners want clean 60 fps |
| A relay that Podrace hosts | The cost. Players can use Tailscale, or a TURN server of their own on GameCube |
| Paid features | Cosmetics are free |
| Any file beside a replay, such as saved states for jumping | A replay is one small file. Saved states of up to 8 GB in all were added without asking, and the size on the Replays page left them out (2 January 2027) |
| Joining a live watch partway through | Watchers join before the first start |
| Downloading mods, or sending them between players | A player adds a file themselves |
| Notes, bookmarks, favourites and side-by-side replays | Not worth the upkeep |
| Videos that export by themselves | A player asks for each one |
| A queue of videos that survives a restart, keeping the parts of a video that failed, remembering where it was saved, and undoing a deleted replay | A long run saves in minutes now, so they aren't worth it. They were planned for 1.3 until 1 January 2027 |
| Targets for particular refresh rates | It already feels right at 165 Hz |
| A leaderboard mode or a version shown on screen | The replay file says it |

**Parked, and only Ellie brings them back:** practice tools beyond today's mods, rejoining after a crash, racing a ghost, a one-page run
report, and reference replays, which wait for a good full run.

## Not placed yet

- Signed Windows builds. SignPath is free for open source, but the project has to be accepted and each signing approved by hand.
- Backups of saves that players can use. Seeing and clearing what Podrace stores is now [First, 7](#7-see-and-clear-what-podrace-keeps).
- macOS and ARM. The builds were taken out in #419 and #427, titled `build` and `refactor`, without a ruling.
- Discs and copies that are refused: GCZ and NKit files, PAL discs, and every PC release but the Japanese 1.0.
- A connection test that uses the game's own link, and a checklist before a run.
- A list of the exact sources (Qt, the submodules at their commits, the build scripts) beside each release.
- Clip marks while watching a replay, and Intel's video encoder.
- Watching a real Wii live on a PC without a capture card: Podrace plays the run from the recorder's data as it arrives. The receiving
  side is written and tested (`receiver.rs` and `stream.rs` in `Launcher/podrace/src/console_replays`), but nothing sends to it yet.

## What a change may do

Podrace PC is for real speedruns, so a change must be felt by runners without changing what they run.

- **Yes:** lower input delay, steadier frames, better presentation, faster recovery from a slow
  frame, less waiting for the partner.
- **Never:** skip or shorten any part of the game, including fades, cutscenes and loading screens.
- **Only as a mod:** anything that changes the game itself, such as the Baby menu. Off unless a
  player turns it on, and listed in the replay.
- **Solo and co-op alike** where possible, so the two don't play differently.

Podrace ships with these differences from the stock game. Ellie ruled on them on 22 December 2026, and
extended the ruling to recorded solo runs on 26 December 2026:

| Difference | Where | Ruling |
|---|---|---|
| The title screen's own movie, for someone who leaves it alone, doesn't play | Co-op, recorded solo runs and replays | Fine |
| Level music and ambience play as output; the simulation still leaves those streams closed | Co-op only | Each PC uses its own Music setting |
| Some loads finish at once instead of in the background | Co-op, recorded solo runs and replays | Fine, even if it makes loads faster: they're near instant on a PC anyway, and SSDs keep improving (27 December 2026). Matching a real console's loads is only for the GameCube version |
| A repaired desync | Co-op only | The run counts, as long as repair is robust and stays a fallback |
| A slow frame never makes one step move things further, so tricks that need lag act differently | Solo and co-op | Stays; no ruling yet. Co-op rollback needs it |
| A stick pushed fully to a corner runs, where stock can drop to a walk. No faster than keys, and players already do it with Steam Input or DS4Windows | Solo and co-op | Stays; no ruling yet |
| 60 fps is held where stock may run slower | Solo and co-op | Stays; no ruling yet |

These were found on 2 January 2027. They ship today, and nobody asked her about them or compared them with the stock game:

| Difference | Where | Ruling |
|---|---|---|
| Who gives way when characters push each other is fixed. Stock reads it from memory that nobody set, which the runner's notes say is the same in every room but for one flag | PC: co-op, recorded solo runs and replays | No ruling yet |
| A sound stream counts as ready at once, so cutscenes and music go on in the step that asked instead of waiting for it. This can only shorten a wait | PC: co-op, recorded solo runs and replays | No ruling yet |
| Space doesn't skip a cutscene, and the game's own dialog for changing buttons never opens | PC: co-op, recorded solo runs and replays | No ruling yet |
| Sines, the camera's tangent and menu timers are worked out by Podrace, so that two computers agree | PC: co-op, recorded solo runs and replays | No ruling yet |
| The whole stick is stretched from a circle to the game's square, so a push in any direction that isn't straight counts for more than in stock, not only in a corner. Under 24% of the way out, the game gets its slowest walk as soon as the stick leaves the player's dead zone | PC: solo and co-op | No ruling yet |
| Two looping sounds from one source both play, and a loop that is fading is taken back | PC: solo and co-op | No ruling yet |
| In the Diner, Qui-Gon and Jedi Master Obi-Wan are passed over as visitors when memory is short, which changes the random picks after it. Shadows, glows and trails past the 100th aren't drawn | PC: solo and co-op | No ruling yet. In the guide |
| Loads are shorter without the game's debug text and settings search | PC: solo and co-op | The ruling of 27 December names co-op, recorded solo runs and replays |
| The wait for the screen is moved, so a heavy scene runs at 57.6 fps where the console has 58.2, measured with the processor slowed to 32% | GameCube: solo and co-op | No ruling yet |
| Each stick and trigger value is sent as the one the game's own clamp turns it into, and X+Y+Start doesn't set the stick's centre again | GameCube: co-op | No ruling yet |
| The recorders read the controllers 19 times a picture instead of 2, on a real console | Wii recordings | No ruling yet |

## What a mod may do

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
