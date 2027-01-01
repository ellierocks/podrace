#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Play the load test (load-test.h) in Linux Dolphin: its four parts side by side, and the
first on through a reset to the first level of the next. Check that every level of the route loads, in order, with
the game's Music option off and no track playing that the option should have replaced.
Keeps each part's recording.

  build.sh OUT --test-loads
  test-loads.py DISC OUT/podrace-test-loads.dol [-o DIRECTORY] [--no-card]
"""
import argparse
import concurrent.futures
import os
import pathlib
import struct
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
import console_loads

LEVELS = {0: "Negotiations", 7: "Invasion of Naboo", 86: "Battle over Coruscant", 88: "Chancellor in Peril",
          98: "General Grievous", 100: "Defense of Kashyyyk", 105: "Ruin of the Jedi", 111: "Darth Vader",
          52: "Discovery on Kamino", 62: "Droid Factory", 72: "Jedi Battle", 76: "Gunship Cavalry",
          79: "Count Dooku", 14: "Escape from Naboo", 23: "Mos Espa Pod Race", 33: "Retake Theed Palace",
          44: "Darth Maul"}
# The tracks that the option replaces, from the game's own table of them and what it plays instead (0x801DD294).
MUSIC = {4, 8, 14, 20, 22, 26, 32, 36, 42, 48, 50, 54, 56, 62, 68, 72, 76, 86, 92, 96, 102, 108, 112, 114}
PARTS = [[0, 7], [86, 88, 98, 100, 105, 111], [52, 62, 72, 76, 79], [14, 23, 33, 44]]


def play(args, out, part):
    d = out / f"part-{part}"
    starts = 2 if part == 0 else 1
    (d / "user/Config").mkdir(parents=True)
    with (d / "fat.img").open("xb") as fat:
        fat.truncate(64 << 20)
    subprocess.run(["mkfs.fat", "-F32", d / "fat.img"], check=True, stdout=subprocess.DEVNULL)
    settings = ["Dolphin.DSP.Backend=No Audio Output", f"Dolphin.Core.DefaultISO={args.disc.resolve(strict=True)}",
                "Dolphin.Core.EmulationSpeed=0.0", "GFX.Hardware.VSync=False", "Dolphin.Core.SyncOnSkipIdle=False",
                "Dolphin.Core.CPUThread=False", "Dolphin.Core.FallbackRegion=1", "Dolphin.Core.SIDevice0=6",
                "Dolphin.Core.MemoryCardSize=0", f"Dolphin.Core.SlotA={255 if args.no_card else 1}",
                "Dolphin.Core.SlotB=255"]
    command = [args.emulator, "-p", "headless", "-v", "Null", "-u", d / "user"]
    for setting in settings:
        command += ["-C", setting]
    with open(d / "boot.log", "w") as log:
        p = subprocess.Popen(command + ["-e", args.dol.resolve(strict=True)], stdout=log, stderr=subprocess.STDOUT)
    blocks = []
    resumed = False
    tracks = {}
    try:
        memory = None
        start = shown = time.time()
        while not memory and time.time() - start < 10:
            memory = next((x for x in pathlib.Path(f"/proc/{p.pid}/fd").glob("*") if "shm/dolphin" in str(x.resolve())), None)
            time.sleep(.02)
        if not memory:
            raise SystemExit("the emulator did not start")
        disk = os.open(d / "fat.img", os.O_RDWR)
        memory = os.open(memory, os.O_RDWR)

        def words(address, count):
            return struct.unpack(f">{count}I", os.pread(memory, 4 * count, address))

        while time.time() - start < args.timeout and p.poll() is None:
            os.pwrite(memory, struct.pack(">II", starts, part), 0x29f8)
            op, sector, count, address = words(0x29e0, 4)
            if op in (1, 2) and count and sector + count <= 131072:
                if op == 1:
                    os.pwrite(memory, os.pread(disk, 512 * count, 512 * sector), address)
                else:
                    os.pwrite(disk, os.pread(memory, 512 * count, address), 512 * sector)
                os.pwrite(memory, bytes(4), 0x29e0)
            state = words(0x2980, 16)
            if args.verbose and time.time() - shown > 5:
                shown = time.time()
                print(f"part {part} {shown - start:.0f} s: step {state[6]}, start {state[7]}, blocks {state[4]}, "
                      f"level {words(0x4093ac, 2)}, loaded {words(0x4093e4, 1)[0]}, mailbox {op}, "
                      f"frame hook {words(0x25c0c, 1)[0]:x}", flush=True)
            produced, stopped = state[4], state[12]
            # The game's stream: what it does, and its track. Nothing plays yet before the first step.
            doing, _, _, track = struct.unpack(">4h", os.pread(memory, 8, 0x1bb44c))
            if state[6] and doing > 0 and track > 0:
                tracks.setdefault(track, (words(0x4093ac, 1)[0], state[6]))
            if state[14] == ~state[2] & 0xffffffff and len(blocks) < produced <= len(blocks) + 3:
                block = os.pread(memory, 512, 0x2a00 + 512 * (len(blocks) % 3))
                blocks.append(block)
                os.pwrite(memory, struct.pack(">I", len(blocks)), 0x2994)
                if block[47] & 1:
                    break
                # The second start has loaded its first level, so the reset worked.
                if int.from_bytes(block[16:20], "big") == 1 and block[45] == 0 and block[23] == PARTS[1][0]:
                    resumed = True
                    break
                continue
            time.sleep(.0005)
    finally:
        p.kill()
        p.wait()
    if not blocks:
        raise SystemExit(f"part {part}: no recording")
    header = bytearray(512)
    struct.pack_into(">4sIII4I8sH", header, 0, b"PRG1", int.from_bytes(blocks[0][4:8], "big"), 0, len(blocks) + 2, 40500000,
                     0, 0, 0, b"GL5E4F\0\0", 0 if args.no_card else 16)
    path = d / "run.podrace"
    path.write_bytes(header + b"".join(blocks))
    with path.open("rb") as file:
        samples = list(console_loads.samples(file, partial=True))
    rows = console_loads.measure(iter(samples), LEVELS)
    found = [[r for r in rows if r["kind"] == "opening" and r["boot"] == boot] for boot in range(starts)]
    print(f"part {part}: {len(blocks)} blocks, {samples[-1].frame} steps, starts {samples[-1].boot + 1}, "
          f"{time.time() - start:.0f} s", flush=True)
    good = not MUSIC & set(tracks)
    print("  tracks: " + ", ".join(f"{track}{' (music)' if track in MUSIC else ''} from level {level}, step {step}"
                                 for track, (level, step) in tracks.items()))
    for boot, loads in enumerate(found):
        for r in loads:
            print(f"  {boot} {r['level']:3} {r['status']}: {r['frames'] + 1:.1f} frames, music {'on' if r['music'] else 'off'}, step {r['start']}, "
                  f"{r.get('reads')} reads, {r.get('requested_bytes')} bytes")
        if boot:
            good &= resumed
        else:
            good &= [r["level"] for r in loads if not r["music"]] == PARTS[part]
    return good and (resumed or bool(blocks[-1][47] & 1))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("disc", type=pathlib.Path)
    parser.add_argument("dol", type=pathlib.Path)
    parser.add_argument("--emulator", default=os.environ.get("EMU", "dolphin-emu-nogui"))
    parser.add_argument("--no-card", action="store_true", help="nothing in slot A, rather than a blank card")
    parser.add_argument("-v", "--verbose", action="store_true", help="say where each part is every five seconds")
    parser.add_argument("--timeout", type=int, default=150)
    parser.add_argument("--parts", type=int, nargs="+", default=[0, 1, 2, 3])
    parser.add_argument("-o", "--output", type=pathlib.Path)
    args = parser.parse_args()
    out = args.output or pathlib.Path(tempfile.mkdtemp(prefix="podrace-loads-"))
    out.mkdir(parents=True, exist_ok=True)
    print(out, flush=True)
    with concurrent.futures.ThreadPoolExecutor(len(args.parts)) as pool:
        results = list(pool.map(lambda part: play(args, out, part), args.parts))
    raise SystemExit(0 if all(results) else "a level did not load")


if __name__ == "__main__":
    main()
