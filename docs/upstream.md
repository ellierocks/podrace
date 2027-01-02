# Fixes from Dolphin and YG Dolphin

This is about the GameCube version, which runs in an emulator of Podrace's own. It takes fixes from the two that it comes from,
one at a time, and never merges them.

- **A merge can't work.** YG Dolphin rewrote its published history, so git finds no useful common commit. Podrace has also
  removed most of what YG Dolphin works on: *Brawl*, YouGame's app, rooms for four, macOS and Android.
- **A merge would be a risk.** A room and a replay need every computer to run the game exactly the same. Dolphin changes how
  it emulates all the time, and any of that could end a run or make an old replay play differently.
- **Little of it matters here.** Podrace runs one game, which already works.

Once a month a scheduled task reads the new commits in both. It ports only fixes for desyncs, crashes, hangs, unsafe reading
of files, graphics drivers and controllers, or a measured gain in speed, and only in parts that Podrace uses. Each is a PR
that names the commit it comes from. One that changes how the game plays makes the next release raise
[`GC_LINK_COMPAT`](../Launcher/README.md#link_compat).

## Last looked at

| From | Podrace has | Reviewed up to |
| --- | --- | --- |
| [Dolphin](https://github.com/dolphin-emu/dolphin) | `df62abe0b5`, 21 September 2026 | `df62abe0b5` |
| [YG Dolphin](https://github.com/yougame-co/yg-dolphin) | 0.3.110 | 0.3.110 |

The commits since then were skimmed in December 2026 and none were ported. The first monthly review starts with them.
