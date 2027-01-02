# How rollback works

Podrace has GGPO-style rollback in both versions of the game. This page says what that means, and how each version does it.
You don't need it to play: [Playing co-op](CO-OP.md#input-delay) has the one setting there is.

## The idea

Both players run the whole game, and send each other only what they press. A press takes time to arrive: with a ping of
100 ms it is on its way for 50 ms, which is three of the game's frames.

Without rollback, a game waits. Every press counts only once it has had time to reach the other side, so the further away
your partner is, the heavier your own controls feel. Rollback guesses instead:

1. **Guess.** What your partner presses on this frame isn't there yet, so the game goes on with the last thing that is.
   People hold the same stick and buttons for many frames in a row, so most guesses are right.
2. **Keep the way back.** While it guesses, the game keeps copies of itself from the frames before.
3. **Compare.** The real press arrives. If it's what was guessed, there's nothing to do.
4. **Go back.** If it isn't, the game returns to the first frame that was wrong, and plays the frames since then again with the
   right inputs. It doesn't show them. You only see the next picture, with your partner where they really are.

That works only if a frame that is played again comes out exactly the same, and if the same inputs give the same game on both
computers. Most of the work is in that.

## GGPO

[GGPO](https://www.ggpo.net) is the library that made rollback known, in fighting games. Podrace follows its method: repeat
the last input as the guess, go back and play again when it was wrong, keep a small input delay so that fewer guesses are
needed, and slow down the computer that is ahead, so that both guess equally often.

**Neither version contains GGPO itself.** The GameCube version's rollback came with the emulator that Podrace is built on,
and the PC version's was written for Podrace. So Podrace has GGPO-style rollback, and doesn't use GGPO.

## In each version

| | GameCube | PC |
|---|---|---|
| **Where it is** | In Podrace's emulator, from [YG Dolphin](https://github.com/yougame-co/yg-dolphin) | In `podrace-pc.dll`, inside the game |
| **What it keeps** | The whole console: memory, processor, sound hardware and disc drive | The game's own memory |
| **How far it goes back** | 12 frames | 8 frames |
| **Past that** | The game waits for your partner's inputs | The same |
| **Input delay** | 1 to 6 frames. On **Auto** each player has their own | 1 to 6 frames, the same for both, also on **Auto** |
| **Where it doesn't guess** | Nowhere. Loading screens take no input, so there is nothing to guess | Loads, and the last step out of a room. Both games wait for the real inputs there |
| **After a wrong guess** | Characters are where they belong on the next picture | They slide there over a few frames, and so does the camera |
| **How the games are compared** | All of memory, once a second | The players, the random numbers and the room on every frame, and a part of the level in turn |
| **If they differ** | The guest's game takes over the host's state, and the run goes on | The same |

**Solo runs** have no partner to wait for, so there is nothing to guess and no added delay.

## More about it

For people who work on Podrace:

- **Both:** [Measurements](pc-measurements.md), the numbers behind the choices.
- **GameCube:** [the emulator](../ORCA.md#how-it-works), its [snapshots](../ORCA.md#rollback-and-snapshots) and
  [input delay](../ORCA.md#input-delay), and [how a run is repaired](../LSW1.md#recovering-a-gamecube-co-op-run).
- **PC:** [how co-op runs](../Launcher/pc/README.md#how-co-op-runs),
  [why two games stay the same](pc-determinism.md) and [how a run is repaired](../Launcher/pc/README.md#repairing-a-desync).
