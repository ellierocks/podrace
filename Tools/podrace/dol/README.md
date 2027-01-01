# podrace.dol

The Wii recorder. It's a GameCube program that Swiss starts: it reserves space on the SD card, loads a small resident hook
and boots the disc. [Recording on a Wii](../../../docs/podrace-dol.md) is the guide for players.

It takes GL5E4F revision 0. Before the disc boots, it mounts memory card slot A read-only and copies only its `GL5E` saves and
the card's size into the recording's header. It never writes to slot A, and never copies other games' saves or the console's
settings. In playback, Podrace makes a slot A card in memory of the same size with those saves, or none if none was in.

What the emulator can't show, because its SD card is simulated in shared memory: whether an adapter or a card works, how long
a real card takes, writes that go on across a real reset, and whether disc loads are unchanged. A replay that matches doesn't
show the last one either.

## What runs during play

The apploader boots the disc. A resident hook in low memory (0x80001820
through 0x80002fff including buffers) wraps the existing frame call and
copies the game's PADRead results for ports 1 and 2. It never polls for extra
inputs or reads the disc during play. A monotonic step index survives the
SDK's soft reboot. The apploader close wrapper reinstalls the hooks. Loader
flips outside that call do not advance the index. The UI duration is a step
estimate, not a race timer.

Each run reserves 16 MiB (or 2 MiB with X, or when the card has no room for more). A minute of play
takes some 25 KiB. After unmount, a
three-sector queue feeds the game's slot B EXI channel one transaction phase
per step. The recorder
doesn't wait for completion in a loop during play. In a soft reset, it writes
what is queued before the game starts again, for 250 ms at most. If the card
refuses a block or doesn't answer, it writes the same sector again. It stops recording after
60 failures in a row, queue exhaustion or file capacity. The game carries on. Never exchange
cards during play. On the next launch the DOL can trim the previous file's
untouched trailing reservation. A power loss can lose the pending queue
and current block. There is no guaranteed time bound during a stalled load.

When the SDK starts, it asks a device it has already seen in slot B for its ID. What it
remembers outlives a soft reset, so the SD card got that request on the second boot only and
could fail the next write. The recorder clears it, as on the first boot.

The title screen's idle movie doesn't play, as in Podrace: its function (0x8010ca18) returns at
once, and the title screen starts over. Bit 2 of a block's flags (byte 47) marks these recordings.
In older ones the movie plays, and the game then draws two frames, which count as two steps.
Playback runs those steps and leaves out the picture. Launchers before this change can't read
recordings with the flag.

The DVDLowRead hook counts calls and bytes and remembers the latest requested offset.
It replaces one checked instruction after the SDK saves LR and executes that instruction
before returning. It issues no disc commands. If the instruction differs, the recording
continues without DVD statistics. The header stores the drive date at byte 52 and time base
ticks for 60 video fields at byte 56, both from startup checks already performed. Byte 60 has the
version of `podrace.dol`, 0 for those before it was kept.

PAD1 bytes 26 and 27 indicate counter availability and snapshot count. Snapshots grow
backwards from byte 496, each three big-endian u32 values (requests, bytes, offset).
Capture one at the first event and whenever the target, busy flag or LOADED flag changes.
The block closes when the largest next event and its snapshot would no longer fit.
Existing playback readers skip the unused event tail. No separate log competes for slot B.

