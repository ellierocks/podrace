#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Check the files of a published release, as players get them. Run it as Tools/podrace/verify-release.sh.

Everything is downloaded from the release into ~/.cache/podrace/verify/TAG and runs from there with its own home,
settings, saves and Wine prefix, without sound, on a hidden desktop in one heavy slot. Nothing is read from a
build in this checkout, apart from the tag's own pair.py, which drives the PC game.

The games themselves aren't in a release. The GameCube checks need the disc ($PODRACE_VERIFY_DISC, or
~/roms/gc/LEGO Star Wars - The Video Game (USA).rvz) and the PC ones a copy of the Japanese 1.0 game's folder that
is only for tests ($PODRACE_VERIFY_PC_GAME, or ~/.cache/podrace/verify/games/pc). A check that can't run here
says SKIP and why.

When no check fails, ~/.cache/podrace/verify/TAG.verified.json records the release's files, and
promote-release.sh promotes only what it names.
"""

import argparse
import ctypes
import hashlib
import json
import os
import re
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import threading
import time
import zipfile
from pathlib import Path

REPO = "ellierocks/podrace"
HERE = Path(__file__).resolve().parent
ROOT = Path.home() / ".cache/podrace/verify"
GAMING = Path(os.environ.get("HEAVY_GAMING") or f"{os.environ.get('XDG_RUNTIME_DIR') or '/tmp'}/gaming-mode/state")
DISC = Path(os.getenv("PODRACE_VERIFY_DISC") or Path.home() / "roms/gc/LEGO Star Wars - The Video Game (USA).rvz")
PC_GAME = Path(os.getenv("PODRACE_VERIFY_PC_GAME") or ROOT / "games/pc")
# Recordings from earlier versions to play instead of one made now: the first .podrace and .podrace-pc in here.
FIXTURES = Path(os.getenv("PODRACE_VERIFY_FIXTURES") or ROOT / "fixtures")
SETTINGS = {"name": "verify", "setup_gc": True, "setup_pc": True, "shortcuts_offered": True}
# What the launcher's own encoder for a computer without a video card gets (Launcher/podrace/src/video.rs).
COLOUR = "-color_range tv -colorspace bt709 -color_primaries bt709 -color_trc bt709".split()
ENCODER = "-c:v libx264 -preset superfast -crf 18 -g 120".split() + COLOUR
VIDEO_SIZE = (640, 480)
# A video has at least this many pictures, or the game sent next to nothing.
FEWEST_PICTURES = 60


class Skip(Exception):
    pass


class Fail(Exception):
    pass


results = []


def check(name, work):
    """Runs one check and prints its line. Returns what it made, or None if it didn't pass."""
    began = time.monotonic()
    made = None
    try:
        made = work()
        result, why = "PASS", made[0] if isinstance(made, tuple) else made
        made = made[1] if isinstance(made, tuple) else True
    except Skip as e:
        result, why = "SKIP", str(e)
    except Fail as e:
        result, why = "FAIL", str(e)
    except (OSError, subprocess.SubprocessError, ValueError, KeyError) as e:
        result, why = "FAIL", f"{type(e).__name__}: {e}"
    results.append({"name": name, "result": result, "reason": why, "seconds": round(time.monotonic() - began, 1)})
    print(f"{result}  {name:18} {why}  ({time.monotonic() - began:.0f} s)", flush=True)
    return made if result == "PASS" else None


def needs(made, what):
    if not made:
        raise Skip(f"{what} didn't pass")
    return made


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as file:
        while block := file.read(1 << 20):
            digest.update(block)
    return digest.hexdigest()


def gh(*args):
    return subprocess.run(["gh", *args, "-R", REPO], check=True, capture_output=True, text=True).stdout


def number(version):
    return tuple(int(part) for part in version.removeprefix("podrace-v").split("."))


