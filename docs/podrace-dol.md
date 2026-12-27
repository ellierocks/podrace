# Podrace on a Wii in GameCube mode

## What a console replay needs

**Confirmed from the GL5E4F profile and LSW1.md.** Start a monotonic run index at zero at
0x80025C0C. Capture the result of the existing call to 0x800340E0 (PADRead buffer
0x802292C0), including connection/errors, both sticks, analog triggers and buttons per port.
Never poll again. Check the raw signed, calibrated SDK values against Podrace's SI encoding
before converting. The counter at 0x80407D70 can restart. It cannot identify a frame across boots.

Loader-only flips bypass the call. They add elapsed time and zero inputs. The opening crawl can
keep swapping while the loader works (0x80408E80). Keep every such input. Record time-base
deltas, retrace counts, load identifiers and first ready/Start-accepted boundaries separately.
**Unproven** whether aligning readiness suffices. A faster emulator might accept Start early,
a slower one might miss it. Compare async completion order and game state at each transition.
Playback may need to reproduce completion events at recorded ticks. Padding or dropping inputs
can change simulation, and elapsed race time cannot be inferred from the input count.

**Partial evidence** from gc-functions.tsv and lsw1-decomp's numath/nurand.c and levels_2.c.
NuRandInt and NuRand(NULL) have separate state (0x80407B40 and 0x80407B48, initially 0 and 1).
One path resets both and libc srand to zero. This does not rule out other seeds, per-object generators or
clock reads. Capture initial states at each boot, RTC, time base and timing of reseeds. Trace
OSGetTime and direct time-base reads before assuming Podrace's pinned clock works.

**Confirmed differences** (LSW1.md, Synced reset and Memory card). Podrace starts with a blank
59-block A card. Existing saves, options including music, free space, slot presence and card
latency can all matter. First validate with a dedicated blank A card and SD in B. Supporting
other starts needs the relevant initial save/options and geometry plus replay-local writes across
resets. Never export unrelated saves. The alarm at 0x800385D4 samples reset even between swaps.
Record press/release ticks, observed reset and reboot index relative to the preceding boundary,
including during loads. PAD_SYNCED_RESET (0x4000) only models boundary-held presses. Verify
whether subframe injection is needed. A hot reset can discard the hook and pending buffer.
Reinstallation and continuing the same run ID have to work without another manual Swiss launch.

## Proposed storage and verification (unimplemented)

Keep PODR v2 META and little-endian FRAMES with zstd pad blocks. Add versioned optional chunks
for console identity/revision, initial conditions above, timed events keyed by run frame and boot,
and checks of stable gameplay fields (RNG, level, player state and progress) before applying input.
Reserve tags with the launcher before writing files. Require a capable player when events affect
simulation. LinkReplay.cpp skips zero checksums and frame zero, otherwise compares RamChecksum
over emulator memory. Console OS, timer and loader bytes differ. Skipping checks proves nothing.
Validate field coverage against deliberate input changes before treating a match as evidence.

Preallocate one file before boot. Use sequenced, independently CRC-checked blocks and recover
the contiguous committed prefix after a torn write. Test card stalls, removal and power loss.
libfat and the timer's synchronous readback are unsuitable during play. No safe resident memory,
reset survivor or bounded EXI scheduling window has been established. Launcher/gc's extra MiB
exists only in Podrace. Until those issues are solved, keep the console path boot-only. Do not
claim a seconds-only loss bound or show these runs as playable.

## Boot test

Run `Tools/podrace/dol/build.sh` with Podman. It uses the disc timer's pinned devkitPPC
image and produces `Tools/podrace/dol/podrace.dol`. Only the bootstrap is included.
After drive setup and libogc shutdown it runs from 0x81000000 with a temporary stack
below 0x81200000. The disc's own apploader loads the game. The bootstrap checks the
frame hook instruction and transfers control without installing a hook or shrinking the arena.
Boot reads and drive reset can affect startup timing. After shutdown a read or validation
failure leaves a black screen. Power off if it stays black for a minute.

1. Leave A empty. Put the DOL on the root of the Swiss SD card in slot B.
2. Insert the USA disc, start Swiss in GameCube mode and press A on the DOL.
3. Film through the slot A prompt. Choose Continue without Saving with the stick and A.
   At the title press the Wii reset button once. Send the video and Swiss version, including
   where reset lands. No file is written. Do not use this build for leaderboard runs.

### Emulator evidence

Dolphin 2609, JIT64 single core, OpenGL, silent, separate private user directories,
both EXI slots empty. Booted the USA RVZ directly and as Dolphin.Core.DefaultISO with
the DOL as executable. Both reached the game's missing-card prompt. Read-only host
samples of 0x80025C0C showed 0x4800E4D5 in both. During the licensing screen the swap
counter at 0x80407D70 went from 33 to 153 over four wall seconds through the DOL
and from 30 to 150 over four seconds directly. This checks that the game advances.
It cannot establish equal load times. No recorder, SD recovery, reset continuity,
playback checksum comparison, launcher import or real Wii test yet.
