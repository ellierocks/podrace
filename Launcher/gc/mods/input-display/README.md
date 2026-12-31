Shows the stick and buttons each player holds, on each step of the game. Each player's display is
under their portrait and appears while they are in the game. Player 2's stick is as far from the right edge as Player 1's
is from the left, and the buttons beside it are laid out as they are on the pad.

The stick moves in a ring like the portrait's, in the player's colour. The rest is drawn to look like the game's button
prompts: flat colours, one dark outline all around and light from the upper left. The letters are plain
ones made for the size of each button, and turn dark on a grey one that is held.
The proportions and places are [M'Overlay](https://github.com/bkacjios/m-overlay)'s (MIT): a large A, X and Y bent
around it, and a large stick cap that leans the way it is pushed.

`pad.h` has all of that: the drawings, their places and how they move. The PC mod has the same file, and the launcher's
input window has the same numbers, so change them together. The mod draws the shapes once, into the empty strip at the
bottom of the sheet that holds the game's font.

What a player holds is at full brightness from its first step, and the grey buttons turn nearly white. It pops to 1.12
times its size and settles at 1.06 within 5 steps, and fades over 8 once it is let go, so a tap of one step can still be
seen. The display slides in from below as the portraits slide in from above, and when a player joins.

The game's hints at the bottom of the screen are hidden while this mod is on, as they cover the same place.
Menus, "Press START" and the rest of the HUD still show. Z isn't shown, as the game has no use for it.

## Options

Show both players or one, leave out L and R or what is written on the buttons, and set the size (60 to 130%) and how bright a button is while nobody holds
it (20 to 80%).

## Evidence

| Function or data | GameCube | Confidence | What it does |
| --- | --- | --- | --- |
| `gPlayer1Pointer`, `gPlayerPointers` | `0x801d5338`, `0x801d533c` | confirmed | Player objects, four bytes apart, or null. Bit `0x01000000` of the word at `+0x20c` means the player is in. See `fn_8009ED84` and `fn_800B203C`. |
| `fn_800D8038` | `0x800d8038` | confirmed | Draws the HUD. The portraits are 72 from the sides, with a blue ring for Player 1 and a green one for Player 2. |
| `lbl_8040AFAC` | `0x8040afac` | confirmed | Whether a scene is holding up the game. `fn_800D8038` leaves out the HUD then, at `0x800d8060`, and so does the mod. |
| `fn_800D756C`, `lbl_80408F00` | `0x800d756c`, `0x80408f00` | confirmed | Draws the portraits, hearts and studs. It does nothing unless the fade is at its rest of -0.1, or when the flags at `+4` of the level's info (`+0x1a8` of the level) have `0x4000` or lack `2`. |
| `fn_800374C8`, `fn_80037864` | `0x800374c8`, `0x80037864` | confirmed | Start and end a shape. The first argument is the kind, and 4 is a letter's, with four corners. The second is what each corner has: 7 is colour and texture place. |
| `fn_8003777C`, `fn_80037788`, `fn_800377AC` | `0x8003777c`, `0x80037788`, `0x800377ac` | confirmed | The texture place, colour (ABGR) and position of a corner. The position adds the corner. |
| `lbl_80409410` | `0x80409410` | confirmed | The level being played. Its loaded HUD objects are at `+0x76c`, 16 bytes each, in the order of the names at `lbl_801D5AA0`: 200 is `icon_back_green`, 201 `icon_back_blue`, 202 `icon_back_neutral`. See `fn_800D6968`. |
| `fn_800D6968` | `0x800d6968` | confirmed | Draws a portrait: the ring, then the face. The mod makes the same calls for a ring of its own. |
| `fn_800130F4` | `0x800130f4` | confirmed | Whether an object was found in the level. |
| `lbl_8040B098`, `lbl_8040B094` | `0x8040b098`, `0x8040b094` | confirmed | Half the width and height of the HUD's view one unit away. |
| `fn_8000D134`, `NuCameraGetViewMtx` | `0x8000d134`, `0x80313268` | confirmed | Multiplies two matrices, and the view matrix the getter returns. |
| `fn_800272A0` | `0x800272a0` | confirmed | Draws an object with a matrix and an opacity. |
| `lbl_8040A6BC` | `0x8040a6bc` | confirmed | How far the HUD has slid in, from 0 to 1 over 60 frames. `fn_800D64B0` moves it, and `fn_800D756C` puts the portraits at 1.255 - 0.51 sin(90° of it) of the way up the screen's half. |
| `lbl_80408C7C` | `0x80408c7c` | confirmed | The game's font. Its material is at `+0x40`. `fn_8002C644` draws each letter as four corners (kind 4) with it, with texture places in 512ths. |
| `lbl_8021FCB0` | `0x8021fcb0` | confirmed | The list of loaded textures. A material has its number, from 1, at `+0xf4`. A texture has its size at `+4` and `+6`, and its texels at `+0xc`. |
| `DCFlushRange` | `0x8015d900` | confirmed | Writes what the processor holds of a range out to memory, where the graphics chip reads it. |
| `lbl_80407F5C` | `0x80407f5c` | confirmed | The picture being drawn will be kept as the still behind the pause menu. `fn_80037170` sets it as a pause starts, and `fn_80036858` copies the picture and clears it. |
| `fn_800D8B70` | `0x800d8b70` | confirmed | Draws the hint at the bottom of the screen, if there is one. It changes nothing that the game reads elsewhere: `fn_800D88B8` keeps the hint's time and fade, and `fn_800D875C` starts it and marks it as shown. |
| `fn_800D8038` call to `fn_800D8B70` | `0x800d85c4` | confirmed | Draws the hint after the rest of the HUD. The mod skips this call. The only other one, at `0x800dd088`, writes a line on the save screen after a chapter, and stays. |

## Checked

Run in Podrace's headless emulator on the USA disc, silent, and judged from screenshots.

Version 2.0, with the shapes and places that it has now: the diner with random buttons and directions for Player 1, alone
and in a room of two, beside the PC mod's pictures. The rest was checked with version 1, which had other drawings and
kept, slid and hid itself the same way:

- Both players idle and with sticks tilted and buttons held, in a dark room (level 2) and a bright one
  (level 40). One player in level 14.
- With the timer on, and behind the pause menu, where the stick and buttons stay live. They blink for the
  one frame that the game keeps as the menu's backdrop.
- The pause menu and the minikit count don't touch the displays.
- A one-step tap and a held press, step by step, and the slide as a level starts and as Player 2 joins.
- At the game's own resolution and at four times it.
- No texel that a letter of the font uses is drawn over.
- Drawing both displays takes 0.5% of a frame.
- The mod alone, and with the other practice mods, Nocuts Noships, Fast loads and nametags.
- Two linked players at about 130 ms round trip with all three practice mods, Nocuts Noships, Fast loads
  and nametags, including a retry by Player 2: 4,400 frames, 73 matching checksums and identical
  screenshots from both sides.
- The game's own hints in the podrace (level 27) and on foot (level 4), and a forced one of three lines, are
  hidden. The hint, its time, its fade, its wait to show again and its shown mark were read on every
  frame of both levels, and match a run without the mod. The save screen's line after a chapter wasn't seen.
- Two linked players through the podrace's hint at the start, with the same mods and options: 4,000 frames,
  66 matching checksums and five identical screenshots from before, during and after it.

Not run on a GameCube.
