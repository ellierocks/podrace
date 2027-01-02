#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Check that a jump in a GameCube replay shows what playing there shows (ORCA.md, "Replays").

  check-gc-seeking.py EMULATOR DISC            play, jump and compare
  check-gc-seeking.py EMULATOR DISC --record   make gc-seeking/rooms.podrace again, for when the emulator
                                               no longer plays the same inputs the same way

EMULATOR is a dolphin-emu-nogui with Data/Sys beside it, and DISC the American version of the game.

gc-seeking/rooms.podrace visits 16 rooms, pauses in 13 of them, and three times the game goes on to another
room by itself. It is played once from its start, and meanwhile prepared as the launcher does. Then new
viewings jump to these places, and each picture has to be the one that was played, to the bit:

  play   in the middle of a room
  exact  on a frame that has a stored state
  pause  just after a pause begins, and two seconds into it
  wipe   while one room wipes to the next, or to another place in the same one
  load   while the next room loads and the game draws nothing, coming from another room

All of that is done twice: with what was prepared, as in a viewing that has filled in, and with only the states
that the recording itself gets (RecordedStates.h), as in one that was just opened.

Then, out of sight, both recordings below are played from each of their stored states to the next one, and the
whole machine has to be the same there as when it was played from the start. States leave out some memory that
the game is done with (UnusedMemory.h). That is filled with garbage first, so this shows that nothing reads it.
That is done twice with different garbage, and each picture has to be the same both times. The recording's own
states are checked in the same way.

Nothing but the recordings may be left on the disk, and no file that has states may ever have been there.

gc-seeking/repaired.podrace is the guest's side of a co-op run with a desync that was put right, and has to
play to its end. rollback-benchmark.py --test-repair (LSW1.md) makes such a run: give its ORCA_LINK_RECORD a
name that ends in .podrace for a file this small.

