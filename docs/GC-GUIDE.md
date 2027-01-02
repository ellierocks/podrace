# Playing the GameCube version

How to set up Podrace for the GameCube version of *LEGO Star Wars: The Video Game* and play it, alone or online. The PC
version has [its own guide](PC-GUIDE.md), in the same order.

## You need

- **Your own copy of the USA disc**, `GL5E4F`, as an ISO, GCM, RVZ, WIA or CISO file. Podrace never downloads or shares
  the game. To make a file from your disc, see [Dolphin's guide](https://dolphin-emu.org/docs/guides/ripping-games/): Podrace
  can't do that. Podrace plays revision 0 of the disc. For co-op, both of you need the same revision; the room says when they differ.
- **Windows 10 or later**, or **Linux** on x86-64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, SteamOS 3 and later).
- **A controller or the keyboard.** A GameCube controller on an adapter works best.
  [Most others work too](CONTROLS.md#what-you-can-play-with).

You don't need Dolphin. Podrace has its own emulator, and doesn't touch a Dolphin you already have.

## Set up

1. [Install Podrace](../Readme.md#install) and open it.
2. Choose **GameCube** at the top of the sidebar. **Play** takes you through four steps, and goes on where you were if you
   close Podrace halfway:
   1. **Find your game.** Click **Choose file…** and pick your disc image.
   2. **Your name**, as your partner sees it. Solo runs don't need one.
   3. **Your controls.** A GameCube controller, a gamepad and the keyboard all work already.
   4. **Try it.** Start the game, check the picture, sound and controls, then close it.

**Change setup** at the top of **Play** brings the steps back.

The first start compiles the game's shaders, which can take a minute. It happens again after you change the graphics
settings or update the graphics driver. While no game runs, Podrace does it by itself in the background.

**Share your shaders?** comes up after your first game. If you click **Share**, Podrace sends the list of shaders your game
compiled after each run, so that other players' games can compile them before a run and stutter less. The list has no names,
saves or inputs. You get what others shared either way. To change it later, use *Settings → Online → Share shaders*.

## Play

- **Alone:** click **Start a run** under **Solo**. The game reads your controller on the frame it runs, with no added input
  delay. A second player can join on the adapter's port 2, or with the keys or gamepad set for port 2.
- **Together:** open a room, or join one with a code. [Playing co-op](CO-OP.md) has the steps.

**Ctrl+Shift+R** is the console's reset button. Hold it briefly. In a room, both games reset on the same frame.

To end a run, click **Stop** or close the game window. It's saved to [Replays](REPLAYS.md), unless you turn **Save a replay**
off. Turn on **Practice** beside it when you aren't doing a run, and the replay [says so](REPLAYS.md#practice).

## Saves

What you save in the game is there in your next run, alone or in a room you host. It's on a memory card of Podrace's own,
which starts out blank. Your own Dolphin's cards are never touched. To save quickly, buy something in the Diner: the game
opens its save menu after a purchase. Once there is a save on the card, the title menu starts on **Load Game** instead of
**New Game**.

**Start from** picks another start:

- **New memory card** is blank in every run, and what you save on it isn't kept.
- **Free Play and Minikit Rush** is [speedrun.com's save](https://www.speedrun.com/lsw/resources) for those categories. Load
  it from the game's menu. Every run starts from it afresh, and your own saves aren't changed.

If the game closes in the middle of a Free Play or Minikit Rush run, tick **Continue my last run** under **Start from**
to go on from what you last saved in it. That counts for one run, and the next starts afresh again.

In a room the host's saves and choice count, and the host keeps the progress.

## Loads

A level loads as it does on a Wii with the disc, so your times can be compared with a console's. That was measured for the
17 level loads. Loads between rooms and back to the Diner are close but not all the same: against one Wii, a load that runs
behind the first cutscene was 36 frames shorter, and the way back to the Diner after a chapter 32 longer
([the numbers](../LSW1.md#loads-against-a-real-wii)).

**Fast loads** on the **Mods** page leaves the disc's delays out, for NoCuts runs that allow it. In a room the host picks
it. It turns itself off in each new room and when Podrace restarts, so you don't record a run with it by accident.

## Controls

[Controls](CONTROLS.md) has the default buttons and keys, how to change them or bring them over from Dolphin, and how to set up a
[GameCube adapter](CONTROLS.md#gamecube-adapter) and make it faster.

### Stick calibration and dead zone

**Stick** on the **Controls** page calibrates a stick that drifts or is worn, and sets how far you push it before it counts.
[How to do it](CONTROLS.md#stick-calibration-and-dead-zone).

## Mods and Gecko codes

[Mods](MODS.md) lists what comes with Podrace, such as a room timer, an input display and room retry, and says how to add Gecko
codes and mods of your own. **Nametags** is on at first. In a room the host picks everything for both of you.

## Display

These are under *Settings → Game → Display*, and count from the next run. They only change what your own computer draws, so in a
room each of you picks your own.

- **Graphics backend:** start with Direct3D 11 on Windows and Vulkan on Linux.
- **Internal resolution:** how sharply the game draws. 1× is the original.
- **Aspect ratio**, **Anti-aliasing** and **Texture filtering** are as in Dolphin.
- **Fullscreen**, or **Alt+Enter** in the game.

To see your frame rate and ping, turn on the **Frame rate and ping** mod.

## Performance

Start with a solo run, with the **Frame rate and ping** mod on, which shows how many of the 60 frames a second you get. Compare
settings in the same part of a level. If only co-op stutters, see [Playing co-op](CO-OP.md#if-only-co-op-stutters).

**If solo stutters too,** it's this computer:

- **Graphics backend:** if Direct3D 11 hitches, try Vulkan.
- **Internal resolution:** 1× is the lightest. Leave **Anti-aliasing** off.
- **Shader mode** under *Settings → Advanced*: leave it on **Hybrid ubershaders**.
- **Laptops:** plug it in, and pick the fastest power mode.
- **Two graphics cards, on Windows:** add `podrace-emu.exe` under *System → Display → Graphics* in Windows' settings and
  choose **High performance**.
- **Background recording and overlays:** try without them.

**For the least input delay:**

- Run your screen at its highest rate, and don't force VSync in the driver. It stops tearing but adds delay.
- On NVIDIA with Direct3D 11, try **Low Latency Mode** on **On** for `podrace-emu.exe` in the NVIDIA Control Panel.
- Use a [faster adapter rate](CONTROLS.md#gamecube-adapter).

## Settings worth knowing

| Where | What |
|---|---|
| *Game → On screen* | The emulator's messages |
| *Game → Sound and input* | Volume, and **Background input**, which keeps the controller working while another window is in front |
| *Online* | Room server, hosting port, and **Share shaders** |
| *Advanced* | Shader options, STUN and TURN servers, a custom emulator, logs, and **Open Podrace Dolphin** for the emulator's own options. Close it before a run |

Changes count from the next run.

## What's different from the original

Levels, cutscenes and gameplay are the original game's. Podrace changes how it runs:

- **It answers sooner.** In the Diner the game takes about 5 ms of its own time from a press to the picture that shows it,
  instead of 32. That is worked out inside the emulator: nobody has measured it from a real press to a real screen yet. What
  your controller, your screen and the input delay of a co-op run add comes on top.
- **The picture** can be sharper than a console's.
- **The title screen's own movie**, which plays when nobody touches the game, is left out.

## If something goes wrong

[Troubleshooting](TROUBLESHOOTING.md) explains each message, [how a run ended](TROUBLESHOOTING.md#how-a-gamecube-run-ended) and
[how to report a problem](TROUBLESHOOTING.md#reporting-a-bad-run). Save the report before you start many more runs, and have
your partner do the same.
