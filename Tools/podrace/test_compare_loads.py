# SPDX-License-Identifier: GPL-2.0-or-later
import unittest

from compare_loads import (DIFFERENT, FASTER, NO_FASTER, SAME, SLOWER, UNKNOWN, compare, judge, placed, render,
                           sign_test)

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


def recording(run, reads=None, rooms=(), shift=0, work=()):
    """A run timed from its recording, with the DVD counts if `reads` is given. `work`: (boot, DVD
    requests, frames) of each time its disc queue was busy besides."""
    loads = times(run, shift)
    rows = []
    for name in NAMES:
        row = {"kind": "opening", "status": name, "music": False, "frames": loads[name][0] - 1,
               "level": 0, "target": 255}
        if reads is not None:
            row |= {"reads": reads, "requested_bytes": reads * 2048}
        rows.append(row)
    rows += [{"kind": "request", "status": "cleared", "level": level, "target": target, "frames": frames,
              "music": False} for level, target, frames in rooms]
    rows += [{"kind": "queue", "status": "idle", "boot": boot, "level": 123, "target": 255, "frames": frames,
              "music": False, "reads": count, "requested_bytes": count * 4096} for boot, count, frames in work]
    return {"podrace": False, "music": False, "transitions": rows, "loads": loads}


class CompareLoads(unittest.TestCase):
    def test_the_same_thing_twice_is_the_same(self):
        reference, candidate = [video(run) for run in range(5)], [video(run) for run in range(5, 10)]
        # As they are, the middle of each side is compared. More of one than of the other is fine.
        result = compare(reference, candidate[:2], NAMES)
        first = result["loads"][NAMES[0]]
        self.assertEqual((first["reference"], first["candidate"], first["difference"], first["differences"]),
                         ([97, 100, 103, 99, 102], [98, 101], -0.5, []))
        self.assertEqual((result["verdict"], result["lean"], result["paired"]), (SAME, None, False))
        self.assertIn("| Load | Reference | Candidate | Difference | Reference varies by |", render(result))
        self.assertNotIn("pairs", render(result))

        # Made in turns on one Wii, each pair's difference counts instead.
        result = compare(reference, candidate, NAMES, paired=True)
        self.assertEqual({row["verdict"] for row in result["loads"].values()}, {SAME})
        # A load varies by 6 and a video is good to 1.
        first = result["loads"][NAMES[0]]
        self.assertEqual((first["band"], first["differences"], first["difference"]), (7, [1, 1, -6, 1, 1], 1))
        sums = [total(run) for run in range(5)]
        self.assertEqual((result["total"]["band"], result["total"]["loads"], result["total"]["verdict"]),
                         (max(sums) - min(sums), 17, SAME))
        self.assertEqual((result["verdict"], result["paired"], result["sources"]), (SAME, True, ["video"]))
        text = render(result, "Disc Channel", "Swiss")
        self.assertIn("5 Disc Channel runs and 5 Swiss runs, in pairs, music off, from video.", text)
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
        reference, candidate = [video(run) for run in range(6)], [video(run, less) for run in range(6)]
        result = compare(reference, candidate, NAMES, paired=True)
        self.assertEqual((result["total"]["difference"], result["total"]["verdict"]), (-2, SAME))
        lean = result["lean"]
        self.assertEqual((lean["faster"], lean["slower"], lean["chance"], lean["verdict"]), (6, 0, 2 / 64, FASTER))
        self.assertEqual(result["verdict"], FASTER)
        self.assertIn("faster in 6 pairs and slower in 0. That is unlikely by chance (0.031)", render(result))
        # Runs that weren't made in pairs have no pairs to agree.
        self.assertEqual(compare(reference, candidate, NAMES)["verdict"], SAME)
        # Five pairs could all go one way by chance too often.
        result = compare(reference[:5], candidate[:5], NAMES, paired=True)
        self.assertEqual((result["lean"]["verdict"], result["verdict"]), (None, SAME))
        # As could six that don't agree.
        mixed = [video(run, less if run else {NAMES[2]: 1}) for run in range(6)]
        result = compare(reference, mixed, NAMES, paired=True)
        self.assertEqual((result["lean"]["faster"], result["lean"]["slower"], result["verdict"]), (5, 1, SAME))

    def test_one_load_that_differs_counts_and_one_odd_run_does_not(self):
        reference = [video(run) for run in range(5)]
        # One run in which one load took a second longer.
        odd = [video(run) for run in range(5)]
        odd[2]["loads"][NAMES[5]][0] += 60
        for paired, difference in ((False, 1), (True, 0)):
            result = compare(reference, odd, NAMES, paired=paired)
            row = result["loads"][NAMES[5]]
            # It moves the middle of five by a frame at most.
            self.assertEqual((row["verdict"], row["outside"], row["difference"]), (SAME, 1, difference))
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
        for paired in (False, True):
            result = compare([video(0), video(1)], [video(0, -30), video(1, -30)], NAMES, paired=paired)
            self.assertEqual({row["verdict"] for row in result["loads"].values()}, {UNKNOWN})
            self.assertEqual((result["total"]["verdict"], result["verdict"]), (UNKNOWN, UNKNOWN))
        self.assertIn("Under 3 reference runs", render(result))

        # A load that one run lacks is compared in the other pairs, and left out of the sums.
        reference = [video(run) for run in range(5)]
        candidate = [video(run, skip=NAMES[:1] if run == 1 else ()) for run in range(5)]
        result = compare(reference, candidate, NAMES, paired=True)
        self.assertEqual((len(result["loads"][NAMES[0]]["differences"]), result["total"]["loads"]), (4, 16))
        self.assertEqual(result["verdict"], SAME)
        # A run with only some of the loads is compared in those. Without a sum, the whole can't be told.
        result = compare(reference, [video(0, -20, skip=NAMES[2:])], NAMES)
        self.assertEqual([row["verdict"] for row in result["loads"].values()], [FASTER] * 2 + [UNKNOWN] * 15)
        self.assertEqual((result["total"]["loads"], result["total"]["verdict"], result["verdict"]),
                         (2, FASTER, FASTER))
        result = compare(reference, [video(0, skip=NAMES[2:])], NAMES)
        self.assertEqual((result["total"]["verdict"], result["verdict"]), (SAME, SAME))
        # One that too few reference runs have can't be told, and the rest still can.
        reference = [video(run, skip=NAMES[:1] if run < 3 else ()) for run in range(5)]
        result = compare(reference, [video(run) for run in range(5)], NAMES)
        self.assertEqual((result["loads"][NAMES[0]]["verdict"], result["loads"][NAMES[1]]["verdict"]),
                         (UNKNOWN, SAME))
        self.assertEqual(result["verdict"], SAME)
        # Nothing to pair with.
        self.assertEqual(judge([100, 101, 102], [None, None], 1, True)["verdict"], UNKNOWN)
        self.assertEqual(judge([100, 101, 102], [None, None], 1, False)["verdict"], UNKNOWN)
        self.assertEqual(judge([None, None, None], [100, 100, 100], 1, False)["band"], None)

    def test_only_the_reference_says_what_could_be_seen(self):
        result = compare([video(run) for run in range(5)], [], NAMES)
        self.assertEqual((result["verdict"], result["total"]["band"]), (UNKNOWN, 5))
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
        # A recording's load ends where the game says so, and a video's where the prompt shows. So they
        # can't be matched, and a recording slower than the videos says nothing.
        filmed = [video(run) for run in range(5)]
        for shift in (0, 30):
            result = compare(filmed, [recording(run, shift=shift) for run in range(5)], NAMES)
            self.assertEqual({row["verdict"] for row in result["loads"].values()}, {UNKNOWN})
            self.assertEqual((result["verdict"], result["sources"]), (NO_FASTER, ["recording", "video"]))
        self.assertIn("Of the 17 loads compared, none is under the fastest reference time.", render(result))
        self.assertIn("**Verdict: no faster.**", render(result))
        # But no load may be under the fastest time filmed, by more than the frame a video is good to.
        result = compare(filmed, [recording(0, shift={NAMES[3]: -6})], NAMES)
        self.assertEqual([row["verdict"] for row in result["loads"].values()].count(FASTER), 1)
        self.assertEqual((result["loads"][NAMES[3]]["verdict"], result["verdict"]), (FASTER, FASTER))
        self.assertIn("1 are under the fastest reference time: Load 4.", render(result))
        result = compare(filmed, [recording(0, shift={NAMES[3]: -2})], NAMES)  # 126 against 127 to 133
        self.assertEqual(result["verdict"], NO_FASTER)
        # Two videos don't show a fastest time, and no shared load leaves nothing to say.
        self.assertEqual(compare(filmed[:2], [recording(0, shift=-30)], NAMES)["verdict"], UNKNOWN)
        self.assertEqual(compare(filmed, [], NAMES)["verdict"], UNKNOWN)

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

    def test_recordings_compare_the_same_disc_work_start_by_start(self):
        # Three recordings that each start the game twice: the title screen's 500 requests take 50 to 53
        # frames, the Diner's 1000 take 170 to 175, and 60 requests are too few to time. A start takes 223
        # to 225 in all.
        usual = [(50, 175), (53, 170), (51, 173), (52, 172), (50, 174), (53, 171)]

        def starts(pairs, first=0):
            return [(boot, count, frames) for boot, (title, diner) in enumerate(pairs, first)
                    for count, frames in ((500, title), (1000, diner), (60, 5 + boot))]

        reference = [recording(run, 120, work=starts(usual[2 * run:2 * run + 2])) for run in range(3)]
        result = compare(reference, [recording(3, 120, work=starts([(51, 173)]))], NAMES)
        self.assertEqual(list(result["work"]), [(123, 255, 500, 500 * 4096), (123, 255, 1000, 1000 * 4096)])
        title = result["work"][123, 255, 500, 500 * 4096]
        self.assertEqual((len(title["reference"]), title["band"], title["verdict"]), (6, 3, SAME))
        self.assertEqual((result["start"]["loads"], result["start"]["verdict"], result["verdict"]), (2, SAME, SAME))
        text = render(result)
        self.assertIn("| 123, -, 500, 2048000 | 50-53 | 51 | -0.5 | 3 | 0 of 1 | same |", text)
        self.assertIn("Over the 2 pieces with 5 reference times", text)

        # One piece that is faster counts, with every level load the same.
        result = compare(reference, [recording(3, 120, work=starts([(51, 160)]))], NAMES)
        self.assertEqual([row["verdict"] for row in result["work"].values()], [SAME, FASTER])
        self.assertEqual(result["verdict"], FASTER)
        # A little in each is within what one piece varies by and shows over the start.
        result = compare(reference, [recording(3, 120, work=starts([(50, 170), (50, 170)]))], NAMES)
        self.assertEqual([row["verdict"] for row in result["work"].values()], [SAME, SAME])
        self.assertEqual((result["start"]["candidate"], result["start"]["verdict"], result["verdict"]),
                         ([220, 220], FASTER, FASTER))
        # Other requests are other work, and a start that lacks a piece is left out of the sum.
        other = [(0, 500, 51), (0, 999, 100), (1, 500, 52), (1, 1000, 172)]
        result = compare(reference, [recording(3, 120, work=other)], NAMES)
        self.assertEqual((len(result["work"]), result["start"]["candidate"]), (2, [224]))
        # Without counts there is no saying which work is the same.
        result = compare(reference, [recording(3)], NAMES)
        self.assertEqual((result["work"], result["start"]), ({}, None))
        self.assertNotIn("Disc work", render(result))

    def test_a_few_pooled_times_take_more_than_one_outside_them(self):
        ours = [100, 101, 102, 103, 104, 105]
        # Within them is the same. One time just outside them could be chance, so it says nothing.
        self.assertEqual([placed(ours, [v])["verdict"] for v in (100, 105, 99, 106)], [SAME, SAME, UNKNOWN, UNKNOWN])
        # Three that are all just outside are not chance (2 in 84), and two are (2 in 28).
        self.assertEqual(placed(ours, [99, 99.5, 99])["verdict"], FASTER)
        self.assertEqual(placed(ours, [106, 106])["verdict"], UNKNOWN)
        # One far out is a difference by itself: further than the reference times are apart.
        self.assertEqual([placed(ours, [v])["verdict"] for v in (94, 111, 95)], [FASTER, SLOWER, UNKNOWN])
        # Times on both sides, and too few reference times, say nothing.
        self.assertEqual(placed(ours, [90, 120, 120])["verdict"], UNKNOWN)
        self.assertEqual(placed(ours[:4], [50])["verdict"], UNKNOWN)
        # Reference times that are all alike still allow a frame.
        self.assertEqual([placed([190] * 5, [v])["verdict"] for v in (190, 191, 194)], [SAME, UNKNOWN, SLOWER])
        row = placed(ours, [99, 106])
        self.assertEqual((row["band"], row["outside"], row["difference"]), (5, 2, 0))
        self.assertEqual(placed([], [1])["band"], None)

    def test_sign_test(self):
        self.assertEqual(sign_test(0, 0), 1)
        self.assertEqual(sign_test(8, 9), 1)
        self.assertAlmostEqual(sign_test(17, 0), 2 / 2 ** 17)
        self.assertAlmostEqual(sign_test(1, 5), 14 / 64)
        self.assertLess(sign_test(4, 13), 0.05)
        self.assertGreater(sign_test(5, 12), 0.05)


if __name__ == "__main__":
    unittest.main()