Takes about two minutes and 700 MB in ~/.cache, without a window or sound. Needs numpy and Pillow.
"""
import argparse
import concurrent.futures
import os
import pathlib
import re
import shutil
import statistics
import struct
import subprocess
import tempfile

import numpy as np
from PIL import Image

HERE = pathlib.Path(__file__).resolve().parent / "gc-seeking"
ROOMS, REPAIRED = HERE / "rooms.podrace", HERE / "repaired.podrace"
# Too much for a /tmp that is in memory.
CACHE = pathlib.Path.home() / ".cache/podrace"

# Levels from the game's table. The test hook sends the players to the next one every 13 seconds.
LEVELS = [2, 3, 4, 10, 18, 24, 38, 46, 54, 65, 77, 90, 102, 108, 112, 120]
FIRST, EVERY = 2100, 780
STARTS = [FIRST + EVERY * n for n in range(len(LEVELS))]
END = FIRST + EVERY * len(LEVELS)
# Wipes within a level. The recording has no marker for those.
WIPES_WITHIN = [10235, 13720]
# The game's own words: the level to load next, and how far a wipe has come.
NEXT_LEVEL, WIPE = "804093B0", "80408F00"
# A stored state every this many frames (MIN_STATE_GAP in LinkReplay.cpp).
STATE_EVERY = 60
DUMP = ["-C", "Dolphin.Movie.DumpFrames=True", "-C", "Dolphin.Movie.DumpFramesSilent=True",
        "-C", "Graphics.Settings.DumpFormat=framemd5", "-C", "Graphics.Settings.DumpPixelFormat=rgb24"]
# PodraceReplay.h
MARKERS, STATES, LEVEL, LOAD, PAUSE = 8, 10, 1, 2, 3


def level_changes():
    """The recording doesn't have them, as they aren't inputs."""
    return [line for start, level in zip(STARTS, LEVELS)
            for line in (f"poke {start} 0x{NEXT_LEVEL} {level}", f"poke {start} 0x{WIPE} 0x3F800000")]


class States:
    """Where the processes of one viewing share its states, in memory, as the launcher makes it (ReplayCache.h)."""

    def __init__(self):
        self.files = [os.memfd_create("podrace") for _ in range(6)]
        self.env = {"ORCA_LINK_REPLAY_STATES": "|".join(map(place, self.files))}

    def __del__(self):
        for file in self.files:
            os.close(file)


def place(file):
    return f"/proc/{os.getpid()}/fd/{file}"


def inputs():
    """Through the menus to the Diner, where player 2 joins. Then both run about in every room, and player 1
    pauses."""
    lines = ["500 540 1 DOWN", "560 563 1 A", "mash 700 1500 1 60 START", "mash 730 1500 1 60 A",
             "1900 1903 2 START", "fuzz 1950 2090 1 11", "fuzz 1950 2090 2 22"]
    for n, start in enumerate(STARTS, 1):
        for player in (1, 2):
            lines += [f"fuzz {start + 20} {start + 460} {player} {100 * player + n}",
                      f"fuzz {start + 670} {start + 779} {player} {100 * player + 200 + n}"]
        lines += [f"{start + 480} {start + 483} 1 START", f"{start + 640} {start + 643} 1 START"]
    return lines


def markers(recording):
    """[(frame, kind, flags)] of what happened in a recording."""
    data, at, found = recording.read_bytes(), 8, []
    while at + 5 <= len(data):
        tag, length = struct.unpack_from("<BI", data, at)
        if tag == MARKERS:
            found += [m[:3] for m in struct.iter_unpack("<IBBHi", data[at + 5:at + 5 + length])]
        at += 5 + length
    return sorted(found)


def places():
    """{frame: what it is there}."""
    found = {start + 400: "play" for start in STARTS[::2]}
    found |= {start + 7 * STATE_EVERY: "exact" for start in STARTS[1::3]}
    seen = markers(ROOMS)
    for frame in [frame for frame, kind, _ in seen if kind == PAUSE][::3]:
        found |= {frame + 2: "pause", frame + 122: "pause"}
    wipes = [frame for frame, kind, begins in seen if kind == LOAD and begins and frame > FIRST]
    for frame in [frame for frame in wipes if frame not in STARTS] + WIPES_WITHIN:
        found |= {frame + after: "wipe" for after in (3, 18, 33)}
    # Nothing is drawn from when a level starts until it's ready, so what came before stays on screen.
    for start in [frame for frame, kind, _ in seen if kind == LEVEL and frame > FIRST]:
        ready = next((frame for frame, kind, begins in seen if kind == LOAD and not begins and frame >= start), 0)
        # A quick load has none.
        if ready - start > 250:
            found |= {start + 1: "load", (start + ready) // 2: "load", ready - 2: "load"}
    return dict(sorted(found.items()))


def run(args, name, script=(), video="Null", options=(), **settings):
    """Runs the emulator in a directory of its own. Returns its log."""
    directory = args.output / name
    directory.mkdir(parents=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ORCA_", "YG_", "PODRACE_"))}
    env |= {"ORCA_SESSION": "1", "ORCA_NO_LOCAL_INPUT": "1", "TMPDIR": str(directory)}
    env |= {key: str(value) for key, value in settings.items()}
    if script:
        (directory / "script.txt").write_text("\n".join(script) + "\n")
        env["YG_INPUT"] = str(directory / "script.txt")
    command = [args.emulator, "-p", "headless", "-u", directory, "-v", video,
               "-C", "Dolphin.DSP.Backend=No Audio Output", "-C", "Logger.Logs.ROLLBACK=True",
               "-C", "Logger.Options.Verbosity=4", "-C", "Logger.Options.WriteToConsole=True",
               *options, "-e", args.disc]
    # Preparing stops when its stdin closes.
    with (directory / "log.txt").open("wb") as log, \
            subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=log, stderr=log) as child:
        try:
            child.wait(timeout=300)
        except subprocess.TimeoutExpired:
            child.kill()
            raise SystemExit(f"{name}: the emulator didn't stop") from None
    return (directory / "log.txt").read_text(errors="replace")


def with_own_states(args, recording, script, states):
    """Prepares a recording, and makes one that has the states for it in itself. Returns that, and how it ended."""
    made = os.memfd_create("podrace")
    log = run(args, f"{recording.stem}-prepared", script, ORCA_LINK_REPLAY=recording, ORCA_LINK_REPLAY_PREPARE=1,
              ORCA_LINK_REPLAY_STATES_OUT=place(made), **states.env)
    chunk = os.pread(made, os.fstat(made).st_size, 0)
    os.close(made)
    own = args.output / f"{recording.stem}-own.podrace"
    # The launcher puts a signature and a frame before them (kept.rs).
    chunk = bytes(36) + chunk
    own.write_bytes(recording.read_bytes() + struct.pack("<BI", STATES, len(chunk)) + chunk)
    return own, how_it_ended(log)


def record(args):
    run(args, "recorded", inputs() + level_changes(), ORCA_SOLO=1, ORCA_LINK_RECORD=args.output / "rooms.podrace",
        YG_EXIT_AFTER=END + 20)
    shutil.copy(args.output / "rooms.podrace", ROOMS)
    print(f"{ROOMS}: {ROOMS.stat().st_size} bytes, places {places()}")


def watch(args, name, recording, shots, **settings):
    """Watches the rooms. Returns the log and {frame: picture}."""
    log = run(args, name, level_changes(), "Vulkan", ORCA_LINK_REPLAY=recording, ORCA_LINK_REPLAY_VIEW="close",
              ORCA_LINK_REPLAY_FOLLOW=1, YG_SHOT_AT=",".join(map(str, shots)), **settings)
    return log, {int(path.stem[1:]): path for path in (args.output / name).glob("ScreenShots/*/f*.png")}


def jump(args, recording, frame, kind, states=None):
    """Jumps to a frame, first to another room for a load, so that the picture there is another one, without `states` from the recording's own. Returns its picture, the milliseconds that took and how many frames were replayed."""
    # The test hook calls the first frame that a viewing lands on 0.
    settings = states.env if states else {"ORCA_LINK_REPLAY_USE_RECORDED": 1}
    for name, shot in ((f"{recording.stem}-{frame}", frame), (f"{recording.stem}-{frame}-first", 0)):
        here = states or States()
        log, pictures = watch(args, name, recording, [shot], YG_EXIT_AFTER=frame + 6, **here.env | settings |
                              ({"ORCA_LINK_REPLAY_FROM": frame - 1500, "YG_REPLAY_THEN": frame} if kind == "load" else
                               {"ORCA_LINK_REPLAY_FROM": frame}))
        if not states and "states from the recording" not in log:
            raise SystemExit(f"{recording.name}: its own states weren't used")
        if shot in pictures:
            landed = re.search(rf"Replay: at frame {frame} in (\d+) ms, (\d+) of them replayed", log)
            return pictures[shot], int(landed[1]), int(landed[2])
    raise SystemExit(f"a jump to frame {frame} made no picture")


