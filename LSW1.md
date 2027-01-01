# Podrace: LSW1 rollback

Rollback netplay for co-op speedruns of **LEGO Star Wars: The Video Game** (GameCube, NTSC-U
`GL5E4F`). Podrace is built on [YG Dolphin](https://github.com/yougame-co/yg-dolphin) (codename
Orca), YouGame's rollback fork of Dolphin. Players have [guides](docs/README.md) of their own.

[ORCA.md](ORCA.md) says how the emulator works and how to test it. This page covers what is particular to
LSW1.

## Why Orca

Orca rewinds the whole emulated console at one instruction in each frame. It feeds each player's
pad in at the SI hardware and re-runs frames without host rendering. Supporting a game needs very
little game knowledge: a disc profile with the frame-boundary address. Player 2 is just a second
controller on port 2, and that is how LSW1 drop-in co-op already works.

## Status

| Step | State |
|---|---|
| Fork based on upstream `main` (YG Dolphin 0.3.110) | done |
| `GL5E4F` disc profile and frame boundary | done |
| Linux `dolphin-emu-nogui` build | done |
| Boot LSW1 in a session (`ORCA_SESSION=1`); two runs give the same hashlog | done |
| Sync test (`YG_SYNCTEST=7`) from boot through the Diner load and fuzzed co-op: 7200 frames, 49,931 re-run frames, 0 RAM mismatches | done |
| Memory card in a session: buy a hint in the Diner, create the file, save to Game 1; sync test from boot through the save (4200 frames, 28,931 re-run frames, 0 RAM mismatches) | done |
| Synced reset button: the press travels with the pad and both machines hold reset on the same frames; after a Diner save the game hot-resets to the title. Sync test across save and reset (3900-4800, 6251 re-run frames, 0 RAM mismatches) | done |
| Sync test into story levels (`lsw1-story.txt`): both players fuzzed through the loads into Negotiations, Invasion of Naboo and Darth Maul, and for 1200 to 2700 frames in each; 60,963 re-run frames, 0 RAM mismatches | done |
| Sync test across an episode-end save and reset (`lsw1-episode-save-reset.txt`): save on Episode I's last status screen, reset there or during the load after it, then load that save in the Diner; 40,593 re-run frames, 0 RAM mismatches | done |
| Two instances over a real link, through the launcher: host, join, start, synced reset, stop | done |
| Our own transport: direct ICE link (libjuice, STUN, optional TURN), signalled by the launcher's room server | done |
| Podrace: the launcher, the room server and the rebranded emulator; Linux and Windows release zips, and a Windows installer (MSI) with GameCube adapter setup | done |
| Co-op runs with two players on different networks | done |
| Room settings the host controls: input delay, Wii or fast loads, dual core, drop-out pause, mods, Gecko codes | done |
| Mods for this game: code that Podrace puts in the game's memory, with room for more than Gecko codes have (see [docs/gc-modding.md](docs/gc-modding.md)) | done |
| Live watching: people who aren't in the run watch it in their own game, from its replay (see [Streaming and watching live](docs/STREAMING.md)) | done |
| Replays: each run saved as one `.podrace` file, with seeking | done |
| Player names over each player, drawn by the game, as the mod Nametags (see "Player names") | done |
| Updates in the launcher: full and emulator-reusing partial updates, hotfixes applied on close | done |
| Shared shader lists between runners, through the room server | done |
| Required PR checks: launcher tests, the Linux emulator and unit tests | done |
| A beta update channel, with stable releases promoted by hand (`Tools/podrace/promote-release.sh`) | done |
| Reconnecting through room and link drops: a dropped seat is held for 120 s and the run resumes | done |
| Desync recovery | the guest takes the host’s game state at a confirmed boundary, and both recordings mark the repair |
| Per-direction link loss and an "Export logs" bundle | done |

## The frame boundary

`Data/Sys/Orca/GL5E4F.ini` sets `FrameHook = 0x80025C0C` (`bl fn_800340E0`). That is in the
game's per-frame swap at `0x80025A70`, which the decomp currently names `NuRndrFootPrints`. That
name is a placeholder: the function signals the render semaphore, flips (`fn_80036D50`), begins the
next frame (`fn_800356FC`), bumps the frame counter at `0x80407D70`, reads the pads
(`fn_800340E0`, `PADRead` into `0x802292C0`) and waits on the semaphore again. Every game loop calls
it once per frame: `game/main.s` (title, menus, the Diner, levels), `levels.s`, `podrace.s`.

The hook sits on the pad read, not after the semaphore wait (`0x80025C20`, until Podrace 0.1.0), so
the pads the hook relatches (SI relatch, ORCA.md "Input latency") are read on this frame. At the old
spot the game read them a frame later.

**Loading screens.** The disc loader (`nucore/ngc/nufile_ngc_1.s`) draws loading frames by calling
the flip functions directly, not through the swap. No frame boundary fires during a load, so no
rollback or input happens there either. Both machines load the same data from the same disc
timings, so this should stay in sync. The sync test has to prove that.