def own_env(home, **more):
    """The environment of everything started here: a home of its own, X11 only, and no sound anyone hears."""
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("PODRACE_", "ORCA_", "YG_", "WINE", "XDG_CONFIG", "XDG_DATA", "XDG_CACHE", "XDG_STATE"))}
    # The launcher gets Proton where X11 is, and that is the Wine nearly every player has.
    env.pop("WAYLAND_DISPLAY", None)
    env.update(HOME=str(home), XDG_CONFIG_HOME=str(home / "config"), XDG_DATA_HOME=str(home / "data"),
               XDG_CACHE_HOME=str(home / "cache"), XDG_STATE_HOME=str(home / "state"),
               # Wine's SDL would take a plugged-in GameCube adapter from whoever is playing with it.
               SDL_JOYSTICK_HIDAPI="0", SDL_HIDAPI_LIBUSB="0", WINEDEBUG="-all",
               WINEDLLOVERRIDES="winemenubuilder.exe=d;mscoree,mshtml=;wineusb.sys=d")
    if SINK:
        env["PULSE_SINK"] = SINK
    env.update(more)
    return env


SINK = None


def silence():
    """An output that nobody hears for every program started here, as pair.py has for its games."""
    global SINK
    if not shutil.which("pactl") or subprocess.run(["pactl", "info"], capture_output=True).returncode:
        return None
    made = subprocess.run(["pactl", "load-module", "module-null-sink", "sink_name=podrace_verify"],
                          capture_output=True, text=True)
    if made.returncode:
        return None
    SINK = "podrace_verify"
    return made.stdout.strip()


def stop(process, how=signal.SIGTERM, wait=10):
    if process.poll() is None:
        try:
            os.killpg(process.pid, how)
        except ProcessLookupError:
            pass
        try:
            process.wait(wait)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()


def start(command, env, log, **more):
    return subprocess.Popen(command, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                            start_new_session=True, **more)


# Windows, which have nothing a program can read: found and closed over X11, and read from a picture.

def windows(title):
    if not shutil.which("xdotool") or not os.getenv("DISPLAY"):
        return []
    found = subprocess.run(["xdotool", "search", "--name", f"^{title}$"], capture_output=True, text=True)
    return [int(line) for line in found.stdout.split()]


def wait_for(what, seconds, ready, alive=None):
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        if got := ready():
            return got
        if alive is not None and alive.poll() is not None:
            raise Fail(f"it closed by itself (exit code {alive.returncode}) before {what}")
        time.sleep(0.5)
    raise Fail(f"no {what} after {seconds} s")


def close_window(window):
    """Asks a window to close as its close button does, so that the program ends the way it does for a player."""
    class Message(ctypes.Structure):
        _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
                    ("display", ctypes.c_void_p), ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong),
                    ("format", ctypes.c_int), ("data", ctypes.c_long * 5)]

    class Event(ctypes.Union):
        _fields_ = [("message", Message), ("pad", ctypes.c_long * 24)]

    x11 = ctypes.CDLL("libX11.so.6")
    x11.XOpenDisplay.restype = ctypes.c_void_p
    x11.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
    x11.XInternAtom.restype = ctypes.c_ulong
    x11.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
    x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
    display = x11.XOpenDisplay(None)
    if not display:
        raise Fail("no X11 display to close the window on")
    event = Event()
    event.message.type, event.message.window, event.message.format = 33, window, 32  # ClientMessage
    event.message.message_type = x11.XInternAtom(display, b"WM_PROTOCOLS", 0)
    event.message.data[0] = x11.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
    x11.XSendEvent(display, window, 0, 0, ctypes.byref(event))
    x11.XCloseDisplay(display)


def shown_version(window, shot):
    """The version in the launcher's sidebar, read from a picture of its window: `Podrace 1.2.0`."""
    if not shutil.which("tesseract") or not shutil.which("ffmpeg"):
        raise Skip("reading the window needs ffmpeg and tesseract on this computer")
    taken = subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "x11grab", "-window_id", str(window),
                            "-i", os.environ["DISPLAY"], "-frames:v", "1", shot], capture_output=True, text=True)
    if taken.returncode:
        return []
    text = subprocess.run(["tesseract", shot, "-"], capture_output=True, text=True).stdout
    # The small dots between the numbers are often lost, so only the digits are compared.
    return [re.sub(r"\D", "", found) for found in re.findall(r"Podrace\s+(\d[\d., ]*)", text)]


def window_says(window, version, what, shot):
    digits = re.sub(r"\D", "", version)
    seen = []
    for _ in range(15):
        seen = shown_version(window, shot)
        if digits in seen:
            return
        time.sleep(1)
    raise Fail(f"{what} doesn't show Podrace {version} (read: {', '.join(seen) or 'no version'}, from {shot})")


