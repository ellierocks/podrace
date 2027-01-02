# The emulator

How the emulator that Podrace's GameCube version runs in plays one game on two computers, and how to test it. What is
particular to *LEGO Star Wars* is in [LSW1.md](LSW1.md). The PC version has no emulator: [the PC
runner](Launcher/pc/README.md) is about that one.

It is [YG Dolphin](https://github.com/yougame-co/yg-dolphin), YouGame's rollback fork of
[Dolphin](https://github.com/dolphin-emu/dolphin) (release `2609`, with the security fixes of `2609a`). YouGame's name for
it in the code is **Orca**, and Podrace keeps that name in its files, variables and comments: `Core/Orca`, `Data/Sys/Orca`,
`ORCA_*`. The parts for *Super Smash Bros. Brawl* and YouGame's own app are gone. Podrace added the link, replays, solo
runs, live watching and mods. Fixes from either one are [picked by hand](docs/upstream.md).

Paths are relative to `Source/Core/Core/` unless they start with `Source/`, `Data/`, `Tools/` or `Launcher/`.

- [How it works](#how-it-works)
- [Environment](#environment)
- [Testing](#testing): unit tests, the harness, recordings, solo runs and replays
- [Rollback and snapshots](#rollback-and-snapshots)
- [Determinism across hosts](#determinism-across-hosts)
- [Direct links](#direct-links)
- [Input delay](#input-delay)
- [Input latency](#input-latency)
- [Match start](#match-start): shaders and JIT warm-up
- [Graphics](#graphics)
- [Game patches](#game-patches)
- [Credits](#credits)

## How it works

A partner's inputs arrive late. Instead of waiting, the game guesses that they keep doing what they did, and goes on. When
a guess was wrong, it goes back to that frame and plays the frames since again with the right input, faster than anyone can
see. That only works if a frame that is played again comes out exactly the same, apart from the input. This is
[GGPO](https://www.ggpo.net)'s method, in code that YouGame wrote for a whole console. GGPO's own library isn't in it.
[How rollback works](docs/ROLLBACK.md) compares it with the PC version's.

1. **The whole console is saved and restored, at one point in the frame.** Memory, the CPU, the timing system, the audio
   hardware and the disc drive. Only pictures that stay on the graphics card are left out, and the game never reads them.
   Saving and loading at the same instruction is what makes it exact.
2. **Input goes in at the controller hardware.** The partner is a controller in port 2, and the game reads it as it always
   does. It knows nothing about a network.
3. **A frame that is played again runs the game's own drawing code.** The emulator reads the drawing commands and skips only
   the work on the graphics card. Skipping the game's drawing code would change its memory.
4. **Both start the same.** The same build, disc, memory card, clock and forced settings, in step from power-on. So
   even the game's random numbers match.
5. **It is tested before anything is built on it.** A [sync test](#the-harness) goes back on every frame, plays it again and
   compares all of memory.

A game needs a profile in `Data/Sys/Orca/` with its revision and the instruction where its frame ends
([LSW1's](Data/Sys/Orca/GL5E4F.ini)), and little else.

## Environment

A **session** is a run with these rules: `ORCA_SESSION=1` and a disc that has a profile. The emulator refuses any other disc,
and whatever would change one player's game alone: savestates, pausing, the console's own reset and power buttons, and
settings that change what the game computes (`Orca/Profile.h`). The launcher sets all of these variables.

| Variable | What it does |
|---|---|
| `ORCA_SESSION=1` | A session |
| `ORCA_SOLO=1` | A [solo run](#solo-runs) |
| `ORCA_LINK=1`, `ORCA_LINK_*` | A co-op run and its `lk` lines: `Rollback/LinkMatch.h` |
| `ORCA_LINK_REPLAY`, `ORCA_LINK_REPLAY_*` | A [replay](#replays): `Rollback/LinkReplay.h` |
| `ORCA_LINK_CARD` | The saves that the memory card starts with, laid out as a replay's `CONSOLE_SAVE` chunk. Both machines need the same. Blank without it |
| `ORCA_LINK_CARD_OUT` | Where the whole card is written once the game has saved |
| `ORCA_LINK_GECKO` | An INI with the run's Gecko codes. The player's own codes are never used |
| `ORCA_GAME_MODS` | The run's mods ([Launcher/gc/FORMAT.md](Launcher/gc/FORMAT.md)) |
| `PODRACE_FAST_LOADS` | Fast loads: `Orca/Profile.h` |
| `ORCA_SHADER_WAIT_S` | How long the start may wait for shaders, 60 to 900 s |
| `ORCA_JITWARM=0` | No [JIT warm-up](#the-games-code-jit-warm-up). `ORCA_JITWARM_LOG=1` logs it |
| `ORCA_THREAD_QOS` | `0`: no raised thread priority. `1`: also in a scripted run |

For tests only:

| Variable | What it does |
|---|---|
| `ORCA_TEST_NET_DELAY_MS`, `ORCA_TEST_NET_JITTER_MS` | Hold every message this long, each way |
| `ORCA_DIRECT_LOSS`, `ORCA_DIRECT_BLOCK` | Drop this share of datagrams; start with all of them dropped |
| `ORCA_DIRECT_FORCE` | `turn`: only through a TURN server. `srflx`: nothing on the local network |
| `ORCA_DIRECT_TURN` | `0`: never TURN. `1`: from the first link |
| `ORCA_DIRECT_STUN=0`, `ORCA_DIRECT_LOOPBACK=1`, `ORCA_DIRECT_ICE_LOG=1` | No STUN; allow two emulators on one computer; log ICE, with addresses masked |
| `ORCA_LINK_EARLY=0` | No [early corrections](LSW1.md#early-corrections-rollbacks-run-in-the-time-a-frame-would-sleep), to compare |
| `ORCA_TEST_FULL_SNAPSHOTS=1`, `ORCA_TEST_SNAPSHOT_EVERY` | Snapshots copy all of memory; one on every *k*-th guessed frame |
| `ORCA_TEST_CPUCORE` | `0` the interpreter, `5` the cached interpreter, as a reference |
| `ORCA_TEST_SKIP_RENDER=1` | Draw nothing |

`Orca/Profile.h` describes the rest. A session's forced settings win over `-C`. Graphics settings are named `Graphics.*`:
`GFX.*` is ignored without a word.

## Testing

Run tests without a window or sound (`-v Null`, `-C "Dolphin.DSP.Backend=No Audio Output"`), and bring your own disc.

### Unit tests

```bash
ninja tests && ./Binaries/Tests/tests
```

### The harness

Variables that start with `YG_` script and measure a run. `Rollback/Harness.h` and `Rollback/Diag.h` describe all of them.

| Variable | What it does |
|---|---|
| `YG_INPUT=<file>` | Scripted controllers: hold, mash or random, plus `poke` and `peek` for memory. LSW1's are `Tools/orca/inputs/lsw1-*.txt` |
| `YG_EXIT_AFTER=<n>` | Stops after frame *n* |
| `YG_HASHLOG=<file>` | A hash of memory for each frame. Two builds that should play the same game write the same file |
| `YG_SYNCTEST=<k>` | Goes back *k* frames on every frame, plays them again and compares. `_FROM`, `_DIAG`, `_SECTIONS` and `_CLEARJIT` refine it |
| `YG_PADREC=<file>`, `YG_LOOPBACK=<file>` | Records inputs and checksums, then plays them through a real session whose partner is late (`_LAG`, `_JITTER`, `_SPIKE`) |
| `YG_THROTTLE=1` | Runs at the game's speed instead of as fast as it can |
| `YG_SHOT_AT`, `YG_SHOT_EVERY`, `YG_DUMP_FRAMES_FROM`, `_TO`, `YG_DUMP_AUDIO=1` | Screenshots, and dumps of frames and sound |
| `YG_WATCH`, `YG_LOADTIME=1`, `YG_GUESTPROF=<file>` | Logs an address, how long loads take, and where the game spends its time |
| `YG_BENCH`, `YG_SNAPTIME=1`, `YG_FRAMETIME` | What snapshots and frames cost |

A sync test has to end with `0 RAM mismatches`. Device state alone may differ: the emulated instruction cache, GPU flags and
host counters do on almost every frame.

A change to what the game computes needs the sync test ([the command](LSW1.md#running)) and makes the next
release raise [`LINK_COMPAT`](Launcher/README.md#link_compat). A sync test runs one build against itself. Only a run between Linux and Windows
shows two compilers that disagree.

### Recording a run

A Podrace link run started with `ORCA_LINK_RECORD=<file>` (the launcher passes its environment on)
writes each frame as it becomes final: both seats' pads and, every 60 frames, this machine's RAM
checksum, in the `YG_PADREC` format (`LinkMatch.cpp`, `Record`). One player's recording is enough.
`YG_LOOPBACK` plays it back through a session against a virtual remote and ends with a desync if a
checksum differs, so the playback is the run itself. With a real video backend and the frame dump
on, that renders the run again at any resolution, for trailers and clips. A run with Gecko codes
needs the same codes file in `ORCA_LINK_GECKO`, and one with LSW1 mods the same list in
`ORCA_GAME_MODS` ([Launcher/gc/FORMAT.md](Launcher/gc/FORMAT.md)).

```bash
ORCA_SESSION=1 YG_LOOPBACK=run.pads YG_LOOPBACK_LAG=0 YG_LOOPBACK_JITTER=0 \
  YG_LOOPBACK_CHECKSUM_EVERY=60 YG_DUMP_FRAMES_FROM=1800 YG_DUMP_FRAMES_TO=3600 YG_DUMP_AUDIO=1 \
  YG_EXIT_AFTER=3610 dolphin-emu-nogui -p headless -v Vulkan -C "Dolphin.DSP.Backend=No Audio Output" \
  -C Graphics.Settings.InternalResolution=3 -C Graphics.Settings.FrameDumpsResolutionType=2 \
  -C Graphics.Settings.UseLossless=True -e <your LSW1 disc>
```

Dolphin's frame dump asks for keyframe-only video, which NVENC and x264 refuse, so lossless Ut Video
(`UseLossless`) is the one that works: about 100 MB a second at 3x. The audio comes as two WAV
files (`dspdump`, the effects at 32 kHz; `dtkdump`, the streamed music at 48 kHz) to mix.

### Solo runs

`ORCA_SOLO=1` (with `ORCA_SESSION=1` and no `ORCA_LINK`) is the launcher's **Solo**: a session
with no link and no rollback (`Rollback/SoloRun.h`). Each frame boundary reads the pads once, before
the SI relatch, so the game sees them on the frame they were read. Port 1 is the player's own
controller (`ReadLocalPad`); port 2 is the GameCube adapter's port 2 when port 1 plays on the
adapter, else unplugged. Like a link run it may open the adapter, plays the Gecko codes in
`ORCA_LINK_GECKO`, and takes the synced reset (Ctrl+Shift+R by default).

The pads go through the link's wire format (`PadCodec.h`), so a solo run records with the same
variables as a link run (`ORCA_LINK_RECORD`, `ORCA_LINK_WATCH`, `ORCA_LINK_WATCH_OUT`): both ports'
pads every frame and the RAM checksum every 60 frames. `ORCA_LINK_REPLAY` plays it back and checks
it like any other recording. The first 8 frames' pads are neutral, as a link run's are before its
input delay passes. A solo run sends no `lk` lines; the launcher ends it by stopping the process, and
the recording is flushed once a second. A script in `YG_INPUT` plays port 1, and what it presses is recorded.

### Replays

The launcher saves each link and solo run as a single compressed `.podrace` file (`PODR` v2,
`PodraceReplay.h`) in `<data>/Replays/<UTC start time>.podrace`: header + `META` JSON + optional
`CODES` INI + zstd-compressed 1-second `FRAMES` blocks (XOR-delta transposed pads and RAM
checksums) + `FOOTER` on clean close. Blocks are compressed and flushed on a background thread once
per second, so even an abrupt close leaves a playable single-file replay. Recordings shorter than
one second are dropped unless the player reached the Diner or a chapter.

After play in the Diner or a chapter, the recorder keeps a state when the title screen comes up.
If players choose **New Game**, the next file starts at that state, with the title screen and the
press. The room tracker and recorder both look for level 124 requesting the Diner (123) without
a card load. The first New Game stays in the boot file however long players waited. A save, reset
and **Load Game** also stay together (`Tools/orca/inputs/lsw1-save-continue.txt`).

The old file keeps the title frames too. In the next file's META, `lead_in` counts those frames
and `session_ms` gives the time of its first frame since boot. Live viewers skip the repeat.
After a minute on the title screen the recorder puts earlier frames in a temporary `.title` file
beside the replay until the player chooses a game or leaves the menu.

A session's memory card lives in memory. It starts blank, or
with the saves in `ORCA_LINK_CARD`, and what the game saves is written to `ORCA_LINK_CARD_OUT`.

`ORCA_LINK_REPLAY=<file.podrace>` (with `ORCA_SESSION=1`) plays a `.podrace` file directly (or a
legacy `run.pads` text file) in one window with playback controls (`LinkReplay.cpp`), loading `STATE`
if present and checking every recorded RAM checksum. It reports on stdout as `lk` lines: `seeking`
(`detail` is `<begin>/<frame>/<target>`), `playing`, `paused`, `finished` or `failed` while it holds the
last picture, then `ended` with the reason. Only `end of the replay` means that the inputs alone gave the
whole run; a viewing with jumps, or a file that starts from a `STATE`, says why it doesn't. A console
replay ends with `end of the replay (console samples matched)`, as its samples cover only part of the
game's state.

Seeking restores the nearest stored state and plays the rest unseen. A recording is the only file that there is of a
replay. It has a state for each half minute (20 seconds for a dual core run) itself, and everything else that a viewing makes is
in memory and goes when it closes:

- **In the recording**, in a STATES chunk at its end (`RecordedStates.h`): at most `kFramesForEach` frames apart on average, and
  placed so that none takes longer to play to than the others. A state is stored as what differs from the one before it, without
  what is on the disc, packed with xz. They are a shortcut: a recording without them, or with a damaged chunk, plays the same. The
  emulator compares the first one with the game it just started, and doesn't use any if that is another one than they are from.
- **In memory**: the launcher makes memory files (`memory_file.rs`) and gives their places to every emulator of one replay
  (`ORCA_LINK_REPLAY_STATES`), which share the states there (`ReplayCache.h`, `SharedFile.h`). Each different piece of memory
  is kept once. What is on the disc is read from there (`DiscRefs.h`), but only where there is at least 128 KB of it close
  together. The rest is packed in blocks of 8 MB that are written as they grow, so that the others can follow along.

The launcher starts a hidden emulator (`ORCA_LINK_REPLAY_PREPARE=1`, Null video, no sound, low priority) beside the watched one
(`ORCA_LINK_REPLAY_VIEW=hold`, `ORCA_LINK_REPLAY_FOLLOW=1`). If the recording has states, it and its helpers start from those
and store one a second between them, and compare what they get at the next one. If it has none, it plays the recording from its
start and checks all of it, and gives the launcher the states for it (`ORCA_LINK_REPLAY_STATES_OUT`).

**Trust.** A state is written straight into the emulator, so one that somebody made up could do anything there. The launcher
signs the states that it puts in a recording with a number that only its own settings have, over the recording and the states
(`kept.rs`), and tells the emulator to use them (`ORCA_LINK_REPLAY_USE_RECORDED`) only if that fits. Importing and exporting leave
them out.

**What a state leaves out.** More than half of what changes from one state to the next is what the game tells the
graphics chip: the ring of commands at `0x80229420`, and a stream in two halves that it fills in turn, a frame
each. At the end of a frame the chip is done with both, and the game writes them again before it reads them. So a
state has zeros there (`UnusedMemory.h`). Without a video thread some commands still wait then, mostly about 14 KB.
Those stay, and so does what they will read of the stream: display lists, vertices and matrices, which are found by
decoding them. If one can't be decoded, all of the stream stays. Another game keeps everything.

A run that goes on from such a state differs from the recorded one in what nobody has overwritten yet, so the
recorded checksums of all memory don't fit it. Preparing always has all of the memory. Where a checksum matched, it
also stores a hash of the memory without those parts (`UsedRamHash`), and a viewer that came from a stored state
compares with that. It does so later for frames that preparing hasn't got to yet. The launcher ends preparing at any
moment, and it can only go on from a state that has everything. So one a minute does, which takes 2 to 8% more room. A
video made of a recording that wasn't checked yet starts only from those too. And if a viewer ever finds that a stored state
was wrong, the states that replace that replay's leave nothing out.

**What isn't in a state** is the picture itself, which only the graphics card has. So a seek draws its last frames. Where the
game goes on showing an older picture, it first goes to where that one was drawn: a pause menu and a wipe have a copy of the frame before
them (`KeptPictureMarker`), and in most of a load the game draws nothing at all (`kMarkerFrozen`, from counting what it draws).

After a change to seeking, to its states or to what is drawn on the way, run
`Tools/podrace/check-gc-seeking.py EMULATOR DISC`, with the emulator that the
[pull request's check](Launcher/README.md#building) built, for example. It jumps to 59 places in a small recording,
in play, pauses, wipes and loads, and compares each picture with the one that playing there shows. It does that with everything
filled in and again with only the recording's own states. It also fills what each
stored state leaves out with garbage, plays to the next state, and compares the whole machine there. That happens twice
with different garbage, and every picture has to be the same both times.

A solo run stores a state at every level change while it records, in the launcher's memory (`ORCA_LINK_RECORD_STATES`). Those
have all of the memory and are packed lightly, as someone is playing. They are what the recording's first check starts from, and go
after that.

Such a state (`SeekCapture.h`) keeps the memories that seldom change (FakeVMEM, ARAM and the memory cards)
beside the savestate. So preparing follows what is written to memory with the write protection that rollback
uses (`Cow.h`), and copies, hashes and stores only the pages that changed since the last state. None of
that is on while a run is played.

**Sharing the work.** If a run was recorded with states in it, up to three more hidden emulators
(`ORCA_LINK_REPLAY_HELPER=<k>`) each play a part of it, from one of those states to the next, into a store of
its own. The first one decides how many are worth it, and says so
(`helpers`). A part counts only if it ends in exactly the state that the next one began from, byte for byte
(`GameHash`), and every checksum in it matched. So all of them together are the same as one that was played
from the start. If any part doesn't fit, every state is dropped and the whole replay is played from the start
as before. A co-op or console recording has no such states, so one process plays all of it the first time.

`GameHash` leaves out these parts of a state, as two runs that are the same still differ there:

| Left out | Why it differs | Why it can't reach the game |
|---|---|---|
| Shader constants, and the vertex, presenter, widescreen and XF managers (`DoManagers` in `VideoState.cpp`) | A run that is played draws everything, and one that is prepared nothing | It is made from the GPU's registers and is only for drawing. The registers, texture memory, FIFO and pixel engine come before it and are compared |
| The CPU's instruction cache (`PowerPC.cpp`) | The JIT fills it when it compiles code, which depends on what it had compiled before | It is a copy of code in RAM, which is compared |
| Which texture each texture unit last drew with (`TMEM::DoState`) | As for the managers | Only the texture cache uses it, to draw |
| In a disc read that hasn't finished, the time on this computer's clock and the unset bytes between fields (`DVDThread::DoState`) | They come from this computer | The time is only for the log. What is read, to where, when it finishes and its data are compared |
| What a new memory card would be formatted with (`CEXIChannel::DoState`) | It has a serial number and a date from this computer | The game sees the card itself, which is compared |

Preparing also finds what the launcher checks a run with: `seen` lines with markers (`frame`, `kind`, `flags`,
`value` as in `PodraceReplay.h`) and, for a replay without them, `room` lines. It plays every part that no
earlier one has searched (`ReplayCache::Unseen`), as a state only shows that someone was there. The save table and Free Play are markers 5
and 6, and the console's clock is marker 8. New recordings have them all themselves.

For [Free Play](https://www.speedrun.com/lsw), the rules start the timer at the screen swipe.
In [coolestto's verified run](https://www.speedrun.com/lsw/runs/zpeolgxy) the timer stays at zero
through the intro text's fade. The PC LiveSplit script uses an empty door name for level entry.
On GameCube the pending level clears as the swipe begins (frame 2606 in a scripted Negotiations
test, after entering at 2038). Marker 2 with flags 0 records that moment. Flags 1 still means
the load began.

A frame is one pass through the boundary, and the game makes none for its movies and parts of a reset, so
counting frames leaves out about 5 s for each reset and 64 s for the opening movie. Marker 8
(`FrameClock`) notes `CoreTiming`'s time on every frame that isn't one or two refreshes after the last as
expected, and on every frame that something is timed by. Machine states hold that time, so both players and a
later check get the same.

```bash
ORCA_SESSION=1 ORCA_LINK_REPLAY=2026-12-07_012000.podrace \
  ORCA_LINK_GECKO=codes.ini dolphin-emu-nogui -e <your LSW1 disc>
```

## Rollback and snapshots

`Rollback/Rollback.*`, `Rollback/LinkMatch.*`, `Orca/Session/Session*`.

- **The frame hook.** The profile names an instruction in the game's main loop that ends a frame. The hook runs there, on
  first runs and re-runs: it saves or loads snapshots, sets the pads for the next frame and applies patches. What it writes
  to emulated memory depends only on memory, the frame number and the session's inputs, so running it again at the same
  frame writes nothing new. What depends on one computer, such as the overlay or `lk` lines, happens on first runs only.
- **Snapshots** hold device state and memory, copy-on-write (`Rollback/Cow.h`). A load puts back only the 4 KB pages that
  changed and drops the JIT code whose instructions changed. [LSW1.md](LSW1.md#rollback-snapshot-slimming-gamecube) says how
  the rest of a GameCube's memory is kept out of them.
- **The picture.** A re-run frame draws nothing. A texture copy made on one takes its picture from the last frame that was
  shown (`TextureCacheBase.cpp`), so a game that keeps one for many frames, like LSW1's pause menu backdrop, doesn't show an
  older picture or black.
- **The window** is 12 frames. A partner who falls further behind stops the game until their inputs arrive.
- **Checksums.** Both exchange one of memory every 60 frames. A difference is a desync, which is
  [repaired](LSW1.md#recovering-a-gamecube-co-op-run).
- **Ports.** Pads travel as 8 bytes (`Orca/Session/PadCodec.h`). A port without a player reports no controller.
- **Inputs are read where the game reads them.** `Rollback::InputOverride` answers each poll, and the
  [SI relatch](#emulation) makes the game read the pads that the hook just set.

## Determinism across hosts

The game has to compute the same with GCC on Linux and MSVC on Windows, on any x86-64 processor.

- **The emulator's own arithmetic on game memory uses integers.** Clang and GCC may join `a * b + c` into one operation that
  rounds once, where MSVC rounds twice. `Orca/` and `Rollback/` also build with `-ffp-contract=off`.
- **The frame hook runs in the host's floating-point mode** (`HostFloatScope`), and the guest's is put back after it.
- **PowerPC's rules for NaN** are forced in both JITs: which input wins, what a new one looks like, and its sign. With exact
  FMA it costs 4 to 6% of a re-run.
- **FMA** changes how results are rounded, so both processors have to have it or both lack it. x86-64 processors have had it
  since about 2013, and nothing checks for it: two that differ would desync.

The ARM JIT has the same fixes, but Podrace doesn't build for ARM. Whatever still differs is found by the checksums.

## Direct links

`Orca/Session/DirectLink.*`, on `DirectPath`, `DirectCrypto` and `IceCandidates` beside it. Inputs go straight from one emulator to the other over UDP. There is no server in between, and
the launcher and room server only pass on the messages that set the link up.

- **ICE** is libjuice (`Externals/libjuice`): addresses on every interface, IPv4 and IPv6, the public address from STUN, and
  a TURN server if the players set one.
- **Keys.** Each side sends 32 random bytes. HKDF-SHA256 over both, with the room code and both ids, gives a key for each
  direction. Every datagram is sealed with ChaCha20-Poly1305 and can't be replayed.
- **Datagrams** are at most 1200 bytes, sent at once from the emulator's thread and marked as urgent traffic (not on
  Windows). They repeat inputs until the partner has them, and carry the newest counter seen, which gives a round trip
  without a shared clock.
- **Rebuilds.** A link is built again when ICE fails, when there is no answer within 5 s or no path within 10 s, and when it
  goes quiet for 3 s. Tries are 2 s apart at first and 30 s at most, each with fresh keys.
- **Up, but losing packets.** Both report how many of the game's packets they sent and received. If under a tenth arrive, the
  link is built again: over IPv4 only if it used IPv6, else through TURN if there is a server.
- **No VPN addresses.** Tailscale, Hamachi, Radmin VPN, Teredo and 6to4 are left out. Their paths can pass ICE's checks and
  still lose the game's packets. Two players who can only reach each other through one of them can't connect, so
  Tailscale doesn't help a GameCube pair ([roadmap](docs/ROADMAP.md#5-two-players-can-connect-and-know-why-when-they-cant)).
- **A limit** of 300 packets a second. The rest are dropped.
- **Privacy.** Both players' addresses are visible to each other. The log never has addresses or keys.

### TURN only when needed

A link starts without TURN. Only when one never came up does the next link to that partner ask the TURN server. Beside a
direct path that works, TURN made one Wi-Fi card (Realtek RTL8822BE) drop off the air for 100 to 400 ms every 5 s, which
stopped the game 42 to 57 times in 160 s, against 4 without it.

### Wi-Fi

A computer whose radio leaves the air loses everything for that long. Rollback hides as much as the input delay and the
window together, and past that the other game stops. To find whose radio it is, ping the router ten times a second on both
computers during a run and compare the times.

## Input delay

The players pick 1 to 6 frames, or **Auto** (`ORCA_LINK_DELAY=0`). A delay they picked never moves. Each player's delay is
their own.

**Auto** moves with the link, and only where a little more delay cures something:

- **The usual round trip.** It covers what the window leaves over, with 4 ms of slack around each step so that it doesn't
  flip.
- **Stops that a little more delay would have spared.** A partner stops when this player's inputs come later than the window
  allows, so only this player's delay can help. Each side times its stops and reports how many one, two, three or four frames
  would have spared. Random long spikes raise nothing: one frame more would spare only the shortest.
- **Corrections that ended late**, which show as a picture that hangs for a moment
  ([Late corrections](LSW1.md#late-corrections-raise-the-auto-delay)).
- **Coming down** takes a quiet stretch. If the trouble is back within a minute, the step is undone and the next wait is
  twice as long, up to 40 s.

Every change is in the log with its reason. `SessionTest` covers each kind of link.

## Input latency

What happens between a press and the frame that shows it. The input delay comes on top. LSW1's own numbers are in
[LSW1.md](LSW1.md#input-latency).

| Change | Where | Changes the game | What it does |
|---|---|---|---|
| Immediate XFB | `Orca/Profile.cpp` | no | Shows a frame when it is copied, not up to a frame later when the console would scan it out |
| VSync off | `Orca/Profile.cpp` | no | It adds 2 to 19 ms and could let the screen slow the game |
| Steady presentation | `Source/Core/VideoCommon/PresentPacing.h` | no | Shows each frame at a steady time that covers the usual re-run |
| No old picture after a rollback | `Source/Core/VideoCommon/Present.cpp` | no | A rollback no longer flashes the frame of its snapshot |
| Rush Frame Presentation | `Orca/Profile.cpp` | no | [Sleeps once, after the picture](LSW1.md#rush-frame-presentation) |
| Thread priority | `Orca/ThreadPriority.cpp` | no | Raises the threads that inputs pass through |
| SI relatch | `HW/SI/SI.cpp`, `Rollback/Rollback.cpp` | yes | The game reads the pads that were just set, not those of the frame before |
| V-sync move | `Data/Sys/Orca/GL5E4F.patches` | yes | The game copies a frame right after drawing it, not after waiting for the screen |

Outside a session, Podrace Dolphin starts with the same choices where it can (`Config/GraphicsSettings.cpp`,
`Config/MainSettings.cpp`, `Data/Sys/GameSettings/GL5E4F.ini`). A value the player saved wins.

### Presentation

- **Steady presentation** (`PresentPacer`). Each frame is shown a set time before the console would have shown it, picked so
  that all but the latest 4 of the last 180 frames were ready by then. That time moves by at most 0.5 ms a frame. When re-runs
  come often it makes room for them, and a rare one is late on its own frame only.
- **Rollback and the vertex buffer.** Draws that were still waiting when a snapshot is loaded are sent first. They used to be
  drawn with the snapshot's matrices, as spikes for one frame.

### Audio

`Source/Core/AudioCommon/SessionAudioBuffer.h` keeps the sound about 24 ms behind the game instead of Dolphin's 80, and lets
the wait grow when it runs dry. The numbers are in [LSW1.md](LSW1.md#input-latency).

### Emulation

**SI relatch.** The game reads its pads from the serial interface's buffers, and the last poll filled those just before the
frame hook. So every frame played the pads of the hook before it, and a delay of 2 acted like 3. At the end of the hook,
`SerialInterfaceManager::RelatchInputs` writes the pads just set into the buffers and leaves the status register alone.

## Match start

The first seconds of a run used to drop frames, because shaders and the game's code were compiled when they were first
needed. Both are now compiled before that.

### Shaders

`Source/Core/VideoCommon/ShaderCache.cpp`. Nothing here reaches the game's memory.

- **In the background only.** A pipeline that was never drawn is drawn with an ubershader until it is ready, or left out if
  the player chose that. Dolphin's default compiles it on the game's thread, so a session doesn't allow it.
- **Known ones before the first frame:** everything in `Cache/<game>.uidcache` and `.efbcopy.uidcache`, then the ubershaders.
  Podrace ships a [list for LSW1](LSW1.md#first-run-shaders-and-jit-warm-up), and runners can
  [share theirs](docs/GC-GUIDE.md#settings-worth-knowing).
- **A limit on the wait:** 60 s, or `ORCA_SHADER_WAIT_S`. While it waits, the emulator prints `orca shaders <done> <total>`
  once a second.
- **Direct3D's compiler output is kept across updates** (`Source/Core/VideoBackends/D3DCommon/FxcCache.*`), named by exactly
  what the compiler was given. After an update the ubershaders took 30 to 37 s.

### The game's code (JIT warm-up)

`Orca/JitWarm.*`. The emulator translates the game's code when it first runs, thousands of pieces at once when a level
starts.

- **Recording.** For a run's first 2,400 frames, each translated piece is noted with a hash of its instructions, into
  `Cache/<game>.jitwarm`. One that isn't used for 24 runs is dropped.
- **Warm-up.** The next run translates the pieces whose instructions are in memory, about 8 ms a frame, each a little before
  the recorded run needed it.
- **A shipped list**, `Data/Sys/Orca/GL5E4F.jitwarm`, for players who have none yet.
- **It can't change the game.** A piece is only kept if it is exactly what the game's first run would have made.

## Graphics

The player picks every setting that only changes what their own computer draws: resolution, anti-aliasing, filtering, the
backend, the shader mode. Nothing drawn reaches the game, so two players can have different ones:

- copies of the picture stay on the graphics card, and memory only gets a placeholder;
- reads of the picture, bounding boxes and performance queries return constants;
- snapshots leave the picture and texture cache out, and checksums cover memory only.

`ForEachUniversalSetting` in `Orca/Profile.cpp` lists what stays forced, each with its reason: everything that changes what
the game computes, how frames are paced, and drawing options that show more than the game does (the widescreen hack, no fog,
wireframe, a free camera). The shader mode has to be one of the two that compile in the background.
`VerifyForcedSettings` checks it all at the start.

## Game patches

`Data/Sys/Orca/<game>*.patches` (`Orca/UX/GamePatches.h`): Podrace's own changes to the game's code, such as the v-sync move
and Fast loads. They are applied at every frame boundary, first runs and re-runs, and depend only on memory. Mods are
something else: [docs/gc-modding.md](docs/gc-modding.md).

One word on each line, in hex:

| Kind | Line | Written |
|---|---|---|
| Guarded group | `<address> <original> <value>`, consecutive words | Once, while every word is its original. A line with two equal words only guards |
| Data | `<address> * <value>` | On every frame |

A group whose words are neither all originals nor all values is left alone. Every write drops the JIT's copy of that code.
Groups can also switch on and off with a `when` condition on memory, which LSW1's patches don't use (`GamePatches.h`).
Never patch a word that the game's code writes too.

## Credits

- **[Dolphin](https://github.com/dolphin-emu/dolphin)** is the emulator all of this is built on.
- **[YouGame](https://github.com/yougame-co/yg-dolphin)** wrote Orca, its rollback, session and direct links, for Brawl and
  Project+.
- **[Slippi](https://github.com/project-slippi)** is the reference for how rollback should feel. Orca took ideas and constants
  from it, not code.
- **[GGPO](https://www.ggpo.net)** made this kind of rollback known. Orca's time sync works the way GGPO's does.
- **[Brawlback](https://github.com/Brawlback-Team)**: YouGame's prototype before Orca was a fork of its Dolphin rollback branch
  (Project-Plus-Dolphin, GPL-2.0-or-later). Orca is a new fork of Dolphin with its own rollback code. About four lines in
  `HW/Memmap.cpp` that leave memory out of a snapshot follow Brawlback's, and are credited there.
- **The v-sync move** follows a Project+ code by hannesmann, Dan Salvato and Achilles.

The emulator is GPL-2.0-or-later ([COPYING](COPYING)). It isn't affiliated with or endorsed by YouGame, the Dolphin project or
Nintendo.