The loader's file close (`fn_80009C00`) doesn't close a file itself on the main thread
(`lbl_80407F70`). It hands the handle to a helper thread (`fn_8000A724`, priority 20, below the
main thread's) and loops `OSReport`, the reset poll and `VIWaitForRetrace` until the helper has run
`DVDClose`, so each file loaded costs up to a field (16.7 ms). Every load path closes this way:
`NuFileClose`, `NuFileLoadBuffer`, `NuDatFileLoadBuffer` and `NuDatOpenEx`. `NuDatFileLoadBuffer`'s
sector read path (`NuDatFileLoadBufferLsn`), which skips the open and close, is gated on
`lbl_80407A54`, and the only write to it (`NuInitHardware`, `0x800393F8`) stores 0.

The loader also reads every file 4 KB at a time through a bounce buffer (`fn_80009E94`) and spins on
`DVDGetDriveStatus` until each piece is in (`fn_80009D40`), so getting into the Diner takes 4,139 read
commands for 16.7 MB. The config parsers search every line for every keyword with `NuStrIStr`, which
called `NuToUpper` twice for each character it compared.

**Fast loads** turns off Emulate Disc Speed and adds `Data/Sys/Orca/GL5E4F.fastloads.patches`,
which makes the main thread call `DVDClose` directly (`0x80009CB0`, `bne` to `b`), as other
threads do. That changes emulation, so both players need Fast loads on (the room setting does it).
In a solo run with Fast loads, 100 ms of emulated time without a boundary lets the throttle go,
muted, until the next boundary (`Rollback::IsFastLoad`). A chapter's opening crawl calls the frame
hook every frame while its background loader (`fn_800CA388`) runs, so in a live solo Fast loads run
host pacing is also bypassed while confirmed chapter crawl loading is active
(`Orca::Lsw1::InChapterLoad`: `0x804093E4 == 0` with an active loader queue before Start is
accepted), resetting throttle and presentation pacing as soon as loading finishes. Link runs, normal
runs and replay playback keep normal pacing there.

Turning off Emulate Disc Speed still left each read command 600 us, which with 4 KB reads was most
of a load. Since `LINK_COMPAT` 112, with Fast loads (`PODRACE_FAST_LOADS=1`,
`Orca::FastLoads`) a command takes 20 us and data comes at 128 MiB/s, and
`GL5E4F.quickloads.patches` puts a quicker `NuStrIStr` in the old one's place. Without Fast loads
that change does nothing.

Since `LINK_COMPAT` 155, Fast loads have a third file.
`GL5E4F.quietloads.patches` returns at once from the Nu debug log (`fn_80009748` and `OSReport`),
which ran on every file open because its filter string is empty, and puts a quicker `NuStrICmp` in
the old one's place. The replacement folds the same letters as `NuToUpper`, compares them as signed
bytes, and still returns `-1`, `0` or `1`.
Without Fast loads that change does nothing. Boundaries during which the loader thread was busy
(`0x804093E4` clear), measured on 2026-12-28:

| Level | Fast loads before | Quiet loads |
|---|---:|---:|
| Negotiations | 7 | 5 |
| Jedi Battle | 18 | 11 |
| Chancellor in Peril | 13 | 8 |
| Count Dooku | 9 | 6 |

The earlier crawl-to-Start table stays as it was for the quick-loads change:

| From the Diner to level | Standard | Fast loads before | Now |
|---|---:|---:|---:|
| 1, Negotiations | 166 | 29 | 8 |
| 14, Escape from Naboo | 238 | 113 | 20 |
| 34 then 62 | - | 133 | 20 |
| 47 then 88 | - | 88 | 18 |
| 100 then 106 | - | 117 | 20 |

The stop with no boundaries before the title, while the characters are set up, went from 1,228 to
271 ms. Measure loads with `YG_LOADTIME=1` and `YG_WATCH=80408E80`, and find what they spend their
time on with `YG_GUESTPROF` and `Tools/orca/guest-profile.py`.

### Loads against a real Wii

Normal loads (Fast loads off) use a drive measured on two real Wiis, since `LINK_COMPAT` 120. They
aim at coolestto's Wii, the fastest one confirmed to play from disc, and no load is faster than the
fastest time in its 8 filmed runs. Over the 17 levels Podrace takes 2592 frames, against 2536 to 2577
in those runs (the medians add up to 2559.5). Measured on 2026-12-26 with
`Tools/podrace/load-times.py`.

**Music counts.** With the game's own Music option on, each crawl also reads its fanfare
(`Titles.gcm`) from the disc, and the drive goes back and forth between it and the level. That costs a
Wii about 10 s over the 17 loads. With it off (`lbl_803E02A1`) the crawl never starts the music. Of the
filmed runs only an older one of Zulice's has it on: the fanfare plays 18 times in it, and no more
than 4 times in the run checked from each other player, never at coolestto's crawls. So compare with
the same setting. The table before `LINK_COMPAT` 120 compared
Podrace with music on with Wiis with it off, and hid that Podrace with it off was about 5 s a run
faster than coolestto.

A load runs from the first frame of a level's crawl to the first frame Start can skip it, which is
the frame "Please press START to begin" appears. The numbers are frames. Podrace's come from runs of
the record route with each level change moved by 0 to 14 frames (seven runs with music off, two with it
on). "Before" is `LINK_COMPAT` 119 with music off.

| Load | coolestto | Median | Before | Podrace | Difference before | Difference | Podrace, music on | Zulice, music on |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Negotiations | 157-163 | 160.5 | 138 | 161 | -22.5 | +0.5 | 208 | 206 |
| Invasion of Naboo | 160-174 | 166.5 | 140 | 169 | -26.5 | +2.5 | 217 | 214 |
| Battle over Coruscant | 57-60 | 58 | 49 | 58 | -9 | +0 | 82 | 85 |
| Chancellor in Peril | 224-234 | 231 | 202 | 226 | -29 | -5 | 283 | 283 |
| General Grievous | 87-92 | 89 | 80 | 88 | -9 | -1 | 125 | 128 |
| Defense of Kashyyyk | 99-105 | 102 | 87 | 102 | -15 | +0 | 139 | 143 |
| Ruin of the Jedi | 100-113 | 106.5 | 94 | 109 | -12.5 | +2.5 | 146 | 150 |
| Darth Vader | 91-98 | 93.5 | 85.5 | 93 | -8 | -0.5 | 130 | 129 |
| Discovery on Kamino | 145-152 | 147.5 | 131 | 147-148 | -16.5 | -0.5 | 194 | 192 |
| Droid Factory | 166-176 | 169 | 152 | 175 | -17 | +6 | 219 | 218 |
| Jedi Battle | 265-276 | 271.5 | 249 | 275 | -22.5 | +3.5 | 330 | 338 |
| Gunship Cavalry | 64-67 | 65 | 55 | 67 | -10 | +2 | 67 | 109 |
| Count Dooku | 166-180 | 168.5 | 149 | 175 | -19.5 | +6.5 | 221 | 231 |
| Escape from Naboo | 187-195 | 191.5 | 167 | 195 | -24.5 | +3.5 | 242 | 236 |
| Mos Espa Pod Race | 144-150 | 146.5 | 125 | 149 | -21.5 | +2.5 | 192.5 | 187 |
| Retake Theed Palace | 214-226 | 219.5 | 194 | 224 | -25.5 | +4.5 | 280 | 285 |
| Darth Maul | 172-175 | 173.5 | 152 | 179 | -21.5 | +5.5 | 230 | 227 |

The average difference from coolestto's median went from 18.2 frames to 2.7. A video is good to 1
frame, and the same load varies by about 7 frames between coolestto's own runs. Podrace's hardly vary,
because its seeks always wait the average time for the disc to turn.

**The drive.** [Tools/podrace/disc-timer](Tools/podrace/disc-timer/README.md) timed the game's reads
one by one on Ellie's and Zulice's Wiis. The two agree, and `DVDInterface::ScheduleLsw1Reads` is what
they do, the same for every level:

- A command takes 0.3 ms, plus 0.06 ms for each KB, plus 0.25 ms if it isn't on whole sectors.
- The disc turns at a GameCube drive's speed (0.92 of Dolphin's figures for it), not a Wii disc's.
- The drive keeps reading by itself, up to 16 blocks of 32 KB past the last one asked for, and keeps
  the block before it. A read a little further on waits for the disc or seeks, whichever is sooner.
