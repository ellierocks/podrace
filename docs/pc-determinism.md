# Why two PC games stay the same

In co-op both PCs run the whole game and send each other only their controllers. That works if a game
step gives the same result on both, and if rollback puts back everything a step changed. This page
lists what a step reads and writes in the Japanese 1.0 `LegoStarwars.exe`, and what Podrace does
about each. Desync repair is the fallback for whatever the lists miss.

Addresses are the game's own. They come from a disassembly of the whole program and the PC symbol
map in lsw1-decomp (`build/pc_analysis/pc_jp_symbols.tsv`). A list made from the code finds what tests don't: the
`rand()` seed below was missing from rollback, and no automated run had ever shown it.

## What a step reads

| Input | Where the game reads it | How it is made the same |
|---|---|---|
| Frame time | `51f430`, called from `453be6`, `454f8b`, `4587ff`, `48ebd1` | Always 1/60 s (`fixed_step`) |
| `GetTickCount` | `4fe81c`, `4fe859`, `4fe8f0` (saving); `529080` and `5290a0` in the menus | Counted from game steps (`menu_clocks`) |
| `GetTickCount` | `529090`, only from the dialog for changing buttons (`4b4670`) | The dialog doesn't open in co-op (`synced_controls`) |
| `QueryPerformanceCounter` | `53a0e0` (sound, and the frame timing replaced above), `53a8a0` (starting Direct3D), `53df10` (movies) | Not read by the game's logic |
| Random numbers | Six seeds: `76b024`, `77a51c`, `77a624`, `789db0`, `798d5c`, `2c1b588` | Same start, and all saved for rollback |
| Controllers | `read_pad` | Both games get the pads they agreed on. Direct key reads at `41e7b2` and `45dbc0` are off |
| Loads in the background | One worker thread (`40120e`); `4188c5`, `41df4a`, `451c63`, `45382d` ask for files | Loaded on the frame that asks (`load_now`, `skip_worker`). [`ahead.c`](../Launcher/pc/ahead.c) may have read the next room's files and made its textures by then. The game still does the whole load on that frame, from the same bytes, in less time |
| Character animation bytes | `4f5480` calls `NuFileLoadBuffer` | Reuse complete loose-file reads by exact path for this game process. Each load still fills the game’s own buffer on the requesting frame. As with rollback, keep the installed assets unchanged during play. |
| Whether a sound has loaded | `4e63e0` | Always yes (`stream_ready`). Level music stays closed in the simulation and plays as output |
| Movies | `53cee1` | The opening one takes up to 300 steps with the pads of both players, so a skip is on the same step in both (`movie.c`). Podrace decodes the picture itself, for output only. The title screen's is skipped |
| Whether the window is active | `775aa0` | Always active (`keep_active`), because drawing uses random numbers |
| Addresses | Pointers in the game's own memory | The arena is at `0x20000000` in both |
| Who can be pushed | 64 flags that `432a80` passes to `4d2e10` and `4d38c0` without filling them in | Set to what the game usually finds there (`push_apart`); see below |
| Attachment points of some characters | 16 KB of joint matrices that `416a40` leaves on the stack without filling them all in | Cleared before each draw (`clear_joints`). Room 9, Invasion of Naboo's second, has such a character |
| Resolution, settings, graphics card | Drawing only | `all_effects` draws the same things on both; `--unlike` tests it |

The remaining clocks and sleeps are in the C runtime's start-up, D3DX, the sound thread and the movie
player. There is no `rdtsc` and no `timeGetTime`. The game has two threads of its own: the file worker and
sound.

`rand()` (`632399`, seed `789db0`) has one caller, `4c50af` in a function that moves particles
(`4c5050`). The seed sits among the C runtime's variables, which Podrace otherwise leaves alone.

### Who can be pushed

When two characters overlap, `4d2e10` moves them apart, and a flag for each says whether it stays put.
The caller, `432a80`, never sets those flags, and neither does the GameCube's (`80128D58`). The game
uses what earlier calls left on the stack. Logged over long runs in three rooms, that is the same almost
every time: the first and seventh characters can be pushed and the rest can't, so Player 1 gives way
and Player 2 doesn't.

The fifth depends on what was drawn and on what Podrace itself called. It was set in co-op and clear while
a replay played, so a recording of two linked games could drift from the run: a character was pushed in one and not in the
other. Podrace passes fixed flags with the usual values, in co-op, recordings and replays.

### Visitors in the diner

