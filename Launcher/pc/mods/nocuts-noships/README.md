# Nocuts Noships

coolestto's Nocuts Noships for the PC game: LEGO Star Wars without its cutscenes and without its three vehicle
chapters. **It skips parts of the game on purpose.** Podrace has had it for the GameCube version for a while, and
this does what version 4.0 of that code does, apart from what is listed below.

- Cutscenes end at once. The game puts everyone where the scene would have left them and carries on.
- The opening crawl and the intros of the chapters are never loaded.
- *Mos Espa Podrace*, *Gunship Cavalry* and *Battle over Coruscant* are skipped. They're completed when you would start them:
  one of their rooms loads for a moment, and then the status screen. You get 75,000 studs for the first
  and 70,000 for each of the others, once. The game has no Free Play for them.
- After *Darth Maul*, *Count Dooku* and *Darth Vader* the status screen leads to the diner, without the ending. After *Darth
  Maul* you always start between the Episode II and III doors, even if you had been in the diner since *Negotiations*.
- Status screens that show count up at the game's own pace, each tap of Jump finishes one entry, and the save menu after
  them opens when it always does. One thing differs: the game ignores Jump on the first status screen of a new game,
  *Negotiations*'. Here it works there too if you collected no studs.
- *Jedi Battle*'s arena picks the same droids each time, in both of its phases, however you came in.
- The camera can't drop Player 2 while a room is about to load.
- Rooms that load the next one as you walk show the game's own "Loading" text.
- Player 1 goes to the title screen by holding Pause, Jump, Attack and Special together.

In a room, both players need it.

**Skip status screens** in its options is off at first. With it on, the end of a chapter in Story goes straight to the next
one, or to the diner after an episode's last, and no room of the vehicle chapters loads. Studs, minikits, characters and
progress count as usual. Nothing asks you to save in between: the diner's shop asks on the way out, as it always has. Up to
1.3 the mod always did this. Free Play and the bonus level always show theirs.

Ported from [`nocuts.s`](../../../podrace/assets/nocuts.s), which explains each rule and where it comes from.

## Different from the GameCube version

- That one hides the button press that would have skipped a scene from the game. Nothing was pressed here, so there is
  nothing to hide.
- The random numbers of *Jedi Battle* start from the same value for its first pick, but the two versions don't use them in the same
  order. Don't expect the same fight as on GameCube.
- The PC game goes to the credits after the bonus level each time, not only the first. This always goes to the diner.
- Count Dooku throws whichever object he picks, as he always does. On GameCube he only ever throws the barrel. The fight is
  otherwise the normal one in both, and only its scenes are skipped.
- The GameCube code still speeds up the status screens that show, as if A was tapped in every frame. This did up to 2.1.
- After the bonus level you start in front of the diner's doors, not at the level's own.

The seeding of the pick, the guard for Player 2 and the minikits of skipped chapters come from Joeyfordayz and
Sonic7's NoCut for the western PC game.

## Versions

