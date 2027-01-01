# Disc timer

A small GameCube program that times LSW1's disc reads one by one on a real Wii, so Podrace's normal
loads can be fitted to them ([LSW1.md](../../../LSW1.md), "Loads against a real Wii"). It repeats the
17 level loads: the same reads in the same order, with pauses recorded in Podrace. After them
come short tests of the drive: a repeated read, reading ahead, reading back, seeks and disc speed.

The reads are the ones the game makes with **Music off** in its options, as most runners play. With
music on, the opening crawl's fanfare streams from the disc during each load and the drive keeps
moving between the two. Zulice's Wii takes about 10 s longer over the 17 loads that way. The tool
doesn't run the game or read its options, so the setting in a save makes no difference.

It only reads the disc. It drives the disc interface itself with interrupts off, as nothing else is
running, and writes to the SD card between passes. Ten passes take about 15 minutes.

## Running it

You need the original USA disc, Swiss, a GameCube controller, and an SD card in a memory card slot
adapter. The card has to be FAT32; Swiss also reads exFAT, but this doesn't.

1. Copy `lsw1-disc-timer.dol` to the SD card and put the disc in the Wii.
2. Start Swiss as usual, choose the SD card and start `lsw1-disc-timer.dol`.
3. When it says "Ready", press A and leave the Wii alone until it says DONE. Holding B stops it
   after the current load and keeps the passes that are finished.
4. The results are in `LSW1T001.BIN` on the card. Another run makes `LSW1T002.BIN`.

Don't use Nintendont or run it straight from the Homebrew Channel. It has to run in GameCube mode,
and it stops if it finds itself in Wii mode.

## Checking against a normal run

For full runs use [podrace.dol](../../../docs/podrace-dol.md) with **X**.
The standalone timer remains useful for isolated drive tests. Its scripted sequence stays
out of the game.

Use the original recording from podrace.dol, before launcher conversion. Play normally.
The game records its loader flags and the console clock even when replay playback diverges.

    python3 Tools/podrace/load-times.py console RUN.podrace --player Ellie -o run.json
    python3 Tools/podrace/disc-timer/results.py LSW1T001.BIN --console run.json

For new recordings the comparison also prints the differences in requested reads and bytes
and the distance between the last requested offset at the opening and the nearest scripted
lead-in. A different drive date triggers a warning. Matching dates do not identify a specific
console. Equal totals do not guarantee identical order, drive state or scheduling.

The trace reports elapsed 59.94 Hz frames alongside game steps. A step can span several
retraces. The JSON keeps three overlapping intervals in `transitions`. Don't add them together.

- `opening` measures the chapter's LOADED flag going low until it goes high. For comparison
  with Podrace, `loads` includes the first frame too. Only music-off openings count by default.
  Use `--music` for a music-on recording when comparing with music-on Podrace.
- `request` tracks a target until it clears or another target replaces it. Check the busy flag
  at the request and the surrounding queue intervals for overlapping room loads.
- `queue` measures continuous loader work, which can happen while the player moves.
  Neither a request nor a busy queue proves the player was blocked.

To compare two ways of starting the disc on one Wii, such as the Disc Channel and Swiss, see
[Two ways of running the disc on one Wii](../../../LSW1.md#two-ways-of-running-the-disc-on-one-wii). The timer only
runs in GameCube mode and with music off, so it can't stand in for those runs.

Resets and interrupted openings never count as completed loads. Compare the same route and
settings. In particular, a wrong warp during a chapter cannot extend its earlier opening.
The game flag is a proxy for Start becoming available. Footage of the same run can check it.

## Checking against video

    python3 Tools/podrace/load-times.py footage VIDEO -o wii.json
    python3 Tools/podrace/disc-timer/results.py LSW1T001.BIN --video wii.json --csv reads.csv

For a partial video, pass `--loads` followed by the chapter names in order to `footage`.
Difference is the observed median minus the timer median in frames. Agreement allows two
frames outside the timer range. A mismatch alone doesn't identify its cause.

## Building

`build.sh` needs podman and makes the `.dol` with devkitPro's image, pinned and without network.
`reads.txt.gz` holds the loads' reads (offsets, lengths and pauses, no game data), cut by
`table.py extract` from recordings of Podrace. `table.py` also defines the drive tests. A results file
can only be read with the `table.py` and `reads.txt.gz` its tool was built from. The first build, which
doesn't say "music off" on screen, timed the loads with music on: read its files with this folder as
of commit `1c8b0cfde8`.

## What it can't show

- Each pause is as long as it was in Podrace. A pause where the game waited for the next frame would
  be a little different on a drive with other timing.
- The timer replays a fixed disc request sequence. It cannot reproduce changes in the route,
  the loader queue or when a player reaches a door. Use the recording for those transitions.
