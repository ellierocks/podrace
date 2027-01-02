#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Check that a replay is one file: that watching, jumping, checking, exporting and combining leave nothing but recordings,
also if Podrace and its games are killed meanwhile, and that nothing of a recording is ever in another file on the way.

  check-replay-files.py RECORDING --disc DISC --emulator EMULATOR      a GameCube recording
  check-replay-files.py RECORDING --pc-game FOLDER --runner EXE        a PC one

It builds the launcher's tests and runs `watches_recordings_for_what_is_left` in folders of its own, with copies of the
recording. That is done twice, as the first time also makes what every game makes once, such as its settings and shaders.
Everything that is new after the second time has to be a recording. Then it does so once more and kills all of it in the
middle. All the while it looks for new files, also in the folder for temporary ones, every tenth of a second.

An emulator that nobody sees has a folder for its settings there as long as it runs (`emulator_folder` in game.rs). That may be
there, with nothing but settings in it.

EMULATOR is a dolphin-emu-nogui with Data/Sys beside it. It is run without a window or sound. Takes a few minutes.
"""
import argparse
import json
import os
import pathlib
import shutil
import signal
import subprocess
import sys
import tempfile
import time

LAUNCHER = pathlib.Path(__file__).resolve().parents[2] / "Launcher"
CACHE = pathlib.Path.home() / ".cache/podrace"
RECORDINGS = (".podrace", ".podrace-pc", ".podrace-run")
# What files of states and moments began with when there were such files, and what recordings do.
MAGIC = (b"PRSC", b"PODRSEEK", b"PODRPC", b"PODR")
SETTINGS_FOLDER = "podrace-emulator-"
# An emulator's settings, which are a few kilobytes each.
MOST_SETTINGS = 200 << 10


def build():
    out = subprocess.run(["cargo", "test", "-p", "podrace", "--no-run", "--message-format=json"], cwd=LAUNCHER, check=True,
                         stdout=subprocess.PIPE, text=True).stdout
    built = [json.loads(line) for line in out.splitlines() if line.startswith("{")]
    return next(b["executable"] for b in built if b.get("executable") and b["profile"]["test"] and b["target"]["name"] == "podrace")


def files(root):
    """{path: size} of everything in there."""
    found = {}
    for folder, _, names in os.walk(root):
        for name in names:
            path = pathlib.Path(folder, name)
            try:
                found[path] = path.lstat().st_size
            except FileNotFoundError:
                pass
    return found


def settings_folder(path):
    return next((part for part in path.parts if part.startswith(SETTINGS_FOLDER)), None)


class Watch:
    """Runs it once, and keeps what every file that was there meanwhile began with."""

    def __init__(self, args, root, test, crash=False):
        self.seen, self.faults = {}, []
        number = len(list(root.parent.glob("log-*"))) + 1
        # Another name each time, as a player can't import the same one twice.
        mine = root.parent / f"run-{number}{args.recording.suffix}"
        shutil.copy(args.recording, mine)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("ORCA_", "YG_", "PODRACE_"))}
        for kind in ("DATA", "CONFIG", "CACHE", "STATE"):
            env[f"XDG_{kind}_HOME"] = str(root / "xdg" / kind.lower())
        env |= {"TMPDIR": str(root / "tmp"), "HOME": str(root / "home"), "PODRACE_TEST_LEFT": str(mine),
                "PODRACE_TEST_LEFT_DATA": str(root / "podrace")}
        if args.disc:
            env |= {"PODRACE_TEST_DISC": str(args.disc), "PODRACE_EMU": str(root / "emulator")}
        else:
            env |= {"PODRACE_TEST_PC_GAME": str(args.pc_game), "PODRACE_PC_RUNNER": str(args.runner)}
        if crash:
            env["PODRACE_TEST_LEFT_CRASH"] = "1"
        before = files(root)
        log = root.parent / f"log-{number}.txt"
        with log.open("wb") as out:
            self.child = subprocess.Popen([test, "watches_recordings_for_what_is_left", "--ignored", "--nocapture"], env=env,
                                          cwd=root, stdout=out, stderr=out, start_new_session=True)
            while self.child.poll() is None:
                self.look(root, before)
                if crash and b"ready to be killed" in log.read_bytes():
                    # As when the computer goes off: none of them gets to do anything.
                    os.killpg(self.child.pid, signal.SIGKILL)
                    self.child.wait()
                    break
                time.sleep(0.1)
        said = log.read_text(errors="replace")
        if not crash and "\ndone\n" not in said:
            raise SystemExit(said[-3000:] + f"\nIt didn't get to its end: {log}")
        time.sleep(1)
        self.left = {path: size for path, size in files(root).items() if path not in before}

    def look(self, root, before):
        folders = {}
        for path, size in files(root).items():
            if folder := settings_folder(path):
                folders[folder] = folders.get(folder, 0) + size
            if path in before or path in self.seen and self.seen[path] >= 4:
                continue
            try:
                with path.open("rb") as file:
                    start = file.read(8)
            except OSError:
                continue
            self.seen[path] = len(start)
            if start.startswith(MAGIC) and path.suffix not in RECORDINGS:
                self.faults.append(f"{path.relative_to(root)} was there for a while, and begins with {start!r}")
        for folder, size in folders.items():
            fault = f"{folder} had more than {MOST_SETTINGS >> 10} KB in it"
            if size > MOST_SETTINGS and fault not in self.faults:
                self.faults.append(fault)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("recording", type=pathlib.Path)
    parser.add_argument("--disc", type=pathlib.Path)
    parser.add_argument("--emulator", type=pathlib.Path)
    parser.add_argument("--pc-game", type=pathlib.Path)
    parser.add_argument("--runner", type=pathlib.Path)
    args = parser.parse_args()
    for name, value in list(vars(args).items()):
        setattr(args, name, value and value.resolve())
    if bool(args.disc and args.emulator) == bool(args.pc_game and args.runner):
        parser.error("give --disc and --emulator, or --pc-game and --runner")
    test = build()
    CACHE.mkdir(parents=True, exist_ok=True)
    temp = pathlib.Path(tempfile.mkdtemp(prefix="replay-files-", dir=CACHE))
    root = temp / "all"
    for folder in ("tmp", "home", "podrace", "xdg"):
        (root / folder).mkdir(parents=True)
    if args.emulator:
        quiet = "-p headless -v Null -C 'Dolphin.DSP.Backend=No Audio Output'"
        (root / "emulator").write_text(f"#!/bin/sh\nexec '{args.emulator}' \"$@\" {quiet}\n")
        (root / "emulator").chmod(0o755)
    faults = []
    once, twice = Watch(args, root, test), Watch(args, root, test)
    killed = Watch(args, root, test, crash=True)
    for what, run in (("the first viewing", once), ("the second viewing", twice), ("a crash", killed)):
        faults += [f"{what}: {fault}" for fault in run.faults]
        others = {path: size for path, size in run.left.items() if path.suffix not in RECORDINGS}
        mine = {path: size for path, size in run.left.items() if path.suffix in RECORDINGS}
        print(f"{what} left {len(mine)} recordings:", *(f"{p.name} {size >> 10} KB" for p, size in mine.items()))
        print(f"  {len(others)} other files, {sum(others.values()) >> 10} KB")
        for path, size in others.items():
            # The launcher keeps the logs of the last few games, whatever was played.
            log = path.parent.name == "Logs" and path.suffix == ".log" and size < 200 << 10
            settings = log or run is killed and settings_folder(path)
            if run is once:
                print(f"    {path.relative_to(root)} {size >> 10} KB")
            elif not settings:
                faults.append(f"{what} left {path.relative_to(root)}, {size} bytes")
    Watch(args, root, test)
    still = [path for path in files(root) if settings_folder(path)]
    faults += [f"the next start left {path}" for path in still]
    if faults:
        print(*faults, sep="\n")
        raise SystemExit(f"{len(faults)} faults, in {temp}")
    shutil.rmtree(temp)
    print("nothing but recordings is left")


if __name__ == "__main__":
    main()
