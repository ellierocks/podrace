# Runner performance investigation for 1.0

This pass followed two waits from the Replays page through file I/O and parsing. Measurements are
from local captures on an AMD Ryzen 7 3700X under Linux, with the launcher's Cargo test profile and
warm OS caches. Timings cover launcher work. They do not include the PC game starting or a frame
reaching the display.

| Work | Before | After | Change |
| --- | ---: | ---: | ---: |
| Output writes to convert a Wii capture and export its attempt | 6,450 | 18 | 358× fewer writes |
| Convert, reload and export the same Wii capture on local storage | 237 ms | 231 ms | 6 ms saved |
| Walk a 12,511-frame PC replay clock | 5.07 ms | 3.05 ms | 1.66× faster |
| Checked parser passes for opening a PC segment and building its timeline | 2 | 1 | Half as many passes |
| Journals parsed per repeat refresh, with two populated mounts and an empty mount | All | 0 | Warm index reused |

The Wii timings are medians of seven runs of the existing `import_console_capture` test. The write
counts come from a separate `strace -f -e trace=write -yy` run, counting writes to the two output files.
The converted recording and exported attempt matched byte for byte. Buffering cuts file operations.
Copying a console run or an attempt now runs off the launcher thread, including the flush to storage.
That keeps the launcher responsive while waiting on the SD card or destination disk. Cutting an
attempt from a journal also stops scanning once it reaches the attempt's end.

The PC sample had 442 recorded frame times and 38 event times. The clock timings are medians of
seven passes over the same sample. The new timeline and validated playback data together took
22.5 ms. An additional full validation of that sample took 18.1 ms. SHA-256 input for replay cache
names is streamed in the same order as before. Playback keeps the same cache keys.

The two-card regression checks the persistent index after a repeat read. An empty mount used to
evict both populated mounts from the shared index. This check covers the work avoided on a repeat
refresh. There is no removable-media timing for it yet.

These changes cover replay handling on the launcher. The investigation did not establish a gain in
chapter loads, co-op frame pacing, or controller latency on current Windows hardware. Those still
require the game and display measurements in the [PC release plan](pc-release-plan.md).
