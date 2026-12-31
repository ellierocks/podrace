# Roadmap

What comes after 1.0, and what Podrace won't do. Ellie decides both: she moderates the game and owns its Discord. She agreed to
this plan on 30 December 2026. What was planned, tested and ruled for 1.0 is in this repository's history, as
`docs/pc-release-plan.md` at the tag `podrace-v1.0.1`.

| Version | Goal |
|---|---|
| **1.0.x** | [Fix what's already known](#10x-fixes) |
| **1.1** | [Better videos](#11-better-videos), the proof that runners send in |
| **1.2** | [Make it yours](#12-make-it-yours): lightsaber colours and profile pictures |
| **2.0** | [A new room system](#20-a-new-room-system) |

There are no dates. What players report can change the order.

## Rules

- **A 1.0.x release after 1.0.1 never breaks co-op.** A change that raises `LINK_COMPAT` waits for the next 1.x and goes out with the
  others, so players update for one at most once per version. A desync, crash or lost save is the exception.
- **2.0 is the only release that may raise `PROTOCOL`,** which stops older launchers and room servers from working.
- **Replays from 1.0.0 on keep playing,** in 2.0 too. Files are never deleted by an update.
- **New ideas go under [Not placed yet](#not-placed-yet)** until Ellie puts them in a version.

## 1.0.x: fixes

A review on 30 December 2026 found these, and none held up 1.0.

- **A reset that was accepted waits for the partner without a limit.** The host stays on "Restarting the run…" until
  the partner's launcher readies up, and can only leave the room to get out. Give it a deadline and a way to cancel.
- **A reset in the same moment as the partner's crash is lost:** if the partner's game ends just before this game says
  it was reset, neither launcher starts the next run. Both players ready up by hand.
- **A reset while one launcher has lost the room server is lost too.** The servers keep signals for a player who is
  away, but not that the run ended or that the partner is ready, so the partner waits. Keep both for a held seat and
  send them on the way back in.
- **Two launchers open at once** each saved all settings and Gecko codes when they closed, so the one closed last undid
  what the other changed. Since #438 a launcher saves only when something was changed in it. It then still writes
  all of its settings, so two windows that both change something undo each other, and each clears the other's
  downloaded update at start: take a lock per profile.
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
- **Deleting a PC run of several files** stops at the first one it can't remove, which leaves part of the run.

### Still to try with people

No result is written down for any of these. The [Windows check](pc-windows-check.md) is the tester's list.

- PC co-op between two homes, on real Windows.
- An Intel PC against an AMD one. Every sync test so far ran on one AMD processor.
- A full Episode I co-op run on PC, and its replay on another machine.
- Saving a whole run as a video on Windows, and with a graphics card's encoder.
- Updating from inside Podrace on real Windows, from the installer and from the zip.

## 1.1: better videos

Runners submit a video to [speedrun.com](https://www.speedrun.com/lsw), as they always have. Podrace makes that video quick to get from
a replay.

- A queue of several videos that survives a restart and lets a new game go first, and a run's video queued from its room.
- Finished parts are kept, so a retry doesn't start again.
- The length and the disk space needed are shown before saving, with a warning when there isn't enough.
- **Copy YouTube chapters**, and the destination is remembered.
- Tests for cancelling, a missing source, a failed encoder and a full disk.
- Faster exports. A change to what the games run raises `LINK_COMPAT`, so those go in together.
- Deleting a replay can be undone.

Experiments for faster exports, each measured separately on an otherwise idle Star, aiming for 5–8×:

1. Balance workers by predicted finish time, including the time a PC game spends getting to its piece. Compare CPU
   and encoder limits before raising the three-game cap.
2. On PC, measure GPU readback, conversion and blocked writes separately. Try a bounded queue for sending NV12
   frames, then shared memory if copies still dominate. Preserve audio order and cancellation.
3. On GameCube, measure emulation and the cost of reaching each part with and without local cached states. PC seek
   states don't reproduce everything a video needs. Keep playing up to the cut there.

[slp2mp4](https://github.com/davisdude/slp2mp4) is a useful reference for resource scheduling, queued work and
timestamps.

## 1.2: make it yours

Free for everyone. Donations go through Ko-fi and unlock nothing.

- **Lightsaber colours,** as a mod with options.
- **Profile pictures** in the circle in place of the character's icon. Podrace sends a player's picture to their partner, with a size
  limit and a switch to hide other people's. In a GameCube room both games need the same pictures in memory, so this probably
  raises `LINK_COMPAT`.
- The run's identifier in the PC runner's own log, which waits for a co-op change.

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
| Anything LiveSplit does: comparing runs, session statistics, a LiveSplit export, more splits | LiveSplit is the standard |
| Frames in between the game's own | Runners want clean 60 fps |
| A relay that Podrace hosts | The cost. Players can use Tailscale, or a TURN server of their own on GameCube |
| Paid features | Cosmetics are free |
| Joining a live watch partway through | Watchers join before the first start |
| Downloading mods, or sending them between players | A player adds a file themselves |
| Notes, bookmarks, favourites and side-by-side replays | Not worth the upkeep |
| Videos that export by themselves | A player asks for each one |
| Targets for particular refresh rates | It already feels right at 165 Hz |
| A leaderboard mode or a version shown on screen | The replay file says it |

**Parked, and only Ellie brings them back:** practice tools beyond today's mods, rejoining after a crash, racing a ghost, a one-page run
report, and reference replays, which wait for a good full run.

## Not placed yet

- Signed Windows builds. SignPath is free for open source, but the project has to be accepted and each signing approved by hand.
- Backups of saves that players can use, and a way to see and clear what Podrace stores.
- A connection test that uses the game's own link, and a checklist before a run.
- A list of the exact sources (Qt, the submodules at their commits, the build scripts) beside each release.
- Clip marks while watching a replay, quality presets and Intel's video encoder.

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
| The opening Nvidia movie doesn't play | Only unrecorded solo runs with **Skip intro** on (off by default) | It was fine for co-op and recorded runs too until 28 December 2026. PC runs are timed in real time with the boot and intro in them, so those play it, and a button skips it as in the stock game |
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
