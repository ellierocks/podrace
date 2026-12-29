#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Serve a fresh private FAT32 image to the mailbox DOL in Linux Dolphin."""

import os, subprocess, time, struct, argparse, binascii, zlib, tempfile
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("iso", type=Path)
parser.add_argument("dol", type=Path)
args = parser.parse_args()
iso = str(args.iso.resolve(strict=True))
d = Path(tempfile.mkdtemp(prefix="podrace-image-"))
print(d, flush=True)
control = args.dol.name == "podrace-control.dol"
# Three New Games with a reset between them, and no save.
attempts = args.dol.name == "podrace-attempts.dol"
steps, resets = (11390, 2) if attempts else (10940, 1)
if not control and not attempts and args.dol.name != "podrace-test.dol":
    parser.error("Use a mailbox build")
with (d / "fat.img").open("xb") as fat:
    fat.truncate(64 * 1024 * 1024)
subprocess.run(["mkfs.fat", "-F32", d / "fat.img"], check=True)
# Without a display there is no keyboard, and Dolphin would leave the controller unplugged.
pads = d / "user/Config/GCPadNew.ini"
pads.parent.mkdir(parents=True)
pads.write_text("[GCPad1]\nOptions/Always Connected = True\n")
cmd = [
    os.environ.get("EMU", "dolphin-emu-nogui"),
    "-p",
    "headless",
    "-v",
    "Null",
    "-u",
    str(d / "user"),
    "-C",
    "Dolphin.DSP.Backend=No Audio Output",
    "-C",
    "Dolphin.Core.DefaultISO=" + iso,
    "-C",
    "Dolphin.Core.EmulationSpeed=0.0",
    "-C",
    "GFX.Hardware.VSync=False",
    "-C",
    "Dolphin.Core.SyncOnSkipIdle=False",
    "-C",
    "Dolphin.Core.CPUThread=False",
    "-C",
    "Dolphin.Core.FallbackRegion=1",
    "-C",
    "Dolphin.Core.SIDevice0=6",
    "-C",
    "Dolphin.Core.MemoryCardSize=0",
    "-C",
    "Dolphin.Core.SlotA=1",
    "-C",
    "Dolphin.Core.SlotB=255",
    "-e",
    args.dol.resolve(strict=True),
]
p = subprocess.Popen(cmd, stdout=open(d / "boot.log", "w"), stderr=subprocess.STDOUT)
start = time.time()
try:
    while time.time() - start < 6:
        fd = next(
            (
                x
                for x in Path(f"/proc/{p.pid}/fd").glob("*")
                if "shm/dolphin" in str(x.resolve())
            ),
            None,
        )
        if fd:
            break
        time.sleep(0.02)
    if not fd:
        raise SystemExit("No fd")
    f = open(fd, "r+b", buffering=0)

    def read(addr, n=4):
        return os.pread(f.fileno(), n, addr)

    def write(addr, b):
        os.pwrite(f.fileno(), b, addr)

    def word(addr):
        return int.from_bytes(read(addr), "big")

    phase = 0
    last = 0
    disk = open(d / "fat.img", "r+b", buffering=0)
    data = None
    step = answered = moved = restarted = 0
    interrupted = False
    # After the first reset, a card that refuses a command, then the data, then doesn't answer.
    faults = [] if control else ["command", "data", "silent"]
    fault = None
    dvd = {}
    while time.time() - start < 130:
        if control and word(0x29E0) == 4096 and word(0x2998) >= 3800:
            print(
                "control",
                struct.unpack(
                    ">" + str(word(0x2990)) + "I", read(0x2A00, 4 * word(0x2990))
                ),
            )
            break
        now = time.time()
        if now - last > 1:
            print(
                round(now - start, 1),
                hex(word(0x25C0C)),
                word(0x407D70),
                hex(word(0x4093AC)),
                struct.unpack(">16I", read(0x2980, 64)),
                hex(word(0x29E0)),
                flush=True,
            )
            last = now
        op, a, n, r, v = struct.unpack(">5I", read(0x29E0, 20))
        if word(0x2998) != step:
            step = word(0x2998)
            if not word(0x299C):
                restarted = step
            moved = now
        # The script resets at step 8,450, just after its save. Be a slow card around it, so the reset
        # always comes in the middle of a block.
        if not attempts and 8250 <= step < 8540 and op == 0x1000 and r & 1:
            if now - moved < 0.1:
                if step - answered < 8:
                    continue
            elif phase:
                interrupted = True
            answered = step
        if op in (1, 2):
            assert n and a + n <= 131072 and r + 512 * n <= 0x1800000
            if op == 1:
                write(r, os.pread(disk.fileno(), 512 * n, 512 * a))
            else:
                os.pwrite(disk.fileno(), read(r, 512 * n), 512 * a)
            write(0x29E0, bytes(4))
        elif op == 0x1000 and r & 1:
            if r == 49:
                assert (phase == 0 or fault == "silent") and v == 0xFFFFFFFF
                # The game has started again once it asks for pads.
                again = word(0x299C) == 1 and step > restarted + 60
                fault = faults.pop(0) if again and faults else None
                phase = 1
            elif r == 53:
                assert phase == 1
                sector = (v & 0xFFFFFF) << 8
                phase = 2
            elif r == 21:
                if phase == 2:
                    sector |= v >> 24
                    phase = 3
                elif phase == 5:
                    assert v == 0xFFFE0000
                    phase = 6
                elif phase == 7:
                    assert (v >> 16) == binascii.crc_hqx(data, 0)
                    phase = 8
                else:
                    raise ValueError(phase)
            elif r == 7:
                assert phase == 6 and n == 512 and 0x2A00 <= a < 0x3000
                data = read(a, 512)
                assert zlib.crc32(data[:508]) == int.from_bytes(data[508:], "big")
                assert data[26] == 1 and 0 < data[27] <= data[44]
                phase = 7
            elif r == 1:
                assert v == 0xFFFFFFFF
                resp = 0
                if fault == "silent" and phase == 3:
                    resp = 0xFF
                elif phase == 3:
                    # Simulate 1 leading 0xFF byte before R1 = 0x00.
                    phase = 4
                    resp = 0xFF
                elif phase == 4:
                    phase, resp = (0, 0x04) if fault == "command" else (5, 0x00)
                elif phase == 8:
                    # Simulate 1 leading 0xFF byte before data response 0xE5.
                    phase = 9
                    resp = 0xFF
                elif phase == 9 and fault == "data":
                    phase = 0
                    resp = 0xEB
                elif phase == 9:
                    assert os.pread(disk.fileno(), 4, 512 * sector) in (
                        b"PAD0",
                        b"PAD1",
                    )
                    os.pwrite(disk.fileno(), data, 512 * sector)
                    boot = int.from_bytes(data[16:20], "big")
                    totals = dvd.setdefault(boot, [])
                    for i in range(data[27]):
                        pair = struct.unpack_from(">II", data, 484 - 12 * i)
                        assert not totals or all(x >= y for x, y in zip(pair, totals[-1]))
                        totals.append(pair)
                    phase = 10
                    resp = 0xE5
                elif phase == 10:
                    # Simulate busy (0x00), then mid-byte DO release (0x7F), then idle (0xFF).
                    phase = 11
                    resp = 0x00
                elif phase == 11:
                    phase = 12
                    resp = 0x7F
                elif phase == 12:
                    phase = 0
                    resp = 0xFF
                else:
                    raise ValueError(phase)
                write(0x29F0, bytes((resp, 0, 0, 0)))
            else:
                raise ValueError(r)
            write(0x29EC, bytes(4))
        elif op == 4096 and word(0x29B0) == 1 and word(0x2990) == word(0x2994):
            # The last block is committed just after the stop is noted.
            time.sleep(0.05)
            if word(0x2990) != word(0x2994):
                continue
            assert word(0x2998) == steps and word(0x299C) == resets
            assert attempts or interrupted, "The reset did not interrupt a write"
            assert not faults, "The card was never written to again"
            # The title movie returns at once, after a reset too. The rest of it is the game's own, so
            # this isn't Podrace's patch.
            assert (word(0x10CA18), word(0x48B04)) == (0x4E800020, 0x9421FF38)
            # SIPOLL's lines and times, after a reset too.
            assert word(0x1F5A70) >> 8 & 0x3FFFF in (14 << 8 | 19, 28 << 8 | 19)
            assert set(dvd) == set(range(resets + 1))
            for counts in dvd.values():
                assert all(x > y for x, y in zip(counts[-1], counts[0]))
            print("finished", word(0x2994), word(0x2998), word(0x299C))
            break
        else:
            time.sleep(0.0002)
    else:
        raise TimeoutError("No completed recording")
finally:
    p.kill()
    p.wait()
