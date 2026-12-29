# Podrace

A fork of YG Dolphin (Orca) for LEGO Star Wars co-op: the emulator in `Source/`, the launcher and
room server in `Launcher/`. See [Launcher/README.md](Launcher/README.md), [ORCA.md](ORCA.md) and
[LSW1.md](LSW1.md), and for mods [docs/pc-modding.md](docs/pc-modding.md) or
[docs/gc-modding.md](docs/gc-modding.md).

## Shipping

- Squash-merge finished PRs into `main`. A releasable commit there publishes a beta to players, so
  don't merge to test something. Leave versions and tags to the workflow; a `chore(release):` commit
  starts a new minor or major series.
- If a change alters what the games run in co-op (the emulator, `Data/Sys`, `Launcher/pc` or
  `Launcher/podrace/src/game.rs`), bump `LINK_COMPAT` in `Launcher/proto/src/lib.rs` in the same PR, or
  the release build fails. `Tools/podrace/check-link-compat.sh` checks.
- Merging doesn't deploy the room server, and an old one drops fields it doesn't know. When a PR that
  changes `Launcher/cloudflare/src` is ready, update it from `main`, run `npm ci && npm run deploy` there,
  then merge at once. `Tools/podrace/check-room-server.sh` stops a release whose server is out of date.

## Building

A cold build compiles all of Dolphin, so edit first and build once.

- T3 links the submodules when it creates a worktree. If `Externals/fmt/fmt` is missing, run
  `Tools/podrace/fetch-submodules.sh Externals/Qt Externals/FFmpeg-bin Externals/mGBA/mgba` rather
  than cloning them.
- Configure with `Tools/podrace/configure-build.sh`, not cmake directly, or you miss the shared
  compiler cache. Run one ninja at a time.
- Core tests: `ninja -C build tests`, then
  `Tools/podrace/run-tests.py`. To select suites, add `--filter 'Suite.*'`. You don't need
  `dolphin-emu` for those.
- Launcher changes only need `cargo test -p podrace` in `Launcher/`.
- Benchmarks, loopbacks and soaks are for finished changes, not for deciding what to edit.
- Search with `rg` or `git grep`, not `grep -r`: `Launcher/target` and `build` are gigabytes, and a
  recursive grep over them has taken four minutes.
- Star's `/tmp` is memory. A game copy or Wine prefix goes under `~/.cache/podrace-scratch`
  (`cp -r --reflink=auto` takes no extra disk); delete it when you finish.

## CI

- Pull request code never runs on Star; its VM only builds the Windows release. Windows needs
  `windows-2025` for Visual Studio 2026.
- The Linux release builds on Ubuntu 22.04 to keep the glibc 2.35 floor. GitHub retires that image on
  2027-04-17; those jobs then need an `ubuntu:22.04` container.
- Only compiler caches saved on `main` are reused.
