# Podrace

Online co-op with GGPO-style rollback for LEGO Star Wars: The Video Game, on GameCube and PC.

Start **podrace** (`podrace.exe` on Windows), choose your game at the top of the sidebar and follow the four steps on **Play**.
Bring your own copy of the game: the USA GameCube disc, or the Japanese 1.0 PC release.

- **Playing the GameCube version:** <https://github.com/ellierocks/podrace/blob/main/docs/GC-GUIDE.md>
- **Playing the PC version:** <https://github.com/ellierocks/podrace/blob/main/docs/PC-GUIDE.md>
- **All the guides:** <https://github.com/ellierocks/podrace/blob/main/docs/README.md>
- **Problems:** <https://github.com/ellierocks/podrace/issues>. In Podrace, **Save a report…** under *Settings → Updates and
  help* makes a zip to attach.

Keep the files in this folder together. Podrace updates itself, and your settings, saves and replays are kept elsewhere.

`podrace-server` is a room server for a machine that stays on. Most people don't need one:
<https://github.com/ellierocks/podrace/blob/main/docs/SELF-HOSTING.md>

## Licences

Podrace is GPL-2.0-or-later, and its source code is at <https://github.com/ellierocks/podrace>. The licences of everything in here are
in `COPYING`, `LICENSES` and `THIRD_PARTY`.

- The GameCube version's emulator is built on [YG Dolphin](https://github.com/yougame-co/yg-dolphin), a rollback fork of
  [Dolphin](https://dolphin-emu.org).
- `wii` is Podrace for Wii, which Podrace puts on an SD card. It is built on [Nintendont](https://github.com/FIX94/Nintendont)
  under the GPL v2, and its source is at <https://github.com/ellierocks/Nintendont>.
- Podrace Dolphin's window uses [Qt](https://www.qt.io) under the LGPL v3 (`LICENSES/LGPL-3.0-only.txt`), with its unmodified libraries.
- On Windows, `hidusbf` by SweetLow comes unmodified, signed with Battle Beaver Customs' help. It isn't covered by Podrace's GPL: its
  folder has its readme and credits.
- The lettering of the headings is based on the game's menu font, whose letterforms belong to LEGO and Lucasfilm and are outside the GPL.
  So is the portrait in Podrace's icon, which is from the game.

Podrace is an unofficial fan project, not affiliated with YouGame, the Dolphin project, TT Games, LucasArts, LEGO or Nintendo.
