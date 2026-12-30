# The PC version on Linux

Podrace runs the 32-bit PC game through Wine, and draws it with [DXVK](https://github.com/doitsujin/dxvk), which comes with
Podrace. This is what to install. The rest is in the [PC guide](PC-GUIDE.md), and messages about Wine are in
[Troubleshooting](TROUBLESHOOTING.md#pc-version-on-linux).

## Packages

You need **Wine 10.1 or newer** and a Vulkan driver. With an older Wine or no Vulkan the game still runs, on Wine's own
slower Direct3D.

- **Arch Linux:** `sudo pacman -S wine vulkan-icd-loader` and your graphics driver: `vulkan-radeon` for AMD,
  `vulkan-intel` for Intel or `nvidia-utils` for NVIDIA. If your Wine is a classic multi-arch build, enable `multilib` and
  install the `lib32-` versions of the loader and driver too.
- **Debian:** `sudo dpkg --add-architecture i386 && sudo apt update`, then `wine`, `wine32`, `libvulkan1:i386` and
  `mesa-vulkan-drivers:i386` (AMD, Intel) or `nvidia-vulkan-icd:i386` (NVIDIA, from `non-free`). Debian 12 has Wine 8.0 and
  Debian 13 has 10.0, so get `winehq-stable` from [WineHQ](https://www.winehq.org) for DXVK.
- **Ubuntu:** `sudo dpkg --add-architecture i386 && sudo apt update`, then `wine`, `wine32`, `libvulkan1:i386` and
  `mesa-vulkan-drivers:i386` (AMD, Intel) or the `libnvidia-gl-<version>:i386` of your driver (NVIDIA). Ubuntu 22.04 has Wine
  6.0.3 and 24.04 has 9.0, so get `winehq-stable` from WineHQ for DXVK.
- **Fedora:** `sudo dnf install wine vulkan-loader.i686 mesa-vulkan-drivers.i686`, or `xorg-x11-drv-nvidia-libs.i686` from RPM
  Fusion for NVIDIA.
- **SteamOS:** it has the drivers but no Wine. Install **Proton 11.0** or **Proton - Experimental** in Steam and start
  Podrace with its Wine:
  `PODRACE_WINE="$HOME/.local/share/Steam/steamapps/common/Proton 11.0/files/bin/wine"`. Proton 10.0 is too old.
- **Fedora Atomic** (Bazzite, Silverblue, Kinoite): use Proton's Wine as on SteamOS, or `rpm-ostree install wine` and restart.

**Play** checks all this. Missing Wine stops the game from starting. For an old Wine, no 32-bit Wine or no Vulkan driver it
shows a warning with the packages for your distribution, and you can play anyway.

## Finding the game

If you haven't chosen a folder, Podrace looks for the Japanese 1.0 release in Wine's usual places, Lutris, Bottles and Steam,
and offers **Use this game**. **Choose folder…** takes any other folder.

## Podrace's Wine folder

Podrace keeps its own Wine prefix in `~/.local/share/podrace/pc-wine` and never changes the one your game is in. It's made
the first time you start the game or click **Look for controllers**, which takes a little longer. You can delete it at any
time. Your saves, settings and replays aren't in it.

## Controllers

- **Xbox and other XInput controllers** work.
- **DualSense and DualShock 4** work through Wine. With Steam Input running, one can be listed twice: pick either.
- **A GameCube adapter** in Wii U mode works once Linux lets you open it. Podrace reads it by itself. gc2sdl works too.

If one is missing, see [Troubleshooting](TROUBLESHOOTING.md#controller-doesnt-show-up-or-shows-up-twice). To bind numpad keys
or Caps Lock, right-click the action and pick the key from the list.

## Display

**VSync** is off at first on Linux, for the lowest delay with variable refresh. Whether the picture can tear is up to your
desktop: Hyprland needs `general:allow_tearing` and an `immediate` rule for the game.

## Environment variables

| Variable | What it does |
|---|---|
| `PODRACE_WINE` | The Wine to use |
| `PODRACE_WINEPREFIX` | The prefix to use instead of `pc-wine`. It can't be one with the game in it |
| `PODRACE_PC_DXVK=0` | Uses Wine's own Direct3D instead of DXVK |
| `PODRACE_PC_DESKTOP_MODE=0` | Lets the game change the display's resolution |