The big-endian PRG1 header identifies the run, disc and slot A card state
(`card_mbits`, `save_sectors`, `save_bytes`, `card_flags`), followed by any
packed `GL5E` GCI records in sectors `1..save_sectors`. A recording from
[Podrace for Wii](https://github.com/ellierocks/Nintendont/tree/podrace/podrace) made with Gecko codes on has them
next, in `code_sectors` sectors: `code_bytes` of a `codes.ini` with only those codes, which the launcher keeps as
the replay's own (chunk 0x02). `podrace.dol` leaves both fields zero. Each PAD1 sector starts
at `1 + save_sectors + code_sectors` and has a sequence number, starting step, boot count,
samples, delta events and CRC32. The launcher stops at the first gap, torn
sector or invalid event. It converts the intact prefix to PODR v2 frames,
preserves starting slot A saves in chunk 0x44, each PAD1 sector
in chunk 0x43 and the PRG1 header sector in chunk 0x45. Together they are
the recording as it was on the card. See [journal.h](journal.h) for the layout.

During console playback only, the emulator reads ahead and holds loader jobs,
model publication, animations (added and removed), cutscenes, memory card work and resets to
recorded steps. The game cancels a room's load when the player turns back from its door, so a
finished load also waits for the console's step, as the cancel may still come. A save made during the run goes to the card in memory, stays
there across a reset and loads from it. It
uses recorded retrace counts and character push flags. It compares level,
RNG, player positions and hearts at block boundaries. A difference is
marked, and playback can continue. When every sample matches, the
replay ends with "Console replay matched all samples". The samples do not cover
every frame, memory card operation or clock.

## Input delay

The game reads the controllers once a frame, after it has sent the frame before to the GPU. The
SDK samples them at lines 0 and 246 of each field by default. The heavier the scene, the later the
read and the older the sample, up to most of a frame. `podrace.dol` uses the SDK's own table entry
for 1 ms instead: every 14 lines, 19 times a field. This is a one-word change in `XYNTSC`
(0x801f5b40). It changes when a controller is sampled, and not how often the game reads it, the
game's speed or what a replay stores. Bit 1 of the header's `card_flags` marks these recordings.

A frame of delay remains that this doesn't touch. The game builds a frame's drawing while the GPU
draws the one before, waits for the retrace, copies the finished picture to its only framebuffer
and only then sends the new one. So an input shows two retraces after it is read. Sending the
drawing before that wait would save one, but only in frames whose logic and drawing fit in 16.7 ms
together. In others the game would drop to 30 steps a second.

## Attempts

`Splitter` in [attempts.rs](../../../Launcher/podrace/src/console_replays/attempts.rs)
finds the attempts from the levels, boot count and memory card states already in
the journal, so this works for recordings made before it. On the title screen
(level 124) both New Game and Load Game ask for the Diner (123), and Load Game
first passes card state 12. Only New Game starts an attempt. It begins at the
reset before it and ends at the last reset before the next New Game, so time
spent on the title screen in between belongs to neither.

A run is timed to the end of its last chapter (`runs.rs`). For Darth Maul, that is when his outro starts. Bit 7 of the journal's `music` turns on
while a full-screen cutscene waits for its own music, whether the game's music is on
or off. In the room he dies in (level 49) only his outro has any. The run time is the
time base from New Game to there, which keeps going through a soft reset and in loads
that take no steps. The attempt itself goes on past that point. There is no time when
the recording starts with Load Game, or when an attempt loads a save without having made
one. Darth Vader and A New Hope end the same way, at the last such cutscene before the
status screen. **This hasn't been checked against a finished run on a Wii yet.**

The best attempt is a complete run, and the fastest of those. Without one, it is the one
that finished the most chapters. The order of the chapters doesn't count, since runs don't
play them in order.

The journal doesn't have the game's save table, so minikits, True Jedi and Free Play come
from playing the recording unseen (`Checker` in `game.rs`). What that found is kept in
`Replays/.checks`, and nothing after a difference counts.

After a reset the game boots from the disc, and only the memory card is left from
before. So if nothing was written to the card before that reset, the attempt is
cut out as a recording of its own: its PAD1 sectors are renumbered and their CRCs
recomputed. It plays from boot and is checked in full. If something was written,
the copy keeps everything up to the attempt's end, and
the emulator plays the earlier part unseen (`ORCA_LINK_REPLAY_START`). The result
then says it isn't verified. The original is never changed.

## Timing a run

`load-times.py` takes the loads' times from a recording. The launcher's copy has everything that the file on the card has,
apart from copies made before Podrace kept the header. A recording includes save data. To share times without saves or inputs,
share only the JSON.

    python3 Tools/podrace/load-times.py console RUN.podrace --player NAME -o run.json

Use `--music` to select music-on openings. The transitions include both settings.
Use `--partial` for a recording that ended without the stop combo. Only complete intervals
before the first unused sector or end of file count. Corruption still fails validation.

Each opening, room request and loader queue interval includes its boot number and duration.
New recordings also give DVD request counts, requested bytes and the last requested disc
offset at each boundary. Overlapping intervals can include the same requests. The counts
include audio and background work. They measure SDK requests, including any retries through
DVDLowRead. They cannot tell when an individual read completed or how long a player waited.
A request crossing a sampling boundary may fall on either side. Compare like routes and music
settings. See the [disc timer](../disc-timer/README.md) for comparison with
older benchmark results, and [Another way of running the disc](../../../LSW1.md#another-way-of-running-the-disc)
for comparing its loads with the Wii runs that are already timed.

## Reading a recording as it comes

The launcher reads a recording through `Receiver` in
[receiver.rs](../../../Launcher/podrace/src/console_replays/receiver.rs). It takes the header, the starting saves and the
blocks in pieces of any size, and a file from a card goes through it too, so both give the same replay. Nothing sends a
recording yet.

Waiting for more is not an end, however long it takes. A recording ends at the stop combo, a full reservation, a gap,
damage, or a block that comes again changed. Nothing after that is taken, and no step is ever made up. When a sender
repeats a block it isn't sure arrived, the copy is left out. The start of a sector that never came whole is left out too,
as it is from a card pulled out early. The header and the saves have to be whole and right, or there is nothing to play.

A block closes after 90 steps in play, after 250 while the loader is busy, or sooner when its events fill it. So a
viewer can't have a step before its block closes, and is behind the console by at least the longest block. Every block's
first step has the console's clock. That says when each block began, and that it was whole by the time the next one
began. A recording doesn't say when the card finished writing a block, or when one would arrive over a network.

In six recordings from a real Wii (153,114 steps, 27 December 2026) a block took 1.5 s typically and under 3 s for 99 in
100. The longest in play were the blocks of 250 steps, as when the game boots, at 4.2 to 4.4 s. In the recordings
from before the title screen's movie was left out, the game took no steps for 34 to 66 s while it played, in the middle
of a block. So a viewer some 5 s behind had every step of play in time, and still has to be able to wait for a block
that is late.

[stream.rs](../../../Launcher/podrace/src/console_replays/stream.rs) sends a recording again in tests as its console
could have: at once, or in real time. The way from the console is assumed: a delay after each block closes, and spans
in which nothing arrives. To see how a recording's blocks came, and that pieces of any size give what the file does:

    cd Launcher
    PODRACE_CAPTURE=RUN.podrace cargo test -p podrace -- --ignored --nocapture console_capture_as_a_stream

## Build and test it on Linux

Build with Podman or Docker and the pinned devkitPPC image. The normal build has
neither scripted inputs nor a simulated SD device.

```sh
out=$(mktemp -d)
Tools/podrace/dol/build.sh "$out"
Tools/podrace/dol/build.sh "$out" --test-image
Tools/podrace/dol/build.sh "$out" --test-attempts
Tools/podrace/dol/build.sh "$out" --control
export EMU="$PWD/build/Binaries/dolphin-emu-nogui"
python3 Tools/podrace/dol/test-image.py "$ISO" "$out/podrace-test.dol"
python3 Tools/podrace/dol/test-image.py "$ISO" "$out/podrace-attempts.dol"
python3 Tools/podrace/dol/test-image.py "$ISO" "$out/podrace-control.dol"
```

Set ISO to the USA disc image path. The test needs mkfs.fat, a headless
Podrace build and access to its child process's shared memory. Each invocation
prints a private directory containing fat.img and a Dolphin user folder.
Extract the recording with mcopy, then import it through the launcher.
The control logs loader edges for the first 3,800 steps with the scripted
input hook but without journal writes. It is not an untouched disc baseline.

`--test-loads` is the load test of Podrace for Wii ([load-test.h](load-test.h)) in this recorder, for the emulator only.
It takes its blocks straight out of memory, as the script leaves no room for writing to an SD card, and takes about a minute:

```sh
Tools/podrace/dol/build.sh "$out" --test-loads
python3 Tools/podrace/dol/test-loads.py "$ISO" "$out/podrace-test-loads.dol"
```

### Emulator results

The USA disc test makes a FILE_V6 save on the private card, soft-resets once as
the save ends and in the middle of a block, loads the save and closes a single
10,940-step file.
The attempts test starts three New Games with a reset between them. The second and
third, each cut out and played from boot, matched all their samples.
Four recordings from a real Wii, played in full, matched all their samples: 9,136 steps, 43,215
steps with a death and a second level, 68,600 steps with two resets and the title movie, and 27,912
steps with a finished level, a save, a reset and that save loaded.
Changing one RNG sample and recalculating the sector CRC produced a reported
difference at step 435. Of the first 26 loader edges, all matched one control
run. Another control ended one load at step 2,772 instead of 2,771.
