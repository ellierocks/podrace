# Roadmap

What comes after 1.0, and what Podrace won't do. Ellie decides both: she moderates the game and owns its Discord. She agreed to
this plan on 30 December 2026. What was planned, tested and ruled for 1.0 is in this repository's history, as
`docs/pc-release-plan.md` at the tag `podrace-v1.0.1`.

| Version | Goal |
|---|---|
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

## 1.3: better videos

Runners submit a video to [speedrun.com](https://www.speedrun.com/lsw), as they always have. Podrace makes that video quick to get from
a replay.

- Done: the size and the disk space needed are shown before saving, with a question when there isn't enough.
- **Copy YouTube chapters**.
- A choice for smaller files.
- Tests for cancelling, a missing source, a failed encoder and a full disk.
- Faster exports. A change to what the games run raises `LINK_COMPAT`, so those go in together.

Experiments for faster exports, each measured separately on an otherwise idle Star, aiming for 5–8×. The first
four, the sixth and the seventh are done ([measurements](pc-measurements.md#pictures-read-where-the-game-left-them)): on half of
Star's processor, one PC game makes 1080p video 6.4 times as fast as played, where 1.1.1 made it 3.0 times as fast.

1. Done: PC pieces that finish together, counting the time a game spends getting to its piece, and one game for
   every three processor threads instead of three at most.
2. Done: pictures through shared memory, lent to the encoder's pipe on Linux, and sent by a thread of their own.
3. Done: on GameCube one emulator is as fast as the mode that replays need lets it be. Only more emulators help.
4. Done: the FFmpeg that comes with Podrace reads each picture from the shared memory instead of a pipe, and the
   PC game's records reach the launcher as soon as they are written.
5. Measure an hour-long run on a whole PC, on Windows too, and a GameCube run with stored states.
6. Done: a PC game starts at a [stored moment](pc-measurements.md#parts-that-start-at-a-stored-moment), with the
   sound that was playing there, instead of playing up to its piece.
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
| Wine that stays running while no game does, so that the PC game starts sooner on Linux | It took 1.5 s off a start, for 110 MB of memory and about 1,000 wakeups a second all the while (2 January 2027) |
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
- Backups of saves that players can use, and a way to see and clear what Podrace stores.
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
