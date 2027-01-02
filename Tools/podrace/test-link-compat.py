#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Play rooms between the last release and a new build, to see whether both players would have to update.

    Tools/podrace/test-link-compat.py gc
    Tools/podrace/test-link-compat.py pc --previous podrace-v1.2.3 --new FOLDER

The games are the Linux packages': --previous is a release's tag (the newest by default), and --new an unpacked
package (main's build by default, from GitHub). Each of the two hosts once. Both players press scripted pads over
a connection that is late enough for rollbacks, and every checksum of the two games has to be the same:

- GameCube: into the Diner with both at random there, and the loads into three levels with both at random in each.
  Each version then plays the recording of a room as the launcher does, without the test settings that drive the
  pads. Takes about six minutes, as rooms run at the game's speed.
- PC: the tour, and rooms of every episode with their opponents fought (the "versions" set of Launcher/pc/checks.py).

Exits with 0 if they stayed the same, 1 if the games differed, and 3 if a room didn't get to its end, which says
nothing either way. publish-beta.sh runs it for the games that check-link-compat.sh names. Logs stay in
~/.cache/podrace-link-compat. It needs the disc for the GameCube and a copy of the PC game that is only for tests,
where verify-release.sh looks for them too ($PODRACE_VERIFY_DISC, $PODRACE_VERIFY_PC_GAME). No sound, no window.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
import zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

TOOLS = Path(__file__).resolve().parent
ROOT = TOOLS.parents[1]
REPO = "ellierocks/podrace"
KEEP = Path(os.getenv("PODRACE_LINK_COMPAT_DIR") or Path.home() / ".cache/podrace-link-compat")
DISC = Path(os.getenv("PODRACE_VERIFY_DISC") or Path.home() / "roms/gc/LEGO Star Wars - The Video Game (USA).rvz")
PC_GAME = Path(os.getenv("PODRACE_VERIFY_PC_GAME") or Path.home() / ".cache/podrace/verify/games/pc")
SAME, DIFFERENT, UNKNOWN = 0, 1, 3
# What a room says when the two games' memory or repairs weren't the same. Anything else that ends one is a fault.
GC_DIFFERS = re.compile(r"Unexpected RAM checksum differences|Unexpected repair")
PC_DIFFERS = re.compile(r"Game state diverged|PC desync|Part of the level drifted")


class Unknown(Exception):
    """The rooms couldn't say."""


def command(*argv):
    done = subprocess.run(argv, cwd=ROOT, capture_output=True, text=True)
    if done.returncode:
        raise Unknown(f"{' '.join(map(str, argv[:3]))}: {done.stderr.strip() or 'failed'}")
    return done.stdout.strip()


def digest(game, ref):
    return command(TOOLS / "check-link-compat.sh", "--digest", game, ref)


def unpack(files, to):
    """The package in a folder of downloads, unpacked, with the files that run marked so."""
    archive = next((f for f in files.glob("podrace-*-linux-x64.zip")), None)
    if not archive:
        raise Unknown(f"no Linux package in {files}")
    shutil.rmtree(to, ignore_errors=True)
    with zipfile.ZipFile(archive) as packed:
        packed.extractall(to)
        for info in packed.infolist():
            if info.external_attr >> 16 & 0o111:
                (to / info.filename).chmod(0o755)
    return to / "podrace"


def released(tag):
    checked = Path.home() / ".cache/podrace/verify" / tag / "linux/podrace"  # verify-release.sh's
    if (checked / "podrace-emu").is_file():
        return checked
    folder = KEEP / tag
    if not (folder / "unpacked/podrace/podrace-emu").is_file():
        shutil.rmtree(folder, ignore_errors=True)
        command("gh", "release", "download", tag, "-R", REPO, "-p", "podrace-*-linux-x64.zip", "-D", folder)
        unpack(folder, folder / "unpacked")
    return folder / "unpacked/podrace"


def built(game):
    """main's package with the same co-op files as main, waiting for a build that is still going."""
    command("git", "fetch", "-q", "origin", "main")
    want = digest(game, "origin/main")
    listed = f"repos/{REPO}/actions/workflows/podrace-release.yml/runs?branch=main&event=push&per_page=30"
    while True:
        going = False
        for line in command("gh", "api", listed, "--jq", r'.workflow_runs[] | "\(.id) \(.head_sha) \(.status)"').splitlines():
            run, sha, status = line.split()
            if subprocess.run(["git", "merge-base", "--is-ancestor", sha, "origin/main"], cwd=ROOT,
                              capture_output=True).returncode or digest(game, sha) != want:
                continue
            names = command("gh", "api", f"repos/{REPO}/actions/runs/{run}/artifacts?per_page=100", "--jq",
                            ".artifacts[] | select(.expired | not) | .name").splitlines()
            if "podrace-linux-x64" not in names:  # A change to docs builds nothing.
                going |= status != "completed"
                continue
            folder = KEEP / "main"
            if not (folder / run / "unpacked/podrace/podrace-emu").is_file():
                shutil.rmtree(folder, ignore_errors=True)
                command("gh", "run", "download", run, "-R", REPO, "-n", "podrace-linux-x64", "-D", folder / run)
                unpack(folder / run, folder / run / "unpacked")
            return folder / run / "unpacked/podrace"
        if not going:
            raise Unknown("no build of main has its co-op files: start the podrace-release workflow on main, or give --new")
        print("Waiting for main's build.", flush=True)
        time.sleep(30)


def gc_room(host, guest, script, frames, out):
    shutil.rmtree(out, ignore_errors=True)
    done = subprocess.run(
        [sys.executable, TOOLS / "rollback-benchmark.py", host / "podrace-emu", DISC, out,
         "--guest-dolphin", guest / "podrace-emu", "--input", ROOT / "Tools/orca/inputs" / script,
         "--frames", str(frames), "--timeout", str(frames / 60 * 2 + 60)], capture_output=True, text=True)
    if done.returncode:
        why = (done.stderr.strip().splitlines() or ["it said nothing"])[-1]
        return (DIFFERENT if GC_DIFFERS.search(why) else UNKNOWN), why
    found = json.loads(done.stdout)
    return SAME, f"{max(found['matching_checksums'], *found['live_checksums'])} checksums over {frames} frames"


def gc_replay(build, recording, out):
    """Plays a recording as the launcher does, with no YG_ setting: those also turn on code that players don't run."""
    env = {k: v for k, v in os.environ.items() if not k.startswith(("ORCA_", "YG_", "PODRACE_"))}
    homes = {f"XDG_{name}_HOME": str(out / name.lower()) for name in ("CONFIG", "CACHE", "DATA", "STATE")}
    env |= homes | {"ORCA_SESSION": "1", "ORCA_NO_LOCAL_INPUT": "1", "ORCA_LINK_REPLAY": str(recording)}
    shutil.rmtree(out, ignore_errors=True)
    for folder in homes.values():
        Path(folder).mkdir(parents=True)
    ended = None
    with (out / "log").open("w") as log:
        game = subprocess.Popen(
            [build / "podrace-emu", "-p", "headless", "-v", "Null", "-u", out / "user",
             "-C", "Dolphin.DSP.Backend=No Audio Output", "-C", "Dolphin.General.UseDiscordPresence=False", "-e", DISC],
            env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True, errors="replace")
        # Killed in any case, so reading its output ends.
        late = subprocess.Popen(["sh", "-c", f"sleep 300; kill -9 {game.pid}"], start_new_session=True)
        try:
            for line in game.stdout:
                log.write(line)
                if line.startswith("lk ") and '"ended"' in line:
                    ended = json.loads(line[3:]).get("detail", "")
                    break
        finally:
            os.killpg(late.pid, 15)
            late.wait()
            game.kill()
            game.wait()
    if ended is None:
        return UNKNOWN, "the recording didn't play to its end"
    return (DIFFERENT if "mismatch" in ended or "no longer" in ended else SAME), ended


def gc(old, new, out):
    if not DISC.is_file():
        raise Unknown(f"no disc image at {DISC} (set PODRACE_VERIFY_DISC)")
    pairs = {"the release hosting": (old, new), "the new build hosting": (new, old)}

    def room(job):
        script, frames, who = job
        name = f"{script.removesuffix('.txt')}, {who}"
        return name, *gc_room(*pairs[who], script, frames, out / name.replace(", ", "-").replace(" ", "-"))

    def replay(job):
        who, build = job
        return f"the {who} playing a room's recording", *gc_replay(build, recording, out / f"replay-{who.replace(' ', '-')}")

    # Two at a time: four emulators fit in half of this computer, and a room goes at the game's speed anyway.
    with ThreadPoolExecutor(2) as pool:
        for script, frames in (("lsw1-diner-coop.txt", 4200), ("lsw1-story.txt", 12000)):
            yield from pool.map(room, [(script, frames, who) for who in pairs])
        recording = out / "lsw1-diner-coop-the-release-hosting/seat0.pads"
        if recording.is_file():
            yield from pool.map(replay, (("release", old), ("new build", new)))


def pc(old, new, out):
    if not (PC_GAME / "LegoStarwars.exe").is_file():
        raise Unknown(f"no copy of the PC game for tests in {PC_GAME} (set PODRACE_VERIFY_PC_GAME)")
    for who, host, guest in (("the release hosting", old, new), ("the new build hosting", new, old)):
        done = subprocess.run(
            [sys.executable, ROOT / "Launcher/pc/checks.py", PC_GAME / "LegoStarwars.exe", host, "versions",
             "--guest-build", guest],
            capture_output=True, text=True, env=dict(os.environ, PODRACE_CHECKS_DIR=str(out / who.replace(" ", "-"))))
        print(done.stdout, done.stderr, sep="", end="", flush=True)
        last = (done.stdout.strip().splitlines() or ["it said nothing"])[-1]
        yield f"the tour and rooms, {who}", (
            SAME if not done.returncode else DIFFERENT if PC_DIFFERS.search(done.stdout) else UNKNOWN), last


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("game", choices=("gc", "pc"))
    parser.add_argument("--previous", help="a release's tag, or an unpacked package")
    parser.add_argument("--new", type=Path, help="an unpacked package")
    parser.add_argument("--in-slot", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    try:
        previous = args.previous or command("git", "describe", "--tags", "--abbrev=0", "--match", "podrace-v*", "origin/main")
        old = Path(previous).resolve() if Path(previous).is_dir() else released(previous)
        new = args.new.resolve() if args.new else built(args.game)
        for build in (old, new):
            if not (build / ("podrace-emu" if args.game == "gc" else "podrace-pc.exe")).is_file():
                raise Unknown(f"{build} isn't an unpacked Linux package")
        # checks.py takes a slot itself, on a hidden desktop.
        if args.game == "gc" and not args.in_slot and shutil.which("heavy"):
            return subprocess.run(["heavy", sys.executable, Path(__file__).resolve(), "gc", "--previous", old,
                                   "--new", new, "--in-slot"]).returncode
        out = KEEP / f"rooms-{args.game}"
        shutil.rmtree(out, ignore_errors=True)
        out.mkdir(parents=True)
        print(f"{old} and {new}", flush=True)
        worst = SAME
        for name, result, what in (gc if args.game == "gc" else pc)(old, new, out):
            print(f"{ {SAME: 'same', DIFFERENT: 'DIFFERENT', UNKNOWN: 'NO ANSWER'}[result]}: {name}: {what}", flush=True)
            if result == DIFFERENT:
                print("The two can't play together, so the number has to go up.")
                return DIFFERENT
            worst = max(worst, result)
        print("The two stay the same in a room." if worst == SAME else f"Not every room got to its end. Logs: {out}")
        return worst
    except Unknown as why:
        print(why, file=sys.stderr)
        return UNKNOWN


if __name__ == "__main__":
    sys.exit(main())
