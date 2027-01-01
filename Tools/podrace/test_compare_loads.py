# SPDX-License-Identifier: GPL-2.0-or-later
import unittest

from paired_loads import DIFFERENT, FASTER, SAME, SLOWER, UNKNOWN, compare, judge, render, sign_test

NAMES = [f"Load {n}" for n in range(1, 18)]
BASE = {name: 100 + 10 * n for n, name in enumerate(NAMES)}
ROOM_NOISE = [-3, 2, 0, 3, -2]


def noise(run, load):
    """How far a load is from its usual time in a run: -3 to 3, and a run's sum hardly moves."""
    return (3 * run + 5 * load) % 7 - 3


def times(run, shift):
    if not isinstance(shift, dict):
        shift = dict.fromkeys(NAMES, shift)
    return {name: [BASE[name] + noise(run, load) + shift.get(name, 0)] for load, name in enumerate(NAMES)}


def total(run):
    return sum(noise(run, load) for load in range(len(NAMES)))


def video(run, shift=0, music=False, skip=()):
    """A run timed from video. `shift`: frames added to every load, or to those named."""
    loads = times(run, shift)
    return {"podrace": False, "music": music, "rate": 60,
            "loads": {name: loads[name] for name in NAMES if name not in skip}}


def recording(run, reads=None, rooms=()):
    """A run timed from its recording, with the DVD counts if `reads` is given."""
    loads = times(run, 0)
    rows = []
    for name in NAMES:
        row = {"kind": "opening", "status": name, "music": False, "frames": loads[name][0] - 1,
               "level": 0, "target": 255}
        if reads is not None:
            row |= {"reads": reads, "requested_bytes": reads * 2048}
        rows.append(row)
    rows += [{"kind": "request", "status": "cleared", "level": level, "target": target, "frames": frames,
              "music": False} for level, target, frames in rooms]
    return {"podrace": False, "music": False, "transitions": rows, "loads": loads}


