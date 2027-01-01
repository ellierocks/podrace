# Podrace's guides

## Playing

| Guide | What's in it |
|---|---|
| [GameCube](GC-GUIDE.md) | Setup, controls, saving, loads, mods and Gecko codes, performance |
| [PC](PC-GUIDE.md) | Setup, controls, display, what differs from the original, mods |
| [PC on Linux](PC-LINUX.md) | The Wine that Podrace keeps, graphics packages, less input delay |
| [Co-op](CO-OP.md) | Rooms, who decides what, input delay, lost connections |
| [Replays](REPLAYS.md) | Watching, splits, videos, complete runs, sharing |
| [Streaming and watching live](STREAMING.md) | Letting people watch, OBS, the input window |
| [Recording on a Wii](podrace-wii.md) | Podrace for Wii, from the Homebrew Channel to your replays |
| [Recording on a Wii with Swiss](podrace-dol.md) | `podrace.dol`, for a Wii with Swiss and an SD card adapter |
| [Troubleshooting](TROUBLESHOOTING.md) | What each message means, updates, reports, where files are |
| [Hosting a room server](SELF-HOSTING.md) | On your computer, a server or Cloudflare |

What changed in each version is on the [releases page](https://github.com/ellierocks/podrace/releases) and under
**What's new** in Podrace.

## Making mods

| Guide | What's in it |
|---|---|
| [A mod for the PC version](pc-modding.md) | From an idea to a pull request, textures included |
| [A mod for the GameCube version](gc-modding.md) | The same, for the GameCube game |
| [Practice tools](practice-tools.md) | The rules that the timer, retry, input display and hide scenes keep in both games |

## Working on Podrace

| Document | What's in it |
|---|---|
| [The launcher and releases](../Launcher/README.md) | Building, the parts, pull request checks, betas and releases |
| [The PC runner](../Launcher/pc/README.md) | Settings, logs, tests, how a desync is repaired |
| [The GameCube game](../LSW1.md) | The frame boundary, loads against a real Wii, input latency, reset, the link |
| [Fixes from Dolphin](upstream.md) | Why Podrace doesn't merge Dolphin or YG Dolphin, and what was last looked at |
| [The emulator](../ORCA.md) | How rollback works, determinism, direct links, graphics, the test harness |
| [`podrace.dol`](../Tools/podrace/dol/README.md) | How the Wii recorder works, its file and its tests |
| [Why two PC games stay the same](pc-determinism.md) | Everything a step reads and writes |
| [The PC replay format](pc-replay-format.md) | The `.podrace-pc` file, chunk by chunk |
| [Measurements](pc-measurements.md) | The numbers behind decisions |
| [The room server Worker](../Launcher/cloudflare/README.md) | Deploying and testing it |
| [Roadmap](ROADMAP.md) | What comes after 1.0, what is out of scope, and what a change may do |
| [Windows check](pc-windows-check.md) | A tester's checklist for the PC version |

## From Dolphin

These came with the emulator Podrace is built on. They aren't about Podrace, and some don't apply to it:
[WIA and RVZ](WiaAndRvz.md), [resource packs](ResourcePacks.md), [dynamic input textures](DynamicInputTextures.md),
[graphics mods](CustomPipelineGraphicsMod.md), [IOCTLs](DolphinDeviceIOCTLs.md) and [Dolphin's own updater](autoupdate_overview.md).
