# Playing the PC version

How to set up Podrace for the PC release of *LEGO Star Wars: The Video Game* and play it, alone or online. For the
GameCube version there's [another guide](GC-GUIDE.md).

## You need

- **The Japanese 1.0 PC release**, installed or just its files: a copied game folder works anywhere, as long
  as `LegoStarwars.exe`, `binkw32.dll` and `lego_data` are in it. Podrace only accepts that
  `LegoStarwars.exe`, because the other PC releases have SecuROM copy protection. It never downloads or
  shares the game. Podrace checks the file for you: **Play** says **Japanese 1.0**, or **Not the Japanese release**.
- **Windows 10 or later**, or **Linux** with a Vulkan driver: [what it needs](PC-LINUX.md).
- **A controller or the keyboard.**

## Set up

1. Get Podrace from the [releases page](https://github.com/ellierocks/podrace/releases/latest). On Windows
   run the `.msi`, which offers a desktop icon; on Linux unzip the `linux-x64` zip (not the one ending in `-update`) into a folder
   where it can stay, start `podrace` and click **Add** to have it in your apps menu and on the desktop. Podrace isn't signed, so your
   browser may say the file isn't commonly downloaded, and Windows that it protected your PC. If the file came from that page,
   choose **Keep** in the browser, then click **More info** and **Run anyway**.
   [What each file there is](TROUBLESHOOTING.md#the-files-on-the-release-page).
2. Choose **PC** at the top of the sidebar. **Play** takes you through four steps, and goes on where you
   were if you close Podrace halfway:
   1. **Find your game.** On Linux, Podrace offers the copy it finds. Otherwise click **Choose folder…** and
      pick the folder with `LegoStarwars.exe`.
   2. **Your name**, as your partner sees it. Solo runs don't need one.
   3. **Your controls.** Press a button on the controller you want. If you skip this, the keyboard works, and so does the first
      controller you press a button on in the game. On Linux, click
      **Look for controllers** first.
   4. **Try it.** Start the game, check the picture, sound and controls, then close it. On Linux the first
      start takes longer, while Podrace sets up its own Wine folder.
3. **Play** shows a green dot at the bottom right when you're set up. **Change setup** there brings the steps back.

To change single buttons, open **Controls** and pick your controller.
**Automatic** there is the keyboard and the first controller you press a button on. In solo, Player 2 can press a button on
a second controller of the same kind. **Keyboard only** ignores controllers. **Set all in order** goes through every action.
**Reset player 1**, or **2**, puts that player's keys back to the defaults, or the buttons if you've picked a controller.

If your stick drifts, or no longer goes all the way on one side, click **Calibrate** under **Stick** there: let go of the stick,
roll it around its edge twice, then push it and let go five times. On the GameCube adapter it asks for each of the eight notches
instead: hold the stick there for a moment, as you would in the game, and let go. That also sets a dead zone that hides where your stick comes to
rest. You can change it with **Dead zone**: bigger if you move by yourself, smaller to start walking sooner. It's 24% at
first, and running always takes the same push. If **Controls** then sees another type of controller at that number, it leaves the
calibration out until the first type is back. Two controllers of the same type look alike, so calibrate again when you swap those.

### Controls

| | Player 1 | Player 2 |
|---|---|---|
| Move | WASD | Arrow keys |
| Jump, confirm | J | Numpad 1 |
| Attack | K | Numpad 2 |
| Force | L | Numpad 3 |
| Tag | I | Numpad 5 |
| Pause | Esc | |
| Switch character in Free Play | Q, E | Numpad 4, Numpad 6 |
| Join | | F2, or Start on the second controller |

| | Xbox | PlayStation | GameCube |
|---|---|---|---|
| Jump, confirm | A | Cross | A |
| Attack | X | Square | B |
| Force | B | Circle | X |
| Tag | Y | Triangle | Y |
| Switch character in Free Play | LB, RB | L1, R1 | L, R |

These are the defaults. Online, the host uses their Player 1 controls and the guest uses their Player 2
controls. A guest who only set up Player 1 plays with those. The room shows which controls you'll play with.

| Controller | Windows | Linux |
|---|---|---|
| Xbox and other XInput | Works | Works |
| DualSense, DualShock 4 | Works by USB or Bluetooth | Works, through Wine |
| GameCube adapter (Wii U mode) | Needs the WinUSB driver, which **Controls** can install. Close Dolphin first. | Works, once Linux lets you open it ([how](TROUBLESHOOTING.md#pc-version-on-linux)). Close Dolphin first. gc2sdl works too. |

If Steam Input or DS4Windows is running, a PlayStation controller can be listed twice. Pick either.

## Play

- **Alone:** click **Start a run** under **Solo**. It uses your own saves, or those that **Start from** picks.
- **Together:** open a room, or join one with a code. [Playing co-op](CO-OP.md) has the steps. In the diner, the guest
  presses Start to join.

**Windows asks about the firewall the first time you play online.** Allow `LegoStarwars.exe`, or your partner can't reach
you.

A co-op run uses the **host's** saves and game options, and the host keeps the progress. Your solo saves stay separate.

**Start from: Free Play and Minikit Rush**, under the run's options, starts every run from
[speedrun.com's save](https://www.speedrun.com/lsw/resources) for those categories. Load it from the game's menu.
Your own saves aren't changed. If the game closes in the middle of such a run, tick **Continue my last run** under
**Start from** to go on from what you last saved in it. That counts for one run, and the next starts afresh again, as
does a restart with Ctrl+Shift+R. In a room the host's choice counts.

**Ctrl+Shift+R** in the game restarts it. Online, both games restart together.

### If you can't connect

The two PCs connect directly and there is no relay for the PC version, so a few networks can't reach
each other. The room says **Couldn't connect** and what seems to be wrong. Try these in order:

1. Allow `LegoStarwars.exe` through Windows Defender Firewall on both PCs, and turn off any VPN. It's normally in
   `%LOCALAPPDATA%\Podrace\pc-jp-laa`.
2. Install [Tailscale](https://tailscale.com) on both PCs and share the connection.
3. Try another network. Mobile hotspots, schools and workplaces are the usual problem.

## Display

These are under *Settings → Game → Display*, and count from the next start. Online you each pick your own.

- **Resolution:** how sharply the game draws, from 640 × 480 to 1600 × 1200. The picture is always 4:3 with black bars and
  never stretched. **Game default** is the one saved in the game's own options.
- **Display mode:** **Fullscreen** responds the fastest. **Borderless window**, on Windows, fills the screen too and
  switches to other programs at once. **Window** is a normal window. None of them changes your desktop's resolution.
- **Window position**, **Window size** and **Title bar**, in a window: open it in a corner, at an edge or in the middle. **As big as
  fits** makes it as tall as your screen allows next to the taskbar. With **Title bar** off it's only the picture, so
  the two together fill the height of the screen without black bars. On Linux, a tiling desktop may place it itself.
- **Refresh rate**, in fullscreen on Windows: leave it on **Automatic**. The game runs at 60 fps, which divides evenly into
  60, 120 or 240 Hz, and Automatic picks one of those. With G-Sync or FreeSync it may keep your screen's highest rate.
- **VSync**, except in a window: on, the picture never tears. Off, it can feel a little quicker. It's on at first on Windows and
  off on Linux.
- **Volume:** the whole game, movies too, also while you play.

To see your frame rate and ping, turn on the **Frame rate and ping** mod. The game's special effects are in its own video options, and work
on any graphics card.

You don't need to patch the game for more memory or set which processor cores it uses. Podrace does both on a private copy of
the `.exe`, and leaves your game folder alone. Only the game's options file, `SWLEGO.BIN`, is updated after a co-op run you
host.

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
- **Online and recorded solo runs:** some loads finish at once instead of in the background. The opening
  Nvidia movie plays, as a run's time includes it, and Start, jump or special skips it. Only the movie that the
  title screen plays when nobody touches it is left out.
- **Solo runs you don't record** can turn on **Skip intro** under **Solo** to skip the opening movies without
  changing loading, cutscenes or timing. It's off at first.
- **Online only:** level music and ambience play on each PC from that player's own Music setting.
  Cutscenes and sound effects still play.

## Mods

What you tick on the **Mods** page runs in every game. All are off at first.

| Mod | What it does | In a room |
|---|---|---|
| **Baby menu** | The developers' debug menu, in the pause menu, and pausing in cutscenes | The host picks |
| **Nocuts Noships** | Skips cutscenes, intros and the three vehicle chapters. You still get what you'd earn there. **Options** can skip Story's status screens too | The host picks |
| **Room retry** | Hold Tag and press Pause to start the room again, from the door you came in by | The host picks |
| **Hide scenes** | Leaves cutscenes and status screens out of the debug menu's Go To Scene list | The host picks |
| **Nametags** | Shows each player's name over their character | Your own choice |
| **Room timer** | Times the level on the left, and the room and the one before it on the right | Your own choice |
| **Input display** | Shows what each player holds, in the bottom corners | Your own choice |
| **Frame rate and ping** | Shows your game's frame rate and, in a room, the ping to your partner | Your own choice |
| **English menus** | Menus, prompts, names and the shop in English. Story text and hints stay Japanese | Your own choice |

**Options** on a mod has settings such as its size and color, or which buttons to hold. They count from the next start of the
game. **Reset to defaults** shows up there once you change one. The mods that the host picks run with the host's options, and
you both need the same build of each.

**Mods from a file.** **Add a mod** takes a `.zip` that you [made](pc-modding.md) or got from another player. Nobody at
Podrace has checked it, and one with code can do anything on your PC, so only add files from people you trust. Podrace never
downloads or sends any. In a room you both need the same file of a mod that changes the game.

**An added mod** says **Added by you** under its name. **Folder** opens the folder with its file, to send it to someone.
**Remove**, then **Remove it**, deletes Podrace's copy. Podrace may also tell you:

- **It was made for a newer Podrace. If something in it doesn't work, update Podrace.** The mod was added, but has something
  that your version doesn't know and leaves out.
- **Files Podrace can't use**, under the list, has the files in that folder that don't work as a mod, each with the reason. If
  it says to add the file with the button on the page, do that.

A replay lists the mods that were on, for both players, and **Watch** turns on the same ones.

## Replays

Every run is saved to **Replays**, which has [a guide of its own](REPLAYS.md). **Save a replay** under **Solo** turns that off
for solo runs. While a solo run is recorded, loads that the game does in the background finish at once, so that the file plays
back reliably, and **Skip intro** is off. Turn on **Practice** there when you aren't doing a run, and the replay
[says so](REPLAYS.md#practice).

## If something goes wrong

- **It feels slow to respond:** use **Fullscreen**, and turn **VSync** off. The picture may tear.
- **It stutters on a 75, 144 or 165 Hz screen:** set **Refresh rate** to 60 Hz, or to 120 or 240 Hz if
  your screen has it. The game runs at 60 fps, which doesn't divide evenly into the others. With G-Sync or
  FreeSync, leave it on **Automatic**.
- **Solo ends at once with `code 1` on Windows:** `LegoStarwars.exe` may be set to run as administrator.
  Turn that off in its *Properties → Compatibility*.
- **The game froze:** wait 10 seconds before closing it, so the log can say where.
- **`REPAIRED` shows on screen:** the two games differed and the guest's was corrected. You can play on and
  the run still counts, but please report it.
- **`DESYNC` shows on screen:** the games no longer match. Stop and restart the run.

More is in [Troubleshooting](TROUBLESHOOTING.md).

To report a problem, click **Save a report…** where Podrace says that the run went wrong, or use *Settings →
Updates and help → Save a report…*, **before** starting many more runs, and have your partner do the same. Attach
both zips to an [issue](https://github.com/ellierocks/podrace/issues) with what happened and roughly
when. [What the zip contains](TROUBLESHOOTING.md#reporting-a-bad-run), which includes your player name.
