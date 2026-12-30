# Frame rate and ping

Shows how many frames your game showed in the last second, such as `60 fps`, and in a room the round trip to the other
player, such as `32 ms`. They are in the letters and size of the game's own small text, and change twice a second.

Each player sees their own numbers, so it changes nothing in the game and each chooses it alone. There is no ping
outside a room or while reconnecting, no frame rate in the first second, and neither in a replay. Both show wherever the game draws its
panel: on the title, in the diner and in levels, under menus too, but not over the opening crawl or loading screens.

## Options

Turn off the frame rate or the ping, pick one of six places, and set the size (60 to 160%) and the colour.

The places are in the strips above the portraits and below the hints. At 100% they are clear of the portraits, hearts, studs
and pause menu, and of Input display and Room timer at their usual sizes. Only the ping at the bottom touches the last line of the
game's longest hints. A larger size reaches further in.

| Place | x | Aligned | y of the frame rate | y of the ping |
| --- | --- | --- | --- | --- |
| Top left, top, top right | 48, 320, 592 | left, centre, right | 0 | 18 |
| Bottom left, bottom, bottom right | 48, 320, 592 | left, centre, right | 458 | 440 |

That is `mod_text`'s screen of 640 by 480, at its size 0.35. The ping takes the frame rate's line when that is off. With another
size, the text and the distances from the edge of the screen grow with it.

## Evidence

The code uses no address of the game's. The numbers are Podrace's, drawn by `mod_stat` in [`mod.h`](../../mod.h).

## Checked

On the stock Japanese 1.0 PC game on Wine, without sound, on a hidden desktop:

- `python3 modkit.py test fps-ping` passed both runs, and again with `--set size=160 --set place=bottom-right --set colour=#ffd200`.
- Pictures of all six places on the title, in the diner, in *Negotiations* with a hint and with the pause menu, and in
  *Invasion of Naboo*, at 640 by 480 and 1440 by 1080, the larger ones with Input display and Room timer on.
- With 30 ms of delay each way it said 61 to 66 ms. The games showed every other step there, 33 ms apart by Podrace's own
  timing, and it said 30 or 31 fps. A steady 60, a drop to 30 and a freeze are in `pacing-test.c`.
- Pictures from a replay of a room, with the mod on, have neither number.
