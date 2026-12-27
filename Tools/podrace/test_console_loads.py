# SPDX-License-Identifier: GPL-2.0-or-later
import io
import struct
import unittest
import zlib

from console_loads import Sample, measure, samples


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
