# Playing the GameCube version

How to set up Podrace for the GameCube version of *LEGO Star Wars: The Video Game* and play it, alone or online. For the
PC release there's [another guide](PC-GUIDE.md).

## You need

- **Your own copy of the USA disc**, `GL5E4F`, as an ISO, GCM, RVZ, WIA or CISO file. Podrace never downloads or shares
  the game. To make a file from your disc, see [Dolphin's guide](https://dolphin-emu.org/docs/guides/ripping-games/): Podrace
  can't do that. For co-op, both of you need the same revision of the disc; the room says when they differ.
- **Windows 10 or later**, or **Linux** on x86-64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, SteamOS 3 and later).
- **A controller or the keyboard.** A GameCube controller on an adapter works best.

You don't need Dolphin. Podrace has its own emulator, and doesn't touch a Dolphin you already have.

## Set up

1. Get Podrace from the [releases page](https://github.com/ellierocks/podrace/releases/latest).
   - **Windows:** run the `.msi`. It needs no administrator. You choose whether to have an icon on the desktop, and at the
     end it can set up a GameCube adapter and open Podrace. Podrace isn't signed, so your browser may say the file isn't
     commonly downloaded, and Windows that it protected your PC. If the file came from that page, choose **Keep** in the
     browser, then click **More info** and **Run anyway**.
   - **Linux:** unzip the `linux-x64` zip (not the one ending in `-update`) into a folder where it can stay, and start `podrace`.
     **Add** puts it in your apps menu and, if you like, on the desktop.

   [What each file there is](TROUBLESHOOTING.md#the-files-on-the-release-page).
2. Choose **GameCube** at the top of the sidebar. **Play** takes you through four steps, and goes on where you were if you
   close Podrace halfway:
   1. **Find your game.** Click **Choose file…** and pick your disc image.
   2. **Your name**, as your partner sees it. Solo runs don't need one.
   3. **Your controls.** A GameCube controller, a gamepad and the keyboard all work already.
   4. **Try it.** Start the game, check the picture, sound and controls, then close it.

**Change setup** at the bottom of **Play** brings the steps back.

The first start compiles the game's shaders, which can take a minute. It happens again after you change the graphics
settings or update the graphics driver. While no game runs, Podrace does it by itself in the background.

**Share your shaders?** comes up after your first game. If you click **Share**, Podrace sends the list of shaders your game
compiled after each run, so that other players' games can compile them before a run and stutter less. The list has no names,
saves or inputs. You get what others shared either way. To change it later, use *Settings → Online → Share shaders*.

## Play

- **Alone:** click **Start a run** under **Solo**. The game reads your controller on the frame it runs, with no added input
  delay. A second player can join on the adapter's port 2, or with the keys or gamepad set for port 2.
- **Together:** open a room, or join one with a code. [Playing co-op](CO-OP.md) has the steps.

**Ctrl+Shift+R** is the console's reset button. Hold it briefly.

To end a run, click **Stop** or close the game window. It's saved to [Replays](REPLAYS.md).

### Saving

What you save in the game is there in your next run, alone or in a room you host. It's on a memory card of Podrace's own,
which starts out blank. Your own Dolphin's cards are never touched. To save quickly, buy something in the Diner: the game
opens its save menu after a purchase. Once there is a save on the card, the title menu starts on **Load Game** instead of
**New Game**.

**Start from** under the run's options picks another start:

- **New memory card** is blank in every run.
- **Free Play and Minikit Rush** is [speedrun.com's save](https://www.speedrun.com/lsw/resources) for those categories. Load
  it from the game's menu. Every run starts from it afresh.

If the game closes in the middle of a Free Play or Minikit Rush run, switch to **My saves** to go on from what you last
saved in it. For the next run, pick **Free Play and Minikit Rush** again. Your own saves are kept apart: **Use my own
saves** under **Start from** goes back to them. What you save on a new memory card isn't kept. In a room the host's
choice counts.

### Loads

The game loads as it does on a Wii with the disc, so your times can be compared with a console's.

**Fast loads** on the **Mods** page leaves the disc's delays out, for NoCuts runs that allow it. In a room the host picks
it. It turns itself off in each new room and when Podrace restarts, so you don't record a run with it by accident.

## Controls

| | GameCube controller | Gamepad (Xbox names) | Keyboard |
|---|---|---|---|
| Move | Stick | Left stick | Arrow keys, Shift to walk |
| Jump, confirm | A | A | X |
| Attack | B | X | Z |
| Force, special | X | B | C |
| Tag | Y | Y | S |
| Switch character in Free Play | L, R | LT, RT | Q, W |
| Pause, join | Start | Start | Enter |
| Reset | | | Ctrl+Shift+R |
| Full screen | | | Alt+Enter |

Change them on the **Controls** page. **Advanced** there has **Import my Dolphin controls**, which copies ports 1 and 2 from
a Dolphin you use. In a room you always play with your own Port 1, whichever player you are.

**Advanced** also has:

- **Import from another Dolphin…** copies from a `GCPadNew.ini` that you pick, such as the one in a portable Dolphin's
  `User/Config`.
- **Reset all controls** puts both ports and the hotkeys back to Podrace's defaults.
- **Open the config folder** opens the folder with the files that hold your controls.

Analog triggers and the C-stick's dead zone are set in Podrace Dolphin: click *Settings → Advanced → Open Podrace Dolphin*,
then **Controllers**, and **Configure** for port 1 or 2.

### Stick calibration and dead zone

**Stick** on the **Controls** page is for the controller on the port you picked, a gamepad or one in the GameCube adapter.

- **Calibrate** if your stick drifts, or no longer goes all the way on one side. Let go of it, roll it around its edge twice,
  then push it and let go five times. For a controller in the GameCube adapter it asks for each of the eight notches instead: hold
  the stick there for a moment, as you would in the game, and let go. Podrace then has it rest in the middle and reach as far as a good stick, no further, and
  sets a dead zone that hides where your stick comes to rest.
- **Dead zone** is how far you push the stick before it counts. The game has one of 15%, so yours can be bigger but not smaller.

A calibration stays with that type of gamepad, or with that port of the adapter. The game leaves it out while another type is
connected. Two controllers of the same type look alike, so
calibrate again when you swap those. Changes count from the next start of the game.

### GameCube adapter

A Wii U or Mayflash adapter works, in Wii U mode. A controller in it overrides the keys and gamepad set for the same port.

- **Windows** needs the WinUSB driver once. **Install WinUSB** on the **Controls** page downloads Slippi's installer and
  runs it. **Reinstall WinUSB** repairs it.
- **Linux** has to let you open the adapter: [one command](TROUBLESHOOTING.md#controller-doesnt-show-up-or-shows-up-twice).
- Close other programs that use the adapter, such as Dolphin.

**A faster polling rate.** The adapter reports 125 times a second out of the box. On Windows, pick 250, 500 or 1000 Hz in the
same card and click **Apply**. Windows asks for permission, and Podrace installs
[hidusbf](https://github.com/LordOfMice/hidusbf), SweetLow's signed filter, and restarts the adapter. 125 Hz takes it off
again. On Linux, use the [gcadapter-oc-kmod](https://github.com/HannesMann/gcadapter-oc-kmod) kernel module. The card
shows the rate and whether the module is loaded.

## Mods and Gecko codes

What you tick on the **Mods** page runs in every game. In a room the host picks everything on it for both of you.

| Mod | What it does |
|---|---|
| **Nametags** | Shows each player's name over their character. On at first, and the only one that is |
| **Room timer** | Times the level on the left, and the room and the one before it on the right |
| **Input display** | Shows what each player holds, in the bottom corners |
| **Frame rate and ping** | Shows your game's frame rate and, in a room, the ping to your partner. Each of you sees your own |
| **Room retry** | Hold Y and press Start to start the room again, from the door you came in by |
| **Hide scenes** | Leaves cutscenes and status screens out of the debug menu's Go To Scene list |

**Options** on a mod has settings such as its size and color, or which buttons to hold. They count from the next start of the
game. **Reset to defaults** shows up there once you change one.

**Gecko codes.** Podrace comes with Baby Menu, Cutscene Pausing, No Title Movie, Nocuts Noships 4.0, Only Barrel and Skip
Status Screens. **Add** takes your own: write or paste them, pick a file, or take the ones your Dolphin has for the game. In a
room the host's codes apply to both of you, and the guest doesn't need to have them. A code that rewrites the game's own code
while you play can make the two games drift apart and end the run.

**Nocuts Noships** shows the status screen after each chapter. To go straight to the next chapter in Story, turn on **Skip
Status Screens** as well. You still get what the screens give. Count Dooku's fight has all its phases, and he only ever
throws the barrel, so you don't need **Only Barrel** for it. After Episode I you always start between the Episode II and III
doors in the diner.

**Mods from a file.** **Add**, then **Full mod from a file…** takes a `.zip` that you [made](gc-modding.md) or got from
another player. Nobody at Podrace has checked its code. It runs inside the emulated console, but can still crash the game or
damage a save, so only add files from people you trust. Podrace never downloads or sends any, so in a room you both need the
same file.

**An added mod** says **Added by you** under its name. **Folder** opens the folder with its file, to send it to someone.
**Remove**, then **Remove it**, deletes Podrace's copy. Podrace may also tell you:

- **It was made for a newer Podrace. If something in it doesn't work, update Podrace.** The mod was added, but has something
  that your version doesn't know and leaves out.
- **Files Podrace can't use**, under the list, has the files in that folder that don't work as a mod, each with the reason. If
  it says to add the file with the button on the page, do that.

A replay lists the mods and codes that were on, and **Watch** turns on the same ones.

## Performance

Start with a solo run, with the **Frame rate and ping** mod on, which shows how many of the 60 frames a second you get. Compare
settings in the same part of a level.

**If solo stutters too,** it's this computer:

- **Graphics backend:** start with Direct3D 11 on Windows and Vulkan on Linux. If Direct3D 11 hitches, try Vulkan.
- **Internal resolution:** 1× is the original and the lightest. Leave **Anti-aliasing** off.
- **Shader mode** under *Advanced*: leave it on **Hybrid ubershaders**.
- **Laptops:** plug it in, and pick the fastest power mode.
- **Two graphics cards, on Windows:** add `podrace-emu.exe` under *System → Display → Graphics* in Windows' settings and
  choose **High performance**.
- **Background recording and overlays:** try without them.

**If only co-op stutters,** see whether the hitches line up with a jump in the ping that the same mod shows:

- Use a cable instead of Wi-Fi, and pause big downloads.
- The host can try a higher fixed input delay.

**For the least input delay:**

- Run your screen at its highest rate, and don't force VSync in the driver. It stops tearing but adds delay.
- On NVIDIA with Direct3D 11, try **Low Latency Mode** on **On** for `podrace-emu.exe` in the NVIDIA Control Panel.
- Use a [faster adapter rate](#gamecube-adapter).

## Settings worth knowing

| Where | What |
|---|---|
| *Game → Display* | Graphics backend, resolution, aspect ratio, texture filtering, fullscreen |
| *Game → On screen* | The emulator's messages |
| *Game → Sound and input* | Volume, and **Background input**, which keeps the controller working while another window is in front |
| *Online* | Room server, hosting port, and **Share shaders**, which sends the list of shaders your game compiled so that others stutter less |
| *Advanced* | Shader options, STUN and TURN servers, a custom emulator, logs, and **Open Podrace Dolphin** for the emulator's own options. Close it before a run |

Changes count from the next run.