# A release's files.

def download(run, tag, names=None):
    """Downloads a release's files into a new folder and checks each against SHA256SUMS."""
    to = run.dir / "files" / tag
    to.mkdir(parents=True)
    patterns = [arg for name in names or () for arg in ("-p", name)]
    subprocess.run(["gh", "release", "download", tag, "-R", REPO, "-D", str(to), *patterns], check=True,
                   capture_output=True)
    sums = dict(reversed(line.split()) for line in (to / "SHA256SUMS").read_text().splitlines() if line.strip())
    for file in to.iterdir():
        if file.name != "SHA256SUMS" and sums.get(file.name) != sha256(file):
            raise Fail(f"{file.name} doesn't match its SHA-256 in {tag}'s SHA256SUMS")
    return to


def unpack(archive, to):
    """Unzips a package, with the programs' permissions, and gives its `podrace` folder."""
    with zipfile.ZipFile(archive) as packed:
        for member in packed.infolist():
            path = packed.extract(member, to)
            if mode := member.external_attr >> 16 & 0o777:
                os.chmod(path, mode)
    if not (to / "podrace").is_dir():
        raise Fail(f"{archive.name} has no podrace folder")
    return to / "podrace"


class Run:
    def __init__(self, tag):
        self.tag = tag
        self.version = tag.removeprefix("podrace-v")
        self.dir = ROOT / tag
        self.home = self.dir / "home"
        self.data = self.home / "data/podrace"
        self.linux = self.windows = self.wine = None

    def log(self, name):
        (self.dir / "logs").mkdir(exist_ok=True)
        return open(self.dir / "logs" / f"{name}.log", "wb")

    # The release.

    def packages(self):
        release = json.loads(gh("release", "view", self.tag, "--json", "assets,isPrerelease,isDraft"))
        if release["isDraft"]:
            raise Fail("it is a draft, which nobody can download")
        self.release = release
        files = download(self, self.tag)
        base = f"podrace-{self.version}"
        wanted = [f"{base}-{system}-x64{kind}" for system in ("linux", "windows") for kind in (".zip", "-update.zip")]
        wanted += [f"{base}-windows-x64.msi", "SHA256SUMS"]
        if missing := [name for name in wanted if not (files / name).is_file()]:
            raise Fail(f"it has no {', '.join(missing)}")
        self.assets = {}
        for asset in release["assets"]:
            digest = f"sha256:{sha256(files / asset['name'])}"
            if asset.get("digest") not in (None, digest):
                raise Fail(f"{asset['name']} was downloaded as something other than GitHub lists")
            self.assets[asset["name"]] = digest
        self.files = files
        self.linux = unpack(files / f"{base}-linux-x64.zip", self.dir / "linux")
        return f"{len(self.assets)} files match SHA256SUMS", True

    # The Linux package's launcher, and the Wine it gets.

    def start_launcher(self, folder, home, settings, log, **env):
        (home / "config/podrace").mkdir(parents=True, exist_ok=True)
        (home / "config/podrace/settings.json").write_text(json.dumps(settings))
        if windows("Podrace"):
            raise Fail("another Podrace window is open on this desktop")
        launcher = start([folder / "podrace"], own_env(home, **env), log, cwd=folder)
        return launcher, wait_for("window", 60, lambda: windows("Podrace"), launcher)[0]

    def close_launcher(self, launcher, window):
        close_window(window)
        try:
            launcher.wait(30)
        except subprocess.TimeoutExpired:
            stop(launcher)
            raise Fail("it didn't close when its window was closed") from None

    def linux_launcher(self):
        needs(self.linux, "the download")
        if not shutil.which("xdotool") or not os.getenv("DISPLAY"):
            raise Skip("finding its window needs xdotool and an X11 display")
        # As a newer version than any, so that it never updates itself. With the PC game chosen, it gets its Wine.
        launcher, window = self.start_launcher(self.linux, self.home, SETTINGS | {"play_pc": True}, self.log("launcher"),
                                               PODRACE_UPDATE_TEST_FROM="99.0.0")
        self.launcher = launcher, window
        try:
            window_says(window, self.version, "its window", self.dir / "linux-launcher.png")
        except (Skip, Fail):
            self.close_launcher(launcher, window)
            self.launcher = None
            raise
        return f"it opens and shows Podrace {self.version}", True

    def pinned_wine(self):
        launcher, window = needs(getattr(self, "launcher", None), "the launcher")
        try:
            current = self.data / "wine/current"
            wait_for("Wine from the launcher", 240, lambda: (current / "bin/wine").is_file(), launcher)
        finally:
            self.close_launcher(launcher, window)
        self.wine = current.resolve()
        return f"the launcher got Proton {self.wine.name} and its runner starts in it", True

    # The GameCube game.

    def emulator(self, log, user, **env):
        if not DISC.is_file():
            raise Skip(f"no disc image at {DISC} (set PODRACE_VERIFY_DISC)")
        command = [self.linux / "podrace-emu", "-p", "headless", "-u", user, "-v", "Vulkan",
                   "-C", "Dolphin.DSP.Backend=No Audio Output", "-C", "Dolphin.General.UseDiscordPresence=False",
                   "-e", DISC]
        env = own_env(self.home, ORCA_SESSION="1", ORCA_NO_LOCAL_INPUT="1", PODRACE_LAUNCHER_CONFIG="1", **env)
        return subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log,
                                start_new_session=True, text=True, errors="replace")

    def gc_boot(self):
        """A solo run that nobody plays, recorded: it stands on the title screen."""
        needs(self.linux, "the download")
        recording = self.dir / "made.podrace"
        with self.log("gc-boot") as log:
            game = self.emulator(log, self.dir / "gc-user", ORCA_SOLO="1", ORCA_LINK_RECORD=str(recording))
            began, first = time.monotonic(), []

            def read():
                for line in game.stdout:
                    log.write(line.encode())
                    if "boot phase first-frame" in line:
                        first.append(time.monotonic() - began)
            reader = threading.Thread(target=read, daemon=True)
            reader.start()
            try:
                wait_for("first frame", 120, lambda: first, game)
                time.sleep(8)
            finally:
                stop(game, signal.SIGINT)
                reader.join(5)
        if not recording.is_file() or recording.read_bytes()[:4] != b"PODR":
            raise Fail("it drew a frame, but left no recording of the run")
        return f"first frame after {first[0]:.0f} s, and 8 s of a solo run recorded", recording

    def gc_replay(self, made):
        fixture = next(iter(sorted(FIXTURES.glob("*.podrace"))), None)
        replay = fixture or needs(made, "the recording")
        out = self.dir / "gc.mp4"
        env = replay_settings(replay, self.dir / "gc-codes.ini")
        with self.log("gc-replay") as log, Video(self.linux / "ffmpeg", out, log) as video:
            game = self.emulator(log, self.dir / "gc-replay-user", ORCA_LINK_REPLAY=str(replay),
                                 PODRACE_VIDEO=video.address, **env)
            ended = []

            def read():
                for line in game.stdout:
                    log.write(line.encode())
                    if line.startswith("lk ") and '"ended"' in line:
                        ended.append(json.loads(line[3:]).get("detail", ""))
            reader = threading.Thread(target=read, daemon=True)
            reader.start()
            try:
                wait_for("end of the replay", 150, lambda: ended or video.over() or game.poll() is not None)
            finally:
                stop(game, signal.SIGINT)
                reader.join(5)
            said = video.finish()
        which = f"{fixture.name} from {FIXTURES}" if fixture else "the recording made here"
        if not ended or "mismatch" in ended[-1] or "no longer" in ended[-1]:
            raise Fail(f"{which} didn't play to its end: {ended[-1] if ended else 'the emulator said nothing'}")
        self.gc_video = out, said
        return f"{which} played: {ended[-1]}", True

    def video(self, made, what):
        out, said = needs(made, f"{what} replay")
        if isinstance(said, Exception):
            raise Fail(str(said))
        return f"{probe(out)}, from {said} pictures the game sent", True

    # The PC game, in the Wine from the launcher.

    def pair(self, log, *args, **env):
        """The tag's own pair.py with the package's runner. It takes the Wine from XDG_DATA_HOME, as players get it."""
        tools = self.dir / "pair"
        if not tools.is_dir():
            tools.mkdir()
            files = ":(glob)Launcher/pc/pair*.py"  # Which ones it needs differs from release to release.
            archive = subprocess.run(["git", "-C", str(HERE.parent.parent), "archive", self.tag, files], capture_output=True)
            if archive.returncode:
                subprocess.run(["git", "-C", str(HERE.parent.parent), "fetch", "-q", "origin", f"refs/tags/{self.tag}:refs/tags/{self.tag}"],
                               check=True, capture_output=True)
                archive = subprocess.run(["git", "-C", str(HERE.parent.parent), "archive", self.tag, files], capture_output=True, check=True)
            subprocess.run(["tar", "-x", "-C", str(tools), "--strip-components=2"], input=archive.stdout, check=True)
        command = [sys.executable, tools / "pair.py", PC_GAME / "LegoStarwars.exe", self.linux,
                   "--prefix", self.wine / "prefix", *args]
        games = start(command, own_env(self.home, **env), log, cwd=self.dir)
        try:
            return games.wait(400)
        finally:
            stop(games)

    def pc_ready(self):
        needs(self.wine, "the launcher's Wine")
        if not (PC_GAME / "LegoStarwars.exe").is_file() or not (PC_GAME / "lego_data").exists():
            raise Skip(f"no copy of the PC game for tests in {PC_GAME} (set PODRACE_VERIFY_PC_GAME)")
        if not os.getenv("DISPLAY"):
            raise Skip("the PC game needs an X11 display")

    def pc_record(self):
        self.pc_ready()
        recording = self.dir / "made.podrace-pc"
        with self.log("pc-record") as log:
            code = self.pair(log, "--solo", "--record", recording, "--frames", "900", "--timeout", "240")
        if code or not recording.is_file() or not recording.stat().st_size:
            raise Fail(f"a solo run of 15 s left no recording (pair.py's exit code {code}, logs/pc-record.log)")
        return f"the game starts in Proton {self.wine.name}, and 15 s of a solo run recorded", recording

    def pc_replay(self, made):
        self.pc_ready()
        fixture = next(iter(sorted(FIXTURES.glob("*.podrace-pc"))), None)
        replay = fixture or needs(made, "the recording")
        out = self.dir / "pc.mp4"
        with self.log("pc-replay") as log, Video(self.linux / "ffmpeg", out, log) as video:
            code = self.pair(log, "--play", replay, "--timeout", "300", PODRACE_VIDEO=video.address)
            said = video.finish()
        which = f"{fixture.name} from {FIXTURES}" if fixture else "the recording made here"
        ended = re.findall(r"Replay ended: (.*)", (self.dir / "logs/pc-replay.log").read_text(errors="replace"))
        if code or not ended:
            raise Fail(f"{which} didn't play to its end (pair.py's exit code {code}, logs/pc-replay.log)")
        self.pc_video = out, said
        return f"{which} played in Proton {self.wine.name}: {ended[-1]}", True

    # The Windows package.

    def windows_package(self):
        needs(self.linux, "the download")
        folder = unpack(self.files / f"podrace-{self.version}-windows-x64.zip", self.dir / "windows")
        wanted = ["podrace.exe", "podrace-emu.exe", "podrace-dolphin.exe", "podrace-pc.exe", "podrace-pc.dll", "ffmpeg.exe",
                  "podrace-server.exe", "Sys", "emulator.sha256", "link-compat.txt", "link-compat-games.txt"]
        if missing := [name for name in wanted if not (folder / name).exists()]:
            raise Fail(f"it unpacks without {', '.join(missing)}")
        for line in (folder / "emulator.sha256").read_text().splitlines():
            digest, name = line.split(maxsplit=1)
            if sha256(folder / name.lstrip("*")) != digest:
                raise Fail(f"{name} isn't what emulator.sha256 lists")
        link = [", ".join((package / "link-compat-games.txt").read_text().splitlines()) for package in (folder, self.linux)]
        if link[0] != link[1]:
            raise Fail(f"its numbers for co-op are {link[0]} and the Linux package's {link[1]}: they couldn't play together")
        self.windows = folder
        return f"it unpacks whole, with the same numbers for co-op ({link[0]}) as the Linux package", True

    def windows_launcher(self):
        folder = needs(self.windows, "the Windows package")
        wine = needs(self.wine, "the launcher's Wine") / "bin/wine"
        if not shutil.which("xdotool") or not os.getenv("DISPLAY"):
            raise Skip("finding its window needs xdotool and an X11 display")
        env = own_env(self.home, WINEPREFIX=str(self.dir / "windows-prefix"), PODRACE_UPDATE_TEST_FROM="99.0.0")
        with self.log("windows-launcher") as log:
            launcher = start([wine, folder / "podrace.exe"], env, log, cwd=folder)
            try:
                window = wait_for("window", 180, lambda: windows("Podrace"), launcher)[0]
                window_says(window, self.version, f"its window in Proton {self.wine.name}", self.dir / "windows-launcher.png")
                close_window(window)
                wait_for("end", 30, lambda: launcher.poll() is not None)
            finally:
                stop(launcher)
                subprocess.run([self.wine / "bin/wineserver", "-k"], env=env, capture_output=True)
        return f"podrace.exe opens in Proton {self.wine.name} and shows Podrace {self.version}", True

    # An update from the stable release before.

    def update(self):
        needs(self.linux, "the download")
        if not shutil.which("xdotool") or not os.getenv("DISPLAY"):
            raise Skip("closing the launcher's window needs xdotool and an X11 display")
        listed = json.loads(gh("release", "list", "--limit", "60", "--exclude-drafts", "--json", "tagName,isPrerelease,isLatest"))
        listed = [r for r in listed if re.fullmatch(r"podrace-v\d+\.\d+\.\d+", r["tagName"])]
        mine = number(self.tag)
        before = max((r for r in listed if not r["isPrerelease"] and number(r["tagName"]) < mine),
                     key=lambda r: number(r["tagName"]), default=None)
        if not before:
            raise Skip("there is no stable release before it")
        # A launcher takes the Latest release, or with Beta releases on the newest of them all.
        newest = max(listed, key=lambda r: number(r["tagName"]))["tagName"]
        if any(r["isLatest"] and r["tagName"] == self.tag for r in listed):
            beta = False
        elif newest == self.tag:
            beta = True
        else:
            raise Skip(f"launchers are offered {newest} now, not {self.tag}, so its update can't be watched")
        old_version = before["tagName"].removeprefix("podrace-v")
        package = f"podrace-{old_version}-linux-x64.zip"
        files = download(self, before["tagName"], [package, "SHA256SUMS"])
        install = unpack(files / package, self.dir / "update")
        home = self.dir / "update-home"
        with self.log("update") as log:
            launcher, window = self.start_launcher(install, home, SETTINGS | {"beta_updates": beta}, log)
            try:
                staged = home / "data/podrace/Updates" / f"podrace-{self.version}"
                seen = []

                def ready():
                    # Downloaded, unpacked and compared with the emulator that is here: nothing changes any more.
                    now = sorted(str(p) for p in staged.parent.glob("*")) if staged.is_dir() else None
                    seen.append(now)
                    return now and not any(name.endswith(".zip") for name in now) and seen[-10:] == [now] * 10
                wait_for(f"download of {self.version}", 240, ready, launcher)
            except Fail:
                stop(launcher)
                raise
            self.close_launcher(launcher, window)
        different = [str(file.relative_to(self.linux)) for file in self.linux.rglob("*")
                     if file.is_file() and (not (install / file.relative_to(self.linux)).is_file()
                                            or sha256(file) != sha256(install / file.relative_to(self.linux)))]
        if different:
            raise Fail(f"after {old_version} updated itself, {len(different)} files aren't {self.version}'s: "
                       f"{', '.join(different[:5])}")
        return (f"{old_version}'s launcher downloaded {self.version} with Beta releases {'on' if beta else 'off'}, and "
                f"after closing every file is {self.version}'s"), True


