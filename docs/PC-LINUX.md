# The PC version on Linux

Podrace runs the 32-bit PC game through Wine, and draws it with [DXVK](https://github.com/doitsujin/dxvk), which comes with
Podrace. You don't have to install Wine: Podrace gets its own and keeps it up to date. The rest is in the
[PC guide](PC-GUIDE.md), and messages about Wine are in [Troubleshooting](TROUBLESHOOTING.md#pc-version-on-linux).

## What you need

An x86-64 PC and a 64-bit Vulkan driver, which most desktops have. SteamOS, Bazzite and other systems for games need nothing else.

- **Arch Linux:** `sudo pacman -S vulkan-icd-loader` and `vulkan-radeon` for AMD, `vulkan-intel` for Intel or `nvidia-utils` for
  NVIDIA.
- **Debian and Ubuntu:** `libvulkan1` and `mesa-vulkan-drivers` (AMD, Intel) or NVIDIA's own driver.
- **Fedora:** `vulkan-loader` and `mesa-vulkan-drivers`, or `xorg-x11-drv-nvidia-libs` from RPM Fusion for NVIDIA.

## Steam Deck

We haven't tried Podrace on a Steam Deck. It should go like this, so please [tell us](https://github.com/ellierocks/podrace/issues)
if it doesn't:

1. Hold the power button and choose **Switch to Desktop**.
2. [Install Podrace](../Readme.md#install) there and open **PC**. Wait until it has [its own Wine](#podraces-wine).
3. In Steam, choose **Games → Add a Non-Steam Game to My Library…** and pick `podrace`. Started from Steam, the game gets the Deck's own
   controls as a controller. Without that they're a mouse and keyboard on the desktop.

## Podrace's Wine

The first time you open **PC**, Podrace downloads Valve's Proton without Steam, in
[Kron4ek's builds](https://github.com/Kron4ek/Wine-Builds): about 75 MB, and 650 MB on your disk. If that download is cut
off, the next start asks only for the rest. Each Podrace uses
the version it was tested with, so a newer one comes with an update of Podrace. It's set up and tried beside the one
you have, never while a game is open. If it doesn't work on your computer, you keep the one you had.

It's in `~/.local/share/podrace/wine`, with a Wine prefix of its own. Podrace never changes the prefix your game is in. Your saves,
settings and replays aren't in it, so you can delete the folder while Podrace is closed.

Until it's there, or if the download fails, Podrace uses the Wine you have installed, in `~/.local/share/podrace/pc-wine`. That needs
**Wine 10.1 or newer** with 32-bit support, or the game runs on Wine's own slower Direct3D. **Play** says what's missing. Once Podrace has
its own Wine, you can delete `pc-wine`.

To use another Wine, start Podrace with `PODRACE_WINE` set to it, such as `PODRACE_WINE=wine` for the installed one. Podrace
then doesn't update it.

## Finding the game

If you haven't chosen a folder, Podrace looks for the Japanese 1.0 release in Wine's usual places, Lutris, Bottles and Steam,
and offers **Use this game**. **Choose folder…** takes any other folder.

## Controllers

Xbox and PlayStation controllers work through Wine, and Podrace reads a GameCube adapter itself. [Controls](CONTROLS.md) is about
all of them. If one is missing, see [Troubleshooting](TROUBLESHOOTING.md#controller-doesnt-show-up-or-shows-up-twice).

## Display

**VSync** is off at first on Linux, for the lowest delay with variable refresh. Whether the picture can tear is up to your
desktop: Hyprland needs `general:allow_tearing` and an `immediate` rule for the game.

For the least delay, play in **Fullscreen** with VSync off, and turn on variable refresh and tearing in your desktop's display settings
if it has them. Close programs that keep the processor busy: they delay the game far more than any setting here.

### Faster resets

With **Faster resets** under **Display** in Settings, the game is back in about 1 second instead of 2.3 after a reset (Ctrl+Shift+R), and
starts in about 1 second instead of 2.6. It's off by default, as Podrace then keeps its Wine running for the next game: a
`podrace-pc.exe` and about ten programs of Wine's in your task manager. They take about 110 MB of memory and wake the processor about 1,000 times a second,
which may use more battery on a laptop or Steam Deck.

They end when you close Podrace, and after 5 minutes in which you didn't use it, or one behind another window. They come back when
you do. In a room they stay, as your partner may start the game. It needs Podrace's own Wine.

### Native Wayland

On a Wayland desktop, the game normally runs through XWayland. **Native Wayland** under **Display** in Settings runs it without. It's off by
default, and what it does depends on your desktop:

- **Some scaled desktops, such as Hyprland at 150%:** the game is sharper. They tell X11 programs that the screen is smaller than it is, and
  stretch what they draw. On Wayland the game draws at your screen's full resolution, still in 4:3.
- **Desktops that aren't scaled, and KDE Plasma:** it looks and feels the same.
- **Screens of different sizes:** in fullscreen the picture may be too small or cut off, because Wine can't choose which screen the game opens
  on. Turn the setting off if that happens.

In a window, your desktop decides where the game opens, so **Window position** goes away.

It needs another Wine, which Podrace downloads when you turn it on: about 75 MB, and 700 MB in `~/.local/share/podrace/wine-wayland`.
Until that's ready, the game runs as before. Turn it off, and Podrace deletes that Wine the next time it starts.

The setting isn't there with a Wine of your own from `PODRACE_WINE` or `PODRACE_WINEPREFIX`. On a desktop without X11 it isn't either, because the
game always runs this way.

## Environment variables

| Variable | What it does |
|---|---|
| `PODRACE_WINE` | The Wine to use instead of Podrace's own, in the prefix `pc-wine` |
| `PODRACE_WINEPREFIX` | The prefix to use, with the installed Wine or `PODRACE_WINE`. It can't be one with the game in it |
| `PODRACE_PC_DXVK=0` | Uses Wine's own Direct3D instead of DXVK |
| `PODRACE_PC_DESKTOP_MODE=0` | Lets the game change the display's resolution |
