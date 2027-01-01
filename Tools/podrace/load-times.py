#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Compare LSW1's level loads in Podrace with videos of runs on a real Wii (LSW1.md, "Loads against a
real Wii").

A load is timed from the first frame of a level's opening crawl to the first frame Start can skip it,
which is the frame "Please press START to begin" appears.

  load-times.py podrace DISC -o podrace.json      play the record route headless, Fast loads off
  load-times.py console RUN -o wii.json          time a podrace.dol recording
  load-times.py footage VIDEO -o wii1.json        find and time the crawls in a 60 fps video
  load-times.py table podrace.json wii1.json ...  every load, with ranges and verdicts
                                                  (--player coolestto for the ones to match)
  load-times.py frames DISC VIDEO wii1.json -o DIR
                                                  side by side images of both ends of every load
  load-times.py verify RUN...                     recordings made another way, against the runs kept here
  load-times.py fit TEST...                       load tests by Podrace for Wii: what each setting does to
                                                  every load, and the best settings
  load-times.py compare --reference wii1.json wii2.json wii3.json --candidate new1.json
                                                  another way of running the disc against Wii runs that
                                                  are already timed (LSW1.md)

Needs numpy, plus ffmpeg for videos and OpenCV for `frames`. Pass --jobs to use fewer cores.
Podrace's numbers are emulated frames, so a busy machine slows a run down but doesn't change them.

