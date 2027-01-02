# Podrace

Rollback co-op for both versions of LEGO Star Wars: The Video Game. GameCube runs in a Dolphin fork (`Source/`). PC is the
game itself with Podrace's DLL in it (`Launcher/pc/`). Both share the launcher and room server (`Launcher/`).
[docs/README.md](docs/README.md) lists every guide; a change that players see updates theirs in the same PR.
Before proposing or building a feature, read what is [out of scope](docs/ROADMAP.md#out-of-scope).

- Write for both versions, and name the one that something is only in. Call the rollback GGPO-style: neither version
  contains [GGPO](docs/ROLLBACK.md#ggpo) itself.
- Open each PR from `main` with auto-merge (squash) on, and watch it until it merges, fixing failed checks and conflicts
  yourself by merging `main` into it. Don't stack PRs: add to the unmerged one instead.
- Ship in slices. Open the PR as soon as what was asked for is fixed and checked, and carry on in a new PR from `main`
  once it merges. A bug that was already in `main`, and anything Ellie asks for after the PR is open, is a later PR too.
  Don't keep finished work in a branch while you look for more to fix.
- A mod or code changes what Ellie asked for and nothing else. With an option off, the game is the stock one there. If more
  would change how the game plays or feels, even faster, ask her first, and don't leave it to a README: say it in the PR's
  first lines. `Tools/podrace/check-game-changes.py` fails on any place in the game that isn't in
  `Launcher/game-changes.txt`, and only Ellie says yes to a new line there.
- A change to Nocuts Noships is compared with the stock game before its PR: `Launcher/pc/status-test.py` for PC, and the
  same by hand for GameCube.
- A check you had to build to find a fault goes into the PR with its recordings, so the next thread starts with it.
- Don't hold a PR for in-game checks: Ellie tests in a beta. Put what she should try, and what you couldn't check, under
  `## To try` in its description, which `publish-beta.sh` collects.
- Replays are tiny, last forever, play back perfectly and jump anywhere at once. All four, in both versions. The recording is all
  that a replay may leave on the disk: nothing beside it, such as the saved states of 1.0 to 1.2 that took gigabytes for
  megabytes of recordings. Later versions still play every recording.
- What Ellie asked for is the whole of it. If it seems to need a trade-off (disk, memory, waiting, quality, an older file that stops
  working), stop before building it and give her the cost in numbers. A cost in a guide, a PR or a commit isn't telling her.
- Anything new that Podrace keeps on a player's disk needs Ellie's yes, and the launcher shows its size. A size given to her or to
  players counts every file that the feature makes.
- Merge only finished work: complete in both versions unless she named one, tried the way a player would, with no known fault or slow
  case left out of what you tell her. `main` becomes the next stable.
- Players read `feat`, `fix` and `perf` titles under What's new. Title work they can't notice `build`, `test`, `ci`,
  `docs` or `refactor`.
- Leave the version, `LINK_COMPAT`, `docs/releases/`, publishing and room server deploys to the releases thread. When
  Ellie asks for a beta or a stable release, follow [Releases](Launcher/README.md#releases).
- Let the PR's `launcher` check run the launcher tests. Keep Star's build slots for what GitHub can't check.
- Configure with `Tools/podrace/configure-build.sh`, not cmake: a cold build compiles all of Dolphin.
  If submodules are missing, use `Tools/podrace/fetch-submodules.sh` instead of cloning them.
- CI must never run pull request code on Star.
