# Podrace

A Dolphin fork (`Source/`) with its own launcher and room server (`Launcher/`), for LEGO Star Wars co-op.
[docs/README.md](docs/README.md) lists every guide. A change that players see updates theirs in the same PR.
Before proposing or building a feature, read what is out of scope in [docs/ROADMAP.md](docs/ROADMAP.md#out-of-scope).
Mods: [docs/pc-modding.md](docs/pc-modding.md) and [docs/gc-modding.md](docs/gc-modding.md).

- Turn on auto-merge (squash) when you open the PR of finished work, and it merges once its checks pass. Don't hold it
  for in-game or on-screen checks: Ellie tests it herself in a beta. Put what she should try, and what you couldn't
  check, under `## To try` in its description: `publish-beta.sh` collects those.
- Several threads work on Podrace at once, each on its own change. Watch your PR until it merges, and fix its failed
  checks and conflicts yourself, by merging `main` into it.
- Open PRs for separate work at the same time, each from `main`. Work that builds on an unmerged PR goes in that PR as
  another commit: a squash makes a PR on top of it conflict, so stacked ones have to go through one after another.
- Releases have a thread of their own. In others, leave the version, `docs/releases/` and publishing alone, and don't deploy
  the room server: that takes out what another PR deployed, and the next beta deploys `main`'s. When Ellie asks for a
  beta or a stable release, follow [Releases](Launcher/README.md#releases).
- If the `compat` check says co-op changed, raise `LINK_COMPAT` to one more than the last release's, without asking. If
  `main` already did, that covers yours too.
- Players read `feat`, `fix` and `perf` PR titles under What's new. Title work they can't notice `build`, `test`,
  `ci`, `docs` or `refactor`.
- Push early and let the PR's `launcher` check run the launcher tests: it takes a minute, and Star's build slots
  are shared. Keep those for what GitHub can't check while you're still working on it.
- Configure with `Tools/podrace/configure-build.sh`, not cmake: a cold build compiles all of Dolphin.
  If submodules are missing, use `Tools/podrace/fetch-submodules.sh` instead of cloning them.
- CI must never run pull request code on Star.