def replay_settings(replay, codes_to):
    """What a .podrace says of how it was played, as the emulator has to be told (Tools/podrace/profile-replay.sh)."""
    data = replay.read_bytes()
    if data[:4] != b"PODR":
        raise Fail(f"{replay.name} isn't a .podrace recording")
    at, env = 8, {}
    while at + 5 <= len(data):
        tag, size = data[at], struct.unpack_from("<I", data, at + 1)[0]
        body = data[at + 5:at + 5 + size]
        if tag == 1:
            meta = json.loads(body)
            if meta.get("fast_loads"):
                env["PODRACE_FAST_LOADS"] = "1"
            if meta.get("dual_core"):
                env["YG_DUAL_CORE"] = "1"
        elif tag == 2 and body:
            codes_to.write_bytes(body)
            env["ORCA_LINK_GECKO"] = str(codes_to)
        elif tag == 3:
            break
        at += 5 + size
    return env


class Video:
    """Takes the pictures a game sends for a video (Launcher/podrace/src/video_stream.rs) and has the package's
    FFmpeg make a file of them, as the launcher does. The sound is left out."""

    def __init__(self, ffmpeg, out, log):
        self.ffmpeg, self.out, self.log = ffmpeg, out, log
        self.pictures, self.error, self.ended = 0, None, False
        self.server = socket.create_server(("127.0.0.1", 0))
        self.server.settimeout(1)
        self.address = f"{self.server.getsockname()[1]}:{VIDEO_SIZE[0]}x{VIDEO_SIZE[1]}"
        self.closing = False
        self.thread = threading.Thread(target=self.work, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.closing = True
        self.server.close()

    def over(self):
        return self.ended or self.error

    def work(self):
        try:
            while True:
                try:
                    game, _ = self.server.accept()
                    break
                except TimeoutError:
                    if self.closing:
                        return
            with game, game.makefile("rb") as stream:
                head = stream.read(24)
                if len(head) < 24 or head[:4] != b"PODV":
                    raise Fail("the game sent something other than a video")
                rate = struct.unpack_from("<II", head, 8)
                size = "x".join(map(str, VIDEO_SIZE))
                encoder = subprocess.Popen(
                    [self.ffmpeg, "-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo", "-pixel_format", "nv12",
                     *COLOUR, "-video_size", size, "-framerate", f"{rate[0]}/{rate[1]}", "-i", "pipe:0", *ENCODER,
                     "-f", "mp4", self.out], stdin=subprocess.PIPE, stdout=self.log, stderr=subprocess.STDOUT)
                try:
                    while len(record := stream.read(16)) == 16:
                        kind, how = record[0], record[1]
                        length = struct.unpack_from("<I", record, 4)[0]
                        payload = stream.read(length)
                        if len(payload) < length:
                            break
                        if kind == 3:
                            self.ended = True
                            break
                        if kind == 1 and how == 2:
                            if struct.unpack_from("<II", payload) != VIDEO_SIZE:
                                raise Fail("the game sent pictures of another size than it was asked for")
                            encoder.stdin.write(payload[8:])
                            self.pictures += 1
                finally:
                    encoder.stdin.close()
                    if encoder.wait(60):
                        raise Fail(f"the package's FFmpeg failed with exit code {encoder.returncode}")
        except (Fail, OSError, struct.error, subprocess.SubprocessError) as e:
            self.error = e if isinstance(e, Fail) else Fail(f"{type(e).__name__}: {e}")

    def finish(self):
        """How many pictures the file got, or why there is no file."""
        self.closing = True
        self.thread.join(90)
        if self.error:
            return self.error
        if self.pictures < FEWEST_PICTURES:
            return Fail(f"the game sent {self.pictures} pictures")
        return self.pictures


def probe(video):
    if not shutil.which("ffprobe"):
        raise Skip("no ffprobe on this computer to check the file with")
    said = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-count_frames", "-show_entries",
                           "stream=codec_name,width,height,nb_read_frames:format=duration", "-of", "json", video],
                          capture_output=True, text=True)
    if said.returncode:
        raise Fail(f"ffprobe refuses {video.name}: {said.stderr.strip()[:200]}")
    read = json.loads(said.stdout)
    stream, seconds = read["streams"][0], float(read["format"]["duration"])
    if int(stream["nb_read_frames"]) < FEWEST_PICTURES or (stream["width"], stream["height"]) != VIDEO_SIZE:
        raise Fail(f"ffprobe reads {stream['nb_read_frames']} pictures of {stream['width']}x{stream['height']} in {video.name}")
    return f"ffprobe reads {seconds:.1f} s of {stream['codec_name']} in {video.name}"