With the game's own Music option on, a level also reads its crawl's music from the disc, which takes
a Wii about 35 frames a load. The filmed runs have it off, so `podrace` does too: pass --music for a
video in which the fanfare plays.
"""
import argparse
import concurrent.futures
import json
import os
import pathlib
import re
import statistics
import subprocess
import tempfile

import numpy as np

ROOT = pathlib.Path(__file__).resolve().parents[2]
# Timed runs from real Wiis, to compare another way of running the disc with.
WII_LOADS = ROOT / "Tools/podrace/wii-loads"

# (name, level, areas to pass through, status screen, continued from the last status screen),
# in the world record's order. Each part starts from boot and the Diner.
PARTS = [
    [("Negotiations", 0, [2, 4], 6, False), ("Invasion of Naboo", 7, [8, 11], 13, True)],
    [("Battle over Coruscant", 86, [], 87, False), ("Chancellor in Peril", 88, [89, 94], 97, True),
     ("General Grievous", 98, [], 99, True), ("Defense of Kashyyyk", 100, [101, 103], 104, True),
     ("Ruin of the Jedi", 105, [107, 109], 110, True), ("Darth Vader", 111, [112, 114], 115, True)],
    [("Discovery on Kamino", 52, [54, 58], 61, False), ("Droid Factory", 62, [65, 70], 71, True),
     ("Jedi Battle", 72, [73], 75, True), ("Gunship Cavalry", 76, [77], 78, True),
     ("Count Dooku", 79, [80, 81], 83, True)],
    [("Escape from Naboo", 14, [17, 20], 22, False), ("Mos Espa Pod Race", 23, [27, 29], 32, True),
     ("Retake Theed Palace", 33, [36, 41], 43, True), ("Darth Maul", 44, [45, 49], 50, True)],
]
LEVELS = {level: name for part in PARTS for name, level, *_ in part}
ROUTE = list(LEVELS.values())
# Some runners play Invasion of Naboo after Count Dooku. That and Escape from Naboo then load from
# somewhere else than in the record route, so their times don't compare.
LATE_NABOO = [n for n in ROUTE if n != "Invasion of Naboo"]
LATE_NABOO.insert(LATE_NABOO.index("Count Dooku") + 1, "Invasion of Naboo")
NOT_COMPARABLE = {"Invasion of Naboo", "Escape from Naboo"}

# A video shows either end of a load to the frame, but its frames are not the console's.
FOOTAGE_ERROR = 1

# The game's own words: current level, level to load next, "continue the story", and 0 while a
# level loads.
LEVEL, NEXT_LEVEL, CONTINUE, LOADED = "804093AC", "804093B0", "804093FC", "804093E4"
# The options' music volume (10), music switch and two zeros, a byte each.
MUSIC, MUSIC_OFF = "803E02A0", "0x0A000000"


def input_script(part, offset, music):
    lines = [] if music else [f"poke 1500 0x{MUSIC} {MUSIC_OFF}"]
    lines += ["500 540 1 DOWN", "560 563 1 A", "mash 700 920 1 60 START", "mash 730 920 1 60 A"]
    frame = 2000 + offset  # The Diner's intro ignores a level change before this.
    for _, level, areas, status, continued in PARTS[part]:
        if continued:
            lines.append(f"poke {frame} 0x{CONTINUE} 1")
        lines.append(f"poke {frame} 0x{NEXT_LEVEL} {level}")
        lines.append(f"{frame + 330} {frame + 331} 1 START")
        frame += 1000
        for area in areas:
            lines.append(f"poke {frame} 0x{NEXT_LEVEL} {area}")
            frame += 600
        lines.append(f"poke {frame} 0x{NEXT_LEVEL} {status}")
        frame += 500
    return "\n".join(lines) + "\n", frame


def run_podrace(args, directory, part, offset, last=None, dump=None):
    """Plays a part. Returns [(level name, first crawl frame, frames until Start works)]."""
    directory = pathlib.Path(directory)
    directory.mkdir(parents=True, exist_ok=True)
    script, end = input_script(part, offset, args.music)
    (directory / "input.txt").write_text(script)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("YG_", "PODRACE_"))}
    env |= {"ORCA_SESSION": "1", "ORCA_MUSIC": "off", "YG_INPUT": str(directory / "input.txt"),
            "YG_EXIT_AFTER": str(last or end), "YG_LOADTIME": "1", "YG_WATCH": f"{LOADED},{LEVEL}"}
    command = [args.emulator, "-p", "headless", "-u", directory, "-v", "Vulkan" if dump else "Null",
               "-C", "Dolphin.DSP.Backend=No Audio Output", "-C", "Logger.Logs.ROLLBACK=True",
               "-C", "Logger.Options.Verbosity=4", "-C", "Logger.Options.WriteToConsole=True",
               "-e", args.disc]
    if dump:
        env |= {"YG_DUMP_FRAMES_FROM": str(dump[0]), "YG_DUMP_FRAMES_TO": str(dump[1])}
        command += ["-C", "Graphics.Settings.DumpFramesAsImages=True"]
    log = subprocess.run(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                         timeout=900, check=False).stdout.decode(errors="replace")
    (directory / "log.txt").write_text(log)
    level = start = None
    loads = []
    for match in re.finditer(r"Watch frame (\d+) .*: (\w+) = (\w+)", log):
        frame, address, value = int(match[1]), match[2].upper(), int(match[3], 16)
        if address == LEVEL:
            level = value
        elif address == LOADED and frame > 1900:
            if value == 0:
                start = frame
            elif start is not None:
                if level in LEVELS:
                    loads.append((LEVELS[level], start, frame + 1 - start))
                start = None
    return loads


def podrace(args):
    result = {name: [] for name in ROUTE}
    with tempfile.TemporaryDirectory(prefix="load-times-") as temp, \
            concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        runs = [pool.submit(run_podrace, args, f"{temp}/{offset}-{part}", part, offset)
                for offset in args.offsets for part in range(len(PARTS))]
        for run in runs:
            for name, _, frames in run.result():
                result[name].append(frames)
    missing = [name for name in ROUTE if len(result[name]) != len(args.offsets)]
    if missing:
        raise SystemExit(f"these levels did not load in every run: {', '.join(missing)}")
    save(args.output, {"podrace": True, "music": args.music, "loads": result})


WIDTH, HEIGHT = 480, 360


def measure_piece(video, crop, start, seconds):
    """Per frame: brightness, change from the last frame, and bright pixels where the crawl starts,
    above it, and where the prompt is."""
    x0, x1, y0, y1 = crop
    size = WIDTH * HEIGHT
    process = subprocess.Popen(
        ["ffmpeg", "-v", "error", "-threads", "2", "-ss", str(start), "-i", video, "-t", str(seconds),
         "-vf", f"crop={(x1 - x0) // 2 * 2}:{(y1 - y0) // 2 * 2}:{x0}:{y0},"
                f"scale={WIDTH}:{HEIGHT}:flags=bilinear,format=gray",
         "-fps_mode", "passthrough", "-f", "rawvideo", "-"], stdout=subprocess.PIPE)
    rows, last = [], None
    while len(data := process.stdout.read(size)) == size:
        image = np.frombuffer(data, np.uint8).reshape(HEIGHT, WIDTH).astype(np.int16)
        change = 99.0 if last is None else np.abs(image - last).mean()
        last = image
        rows.append((image.mean(), change, (image[285:, 62:422] > 140).sum(),
                     (image[:270] > 140).sum(), (image[33:58, 112:362] > 170).sum()))
    if process.wait() != 0:
        raise SystemExit(f"ffmpeg could not read {video} at {start} s")
    return np.array(rows, np.float32).reshape(-1, 5)


def find_crawls(rows):
    """[(first crawl frame, frames until Start works, whether the prompt was seen)]"""
    mean, change, low, high, prompt = rows.T
    starts = np.flatnonzero((low[1:] > 500) & (low[:-1] < 300) & (change[1:] > .6) &
                            (high[1:] < 150) & (mean[1:] < 45) & (mean[:-1] < 40)) + 1
    crawls = []
    for start in starts:
        # A crawl's text keeps moving slowly.
        if (low[start:start + 40] <= 500).any() or np.median(change[start + 1:start + 40]) >= 1:
            continue
        window = slice(start, start + 420)
        gone = np.flatnonzero(low[window] + high[window] <= 300)
        shown = np.flatnonzero(prompt[window] > 300)
        if not len(gone):
            continue
        if len(shown) and shown[0] < gone[0]:
            crawls.append((int(start), int(shown[0]), True))
        else:
            # Start was held or pressed on the first frame it worked, so the prompt never showed.
            # The text is gone 21 frames after that (18 to 22 where both can be seen).
            crawls.append((int(start), int(gone[0]) - 21, False))
    return crawls


def footage(args):
    probe = json.loads(subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v", "-show_entries",
         "stream=width,height,avg_frame_rate:format=duration", "-of", "json", args.video],
        stdout=subprocess.PIPE, check=True).stdout)
    stream, duration = probe["streams"][0], float(probe["format"]["duration"])
    numerator, denominator = map(int, stream["avg_frame_rate"].split("/"))
    rate = numerator / denominator
    if abs(rate - 60) > .1:
        raise SystemExit(f"{args.video} is {rate:.2f} fps; a load can only be timed at 60")
    width, height = stream["width"], stream["height"]
    crop = args.crop or (width // 4, width, 0, height)
    piece = 300
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        rows = np.concatenate(list(pool.map(
            lambda start: measure_piece(args.video, crop, start, piece),
            range(0, int(np.ceil(duration)), piece))))
    crawls = find_crawls(rows)
    for start, frames, seen in crawls:
        print(f"{int(start / rate) // 60}:{start / rate % 60:05.2f}  {frames}{'' if seen else ' ~'}")
    if args.loads:
        if len(crawls) != len(args.loads):
            raise SystemExit(f"found {len(crawls)} crawls, not {len(args.loads)}: check --crop")
        loads = {}
        for name, crawl in zip(args.loads, crawls):
            loads.setdefault(name, []).append(crawl[1])
        save(args.output, {"podrace": False, "player": args.player or pathlib.Path(args.video).stem,
                           "music": args.music, "crop": crop, "rate": rate, "loads": loads})
        return
    if len(crawls) > len(ROUTE):
        print(f"{len(crawls)} crawls: taking the last {len(ROUTE)}, as after a restarted run")
        crawls = crawls[-len(ROUTE):]
    if len(crawls) < len(ROUTE):
        raise SystemExit(f"found {len(crawls)} crawls, not {len(ROUTE)}: check --crop")
    # Coruscant's load is far shorter than Naboo's, which tells the two routes apart.
    order = LATE_NABOO if crawls[1][1] < 100 else ROUTE
    timed = {n: c for n, c in zip(order, crawls) if order is ROUTE or n not in NOT_COMPARABLE}
    save(args.output, {"podrace": False, "player": args.player or pathlib.Path(args.video).stem,
                       "music": args.music, "crop": crop, "rate": rate, "loads": {n: [c[1]] for n, c in timed.items()},
                       "starts": {n: c[0] for n, c in timed.items()}})


def time_recording(path, partial, music, player=None, show=print):
    import console_loads

    try:
        with open(path, "rb") as file:
            header = file.read(512)
            file.seek(0)
            rows = console_loads.measure(console_loads.samples(file, partial=partial), LEVELS)
            file.seek(0)
            codes = console_loads.codes(file)
            file.seek(0)
            header = console_loads.journal(file).read(512)
    except ValueError as error:
        raise SystemExit(str(error)) from error
    loads = {}
    for row in rows:
        target = "-" if row["target"] == 255 else row["target"]
        steps = row["end"] - row["start"]
        if row["kind"] == "opening" and row["music"] == music:
            # Match run_podrace's inclusive count. Keep elapsed times in the trace.
            loads.setdefault(row["status"], []).append(round(row["frames"] + 1, 3))
        show(f'{row["start"]:6} {row["kind"]:7} {row["level"]} -> {target} '
             f'{steps} steps, {row["frames"]:.1f} frames, {row["status"]}'
             + (f', {row["reads"]} DVD reads, {row["requested_bytes"]} bytes'
                if "reads" in row else "")
             + (" (queue busy at request)" if row["kind"] == "request" and row["busy"] else ""))
    show(f'{sum(map(len, loads.values()))} openings with music {"on" if music else "off"}')
    return {"podrace": False, "player": player or pathlib.Path(path).stem,
            "drive": header[52:56].hex() if any(header[52:56]) else None,
            "ticks_60_fields": int.from_bytes(header[56:60], "big") or None,
            # Bit 3 of the header's card_flags: the game ran in Wii mode, from Podrace for Wii. The recorder is
            # then that app's version.
            "wii_mode": bool(header[51] & 8), "recorder": int.from_bytes(header[60:64], "big"),
            # Bit 4: its disc reads went through Nintendont's read thread. And the Gecko codes that were on.
            # Bit 5: the game showed each frame as soon as it was drawn, as Podrace's V-sync move has it.
            "slow_reads": bool(header[51] & 16), "codes": codes,
            # Bit 6: nobody played, the recorder did, with these settings for each pass.
            "load_test": console_loads.load_test(header),
            "music": music, "loads": loads, "transitions": rows}


def console(args):
    save(args.output, time_recording(args.recording, args.partial, args.music, args.player))


def verify(args):
    """Recordings made another way, against the runs kept in wii-loads (LSW1.md, "Another way of running
    the disc")."""
    import compare_loads

    runs = []
    for path in args.recordings:
        run = time_recording(path, True, args.music, show=lambda line: None)
        runs.append(run)
        if args.output:
            pathlib.Path(args.output).mkdir(parents=True, exist_ok=True)
            save(pathlib.Path(args.output) / f"{pathlib.Path(path).stem}.json", run)
        starts = len({row["boot"] for row in run["transitions"]})
        # Versions 1 to 5 all said 1.
        app = f'Podrace for Wii {run["recorder"] if run["recorder"] > 1 else "1 to 5"}'
        print(f'{pathlib.Path(path).name}: {app if run["wii_mode"] else "GameCube mode"}, '
              f'{starts} starts of the game, {sum(map(len, run["loads"].values()))} level loads with music '
              f'{"on" if args.music else "off"}.'
              + (" It is a load test." if run["load_test"] else "")
              + (" Disc reads through Nintendont." if run["slow_reads"] else ""))
        if run["codes"]:
            print(f'  Codes were on: {", ".join(run["codes"])}. They change what the game does, so its loads '
                  "may not be the ones in the runs it is compared with.")
    print()
    verdicts = []
    for title, paths, name in (("The same Wii", args.same_wii, "Swiss"),
                               ("The Disc Channel", args.disc_channel, "Disc Channel")):
        print(f"## {title}\n")
        try:
            result = compare_loads.compare([json.loads(pathlib.Path(p).read_text()) for p in paths], runs,
                                           ROUTE, FOOTAGE_ERROR)
        except ValueError as error:
            print(f"{error}\n")
            verdicts.append(compare_loads.UNKNOWN)
            continue
        print(compare_loads.render(result, name, "new"))
        verdicts.append(result["verdict"])
    # Faster than either is what Podrace may not be. Slower, or not the same, is for a person to read.
    raise SystemExit(int(compare_loads.FASTER in verdicts or compare_loads.DIFFERENT in verdicts))


def fit(args):
    import fit_loads

    tests = []
    for path in args.recordings:
        run = time_recording(path, True, False, show=lambda line: None)
        if not run["load_test"] or not run["wii_mode"]:
            raise SystemExit(f"{path} is not a load test by Podrace for Wii")
        tests.append(run)
        if args.output:
            pathlib.Path(args.output).mkdir(parents=True, exist_ok=True)
            save(pathlib.Path(args.output) / f"{pathlib.Path(path).stem}.json", run)
        done = len({row["boot"] for row in run["transitions"]})
        print(f'{pathlib.Path(path).name}: {done} of {run["load_test"]["starts"]} starts of the game, '
              f'{sum(map(len, run["loads"].values()))} of {run["load_test"]["starts"] * len(ROUTE) // len(PARTS)} level loads.')
    print()

    def read(paths):
        return [json.loads(pathlib.Path(p).read_text()) for p in paths]

    print(fit_loads.render(fit_loads.fit(tests, read(args.disc_channel), read(args.same_wii), ROUTE)), end="")


def table(args):
    data = [json.loads(pathlib.Path(p).read_text()) for p in args.results]
    ours = [d["loads"] for d in data if d["podrace"]]
    if len({d.get("music", False) for d in data}) > 1:
        raise SystemExit("some of these have the game's music on and some off; compare like with like")
    consoles = {}
    for d in data:
        if not d["podrace"] and args.player in (None, d["player"]):
            consoles.setdefault(d["player"], []).append(d["loads"])
    total = 0
    print("| Load | Wii | Wii typical | Podrace | Podrace typical | Difference | Verdict |")
    print("|---|---:|---:|---:|---:|---:|---|")
    for name in ROUTE:
        a = [n for loads in ours for n in loads[name]]
        # Consoles differ more than runs do, so each player's console counts once.
        b = [[n for loads in runs for n in loads.get(name, [])] for runs in consoles.values()]
        b = [runs for runs in b if runs]
        if not a or not b:
            print(f"| {name} | | | | | | can't tell |")
            continue
        typical = statistics.median(statistics.median(runs) for runs in b)
        low, high = min(map(min, b)), max(map(max, b))
        difference = statistics.median(a) - typical
        total += difference
        if min(a) < low:
            verdict = "fail"
        elif sum(map(len, b)) < 2 or 1 < abs(difference) <= 1 + FOOTAGE_ERROR:
            verdict = "can't tell"
        else:
            verdict = "pass" if abs(difference) <= 1 else "fail"
        print(f"| {name} | {low}-{high} | {typical:g} | {min(a)}-{max(a)} | "
              f"{statistics.median(a):g} | {difference:+g} | {verdict} |")
    print(f"\n{len(consoles)} Wii players. Total over the route: {total:+g} frames "
          f"({total / 59.94:+.1f} s)")


def compare(args):
    import compare_loads

    def read(paths):
        return [json.loads(pathlib.Path(p).read_text()) for p in paths]

    try:
        result = compare_loads.compare(read(args.reference), read(args.candidate), ROUTE, FOOTAGE_ERROR,
                                       args.paired)
    except ValueError as error:
        raise SystemExit(str(error)) from error
    print(compare_loads.render(result, *args.names), end="")


def frames(args):
    import cv2
    wii = json.loads(pathlib.Path(args.wii).read_text())
    out = pathlib.Path(args.output)
    out.mkdir(parents=True, exist_ok=True)

    def video_frames(first, count):
        x0, x1, y0, y1 = wii["crop"]
        data = subprocess.run(
            ["ffmpeg", "-v", "error", "-ss", f"{max(0, first / wii['rate'] - .004):.4f}", "-i",
             args.video, "-frames:v", str(count), "-vf",
             f"crop={(x1 - x0) // 2 * 2}:{(y1 - y0) // 2 * 2}:{x0}:{y0},scale={WIDTH}:{HEIGHT}",
             "-f", "rawvideo", "-pix_fmt", "bgr24", "-"], stdout=subprocess.PIPE, check=True).stdout
        return np.frombuffer(data, np.uint8).reshape(-1, HEIGHT, WIDTH, 3)

    def label(image, text):
        image = cv2.resize(image, (WIDTH, HEIGHT), interpolation=cv2.INTER_AREA)
        cv2.rectangle(image, (0, HEIGHT - 26), (WIDTH, HEIGHT), (40, 40, 40), -1)
        return cv2.putText(image, text, (8, HEIGHT - 8), 0, .55, (255, 255, 255), 1, cv2.LINE_AA)

    def one(index, name, part, temp):
        level_loads = run_podrace(args, f"{temp}/{index}-find", part, 0)
        start, count = next((s, n) for n_, s, n in level_loads if n_ == name)
        directory = pathlib.Path(f"{temp}/{index}")
        run_podrace(args, directory, part, 0, start + count + 6, (start - 3, start + count + 3))
        # The first image dumped is of the frame before the range.
        def ours(frame):
            path = directory / f"Dump/Frames/framedump_{start + frame - (start - 4)}.png"
            return cv2.imread(str(path))
        wii_start, wii_count = wii["starts"][name], wii["loads"][name][0]
        ends = [*video_frames(wii_start - 1, 2), *video_frames(wii_start + wii_count - 1, 2)]
        columns = []
        for image, w, p, what in zip(ends, (-1, 0, wii_count - 1, wii_count),
                                     (-1, 0, count - 1, count),
                                     ("before", "crawl appears", "before", "Start works")):
            columns.append(np.vstack([label(image, f"Wii  frame {w}  {what}"),
                                      label(ours(p), f"Podrace  frame {p}  {what}")]))
        path = out / f"{index + 1:02}-{name.lower().replace(' ', '-')}.png"
        cv2.imwrite(str(path), np.hstack(columns))
        return path

    with tempfile.TemporaryDirectory(prefix="load-times-") as temp, \
            concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        jobs = [pool.submit(one, ROUTE.index(load[0]), load[0], i, temp)
                for i, part in enumerate(PARTS) for load in part
                if load[0] in wii["starts"] and load[0] in (args.only or ROUTE)]
        for job in jobs:
            print(job.result())


def save(path, data):
    pathlib.Path(path).write_text(json.dumps(data, indent=1) + "\n")


def crop_argument(text):
    values = tuple(map(int, text.split(",")))
    if len(values) != 4:
        raise argparse.ArgumentTypeError("give left,right,top,bottom")
    return values


def references(p):
    p.add_argument("--same-wii", nargs="+", metavar="JSON", default=sorted(WII_LOADS.glob("ellie-swiss-*.json")),
                   help="recordings of the normal way on the Wii this one is from. Default: Ellie's, from Swiss")
    p.add_argument("--disc-channel", nargs="+", metavar="JSON", default=sorted(WII_LOADS.glob("coolestto-*.json")),
                   help="runs from the Disc Channel. Default: coolestto's eight, from video")


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--jobs", type=int, default=2, help="runs or video pieces at once")
    parser.add_argument("--emulator", default=str(ROOT / "build/Binaries/dolphin-emu-nogui"))
    commands = parser.add_subparsers(dest="command", required=True)
    p = commands.add_parser("podrace")
    p.add_argument("disc")
    p.add_argument("--offsets", type=int, nargs="+", default=[0, 5, 11],
                   help="frames to move each level change by, one run of the route each")
    p.add_argument("--music", action="store_true", help="leave the game's Music option on")
    p.add_argument("-o", "--output", required=True)
    p.set_defaults(run=podrace)
    p = commands.add_parser("console")
    p.add_argument("recording")
    p.add_argument("--partial", action="store_true",
                   help="allow unfinished runs up to the first unused sector")
    p.add_argument("--player")
    p.add_argument("--music", action="store_true", help="select music-on openings instead")
    p.add_argument("-o", "--output", required=True)
    p.set_defaults(run=console)
    p = commands.add_parser("footage")
    p.add_argument("video")
    p.add_argument("--crop", type=crop_argument,
                   help="the game's picture as left,right,top,bottom (default: the right 3/4)")
    p.add_argument("--loads", nargs="+", choices=ROUTE, metavar="LOAD",
                   help="the video has just these loads, by name in this order, not a full run")
    p.add_argument("--music", action="store_true", help="the fanfare plays over the crawls")
    p.add_argument("--player", help="whose console it is, the same name for each of their videos")
    p.add_argument("-o", "--output", required=True)
    p.set_defaults(run=footage)
    p = commands.add_parser("table")
    p.add_argument("results", nargs="+")
    p.add_argument("--player", help="compare with this player's videos only")
    p.set_defaults(run=table)
    p = commands.add_parser("verify")
    p.add_argument("recordings", nargs="+", metavar="RECORDING")
    p.add_argument("--music", action="store_true", help="time the openings that had the game's Music option on")
    references(p)
    p.add_argument("-o", "--output", metavar="DIRECTORY", help="keep each recording's times here")
    p.set_defaults(run=verify)
    p = commands.add_parser("fit")
    p.add_argument("recordings", nargs="+", metavar="RECORDING")
    references(p)
    p.add_argument("-o", "--output", metavar="DIRECTORY", help="keep each recording's times here")
    p.set_defaults(run=fit)
    p = commands.add_parser("compare")
    p.add_argument("--reference", nargs="+", required=True, metavar="JSON",
                   help="one console's runs the normal way, which are already timed")
    p.add_argument("--candidate", nargs="*", default=[], metavar="JSON",
                   help="runs the other way. Without any: what the reference runs vary by")
    p.add_argument("--paired", action="store_true",
                   help="the nth of each were made one after the other on one Wii, so compare them pair by pair")
    p.add_argument("--names", nargs=2, default=["reference", "candidate"], metavar="NAME",
                   help="what to call the two in the table")
    p.set_defaults(run=compare)
    p = commands.add_parser("frames")
    p.add_argument("disc")
    p.add_argument("video")
    p.add_argument("wii")
    p.add_argument("--only", nargs="+", metavar="LOAD", help="just these loads, by name")
    p.add_argument("--music", action="store_true", help="the video has the game's Music option on")
    p.add_argument("-o", "--output", required=True)
    p.set_defaults(run=frames)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
