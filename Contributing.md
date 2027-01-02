# Working on Podrace

Podrace is rollback co-op for both versions of LEGO Star Wars: The Video Game. The GameCube version runs in a fork of the
Dolphin emulator (`Source/`). The PC version is the game itself, with Podrace's DLL in it (`Launcher/pc/`). Both share one
launcher and room server (`Launcher/`).

To report a problem, see [Troubleshooting](docs/TROUBLESHOOTING.md#reporting-a-bad-run) and open an
[issue](https://github.com/ellierocks/podrace/issues).

## Where to start

- [AGENTS.md](AGENTS.md) has the rules for working in this repository, for people and coding agents.
- [Working on Podrace](docs/README.md#working-on-podrace) lists the documents about each part.
- [Launcher/README.md](Launcher/README.md) has the parts, building, tests and releases.

**To make a mod,** follow the guide for the [GameCube](docs/gc-modding.md) or [PC](docs/pc-modding.md) version. Each goes from an
idea to a pull request. A mod can also be a file that players add themselves, without being part of Podrace.

Put nothing of the game's code, data or files in a pull request.

## Pull requests

- Open them against `main`, from your own fork if you can't push here. Open separate work at the same time, each from `main`.
- Start the title with what kind of change it is, such as `fix(launcher): `. Players read `feat`, `fix` and `perf` titles under
  **What's new**, so work they can't notice is `build`, `test`, `ci`, `docs` or `refactor`.
- A change that players see updates its [guide](docs/README.md#playing) in the same pull request.
- They are squashed into one commit when they merge.

GitHub runs the checks: the `LINK_COMPAT` check, the tests of the launcher, the PC runner and the mod kits, and those of the room
servers and the emulator when they changed. One that only changes docs runs the `LINK_COMPAT` check alone.
[Testing](Launcher/README.md#testing) has the list and how to run them yourself. The tests that need the game run locally, as
GitHub has no copy of it.

A change to what the games run in co-op also raises [`LINK_COMPAT`](Launcher/README.md#link_compat).

## C++ in `Source/`

It follows [Dolphin's coding style](https://github.com/dolphin-emu/dolphin/blob/master/Contributing.md).

## Licence

Podrace is GPL-2.0-or-later ([COPYING](COPYING)), and so is what you contribute.