def verify(tag):
    began = time.monotonic()
    run = Run(tag)
    if run.dir.exists():
        shutil.rmtree(run.dir)
    run.dir.mkdir(parents=True)
    stamp = ROOT / f"{tag}.verified.json"
    stamp.unlink(missing_ok=True)
    sink = silence()
    try:
        check("packages", run.packages)
        check("linux-launcher", run.linux_launcher)
        check("pinned-wine", run.pinned_wine)
        made = check("gc-boot", run.gc_boot)
        check("gc-replay", lambda: run.gc_replay(made))
        check("gc-video", lambda: run.video(getattr(run, "gc_video", None), "the GameCube"))
        made = check("pc-record", run.pc_record)
        check("pc-replay", lambda: run.pc_replay(made))
        check("pc-video", lambda: run.video(getattr(run, "pc_video", None), "the PC"))
        check("windows-package", run.windows_package)
        check("windows-launcher", run.windows_launcher)
        check("update", run.update)
    finally:
        if sink:
            subprocess.run(["pactl", "unload-module", sink], capture_output=True)
    failed = [r["name"] for r in results if r["result"] == "FAIL"]
    skipped = [r for r in results if r["result"] == "SKIP"]
    took = time.monotonic() - began
    print(f"\n{tag}: {sum(r['result'] == 'PASS' for r in results)} passed, {len(failed)} failed, "
          f"{len(skipped)} did not run, in {took:.0f} s. Logs and videos are in {run.dir}.")
    for skip in skipped:
        print(f"  did not run: {skip['name']}: {skip['reason']}")
    if failed:
        print(f"Not verified: {', '.join(failed)} failed.")
        return 1
    stamp.write_text(json.dumps({"tag": tag, "verified": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
                                 "seconds": round(took), "assets": run.assets, "checks": results}, indent=1) + "\n")
    print(f"Verified: {stamp}")
    return 0


