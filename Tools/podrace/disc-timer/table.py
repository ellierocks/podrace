#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""The reads the disc timer makes: LSW1's own from the 17 level loads with its music off, then plain
tests of the drive.

  table.py build -o table.bin                    what build.sh links into the tool
  table.py extract RECORDINGS LOGS -o reads.txt.gz
      Cut the loads out of recordings of Podrace's disc reads, made with the game's music off (its
      word at 803E02A0 set to 0A000000). RECORDINGS holds base-OFFSET-PART.txt.gz,
      with the frame, start tick, disc offset, length and ticks taken of every read. LOGS holds
      OFFSET-PART/log.txt, from load-times.py's run_podrace with the same timing. Ticks are 486 MHz.
"""
import argparse
import collections
import gzip
import importlib.util
import pathlib
import random
import re
import struct

HERE = pathlib.Path(__file__).resolve().parent
READS = HERE / "reads.txt.gz"

CPU_CLOCK = 486_000_000
CLOCK = 40_500_000  # The console's time base in GameCube mode, which every time here is in.
FRAME = CLOCK * 1001 / 60000
BLOCK = 0x8000  # The least the drive reads at once.
DISC_SIZE = 1_459_978_240
MAX_READ = 0x100000  # The tool's buffer.
VARIANTS = 3
LEAD_IN = 2  # Reads before a load, so the drive starts it from where it would in the game.

# gap: from the end of the last read to the start of this one. note: what a test read is for.
Read = collections.namedtuple("Read", "offset length gap note", defaults=(None,))
# lead: reads before the load itself. rest: time of the load, as Podrace plays it, that is not
# between the start of its first read and the end of its last. podrace: how long it took there.
Group = collections.namedtuple("Group", "name reads lead rest podrace", defaults=(0, 0, 0))


def ms(value):
    return round(value * CLOCK / 1000)


def load_groups():
    """[variant][load]"""
    variants = [[] for _ in range(VARIANTS)]
    for line in gzip.open(READS, "rt"):
        fields = line.split()
        if fields[0] == "load":
            variant, rest, frames = map(int, fields[1:4])
            reads = []
            variants[variant].append(Group(" ".join(fields[4:]), reads, LEAD_IN, rest, frames))
        elif fields[0] != "#":
            reads.append(Read(*map(int, fields)))
    return variants


def test_groups(variant):
    """Each separates one thing a model of the drive has to guess. The waits and places are random but
    the same in every build, so results can be read back without the tool."""
    rng = random.Random(1000 + variant)

    def place(blocks=64):
        return rng.randrange(1000, DISC_SIZE // BLOCK - blocks - 1000) * BLOCK

    def fresh(blocks=64, length=0x1000):
        return Read(place(blocks), length, ms(rng.uniform(2, 20)), ("start",))

    groups = []

    # The cost of a command and of the transfer, with nothing left to read from the disc.
    first = fresh()
    reads = [first] + [Read(first.offset, length, ms(.5), ("again", length))
                       for length in (0x20, 0x800, 0x1000, 0x4000, 0x8000) for _ in range(8)]
    groups.append(Group("Test: repeated reads", reads))

    # What the drive reads by itself while the game works between 4 KB reads.
    reads = []
    for gap in (.02, .3, 1, 2, 5, 10):
        first = fresh()
        reads.append(first)
        reads += [Read(first.offset + i * 0x1000, 0x1000, ms(gap), ("next", gap, i % 8))
                  for i in range(1, 64)]
    groups.append(Group("Test: 4 KB steps", reads))

    # How far ahead it reads when left alone, and how soon.
    reads = []
    for wait in (10, 50, 300):
        for ahead in (1, 2, 4, 8, 16, 24, 32, 48):
            first = fresh()
            reads += [first, Read(first.offset + ahead * BLOCK, 0x1000, ms(wait),
                                  ("ahead", wait, ahead))]
    groups.append(Group("Test: reading ahead", reads))

    # How much of what it has read it keeps.
    reads = []
    for back in (1, 2, 3, 4, 8, 15):
        first = fresh(length=BLOCK)
        reads.append(first)
        reads += [Read(first.offset + i * BLOCK, BLOCK, ms(.02), ("fill",)) for i in range(1, 16)]
        reads.append(Read(first.offset + (15 - back) * BLOCK, 0x1000, ms(.5), ("back", back)))
    groups.append(Group("Test: reading back", reads))

    # Seeks. The random wait before each turns the disc to a random angle.
    reads = []
    jumps = [sign * n for n in (2, 4, 8, 16, 32, 128, 512, 2048, 8192, 20000) for sign in (1, -1)] * 2
    rng.shuffle(jumps)
    for jump in jumps:
        low = max(100, 100 - jump)
        start = rng.randrange(low, DISC_SIZE // BLOCK - 100 - max(0, jump)) * BLOCK
        reads += [Read(start, 0x1000, ms(rng.uniform(2, 20)), ("start",)),
                  Read(start + jump * BLOCK, 0x1000, ms(rng.uniform(1, 25)), ("seek", jump))]
    groups.append(Group("Test: seeks", reads))

    # Reading speed from the inside of the disc to the outside.
    reads = []
    for part in (.02, .25, .5, .75, .97):
        start = round(part * DISC_SIZE / BLOCK) * BLOCK + variant * 0x100000
        reads.append(Read(start, BLOCK, ms(5), ("start",)))
        reads += [Read(start + i * BLOCK, BLOCK, ms(.02), ("speed", part)) for i in range(1, 32)]
    groups.append(Group("Test: disc speed", reads))
    return groups


def table():
    return [loads + test_groups(v) for v, loads in enumerate(load_groups())]


def encode(variants):
    """Big endian: "LTT1", variants, groups in each, reads in all; the groups; the reads."""
    groups, reads, count = b"", b"", 0
    for variant in variants:
        assert len(variant) == len(variants[0])
        for group in variant:
            groups += struct.pack(">24sII", group.name.encode(), count, len(group.reads))
            for r in group.reads:
                assert r.offset % 4 == 0 and r.length % 32 == 0 and 0 < r.length <= MAX_READ
                assert 0 <= r.offset and r.offset + r.length <= DISC_SIZE and 0 <= r.gap < 1 << 31
                reads += struct.pack(">III", r.offset, r.length, r.gap)
            count += len(group.reads)
    header = struct.pack(">4sIII", b"LTT1", len(variants), len(variants[0]), count)
    return header + groups + reads


def extract(args):
    spec = importlib.util.spec_from_file_location("load_times", HERE.parent / "load-times.py")
    load_times = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(load_times)
    lines = ["# LSW1's disc reads in the 17 level loads, music off, from Podrace (table.py extract).",
             f"# load: recording, time outside its reads in {CLOCK} Hz ticks, frames it took, name.",
             f"# read: disc offset, length, wait since the last read ended in {CLOCK} Hz ticks.",
             f"# {LEAD_IN} reads come before each load."]
    offsets = sorted({int(p.name.split("-")[1]) for p in args.recordings.glob("base-*.txt.gz")})
    if len(offsets) != VARIANTS:
        raise SystemExit(f"expected {VARIANTS} recordings, found {len(offsets)}")
    for variant, offset in enumerate(offsets):
        for part in range(1, len(load_times.PARTS) + 1):
            log = [tuple(map(int, line.split())) for line in
                   gzip.open(args.recordings / f"base-{offset}-{part}.txt.gz", "rt")]
            text = (args.logs / f"{offset}-{part}/log.txt").read_text()
            for name, start, frames in find_loads(text, load_times):
                rest, reads = cut(log, start, frames)
                lines.append(f"load {variant} {rest} {frames} {name}")
                lines += [" ".join(map(str, read)) for read in reads]
    with open(args.output, "wb") as f:
        f.write(gzip.compress(("\n".join(lines) + "\n").encode(), 9, mtime=0))


def find_loads(log, load_times):
    """[(name, first frame, frames)], as load-times.py finds them."""
    level = start = None
    for match in re.finditer(r"Watch frame (\d+) .*: (\w+) = (\w+)", log):
        frame, address, value = int(match[1]), match[2].upper(), int(match[3], 16)
        if address == load_times.LEVEL:
            level = value
        elif address == load_times.LOADED and frame > 1900:
            if value == 0:
                start = frame
            elif start is not None:
                if level in load_times.LEVELS:
                    yield load_times.LEVELS[level], start, frame + 1 - start
                start = None


def cut(log, start, frames):
    inside = [i for i, r in enumerate(log) if start <= r[0] < start + frames - 1]
    first, last = inside[0], inside[-1]
    convert = CPU_CLOCK // CLOCK
    # The first read can start just before the frame does.
    while log[first][1] - log[first - 1][1] - log[first - 1][4] < CPU_CLOCK / 1000:
        first -= 1
    reads = []
    for i in range(first - LEAD_IN, last + 1):
        previous = log[i - 1]
        reads.append((log[i][2], log[i][3],
                      max(0, round((log[i][1] - previous[1] - previous[4]) / convert))))
    reads[0] = (*reads[0][:2], 0)
    took = (log[last][1] + log[last][4] - log[first][1]) / convert
    return round(frames * FRAME - took), reads


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    p = commands.add_parser("build")
    p.add_argument("-o", "--output", required=True)
    p.set_defaults(run=lambda args: pathlib.Path(args.output).write_bytes(encode(table())))
    p = commands.add_parser("extract")
    p.add_argument("recordings", type=pathlib.Path)
    p.add_argument("logs", type=pathlib.Path)
    p.add_argument("-o", "--output", default=READS)
    p.set_defaults(run=extract)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
