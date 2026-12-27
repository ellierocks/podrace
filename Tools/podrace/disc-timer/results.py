#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Read a results file from the disc timer (README.md).

  results.py LSW1T001.BIN                      the 17 loads and the drive tests
  results.py LSW1T001.BIN --video wii.json     also check the loads against video of the same Wii,
                                               timed with load-times.py footage --loads
  results.py LSW1T001.BIN --console run.json   compare opening times and DVD request totals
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
REFERENCE_SLACK = 2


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


def show_loads(times, reference, source="Video"):
    print("| Load | Wii tool, frames | Typical |" + (f" {source} | Difference | Agrees |" if reference else ""))
    print("|---|---:|---:|" + ("---:|---:|---|" if reference else ""))
    bad = checked = 0
    for name, frames in times.items():
        row = f"| {name} | {min(frames):.1f}-{max(frames):.1f} | {statistics.median(frames):.1f} |"
        if reference:
            seen = reference.get(name)
            if seen:
                typical = statistics.median(seen)
                good = min(frames) - REFERENCE_SLACK <= typical <= max(frames) + REFERENCE_SLACK
                checked += 1
                bad += not good
                delta = typical - statistics.median(frames)
                row += f" {min(seen)}-{max(seen)}, typical {typical:g} | {delta:+.1f} | {'yes' if good else 'NO'} |"
            else:
                row += " | | |"
        print(row)
    if reference:
        print(f"\n{checked - bad} of {checked} opening medians agree." +
              (" Check route, music and timing boundaries before using these estimates." if bad else ""))


def show_requests(reference, drive):
    """Compare each opening independently, including repeated attempts after resets."""
    if reference.get("drive") and reference["drive"] != drive:
        print(f"Warning: recording drive {reference['drive']} differs from timer drive {drive}.")
    variants = table.load_groups()
    groups = {g.name: g.reads[g.lead:] for g in variants[0]}
    lead = collections.defaultdict(set)
    for variant in variants:
        for group in variant:
            lead[group.name].add(group.reads[group.lead - 1].offset)
    print("\nOpening DVD requests (game minus timer, excluding timer lead-in)")
    for row in reference.get("transitions", []):
        if row["kind"] != "opening" or row["music"] or row["status"] not in groups:
            continue
        label = f'{row["status"]} at step {row["start"]}'
        if "reads" not in row:
            print(f"{label}: counters unavailable")
            continue
        reads = groups[row["status"]]
        commands = row["reads"] - len(reads)
        size = row["requested_bytes"] - sum(r.length for r in reads)
        positions = lead[row["status"]]
        distance = min(abs(row["start_offset"] - offset) for offset in positions)
        print(f"{label}: {commands:+d} reads, {size:+d} bytes, "
              f"start offset {distance / 1048576:.2f} MiB from nearest lead-in")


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
    comparison = parser.add_mutually_exclusive_group()
    comparison.add_argument("--video")
    comparison.add_argument("--console", help="JSON from load-times.py console")
    parser.add_argument("--csv")
    args = parser.parse_args()
    header, passes = read(args.results)
    print(f"{len(passes)} passes. Disc {header['disc'][:6].decode(errors='replace')} revision "
          f"{header['disc'][7]}, drive {header['drive'][4:8].hex()}, 60 fields in "
          f"{header['frames_60'] / table.CLOCK:.4f} s.\n")
    if not passes:
        raise SystemExit("no complete pass in this file")
    path = args.console or args.video
    reference = json.loads(pathlib.Path(path).read_text()) if path else None
    if reference and reference.get("music"):
        raise SystemExit("the timer uses music-off reads; choose a music-off reference")
    if reference and not reference["loads"]:
        raise SystemExit("no matching openings in the reference")
    show_loads(loads(passes), reference["loads"] if reference else None,
               "Console" if args.console else "Video")
    if args.console:
        show_requests(reference, header["drive"][4:8].hex())
    show_tests(passes)
    if args.csv:
        write_csv(args.csv, passes)


if __name__ == "__main__":
    main()
