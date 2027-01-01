# SPDX-License-Identifier: GPL-2.0-or-later
import unittest
from unittest import mock

import fit_loads

NAMES = ["Short", "Both"]
# What each takes with nothing held, and how much holding all of its short and its long pauses adds.
LOADS = {"Short": (150, 20, 0), "Both": (200, 30, 40)}
PIECE = (123, 255, 1025, 4000000), (160, 10, 30)
SHARES = [(50, 10), (50, 0), (30, 10), (50, 25), (50, 10), (70, 10), (0, 0)]


def time(of, shares):
    return of[0] + of[1] * shares[0] / 100 + of[2] * shares[1] / 100


def result(passes, jitter=0):
    rows = []
    for index, shares in enumerate(passes):
        off = jitter * (-1) ** index
        for part, (name, of) in enumerate(LOADS.items()):
            rows.append(dict(kind="opening", boot=4 * index + part, status=name, music=False,
                             frames=time(of, shares) - 1 + off))
        key, of = PIECE
        rows.append(dict(kind="queue", boot=4 * index, level=key[0], target=key[1], reads=key[2], requested_bytes=key[3],
                         frames=time(of, shares) + off))
    return dict(load_test=dict(parts=4, starts=4 * len(passes), shares=passes), transitions=rows, music=False)


def filmed(shares, off):
    return dict(loads={name: [time(of, shares) + off] for name, of in LOADS.items()}, music=False)


class FitLoads(unittest.TestCase):
    def fit(self, passes, real, jitter=0):
        disc_channel = [filmed(real, off) for off in (-2, 0, 2)]
        same_wii = [dict(loads={}, transitions=result([real])["transitions"]) for _ in range(3)]
        return fit_loads.fit([result(passes, jitter)], disc_channel, same_wii, NAMES)

    def test_finds_the_shares_that_match(self):
        found = self.fit(SHARES, (60, 20))
        self.assertEqual(found["best"], (60, 20))
        slopes, off = found["rows"]["load", "Both"]["line"]
        for got, real in zip(slopes, LOADS["Both"]):
            self.assertAlmostEqual(got, real)
        self.assertAlmostEqual(off, 0)
        self.assertIn("Best shares: 60 for short pauses and 20", fit_loads.render(found))

    def test_rounding_does_not_rule_out_the_fastest_time(self):
        line = fit_loads.line
        for off in (-1e-12, 1e-12):
            def rounded(samples, off=off):
                slopes, apart = line(samples)
                return (slopes[0] + off, *slopes[1:]), apart
            with mock.patch.object(fit_loads, "line", rounded):
                self.assertEqual(self.fit(SHARES, (60, 20))["best"], (60, 20))

    def test_noise_moves_it_little_and_shows(self):
        found = self.fit(SHARES, (60, 20), jitter=.5)
        self.assertLessEqual(abs(found["best"][0] - 60), 15)
        self.assertLessEqual(abs(found["best"][1] - 20), 15)
        self.assertGreater(found["rows"]["load", "Both"]["line"][1], .2)

    def test_never_recommends_a_load_under_the_fastest(self):
        found = self.fit(SHARES, (60, 20), jitter=.5)
        for row in found["rows"].values():
            self.assertGreaterEqual(fit_loads.at(row["line"][0], found["best"]), row["target"][0] - fit_loads.ROUNDING)

    def test_one_pass_recommends_nothing(self):
        found = self.fit([(50, 10)], (60, 20))
        self.assertIsNone(found["best"])
        self.assertIn("nothing to recommend", fit_loads.render(found))


if __name__ == "__main__":
    unittest.main()
