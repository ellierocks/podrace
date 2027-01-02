# Mods

What you tick on the **Mods** page runs in every game, alone and in a room. Each version has its own list, for the one that is
chosen at the top of the sidebar. Everything is off at first, except **Nametags** on GameCube. To make one, see
[Making mods](README.md#making-mods).

## The mods

**They only change what you see** (**Looks only** on the page):

| | What it does | GameCube | PC |
|---|---|---|---|
| **Nametags** | Shows each player's name over their character | Yes | Yes |
| **Room timer** | Times the level on the left, and the room and the one before it on the right. Hides the game's hints | Yes | Yes |
| **Input display** | Shows what each player holds, in the bottom corners | Yes | Yes |
| **Frame rate and ping** | Shows your own game's frame rate and, in a room, the ping to your partner | Yes | Yes |
| **English menus** | Menus, prompts, names and the shop in English. Story text and hints stay Japanese | Not needed, it's in English | Yes |

**They change the game:**

| | What it does | GameCube | PC |
|---|---|---|---|
| **Room retry** | Hold Tag and press Pause to start the room again, from the door you came in by. That's Y and Start on a GameCube controller | Yes | Yes |
| **Hide scenes** | Leaves cutscenes and status screens out of the debug menu's Go To Scene list | Yes | Yes |
| **Baby menu** | The developers' debug menu, in the pause menu | As a Gecko code | Yes, with pausing in cutscenes |
| **[Nocuts Noships](#nocuts-noships)** | Skips cutscenes, intros and the three vehicle chapters. You still get what you'd earn there | As a Gecko code | Yes |
| **Fast loads** | Leaves the disc's delays out, for NoCuts runs that allow it. It turns itself off in each new room and when Podrace restarts, so you don't record a run with it by accident | Yes | Not needed, there is no disc |

**Options** on a mod has settings such as its size and color, or which buttons to hold. They count from the next start of the
game. **Reset to defaults** shows up there once you change one.

A replay lists the mods and codes that were on, for both players, and **Watch** turns on the same ones.

## In a room

- **GameCube:** the host picks everything on the page for both of you, options and Gecko codes too.
- **PC:** the host picks the mods that change the game, with the host's options. Each of you picks your own that only change
  what you see.

For a mod that the host picks, you both need the same build of it. The room names one that doesn't match. Gecko codes
come from the host, so the guest doesn't need to have them.

## Gecko codes (GameCube)

Podrace comes with Baby Menu, Cutscene Pausing, No Title Movie, Nocuts Noships 4.0, Only Barrel and Skip Status Screens.
**Add** takes your own: write or paste them, pick a file, or take the ones your Dolphin has for the game.

A code that sets values, such as studs or characters, is the safe kind. One that rewrites the game's own code while you play can
make the two games drift apart and end the run.

## Nocuts Noships

It skips the cutscenes, the intros and the three vehicle chapters: *Mos Espa Podrace*, *Gunship Cavalry* and *Battle over
Coruscant*. After Episode I you always start between the Episode II and III doors in the diner. Such a run
[isn't complete](REPLAYS.md#whether-a-run-is-complete) in any category.

It shows the status screen after each chapter. On PC it counts up at the game's own pace, and you
tap Jump to advance through it. That also works on the first one of a new game if you got 0 studs in *Negotiations*, where
the game itself doesn't allow it. On GameCube it counts up at once. To go straight to the next chapter in Story, turn on the code **Skip Status Screens** as well on GameCube, or
**Skip status screens** under **Options** on PC. You still get what the screens give.

On GameCube, Count Dooku's fight has all its phases, and he only ever throws the barrel, so you don't need **Only Barrel** for it.

## Mods from a file

Click **Add** and then **Full mod from a file…** on GameCube, or **Add a mod** on PC, and pick a `.zip` that you made or got from
another player. It's off until you turn it on.

**Only add files from people you trust,** as nobody at Podrace has checked them. On PC, one with code can do anything on your
computer. On GameCube it runs inside the emulated console, but can still crash the game or damage a save. Podrace never
downloads or sends any, so for one that changes the game you both need the same file. On GameCube that goes for every mod.

An added mod says **Added by you** under its name. **Folder** opens the folder with its file, to send it to someone. **Remove**,
then **Remove it**, deletes Podrace's copy. Podrace may also tell you:

- **It was made for a newer Podrace. If something in it doesn't work, update Podrace.** The mod was added, but has something
  that your version doesn't know and leaves out.
- **Files Podrace can't use**, under the list, has the files in that folder that don't work as a mod, each with the reason. If
  it says to add the file with the button on the page, do that.
