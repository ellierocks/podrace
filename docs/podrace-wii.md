# Recording on a Wii

Podrace for Wii starts the real disc on a real Wii from the Homebrew Channel, and records what you play onto the SD card in
the Wii's own slot. Podrace then shows the run with your other [replays](REPLAYS.md): with its splits and times, to watch,
check or save as a video.

**It's new.** Here the Wii runs the game on its faster processor, and Podrace for Wii holds the loads back to what the same
disc takes from Swiss. That is still being checked against runs from the same Wii. [`podrace.dol`](podrace-dol.md) is the
way whose loads are known to match: it needs Swiss and an SD card adapter in memory card slot B.

## You need

- The **USA disc** (`GL5E4F`, revision 0), and a Wii that reads GameCube discs and has GameCube controller ports. With any other
  disc or revision, Podrace for Wii says so and doesn't start the game.
- The **Homebrew Channel**.
- A **FAT32 SD card**, in the slot on the front of the Wii. An hour takes about 3 MiB.
- A GameCube controller, and your usual memory card in slot A.
- To watch, check or save your runs as a video on your computer: the same game as a [disc image](GC-GUIDE.md#you-need), USA and
  revision 0, set up under **GameCube** in Podrace. **Change setup** on **Play** shows the revision beside **Find your game**.
  Without one, Podrace still copies your runs and shows their times.

## Put it on the card

Open **GameCube → Replays → Record on a Wii** in Podrace and put the SD card in your computer. **Copy Podrace for Wii to the
card** does the rest, and Podrace says when a card can't be used. The button is **Update Podrace for Wii** if the card has an
older version. It is also on [its own release page](https://github.com/ellierocks/Nintendont/releases/latest) as
`podrace-wii.zip`, to unzip onto the card.

## Record

1. Put the SD card and the disc in the Wii. Leave both in until you turn the Wii off.
2. Open **Podrace** in the Homebrew Channel. It shows [a menu](#the-menu): press **Start**.
3. Play. Recording starts as the game boots. Resets and Load Game stay in it, so one recording can hold a whole evening.
4. To stop, hold **L + R + Z + Down** on controller 1 for about a second and a half, until the bar at the top left is full. Let go,
   and turn the Wii off when it is **green**. It is **yellow** while the last of the run is being written.

If you turn the Wii off without stopping, you only lose the last moments. The run is marked **Cut off** and plays up to there.

## The menu

**Up** and **Down** move through the menu. **A** changes a line, **Start** starts the game and **B** goes back to the
Homebrew Channel. It remembers what you chose.

- **Codes** are the Gecko codes that Podrace has, each off until you turn it on. The recording keeps the ones that were on,
  and Podrace names them with the run.
- **Log for troubleshooting** writes `ndebug.log` on the SD card, to attach when you report a problem. It's off until you turn
  it on, as the game starts and resets a little slower with it.
- **Load test** has the game go through its level loads by itself, to measure how long they take on your Wii: one pass in
  about 15 minutes, or ten in under 3 hours. Leave the Wii alone until it turns itself off. The test has a blank memory card
  of its own, so yours isn't touched. Podrace lists the recording as **Load test**, not as a run. It is off again the next
  time.

## Get your runs

Put the card back in your computer and open **Replays**. The rest is as with `podrace.dol`:
[Get your runs](podrace-dol.md#get-your-runs).

## If something goes wrong

- **It says it can't write to the SD card:** check that the card's switch isn't on Lock, and try another card.
- **The bar turns red:** the SD card stopped taking the recording. What was saved until then is still on it, marked
  **Cut off**. Try another card.
- **The game doesn't start:** turn **Log for troubleshooting** on in the menu and try once more. Then put the card in your
  computer, and attach `ndebug.log` and the newest file in `podrace/replays` to an
  [issue](https://github.com/ellierocks/podrace/issues).
- **It doesn't match when it plays:** keep the file on the SD card and attach it to an issue. It has your LEGO Star Wars
  saves in it, but nothing else from your memory card.

## Good to know

- **It never writes to your memory card.** Only the game does.
- **It reads the controllers more often,** so a frame starts from a newer press. The game's speed stays the same.
- **The title screen's idle movie doesn't play**, as in Podrace.
- It is built on [Nintendont](https://github.com/FIX94/Nintendont). How it works is in
  [its own README](https://github.com/ellierocks/Nintendont/blob/podrace/podrace/README.md).
