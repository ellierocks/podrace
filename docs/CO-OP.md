# Playing co-op

This is for both versions of the game. Set yours up first, with the [GameCube](GC-GUIDE.md) or [PC](PC-GUIDE.md) guide.

Both have GGPO-style rollback: the game doesn't wait for your partner's inputs, but guesses them and corrects itself when it was
wrong. [How rollback works](ROLLBACK.md) explains it. To play, all you need is below.

**Only play with people you trust.** Your partner's computer can see your IP address. In a PC room the host's game also
corrects the guest's when the two differ, so a host with a changed game could take over the guest's PC. Joining a
stranger's room is like running a program they gave you. What your two games send each other is encrypted, with keys
that they make through [the room server](#another-room-server), so trust that too.

## Start a run

1. One player clicks **Open a room** on **Play** and sends the four-letter code, which **Copy code** beside it copies.
   The other enters it and clicks **Join**.
2. The panel at the top of the room always says what to do next, or what's in the way.
3. **This run** lists what the next run has on. **Change** beside it opens the options. When the host changes one that
   counts for both of you, you both ready up again. **Save a replay** there is your own choice, and stays that way for later
   co-op runs in both games. So is **Practice**, for a replay that [isn't a run](REPLAYS.md#practice).
4. You both click **I'm ready**, and the host clicks **Start the run**.

**Chat** on the right is for the two of you: type and press Enter. It also lists what happens in the room, such as a lost
connection.

You both need the same version of the game, and a Podrace that runs the same co-op for it. An update that only changed the
other version of the game, or nothing in co-op, doesn't get in the way. The room says which of you has to
update, and has a message to copy for your partner if it's them. A Windows and a Linux PC can play together. A GameCube
and a PC player can't.

## Who decides what

| | GameCube | PC |
|---|---|---|
| **Input delay** | The host | The host |
| **Mods** | The host, all of them | The host picks those that change the game. Each player picks their own that only change how it looks |
| **Gecko codes and Fast loads** | The host | Not in the PC version |
| **Player 1** | The host, unless they click **Swap ports** | The host |
| **Controls** | Each player's own | Each player's own Player 1 controls. A guest who has changed their Player 2 controls plays with those |
| **Display** | Each player's own | Each player's own |
| **Saves** | The host's. The host keeps the progress | The host's. The host keeps the progress |
| **Start from** | The host: their own saves, a new memory card, or the Free Play and Minikit Rush save | The host: their own saves, or the Free Play and Minikit Rush save |
| **Options in the game's menus** | Shared, as you both see one game | The host's. Music plays by each player's own setting |

For a mod that the host picks, you both need the same build of it. The room names one that doesn't match.

## Input delay

A few frames between your press and the game give your partner's inputs time to arrive, so that
[rollback](ROLLBACK.md) has less to correct. Leave it on **Auto**, which follows your connection as you play, up to 6 frames.

- **On PC** it is 1 frame for a ping up to about 225 ms. It goes up within about 2 seconds when the ping gets too high for that, or
  when one of your PCs takes long to correct, and back down once it has been better for 10 seconds. Loads, which can't be
  corrected, have a longer delay of their own that follows the ping in the same way.
- **On GameCube** it starts at 1 frame, or higher on a long link. Each game then changes its own delay: up when corrections
  start to show, and back down once things are steady.

A fixed number holds the delay for both of you. Lower feels more direct but corrects more often.

### If only co-op stutters

Play a solo run first. If that stutters too, it's your computer: see the guide for
[GameCube](GC-GUIDE.md#performance) or [PC](PC-GUIDE.md#performance). Otherwise turn on the **Frame rate and ping** mod, and see
whether the hitches line up with a jump in the ping:

- Use a cable instead of Wi-Fi, and pause big downloads.
- The host can try a higher fixed input delay, which also helps when you live far apart.

### For the host, on GameCube

**Advanced** under **This run** has two more options. **Pause rollback on drop-out** is for a player who drops out of the game for more than
3 seconds: they watch live, and pressing Start to come back adds about one round trip of delay. **Dual core** draws on a separate
thread, which can help when long corrections stutter. It's experimental.

## Reset, stop and play again

- **Ctrl+Shift+R** in the game resets both. On GameCube both games reset on the same frame, as with the console's
  button, which skips the endings of episodes. On PC both games close and open again, from the host's saves. If your
  partner isn't ready within a minute, the run doesn't restart, and **Don't restart** gives it up sooner. You both ready
  up again when you like.
- **Stop the game** in the launcher, or closing the game window, ends the run for both of you. You're both back in the
  room, which says how it ended and how it compares with your best.
- **Play again** readies you up for the next run. **Show replay** opens it in Replays, where you can watch it once you've
  left the room.

## If the connection drops

A short drop doesn't end the run. The game waits for your partner and goes on once the link is back.

- **The link between the games:** GameCube shows **Waiting for your friend…** and then **Reconnecting to your friend…**. On PC both
  games stand still, and the room says **Lost the link, reconnecting…**.
- **The room server:** the run goes on, as it doesn't need the server. Your seat is held for two minutes while the
  launcher gets back in, also if the run ends meanwhile. A reset still reaches your partner once both of you are back.

The run ends when nothing arrives from the other game for a minute on GameCube, or for 30 seconds on PC.

## When the direct link won't connect

The two games connect directly. Most homes can, but two players who both have a strict network can't: some mobile
networks, schools, workplaces, and providers that share one address between customers. On PC, two such networks can still
connect if both have IPv6, which Podrace uses by itself. Otherwise the room stays on **Finding a path to** your partner, or
says **Couldn't connect** and what seems to be in the way. Try these in order:

1. **Firewall and VPN.** On PC, allow `LegoStarwars.exe` through Windows Defender Firewall on both computers. Turn off any
   VPN.
2. **[Tailscale](https://tailscale.com)** on both computers, for the PC version only. The games then reach each other through
   it. You can leave it on: PC games use it only when no other way connects, and otherwise take the one with the lowest ping.
   The GameCube version never uses a VPN's addresses, so Tailscale doesn't help there yet.
3. **Another network.**
4. **A TURN relay**, for the GameCube version only, if you have one. Enter it under *Settings → Advanced*, which is there while
   **GameCube** is chosen. Podrace doesn't run one.

## Another room server

Rooms go through Podrace's own server, so there's nothing to set up. You can also
[host one](SELF-HOSTING.md), on your computer or for a group. Everyone in a room needs the same one, under *Settings →
Online → Room server*.
