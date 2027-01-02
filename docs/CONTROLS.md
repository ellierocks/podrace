# Controls

What plays, which button does what, and how to change it. Everything here is on the **Controls** page, which shows the
version that is chosen at the top of the sidebar. Each version keeps its own controls.

- [What you can play with](#what-you-can-play-with)
- [Default controls](#default-controls)
- [Which controls you play with](#which-controls-you-play-with)
- [Change them](#change-them)
- [Stick calibration and dead zone](#stick-calibration-and-dead-zone)
- [GameCube adapter](#gamecube-adapter)

## What you can play with

| | GameCube | PC |
|---|---|---|
| **GameCube controller** on an adapter | Works, with the [adapter set up](#gamecube-adapter) | The same |
| **Xbox and other XInput controllers** | Work | Work |
| **DualSense, DualShock 4** | Work | Work by USB or Bluetooth, and on Linux through Wine |
| **Other gamepads** | Most work | With Steam Input or a tool like it, which shows them as Xbox controllers |
| **Keyboard** | Works | Works |

A PlayStation controller can be listed twice while Steam Input or DS4Windows is running. Pick either.

If one is missing on Linux, see [Troubleshooting](TROUBLESHOOTING.md#controller-doesnt-show-up-or-shows-up-twice).

## Default controls

| Controller | GameCube | Xbox | PlayStation |
|---|---|---|---|
| Move | Stick | Left stick | Left stick |
| Jump, confirm | A | A | Cross |
| Attack | B | X | Square |
| Force, special | X | B | Circle |
| Tag | Y | Y | Triangle |
| Pause, join | Start | Start | Options |
| Switch character in Free Play, GameCube version | L, R | LT, RT | L2, R2 |
| Switch character in Free Play, PC version | L, R | LB, RB | L1, R1 |

| Keyboard | GameCube version | PC, Player 1 | PC, Player 2 |
|---|---|---|---|
| Move | Arrow keys, Shift to walk | W, A, S, D | Arrow keys |
| Jump, confirm | X | K | Numpad 1 |
| Attack | Z | J | Numpad 2 |
| Force, special | C | L | Numpad 3 |
| Tag | S | I | Numpad 5 |
| Pause, join | Enter | Esc | F2 |
| Switch character in Free Play | Q, W | Q, E | Numpad 4, Numpad 6 |

On PC, **K** jumps and **J** attacks, as the game's own hints say. Before January 2027 it was the other way round, and if you
played then, your keys are still like that. **Reset player 1** on the **Controls** page gives you these.

**Ctrl+Shift+R** resets the GameCube game and restarts the PC game, for both players in a room. **Alt+Enter** switches the
GameCube game between a window and the whole screen.

## Which controls you play with

- **GameCube:** always your own **Port 1**, alone and in a room, whichever player you are. **Port 2** is for a second player at
  your computer, in solo.
- **PC:** **Player 1** alone, when you host and as a guest. To have other controls as a guest, change something of **Player 2**:
  from then on you play with those. On the keyboard, F2 is Start for a guest too, as the game shows it. Alone, Player 2 is for a
  second player at your computer.

## Change them

Click a key on the page, then press the new one. **Esc** cancels. On PC that's also how to change a controller's buttons.

**GameCube.** Click a gamepad's button and pick the new one from the list. With a GameCube adapter plugged in, keys and buttons are
under **Keys and gamepad for port 1**, or **2**. A right-click clears a key, and **Reset port 1**, or **2**, brings back that port's
defaults. Under **Advanced**:

- **Import my Dolphin controls** copies ports 1 and 2 from a Dolphin you use. **Import from another Dolphin…** copies from a
  `GCPadNew.ini` that you pick, such as the one in a portable Dolphin's `User/Config`.
- **Reset all controls** puts both ports and the hotkeys back to Podrace's defaults.
- **Open the config folder** opens the folder with the files that hold your controls.

Analog triggers and the C-stick's dead zone are set in Podrace Dolphin: click *Settings → Advanced → Open Podrace Dolphin*,
then **Controllers**, and **Configure** for port 1 or 2.

**PC.** First pick what you play on:

- **Automatic** is the keyboard and the first controller you press a button on. In solo, Player 2 can press a button on a second
  controller of the same kind.
- **Keyboard only** ignores controllers.
- **A controller from the list.** Press a button on one to see which it is. On Linux, click **Look for controllers** first if it's
  there. That sets up Wine, and from then on Podrace looks by itself.

**Set all in order** then goes through every action, and **Reset player 1**, or **2**, puts back the keys, or the buttons if you
picked a controller. A right-click picks from a list, which is how to set numpad keys and Caps Lock on Linux.

## Stick calibration and dead zone

**Stick** on the **Controls** page is for the controller you picked there, in both versions.

**Calibrate** if your stick drifts, or no longer goes all the way on one side:

- **A gamepad:** let go of the stick, roll it around its edge twice, then push it and let go five times.
- **A GameCube controller on the adapter:** hold the stick in each of its eight notches for a moment, as you would in the game,
  and let go after each.

Podrace then has it rest in the middle and reach as far as a good stick, no further. It also sets a dead zone that hides where
your stick comes to rest.

**Dead zone** is how far you push the stick before it counts. Make it bigger if you move by yourself.

- **GameCube:** the game has one of 15%, so yours can be bigger but not smaller.
- **PC:** it's 24% at first. A smaller one starts walking sooner, and running always takes the same push.

A calibration stays with that gamepad, or with that port of the adapter, and is left out while another type of controller is there.
Two controllers of the same type look alike, so calibrate again when you swap those. Changes count from the next start of the game.

## GameCube adapter

A Wii U or Mayflash adapter works in both versions, in Wii U mode. On GameCube, a controller in it overrides the keys and gamepad set for
the same port. On PC you pick it like any other, or leave it on **Automatic**.

- **Windows** needs the WinUSB driver once. **Install WinUSB** on the **Controls** page downloads Slippi's installer and runs it.
  **Reinstall WinUSB** repairs it.
- **Linux** has to let you open the adapter: [one command](TROUBLESHOOTING.md#controller-doesnt-show-up-or-shows-up-twice).
- Close other programs that use it, such as Dolphin. Only one can.

**A faster polling rate.** The adapter reports 125 times a second out of the box.

- **Windows:** pick 250, 500 or 1000 Hz under **GameCube adapter** and click **Apply**. Windows asks for permission, and Podrace installs
  [hidusbf](https://github.com/LordOfMice/hidusbf), SweetLow's signed filter, and restarts the adapter. 125 Hz takes it off again.
- **Linux:** use the [gcadapter-oc-kmod](https://github.com/HannesMann/gcadapter-oc-kmod) kernel module. The same card shows the
  rate and whether the module is loaded.
