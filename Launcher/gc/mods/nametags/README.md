Shows each player's name over their character, in that player's colour. It shows in rooms, in solo as your name
and P2, and in replays with the names of those who played. The names hide with the game's own HUD and under menus,
fade at the edges of the picture and over the hearts and studs, and stack when they meet. When a player's portrait
floats over their character, the name goes over that.

It is on until a player turns it off. In a room the host picks it for both players, as with every GameCube mod.

Up to Podrace's `LINK_COMPAT` 160 this was a forced patch, which
[`nametags.c`](../../../../Tools/podrace/lsw1-nametags/nametags.c) still makes for replays from then. The mod is that
code: only where it keeps its state, its square root and how it gets the names differ.

## Options

Show both names or one player's, set the size (70 to 150%) and each player's colour, and write other names than the ones in
Podrace. Empty names mean Podrace's.

## Evidence

| Function or data | GameCube | Confidence | What it does |
| --- | --- | --- | --- |
| `fn_800D8038` call to `fn_800D5EC8` | `0x800d806c`, `0x800d5ec8` | confirmed | The HUD pass projects the floating text and portrait bubbles for this frame, before it draws the HUD, and skips it in scenes. The mod makes the same call and then draws. |
| `fn_8007AC80` | `0x8007ac80` | confirmed | Draws a line of text in clip space. Flag `0x4` puts its bottom at y. |
| `lbl_8040AF20`, `lbl_8040AF24` | `0x8040af20`, `0x8040af24` | confirmed | The height and width of the last text, also when it was off screen. The height is negative, as the font's scale flips y. |
| `gPlayer1Pointer` | `0x801d5338` | confirmed | Player 1's object, then Player 2's, or null. Used here: position `+0x6c`, character `+0x64` with its scale at `+0x38`, joined bit `0x01000000` of `+0x20c`, the place of the floating portrait `+0x90` / `+0x198` (0.1 higher) / `+0x98`, and more state at `+0xeec` with the portrait's seconds left at `+0x6f8`. |
| Height of a character | | confirmed | `fn_800ACAF8` aims the camera with the extents at the object's `+0x1014` and `+0x1018`, times the character's scale. |
| `lbl_801B1778` | `0x801b1778` | confirmed | Sixteen floats that take a place in the world to the picture, for row vectors. |
| `lbl_80408F00`, `lbl_801A53CC` | `0x80408f00`, `0x801a53cc` | confirmed | The HUD's fade, and its value of -0.1 while the HUD shows. |
| `lbl_8040A6BC` | `0x8040a6bc` | confirmed | How far the HUD has slid in, from 0 to 1. The game takes a sine of it. |
| `lbl_80409410` | `0x80409410` | confirmed | The level, or null. Its info is at `+0x1a8`, with flags at that `+4`: `0x2` when it has a HUD. The portraits are at `+0x76c`, `0x10` bytes each, with a display at `+0x8` whose top is at `+0x94`. |
| `gMenuDepth`, `gMenuStack` | `0x80408a24`, `0x803d906c` | confirmed | The open menu, and the stack of menus, `0xe0` bytes each. The `int16_t` at `+0x14` is -1 for none. |
| `lbl_803FD4E0` | `0x803fd4e0` | confirmed | 64 floating messages of `0x9c` bytes: projected place `+0x48`, scale `+0x60`, kind `+0x7c` (`0x87` for portraits), id `+0x86` (`0xc9` for Player 1, `0xc8` for Player 2), in use `+0x8b`, behind the camera `+0x8e`. |
| `lbl_8040B094` | `0x8040b094` | confirmed | Half the height of the HUD's view one unit away. |
| `lbl_80408E9C` | `0x80408e9c` | confirmed | The length of a step in seconds. |
| Main memory | `0x80000000` | confirmed | Where it starts. The mod follows a pointer only if it is in the 24 MiB from here. |

## Checked

Run in Podrace's headless emulator on the USA disc, silent, in the diner. Player 2 joins at frame 1900.

- Against the forced patch it replaces, with the same pads: 22 pictures of one and two players, with and without
  a portrait over a player, are the same to the pixel.
- With rollback on every frame: RAM matched on 4,676 re-run frames.
- Two linked players: 2,700 frames and 45 matching checksums. Saving a frame took 0.4 ms with the mod and with
  the patch.
- A recorded run played back with every checksum matching.

Not run on a GameCube.
