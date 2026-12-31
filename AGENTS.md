# Podrace

A Dolphin fork (`Source/`) with its own launcher and room server (`Launcher/`), for LEGO Star Wars co-op.
[docs/README.md](docs/README.md) lists every guide; a change that players see updates theirs in the same PR.
Before proposing or building a feature, read what is [out of scope](docs/ROADMAP.md#out-of-scope).

- Open each PR from `main` with auto-merge (squash) on, and watch it until it merges, fixing failed checks and conflicts
  yourself by merging `main` into it. Don't stack PRs: add to the unmerged one instead.
- Don't hold a PR for in-game checks: Ellie tests in a beta. Put what she should try, and what you couldn't check, under
  `## To try` in its description, which `publish-beta.sh` collects.
- Players read `feat`, `fix` and `perf` titles under What's new. Title work they can't notice `build`, `test`, `ci`,
  `docs` or `refactor`.
- Leave the version, `LINK_COMPAT`, `docs/releases/`, publishing and room server deploys to the releases thread. When
  Ellie asks for a beta or a stable release, follow [Releases](Launcher/README.md#releases).
- Let the PR's `launcher` check run the launcher tests. Keep Star's build slots for what GitHub can't check.
- Configure with `Tools/podrace/configure-build.sh`, not cmake: a cold build compiles all of Dolphin.
  If submodules are missing, use `Tools/podrace/fetch-submodules.sh` instead of cloning them.
- CI must never run pull request code on Star.