In room 123, `418810` picks a random character who isn't loaded yet whenever 1 MiB is left of the 10 MiB between `7995d0` and
`7995d4`. Measured with their models and animations, Qui-Gon (3) takes 1,198,032 bytes and Jedi Master Obi-Wan (5) 1,057,133. The
next largest, Leia (`7c`), takes 1,045,472 and fits. When an animation didn't fit, `4f5460` showed an error and went on with what
was in memory, which could crash. `load_visitor` takes back a pick that doesn't fit, so the game draws another random number on
the next step. It goes by the memory left alone, so both games do the same. No chapter's characters come near the limit, in Story
or Free Play.

### Intel and AMD

Adding, multiplying, dividing and square roots are exact on both. The x87 functions such as `fsin` and
the approximate SSE and 3DNow! instructions are not, so every one in the program was looked up:

| Instruction | Where | Result |
|---|---|---|
| `fsin` | `4a5e28`, fills the sine table at `338fc20` | Podrace fills it instead (`trig_table`) |
| `fsin`, `fcos`, `fptan` | `4b29a2`, `4b29fc`, `4b2dae`, the camera | Replaced (`camera_math`) |
| `fyl2x` | `4a62ec`, `4e6e86`, `4e6ead` | Volume and movies only |
| The rest, and every `rcpps`, `rsqrtps`, `pfrcp` and `pfrsqrt` | D3DX, from `541000` up | Used for shadows, debris and screen drawing |
| `log` and `pow` in the C runtime (`632820`) | `4a63f0`, `4e7e60`, D3DX | The SSE2 version, which is exact arithmetic, on every PC |
| `cpuid` | `52be43` | One flag is read (`3017560`), by drawing code (`4b1f30`) |

`pin_fpu` sets the same rounding and precision before every step. This has **not** been confirmed by a
recorded run between an Intel and an AMD PC.

## What a step writes

The program has one writable section, and its heap. Every page of the heap arena is watched and saved
when written. `terrain.c`'s blocks outside the arena are saved too. For the section, `image[]` in
[snapshot.c](../Launcher/pc/snapshot.c) lists what is saved. The 623 variables between its ranges were
sorted by what uses them, and the unclear ones read by hand.

Four were missing, and are saved since `LINK_COMPAT` 87:

| Variable | What it is | What could go wrong |
|---|---|---|
| `789db0` | The seed of `rand()` | Particles move differently after a rollback |
| `2ee1a64` | The clock of one system of timed animations (`4f0240`) | An event fires twice or never, because a replay moved the clock twice |
| `2f53e08` | The same for a second system (`50fd40`) | The same |
| `2f53df4` | How many entries the table at `33237c0` has | The table goes back and its length doesn't |

The rest are left out for these reasons:

| Variables | Why |
|---|---|
| `7a5380` | Counts drawn frames. Only its difference is used, and that is saved (`799600`) |
| `2fca074` | Never read |
| `3385d20`, `3015040` | Written before they are read, every time |
| `2c006c0`, `2ee1a54`, `2ee6304`, `2ee6320`, `2f52100`, `2c13fec` | Set by a load, which rollback never crosses |
| `3014d54`, `3015070`–`3017560`, `2ee1838`–`2ee2238`, `3312700`–`331f82c`, `338f7e0`, `77c0d4`, `2fcb578`–`2fcbae4` | Drawing: Direct3D objects, texture animation, text and queues |
| `2c1c028`, `2e144c8`, `2e14cf0` | Sound |
| `300a000`–`300a0ff`, `2c005f8`–`2c00688` | Screen and device settings |
| `78afc0`, `2f519f8`, `77c2a8`–`77c2b8`, `3015000`–`301503f` | File loader, file parser and heap bookkeeping during loads |
| `775aa0` | Whether the window is active; see above |
| `3291400`–`3293aff`, `+30` of an entry | Where a collected stud flies to on the counter. It is worked out from the screen's size, so its last bits can differ between two PCs. Only drawing reads it |
| `789da0`–`78afc0` apart from `789db0`, `33afce0` up | The C runtime |

Between steps, `ahead.c` asks the game which part of a room the players are about to walk into (`4a9a40`), to begin a step with a load early.
That search writes `775fb4`, `79bac0`–`79bad7` and `338fb00`–`338fc0f`, and `ahead.c` puts all three back.

### What a picture needs besides