- A seek takes 42 ms, and 5 ms more for each doubling of its distance beyond 4 MiB.

Nothing in it was fitted to a level. With 41 ms seeks, which fit the two timed Wiis best, the model
already gives coolestto's loads to within 3 frames on average, so that Wii's drive is no faster than
theirs. The extra 1 ms keeps Chancellor in Peril from beating the fastest filmed time. The music on
column follows from the same numbers.

**Checked again on 2026-12-27** with the released 0.8.48 (`LINK_COMPAT` 141): three runs of the route gave
the same 2592 frames, load for load. That is 0.44 s slower than the median of coolestto's 8 runs, whose
own totals spread over 0.68 s. The closest loads are Battle over Coruscant and General Grievous, 1 frame
over the fastest time, which is as fine as a video can show. Over the 15 loads every filmed run shares,
Podrace is 0.35 s slower than coolestto's median run and 0.23 to 1.57 s faster than the other five players.
Disc timers on three Wiis with music off, which don't run the game, give 2525 to 2545 frames.

**The Diner and rooms.** `podrace.dol` recordings from Ellie's Wii, music off, against the same loads in
Podrace. The numbers are frames, from the game's own retrace count (`0x8040A3F0`) in Podrace. "Reads"
says whether both read the same data, to within one read. Leaving a level from the pause menu took the Wii 291 and
314 frames; a scripted jump skips part of that, so it has no Podrace figure.

| Load | Wii | Samples | Podrace | Reads |
|---|---:|---:|---:|---|
| Title to Diner | 306-312 | 9 | 313-316 | same |
| Finished chapter to Diner | 251 | 1 | 283 | Podrace 62 more |
| Negotiations, opening to first room | 4 | 3 | 4 | same |
| Negotiations, first room to second | 15 | 3 | 14 | same |
| Invasion of Naboo, opening to first room | 16 | 1 | 11 | same |
| Background load after Negotiations' opening | 186-190 | 3 | 151 | same |
| Background load in its second room | 103 | 3 | 119 | same |
| Background load after Coruscant's crawl | 175 | 1 | 175 | same |
| Background load after Naboo's crawl | 60, then 137 | 1 | 55, then 136 | same |

A background load runs while the game does, so its length only shows if a player reaches the door before
it ends, as in a wrong warp. Why the first one is 36 frames shorter in Podrace isn't known: the drive gets
the same reads, so check the time the loader waits for the CPU, and what the recorder itself costs.

**Still off.** Droid Factory, Count Dooku and Darth Maul are 5 to 7 frames slow and Chancellor in
Peril is 5 fast against the medians. Gunship Cavalry takes 67 frames with music on or off, where Zulice's
took 109 with it on; why isn't known. No recording reaches Chancellor in Peril, so its wrong warps haven't
been compared. On the Wii, two doors taken in Negotiations while the next room was still loading took 50
and 55 frames; Podrace has no run of the same moves to compare. coolestto's own Diner and room loads
haven't been timed. A full recorded Wii run would settle most of this.

The only movie player (`fn_8010CA18`, called from `main.s` and `levels.s`) is patched to return in
every session (`GL5E4F.patches`), so no movie plays without boundaries.

**To verify:** that the hook fires exactly once per displayed frame in each loop, and that the sync
test passes across a level load. If it fails, try the main loop's own end in `game/main.s` (the
loop that reads the pending level, `0x804093B0`), as Brawl's profile does.

### Another way of running the disc

A runner starts the game from the Disc Channel, and `podrace.dol` starts it from Swiss. Before Podrace takes up any
other way of starting the disc on a Wii, its loads have to be no faster than these. A replay that matches every sample
doesn't show that, since it says nothing about time. `load-times.py compare` does, against Wii runs that are already
timed. They are the reference, and no more of them are needed: the 13 filmed runs above, the disc timers on three Wiis
and Ellie's `podrace.dol` recordings.

