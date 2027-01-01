# SPDX-License-Identifier: GPL-2.0-or-later
import io
import struct
import unittest
import zlib

from console_loads import Sample, codes, load_test, measure, samples


def journal():
    header = bytearray(512)
    struct.pack_into(">4s4I", header, 0, b"PRG1", 1, 0, 4, 40500000)
    header[32:38] = b"GL5E4F"
    header[43] = 1
    block = bytearray(512)
    struct.pack_into(">4sI", block, 0, b"PAD1", 1)
    block[44], block[47] = 3, 3
    struct.pack_into(">BII4B", block, 48, 0, 0xffffffff, 1, 87, 255, 2, 0)
    struct.pack_into(">BII3B", block, 88, 1, 0x80000007, 0xfffffff0, 88, 88, 1)
    struct.pack_into(">BIIB", block, 100, 5, 0x80000004, 6756750 - 16, 2)
    struct.pack_into(">I", block, 496, 6)
    struct.pack_into(">I", block, 508, zlib.crc32(block[:508]))
    return header + bytes(512) + block + bytes(512)


class ConsoleLoads(unittest.TestCase):
    def test_save_and_tick_wrap(self):
        rows = measure(samples(io.BytesIO(journal())), {88: "Chancellor"})
        opening, = [r for r in rows if r["kind"] == "opening"]
        self.assertEqual(opening["frames"], 10)
        self.assertEqual(opening["end"] - opening["start"], 4)

    def test_a_copy_reads_like_the_original(self):
        data = journal()
        chunk = lambda tag, payload: struct.pack("<BI", tag, len(payload)) + payload
        parts = [chunk(1, b"{}"), chunk(0x45, data[:512]), chunk(0x44, bytes(4) + bytes(300)),
                 chunk(3, b"frames"), chunk(0x43, data[1024:1536])]
        copy = b"PODR\2\0\0\0" + b"".join(parts)
        self.assertEqual(list(samples(io.BytesIO(copy))), list(samples(io.BytesIO(data))))
        del parts[1]
        with self.assertRaisesRegex(ValueError, "header"):
            list(samples(io.BytesIO(b"PODR\2\0\0\0" + b"".join(parts))))

    def test_a_load_test_says_its_passes(self):
        header = journal()[:512]
        self.assertIsNone(load_test(header))
        header[51] = 1 | 8 | 64
        struct.pack_into(">I4B", header, 72, 8, 50, 10, 30, 0)
        self.assertEqual(load_test(header), dict(starts=8, parts=4, shares=[(50, 10), (30, 0)]))

    def test_codes_from_a_wii_come_after_the_saves(self):
        ini = b"[Gecko]\n$Fast [A]\n04000000 00000001\n$Other\n04000004 00000001\n[Gecko_Enabled]\n$Fast\n$Other\n"
        plain = journal()
        header = bytearray(plain[:512])
        struct.pack_into(">I", header, 12, 5)
        struct.pack_into(">HHI", header, 64, 1, 0, len(ini))
        data = bytes(header) + plain[512:1024] + ini + bytes(512 - len(ini)) + plain[1024:]
        self.assertEqual(list(samples(io.BytesIO(data))), list(samples(io.BytesIO(plain))))
        self.assertEqual(codes(io.BytesIO(data)), ["Fast", "Other"])
        self.assertEqual(codes(io.BytesIO(plain)), [])
        chunk = lambda tag, payload: struct.pack("<BI", tag, len(payload)) + payload
        copy = b"PODR\2\0\0\0" + b"".join([chunk(1, b"{}"), chunk(0x45, bytes(header)), chunk(0x44, bytes(4) + bytes(300)),
                                           chunk(2, ini), chunk(0x43, plain[1024:1536])])
        self.assertEqual(list(samples(io.BytesIO(copy))), list(samples(io.BytesIO(plain))))
        self.assertEqual(codes(io.BytesIO(copy)), ["Fast", "Other"])
        struct.pack_into(">H", header, 64, 65)
        with self.assertRaisesRegex(ValueError, "header"):
            list(samples(io.BytesIO(bytes(header) + data[512:])))

    def test_flags(self):
        for flags, known in ((3, True), (7, True), (1, False), (11, False)):
            data = journal()
            data[1024 + 47] = flags
            struct.pack_into(">I", data, 1532, zlib.crc32(data[1024:1532]))
            if known:
                self.assertTrue(list(samples(io.BytesIO(data))))
            else:
                with self.assertRaises(ValueError):
                    list(samples(io.BytesIO(data)))

    def test_dvd_wrap_and_offsets(self):
        data = journal()
        data[1050:1052] = bytes([1, 3])
        struct.pack_into(">III", data, 1024 + 472, 0xfffffffe, 0xfffff000, 5000000)
        struct.pack_into(">III", data, 1024 + 460, 2, 12288, 6000000)
        struct.pack_into(">I", data, 1532, zlib.crc32(data[1024:1532]))
        rows = measure(samples(io.BytesIO(data)), {88: "Chancellor"})
        opening, = [r for r in rows if r["kind"] == "opening"]
        self.assertEqual((opening["reads"], opening["requested_bytes"]), (4, 16384))
        self.assertEqual((opening["start_offset"], opening["end_offset"]), (5000000, 6000000))

    def test_wrong_snapshot_count(self):
        data = journal()
        data[1050:1052] = bytes([1, 2])
        struct.pack_into(">I", data, 1532, zlib.crc32(data[1024:1532]))
        with self.assertRaisesRegex(ValueError, "DVD snapshots"):
            list(samples(io.BytesIO(data)))

    def test_partial(self):
        data = journal()
        data[1071] = 2
        data[1536:1540] = b"PAD0"
        struct.pack_into(">I", data, 1532, zlib.crc32(data[1024:1532]))
        with self.assertRaisesRegex(ValueError, "incomplete recording"):
            list(samples(io.BytesIO(data)))
        self.assertEqual(len(list(samples(io.BytesIO(data), partial=True))), 3)

    def test_damage(self):
        data = journal()
        data[1100] ^= 1
        with self.assertRaisesRegex(ValueError, "invalid journal block"):
            list(samples(io.BytesIO(data)))

    def test_overlapping_requests(self):
        stream = [Sample(0, i, i * 675675, 89, target, busy, True, False)
                  for i, (target, busy) in enumerate([(255, False), (255, True), (90, True),
                                                       (94, True), (255, False)])]
        queue, first, second = measure(stream, {88: "Chancellor"})
        self.assertEqual(queue["frames"], 3)
        self.assertTrue(first["busy"])
        self.assertEqual(first["status"], "replaced")
        self.assertEqual(second["status"], "cleared")

    def test_interrupted_openings(self):
        stream = list(samples(io.BytesIO(journal())))
        for change in [dict(boot=1), dict(music=True), dict(level=89), dict(target=94)]:
            end = Sample(**(vars(stream[-1]) | change))
            rows = measure(stream[:-1] + [end], {88: "Chancellor"})
            self.assertFalse(any(r["kind"] == "opening" for r in rows))
