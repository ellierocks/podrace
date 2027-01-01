# SPDX-License-Identifier: GPL-2.0-or-later
"""Measure loader flags in podrace.dol journals (dol/journal.h)."""
from dataclasses import dataclass
import io
import struct
import zlib


@dataclass(frozen=True)
class Sample:
    boot: int
    frame: int
    tick: int
    level: int
    target: int
    busy: bool
    loaded: bool
    music: bool
    reads: int | None = None
    requested: int | None = None
    offset: int | None = None


def events(block, boot, first, length):
    # Older PAD1 blocks have zeroes in both reserved bytes.
    timing, count = block[26:28]
    if timing > 1 or count > min(block[44], 448 // 12):
        raise ValueError("invalid DVD snapshot header")
    payload = block[48:496 - 12 * count]
    snapshots = 0
    pos = 0
    last = -1
    state = bytearray(31)
    if not block[44]:
        raise ValueError("empty block")
    for i in range(block[44]):
        at, mask = struct.unpack_from(">BI", payload, pos)
        pos += 5
        if not last < at < length or (not i and (at or mask != 0xffffffff)):
            raise ValueError("invalid step")
        last = at
        timed = mask >> 31
        if timed:
            tick, = struct.unpack_from(">I", payload, pos)
            pos += 4
        elif mask & 15:
            raise ValueError("untimed loader change")
        old_load = state[2]
        for lane in range(31):
            if mask >> lane & 1:
                state[lane] = payload[pos]
                pos += 1
        reads = requested = offset = None
        if (timing or count) and (mask & 2 or (state[2] ^ old_load) & 3):
            snapshots += 1
            if timing:
                reads, requested, offset = struct.unpack_from(">III", block, 496 - 12 * snapshots)
        if timed:
            yield Sample(boot, first + at, tick, state[0], state[1], bool(state[2] & 1),
                         bool(state[2] & 2), bool(state[3] & 1), reads, requested, offset)
    if snapshots != count:
        raise ValueError("DVD snapshots do not match loader transitions")


def journal(file):
    """The recording as it was on the SD card, put back together if Podrace has converted it."""
    start = file.read(8)
    if start != b"PODR\2\0\0\0":
        file.seek(0)
        return file
    header, save, codes, blocks = None, b"", b"", []
    while len(head := file.read(5)) == 5:
        tag, length = struct.unpack("<BI", head)
        chunk = file.read(length)
        if len(chunk) != length:
            break
        if tag == 0x45:
            header = chunk
        elif tag == 0x44:
            save = chunk[4:]
        elif tag == 0x02:
            codes = chunk
        elif tag == 0x43:
            blocks.append(chunk)
    if header is None:
        raise ValueError("this copy lacks the recording's header. Use the file on the SD card, or copy it again")
    # A copy of one attempt starts at its own first step, as if it were a whole recording.
    save += bytes(-len(save) % 512)
    # Only a recording from a Wii has codes, and its header says how many sectors they took.
    if not int.from_bytes(header[64:66], "big"):
        codes = b""
    codes += bytes(-len(codes) % 512)
    return io.BytesIO(header + save + codes + b"".join(blocks))


def codes(file):
    """The names of the Gecko codes that were on, which a recording from a Wii keeps after its saves."""
    file = journal(file)
    header = file.read(512)
    saves, = struct.unpack_from(">H", header, 42)
    sectors, _, length = struct.unpack_from(">HHI", header, 64)
    if not sectors:
        return []
    file.seek(512 * (1 + saves))
    text = file.read(512 * sectors)[:length].decode("utf-8", "replace")
    on, names = False, []
    for line in text.splitlines():
        line = line.strip()
        if line.startswith("["):
            on = line.lower() == "[gecko_enabled]"
        elif on and line.startswith("$"):
            names.append(line[1:].strip())
    return names


def load_test(header):
    """What the header says of a load test (dol/load-test.h), or None when someone played. `shares`: for each
    pass, the hundredths of short and long pauses that reads were held back by, which podrace.dol never does."""
    if not header[51] & 64:
        return None
    starts, = struct.unpack_from(">I", header, 72)
    parts = 4
    count = min((starts + parts - 1) // parts, 20)
    return dict(starts=starts, parts=parts, shares=[tuple(header[76 + 2 * i:78 + 2 * i]) for i in range(count)])


def samples(file, *, partial=False):
    file = journal(file)
    header = file.read(512)
    if len(header) != 512 or header[:4] != b"PRG1" or header[32:40] != b"GL5E4F\0\0":
        raise ValueError("expected a USA podrace.dol recording")
    run, _, sectors, clock = struct.unpack_from(">4I", header, 4)
    saves, = struct.unpack_from(">H", header, 42)
    # The sectors of Gecko codes after the saves, in a recording from a Wii.
    coded, = struct.unpack_from(">H", header, 64)
    if not (run and saves <= 1024 and coded <= 64 and saves + coded + 2 <= sectors <= 32768 and clock == 40500000):
        raise ValueError("unsupported journal header or time base")
    file.seek(512 * (1 + saves + coded))
    frame = boot = 0
    for seq in range(sectors - 1 - saves - coded):
        b = file.read(512)
        if len(b) != 512 or b[:4] != b"PAD1":
            if partial and seq and (not b or b[:4] == b"PAD0"):
                return
            raise ValueError(f"incomplete recording at block {seq}")
        number, index, first, reset = struct.unpack_from(">4I", b, 4)
        length, = struct.unpack_from(">I", b, 496)
        if ((number, index, first) != (run, seq, frame) or not boot <= reset <= boot + 1
                or not 1 <= length <= 250 or b[47] & ~5 != 2
                or zlib.crc32(b[:508]) != int.from_bytes(b[508:], "big")):
            raise ValueError(f"invalid journal block {seq}")
        try:
            yield from events(b, reset, first, length)
        except (IndexError, struct.error) as error:
            raise ValueError(f"truncated events in block {seq}") from error
        frame += length
        boot = reset
        if b[47] & 1:
            return
    if not partial:
        raise ValueError("recording reached capacity without a finish flag")


def measure(stream, levels):
    """Keep chapter openings, target requests and background work on separate timelines."""
    rows = []
    previous = opening = request = work = None
    elapsed = 0

    def finish(kind, start, end, status):
        sample, then = start
        totals = {}
        if sample.reads is not None and end.reads is not None:
            totals = dict(start_offset=sample.offset, end_offset=end.offset,
                          reads=(end.reads - sample.reads) & 0xffffffff,
                          requested_bytes=(end.requested - sample.requested) & 0xffffffff)
        rows.append(dict(boot=sample.boot, kind=kind, start=sample.frame, end=end.frame, level=sample.level,
                         target=sample.target, busy=sample.busy, music=sample.music,
                         frames=round((elapsed - then) * 60000 / (40500000 * 1001), 3),
                         status=status, **totals))

    for now in stream:
        if previous is None or now.boot != previous.boot:
            previous = now
            opening = request = work = None
            continue
        # The 32-bit time base wraps every 106 seconds. Each block starts with a timestamp.
        elapsed += (now.tick - previous.tick) & 0xffffffff
        if now.busy != previous.busy:
            if now.busy:
                work = now, elapsed
            elif work:
                finish("queue", work, now, "idle")
                work = None
        if now.target != previous.target:
            if request:
                finish("request", request, now, "cleared" if now.target == 255 else "replaced")
            request = None if now.target == 255 else (now, elapsed)
        if previous.loaded and not now.loaded and now.level in levels:
            opening = now, elapsed
        if opening:
            first = opening[0]
            if (now.level != first.level or now.music != first.music
                    or now.target not in (255, first.level)):
                opening = None
            elif now.loaded:
                finish("opening", opening, now, levels[first.level])
                opening = None
        previous = now
    return sorted(rows, key=lambda r: r["start"])
