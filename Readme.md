<img src="assets/header-podrace-menu.jpg" alt="Podrace, a Dolphin fork for rollback co-op in LEGO Star Wars: The Video Game. Two players in the Diner have blue ellie and green P2 nametags above their characters.">

Podrace is rollback netplay for **LEGO Star Wars: The Video Game** on **GameCube** and **PC**, built for
solo and co-op speedruns. Both players run the game on their own computer, inputs go peer to peer, and
rollback keeps the two games frame-for-frame identical. The GameCube game runs in a Dolphin fork, the
PC game by itself.

**[Download the latest release](https://github.com/ellierocks/podrace/releases/latest)** for
Windows (`.msi` installer or zip) or Linux x86-64. Bring your own game: the USA GameCube disc
(`GL5E4F`) or the Japanese 1.0 PC release. New to the PC version? Start with the
**[PC guide](docs/PC-GUIDE.md)**.

## Features

**The PC version**

- Online co-op with rollback on Windows and Linux, from the host's saves. Both games restart together
  with **Ctrl+Shift+R**.
- A steady 60 fps in 4:3, special effects on any graphics card, and Xbox, PlayStation and GameCube
  controllers.
- Built-in mods on the **Mods** page (**Baby menu**, **Nametags**, **Room timer**, **Input display**,
  **Room retry**, **Hide scenes**, **English menus**, **Nocuts Noships**), plus custom code or texture
  mods from `.zip` files.
- Replays that check whether a run's inputs alone reproduce it, with seeking, speeds, frame stepping,
  room splits and combined save-and-reset runs. Any of them can be saved as an MP4 video.
- Watching a run live, in your own game, with a code from whoever plays it.

The rest of this list is about the GameCube version, though rooms, updates and solo play work the same
way on both.

**Co-op the way runs need it**

- A fresh shared memory card in slot A for each run, so you can save as on a console.
- A synced reset (**Ctrl+Shift+R**): both games reset on the same frame, for episode-end skips.
- Player names above each character (the **Nametags** mod, on at first).

**Timing you can compare**

- Disc loading uses the timing of a Wii playing the GameCube disc with Emulate Disc Speed on.
- Lower input latency than stock Dolphin. An earlier frame hook and a moved v-sync wait take a
  press to the frame that shows it from 32 ms to under 5 ms (emulated time, before input delay).

**Lobbies**

- Four-letter room codes, with no port forwarding for most home connections.
- The lobby checks the disc and co-op compatibility before **I'm ready** turns on. The host
  controls player port swaps, mods, active Gecko codes and rollback settings.
- Included Gecko codes (Baby Menu, Cutscene Pausing, No Title Movie, Nocuts Noships 3.9 and Only Barrel)
  and built-in practice mods (**Room timer**, **Input display**, **Room retry** and **Hide scenes**), all
  off at first, plus importing your Dolphin mappings, Gecko codes and custom `.zip` mods.
- Port 1 defaults to the GameCube adapter. The launcher can also
  [set the adapter polling rate on Windows](Launcher/README.md#gamecube-adapter).

**Replays and solo**

- Every run saves as a single compact, crash-durable file (`.podrace` on GameCube, `.podrace-pc` on PC)
  with inputs, metadata, mods and room splits. Both games share the same replay controls: play/pause,
  frame stepping, `0.25x` to `8x` speed, a timeline with room/level/load/pause/desync markers,
  watching from any chapter, room or time, and keyboard and controller shortcuts.
- Multi-segment save-and-reset runs can be bundled into a single `.podrace-run` archive with continuity
  checks and Any% timing (automatic on PC when continuing from a matching save, or with **Combine…**). On
  GameCube, starting a New Game splits into a fresh replay file so mid-run resets stay in one run.
- **Solo** runs on one machine with no added input delay, with separate **Save co-op runs** and
  **Save solo runs** switches under **More** on **Replays**. On GameCube a second player can join on the adapter's port 2,
  or with the keys or gamepad set for Port 2.

**Updates**

- The launcher updates itself from GitHub releases. Compatible launcher-only hotfixes can apply
  on close from a small download, including on Windows installer copies. Updates preserve your
  settings, codes and replays.

## Requirements

- **Game:** your own disc image of the USA GameCube release, `GL5E4F` (ISO, GCM, RVZ, WIA or CISO), or the
  Japanese 1.0 PC release, installed. Podrace never downloads or shares either.
- **Windows:** Windows 10 or later, x86-64.
- **Linux:** x86-64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, SteamOS 3 and later).
  The PC version also needs [Wine](Launcher/README.md#requirements-by-distribution).
- **Controller:** a GameCube controller on an adapter, a gamepad, or the keyboard. Set up keys and
  gamepad buttons for ports 1 and 2 on the launcher's Controls page. On Windows an adapter needs the
  WinUSB driver once, which that page can install.
- **Network:** most home connections link directly. See
  [connecting](Launcher/README.md#connecting) for strict NAT.

## Quick start

1. On **Windows**, run the `.msi` installer (no administrator needed), or extract the full ZIP
   and start `podrace.exe`. On **Linux**, extract the full ZIP and start `podrace`.
2. Choose **GameCube** or **PC** at the top of the sidebar and follow the four steps on **Play**: find your
   game, enter your name, pick your controls and try it.
3. One player clicks **Open a room** and sends the four-letter code. The other enters it and clicks
   **Join**.
4. Both click **I'm ready**. The host clicks **Start the run**.

Only join people you trust: your partner's computer can see your IP address, and in a PC room the host's
game can change yours.

The GameCube game's first start compiles its shaders, which takes about a minute. To run alone, click
**Start a run** under **Solo** instead.

[Launcher/README.md](Launcher/README.md) is the full guide: input delay, saving, room servers,
mods, Gecko codes, replays and settings.

## Performance and input latency

This section is about the GameCube version. For the PC version, see
[its guide](docs/PC-GUIDE.md#if-something-goes-wrong).

Start with a solo run and turn on **Settings → Game → On screen → Frame meter → FPS, frame time and graph**.
Use the same section of a level when comparing settings. If solo runs are smooth but co-op hitches,
turn on **Connection stats → Ping, delay and rollbacks** to see whether the hitches line up with
rollbacks or ping spikes.

### Podrace settings

- Start with Direct3D 11 on Windows or Vulkan on Linux and leave **Hybrid ubershaders** enabled.
  Podrace defaults to **1x (480p)** internal resolution with anti-aliasing **Off**. Try Vulkan
  on Windows if Direct3D 11 hitches. Compare after the shader cache warms up.
- Leave **Fast loads** off for Wii-comparable load timing.
- In co-op, use wired Ethernet if available and pause large downloads or uploads. Start with
  **Auto** input delay. If frequent rollbacks cause hitches, the host can try a higher fixed
  delay. Each extra frame trades immediate response for fewer rollbacks.
- If you use a GameCube adapter, **Controls → GameCube adapter** shows the polling rate.
  See the [adapter setup guide](Launcher/README.md#gamecube-adapter) for higher polling rates.

### Windows and Linux settings

- **Windows graphics preference.** On a PC with integrated and dedicated graphics, add
  `podrace-emu.exe` under **Settings → System → Display → Graphics** and select **High performance**.
  On Windows 11, leave **Optimizations for windowed games** on if available for windowed or
  borderless Direct3D 11. [Microsoft's graphics settings guide](https://devblogs.microsoft.com/directx/updates-in-graphics-and-gaming/)
- **NVIDIA Low Latency Mode (Windows).** With Direct3D 11, open **NVIDIA Control Panel → Manage 3D
  settings → Program Settings**, add `podrace-emu.exe`, and try **Low Latency Mode → On**. Try
  **Ultra** if frame pacing stays steady. This limits queued frames in Direct3D 11. On other backends,
  start with the driver defaults. [NVIDIA Control Panel reference](https://www.nvidia.com/content/Control-Panel-Help/vLatest/en-us/mergedProjects/nv3d/Manage_3D_Settings_(reference).htm)
- **Display.** Select the highest stable refresh rate your monitor supports in your OS display
  settings. Leave driver VSync application-controlled for the low-latency baseline. Forcing VSync
  can reduce tearing and add input latency.
- **Power.** Plug in laptops. If clocks drop during play and frame times suffer, try **Best
  performance** in Windows power settings or **Performance** in your Linux desktop's power
  settings, where available. Higher power settings can increase heat and fan noise.
- **Background capture.** If you see periodic frame-time spikes, try turning off background
  recording and unused overlays. On Windows, background recording is under **Settings → Gaming →
  Captures → Record what happened**.

## Troubleshooting

- **Stuck on "Finding a path to your partner…"**: you're both behind strict NAT (CGNAT, some mobile
  and campus networks). Connect through [Tailscale](https://tailscale.com) or another VPN or, for the
  GameCube version, set a TURN relay under *Settings → Advanced*.
- **The room says someone needs a newer Podrace**: whoever it names restarts Podrace to update.
- **There's no I'm ready**: the panel at the top of the room says what's in the way and what to do about it.
- **The game stutters on a long-distance link**: check **Ping, delay and rollbacks** and try raising input
  delay if rollback spikes coincide with the stutter.
- **The run ends with a desync**: turn off any Gecko code or added mod that rewrites the game's code while
  it runs. Try the run with custom Gecko codes and added mods disabled to isolate the cause.

[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) explains the launcher's messages and what
a report holds. Bugs and questions go in
[issues](https://github.com/ellierocks/podrace/issues); attach the zip from **Save a report…**,
in the room after a bad run or under *Settings → Updates and help*.

## How it works

Podrace is built on [YG Dolphin](https://github.com/yougame-co/yg-dolphin) (Orca), YouGame's
rollback core for Brawl and Project+. At one point in every frame it snapshots the whole emulated
console. Each player's pad goes in at the controller hardware, and when a partner's input arrives
late, the emulator rewinds and re-runs the frames without drawing them. LSW1's drop-in co-op is
already two controllers on one console, so co-op needs only a disc profile with the game's frame
boundary.

- **The link** is direct UDP between the two emulators (ICE and STUN through libjuice), with IPv4
  and TURN fallbacks and a key both players derive.
- **The room server** only swaps room codes and connection details; it never carries game traffic.
  Podrace's own runs on Cloudflare, and you can host one on your computer, run `podrace-server`, or
  deploy a free Worker: see [hosting your own room server](docs/SELF-HOSTING.md).
- **The launcher** (Rust, egui) runs the lobby and starts both emulators together, from the same
  frame on a blank card.

[LSW1.md](LSW1.md) covers the game profile, the latency work, saving, the synced reset and the
transport. [ORCA_ARCHITECTURE.md](ORCA_ARCHITECTURE.md) and [ORCA.md](ORCA.md) cover the rollback
core. Building from source is in [Launcher/README.md](Launcher/README.md#building).

## License

GPL-2.0-or-later, like Dolphin ([COPYING](COPYING), [LICENSES/](LICENSES)). Podrace is an
unofficial fan project, not affiliated with YouGame, the Dolphin project, TT Games, LucasArts, LEGO
or Nintendo. The launcher's lettering is [Podrace Menu](assets/fonts/README.md), based on the
game's menu font, whose letterforms belong to LEGO and Lucasfilm and are outside the GPL.