class PairedLoads(unittest.TestCase):
    def test_the_same_thing_twice_is_the_same(self):
        result = compare([video(run) for run in range(5)], [video(run) for run in range(5, 10)], NAMES)
        self.assertEqual({row["verdict"] for row in result["loads"].values()}, {SAME})
        # A load varies by 6 and a video is good to 1.
        first = result["loads"][NAMES[0]]
        self.assertEqual((first["band"], first["differences"], first["difference"]), (7, [1, 1, -6, 1, 1], 1))
        sums = [total(run) for run in range(5)]
        self.assertEqual((result["total"]["band"], result["total"]["loads"], result["total"]["verdict"]),
                         (max(sums) - min(sums), 17, SAME))
        self.assertEqual((result["verdict"], result["pairs"], result["sources"]), (SAME, 5, ["video"]))
        text = render(result, "Disc Channel", "Swiss")
        self.assertIn("| Load 1 | 97-103 | 97-103 | +1 | 7 | 0 of 5 | same |", text)
        self.assertIn("**Verdict: same.**", text)
        self.assertIn("Rooms aren't timed from video.", text)

    def test_a_gain_in_every_load_shows_in_the_sum(self):
        reference = [video(run) for run in range(5)]
        # Four frames faster everywhere: under the 7 that a load varies by, and over what a run's sum does.
        result = compare(reference, [video(run, -4) for run in range(5)], NAMES)
        self.assertEqual({row["verdict"] for row in result["loads"].values()}, {SAME})
        self.assertEqual((result["total"]["difference"], result["total"]["band"], result["total"]["verdict"]),
                         (-68, 5, FASTER))
        self.assertEqual(result["verdict"], FASTER)
        self.assertIn("-68 frames (-1.1 s) a run, where reference runs differ by 5. Faster.", render(result))

        # Ten frames faster is outside it in each load too.
        result = compare(reference, [video(run, -10) for run in range(5)], NAMES)
        self.assertEqual({row["verdict"] for row in result["loads"].values()}, {FASTER})
        self.assertEqual((result["loads"][NAMES[3]]["outside"], result["verdict"]), (5, FASTER))
        self.assertEqual(compare(reference, [video(run, 10) for run in range(5)], NAMES)["verdict"], SLOWER)

    def test_a_gain_under_what_a_run_varies_by_shows_in_six_pairs_that_agree(self):
        # Two loads a frame faster: two frames a run, where runs differ by five.
        less = {NAMES[2]: -1, NAMES[9]: -1}
        result = compare([video(run) for run in range(6)], [video(run, less) for run in range(6)], NAMES)
        self.assertEqual((result["total"]["difference"], result["total"]["verdict"]), (-2, SAME))
        lean = result["lean"]
        self.assertEqual((lean["faster"], lean["slower"], lean["chance"], lean["verdict"]), (6, 0, 2 / 64, FASTER))
        self.assertEqual(result["verdict"], FASTER)
        self.assertIn("faster in 6 pairs and slower in 0. That is unlikely by chance (0.031)", render(result))
        # Five pairs could all go one way by chance too often.
        result = compare([video(run) for run in range(5)], [video(run, less) for run in range(5)], NAMES)
        self.assertEqual((result["lean"]["verdict"], result["verdict"]), (None, SAME))
        # As could six that don't agree.
        mixed = [video(run, less if run else {NAMES[2]: 1}) for run in range(6)]
        result = compare([video(run) for run in range(6)], mixed, NAMES)
        self.assertEqual((result["lean"]["faster"], result["lean"]["slower"], result["verdict"]), (5, 1, SAME))

    def test_one_load_that_differs_counts_and_one_odd_run_does_not(self):
        reference = [video(run) for run in range(5)]
        # One run in which one load took a second longer.
        odd = [video(run) for run in range(5)]
        odd[2]["loads"][NAMES[5]][0] += 60
        result = compare(reference, odd, NAMES)
        row = result["loads"][NAMES[5]]
        self.assertEqual((row["verdict"], row["outside"], row["difference"]), (SAME, 1, 0))
        self.assertEqual(result["verdict"], SAME)

        # One load is always 20 frames faster, and the other 16 are as they were.
        result = compare(reference, [video(run, {NAMES[5]: -20}) for run in range(5)], NAMES)
        self.assertEqual([name for name, row in result["loads"].items() if row["verdict"] != SAME], [NAMES[5]])
        self.assertEqual((result["loads"][NAMES[5]]["verdict"], result["verdict"]), (FASTER, FASTER))
        # Another is as much slower, so the sum is as it was.
        both = [video(run, {NAMES[5]: -20, NAMES[6]: 20}) for run in range(5)]
        result = compare(reference, both, NAMES)
        self.assertEqual((result["total"]["difference"], result["total"]["verdict"], result["verdict"]),
                         (0, SAME, DIFFERENT))

    def test_too_little_to_tell(self):
        # Two reference runs don't show what a load varies by.
        result = compare([video(0), video(1)], [video(0, -30), video(1, -30)], NAMES)
        self.assertEqual({row["verdict"] for row in result["loads"].values()}, {UNKNOWN})
        self.assertEqual((result["total"]["verdict"], result["lean"]["verdict"], result["verdict"]),
                         (UNKNOWN, None, UNKNOWN))
        self.assertIn("Under 3 reference runs", render(result))

        # A load that one run lacks is compared in the other pairs, and left out of the sums.
        reference = [video(run) for run in range(5)]
        candidate = [video(run, skip=NAMES[:1] if run == 1 else ()) for run in range(5)]
        result = compare(reference, candidate, NAMES)
        self.assertEqual((len(result["loads"][NAMES[0]]["differences"]), result["total"]["loads"]), (4, 16))
        self.assertEqual(result["verdict"], SAME)
        # One that too few reference runs have can't be told, and the rest still can.
        reference = [video(run, skip=NAMES[:1] if run < 3 else ()) for run in range(5)]
        result = compare(reference, [video(run) for run in range(5)], NAMES)
        self.assertEqual((result["loads"][NAMES[0]]["verdict"], result["loads"][NAMES[1]]["verdict"]),
                         (UNKNOWN, SAME))
        self.assertEqual(result["verdict"], SAME)
        # Nothing to pair with.
        self.assertEqual(judge([100, 101, 102], [None, None], 1)["verdict"], UNKNOWN)
        self.assertEqual(judge([None, None, None], [100, 100, 100], 1)["band"], None)

    def test_only_the_reference_says_what_could_be_seen(self):
        result = compare([video(run) for run in range(5)], [], NAMES)
        self.assertEqual((result["pairs"], result["verdict"], result["total"]["band"]), (0, UNKNOWN, 5))
        text = render(result)
        self.assertIn("| Load 1 | 97-103 |  |  | 7 |  | can't tell |", text)
        self.assertIn("runs differ by 5 frames (0.1 s)", text)
        self.assertNotIn("**Verdict", text)
        with self.assertRaises(ValueError):
            compare([], [video(0)], NAMES)

    def test_music_and_the_way_of_measuring_have_to_match(self):
        with self.assertRaisesRegex(ValueError, "music"):
            compare([video(0), video(1), video(2)], [video(0, music=True)], NAMES)
        # Both with music on compare.
        on = [video(run, music=True) for run in range(5)]
        result = compare(on, on, NAMES)
        self.assertEqual((result["music"], result["verdict"]), (True, SAME))
        # A recording's load ends where the game says so, and a video's where the prompt shows.
        result = compare([video(run) for run in range(5)], [recording(run) for run in range(5)], NAMES)
        self.assertEqual({row["verdict"] for row in result["loads"].values()}, {UNKNOWN})
        self.assertEqual((result["verdict"], result["sources"]), (UNKNOWN, ["recording", "video"]))
        self.assertIn("can't be compared", render(result))

    def test_recordings_add_rooms_and_dvd_requests_where_they_have_them(self):
        rooms = [(0, 2, 40), (2, 4, 55)]
        reference = [recording(run, 120, [(a, b, frames + n) for a, b, frames in rooms])
                     for run, n in enumerate(ROOM_NOISE)]
        candidate = [recording(run, 118, [(0, 2, 40 + n), (2, 4, 30 + n), (4, 6, 50)])
                     for run, n in enumerate(ROOM_NOISE)]
        result = compare(reference, candidate, NAMES)
        # Nothing is off by a frame for being filmed.
        self.assertEqual((result["loads"][NAMES[0]]["band"], result["verdict"]), (6, SAME))
        # Only the rooms that both went through, and a faster one shows.
        self.assertEqual(list(result["rooms"]), [(0, 2), (2, 4)])
        self.assertEqual([row["verdict"] for row in result["rooms"].values()], [SAME, FASTER])
        self.assertEqual(result["requests"][NAMES[0]], ((120, 118), (120 * 2048, 118 * 2048)))
        text = render(result)
        self.assertIn("| 2 to 4 | 52-58 | 27-33 | -25 | 6 | 5 of 5 | faster |", text)
        self.assertIn(f"| Load 1 | 120 | 118 | {120 * 2048} | {118 * 2048} |", text)

        # Older recordings, or only one side's, have no counts to compare.
        result = compare(reference, [recording(run) for run in range(5)], NAMES)
        self.assertEqual(result["requests"], {})
        self.assertIn("No DVD request counts", render(result))

    def test_sign_test(self):
        self.assertEqual(sign_test(0, 0), 1)
        self.assertEqual(sign_test(8, 9), 1)
        self.assertAlmostEqual(sign_test(17, 0), 2 / 2 ** 17)
        self.assertAlmostEqual(sign_test(1, 5), 14 / 64)
        self.assertLess(sign_test(4, 13), 0.05)
        self.assertGreater(sign_test(5, 12), 0.05)


if __name__ == "__main__":
    unittest.main()