The version is that of [Joeyfordayz's NoCut](https://github.com/Joeyfordayz/Joeys-LSW1-Mod-Launcher), so that the same
number skips the same things in the western and the Japanese game. Change both together. 2.2 is only here so far: it
leaves status screens alone, which NoCut 2.1 speeds up.

`mods.py` also builds 2.1 from this `mod.c`, with `NOCUTS_VERSION`, and the launcher picks it for replays that were
recorded with it. Without its faster status screens their inputs wouldn't fit. It isn't on the Mods page.

## Evidence

Confidence is lsw1-decomp's for its match with the GameCube version. "Read" means the decomp has no
match there, so the code was read in the PC version.

| Function or data | PC | Confidence | What it does |
| --- | --- | --- | --- |
| `fn_8011D78C`, the cutscene update | `0x41cde0` | read | Runs the cutscene that holds up the game. At `0x41d35c` it asks whether the scene (its only argument) has finished, and if so does what the scene ends with, such as loading a room. |
| Has a cutscene finished | `0x4accc0` | read | Takes a scene and returns bit 0x1000 of its `+0x84`, which means it's at its end. |
| `NuAnimDataFixPtrs` | `0x4b0350` | strong | Despite the name, seeks the scene it's given to its end, sets bit 0x1000, and puts everything in its last pose. |
| `lbl_8040AFB4` | `0x32a0314` | confirmed | 1 while a scene waits for its music. |
| `lbl_8040A770` | `0x78b2f4` | read | Whether there is music to wait for. The scene update tests it before that flag and clears both together. |
| `Menu_FullReset`, the level switch | `0x457f90` | strong | At `0x458c8b` it calls the next function, then reads the target, moves area to previous and target to area, and chapter to previous chapter. A restart from a door doesn't get there. |
| `fn_800CCAFC` | `0x450bc0` | read | Clears up the level it's given, its only argument, before the next. |
| Area | `0x772434` | read | The number of the room the game is in. |
| `lbl_804093B0` | `0x772438` | confirmed | The room to load next, or -1. |
| Previous area | `0x77243c` | read | The room before this one. |
| Next area | `0x772440` | read | The room this one leads to, from its level data (`+0x46`), or -1. |
| Chapter | `0x7731a8` | read | From the level table, for the room in area. -1 for none. The switch keeps the old one, and the diner puts you at that chapter's door. |
| Free Play | `0x7992f8` | read | 0 in Story, 1 in Free Play. The diner sets it when a chapter is picked, before the switch. |
| Status init, `fn_800D9BB8` | `0x48f300` | read | Takes the chapter and 0. Writes the chapter's progress, opens the next one and lists the steps of the screen. The switch calls it at `0x458d1d` for rooms that are status screens. |
| Status state, `lbl_801DCF5C` | `0x79b070` | read | Players, a byte, 0 if there are fewer than two. The rows below are parts of it. |
| Its chapter | `0x79b075` | read | A byte. 20 is the bonus level. |
| Its next chapter | `0x79b076` | read | A signed byte, -1 for none. |
| Its two characters | `0x79b07c`, `0x79b07e` | read | Signed 16-bit IDs copied from the players by status init. |
| Diner party update | `0x4186b0` | read | Status exit calls this with 1 and the two character IDs. It rejects locked characters and duplicates, checking Player 1 first. Repeat on a skipped Story return to the diner so Player 1 can take the character Player 2 just vacated. |
| Its studs | `0x79b088`, `0x79b08c` | read | What each player collected in the chapter, to be added to the total. |
| Its steps | `0x79b0a0` | read | Bytes, ending with -1. 3 adds the studs, 4 the minikit bonus, 5 the characters, 10 is the menu, and 11 to 13 come after it. |
| Its level studs | `0x79b0c4` | read | What both players collected, a float that status init sets. The screen only reads it. |
| Its first-time flag | `0x79b0d8` | read | A byte, 1 when the chapter was completed for the first time. With chapter 0, the status update then ignores Jump. Nothing else reads it after status init. |
| Its minikit bonus | `0x79b0c3` | read | A byte, 1 when the last minikit was found just now: 50,000 studs. |
| New characters, `lbl_8040A6CC` | `0x79ad78` | read | Their ids, ending with 0xff. |
| `fn_800AAE44` | `0x418270` | read | Unlocks the character it's given. |
| Status exit, `fn_800DF0D0` | `0x492ba0` | read | Its argument is 0 for Continue Story and 1 for the diner. Sets the target to the next chapter's first room, to the diner (`0x7b`), or after the bonus level to the credits (`0x7d`). |
| Credits flags | `0x799590`, `0x799594` | read | Set by the exit only on the way to the credits, and read by the switch and the title. |
| Chapter table | `0x7728b8` | read | `0x68` bytes for each. The flags are at `+0x32`, so `0x7728ea` for the first, and 4 marks the endings of the episodes. |
| Status update, `fn_800DA478` | `0x492c40` | read | At `0x492e0a` it starts to check for the first screen of the game, where Jump does nothing, and for Jump pressed: bit 0x40 of `+8` in the player's pad (`0x3293f88`), which has new presses, where `+4` has what is down. A press finishes the entry that is showing, and `0x48f2d0` goes to the next. At `0x493c37` it sets the wait after the menu, a float at `0x79b0b8`, to 1 second. 2.1 changes both: if the first-time flag is 0 it goes to `0x492e40`, where a press goes, and it waits 0 seconds. |
| Progress, `lbl_803E0298` | `0x329c120` | read | The save. `0x329c122`, a byte, is in how many chapters you are a True Jedi. |
| Which diner start | `0x329c123` | read | In the save, a byte. The diner's init (`0x452fb0`) starts you between the Episode II and III doors and sets it to 1 if it's 0 and *Negotiations* is completed. The mod clears it after *Darth Maul*. |
| Chapter records | `0x329c230` | read | 8 bytes for each of 19: open, completed, True Jedi (`0x329c232` for the first) and all minikits, each 0 or 1, then how many minikits at `+4`. The byte at `+8` is the next chapter's first. |
| `gTotalStudsBalance` | `0x329c324` | read | The studs in the save, 32 bits. |
| `lbl_80409118` | `0x79a050` | confirmed | 1 while the picture wipes after leaving a chapter from the pause menu. The players can't move until it's 0. |
| `gDebugStreamingDisplayEnabled` | `0x799624` | read | The debug menu switches it at `0x45d247`. The panel (`0x480760`) then shows the name of the room that is loading. |
| Which minikits | `0x329c130` | read | In the save, 16 bits for each room, a bit for each minikit found in it. From NoCut: a save with every minikit has `0x1f` for both rooms of *Gunship Cavalry*, `0x3ff` for *Battle over Coruscant* and 0 for *Podrace*. |
| Camera drops a player | `0x431724` | read | Calls `0x42daa0` with the player and 0 when they are out of view. |
| Drop a player | `0x42daa0` | read | Its arguments are the player and 0. Clears bit 0x80 of the character's `+0x204`. |
| Arena pick | `0x44c048` | read | *Jedi Battle*'s only call to `NuRand` for its droids: six draws in one step, stored from `0x798e14`. |
| Arena phase | `0x798d54` | read | 4 and 5 are the two picks, 16 bits. |
| `lbl_80407B48` | `0x77a0ec` | read | The state of the game's random numbers: `NuRand` (`0x4c3ad0`) uses it when it's given no other. |

The room numbers in the code are the same in both versions: the level table at `0x76d0d8` (`0xa8` bytes each) and the
lists of rooms in the chapter table were compared with the GameCube's.
