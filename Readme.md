<img src="assets/header-podrace-menu.jpg" alt="Podrace, a Dolphin fork for rollback co-op in LEGO Star Wars: The Video Game. Two players in the Diner have blue ellie and green P2 nametags above their characters.">

Podrace is online co-op for **LEGO Star Wars: The Video Game**, on **GameCube** and **PC**, made for speedruns.
Each player runs the game on their own computer. Only button presses travel between the two, and rollback hides the
delay, so both games stay the same frame for frame.

**[Download the latest release](https://github.com/ellierocks/podrace/releases/latest)** for Windows or Linux.
Then follow the guide for your version of the game: **[GameCube](docs/GC-GUIDE.md)** or **[PC](docs/PC-GUIDE.md)**.

## What it does

- **Co-op with rollback**, over a direct link between the two players. A four-letter code starts a room, and most
  homes need no port forwarding.
- **Solo runs** with no added input delay.
- **Replays** of every run: jump anywhere, step frame by frame, see your splits, and
  [save the run as a video](docs/REPLAYS.md#save-it-as-a-video).
- **Watching live:** people with a code see your run in [their own copy of the game](docs/STREAMING.md).
- **Mods** for both versions, such as a room timer, an input display and room retry, and
  [a kit to make your own](docs/README.md#making-mods).
- **Loads you can compare.** The GameCube version loads as a Wii does with the disc.
- **Recording on a real Wii** with [Podrace for Wii](docs/podrace-wii.md) from the Homebrew Channel, or with
  [`podrace.dol`](docs/podrace-dol.md) from Swiss.

## What you need

| | GameCube | PC |
|---|---|---|
| **Game** | Your own USA disc, `GL5E4F`, as an ISO, GCM, RVZ, WIA or CISO | Your own Japanese 1.0 release, the one without SecuROM |
| **Windows** | 10 or later | 10 or later |
| **Linux** (x86-64, glibc 2.35 or newer) | Ubuntu 22.04, Debian 12, SteamOS 3 and later | The same, with [Wine](docs/PC-LINUX.md) |

A GameCube controller on an adapter, a gamepad and the keyboard all work. Podrace never downloads or shares the game.

## Quick start

1. **Windows:** run the `.msi`, which needs no administrator, and offers a desktop icon. Podrace isn't signed,
   so your browser and Windows may warn about it: if the file came from the release page, keep it, then click **More info**
   and **Run anyway**. **Linux:** unzip the `linux-x64` zip (not the one ending in `-update`) and start
   `podrace`, which offers to add itself to your apps and desktop.
2. Choose **GameCube** or **PC** at the top of the sidebar and follow the four steps on **Play**.
3. To play alone, click **Start a run** under **Solo**.
4. To play together, one of you clicks **Open a room** and sends the code. The other enters it and clicks **Join**. You
   both click **I'm ready**, and the host clicks **Start the run**.

**Only play with people you trust.** Your partner's computer can see your IP address, and in a PC room the host's game
can change yours.

## Help

[Troubleshooting](docs/TROUBLESHOOTING.md) explains the launcher's messages. If something went wrong, click **Save a
report…** under *Settings → Updates and help* and attach the zip to an
[issue](https://github.com/ellierocks/podrace/issues). It holds your settings, logs and player name, but not the
room's chat or code. The games' logs can show your home folder's name, so look through them before you post it in public.

The game's leaderboards and rules are on [speedrun.com](https://www.speedrun.com/lsw). **Leaderboards** and **Rules and
guides** in Podrace's sidebar open them. **Donate on Ko-fi** there is for supporting Podrace.

[All the guides](docs/README.md) are in one list, for players, mod makers and developers.

## How it works

Podrace's emulator is built on [YG Dolphin](https://github.com/yougame-co/yg-dolphin) (Orca), YouGame's rollback
fork of [Dolphin](https://dolphin-emu.org). At one point in every frame it saves the whole emulated console. When a
partner's input arrives late, it goes back and plays the frames since then again without drawing them. The PC version
does the same to the PC game itself, through a DLL.

The two games link directly over UDP. The room server only swaps room codes and connection details, and never carries
the game. Podrace's own runs on Cloudflare, and you can [host one yourself](docs/SELF-HOSTING.md).

## License

GPL-2.0-or-later, like Dolphin ([COPYING](COPYING), [LICENSES/](LICENSES)). Podrace is an
unofficial fan project, not affiliated with YouGame, the Dolphin project, TT Games, LucasArts, LEGO
or Nintendo. The launcher's lettering is [Podrace Menu](assets/fonts/README.md), based on the
game's menu font, whose letterforms belong to LEGO and Lucasfilm and are outside the GPL.
