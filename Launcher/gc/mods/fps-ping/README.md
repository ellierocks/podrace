# Frame rate and ping

Shows how many frames your game showed in the last second, such as `60 fps`, and in a room the round trip to the other
player, such as `32 ms`. They are in the letters and size of the game's own small text, and change twice a second.

Each player sees their own numbers. In a room the host picks the mod for both players, as with every GameCube mod. There
is no ping outside a room or while reconnecting, no frame rate in the first second, and neither in a replay.

## Options

Turn off the frame rate or the ping, pick one of six places, and set the size (60 to 160%) and the colour.

| Place | x | Aligned | y of the frame rate | y of the ping |
| --- | --- | --- | --- | --- |
| Top left, top, top right | 48, 320, 592 | left, centre, right | 0 | 18 |
| Bottom left, bottom, bottom right | 48, 320, 592 | left, centre, right | 458 | 440 |

That is `mod_text`'s screen of 640 by 480, at its size 0.35. The ping takes the frame rate's line when that is off. With another
size, the text and the distances from the edge of the screen grow with it.

## Evidence

The code uses no address of the game's, and is the same as the PC mod's. The numbers are Podrace's, drawn by `mod_stat` in
[`mod.h`](../../mod.h).

## Checked

On the USA disc in Podrace's emulator, without sound, on a hidden desktop:

- With rollback on every frame: RAM matched on 4,676 re-run frames.
- Two linked players in the diner, with 60 ms of delay each way: 2,999 frames and 49 matching checksums. One saw `126 ms` and
  the other `132 ms`, both `60 fps`.
- Next to the same words from `mod_text`, at sizes 0.35 and 1: the same letters, height and place.
- In a room between this version and Podrace 1.0.2, started without test settings: `60 fps` and `120 ms` here, nothing
  on 1.0.2, which had a bug that hid them. All 59 checksums matched.
- In a solo game started as the launcher starts it, with none of the test settings: `60 fps` on the title screen. This
  matters because the numbers once worked only with those settings on.

The numbers can stay up on a loading screen, where the game doesn't draw its HUD: Podrace keeps the last ones it was given.

Not looked at: the other places and sizes, a widescreen or stretched picture, and a replay.
