#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Read a results file from the disc timer (README.md).

  results.py LSW1T001.BIN                      the 17 loads and the drive tests
  results.py LSW1T001.BIN --video wii.json     also check the loads against video of the same Wii,
                                               timed with load-times.py footage --loads
  results.py LSW1T001.BIN --csv reads.csv      every read

A load's time here is that of its reads plus what Podrace spends outside them (about 2 frames).
"""
import argparse
import collections
import csv
import json
import pathlib
import statistics
import struct
import zlib

import table

FILE_HEADER = struct.Struct(">4sIIIIIII32s32s")
PASS_HEADER = struct.Struct(">4sIIIII")
ERROR_BIT = 0x80000000
# How far outside the tool's own range a video may be. A video is good to a frame at either end.
VIDEO_SLACK = 2


def read(path):
    """The header, and for each pass [(group, [(gap, took, failed)])]. Times are in table.CLOCK."""
    data = pathlib.Path(path).read_bytes()
    encoded = table.encode(variants := table.table())
    names = ("magic", "table", "frames_60", "console", "processor", "flipper", "streaming", "_",
             "drive", "disc")
    if len(data) < FILE_HEADER.size or data[:4] != b"LTR1":
        raise SystemExit(f"{path} is not a results file")
    header = dict(zip(names, FILE_HEADER.unpack_from(data)))
    if header["table"] != zlib.crc32(encoded):
        raise SystemExit("this file is from a build of the tool with other reads; use its table.py")
    passes = []
    at = FILE_HEADER.size
    while at < len(data):
        try:
            magic, _, variant, count, retries, error = PASS_HEADER.unpack_from(data, at)
            end = at + PASS_HEADER.size + count * 8
            crc, = struct.unpack_from(">I", data, end)
        except struct.error:
            magic = crc = None
        if magic != b"PASS" or crc != zlib.crc32(data[at:end]):
            print(f"Pass {len(passes) + 1} is damaged; using the passes before it.")
            break
        times = [(gap, took & ~ERROR_BIT, bool(took & ERROR_BIT)) for gap, took in
                 struct.iter_unpack(">II", data[at + PASS_HEADER.size:end])]
        if retries:
            print(f"Pass {len(passes) + 1}: {retries} parts tried again, last error {error:08x}")
        groups, first = [], 0
        for group in variants[variant]:
            groups.append((group, times[first:first + len(group.reads)]))
            first += len(group.reads)
        passes.append(groups)
        at = end + 4
    return header, passes


def load_frames(group, times):
    """From the start of the load's first read to the end of its last, in frames of the game."""
    inside = times[group.lead:]
    ticks = sum(gap + took for gap, took, _ in inside) - inside[0][0]
    return (ticks + group.rest) / table.FRAME


def loads(passes):
    result = {}
    for groups in passes:
        for group, times in groups:
            if group.podrace:
                result.setdefault(group.name, []).append(load_frames(group, times))
    return result


def show_loads(times, video):
    print("| Load | Wii tool, frames | Typical |" + (" Video | Agrees |" if video else ""))
    print("|---|---:|---:|" + ("---:|---|" if video else ""))
    bad = checked = 0
    for name, frames in times.items():
        row = f"| {name} | {min(frames):.1f}-{max(frames):.1f} | {statistics.median(frames):.1f} |"
        if video:
            seen = video.get(name)
            if seen:
                typical = statistics.median(seen)
                good = min(frames) - VIDEO_SLACK <= typical <= max(frames) + VIDEO_SLACK
                checked += 1
                bad += not good
                row += f" {min(seen)}-{max(seen)}, typical {typical:g} | {'yes' if good else 'NO'} |"
            else:
                row += " | |"
        print(row)
    if video:
        print(f"\n{checked - bad} of {checked} filmed loads agree." +
              (" Don't use this file: the tool changes the timing." if bad else ""))


def show_tests(passes):
    notes = collections.defaultdict(list)
    for groups in passes:
        for group, times in groups:
            for wanted, (_, took, failed) in zip(group.reads, times):
                if wanted.note and not failed:
                    notes[wanted.note].append(took * 1000 / table.CLOCK)

    def line(note):
        t = sorted(notes[note])
        return f"{t[0]:8.2f}{statistics.median(t):8.2f}{t[-1]:8.2f}"

    def pick(kind):
        return sorted(note for note in notes if note[0] == kind)

    head = "     min  median     max"
    print("\nTimes are in ms.\n\nReading the same place again (bytes)" + head)
    for note in pick("again"):
        print(f"{note[1]:36}{line(note)}")
    print("\n4 KB reads in a row (work between, KB into the 32 KB block)" + head)
    for note in pick("next"):
        print(f"{note[1]:52g}{note[2] * 4:7}{line(note)}")
    print("\nA read further on (wait before it, 32 KB blocks ahead)" + head)
    for note in pick("ahead"):
        print(f"{note[1]:48}{note[2]:6}{line(note)}")
    print("\nA read further back (32 KB blocks)" + head)
    for note in pick("back"):
        print(f"{note[1]:34}{line(note)}")
    print("\nSeeks, with the read after (32 KB blocks)" + head)
    for note in sorted(pick("seek"), key=lambda n: (abs(n[1]), n[1])):
        print(f"{note[1]:41}{line(note)}")
    print("\nReading 32 KB at a time (how far into the disc)   MB/s")
    for note in pick("speed"):
        speed = table.BLOCK / 1e3 / statistics.fmean(notes[note])
        print(f"{note[1]:47.0%}{speed:7.2f}")


def write_csv(path, passes):
    with open(path, "w", newline="") as f:
        out = csv.writer(f)
        out.writerow(["pass", "part", "read", "offset", "length", "wait_us", "took_us", "failed",
                      "note"])
        for number, groups in enumerate(passes, 1):
            for group, times in groups:
                for i, (wanted, (gap, took, failed)) in enumerate(zip(group.reads, times)):
                    note = " ".join(map(str, wanted.note or ["lead in"] * (i < group.lead)))
                    out.writerow([number, group.name, i, wanted.offset, wanted.length,
                                  round(gap * 1e6 / table.CLOCK, 1),
                                  round(took * 1e6 / table.CLOCK, 1), int(failed), note])


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("results")
    parser.add_argument("--video")
    parser.add_argument("--csv")
    args = parser.parse_args()
    header, passes = read(args.results)
    print(f"{len(passes)} passes. Disc {header['disc'][:6].decode(errors='replace')} revision "
          f"{header['disc'][7]}, drive {header['drive'][4:8].hex()}, 60 fields in "
          f"{header['frames_60'] / table.CLOCK:.4f} s.\n")
    if not passes:
        raise SystemExit("no complete pass in this file")
    video = json.loads(pathlib.Path(args.video).read_text())["loads"] if args.video else None
    show_loads(loads(passes), video)
    show_tests(passes)
    if args.csv:
        write_csv(args.csv, passes)


if __name__ == "__main__":
    main()
