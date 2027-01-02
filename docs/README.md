# Podrace's guides

Podrace plays both versions of *LEGO Star Wars: The Video Game*: GameCube and PC. A guide that doesn't name one is for both.

## Playing

Start with the guide for your version:

| Guide | What's in it |
|---|---|
| [GameCube](GC-GUIDE.md) | Setup, saves, loads, display, performance, and what's different from the original |
| [PC](PC-GUIDE.md) | The same for the PC version, and what to do if you can't connect |
| [PC on Linux](PC-LINUX.md) | The Wine that Podrace keeps, graphics packages, native Wayland |

The rest is for both:

| Guide | What's in it |
|---|---|
| [Co-op](CO-OP.md) | Rooms, who decides what, input delay, lost connections |
| [Controls](CONTROLS.md) | Which controllers work, changing buttons, stick calibration, the GameCube adapter |
| [Mods](MODS.md) | What each mod does and in which version, Gecko codes, mods from a file |
| [Replays](REPLAYS.md) | Watching, splits, videos, complete runs, sharing |
| [Streaming and watching live](STREAMING.md) | Letting people watch, OBS, the input window |
| [Troubleshooting](TROUBLESHOOTING.md) | What each message means, updates, reports, where files are |
| [How rollback works](ROLLBACK.md) | GGPO-style rollback, and how each version does it |
| [Hosting a room server](SELF-HOSTING.md) | On your computer, a server or Cloudflare |

To record the GameCube game on a real console:

| Guide | What's in it |
|---|---|
| [Recording on a Wii](podrace-wii.md) | Podrace for Wii, from the Homebrew Channel to your replays |
| [Recording on a Wii with Swiss](podrace-dol.md) | `podrace.dol`, for a Wii with Swiss and an SD card adapter |

What changed in each version is on the [releases page](https://github.com/ellierocks/podrace/releases) and under
**What's new** in Podrace.

## Making mods

| Guide | What's in it |
|---|---|
| [A mod for the GameCube version](gc-modding.md) | From an idea to a pull request |
| [A mod for the PC version](pc-modding.md) | The same, textures included |
| [Practice tools](practice-tools.md) | The rules that the timer, retry, input display and hide scenes keep in both games |

## Working on Podrace

| Both versions | What's in it |
|---|---|
| [The launcher and releases](../Launcher/README.md) | The parts, building, pull request checks, betas and releases |
| [The room server Worker](../Launcher/cloudflare/README.md) | Deploying and testing it |
| [Roadmap](ROADMAP.md) | What comes after 1.0, what is out of scope, and what a change may do |

| The GameCube version | What's in it |
|---|---|
| [The emulator](../ORCA.md) | How its rollback works, determinism, direct links, graphics, the test harness |
| [The GameCube game](../LSW1.md) | The frame boundary, loads against a real Wii, input latency, reset, the link |
| [Fixes from Dolphin](upstream.md) | Why Podrace doesn't merge Dolphin or YG Dolphin, and what was last looked at |
| [`podrace.dol`](../Tools/podrace/dol/README.md) | How the Wii recorder works, its file and its tests |

| The PC version | What's in it |
|---|---|
| [The PC runner](../Launcher/pc/README.md) | How its rollback works, controllers, settings, logs, tests, repairs |
| [Why two PC games stay the same](pc-determinism.md) | Everything a step reads and writes |
| [The PC replay format](pc-replay-format.md) | The `.podrace-pc` file, chunk by chunk |
| [Measurements](pc-measurements.md) | The numbers behind decisions |
| [Windows check](pc-windows-check.md) | A tester's checklist |

## From Dolphin

These came with the emulator that the GameCube version runs in. They aren't about Podrace, and some don't apply to it:
[WIA and RVZ](WiaAndRvz.md), [resource packs](ResourcePacks.md), [dynamic input textures](DynamicInputTextures.md),
[graphics mods](CustomPipelineGraphicsMod.md), [IOCTLs](DolphinDeviceIOCTLs.md) and [Dolphin's own updater](autoupdate_overview.md).
