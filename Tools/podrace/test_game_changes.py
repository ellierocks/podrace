# SPDX-License-Identifier: GPL-2.0-or-later
"""The check has to refuse what it's there for: Nocuts Noships as it was while it sped up status screens."""
import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("check_game_changes", HERE / "check-game-changes.py")
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


def refused(found, lines=None):
    return "\n".join(check.problems(found, {key: 1 for key in found} if lines is None else lines))


class GameChanges(unittest.TestCase):
    def test_what_ships_is_listed(self):
        text = (check.ROOT / "game-changes.txt").read_text(encoding="utf-8")
        self.assertEqual(refused(check.changes(), check.listed(text)), "")

    def test_gamecube_4_0_is_refused_even_if_listed(self):
        words = (check.ROOT / "podrace/src/testdata/nocuts-4.0.txt").read_text(encoding="utf-8").split("\n")
        places = check.code_places([line for line in words if line])
        why = refused([("gc", "Nocuts Noships", f"{place:#x}") for place in places])
        for place in ("0x800da63c", "0x800dbbd8"):
            self.assertIn(place, why)
        self.assertNotIn("0x800df180", why)

    def test_pc_2_1_is_refused_even_if_listed(self):
        code = (check.ROOT / "pc/mods/nocuts-noships/mod.c").read_text(encoding="utf-8")
        now, before = check.mod_places(code), check.mod_places(code.replace("NOCUTS_VERSION < 22", "1"))
        self.assertEqual(refused([("pc", "nocuts-noships", f"{place:#x}") for place in now]), "")
        why = refused([("pc", "nocuts-noships", f"{place:#x}") for place in before])
        self.assertIn("0x492e0a", why)
        self.assertIn("0x493c37", why)

    def test_a_new_place_or_an_edited_code_needs_a_line(self):
        self.assertIn("Ask Ellie", refused([("pc", "room-retry", "0x401000")], {}))
        self.assertIn("nothing changes any more", refused([], {("pc", "room-retry", "0x401000"): 3}))
        with self.assertRaises(check.Wrong):
            check.listed("pc | room-retry | 0x401000 |")

    def test_it_stops_at_what_it_cannot_read(self):
        for code in ("MOD_BYTES(PLACE, (0x74), (0x75))", "{.kind = 1, .address = 0x401000}"):
            with self.assertRaises(check.Wrong):
                check.mod_places(code)
        with self.assertRaises(check.Wrong):
            check.code_places(["48000000 80001234"])


if __name__ == "__main__":
    unittest.main()
