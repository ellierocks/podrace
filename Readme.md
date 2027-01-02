<img src="assets/header-podrace-menu.jpg" alt="Podrace: rollback co-op in LEGO Star Wars: The Video Game, on GameCube and PC. Two players in the Diner have blue ellie and green P2 nametags above their characters.">

Podrace is online co-op for **LEGO Star Wars: The Video Game**, on **GameCube** and **PC**, made for speedruns. Each player
runs the game on their own computer, and only button presses travel between the two. **GGPO-style rollback**, the technique
that fighting games use, hides the time they take to arrive and keeps both games the same, frame for frame.

**[Download the latest release](https://github.com/ellierocks/podrace/releases/latest)** for Windows or Linux, then follow
the guide for your version of the game: **[GameCube](docs/GC-GUIDE.md)** or **[PC](docs/PC-GUIDE.md)**.

## What it does

On both versions:

- **Co-op with rollback**, over a direct link between the two players. A four-letter code starts a room, and most homes need
  no port forwarding.
- **Solo runs** with no added input delay.
- **Replays** of every run: jump anywhere, step frame by frame, see your splits, and
  [save the run as a video](docs/REPLAYS.md#save-it-as-a-video).
- **Watching live:** people with a code see your run in [their own copy of the game](docs/STREAMING.md).
- **[Mods](docs/MODS.md)**, such as a room timer, an input display and room retry, and
  [a kit to make your own](docs/README.md#making-mods).
- **[Controllers](docs/CONTROLS.md)** for GameCube, Xbox and PlayStation, or the keyboard, with calibration for a worn stick.

## GameCube and PC

| | GameCube | PC |
|---|---|---|
| **Your own copy of** | The USA disc, `GL5E4F`, as an ISO, GCM, RVZ, WIA or CISO | The Japanese 1.0 release, the one without SecuROM |
| **What runs it** | Podrace's own emulator, built on Dolphin. You don't need Dolphin itself | The game itself, with Podrace's code added as it starts. On Linux, in a [Wine](docs/PC-LINUX.md) that Podrace gets for you |
| **Rollback** | Saves the whole console as you play, and goes back up to 12 frames | Saves the game's memory as you play, and goes back up to 8 frames |
| **Loads** | Level loads as long as on a Wii with the disc, so your times compare with a console's | As fast as your PC |
| **Only here** | Gecko codes, and recording on a real Wii with [Podrace for Wii](docs/podrace-wii.md) or [Swiss](docs/podrace-dol.md) | [English menus](docs/MODS.md), and a [time without loads](docs/REPLAYS.md#whether-a-run-is-complete) for each run |
| **Guide** | [Playing the GameCube version](docs/GC-GUIDE.md) | [Playing the PC version](docs/PC-GUIDE.md) |

Both need **Windows 10 or later**, or **Linux** on x86-64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, SteamOS 3 and
later). A Windows and a Linux PC can play together. A GameCube and a PC player can't. Podrace never downloads or shares the
game.

## Install

**Windows:** run the `.msi` from the [latest release](https://github.com/ellierocks/podrace/releases/latest). It needs no
administrator, and offers a desktop icon. Podrace isn't signed, so your browser and Windows may warn about it. If the file came
from that page, choose **Keep** in the browser, then click **More info** and **Run anyway**.

**Linux:** unzip the `linux-x64` zip (not the one ending in `-update`) into a folder where it can stay, and start `podrace`. It
offers to add itself to your apps menu and desktop.

Podrace updates itself from then on. [What each file there is](docs/TROUBLESHOOTING.md#the-files-on-the-release-page).

## Play

1. Choose **GameCube** or **PC** at the top of the sidebar and follow the four steps on **Play**.
2. **Alone:** click **Start a run** under **Solo**.
3. **Together:** one of you clicks **Open a room** and sends the code. The other enters it and clicks **Join**. You both click
   **I'm ready**, and the host clicks **Start the run**. [Playing co-op](docs/CO-OP.md) has the rest.

**Only play with people you trust.** Your partner's computer can see your IP address, and in a PC room the host's game
can change yours.

## How it works

Online, your partner's presses always arrive a little late. Waiting for them would make your own controls feel heavy. Podrace
uses rollback instead, which [GGPO](https://www.ggpo.net) made known in fighting games: the game guesses that your partner
keeps holding what they held, and goes on. When a guess was wrong, it goes back to that frame, plays the frames since then
again with the right inputs, and only then shows the next picture.

Each version has rollback that was written for it, and not GGPO's own library:

- **GameCube:** the emulator saves and restores the whole console. It's built on
  [YG Dolphin](https://github.com/yougame-co/yg-dolphin) (Orca), YouGame's rollback fork of [Dolphin](https://dolphin-emu.org).
- **PC:** a DLL in the game saves and restores its memory, and has the game's own code play the frames again. It's Podrace's own,
  and works the same on Windows and in Wine.

[How rollback works](docs/ROLLBACK.md) explains more.

The two games link directly over UDP. The room server only swaps room codes and connection details, and passes a run on to
people who watch it live. Podrace's own runs on Cloudflare, and you can [host one yourself](docs/SELF-HOSTING.md).

## Help

[Troubleshooting](docs/TROUBLESHOOTING.md) explains the launcher's messages. If something went wrong, click **Save a
report…** under *Settings → Updates and help* and attach the zip to an
[issue](https://github.com/ellierocks/podrace/issues). It holds your settings, logs and player name, but not the
room's chat or code. The games' logs can show your home folder's name, so look through them before you post it in public.

The game's leaderboards and rules are on [speedrun.com](https://www.speedrun.com/lsw). **Leaderboards** and **Rules and
guides** in Podrace's sidebar open them. **Donate on Ko-fi** there is for supporting Podrace.

[All the guides](docs/README.md) are in one list, for players, mod makers and developers. To work on Podrace itself, start
with [Contributing](Contributing.md).

## License

GPL-2.0-or-later, like Dolphin ([COPYING](COPYING), [LICENSES/](LICENSES)). Podrace is an
unofficial fan project, not affiliated with YouGame, the Dolphin project, TT Games, LucasArts, LEGO
or Nintendo. The launcher's lettering is [Podrace Menu](assets/fonts/README.md), based on the
game's menu font, whose letterforms belong to LEGO and Lucasfilm and are outside the GPL.