Rollback only has to put back what the next steps go by. A jump in a PC replay shows one picture right away, and that
goes by more. Comparing pictures after a jump with the same ones played straight through, in every room, gave this list.
A replay's moments have all of it ([`replay-cache.c`](../Launcher/pc/replay-cache.c),
[`replay-graphics.c`](../Launcher/pc/replay-graphics.c)):

| What | Where | Without it |
|---|---|---|
| Material lists, texture animation, and what an earlier picture left in the queue of things to draw | `extra[]` in `replay-cache.c` | Wrong textures, and walls that don't show in the floor |
| How a room is lit, and what it reflects | `300a020`, `300a060`–`300a0c3`, `300a508` | No reflections or shadows, or light that blooms where it shouldn't |
| The camera | 104 bytes on the game's heap, from `32b74a0` | Things far away are missing, as each step draws only as far as the one before said |
| Textures, meshes and shaders | Direct3D. In a replay, the game has stand-ins for them that never change | Empty rooms |
| What shiny characters reflect | `300a4ec`, a small copy of the last picture that had one | A silver droid reflects another place |
| The exposure in rooms with HDR, such as the podrace | `2c1b684`, two pictures of a single pixel | Up to 90 levels too bright. Each step goes only 3% of the way |
| The picture behind a pause menu or a wipe | The texture that `4559c0` copies the screen to | Another place behind the menu |
| The camera and texture filter of an opening text | Direct3D. The text sets them once, before its first step | Blurred letters in the wrong place |

A video's games start at such moments too, and go on with what was playing. That is in each moment as well
([`replay-audio.c`](../Launcher/pc/replay-audio.c)):

| What | Where | Without it |
|---|---|---|
| Each sound that is playing, and how far it is | 200 entries at `2e14cfc`. How far it is comes from the mixer that a video's sound is made with (`soft-sound.c`) | Engines and droids fall silent, until the game starts them again |
| The music and the sound of a place | Two streams at `2ee0e9c`, with the last three parts that were read from each file | The track starts again, or is a little early or late |
| Which sounds are loaded | 800 entries at `2e1691c`. They stay loaded through later rooms, until the game drops all of them at once | A door that only an earlier room had loaded makes no sound |
| The recording's time, and how much sound was made by then | `soft-sound.c` | Sounds begin up to a 48,000th of a second off |

A lost device takes with it what only the graphics card has. A replay then goes back to the last moment and comes to the
same step again.

If a picture is wrong only after a jump, and right again a step later, it shows something of the step before. If it stays
wrong, the moment lacks something that belongs in this list.

## When they differ anyway

[Repairing a desync](../Launcher/pc/README.md#repairing-a-desync) covers how. In short: a difference in a room
is repaired in that room. Before a load or a save, both games first compare every step up to it. One
in a cutscene or the opening crawl, where there is nothing to repair from, is repaired as the next room
begins.

A repair also needs both games to have begun this room's history on the same frame. Until `LINK_COMPAT` 164, a
partner's press in a menu that started a load at once could arrive so late that a game was already past it.
That game reached the load while replaying and saved nothing for the rest of the replay, so its history began a few
frames later than the partner's, and every repair was refused until the next load. `link.c` now begins a
history on the first step that can have one, replayed or not. `pair.py` fails any run where the two differ, and
`checks.py saves` repeats the case (`late-press`).

A repair has to tell addresses from numbers too, as the host's address of a system object means nothing to the
guest. The game packs decimal numbers at odd places, and in room 27 (Podrace) the end of one and the start of the
next came to `14990008`, where the host had a real object. The guest had none to match it with, so it refused every
attempt. The host now sends such a word as it is, and the guest uses it if it holds a number there itself. It
still keeps its own object if it has one, and refuses if it has nothing there. `repair-test.c` covers each case.

A repair in real play is a bug. File an issue with both logs, and add the cause here.

## What isn't covered

- `checks.py` runs the sync test in every room of all three episodes with both players taken to their opponents,
  bosses included, and from each room into what comes after it. A room gets about 25 seconds. That isn't a
  played run: puzzles, minikits and long stays in one room are only covered by chance.
- Repairs have been forced in every room of Episode I, and in none of Episodes II and III.
- The variables were sorted from the disassembly, not from matched decomp source. Functions that
  lsw1-decomp hasn't named were read as machine code.
- Reads of memory that was never written were not searched for. Both games use the same addresses and
  load the same files in the same order, so such a read should see the same bytes, but that is an
  argument and not a check.
- No recorded Intel against AMD run.
