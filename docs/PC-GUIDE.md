# Playing the PC version

A short guide to playing the PC release of *LEGO Star Wars: The Video Game* with Podrace, alone or in
online co-op. [The README](../Launcher/README.md#pc-version) has the details behind each setting.

## You need

- **The Japanese 1.0 PC release**, installed or just its files: a copied game folder works anywhere, as long
  as `LegoStarwars.exe`, `binkw32.dll` and `lego_data` are in it. Podrace only accepts that
  `LegoStarwars.exe`, because the other PC releases have SecuROM copy protection. It never downloads or
  shares the game.
- **Windows 10 or later**, or **Linux** with Wine. Wine 10.1 or newer and a Vulkan driver work best.
  [Packages for each distribution](../Launcher/README.md#requirements-by-distribution).
- For co-op, a partner with the same game and a Podrace version that runs the same co-op. The room says
  if yours don't match. Updating both fixes it.

You can play a Windows and a Linux PC together, but not the PC and GameCube versions.

**Only join people you trust.** The two PCs connect directly, so your partner can see your IP address. The
host's game also corrects the guest's when the two differ, so a host with a changed game could take over
your PC. Joining a stranger's room is like running a program they gave you.

## Set up

1. Get Podrace from the [releases page](https://github.com/ellierocks/podrace/releases). On Windows
   run the `.msi`; on Linux unzip the `linux-x64` zip and start `podrace`. Podrace isn't signed, so Windows
   may say it protected your PC: if the file came from that page, click **More info**, then **Run anyway**.
2. Choose **PC** at the top of the sidebar. **Play** takes you through four steps, and goes on where you
   were if you close Podrace halfway:
   1. **Find your game.** On Linux, Podrace offers the copy it finds. Otherwise click **Choose folder…** and
      pick the folder with `LegoStarwars.exe`.
   2. **Your name**, as your partner sees it. Solo runs don't need one.
   3. **Your controls.** Press a button on the controller you want. If you skip this, the keyboard works, and so does the first
      controller you press a button on in the game. On Linux, click
      **Look for controllers** first.
   4. **Try it.** Start the game, check the picture, sound and controls, then close it. On Linux the first
      start takes longer, while Podrace sets up its own Wine folder.
3. **Play** shows a green dot at the bottom right when you're set up. **Change setup** there brings the steps back.

To change single buttons, open **Controls** and pick your controller.
**Automatic** there is the keyboard and the first controller you press a button on. In solo, Player 2 can press a button on
a second controller of the same kind. **Set all in order** goes through every action.

If your stick drifts, or no longer goes all the way on one side, use **Stick calibration** there: let go of the stick,
then roll it around its edge twice.

### Controls

| | Player 1 | Player 2 |
|---|---|---|
| Move | WASD | Arrow keys |
| Jump, confirm | J | Numpad 1 |
| Attack | K | Numpad 2 |
| Force | L | Numpad 3 |
| Tag | I | Numpad 5 |
| Pause | Esc | |
| Join | | F2, or Start on the second controller |

| | Xbox | PlayStation | GameCube |
|---|---|---|---|
| Jump, confirm | A | Cross | A |
| Attack | X | Square | B |
| Force | B | Circle | X |
| Tag | Y | Triangle | Y |
| Switch character in Free Play | LB, RB | L1, R1 | L, R |

These are the defaults. Online, the host uses their Player 1 controls and the guest uses their Player 2
controls. A guest who only set up Player 1 plays with those. The room shows which controls you'll play with.

| Controller | Windows | Linux |
|---|---|---|
| Xbox and other XInput | Works | Works |
| DualSense, DualShock 4 | Works by USB or Bluetooth | Works, through Wine |
| GameCube adapter (Wii U mode) | Needs the WinUSB driver, which **Controls** can install. Close Dolphin first. | Works, once Linux lets you open it ([how](TROUBLESHOOTING.md#pc-version-on-linux)). Close Dolphin first. gc2sdl works too. |

If Steam Input or DS4Windows is running, a PlayStation controller can be listed twice. Pick either.

## Play online

1. One player clicks **Open a room** on **Play** and sends the four-letter code. The other
   enters it and clicks **Join**.
2. Both click **I'm ready**, then the host clicks **Start the run**. Leave the input delay on **Auto**.
3. **Windows asks about the firewall the first time.** Allow `LegoStarwars.exe`, or your partner can't
   reach you.
4. When the game reaches the diner, the guest presses Start to join.

Resolution, VSync and Display mode are under *Settings → Game → Display*, and **Show ping** is in the room under
**This run → Change**. They're each player's own and don't have to match your partner's.

The run uses the **host's** saves and game options, and the host keeps the progress. Your solo saves
stay separate.

**Ctrl+Shift+R** in the game restarts it. Online, both games restart together.

### If you can't connect

The two PCs connect directly and there is no relay for the PC version, so a few networks can't reach
each other. The room says **Couldn't connect** and what seems to be wrong. Try these in order:

1. Allow `LegoStarwars.exe` through Windows Defender Firewall on both PCs, and turn off any VPN.
2. Install [Tailscale](https://tailscale.com) on both PCs and share the connection.
3. Try another network. Mobile hotspots, schools and workplaces are the usual problem.

## What's different from the original

Levels, cutscenes and gameplay are the original game's. Podrace changes how it runs:

- **The picture** is always 4:3 with black bars, never stretched, at a steady 60 fps.
- **Special effects** can be turned on with any graphics card, not only the original's list.
- **The control stick** gives the same speed in every direction. In the original, a full diagonal push
  on a round stick only walks.
- **Short taps count**, even ones shorter than a frame.
- **Starting is faster**, because the slow graphics card check is skipped.
- **Online and recorded solo runs:** some loads finish at once instead of in the background. The opening
  Nvidia movie plays, as a run's time includes it, and Start, jump or special skips it. Only the movie that the
  title screen plays when nobody touches it is left out.
- **Solo runs you don't record** can turn on **Skip intro** under **Solo** to skip the opening movies without
  changing loading, cutscenes or timing. It's off at first.
- **Volume** under *Settings → Game → Display* turns the whole game up or down, movies too, also while you
  play.
- **Online only:** level music and ambience play on each PC from that player's own Music setting.
  Cutscenes and sound effects still play.

## Mods

The **Mods** page lists the mods that come with Podrace, all off at first. Tick one to have it on in every
game. **Baby menu**, the developers' debug menu, is there for practice. **Nametags** puts each player's name over
their character, and you can have it on without the other player.

Four are for practice. **Room timer** times each room, **Input display** shows what each player presses,
**Room retry** starts the room again when you hold Tag, or what you choose, and press Pause, and **Hide scenes** leaves cutscenes and
status screens out of Baby menu's Go To Scene list.

**English menus** shows menus, prompts, names and the shop in English. Story text and hints stay Japanese.
**Nocuts Noships** skips the cutscenes, intros and three vehicle chapters, but still gives you what you'd earn there.

The **Options** button on a mod opens its settings, such as a size, a colour or which buttons to hold. They count from the next
start of the game, and **Reset to defaults** puts them back.

- **Changes the game:** in a room the host picks these, and their options, for both of you. You both need the same build of
  each, and the room names one that doesn't match.
- **Looks only:** each player picks their own.

**Add a mod** takes a mod's `.zip` file that you [made](pc-modding.md) or got from another player. Mods that you add
aren't checked by anyone at Podrace, and one with code could do harm to your PC, so only add files from people you
trust. In a room you both need the same file of a mod that changes the game.

A mod that doesn't fit your game stops it from starting, and the launcher names it. Replays list the mods
that were on, for both players, and **Watch** turns on the same ones with the same options.

## Replays

Co-op runs are saved to **Replays** as `.podrace-pc` files. Solo runs are too, unless you turn
off **Save a replay** under **Solo** (the same switch as **Save solo runs** under **More** on **Replays**). Recording a solo
run finishes background loads at once, so the file can be played back reliably, and **Skip intro** does nothing
while it's on. If you had **Skip intro** on or saving co-op runs off before solo runs were saved by default, saving
them stays off until you turn it on.

Your best finished run is at the top. Click any run for its splits and details. **…** beside it has the
rest, such as **Export…**, **Delete…** and its other attempts.

**Watch** opens the replay in a window with a floating control bar at the bottom. It hides itself after
2.5 seconds of playing and comes back when you move the mouse, pause, jump or reach the end. Hover or drag
the timeline to see the time, room name and split time (or level), and markers for levels, room splits,
loads, pauses, desyncs and (in combined runs) restarts.

| Action | Keys | Controller (Xbox / XInput) |
|---|---|---|
| Play / Pause | `Space` or `K` | `A` or `Start` |
| Back / forward 5 seconds | `Left` / `Right` | D-pad `Left` / `Right` |
| Back / forward 10 seconds | `J` / `L` | |
| Back / forward one frame (pauses) | `,` / `.` | `X` / `Y` |
| Previous / next room | `P` or `Page Up` / `N` or `Page Down` | `LB` / `RB` |
| Slower / faster (`0.25x` to `8x`) | `-` or `[` / `+` or `]` | `Back` cycles speed |
| Normal speed (`1x`) | `0` | |
| Start / end of replay | `Home` / `End` | |
| Show the controls | Move mouse | |
| Hide the controls until you bring them back | `H` | `B` |
| Stop | `Esc` or `Q` | |

A run you click says whether it's complete for Any%, All Levels, All Minikits, 100% or Free Play, or what's
missing, and lists each chapter with its time and the difference to your best. **Watch** beside a chapter plays from there. Click
a chapter to see its rooms, or type a time (`m:ss`). Recordings from before 0.9.0
don't have minikits, True Jedi and Free Play, so they can't tell those categories. Moderators still verify runs.

### Joining save-and-reset runs

If a run spans multiple segments (save in Dexter's Diner, reset, continue into the next episode), Podrace
can bundle them into one `.podrace-run` archive with unified room splits and Any% timing:

- **Automatic on PC:** when a finished recording continues from your previous recording's save (same
  players, mode, mods and matching save file), Podrace joins them automatically.
- **Manual:** click **Combine into run** on the suggestion card, or **More → Combine…** on
  **Replays**. Click **Rooms…** on a combined run to jump straight to any room in any segment, or
  **Export…** / **Import…** to share it as one file.

Each transition between segments is checked and labelled: **Save verified** (ending and starting save
hashes matched), **Sequence checked** (order, players and mods matched, without ending save hashes),
**Check transition** (playable, but something like mods or the gap changed), or **Mismatch** (save file
changed or timestamps went backwards).

### What each result means

When a replay reaches the end, Podrace reports whether the inputs alone reproduced it:

- **Verified:** the inputs alone reproduced the whole run from start to end with no corrections, desyncs
  or file damage.
- **Played (seeked, not verified):** you jumped or watched from a chapter. Watch from the start without
  jumping to verify the whole run.
- **Played with corrections:** it differed somewhere and a saved state in the file put it right (each
  place is listed). Fine for watching, not verified.
- **Played, but the file has nothing to check it with:** too short or no hashes in the file.
- **Incomplete or damaged:** the recording stopped early or is damaged; it plays up to that point and
  doesn't count as verified.
- **Failed:** it differed and couldn't go on.

**Watch with corrections…**, under **…**, also uses the game states saved in a file you got from someone else, or from
an older Podrace. A file made to do harm could take over your PC that way, so only use it if you trust
whoever made it.

## If something goes wrong

- **It feels slow to respond:** turn **VSync** off. The picture may tear.
- **It stutters on a 75, 144 or 165 Hz screen:** set **Refresh rate** to 60 Hz, or to 120 or 240 Hz if
  your screen has it. The game runs at 60 fps, which doesn't divide evenly into the others. With G-Sync or
  FreeSync, leave it on **Automatic**.
- **Solo ends at once with `code 1` on Windows:** `LegoStarwars.exe` may be set to run as administrator.
  Turn that off in its *Properties → Compatibility*.
- **The game froze:** wait 10 seconds before closing it, so the log can say where.
- **`REPAIRED` shows on screen:** the two games differed and the guest's was corrected. You can play on and
  the run still counts, but please report it.
- **`DESYNC` shows on screen:** the games no longer match. Stop and restart the run.

To report a problem, click **Save a report…** where Podrace says that the run went wrong, or use *Settings →
Updates and help → Save a report…*, **before** starting many more runs, and have your partner do the same. Attach
both zips to an [issue](https://github.com/ellierocks/podrace/issues) with what happened and roughly
when. [What the zip contains](TROUBLESHOOTING.md#reporting-a-bad-run), which includes your player name.
