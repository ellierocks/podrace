#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Fails if a shipped mod or Gecko code changes a place in the game that Launcher/game-changes.txt doesn't list.

Nocuts Noships sped up every status screen for weeks, with its option for them off, and only its README said so.
Now whatever a mod or code changes needs a line that says what players notice, and Ellie's yes to that line. The
places in HANDS_OFF stay as they are in the stock game, whatever the list says.
"""
import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "Launcher"
# Status init, drawing and update. What follows a screen is the exit's, which Nocuts Noships may change.
HANDS_OFF = {
    "pc": ((0x48F2D0, 0x492BA0), (0x492C40, 0x493E30)),
    "gc": ((0x800D9BB8, 0x800DF0D0),),
}
CHANGE = re.compile(r"\bMOD_(?:BYTES|WORDS|CALL|WRAP|POINTER)\s*\(\s*([^,]*),")


class Wrong(Exception):
    pass


def mod_places(code):
    """The addresses that a mod's code changes, without what is only there for old replays."""
    code = re.sub(r"//[^\n]*|/\*.*?\*/", "", code, flags=re.S)
    code = re.sub(r"^#if NOCUTS_VERSION < \d+.*?^#endif", "", code, flags=re.S | re.M)
    places = []
    for argument in CHANGE.findall(code):
        if not re.fullmatch(r"0x[0-9a-fA-F]+", argument.strip()):
            raise Wrong(f"write the address of a change as a number, not {argument.strip()}")
        places.append(int(argument, 16))
    if re.search(r"\.kind\s*=", code):
        raise Wrong("use the MOD_ macros for changes, so that this check can read them")
    return places


def code_places(words):
    """The addresses in the game that a Gecko code writes to or hooks. What its own PowerPC code does isn't read."""
    places, at = [], 0
    while at < len(words):
        first, second = (int(w, 16) for w in words[at].split())
        kind, place = first >> 24 & 0xFE, first & 0x1FFFFFF | 0x80000000
        at += 1
        if kind in (0x00, 0x02, 0x04):
            places.append(place & ~3)
        elif kind == 0x06:
            places += range(place & ~3, place + second, 4)
            at += (second + 7) // 8
        elif kind in (0xC2, 0xC0):
            places += [place] if kind == 0xC2 else []
            at += second
        elif kind not in (0x20, 0x22, 0x24, 0x26, 0x28, 0x2A, 0x2C, 0x2E, 0xE0, 0xE2):
            raise Wrong(f"this check can't read {words[at - 1]}. Teach it that kind of line first")
    return places


def gecko_codes(ini):
    """Each code's name, without its version, and lines."""
    codes = {}
    for line in ini.splitlines():
        if line.startswith("$"):
            codes[name := re.sub(r" \d+(\.\d+)+$", "", line[1:].split(" [")[0].strip())] = []
        elif re.fullmatch(r"[0-9A-Fa-f]{8} [0-9A-Fa-f]{8}", line.strip()):
            codes[name].append(line.strip().upper())
    return codes


def changes(root=ROOT):
    """(version, mod or code, place) of everything that ships. A Gecko code also has the hash of its lines as a place."""
    found = []
    for game in ("pc", "gc"):
        for file in sorted((root / game / "mods").glob("*/mod.c")):
            try:
                found += [(game, file.parent.name, f"{place:#x}") for place in mod_places(file.read_text(encoding="utf-8"))]
            except Wrong as error:
                raise Wrong(f"{file}: {error}") from error
    for name, words in gecko_codes((root / "podrace/assets/codes.ini").read_text(encoding="utf-8")).items():
        try:
            places = [f"{place:#x}" for place in sorted(set(code_places(words)))]
        except Wrong as error:
            raise Wrong(f"The code {name}: {error}") from error
        found += [("gc", name, place) for place in places]
        found.append(("gc", name, "code-" + hashlib.sha256("\n".join(words).encode()).hexdigest()[:12]))
    return found


def listed(text):
    lines = {}
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = [part.strip() for part in line.split("|")]
        if len(parts) != 4 or not parts[3]:
            raise Wrong(f"game-changes.txt:{number} needs: version | mod or code | place | what players notice")
        lines[tuple(parts[:3])] = number
    return lines


def problems(found, lines):
    for game, name, place in found:
        at = int(place, 16) if place.startswith("0x") else None
        if at is not None and any(first <= at < end for first, end in HANDS_OFF[game]):
            yield f"{name} ({game}) changes the status screens at {place}. They stay as the stock game has them."
        elif (game, name, place) not in lines:
            yield (f"{game} | {name} | {place} isn't in Launcher/game-changes.txt. Ask Ellie about what players will "
                   "notice, then add a line that says it.")
    for key in lines.keys() - set(found):
        yield f"game-changes.txt:{lines[key]} lists {' | '.join(key)}, which nothing changes any more. Remove it."


def main():
    try:
        found = changes()
        wrong = list(problems(found, listed((ROOT / "game-changes.txt").read_text(encoding="utf-8"))))
    except Wrong as error:
        sys.exit(str(error))
    if wrong:
        sys.exit("\n".join(wrong))
    print(f"All {len(found)} changes to the game are listed")


if __name__ == "__main__":
    main()
