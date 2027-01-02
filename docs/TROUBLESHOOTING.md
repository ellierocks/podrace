# Troubleshooting

What the launcher's messages mean, what to try for each, and what to send when something went wrong, for both versions of the
game. To set Podrace up, see the [GameCube](GC-GUIDE.md) or [PC](PC-GUIDE.md) guide.

**First, two things that solve most of it:**

- **Restart Podrace.** It updates itself, and both players should have the latest version.
- **Try a solo run.** If that goes wrong too, the cause is on this computer and not the connection.

| What's wrong | Go to |
|---|---|
| Windows says it protected your PC | [Installing and updating](#installing-and-updating) |
| You can't get into a room, or the games don't connect | [Connecting and rooms](#connecting-and-rooms) |
| Something dropped during a run | [Mid-run drops](#mid-run-drops) |
| A run ended by itself | [GameCube](#how-a-gamecube-run-ended) or [PC](#how-a-pc-run-ended) |
| A replay stops, or isn't verified | [Solo runs and replays](#solo-runs-and-replays) |
| The game stutters | Performance on [GameCube](GC-GUIDE.md#performance) or [PC](PC-GUIDE.md#performance), or [only in co-op](CO-OP.md#if-only-co-op-stutters) |
| A controller is missing or drifts | [Controls](CONTROLS.md), or [on Linux](#controller-doesnt-show-up-or-shows-up-twice) |
| Wine or DXVK | [PC version on Linux](#pc-version-on-linux) |

## Installing and updating

**Windows protected your PC**

Podrace isn't signed, so Windows doesn't know it. If you got it from the [releases
page](https://github.com/ellierocks/podrace/releases), click **More info**, then **Run anyway**. Before that, Edge or Chrome may
say that the file isn't commonly downloaded: choose **Keep**.

**How updates work**

Podrace looks for one when it starts, downloads it and checks it. If a download is cut off, the next start asks only for the
rest. Small ones install when you close Podrace. For the others,
**Restart for** the new version in the sidebar installs it right away. Your settings, codes, mods and replays stay. **What's
new** beside the version lists the changes. You can turn updates off under *Settings → Updates and help*.

**Podrace is already open**

Only one Podrace opens at a time, so that two windows can't undo each other's settings and codes. Use the one that's open. If you
don't see it, it may still be closing: it finishes recordings and installs updates first. A copy in another folder counts too, as
they all use the same settings. Podrace 1.0.1 and older don't look for another one, so close those yourself.

**Couldn't check for updates**

GitHub didn't answer. Click **Try again**, or **Check now** under *Settings → Updates and help*.

**The last update was interrupted**

Podrace, or the computer, stopped while an update went in. Podrace puts the old version's files back the next time it opens, and
downloads the update again. If it says that it couldn't put all its old files back, close every game and restart Podrace. If that
doesn't help, install Podrace again, or extract the zip over the old folder. Your settings and replays stay.

If `podrace.exe` itself is missing afterwards, look beside it for `podrace.exe.old`, rename that to `podrace.exe` and start it.

**This copy only links new releases**

Podrace can't write to its own folder. Move it to a folder that's yours, or download the new version from the release page.

**Beta releases**

Every change comes out as a beta first. **Beta releases** under *Settings → Updates and help* gets you each one. Both players need
the same co-op version, so your partner may need betas on too. If you turn it off, you keep your beta until a newer stable
version is out.

**The icon in the apps menu or on the desktop**

On Linux, *Settings → Updates and help → Shortcuts* adds and removes both. If you move Podrace's folder, start `podrace` there once
and they open it again. Before you delete Podrace, turn them off. On Windows the installer asks about the desktop icon. If you delete
it, updates don't bring it back. To have it again, right-click Podrace in the Start menu, open the file location and copy the
shortcut to the desktop.

### The files on the release page

| File | What it's for |
|---|---|
| `podrace-…-windows-x64.msi` | The Windows installer. Take this one on Windows |
| `podrace-…-windows-x64.zip` | Podrace for Windows without an installer: unzip it into a folder of yours and start `podrace.exe` |
| `podrace-…-linux-x64.zip` | Podrace for Linux: unzip it and start `podrace` |
| `podrace-…-windows-x64-update.zip`, `podrace-…-linux-x64-update.zip` | Only for Podrace's own updates. They don't work by themselves, as they have no emulator |
| `podrace.dol` | The [recorder for a Wii with Swiss](podrace-dol.md). Podrace comes with it and can put it on your SD card. [Podrace for Wii](podrace-wii.md) comes with Podrace too, and is also on [its own page](https://github.com/ellierocks/Nintendont/releases) |
| `SHA256SUMS` | Checksums of the other files, to check a download with |

## Reporting a bad run

After a run goes wrong, click **Save a report…** where Podrace says so, in the room or on **Play**.
*Settings → Updates and help → Save a report…* does the same at any time. It saves one zip, and nothing is
sent by itself. Attach it to an [issue](https://github.com/ellierocks/podrace/issues) with a line
about what happened and roughly when. If you can, have your partner save theirs too: each side's log
only shows its own half of the link.

The zip contains:

| File | What it holds |
|---|---|
| `about.txt` | The Podrace version, your OS, and where the GameCube version's emulator and its data are. After a co-op run, also when each run since you opened Podrace started and its id. Your partner's report has the same ids, so the two can be matched. |
| `settings.json` | Your launcher settings. A TURN user and password are replaced by `(set, not exported)`. |
| `launcher.txt` | The launcher's own messages from this session, as shown in the room's chat. What you and your partner typed there is left out, and so is the room's code. |
| `Logs/` | The [logs](#reading-a-run-log) of both versions, with up to ten earlier runs of each (`podrace-run.N.log`, `pc-run.N.log`, and so on), and any small minidumps from a PC crash or freeze (`.dmp`). A log over 8 MB keeps its last 8 MB, since the end of a run explains how it ended. |
| `Config/Dolphin.ini`, `Config/GFX.ini` | The options of the GameCube version's emulator. No other config files are included, because some hold logins. |

The zip does not include your disc image, your replays, your Gecko codes, the files of mods you added or your memory cards.
Your player name is in `settings.json` and in the logs, and your partner's is in the logs.

Your home folder, which often has your real name in it, is written as `~` or, on Windows, `%USERPROFILE%`. The files in
`Logs/` are the exception: Podrace adds them as the games wrote them, so they and the minidumps can still show it. Look
through them before you post the zip in public if that matters to you.

### Reading a run log

| | GameCube | PC |
|---|---|---|
| **Co-op** | `podrace-run.log` | `pc-run.log` |
| **Solo** | `podrace-solo.log` | `pc-game.log` |
| **Replays** | `podrace-replay.log` | `pc-replay.log` |

**On GameCube,** lines starting with `Link` in `podrace-run.log` describe the connection:

- `Link: match … as port N with …, input delay N` when the run starts.
- `Link: up, …` each time the link connects, with the path it took; `Link: lost; rebuilding`
when it drops.
- `Link at frame N: …` every 30 seconds, and `Link at the end: …` when the run ends. These lines
give the counts each way: packets this game sent and how many the other game got, packets
the other game sent and how many arrived here, recent loss each way, and how many times the
link was rebuilt. Loss in only one direction usually points at one player's upload or Wi-Fi.
- `Link: frame N: … rollbacks, … re-run frames, deepest …, … stalls, …` with rollback totals.
- `Link: match ended at frame N (reason): …` with the reason the run ended.

**Debug logs** under *Settings → Advanced*, which is there while **GameCube** is chosen, writes much more from the next game on.
Turn it on only when an issue asks for it, and turn it off for runs.

**On PC,** Podrace's own lines start with `Podrace PC:`.

- `startup` has the version, your system, processor, graphics card and display mode.
- `link path=… adapter=…` each time the two games connect. The path is `lan`, `internet`, `vpn` or `same-pc`, and the adapter
  `cable` or `wifi`. With Wine the adapter can be wrong.
- `input delay 1->2, in loads 4->9, …` when the delay changes.
- `stats` about once a minute, and `summary` at the end, count everything since the start:
  - **The connection:** `rtt_ms` is the ping: the usual one, a high one and the worst. `loss` is what didn't arrive of what the
    other game sent. `gap_over100` is how often nothing came for more than 100 ms, and `reconnects` how often the link was
    rebuilt. `rollbacks` is how often the game corrected a guess.
  - **The picture:** `over25` and `over50` are how often the next picture took longer than 25 and 50 ms, in play and elsewhere.
  - **The two games:** `desync=no` and `drift=no` if they never differed. `repaired=` is how many times Podrace put them right.
- `late picture`: the longest waits for a picture in play, and where the time went.
- `crash` and `freeze`: where the game was when it happened.
- `game exited …` at the end: the code, and how long the game ran.

[The PC runner](../Launcher/pc/README.md#the-log) has the rest, for people who work on Podrace.

## Messages in the launcher

### Connecting and rooms

**Reaching the room server…** stays up, or **Couldn't reach the room server at …**

The launcher can't reach the room server. Check your internet connection. If you entered a
room server under *Settings → Online → Room server*, check the address, or clear it to use
Podrace's own server.

**There is no room ABCD. Check the code with the host.**

The code is wrong, or the host left and the room closed. Room codes are four letters. Both
players must use the same room server: a room on Podrace's server doesn't exist on a community
server.

**Room ABCD is full.**

A room holds two players. If a player dropped out of a run, the room server holds their seat
for two minutes so that player can get back in. See [Mid-run drops](#mid-run-drops).

**Too many wrong room codes. Wait a minute and try again.**

Ten different codes that are no room's came from your internet connection within a minute, so the room server
refuses joins from it for a minute. This is what stops someone from trying every code to get into other people's
rooms. Wait a minute, ask the host for the code again, and join. Opening a room of your own works meanwhile. Others
on your network count with you: on a shared one, such as a university's, somebody else's tries can be the cause.

**This room server speaks protocol N, your launcher M: update Podrace.**

The launcher and the room server are different generations. Restart Podrace to update it. If
you run your own room server, update it too: see [Self-hosting](SELF-HOSTING.md#updating).

**This room server is too old for this Podrace. Whoever runs it has to update it.**

You're on a room server that somebody hosts themselves, and it is older than Podrace 0.9.22. Ask whoever runs it to
[update it](SELF-HOSTING.md#updating), or empty *Settings → Online → Room server* to use Podrace's own.

**(name) needs a newer Podrace**, **You need a newer Podrace** or **You need the same Podrace**

The two copies run different co-op versions. Whoever has the older one restarts Podrace to update and joins
again. **Copy a message for them** has what to tell your partner. With betas on for only one player, the beta
player turns **Beta releases** off and waits for the next stable release, or the other player turns betas on.

**You can't play together yet** or **Check the mods**

The panel says what differs: the version of the game (GameCube or PC), the disc or its revision, or a mod that one of
you doesn't have or has another build of. Gecko codes are the host's, so they never differ.

**Finding a path to (name)…** stays up

The room works, but the two games can't reach each other directly. This happens when both
players are behind strict NAT (CGNAT, some mobile, campus and office networks). For the PC version, connect through
[Tailscale](https://tailscale.com) or another VPN. The GameCube version never uses a VPN's addresses: set a TURN
relay under *Settings → Advanced* instead, or try another network. The PC version has no relay. See
[what to try](CO-OP.md#when-the-direct-link-wont-connect).

**Connecting to (name)…** stays up in a PC room

Under it, Podrace says what seems to be in the way. On Windows, check that Windows Defender Firewall allows
`LegoStarwars.exe` on both PCs. The
[PC guide](PC-GUIDE.md#if-you-cant-connect) lists what to try next.

There's no **I'm ready**

The panel at the top of the room says what comes first: your partner has to join, one of you has to update,
or the mods don't match. On GameCube, **Close Podrace Dolphin** means it's open from *Settings → Advanced*, and your run
needs the same data.

**The host closed the room.**

The host left. Open a new room.

### Mid-run drops

A run doesn't depend on the room server once it starts: the two games talk to each other
directly. The launcher keeps trying to get back into the room in the background.

**Lost the room server; reconnecting. The run carries on over its own link.**

Your connection to the room server dropped. Keep playing. The launcher retries for up to two
minutes and says **Back in the room.** when it gets in.

**Couldn't get back into the room. The run carries on; you'll leave the room when it ends.**

The launcher stopped trying. Finish the run; you go back to the Play page afterwards and can
open a new room.

**The room server no longer holds your seat.**

You were away for more than two minutes, so the room server gave your seat up. Open or join a
new room after the run.

**(name) lost the room server; the run carries on over the link.** / **(name) is back in the room.**

The same thing from your side, for your partner.

**Lost the link, reconnecting…** in the launcher, or **Reconnecting to your friend…** in the game

The link between the two games dropped and is rebuilding. The game waits for your partner
rather than running ahead. Most drops recover within a few seconds. The game shows
**Waiting for your friend…** first and switches to **Reconnecting to your friend…** after five seconds.

### How a GameCube run ended

The panel at the top of the room says how it ended. After a crash, **Open the log** there opens the run's
`podrace-run.log`. If the room is gone too, **Play** says it instead.

**Lost your partner**

Nothing arrived from the other game for a minute. Their game or computer closed, or their
connection went down for longer than a short drop. Start a new run.

**Your partner's game didn't start**

The other game sent no input within a minute of the start. It may have failed to start or is still
compiling shaders after an update. Check that both players can start a solo run.

**The games stopped matching and Podrace repaired it once** (or more often)

The two games differed, the guest's game took over the host's state after a short pause, and the run went on. It still
counts. Its log and replay show the repair, and such a replay never plays back as **Verified**. Please save a report on
both sides and open an issue: a repair is a bug to find, even when the run survives it.

**The games stopped matching**

*Desync at frame N* says where. A repair couldn't put the two games right, or they kept differing, so the run ends rather
than carrying on as two different games. Desyncs haven't been seen in normal play. The usual cause is a Gecko code that rewrites
the game's code while it runs, or a mod you added. Try the run with custom Gecko codes and added mods
off. If it still happens, save a report on both sides and open an issue.

**The game didn't start**

A mod that is on can't run, so the game didn't start. On the computer where it happened, the message goes on to say
which mod and why. Turn that mod off on the **Mods** page, or get its file again. For a mod that comes with Podrace,
update or reinstall Podrace.

**The game crashed** or **The game stopped by itself**

The game's emulator closed unexpectedly on this computer. The replay is saved up to there. Click **Save a
report…** and open an issue.

**(name)'s game crashed** or **(name)'s game ended**

The same on your partner's computer. Their Podrace has the report that says why.

**Run over**

Someone stopped the run or closed the game window. That ends it for both players.

### How a PC run ended

The room says it in the same way. The log is `pc-run.log`, or `pc-game.log` for a solo run.

**Couldn't connect**

The games never reached each other within two minutes. The rest of the message says what seems to be in
the way: a partner whose game didn't start, a firewall or VPN, or a network that blocks direct
connections. See the [PC guide](PC-GUIDE.md#if-you-cant-connect).

**Lost your partner**

Nothing arrived from the other game for 30 seconds.

**`REPAIRED`** or **`DESYNC`** in the corner of the game

These don't end the run. `REPAIRED` means the two games differed and the guest's was corrected: play on,
and please report it. The room then says **The games stopped matching and Podrace repaired it once**, or more often. `DESYNC` means
they no longer match, so stop and start the run again.

**The game couldn't start**, and no mod is named

Click **Open the log**. If it says `LegoStarwars.exe is set to run as administrator`, turn that off in
the file's *Properties → Compatibility*. Otherwise check that the game's folder is still where it was.

**The game couldn't start**, because of a mod

The panel names the mod and what went wrong (a missing file, a mod that doesn't fit this build, or two
mods that change the same place). Turn that mod off on **Mods**, or get an updated file. For a mod that
comes with Podrace, update or reinstall Podrace.

### Solo runs and replays

**The emulator isn't beside Podrace.**

The emulator, which the GameCube version runs in, is missing from Podrace's folder. Reinstall, or extract the whole zip again.
If you keep the emulator elsewhere, set it under *Settings → Advanced*.

**The replay stopped: it no longer matches the run (Desync at frame …)**

If the list says **Older version** beside it, it was recorded before Podrace 1.0, and those replays aren't supported
any more. The file isn't damaged: **Get Podrace** under it opens the version that recorded it, which still plays it. Take its zip, not the installer, and extract it into its own folder. It updates itself
when you close it, so keep the zip and extract it again next time.

Otherwise it was recorded with a different disc revision, or with mods or codes that rewrite the game.
Use the same disc image as the recording. While the replay window is still open, you can jump back and
watch everything before the frame that stopped matching.

**Not verified** (GameCube), or **Unverified** in the controls (PC), while watching a replay

**Verified** strictly means watching from start to end without jumping. Dragging the timeline, jumping, or
watching from a chapter skips full verification. On GameCube, a mid-session split that starts from a saved
state or an older recording with no checksums also can't be verified. Watch from the start without jumping
to check the whole run.

**Failed** after watching someone else's PC replay, or one Podrace has no record of making

**Watch** doesn't use the game states in a file Podrace doesn't know is yours, so it can't put a
difference right. That includes your own runs from an older Podrace.
**Watch with corrections…**, under **…** beside the run, does. Only use it if you trust whoever made the file, because a file made to
do harm could take over your PC that way.

**Leave the room to watch a replay.**

Replays can't play while you're in a room. Leave the room first.

## PC version on Linux

Podrace [gets its own Wine](PC-LINUX.md#podraces-wine). The messages about a missing or old Wine are about the one you installed, which
it uses only until then.

**Podrace couldn't get a Wine of its own**

The message says why. Check your internet connection and the free space on your disk, then click **Check again** on **Play**. If it says that
a version didn't work on this computer, `pc-wineboot.log` in `~/.local/share/podrace` has more. Podrace tries the next version when it's out.

**Wine isn't installed** or **`PODRACE_WINE` couldn't be run**

Click **Check again** on **Play** to have Podrace get its own. Without that, install Wine for your distribution (with 32-bit support
where packaged separately, such as `wine32` on Debian and Ubuntu). If you set `PODRACE_WINE`, check its path, or unset it.

**Podrace's Wine prefix (folder) holds the game** or **The game is inside Podrace's Wine prefix**

Podrace manages `wine` and `pc-wine` in `~/.local/share/podrace` itself and refuses to use a prefix that contains
the game install. Unset `PODRACE_WINEPREFIX`, or point it at an empty directory outside your game
folder.

**Wine couldn't set up the PC game** or **Wine took too long to set up the PC game**

Open the log the message names for Wine's error output: `pc-game.log`, `pc-run.log` or, from the
**Controls** page, `pc-wineboot.log`, in `~/.local/share/podrace`. The cause is often a damaged prefix or, with an
installed Wine, a missing 32-bit package. Close Podrace and delete `wine` and `pc-wine` there. It makes them again
without touching your saves, settings or replays.

**Game runs slowly or falls back to Wine's built-in Direct3D**

Open `pc-game.log` or `pc-run.log` and look for `Podrace PC: DXVK check failed, using system
Direct3D` or `Podrace PC: renderer system Direct3D`. DXVK 3.2.1 needs Wine 10.1+ and a matching
Vulkan loader and hardware GPU driver (32-bit Vulkan packages for classic multi-arch Wine; 64-bit
Vulkan packages for pure WoW64 Wine such as Arch's `wine`). If a Vulkan driver causes crashes, set
`PODRACE_PC_DXVK=0` to force Wine's built-in Direct3D.

### Controller doesn't show up, or shows up twice

- Click **Look for controllers** on **Controls** if Podrace hasn't set up its Wine prefix yet.
- For **DualSense / DualShock 4**, Wine uses raw `/dev/hidraw*` access when your user has
  permission (install `steam-devices` or matching udev rules), and otherwise relies on SDL2 XInput
  mapping. If Steam Input is also active, one pad can appear once as an Xbox controller and once as
  a PlayStation controller: pick either.
- Podrace reads a **GameCube adapter** in Wii U mode itself, while the game or **Controls** is open. Only one
  program can use it, so close Dolphin and gc2sdl. **Controls** then lists each controller by its port. If Podrace says Linux doesn't let it open the adapter, run
  this once and plug the adapter in again:

  ```sh
  echo 'SUBSYSTEM=="usb", ATTR{idVendor}=="057e", ATTR{idProduct}=="0337", MODE="0660", TAG+="uaccess"' |
    sudo tee /etc/udev/rules.d/70-gamecube-adapter.rules
  sudo udevadm control --reload-rules
  ```
- `gc2sdl` also works, and **Controls** lists its controllers as GameCube ones. With a real Xbox 360 controller
  plugged in too, Podrace can't tell them apart, so they all get an Xbox controller's names and buttons.

## Where Podrace keeps things

| | Windows | Linux |
|---|---|---|
| **Settings and Gecko codes** | `%APPDATA%\Podrace\config` | `~/.config/podrace` |
| **Everything else** | `%APPDATA%\Podrace\data` | `~/.local/share/podrace` |

In the second one:

| Folder or file | What it is |
|---|---|
| `Replays` | Your replays. The PC version's are in `Replays/PC` |
| `gc-mods`, `pc-mods` | Mods that you added from a file |
| `gc-saves` | Your GameCube saves, as `card.gci`, which Dolphin can import. `run.gci` is your last Free Play run's |
| `pc-free-play` | The saves of your last Free Play run on PC |
| `pc-host-saves` | The saves for PC rooms that you host, apart from your solo saves |
| `pc-game.log`, `pc-run.log`, `pc-replay.log` | The PC game's logs: solo, co-op and replays. Older ones have a number, and the highest is the newest |
| `pc-video.log`, `pc-prepare-N.log`, `pc-wineboot.log` | Logs of saving a video, of filling in a replay's timeline, and of setting up Wine on Linux |
| `pc-seek` | What makes jumps in PC replays instant: up to 1.5 GB. You can delete it, and Podrace fills it in again |
| `pc-link`, `pc-solo`, `pc-replay`, `pc-recording`, `pc-prepare-N`, `pc-video-N-M` | What a PC game runs from: links to your game's files, and that run's saves. They take almost nothing |
| `Shaders` | GameCube shaders that Podrace fetched, if you turned that on |
| `User` | The emulator's folder: controller setup, shader cache and logs. `User/Cache/ReplaySeek` is what makes jumps in GameCube replays quick: up to 512 MB, and as much again while a solo run is played. `User/Cache/PodraceDiscIndex` is about 20 MB for each disc file. You can delete both |
| `Updates`, `github` | An update that is being downloaded, and GitHub's last answers about new versions. You can delete both |
| `wine` | Linux: the Wine that Podrace keeps for the PC game. It downloads it again if you delete it |
| `wine-wayland` | Linux: the other Wine, for [**Native Wayland**](PC-LINUX.md#native-wayland) |
| `pc-wine` | Linux: the folder for a Wine you installed, about 700 MB. Podrace doesn't delete it once it has its own Wine. You can, unless you installed the game into it, and Podrace makes it again if it needs it |

**More → Open folder** on **Replays** opens the replays. While **GameCube** is chosen, *Settings → Advanced* opens the emulator's
folder and its logs.
