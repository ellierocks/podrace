# Disc timer

A small GameCube program that times LSW1's disc reads one by one on a real Wii, so Podrace's normal
loads can be fitted to them ([LSW1.md](../../../LSW1.md), "Loads against a real Wii"). It repeats the
17 level loads: the same reads in the same order, with the game's own pauses between them. After them
come short tests of the drive: a repeated read, reading ahead, reading back, seeks and disc speed.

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

## Checking it against video

The numbers only count if the untouched game loads as fast on the same Wii, so film that too:

1. Start the disc from the Disc Channel, not Swiss, and load a save.
2. Record at 60 frames a second, with a capture card if possible.
3. From the Diner, enter these in Story mode: Negotiations, Escape from Naboo, Battle over
   Coruscant, Discovery on Kamino. Wait 10 seconds in the Diner before each.
4. Don't press anything from the moment the crawl appears until "Please press START to begin" shows.
   Then leave the level for the Diner.
5. Do all four three times, in that order.

## Reading the results

    Tools/podrace/load-times.py footage VIDEO -o wii.json --loads \
      Negotiations "Escape from Naboo" "Battle over Coruscant" "Discovery on Kamino" ...
    Tools/podrace/disc-timer/results.py LSW1T001.BIN --video wii.json --csv reads.csv

`--loads` names every load in the video, in order, so the four names three times here. If a filmed
load is more than 2 frames outside the tool's range, the tool changes the timing on that Wii and its
numbers can't be used.

## Building

`build.sh` needs podman and makes the `.dol` with devkitPro's image, pinned and without network.
`reads.txt.gz` holds the loads' reads (offsets, lengths and pauses, no game data), cut by
`table.py extract` from recordings of Podrace. `table.py` also defines the drive tests. A results file
can only be read with the `table.py` and `reads.txt.gz` its tool was built from.

## What it can't show

- Each pause is as long as it was in Podrace. A pause where the game waited for the next frame would
  be a little different on a drive with other timing, and so would the order of the music's reads.
- It has run in an emulator, not yet on a console. There, its times were within 1 us of the
  emulated drive's, and with the timing the reads were recorded under its loads came within 3 frames
  of the recorded ones, most within half a frame. The start from Swiss, a real drive and a real SD
  adapter are untested.