```sh
python3 Tools/podrace/load-times.py compare --reference Tools/podrace/wii-loads/coolestto-*.json   # what they vary by
python3 Tools/podrace/load-times.py compare --reference Tools/podrace/wii-loads/coolestto-*.json \
    --candidate new1.json new2.json --names "the Disc Channel" "the new way"
```

The files are what `footage` and `console` write. `Tools/podrace/wii-loads/` keeps coolestto's eight filmed runs from
the Disc Channel and Ellie's five recordings from Swiss. For it to mean anything:

- The reference is one console's runs, as consoles differ more than runs do. coolestto's eight are the ones to match.
- Both sides are timed the same way. A video puts a load's ends a little elsewhere than a recording does, so a video
  against a recording is "can't tell".
- The game's Music option is the same in both, and so is the route, since a load depends on where the drive last read.

**What it says.**

- **A load** is the same when the middle of the new runs is within what the reference runs of that load vary by, plus a
  frame for a video. One run with an odd load hardly moves the middle, and is counted under "Outside it".
- **A run** is the sum of the loads that every run has, against what that sum varies by between reference runs. A gain
  of a few frames in every load hides in what one load varies by and shows here. coolestto's eight sums differ by 41
  frames (0.7 s), so a smaller gain than that over a run can't be seen this way.
- **The verdict** is "faster", "slower" or "different" if any load or the sum says so. It is "can't tell" with under
  three reference runs or with no sum.
- **A recording against video** can't be matched, since their loads end in different places. A load counts only when
  it is more than a frame under the fastest time filmed, which is the rule Podrace's own loads keep. Without one the
  verdict is "no faster".
- **Two recordings that count their DVD requests** also compare every time the disc queue was busy for 100 requests
  or more: the start of the game, the title screen, the Diner and each level. The same requests for the same bytes are
  the same work, whoever played, and each start of the game counts by itself, so every recording adds to what is
  known without a level being played. Five reference times make a verdict. One time outside them doesn't make a
  difference; all of them on one side do, when there are enough that chance doesn't explain it or they are further out
  than the reference times are apart. These count for the verdict, as does their sum over a start.

**One command for a new way.** `verify` times recordings made the new way and compares them with both sets:

```sh
python3 Tools/podrace/load-times.py verify RUN.podrace [MORE.podrace ...]
```

It ends with an error if either comparison says "faster" or "different". Against Ellie's recordings from Swiss it
covers the start of the game, the title screen and the Diner, which every recording has. Swiss starts differ by 11
frames over those 545, so one start shows a difference of 5% or more and three starts one of about 3%; a smaller one
takes more starts on both sides. Level loads have one to three Swiss times each, too few for a verdict except in
Negotiations, so they are held to coolestto's fastest instead.

With `--paired`, the nth file of each list were made one after the other on one Wii, and each pair's difference counts
instead. Then a sum that is faster in nearly every pair counts too: six pairs that all go one way are the fewest that
chance doesn't explain (1 in 32). The loads of one run don't count one by one for this, as a warm drive can move them
all together.

Two `console` results also list the rooms that both went through and each load's DVD requests and bytes. A room's time
runs from the game asking for it to having it, so the player's way through the door is in it, and rooms don't count for
the verdict.

**Swiss against the Disc Channel.** Ellie's recordings from Swiss have four level loads with music off: Negotiations
in 160 and 166 frames, Battle over Coruscant in 62 and Invasion of Naboo in 174. coolestto's filmed runs from the Disc
Channel take 157 to 163, 57 to 60 and 160 to 174. None is faster than his fastest. It is another console, and a
recording against video, so it says no more than that.

**The load test.** Podrace for Wii can play the record route's 17 level loads by itself
([load-test.h](Tools/podrace/dol/load-test.h), the script of `load-times.py podrace`), in passes that each hold disc reads
back by other shares. `load-times.py fit TEST.podrace` says what each share does to every load and piece of disc work, how
much passes with the same shares differ, and which shares come closest to the Disc Channel runs and the same Wii's Swiss
ones without any load under its fastest time. `Tools/podrace/dol/test-loads.py` plays the script in the emulator and checks
that every level loads. Its loads ask for the same reads and bytes as those in Ellie's recordings, for the three that are
in both.

**What it can't show.** Rooms and the Diner from video. The time of a whole run, since the play differs: the sum of
the loads stands for it. Whether the game runs at the same speed between loads. And nothing about a way of starting the
disc before runs of it exist.

## Player names

The names over the players are drawn by the game itself, by the mod
[`Launcher/gc/mods/nametags`](Launcher/gc/mods/nametags). The HUD pass (`fn_800D8038`) calls it in
place of `fn_800D5EC8`, which projects the game's floating text and portrait bubbles. It runs that
call, then draws each name with the game's text renderer (`fn_8007AC80`): in the game's font, under
its HUD, in the picture the game made, at the game's frame rate. There is no host overlay, so there
is nothing to latch to the picture, and a name can't lag or judder behind its player.

Podrace writes the names into a block at `0x8010CAF0` at each frame boundary (`Lsw1::WriteNametags`,
from the session's frame callback and rollback's re-run frames), and mods read them there through
`mod_player_name`. Both peers and replays therefore draw the same names from the same RAM, and the
easing state is in the mod's memory, which rolls back with everything else. As with every GameCube
mod, the host's choice applies to both players and is kept in the replay. Names are cut to 24
characters, and characters the game's font lacks are spelled with ones it has (`Lsw1::Shown`).

**Where a name goes.** Over the head, from the character's own model extents (as the camera's
aim, `fn_800ACAF8`, adds them), so a tall model or Yoda gets its name just over its head. While
the game shows a player's portrait bubble (a swap, a respawn, a character change, blinking for two
seconds), the name moves above the bubble instead. A name's size follows the camera's distance on
the curve the game sizes its bubbles with, held to 0.75 to 1.25 of the usual size, and is in the
seat's HUD colour (P1 blue, P2 green).