def hidden(argv):
    """The same command on a hidden desktop, in a heavy slot there, as Launcher/pc/checks.py does."""
    ROOT.mkdir(parents=True, exist_ok=True)
    out, done, group = (ROOT / f".{name}-{os.getpid()}" for name in ("out", "done", "group"))
    out.touch()
    # The desktop has its own environment, so what was set for this run goes along.
    mine = [f"{name}={value}" for name, value in os.environ.items() if name.startswith("PODRACE_VERIFY_")]
    inside = shlex.join(["env", *mine, sys.executable, "-I", str(Path(__file__).resolve()), *argv, "--here"])
    script = f"echo $$ > {shlex.quote(str(group))}; heavy {inside} > {shlex.quote(str(out))} 2>&1; echo $? > {shlex.quote(str(done))}"
    subprocess.run(["agent-computer", "launch", "setsid", "sh", "-c", script], check=True, stdout=subprocess.DEVNULL)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    over = ""
    try:
        with out.open() as lines:
            while True:
                over = done.exists() and done.read_text().strip()
                print(lines.read(), end="", flush=True)
                if over:
                    return int(over)
                time.sleep(0.5)
    finally:
        if not over and group.exists():
            os.killpg(int(group.read_text()), signal.SIGTERM)
            time.sleep(8)
        for file in (out, done, group):
            file.unlink(missing_ok=True)
        if not list(ROOT.glob(".out-*")):
            subprocess.run(["agent-computer", "close"], capture_output=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tag", metavar="TAG", help="the release, as podrace-v1.2.0 or 1.2.0")
    parser.add_argument("--here", action="store_true", help="open the windows on this desktop, not a hidden one")
    args = parser.parse_args()
    tag = "podrace-v" + args.tag.removeprefix("podrace-v")
    if not re.fullmatch(r"podrace-v\d+\.\d+\.\d+", tag):
        parser.error("TAG is a version, such as 1.2.0")
    if not args.here:
        told = False
        while GAMING.exists():
            if not told:
                print("Gaming mode is on: waiting for the game to end before starting anything.", flush=True)
                told = True
            time.sleep(30)
        if not shutil.which("agent-computer") or not shutil.which("heavy"):
            sys.exit("This needs agent-computer and heavy, for a hidden desktop. --here opens the windows on this one.")
        return hidden([tag])
    return verify(tag)


if __name__ == "__main__":
    sys.exit(main())