def how_it_ended(log):
    match = re.search(r"Replay: ended at frame (\d+) \((.*)\): \d+ checksums matched", log)
    return match[2] if match else "the emulator stopped"


def same_pictures(ones, others):
    """Compares the pictures from each stored state on. Returns how many, and where they differ."""
    def same(a, b):
        # The last ones before the next state may not have been drawn yet.
        return all(x[1] == y[1] for x, y in zip(a, b))
    ones, others = list(ones), list(others)
    compared, wrong = 0, []
    while ones and others:
        a, b = ones[0], others[0]
        if not same(a, b):
            # Nor the only one or two, as where a level loads.
            if len(a) < 3 and len(ones) > 1 and same(ones[1], b):
                ones.pop(0)
                continue
            if len(b) < 3 and len(others) > 1 and same(a, others[1]):
                others.pop(0)
                continue
            wrong.append(f"pictures after {compared} that are the same have garbage in them")
        compared += min(len(a), len(b))
        ones.pop(0)
        others.pop(0)
    if sum(map(len, ones + others)) > 2:
        wrong.append("one run has more pictures")
    return compared, wrong


def compare_states(args, recording, script=(), states=None):
    """Plays a prepared recording from each stored state to the next, with two kinds of garbage. Returns how that
    ended, what differs, and how many pictures there were."""
    def once(garbage):
        name = f"{recording.stem}-states-{garbage}"
        # A line with a hash for each picture.
        here = states or States()
        settings = here.env | ({} if states else {"ORCA_LINK_REPLAY_USE_RECORDED": 1})
        log = run(args, name, script, "Vulkan", DUMP, ORCA_LINK_REPLAY=recording, ORCA_LINK_REPLAY_PREPARE=1,
                  ORCA_LINK_REPLAY_CHECK=garbage, **settings)
        # A new list begins wherever it went to a state, as time goes back there.
        pictures = []
        for path in sorted((args.output / name).rglob("*.framemd5")):
            for line in path.read_text().splitlines():
                if not line.startswith("#"):
                    at, picture = int(line.split(",")[1]), line.split(",")[-1].strip()
                    if not pictures or at <= pictures[-1][-1][0]:
                        pictures.append([])
                    pictures[-1].append((at, picture))
        return how_it_ended(log), re.findall(r"Check: (?:different|couldn't).*", log), pictures
    (ended, different, pictures), (_, different_too, others) = once(1), once(2)
    different += different_too
    pairs, wrong = same_pictures(pictures, others)
    if not pairs:
        different.append("no pictures")
    return ended, different + wrong, pairs