**How it moves.** The anchor is the player's position in the frame being drawn, never smoothed.
Only the changes the game makes in one frame ease, with time constants rather than per-frame steps:
the hop between the head and the bubble, the size, and the lift that stacks two overlapping names.
Overlapping names keep their order until they are clearly apart, and a name over a bubble goes on
top. A name fades in when a player joins, fades toward the picture's edges, disappears when its
player is off the picture, and dims to 15% over the portraits, hearts and stud count. Nothing is
drawn while the HUD is hidden or sliding in (loads, level intros, cutscenes, demo mode) or with a
menu open.

Flag `0x4000` of the level info's second word marks hub levels such as the Diner (`main.c` and
`cut.c` test it); it doesn't hide the HUD. `fn_8007AC80` measures its text before skipping text off
the picture, and its height comes back negative because the font's scale flips y. Flag `0x4` puts
the text's bottom at y.

## Input latency

Two changes, both in the compatibility key, take the time from a press to the copy that shows it
from 32.3 ms to 4.6 ms (median, emulated time, the Diner; the input delay comes on top):

- **The hook on the pad read** (above): the game acts on a press one frame sooner, 32.3 to 15.6 ms.
  A RAM diff of a jump confirms it: game state now changes on the press's own frame.
- **V-sync move** (`Data/Sys/Orca/GL5E4F.patches`): the flip (`fn_80036D50`) waited
  for a retrace before its `GXCopyDisp`. It now waits at its end instead, so each frame is copied as
  soon as it is drawn: 15.6 to 4.6 ms (4.2-15.6). The game still times its steps by the retraces
  counted between flips (`0x8040A3F0`), and the intro movie's own 30 Hz wait (`0x80036F98`) is
  untouched.

The moved wait keeps the old one's rule: it waits only when no retrace has passed since the last
wait, so a frame that runs late is shown at once rather than held to the next retrace, and a heavy
level that runs a little under 60 fps stays there instead of dropping to 30. The flip keeps the
count after its wait in `0x80407F64`, which only the flip reads (as its once-only flag for
`GXSetDrawSyncCallback`; the count is never 0 once it has run). Releases before LINK_COMPAT 2
always waited.

Frame rates in the Diner with the GameCube's CPU underclocked to make it heavy (fps over 1200
frames after the load):

| CPU clock | Original game | Always wait (0.1.5) | Moved wait (now) |
| --------- | ------------- | ------------------- | ---------------- |
| 100%      | 60.0          | 60.0                | 60.0             |
| 32%       | 58.2          | 36.1                | 57.6             |
| 28%       | 51.7          | 33.2                | 50.8             |
| 20%       | 39.7          | -                   | 39.7             |

At full speed every frame takes one retrace, as before, and boot and the Diner load run as they
did. The sync test (fuzzed co-op, 7200 frames) passes.

**To verify:** press to glass on a real screen, a heavy story level on real hardware speeds, and a
run over a real link.

- **Audio (host only):** Sessions replace Dolphin's unregulated 80 ms mixer buffer with
  `AudioCommon::SessionAudioBuffer` (24 ms floor, raised automatically to `callback_ms + 18 ms`
  for larger host callbacks — 28 ms at Windows WASAPI's 480-frame / 10 ms period — with <= 0.4%
  rate control and 48 ms overflow headroom). Solo grows up to 56 ms on repeated host underflows;
  co-op also grows on rollback pressure/underflows; both shrink at 2 ms/s with probation hold
  backoff (6 s -> 12 s -> ... -> 120 s) so a smaller size that just failed doesn't cycle.
  `CoreTiming`'s Rush Frame Presentation throttle-skip limit stays decoupled at 40 ms. Stereo
  `CubebStream` drops its 512-frame floor to 256 frames (exact 480-frame / 10 ms default period
  on Windows WASAPI) and caps Linux PulseAudio/PipeWire at 8 ms (384 frames) instead of
  `cubeb_pulse`'s 25 ms (1200 frames). On a Linux PipeWire null sink (1024-sample / 21.3 ms
  graph quantum, load 4.4-9.9, 60 s runs, active gameplay after Diner load):
  - Solo (2 runs each): total host delay dropped from 50.8 / 56.6 ms (mixer 24.3 / 30.1 ms,
    output 26.4 / 26.5 ms) to 39.2 / 39.2 ms (mixer 17.9 / 18.0 ms, output 21.3 / 21.2 ms),
    with 0.0 / 0.0 active underflows/min (boot/startup: 2 / 2 vs 7 / 2 before). With Windows-sized
    480-frame (10 ms) callbacks (2 runs, 28 ms effective floor): 0.0 / 0.0 active underflows/min
    (vs 1.74/min at a raw 20 ms floor).
  - Co-op 20 ms RTT (2 runs): total host delay dropped from 59.2 ms (mixer 35.3 ms) to 46.4 /
    46.4 ms (mixer 22.6 / 22.6 ms), 0.0 / 0.0 active underflows/min.
  - Co-op 112 ms RTT / 3% loss: total host delay dropped from 70.6 ms (mixer 46.7 ms, 1.72
    underflows/min) to 48.2 ms (mixer 24.4 ms, target grew to 36 ms and shrank back, 0.0 active
    underflows/min). Overflows, fadeouts and per-frame RAM diffs were 0 across all runs.

### Rush Frame Presentation

The press-to-copy time above is emulated time. With Dolphin's throttle, which sleeps at each event
so emulated time keeps up with wall time, it also took that long on the wall clock (4.6 ms in the
Diner, more in heavy levels). Runs force Rush Frame Presentation on, and it is Podrace Dolphin's
default: the throttle sleeps once after each present (at the flip's retrace wait, just before the
pad read) and the frame then runs from the pad read to its XFB copy at host speed. Host-side only:
emulated time and the lobby key don't change, and how far it may run ahead is capped at half the
audio buffer (40 ms). Time sync, rollback re-runs and Smooth Early Presentation pace from the
throttle reference, which it leaves alone; the pacer follows the earlier arrivals within about 50
frames. Not yet measured press to glass.

