# Podrace

A Dolphin fork (`Source/`) with its own launcher and room server (`Launcher/`), for LEGO Star Wars co-op.
Mods: [docs/pc-modding.md](docs/pc-modding.md) and [docs/gc-modding.md](docs/gc-modding.md).

- Squash-merge finished work into `main`. The next beta ships everything there, so don't merge to test something.
- Betas go out only when Ellie asks for one: `Tools/podrace/publish-beta.sh`. The release workflow owns versions
  and tags.
- Players read `feat`, `fix` and `perf` PR titles under What's new. Title work they can't notice `build`, `test`,
  `ci`, `docs` or `refactor`.
- If a PR changes `Launcher/cloudflare/src`, deploy the room server from it (`npm ci && npm run deploy`)
  just before merging. Merging doesn't deploy it, and an old one drops fields it doesn't know.
- Push early and let the PR's `launcher` check run the launcher tests: it takes a minute, and Star's build slots
  are shared. Keep those for emulator and PC builds, previews and in-game checks.
- Configure with `Tools/podrace/configure-build.sh`, not cmake: a cold build compiles all of Dolphin.
  If submodules are missing, use `Tools/podrace/fetch-submodules.sh` instead of cloning them.
- CI must never run pull request code on Star.
