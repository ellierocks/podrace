# SPDX-License-Identifier: GPL-2.0-or-later
"""What a game of pair.py spends its time on: perf's samples, with Podrace's own functions by name.

The game has no names, so its functions are given by where they begin in LegoStarwars.exe. Everything else is one line
for each file, such as Wine's d3d9.dll. Needs perf and llvm-symbolizer.
"""

import bisect
import collections
import re
import struct
import subprocess
import time
from pathlib import Path

BASE, CODE, DATA = 0x400000, range(0x401000, 0x645DCF), range(0x646000, 0x78B000)


def find_game(folder):
    """The game's process, which the runner starts in Wine."""
    for _ in range(300):
        for process in Path("/proc").glob("[0-9]*"):
            try:
                if (process / "cwd").resolve() == folder and (process / "comm").read_text().startswith("LegoStarwars"):
                    return process
            except OSError:
                continue  # Somebody else's, or it has just ended.
        time.sleep(0.1)
    raise RuntimeError("The game to profile never started")


def game_functions(exe):
    """Where the game's functions begin: what it calls or has a pointer to, right after the end of another."""
    data = exe.read_bytes()
    code, rest = (data[part.start - BASE:part.stop - BASE] for part in (CODE, DATA))
    found = {CODE.start + call.start() + 5 + struct.unpack("<i", call[1])[0]
             for call in re.finditer(rb"\xe8(?=(.{4}))", code, re.S)}
    found |= {pointer for pointer, in struct.iter_unpack("<I", rest)}
    return sorted(at for at in found if at in CODE and code[at - CODE.start - 1] in b"\xcc\x90\xc3")


def namer(exe, dll, maps, addresses):
    """A function that names an address, which is one of `addresses`."""
    files = []
    for line in maps.splitlines():
        span, *_, file = line.split(maxsplit=5) if line.count(" ") > 5 else (line.split()[0], "")
        first, end = (int(at, 16) for at in span.split("-"))
        # Wine puts only the start of a DLL there from its file, and the rest comes right after it.
        name = Path(file.strip()).name or (files[-1][2] if files and files[-1][1] == first else "")
        files.append((first, end, name))
    base = next(first for first, _, name in files if name == dll.name)
    header = dll.read_bytes()[:1024]
    size = struct.unpack_from("<I", header, struct.unpack_from("<I", header, 0x3C)[0] + 80)[0]
    ours = [at for at in addresses if base <= at < base + size]
    lines = subprocess.run(["llvm-symbolizer", f"--obj={dll}", "--relative-address", "--no-inlines", "--output-style=GNU"],
                           input="\n".join(hex(at - base) for at in ours), capture_output=True, text=True, check=True).stdout.splitlines()
    podrace = {at: f"{name.strip('_')} (Podrace)" for at, name in zip(ours, lines[::2], strict=True)}
    functions = game_functions(exe)

    def name(at):
        if at in CODE:
            return f"{functions[max(bisect.bisect_right(functions, at) - 1, 0)]:#x} (the game)"
        index = bisect.bisect_right(files, (at, float("inf"))) - 1
        return podrace.get(at) or (files[index][2] if index >= 0 and at < files[index][1] else "") or "unknown"
    return name


def stacks_of(data):
    """The samples of the thread that has the most, each from the function that ran to the one that everything began with."""
    threads = collections.defaultdict(list)
    text = subprocess.run(["perf", "script", "--no-inline", "-i", data, "-F", "tid,ip"], capture_output=True, text=True, check=True).stdout
    for sample in text.split("\n\n"):
        thread, *stack = sample.split() or [None]
        if stack:
            threads[thread].append([int(at, 16) for at in stack])
    return max(threads.values(), key=len)


def profile(args, folder, data):
    """Print what the game in `folder` does between two seconds after its start."""
    game = find_game(folder)
    first, end = args.profile
    time.sleep(first)
    maps = (game / "maps").read_text()
    subprocess.run(["perf", "record", "-q", "--call-graph", "fp", "--user-callchains", "-e", "cycles:u", "-F", "999",
                    "-p", game.name, "-o", data, "--", "sleep", str(end - first)], check=True)
    stacks = stacks_of(data)
    name = namer(args.exe, args.build.resolve() / "podrace-pc.dll", maps, {at for stack in stacks for at in stack})
    alone = collections.Counter(name(stack[0]) for stack in stacks)
    with_calls = collections.Counter(function for stack in stacks for function in {name(at) for at in stack})

    def line(function):
        print(f"{alone[function] / len(stacks):7.1%} {with_calls[function] / len(stacks):7.1%}  {function}")

    print(f"\n{len(stacks)} samples of the busiest thread\n  alone   with what it calls")
    for function, _ in alone.most_common(25):
        line(function)
    print("Podrace's own")
    for function in [function for function, _ in with_calls.most_common() if function.endswith("(Podrace)")][:25]:
        line(function)