### Fewer rollbacks: pads sent as the game reads them

The game reads its pads through the SDK's `PADClamp` (`fn_800340E0` calls `PADRead`, then
`PADClamp` on the same buffer, `gInputState` at `0x802292C0`), which zeroes each stick axis within
15 of centre and each trigger at 30 or under, and pulls the sticks in to an octagon. A partner's
prediction repeats this player's last pad, so a resting stick wobbling by one, a brushed trigger or
a stick pushed along its rim was a rollback the game never saw. Each player now sends every analog
value at the one value the clamp turns into the same result (`Orca/Games/Lsw1/PadClamp.h`,
`Rollback.cpp` `SentPad`), and X+Y+Start no longer recalibrates the stick in a session.

- `PadClampTest` checks every stick pair and trigger value: the clamp reads the sent pad exactly as
  the pad it came from.
- In two recorded runs played to a simulated partner 6-9 frames away, rollbacks fell from 539 to 343
  and from 553 to 233, and re-run frames by the same share.
- Played with rounded pads, a recording's run keeps its game state: at frame 3400 MEM2 matches and
  MEM1 differs only in the SDK's raw SI buffer, thread stacks and a few timer values a few ticks
  apart (the clamp's other path takes a few more cycles). So its checksums no longer match the
  recording made with the raw pads, and replays and the link run the pads as sent.
- A two-machine link run over fuzzed co-op ends with the same RAM on both.

### Early corrections: rollbacks run in the time a frame would sleep

A frame of a link run is a few milliseconds of work and then the throttle's sleep, to the pad read.
The partner's packets were only looked at after that sleep. One that proved a guess wrong started
its rollback there, and the re-run came on top of the next frame: 3 frames of the Diner, or of a
heavier level, are 8 to 20 ms, so the picture stopped for a frame.

The frame boundary now does the sleeping (`HoldForSample` in `Rollback/LinkMatch.cpp`,
`CoreTimingManager::LeaveSleepToBoundary`). It waits on the network until the frame is due, and
starts the rollback as soon as the packet is in (`Session::CorrectEarly`), in time the machine would
have slept.

- The local pad is still read when the frame is due. If a re-run is still going then, the pad is
  read and sent at that re-run's next boundary (`Session::SampleInRerun`), so the partner doesn't
  get it a whole re-run late.
- If a re-run ends late and another wrong guess has turned up meanwhile, the new frame is shown
  first and corrected at the next boundary (`Session::ShowFrameFirst`), so a stick that never rests
  doesn't chain re-runs with no picture between them.
- The boundary goes by its own emulated time, not the throttle's last target: it drifts across the
  throttle's points, and a frame can have two of them or none.
- It is off while a player is parked or catching up, where nothing is guessed.

Host timing only: the same inputs give the same RAM with it on or off. `ORCA_LINK_EARLY=0` turns it
off, to compare. Pictures more than 25 ms after the one before, both players together, on a
Ryzen 7 3700X (Null backend, linked with `Tools/podrace/rollback-benchmark.py`):

| Scene and link | Pictures | Before | Now |
|---|---:|---:|---:|
| Diner, 28 ms hold, 10 ms jitter, 3% loss | 2,300 | 286 | 2 |
| Level 20, same link | 825 | 14 | 0 |
| Level 73 (heavy), same link | 1,305 | 123 | 13 |
| Level 73, both games on one CPU core | 1,305 | 157 | 87 |
| Level 73, 45 ms hold, 20 ms jitter, 10% loss | 1,305 | 160 | 150 |
| Level 101, sticks that never rest | 1,300 | 256 | 47 |

On the bad link the re-runs are too long to fit in the sleep, but shorter stops remain: over 33 ms
went from 150 to 97. With no delay on the link nothing is guessed, and nothing changes.

A re-run frame costs 2.3 to 3.1 ms in the Diner and 4.5 to 6.6 ms in the heaviest levels (53, 55,
73, 101), all of it spread thin over game code and the emulator. To measure pacing, use the run
profile's `shown_us` (`Orca/RunProfile.h`), the time between two new pictures. The time between two
boundaries (`wall_us`) also jumps when a boundary drifts past the throttle's sleep, which no player
sees. Don't time Vulkan with `-p headless`: it never presents, so the GPU gets no work submitted and
the CPU stalls on full vertex buffers.

### Late corrections raise the Auto delay

A re-run can't be made much cheaper (below), so on a bad link the way to fewer stops is fewer frames
to re-run, and each frame of input delay is one less. The Auto delay used to go up only for stalls
and slow links, so it sat at 2 while the picture kept stopping.

- Each game counts corrections that ended over a frame late (> 33.3 ms between pictures) and
  tight corrections over half a frame late (> 25 ms, `Packet::tight_overruns`), plus what a frame
  less or more delay would have done (`Session::OnCorrected`). It sends the totals to its partner,
  whose delay is the one that helps.
- **Starting at 1 on good links:** `DirectLink` sends three quick 25 ms keepalives once ICE
  connects (overlapping boot, 0 ms added wait at frame 0 in tests). With Auto (`ORCA_LINK_DELAY=0`),
  `Session` starts directly at **1 frame** when the initial direct RTT is cleanly under 75 ms
  (<= 67 ms with +/- 8 ms hysteresis), at **2** for moderate links, and higher on slow links.
  When starting at 2, Auto steps down to 1 only after settling and 10 clean post-settle seconds
  where delay 1 would keep > 25 ms corrections to at most 1 of 10 s.
- **Rising before players see stops:** At delay 1, Auto rises back to 2 if direct RTT exceeds
  83 ms, if > 25 ms corrections that delay 2 would avoid occur in 3 of 10 s, or if full > 33.3 ms
  stops occur in 2 of 10 s. Above 2, the partner adds a frame once full stops would be prevented
  in 6 of the last 10 seconds, up to 4 frames total (`LINK_CORRECTION_DELAY`). The first 10
  seconds, hitches, and desync-repair holds don't count; repair restores clear prior history.
- It comes back down when a frame less stays clean (at most 2 of 10 s for > 33.3 ms stops above 2;
  at most 1 of 10 s for > 25 ms hitches for 2 -> 1). One undone within a minute doubles the quiet
  run the next needs.
- A delay the players picked never moves. The log has each change and why.

On heavy Level 73 (1,353-1,357 pictures per seat, load 3.7-5.8), fixed delay 1 matched delay 2's
steadiness at 20 ms RTT (7 vs 8 pictures > 25 ms across both seats, 0 missed corrections) and
60 ms RTT / 1% loss (8 vs 7 > 25 ms, 0 missed corrections), while 112 ms RTT / 3% loss jumped to
20 pictures > 25 ms (so Auto stays at 2 there). In Diner co-op runs (1,804-1,805 pictures/seat),
Auto started at 1 with 0 ms wait on 20 ms and 60 ms RTT links (0 missed corrections, 0 pictures
> 33 ms on 60 ms RTT) and started and held at 2 on 112 ms RTT.

Two linked games for 47 seconds, both players together, about 5,700 pictures a run (Null backend, a
Ryzen 7 3700X also busy with other work). Old and new ran side by side:

| Scene and link | Over 25 ms: before | Now | Over 33 ms: before | Now |
|---|---:|---:|---:|---:|
| Level 73, 45 ms hold, 20 ms jitter, 10% loss | 694 | 583 | 592 | 297 |
| The same again, CPU cores swapped | 689 | 418 | 515 | 157 |
| Level 101, same link | 396 | 277 | 105 | 77 |
| Level 73, 28 ms hold, 10 ms jitter, 3% loss | 283 | 206 | 10 | 16 |
| Level 73, 15 ms hold, 3 ms jitter, 1% loss | 0 | 4 | 0 | 3 |

These include the 10 to 20 seconds before the delay goes up. On the last link it never moved from 2.

What a re-run costs is 63% game code and 37% emulator, spread thin. Turning off exact NaN and FMA
handling saves 4 to 6%, and dual core nothing. Skipping the level draw in all but the last re-run
frame saves about 45%, but leaves RAM different after it every time, so it would desync.

## First-run shaders and JIT warm-up

The GL5E4F pipeline UID seeds in `Data/Sys/Orca/ShaderUIDs` were recorded from a solo run
through startup and the Diner. A session uses them to populate a missing or incompatible
local UID cache, then compiles through the usual startup shader wait on the player's backend.
The seeds describe GX pipelines and EFB copies. To refresh them after a cache format change,
run the route again with a fresh user directory and collect the two GL5E4F UID files from
`Cache/`.

`Data/Sys/Orca/GL5E4F.jitwarm` seeds JIT warm-up (`Orca/JitWarm.cpp`) for cold starts: because
LSW1's DOL code is already in MEM1 from boot, sessions precompile the recorded PowerPC blocks
paced across the opening frames (~8 ms/frame) and reserve JIT tables up front, eliminating cold
JIT compile spikes entering the Diner and levels.

## Rollback snapshot slimming (GameCube)

Unlike Wii games (where ARAM is MEM2 and FakeVMEM is absent), GameCube sessions allocate
32 MB of FakeVMEM, 16 MB of ARAM, a 2 MB FIFO ring buffer, and (for LSW1) a 512 KB session
memory card. Ring snapshots keep all four out of full per-frame copies:

- **FakeVMEM (32 MB):** tracked copy-on-write alongside MEM1 in `Rollback::Cow` (excluded from
  `RamChecksum`), costing 0 bytes/frame while untouched.
- **ARAM (16 MB):** tracked via a software `Rollback::UndoLog` hooked on `DSPManager::Do_ARAM_DMA`
  and `DSPManager::WriteARAM`.
- **GPU FIFO (2 MB):** only the live `[read_ptr, write_ptr)` bytes are serialized in rollback
  snapshots.
- **Session memory card (512 KB):** content-hash-keyed snapshots in `MemoryCard::DoState`, copying
  0 bytes on frames that do not write to the card.
- **Rollback JIT invalidation:** uses `ValidBlockBitSet::AnyIn4KPage` to skip pure data pages and
  invalidates only changed 32-byte code lines on mixed code+data pages.

## What a session forces

These are forced in every session (`Source/Core/Core/Orca/Profile.cpp`). Each may matter for LSW1:

- **Memory card.** The card slots are off by default. The LSW1 profile sets `MemoryCard = A`:
  slot A gets a 59-block card, blank or with the host's saves, that is built in memory the same way on both machines
  (formatted with the session's pinned RTC), never touches the player's own cards, and is saved
  in every rollback snapshot.
- **Wii disc timing on the GameCube disc** by default, with a pinned RTC on both machines.
  **Fast loads** can be enabled for a room or solo run to skip emulated disc delays and the
  loader's wait after each file (see "Loading screens").
- **EFB and XFB copies stay on the GPU.** If LSW1 reads an EFB copy back into RAM for game logic,
  that would desync. Nothing suggests it does; the sync test will show it.
- **Two GameCube pads** by default; four ports online.

## Running

```sh
cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DENABLE_QT=OFF -DENABLE_NOGUI=ON
ninja -C build dolphin-emu-nogui

# Headless sync test from boot to fuzzed co-op in the Diner (bring your own disc).
ORCA_SESSION=1 YG_INPUT=Tools/orca/inputs/lsw1-diner-coop.txt \
  YG_SYNCTEST=7 YG_SYNCTEST_FROM=60 YG_EXIT_AFTER=7200 \
  build/Binaries/dolphin-emu-nogui -p headless -u /tmp/lsw1-user -v Null \
  -C "Dolphin.DSP.Backend=No Audio Output" -C Logger.Logs.ROLLBACK=True \
  -C Logger.Options.Verbosity=2 -e "<LEGO Star Wars (USA)>.rvz"
```

## Requirements from the runners

- **Saving to the memory card mid-run**, and the **reset button**: runners save, then reset on the
  status screen of an episode's last level to skip that episode's ending cutscenes. Upstream turns
  off both in a session (EXI slots empty; `ProcessorInterfaceManager::ResetButton_Tap` drops the
  press), because each would reach one player's game only.
- **Reset.** LSW1 polls the reset button from a periodic OS alarm (`fn_800385D4`, set up by
  `fn_80038538` through `OSGetResetButtonState`). The per-frame flip (`fn_80038210`) then blacks
  out the screen, stops audio and calls `OSResetSystem`. The button is a PI register bit, so a press
  that both machines apply at the same frame boundary, as part of the synced inputs, stays
  deterministic.
- **Memory card.** A session card has to start identical on both machines and be part of every
  snapshot. Dolphin's `CEXIMemoryCard::DoState` stores card contents only while a movie plays,
  and a newly created card is formatted with the host's local time.

## Saving in the Diner

The GameCube version has no autosave. When the shop closes after a purchase, the game opens the
save menu: on a blank card it offers to create the file, then asks for a slot and a confirmation.
Script route (`Tools/orca/inputs/lsw1-diner-save.txt`): poke 100 studs into `gTotalStudsBalance`
(`0x803E049C`), walk into the floor rectangle in front of the shop, open Hints, move right three
times to a locked hint and buy it (20 studs), leave with **Y** (Back), then UP and A to create the
file, A for Game 1, UP and A to confirm. The game's card state (`0x8040A434`) goes 9 (create), 13
(write), 15 (set status) and back to 11 (idle).

Harness script lines added for this: `poke <frame> <address> <value>` writes a RAM word, and
`peek <from> <to> <address>` logs a RAM word whenever it changes.

## Synced reset

In a session, pressing reset (Dolphin's Reset hotkey or menu item)
does not touch the console directly. For the next half second this player's pad carries
`PAD_SYNCED_RESET` (`0x4000`, `PadCodec.h`), a bit outside every game button. At each frame
boundary, first runs and re-runs alike, `ApplySyncedReset` (`Rollback.cpp`) holds the PI reset line
while any port's pad for the next frame carries the bit, and the bit is stripped before the game
reads the pad. A predicted pad that turns out wrong is rolled back like any other input. LSW1 then
runs its own `OSResetSystem` hot reset back to the title. The controller's reset combo is off in
sessions, since every machine would see it.

Harness scripts press it with the `RESET` button, e.g. `4100 4130 1 RESET`
(`Tools/orca/inputs/lsw1-save-reset.txt` saves in the Diner, then resets).

## Transport

Podrace brings its own servers and launcher (`Launcher/`):

- **`podrace-server`**, a small WebSocket room server. It hands out four-letter room codes,
  relays lobby messages (names, versions, the disc check, ready, chat) and the link's ICE
  signalling, and starts both games together. It never carries game traffic. Anyone can run it, and
  the launcher can host one itself. `Launcher/cloudflare` is the same server as a Cloudflare Worker
  (one hibernating Durable Object, on the free plan) for a shared community server.
- **`podrace`**, the launcher (Rust, egui). It finds the partner, checks that both run the same
  Podrace version and disc, starts the emulator with the link's settings, and relays signalling
  between the emulator and the room server.
- **The link** (`Source/Core/Core/Rollback/LinkMatch.cpp`, `Orca/Session/DirectLink.cpp`). Both
  emulators boot the game at the same time and the session runs from frame 0, so neither game needs
  a starting keyframe. Inputs go peer to peer over UDP through libjuice: ICE with STUN, an optional TURN
  relay, and a key derived from both players' halves and the room. The protocol between launcher
  and emulator is documented in `LinkMatch.h`.

In a run, the emulator's **Reset** hotkey (R by default) presses the synced reset button. The
launcher's **Stop** ends the match on both sides and returns both players to the lobby.

## Recovering a GameCube co-op run

A confirmed RAM checksum mismatch starts a repair. Both sides log the frame and both hashes.
Each proposes its next frame and repeats its checksum over the direct link, so one lost checksum
packet doesn't leave the other player waiting. They hold at the later boundary after correcting
any predictions through the preceding frame. The same session keeps its input history, queued
pads and delay. The first new rollback snapshot starts at the repair, and pacing restarts there.

Only during this hold, the guest sends hashes of 32 KiB blocks and the host sends back the
differing blocks compressed together. They cover MEM1, locked L1, ARAM, FakeVMEM, the temporary
session card and game registers. Both check the resulting state digest before continuing. Dolphin
device objects and event queues stay local. A peer never supplies a Dolphin savestate to deserialize.
The link retries missing chunks for up to ten seconds total. A failed repair, another mismatch
within 600 frames or a third repair ends the match.

Both recordings keep the original inputs and checksum evidence. A desync marker names the
boundary where the games matched again. Playback may stop at a differing checksum. Even if
all recorded checksums match during playback, a marked run cannot earn Verified.

To force one mismatch in a short headless pair, run
`Tools/podrace/rollback-benchmark.py build/Binaries/dolphin-emu-nogui DISC NEW_DIRECTORY --test-repair --frames 2160 --hold-ms 0 --jitter-ms 0 --loss 0 --timeout 60`.
The test changes one guest word after the frame 1800 save and checks both recordings and logs.