def check(args):
    spots = places()
    faults = []
    # Two more than the jumps, for the run that is played meanwhile and the states.
    with concurrent.futures.ThreadPoolExecutor(args.jobs + 2) as pool:
        played = pool.submit(watch, args, "played", ROOMS, spots, YG_EXIT_AFTER=END)
        scripts = {ROOMS: level_changes(), REPAIRED: ()}
        filled = {recording: States() for recording in scripts}
        made = {recording: pool.submit(with_own_states, args, recording, script, filled[recording])
                for recording, script in scripts.items()}
        for recording, result in made.items():
            end = result.result()[1]
            if not end.startswith("end of the replay"):
                raise SystemExit(f"{recording.name} doesn't play to its end: {end}. If the emulator was changed to play "
                                 "the same inputs another way, make it again with --record.")
            print(f"{recording.name} plays to its end")
        states = []
        for recording, script in scripts.items():
            states += [(recording, pool.submit(compare_states, args, recording, script, filled[recording])),
                       (made[recording].result()[0], pool.submit(compare_states, args, made[recording].result()[0], script))]
        own = made[ROOMS].result()[0]
        jumps = {"filled in": dict(zip(spots, pool.map(lambda frame: jump(args, ROOMS, frame, spots[frame], filled[ROOMS]), spots))),
                 "just opened": dict(zip(spots, pool.map(lambda frame: jump(args, own, frame, spots[frame]), spots)))}
        _, right = played.result()
    for when, landed in jumps.items():
        print(f"{when}:")
        for kind in ("play", "exact", "pause", "wipe", "load"):
            frames = [frame for frame, what in spots.items() if what == kind]
            wrong = []
            for frame in frames:
                picture, _, replayed = landed[frame]
                a, b = (np.asarray(Image.open(path).convert("RGB")) for path in (right[frame], picture))
                share = (a != b).any(axis=2).mean()
                if share:
                    wrong.append(f"  {frame}: {share:.1%} of the picture differs")
                    Image.fromarray(np.hstack((a, b))).save(args.output / f"{kind}-{frame}-{when[:4]}.png")
                if when == "filled in" and kind == "exact" and replayed % STATE_EVERY:
                    wrong.append(f"  {frame}: no state is stored there any more, so this checks nothing")
            print(f"  {kind:5} {len(frames) - len(wrong)} of {len(frames)} the same", *wrong, sep="\n")
            faults += wrong
        times = [ms for _, ms, _ in landed.values()]
        print(f"  a jump took {statistics.median(times):.0f} ms, at most {max(times)}")
    for recording, result in states:
        ended, different, pictures = result.result()
        print(f"{recording.name}: {ended}, {pictures} pictures")
        if different or not re.match(r"compared [1-9]\d* stored states, 0 differ", ended):
            faults += different or [recording.name]
            print(*different[:10], sep="\n")
    left = [path for path in args.output.rglob("*") if path.is_file() and path.read_bytes()[:4] == b"PRSC"
            or "seekcache" in path.name.lower() or "replayseek" in path.name.lower()]
    print("no states on the disk" if not left else f"on the disk: {left}")
    faults += left
    if faults:
        raise SystemExit(f"{len(faults)} faults" + (f", with pictures in {args.output}" if args.kept else ""))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("emulator", type=pathlib.Path)
    parser.add_argument("disc", type=pathlib.Path)
    parser.add_argument("-o", "--output", type=pathlib.Path, metavar="DIR",
                        help="a new directory to keep the logs and pictures in, with those that differ side by side")
    parser.add_argument("--jobs", type=int, default=4, help="jumps at once")
    parser.add_argument("--record", action="store_true", help="make rooms.podrace again")
    args = parser.parse_args()
    args.emulator, args.kept = args.emulator.resolve(), args.output is not None
    CACHE.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="gc-seeking-", dir=CACHE) as temp:
        args.output = (args.output or pathlib.Path(temp)).resolve()
        (record if args.record else check)(args)


if __name__ == "__main__":
    main()
