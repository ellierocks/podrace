# SPDX-License-Identifier: GPL-2.0-or-later
"""check-link-compat.sh keeps each game's number to that game, and only a room or a raise answers for a change."""
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
LIB = "Launcher/proto/src/lib.rs"
LIST = "Tools/podrace/link-compat-tested.txt"
GC = "Source/Core/Core/Rollback/Rollback.cpp"
GC_REPLAY = "Source/Core/Core/Rollback/LinkReplay.cpp"
PC = "Launcher/pc/rollback.c"
PC_VIDEO = "Launcher/pc/video.c"


class LinkCompat(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.git("init", "-q", "-b", "main")
        self.numbers(183, 183)
        for path in (GC, GC_REPLAY, PC, PC_VIDEO, "Launcher/podrace/src/game.rs", LIST):
            self.write(path, "before\n")
        self.release("podrace-v1.0.0")

    def git(self, *args):
        config = ("-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false",
                  "-c", "core.hooksPath=/dev/null")
        return subprocess.run(["git", *config, *args], cwd=self.root, check=True, capture_output=True, text=True).stdout

    def write(self, path, text):
        (self.root / path).parent.mkdir(parents=True, exist_ok=True)
        (self.root / path).write_text(text, encoding="utf-8")

    def numbers(self, gc, pc):
        self.write(LIB, f"pub const GC_LINK_COMPAT: u32 = {gc};\npub const PC_LINK_COMPAT: u32 = {pc};\n")

    def commit(self):
        self.git("add", "-A")
        self.git("commit", "-q", "--allow-empty", "-m", "change")

    def release(self, tag):
        self.commit()
        self.git("tag", tag)

    def run_check(self, *args):
        done = subprocess.run([HERE / "check-link-compat.sh", *args], cwd=self.root, capture_output=True, text=True)
        return done.returncode, done.stdout + done.stderr

    def untested(self):
        """The games that the check stops the release for."""
        self.commit()
        code, games = self.run_check("--untested")
        self.assertEqual(code, 0, games)
        self.assertEqual(self.run_check()[0], 1 if games else 0)
        return games.split()

    def list_as_tested(self, game, number):
        self.commit()
        code, digest = self.run_check("--digest", game)
        self.assertEqual(code, 0, digest)
        self.write(LIST, f"# A room.\n{game} {number} {digest}")

    def test_a_change_to_one_game_leaves_the_other_alone(self):
        self.write(GC, "after\n")
        self.assertEqual(self.untested(), ["gc"])
        self.numbers(184, 183)
        self.assertEqual(self.untested(), [])
        self.write(PC, "after\n")
        self.assertEqual(self.untested(), ["pc"])
        self.assertIn(PC, self.run_check()[1])
        # Raising the GameCube's again doesn't answer for the PC.
        self.numbers(185, 183)
        self.assertEqual(self.untested(), ["pc"])

    def test_replay_and_video_code_needs_a_room_but_no_raise(self):
        self.write(GC_REPLAY, "after\n")
        self.write(PC_VIDEO, "after\n")
        self.assertEqual(self.untested(), ["gc", "pc"])
        self.list_as_tested("gc", 183)
        self.assertEqual(self.untested(), ["pc"])
        self.list_as_tested("pc", 183)
        self.assertEqual(self.untested(), ["gc"])  # list_as_tested() keeps one line.

    def test_a_room_answers_for_exactly_what_it_ran(self):
        self.write(PC_VIDEO, "after\n")
        self.list_as_tested("pc", 183)
        self.assertEqual(self.untested(), [])
        self.write(PC, "after the room\n")
        self.assertEqual(self.untested(), ["pc"])
        # Nor does it for another number, or the other game.
        self.list_as_tested("pc", 182)
        self.assertEqual(self.untested(), ["pc"])
        self.list_as_tested("gc", 183)
        self.assertEqual(self.untested(), ["pc"])

    def test_what_no_room_runs_needs_nothing(self):
        for path in ("docs/a.md", "Launcher/podrace/src/ui/play.rs", "Launcher/pc/pair.py", "Launcher/pc/mods/a/a.c",
                     "Launcher/pc/input-test.c", "Tools/podrace/a.sh", "Source/Core/DolphinQt/a.cpp", "Launcher/gc/mods.py"):
            self.write(path, "new\n")
        self.assertEqual(self.untested(), [])
        self.write("Launcher/podrace/src/game.rs", "after\n")  # It sets up the emulator for a run.
        self.assertEqual(self.untested(), ["gc"])

    def test_a_removed_file_counts(self):
        (self.root / PC).unlink()
        self.assertEqual(self.untested(), ["pc"])

    def test_a_number_never_goes_down(self):
        self.numbers(183, 182)
        self.commit()
        code, said = self.run_check()
        self.assertEqual(code, 1)
        self.assertIn("went down", said)

    def test_the_one_number_of_releases_up_to_1_2_3_was_both_games(self):
        self.write(LIB, "pub const LINK_COMPAT: u32 = 183;\n")
        self.release("podrace-v1.2.3")
        self.numbers(183, 183)
        self.write(PC, "after\n")
        self.assertEqual(self.untested(), ["pc"])
        self.numbers(183, 184)
        self.assertEqual(self.untested(), [])


if __name__ == "__main__":
    unittest.main()
