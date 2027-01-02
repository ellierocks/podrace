#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Checks that Nocuts Noships leaves the status screens as they are in the stock game.

    PODRACE_PC_MOD_FOLDERS=pc/test-mods pc/build.sh OUT
    heavy python3 pc/status-test.py LegoStarwars.exe OUT

Each screen is opened twice from a new save, without the mod and with it, and every step of the two is compared: which
entry shows, how far it is, the studs, the save and the room that comes next. Once nobody presses anything, and once
Player 1 taps Jump. The first screen of a new game is the one exception, where the mod lets taps work without studs.
"""
import argparse
import concurrent.futures
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import pair
import pair_inputs

HERE = Path(__file__).resolve().parent
NEGOTIATIONS = 6
# Every chapter's but five. The mod completes the three vehicle chapters before theirs, and for 104 and 110 the stock
# game already has the next room loaded behind every one that they could be opened from, and shows that.
# The room it's reached from. An outro leads to its screen by itself, and other chapters' last rooms are left by a door.
# It has to be one of the chapter's, as the game counts that one as finished.
OUTROS = {6: 5, 13: 12, 22: 21, 43: 42, 61: 60, 75: 74, 83: 82, 97: 96}
SCREENS = OUTROS | {50: 49, 71: 70, 99: 98, 115: 114}
FIELDS = ("step", "room", "entry", "kind", "part", "time", "wait", "studs", "total", "target", "save")
# Another thread's line can end up in the middle of one, which is then left out.
LINE = re.compile(r"^0 Podrace PC: status: (\d+ \d+ \d+ \d+ -?\d+ \d+ [\da-f]{8} [\da-f]{8} -?\d+ -?\d+ -?\d+ [\da-f]{8} \d)$", re.M)
ROOM = re.compile(r"status log: room (\d+) at (\d+)")


def script(seat, _seed, _rooms, _frames):
    """Into the diner, then Player 1 taps from the step in STATUS_TAPS on."""
    yield from (at for at in pair_inputs.walk(seat) if at[0] < 1360)
    first = int(os.environ.get("STATUS_TAPS", "0"))
    if first and not seat:
        for frame in range(first, first + 1200, 45):
            yield frame, 16
            yield frame + 3, 0


def one(args, scratch, room, nocuts, studs, taps=0):
    """The steps of a room's status screen, and the rooms after it."""
    name = f"{room}-{'nocuts' if nocuts else 'stock'}-{studs}-{'taps' if taps else 'still'}"
    mods = "status-log" + (",nocuts-noships" if nocuts else "")
    folder = scratch / name
    folder.mkdir()
    slot = PREFIXES.pop()
    try:
        done = subprocess.run(
            [sys.executable, __file__, "--pair", args.exe, args.build, "--prefix", slot, "--rooms", str(OUTROS[room]) if room in OUTROS else f"{SCREENS[room]},{room}",
             "--room-frames", "4200" if room in OUTROS else "2700", "--fast", "--mods", mods, "--timeout", "100", "--mod-options",
             f"status-log={studs.to_bytes(4, 'little').hex()}"],
            capture_output=True, text=True, errors="replace", env=dict(os.environ, TMPDIR=str(folder), STATUS_TAPS=str(taps)))
    finally:
        PREFIXES.append(slot)
    (args.keep / f"{name}.log").write_text(done.stdout + done.stderr)
    # Without ships the mod goes on to the next status screen, which isn't the one to compare.
    steps = [step for step in (tuple(line.split()) for line in LINE.findall(done.stdout)) if step[2] == str(room)]
    if done.returncode or not steps:
        raise RuntimeError(f"{name}: {(done.stderr or done.stdout).strip().splitlines()[-1:]}")
    after = [int(to) for to, at in ROOM.findall(done.stdout) if int(at) > int(steps[-1][0])]
    return steps, after[:1]


PREFIXES = []


def entries(steps):
    """How many steps each entry of the screen took."""
    took = {}
    for step in steps:
        took[step[3], step[4]] = took.get((step[3], step[4]), 0) + 1
    return " ".join(f"{kind}:{count}" for (_, kind), count in took.items())


def check(args, scratch, room, studs):
    try:
        return compare(args, scratch, room, studs)
    except RuntimeError as error:
        print(f"FAILED {error}", flush=True)
        return False


def compare(args, scratch, room, studs):
    told, good = [], True
    runs = {}
    for tapped in (False, True):
        for nocuts in (False, True):
            first = int(runs[False, nocuts][0][0][0]) + 30 if tapped else 0
            runs[tapped, nocuts] = one(args, scratch, room, nocuts, studs, first)
        # The frame it began at isn't part of it, nor is the flag that the mod clears.
        stock, ours = ({step[1]: step[1:-1] for step in runs[tapped, nocuts][0]} for nocuts in (False, True))
        both = sorted(stock.keys() & ours.keys(), key=int)
        size = len(both)
        differs = next((i for i in both if stock[i] != ours[i]), None)
        allowed = room == NEGOTIATIONS and not studs and tapped
        good &= (differs is not None) == allowed
        if differs is not None:
            what = ", ".join(f"{field} {a} -> {b}" for field, a, b in zip(FIELDS, stock[differs], ours[differs]) if a != b)
        told.append(f"  {'taps ' if tapped else 'still'} {'the same for ' + str(size) + ' steps' if differs is None else f'different from step {differs}: {what}'}"
                    f"\n    stock  {entries(runs[tapped, False][0])} then {runs[tapped, False][1]}\n    nocuts {entries(runs[tapped, True][0])} then {runs[tapped, True][1]}")
    print(f"{'ok    ' if good else 'FAILED'} screen {room}, {studs} studs", *told, sep="\n", flush=True)
    return good


def main():
    if sys.argv[1:2] == ["--pair"]:
        pair.visit = script
        return pair.main(sys.argv[2:])
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("exe")
    parser.add_argument("build")
    parser.add_argument("--rooms", type=pair_inputs.room_list, default=SCREENS)
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--keep", type=Path, default=Path.home() / ".cache/podrace-checks/status")
    args = parser.parse_args()
    args.keep.mkdir(parents=True, exist_ok=True)
    PREFIXES.extend(str(args.keep / f"prefix{i}") for i in range(args.jobs))
    cases = [(room, studs) for room in args.rooms for studs in ((0, 1234) if room == NEGOTIATIONS else (1234,))]
    with tempfile.TemporaryDirectory(dir=args.keep) as scratch, concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        made = [Path(scratch) / f"{room}-{studs}" for room, studs in cases]
        for folder in made:
            folder.mkdir()
        good = list(pool.map(lambda case: check(args, case[0], *case[1]), zip(made, cases)))
    print(f"{sum(good)} of {len(good)} status screens are right")
    return not all(good)


if __name__ == "__main__":
    sys.exit(main())
