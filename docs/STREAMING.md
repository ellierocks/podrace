# Streaming and watching live

## Let people watch in their own game

People who aren't playing can watch a run as you play it, in their own copy of the game. They get your inputs and not a
video, so they need the game and a Podrace that runs the same co-op, which the newest
release of both always does. It works for solo and co-op, on GameCube and PC.

1. Enter your name, and before you start the game click **Get a code** under **Let people watch** on **Play**, or in the
   room if you're its host. It has five letters and isn't the room's code, so nobody can take your partner's place with
   it. Your partner reads in the chat that people can watch.
2. Whoever wants to watch enters it under **Watch a run live**, clicks **Watch**, and then **I'm ready**. You see who they
   are, and **Remove** takes someone out.
3. Start your run. It starts without those who aren't ready, and nobody can join until your next run.

They keep watching when you reset. If their connection drops, they get what they missed.

- **It can't slow you down.** You never wait for them, and nothing they do reaches your game.
- **What they see:** your name and your inputs. Neither of you sees the other's IP address.
- **For a race,** you can keep them 30 seconds to 5 minutes behind you.
- **Mods:** they get the names of yours but not the files, so they need the ones that change the game.
- The run is always recorded while people can watch, as the recording is what they're sent. The room server passes it on
  and doesn't keep it.
- **Limits:** Podrace's server carries at most 150 hours of live watching a day for everyone together and 100 watchers a
  run. Once the day's hours are used up, new runs can't start sharing until midnight UTC (runs already being watched keep
  going). A [server of your own](SELF-HOSTING.md) has no daily limit.

## Show your inputs

**Input display** on the **Controls** page opens a small window that shows what each player holds: in play, in replays and
while you watch live. Pick how it looks, whose inputs it shows and its size. In OBS, add it as a **Window Capture**. To see
the game behind it, pick a background color that isn't in it and add a **Color Key** filter.

On Linux with **OBS game capture** on, [add it as a **Game Capture**](#capture-the-game) instead.

The **Input display** mod draws them in the game instead.

## Capture the game

- **On GameCube,** **Background input** under *Settings → Game* keeps the controller working while your stream or chat
  has the focus. It's on at first.
- **OBS on Linux:** **OBS game capture** under *Settings → Game → Streaming* starts either game so that a **Game Capture**
  source can record it. Install [obs-vkcapture](https://github.com/nowrep/obs-vkcapture) first, with its 32-bit library
  (`lib32-obs-vkcapture` on Arch) if your Wine runs the PC game as 32-bit.
  The input display's window is started the same way, so OBS gets it behind a fullscreen game too. Add a **Game Capture**
  for each and choose its window: `podrace-input-display` for the input display. One set to capture any window can switch
  from the game to the input display. If the input display was open when you turned this on, close it and open it again.
- **You don't have to record to get a video.** [Save the replay as one](REPLAYS.md#save-it-as-a-video) afterwards.

## LiveSplit in the game, on Linux

**MangoSplit timer** under *Settings → Game → Streaming* shows OBS's LiveSplit One timer in either game, fullscreen too. It
needs MangoSplit's `mangosplit-run` on your `PATH` or in `~/.local/share/mangosplit/bin`, and the Vulkan backend for the
GameCube version.

Starting a game also loads the splits and autosplitter you saved for it. Set them up in OBS, then run
`mangosplit-obs --remember gc`, or `pc`, `gc-coop` or `pc-coop`. OBS is left alone while its timer has a run on it.
