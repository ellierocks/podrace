# Playing the PC version

How to set up Podrace for the PC release of *LEGO Star Wars: The Video Game* and play it, alone or online. The GameCube
version has [its own guide](GC-GUIDE.md), in the same order.

## You need

- **Your own copy of the Japanese 1.0 PC release**, installed or just its files: a copied game folder works anywhere, as long
  as `LegoStarwars.exe`, `binkw32.dll` and `lego_data` are in it. Podrace only accepts that `LegoStarwars.exe`, because the
  other PC releases have SecuROM copy protection. It checks the file for you: **Play** says **Japanese 1.0**, or **Not the
  Japanese release**. Podrace never downloads or shares the game.
- **Windows 10 or later**, or **Linux** on x86-64 with glibc 2.35 or newer and a Vulkan driver:
  [what it needs](PC-LINUX.md). You don't have to install Wine.
- **A controller or the keyboard.** [What works](CONTROLS.md#what-you-can-play-with).

The game is in Japanese. The [English menus](MODS.md) mod puts its menus, prompts, names and shop in English, and the setup
offers it. Story text and hints stay Japanese.

You don't need to patch the game for more memory or set which processor cores it uses. Podrace does both on a private copy of
the `.exe`, and leaves your game folder alone. Only the game's options file, `SWLEGO.BIN`, is updated after a co-op run you
host.

## Set up

1. [Install Podrace](../Readme.md#install) and open it.
2. Choose **PC** at the top of the sidebar. **Play** takes you through four steps, and goes on where you were if you close
   Podrace halfway:
   1. **Find your game.** On Linux, Podrace offers the copy it finds. Otherwise click **Choose folder…** and pick the folder
      with `LegoStarwars.exe`.
   2. **Your name**, as your partner sees it. Solo runs don't need one.
   3. **Your controls.** Press a button on the controller you want, then click **Use this controller**. With **Use the keyboard
      for now**, the keyboard works, and so does the first controller you press a button on in the game. On Linux, click
      **Look for controllers** first if it's there.
   4. **Try it.** Tick **Menus in English** if you want them. Start the game, check the picture, sound and controls, close it,
      then click **Yes, I'm ready**. On Linux the first start takes longer, while Podrace sets up its own Wine folder.

**Change setup** at the top of **Play** brings the steps back.

## Play

- **Alone:** click **Start a run** under **Solo**. There is no added input delay. A second player can join with F2, or with
  Start on a second controller.
- **Together:** open a room, or join one with a code. [Playing co-op](CO-OP.md) has the steps. In the diner, the guest
  presses Start to join, or F2 or Esc on the keyboard.

**Windows asks about the firewall the first time you play online.** Allow `LegoStarwars.exe`, or your partner can't reach
you.

**Ctrl+Shift+R** in the game restarts it. Online, both games restart together.

To end a run, close the game window. It's saved to [Replays](REPLAYS.md), unless you turn **Save a replay** off. Turn on
**Practice** beside it when you aren't doing a run, and the replay [says so](REPLAYS.md#practice).

### If you can't connect

The two PCs connect directly and there is no relay for the PC version, so a few networks can't reach
each other. The room says **Couldn't connect** and what seems to be wrong. Try these in order:

1. Allow `LegoStarwars.exe` through Windows Defender Firewall on both PCs, and turn off any VPN. It's normally in
   `%LOCALAPPDATA%\Podrace\pc-jp-laa`.
2. Install [Tailscale](https://tailscale.com) on both PCs and share the connection.
3. Try another network. Mobile hotspots, schools and workplaces are the usual problem.

## Saves

Alone, you play on your own saves, the ones in your game folder.

**Start from** picks another start. **Free Play and Minikit Rush** is [speedrun.com's
save](https://www.speedrun.com/lsw/resources) for those categories. Load it from the game's menu. Every run starts from it afresh,
and so does a restart with Ctrl+Shift+R. Your own saves aren't changed.

If the game closes in the middle of a Free Play or Minikit Rush run, tick **Continue my last run** under **Start from**
to go on from what you last saved in it. That counts for one run, and the next starts afresh again.

In a room the host's saves, game options and choice count, and the host keeps the progress. Podrace keeps the saves of the rooms you
host apart from your solo saves. They begin as a copy of those, made for the first room you host.

## Loads

The game loads as fast as your PC can. In co-op and in recorded solo runs, Podrace also reads the next rooms ahead, and loads that
the game does in the background finish at once, so that both games, and the replay, stay the same.

A complete run's replay also shows its [time without loads](REPLAYS.md#whether-a-run-is-complete), as LiveSplit's Game Time does.

## Controls

[Controls](CONTROLS.md) has the default buttons and keys of both players, how to change them, and how to set up a
[GameCube adapter](CONTROLS.md#gamecube-adapter) and make it faster. Online you both play with your own **Player 1** controls. A
guest who has changed **Player 2**'s [plays with those](CONTROLS.md#which-controls-you-play-with).

If your stick drifts or is worn, [calibrate it](CONTROLS.md#stick-calibration-and-dead-zone).

## Mods

[Mods](MODS.md) lists what comes with Podrace, such as English menus, the Baby menu, Nocuts Noships and a room timer, and says how
to add your own. All are off at first. In a room the host picks those that change the game, and each of you picks your own that
only change what you see.

## Display

These are under *Settings → Game → Display*, and count from the next start. In a room each of you picks your own.

- **Resolution:** how sharply the game draws, from 640 × 480 to 1600 × 1200. The picture is always 4:3 with black bars and
  never stretched. **Game default** is the one saved in the game's own options. As a guest it says **Same as the host's game**.
- **Display mode:** **Fullscreen** responds the fastest. **Borderless window**, on Windows, fills the screen too and
  switches to other programs at once. **Window** is a normal window. None of them changes your desktop's resolution.
- **Window position**, **Window size** and **Title bar**, in a window: open it in a corner, at an edge or in the middle. **As big as
  fits** makes it as tall as your screen allows next to the taskbar. With **Title bar** off it's only the picture, so
  the two together fill the height of the screen without black bars. On Linux, a tiling desktop may place it itself.
- **Refresh rate**, in fullscreen on Windows: leave it on **Automatic (best)**. The game runs at 60 fps, which divides evenly into
  60, 120 or 240 Hz, and it picks one of those. With G-Sync or FreeSync it may keep your screen's highest rate.
- **VSync**, except in a window: on, the picture never tears. Off, it can feel a little quicker. It's on at first on Windows and
  off on Linux.
- **Volume:** the whole game, movies too, also while you play.

To see your frame rate and ping, turn on the **Frame rate and ping** mod. The game's special effects are in its own video options, and work
on any graphics card.

## Performance

The **Frame rate and ping** mod shows how many of the 60 frames a second you get. If only co-op stutters, see
[Playing co-op](CO-OP.md#if-only-co-op-stutters).

- **It feels slow to respond:** use **Fullscreen**, and turn **VSync** off. The picture may tear.
- **It stutters on a 75, 144 or 165 Hz screen:** set **Refresh rate** to 60 Hz, or to 120 or 240 Hz if
  your screen has it. The game runs at 60 fps, which doesn't divide evenly into the others. With G-Sync or
  FreeSync, leave it on **Automatic (best)**.
- **On a laptop:** plug it in, and pick the fastest power mode.
- **Background recording and overlays:** try without them.
- **On Linux,** see [Display](PC-LINUX.md#display) in its guide.

## What's different from the original

Levels, cutscenes and gameplay are the original game's. Podrace changes how it runs:

- **The picture** is always 4:3 with black bars, never stretched, at a steady 60 fps.
- **Special effects** can be turned on with any graphics card, not only the original's list.
- **The control stick** gives the same speed in every direction. In the original, a full diagonal push
  on a round stick only walks.
- **Short taps count**, even ones shorter than a frame.
- **Starting is faster**, because the slow graphics card check is skipped.
- **Two of the game's errors are fixed.** In the diner, *Could not read from … tiptoe.ani* and *Is in old format* came up when
  there was too little memory for Qui-Gon or Jedi Master Obi-Wan to walk in. Now someone else does. In big crowds it was
  *MAX_DYNAMICGEOMS limit reached*, and now shadows, glows and trails past the 100th aren't drawn.
- **Darth Maul screams on Windows too** when he's hit. The Japanese game can't find his sounds and uses Jar Jar's instead,
  which worked on Linux but left him silent on Windows.
- **Online and in recorded solo runs,** the title screen's own movie, which plays when nobody touches the game, is left out. The
  opening Nvidia movie plays, as a run's time includes it, and Start, jump or special skips it.
- **Online only,** level music and ambience play on each PC from that player's own Music setting. Cutscenes and sound
  effects still play.

## If something goes wrong

- **The game couldn't start, on Windows:** click **Open the log**. If it says that `LegoStarwars.exe` is set to run as
  administrator, turn that off in the file's *Properties → Compatibility*.
- **The game froze:** wait 10 seconds before closing it, so the log can say where.
- **`REPAIRED` shows on screen:** the two games differed and the guest's was corrected. You can play on and
  the run still counts, but please report it.
- **`DESYNC` shows on screen:** the games no longer match. Stop and restart the run.

[Troubleshooting](TROUBLESHOOTING.md) explains each message, [how a run ended](TROUBLESHOOTING.md#how-a-pc-run-ended) and
[how to report a problem](TROUBLESHOOTING.md#reporting-a-bad-run). Save the report before you start many more runs, and have
your partner do the same.
