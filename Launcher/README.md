# The launcher, room server and releases

For people who work on Podrace. **To play, start with the [guides](../docs/README.md).**

### When the direct link won't connect

This moved to [Playing co-op](../docs/CO-OP.md#when-the-direct-link-wont-connect). Launchers up to 0.9.25 link here.

## The parts

| Folder | What it is |
|---|---|
| `podrace` | The launcher, in Rust with [egui](https://github.com/emilk/egui). `src/ui` draws the pages, and the rest of `src` does the work: `game.rs` runs the emulator, `pc.rs` the PC game, `net.rs` talks to the room server, `replays.rs` and `pc_replays.rs` read recordings, and `update.rs` installs updates |
| `proto` | The messages between launchers and the room server, with [each game's number](#link_compat) in co-op |
| `server` | `podrace-server`, and the same server inside the launcher |
| `cloudflare` | The [room server as a Worker](cloudflare/README.md), which Podrace's own server runs on |
| `pc` | The [PC runner and its DLL](pc/README.md), and the PC version's mods |
| `gc` | The [GameCube version's mods](../docs/gc-modding.md) and their kit |
| `licenses` | Licences that ship in the packages |

The two versions of the game run in different ways, and each has its own rollback:

- **PC:** the runner starts the player's own copy of the game with `podrace-pc.dll` in it. All of it is in `pc`.
- **GameCube:** an emulator in `Source`. [ORCA.md](../ORCA.md) says how it works, and [LSW1.md](../LSW1.md) what is
  particular to this game.

## Building

```sh
# The launcher and room server, for both versions
cargo build --release --manifest-path Launcher/Cargo.toml
# PC: the runner and its DLL, beside the launcher (needs LLVM-MinGW on PATH)
Launcher/pc/build.sh Launcher/target/release
# GameCube: the emulator, and Podrace Dolphin (needs Qt 6)
cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=Release -DENABLE_QT=ON -DENABLE_NOGUI=ON
ninja -C build dolphin-emu-nogui dolphin-emu
```

A debug launcher finds the emulator in `build/Binaries`. [The PC runner's README](pc/README.md#build-and-test) says how to get
LLVM-MinGW, and DXVK on Linux. `Tools/podrace-package-linux.sh` builds the release zip.

`Tools/podrace/configure-build.sh` sets up a smaller emulator build for its unit tests, with ccache. To try a change to the
emulator, take the one that its pull request's `linux-emulator` check built, which GitHub keeps for a day:
`gh run download RUN -n podrace-emulator-linux`, then link `Data/Sys` next to it.
`Tools/podrace/fetch-submodules.sh` gets missing submodules.

## Testing

```sh
cargo test --manifest-path Launcher/Cargo.toml
Tools/podrace/preview-launcher-ui.sh OUT   # pictures of every page, without a window
```

`PODRACE_UI_PAGE=a,b` limits the pictures to those previews. The PC game's tests are in [its README](pc/README.md#build-and-test),
and the emulator's sync tests in [LSW1.md](../LSW1.md#running).

Pull requests to `main` run `.github/workflows/podrace-checks.yml` before they can merge:

- the launcher's tests on Linux and Windows, and the PC runner's and the mod kits' tests;
- `Tools/podrace/check-game-changes.py`, which fails if a mod or Gecko code changes a place in the game that
  [game-changes.txt](game-changes.txt) doesn't list, or anything about status screens. It can't read what a mod's own code then
  writes to the game's memory, so changes to Nocuts Noships also get `pc/status-test.py`;
- `Tools/podrace/lint.sh`, which looks for mistakes and unused code in the launcher and the scripts, and leaves style alone;
- both room servers' tests, when either changed;
- a Linux build of the emulator and its unit tests, when its sources changed.

One that changes the emulator or the release build also builds both platforms' packages, without publishing them, and merging
waits for that too. An emulator that a run already built and tested isn't built again, so bringing a pull request up to date
with `main` takes a few minutes. One that only changes docs builds and tests nothing. The sync tests need the game, so they run locally.

### LINK_COMPAT

Each game has a number in `proto/src/lib.rs`: `GC_LINK_COMPAT` and `PC_LINK_COMPAT`. Two launchers play a game together, or watch each
other's runs live, when that game's number is the same in both, whatever their versions. Both room servers pass it on without
reading it. Releases up to 1.2.3 had one number for both games, 183 by then, and both numbers went on from there. Those releases
play with any later one whose number for that game is still theirs.

A number goes up only when the game no longer stays the same in a room with the last release. Leave both alone in other changes:
`Tools/podrace/publish-beta.sh` does all of this just before a beta.

1. `Tools/podrace/check-link-compat.sh` says whether any file that a game runs in co-op changed since the last release: the emulator,
   `Data/Sys` and `Launcher/podrace/src/game.rs` for the GameCube, and `Launcher/pc` for PC. Replay, video and display code is
   among those.
2. If one did, `Tools/podrace/test-link-compat.py gc` or `pc` plays rooms between the last release and `main`'s build, each hosting
   once, and compares every checksum. It needs the game, takes about 15 minutes for the GameCube and 10 for PC, and can be run at any time.
3. If they stayed the same, the number stays, and `Tools/podrace/link-compat-tested.txt` gets a line that holds for exactly those
   files. If they didn't, that game's number goes up by one. If a room didn't get to its end, the beta stops until someone has
   looked.

The release build stops if neither was done. The rooms can't go everywhere in the game. So a pull request that is meant to change
what a game computes says so in its first lines, and whoever makes the beta raises that game's number by hand before
`publish-beta.sh`, which then plays no rooms for it.

## Releases

**A build of `main`:** every push that changes more than docs builds the Linux and Windows zips and the Windows installer
(`Tools/podrace/podrace.wxs`, WiX 5). It shows a broken build and warms the caches, and publishes nothing.

**Before either,** run `Tools/podrace/publish-beta.sh --list` from an up-to-date `main`. It says what is in the release, what to try,
which game's co-op files changed, and which pull requests are still open. Wait for the ones that merge when their checks
pass. Fix a conflict or a failed check only if its own thread has stopped. Leave out unfinished work, including threads that
have no pull request yet, and tell Ellie what was left out.

**A beta:** `Tools/podrace/publish-beta.sh`, only when Ellie asks for one. It publishes everything merged since the last release as a
prerelease with the next version (`Tools/podrace/release-version.sh`: the newest `podrace-v*` tag's patch number up by one). It waits
for `main`'s checks, [tests co-op with the last release](#link_compat) and raises a game's number if it differs, and deploys the [room server Worker](cloudflare/README.md) if it's behind `main`. It takes the packages that
`main`'s build made of the same commit, or builds them. Launchers with *Beta releases* on update to it. When it's out, give Ellie one
list of what to try, from every pull request in it.

**A stable release:** run `Tools/podrace/verify-release.sh VERSION`, then `Tools/podrace/promote-release.sh [VERSION]`. That makes a
beta the Latest release, which every other launcher updates to, with `docs/releases/VERSION.md` from `origin/main` as its notes. If `main` has
changes for players since the last beta, publish a new beta first and promote that one, unless Ellie names a version. Write the notes and
merge them before promoting. They cover everything since the last stable release, betas included, and say so if a game's `LINK_COMPAT` went up, and for which game. A
pushed `podrace-vX.Y.Z` tag is published as stable directly.

**Checking the published files:** `verify-release.sh` downloads the release's packages into `~/.cache/podrace/verify/TAG` and tries what
players get, in about two minutes: the Linux launcher opens and shows the version, it gets its own Wine, the GameCube and the PC game each
record a short run, play it back and save it as a video that `ffprobe` reads, the Windows launcher opens in that Wine, and the last stable
release updates itself to this one. It runs on a hidden desktop without sound, with its own settings, saves and Wine prefix, and waits
while gaming mode is on. Each check prints `PASS`, `FAIL` or `SKIP` with the reason, and the end lists what did not run. The GameCube
checks need the disc (`PODRACE_VERIFY_DISC`) and the PC ones a copy of the game that is only for tests (`PODRACE_VERIFY_PC_GAME`, or
`~/.cache/podrace/verify/games/pc`). It doesn't click through the launcher's pages, so play a replay from **Replays** in the beta too.
When nothing fails it writes `~/.cache/podrace/verify/TAG.verified.json` with the files' checksums. `promote-release.sh` refuses a
release without it, or whose files have changed since, unless it gets `--unverified`. It also refuses one without notes on `origin/main`,
unless it gets `--no-notes`.

**A new series:** raise the version in `Launcher/Cargo.toml` and `Launcher/Cargo.lock` in a `chore(release):` commit. Do it when a
version of the [roadmap](../docs/ROADMAP.md) is finished or Ellie asks. Raising a `LINK_COMPAT` doesn't need one.

**The emulator part:** a release whose emulator sources haven't changed since the last one copies its emulator part (the emulator,
Podrace Dolphin, Qt and the runtime libraries) unchanged, and only the launcher compiles. Each zip lists that part's files in
`emulator.sha256` and comes with a `-update.zip` without them, which launchers with the same part download instead.
`PODRACE_EMULATOR_FROM=<an unzipped release's podrace folder>` does the same for `Tools/podrace-package-linux.sh`.

The updater (`podrace/src/update.rs`) depends on the package names and `SHA256SUMS`. The packages' `README.md` is
[package-readme.md](package-readme.md).

**The old account name has to stay.** Launchers up to 0.9.13 ask `ellierocks767/podrace` for updates, and GitHub passes that on to this
repository. `ellierocks767` is an organization that Ellie owns. Don't delete or rename it, and never make a `podrace` repository in
it: that would end the redirect, and those launchers would update from whatever is there.

## License

GPL-2.0-or-later. The GameCube version's emulator is built on [YG Dolphin](https://github.com/yougame-co/yg-dolphin)
(Orca), a rollback fork of the [Dolphin](https://dolphin-emu.org) emulator. Podrace is an
unofficial fan project, not affiliated with YouGame, the Dolphin team, LEGO, Lucasfilm or
Nintendo.

The app icon is Anakin's portrait in player 1's bubble, from the game's health display. `Tools/podrace/make-app-icon.py` makes it
from the PC game. The portrait belongs to LEGO and Lucasfilm and is outside the GPL.

The launcher's game logo, its other character portraits, its heart and its studs belong to LEGO and Lucasfilm too. Podrace
ships none of those: it reads them from your own disc image or PC install each time it opens (`podrace/src/game_art.rs`), and
does without when it can't. Disc images are read with [nod](https://github.com/encounter/nod)
(MIT or Apache-2.0).

The launcher headings use [Podrace Menu](../assets/fonts/README.md), a
scalable version of the game's menu lettering. The original letterforms belong to LEGO and
Lucasfilm and are outside the GPL. Podrace Dolphin's window uses [Qt](https://www.qt.io) under the
LGPL v3 (`LICENSES/LGPL-3.0-only.txt`). The zips ship its unmodified libraries. The Nunito font is
under the SIL Open Font License (`LICENSES/nunito-font.txt`). The input display's GameCube style is
redrawn from [M'Overlay](https://github.com/bkacjios/m-overlay)'s default skin, and its Podrace style and the
Input display mods have that skin's proportions, under the MIT License (`LICENSES/m-overlay.txt`).

The packages' `LICENSES` folder also has the licences of the Rust crates, the emulator's libraries and
the MinGW-w64 runtime (`Launcher/licenses` in the source). After changing `Launcher/Cargo.lock` or a
library in `Externals`, run `Tools/podrace/third-party-licenses.py`.

The Windows launcher bundles [hidusbf](podrace/assets/hidusbf/README.md) by SweetLow, unmodified
and signed with Battle Beaver Customs' help, to overclock the GameCube adapter. It isn't covered by
Podrace's GPL; the `hidusbf` folder beside `podrace.exe` holds its readme and credits.
