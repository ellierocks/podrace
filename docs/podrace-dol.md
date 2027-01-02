# Recording on a Wii with Swiss

`podrace.dol` records what you play on a real Wii with the real disc, onto an SD card. Podrace then shows the run with your
other [replays](REPLAYS.md): with its splits and times, to watch, check or save as a video.

It starts from Swiss and needs an SD card adapter in memory card slot B. [Podrace for Wii](podrace-wii.md) starts from the
Homebrew Channel and needs neither, but it is new and its loading times are still being checked.

A recording that plays back with **Matched all console samples from start to end** matched every check in it. What a leaderboard accepts is up to its
moderators.

## You need

- The **USA disc** (`GL5E4F`, revision 0), and a Wii that reads GameCube discs. With any other disc or revision, `podrace.dol`
  says so and doesn't start the game.
- **[Swiss](https://github.com/emukidid/swiss-gc)**, the GameCube homebrew loader.
- A **FAT32 SDHC card** (4 GB or more) in an SD adapter that goes in memory card slot B, with at least 17 MiB free, or 3 MiB for an hour. Use a
  spare card, or copy what's on it first.
- Your usual memory card in slot A, a blank one, or none.
- To watch, check or save your runs as a video on your computer: the same game as a [disc image](GC-GUIDE.md#you-need), USA and
  revision 0, set up under **GameCube** in Podrace. **Change setup** on **Play** shows the revision beside **Find your game**.
  Without one, Podrace still copies your runs and shows their times.

## Put it on the card

Open **GameCube → Replays → Record on a Wii** in Podrace, choose **With Swiss**, and put the SD card in your computer.
**Copy podrace.dol to the card** does the rest, and Podrace says when a card can't be used. The button is **Update podrace.dol** if the card has an older version.
The file is also on the [release page](https://github.com/ellierocks/podrace/releases/latest).

## Record

1. Put the SD card in slot B and the disc in the Wii. Leave both in until you turn the Wii off.
2. Open `podrace.dol` in Swiss, with its normal video and disc settings. Press **A** to record for up to 10 hours, or **X** for up
   to an hour, which is ready sooner.
3. Play. Recording starts as the game boots. Resets and Load Game stay in it, so one recording can hold a whole evening.
4. To stop, hold **L + R + Z + Down** on controller 1 for about a second and a half, until the bar at the top left is full. Let go,
   and turn the Wii off when it is **green**.

The bar is **yellow** while the last of it is being written. **Red** means that the card had errors and the recording stopped early.
The game goes on, and what was recorded until then still plays. The bar can flicker, because the game draws over it.

If you turn the Wii off without stopping, you only lose the last moments. The run is marked **Cut off** and plays up to there.

## Get your runs

Put the card back in your computer and open **Replays**. Podrace copies what is new and never changes the card by itself. If you turn
off **Copy runs from a Wii** under **More**, they stay in a box of their own, **Only on the SD card**, above those **On this computer**. You
can watch them from there, and **Copy them here** copies all that are new. If the card isn't found, use **Import…** on the files in its
`podrace/replays` folder.

Dates are by the Wii's clock. One that is still to come says **Wii clock**: set the date in the Wii's settings.

A run that is **Only on the SD card** has two more things under **…**. **Copy to this computer** keeps it with your replays and
leaves the one on the card. **Delete from the SD card…** makes room on the card, and asks first, because that is the only copy.
Podrace doesn't copy a run again by itself after you delete its copy here, so **Copy to this computer** also brings one back.

A recording holds every attempt since the Wii was turned on, and [each has a row of its own](REPLAYS.md#what-counts-as-an-attempt).
**Watch** plays only that attempt, and **Export…** saves it as a replay of its own. **Watch the whole recording** under **…** plays
all of them.

Podrace plays each recording unseen to check that it matches and to find its minikits, True Jedi and Free Play. If it has several
attempts, that is the best one: a complete run before any other, and then the one with the most chapters.

## If something goes wrong

- **Setup fails before the game starts:** turn the Wii off and try another SD card. Some space may stay reserved on the first one.
- **The bar turns red:** the card was too slow or refused a write. Try another card or adapter.
- **It doesn't match when it plays:** keep the file on the SD card, and attach it to an
  [issue](https://github.com/ellierocks/podrace/issues). It has your LEGO Star Wars saves in it, but nothing else from your memory card.

## Good to know

- **It never writes to your memory card.** Only the game does.
- **It reads the controllers more often,** 19 times a field, so a frame starts from a newer press. The game's speed and how often it
  reads them stay the same.
- **The title screen's idle movie doesn't play**, as in Podrace.

How it works and how it's tested is in [its own README](../Tools/podrace/dol/README.md).
