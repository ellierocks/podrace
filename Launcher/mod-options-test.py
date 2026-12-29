#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Tests mod_options.py with the cases that the launcher's tests use too."""
import json
import unittest
from pathlib import Path

import mod_options

CASES = json.loads((Path(__file__).resolve().parent / "testdata/mod-options.json").read_text(encoding="utf-8"))
OPTIONS = CASES["options"]


class Options(unittest.TestCase):
    def test_layout(self):
        mod_options.check(OPTIONS)
        for game, order in (("gc", "big"), ("pc", "little")):
            self.assertEqual(mod_options.encode(OPTIONS, CASES["values"], order).hex(), CASES[game])
        self.assertEqual(mod_options.size(OPTIONS), len(CASES["gc"]) // 2)

    def test_refuses(self):
        for case in CASES["refused"]:
            with self.assertRaises(ValueError, msg=case["why"]):
                mod_options.check(case["options"])
        for options in ({}, [1], [[]], [{}], [{**OPTIONS[1], "id": "int"}]):
            with self.assertRaises(ValueError):
                mod_options.check(options)
        z = [{"id": "a", "name": "A", "type": "buttons", "default": "z"}]
        mod_options.check(z)
        with self.assertRaises(ValueError):
            mod_options.check(z, z=False)

    def test_set(self):
        mods = {"a": OPTIONS, "b": OPTIONS}
        self.assertEqual(mod_options.chosen(["on=off", "b:amount=-20", "b:label=x:y"], mods),
                         {"a": {"on": False}, "b": {"amount": -20, "label": "x:y"}})
        for wrong in ("on", "on=1", "none=1", "c:on=on", "amount=3", "amount=x", "size=mid", "press=", "label=four"):
            with self.assertRaises(ValueError, msg=wrong):
                mod_options.chosen([wrong], mods)

    def test_header(self):
        text = mod_options.header(OPTIONS)
        for part in ("enum { OPTION_SIZE_SMALL, OPTION_SIZE_LARGE };", "int last_one;", "char label[16];",
                     ".tint = 0xffd200,", ".press = 0x180,", ".size = OPTION_SIZE_SMALL,", "sizeof(ModOptions) == 40"):
            self.assertIn(part, text)
        self.assertEqual(mod_options.c_text('é1"?'), r'"\303\2511\042\077"')


if __name__ == "__main__":
    unittest.main()
