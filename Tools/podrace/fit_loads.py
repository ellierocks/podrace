# SPDX-License-Identifier: GPL-2.0-or-later
"""What a load test says about the shares that Podrace for Wii holds its disc reads back by (LSW1.md, "Another
way of running the disc").

Each pass of a load test has its own two shares, in hundredths: of the game's pauses up to 100 ms, and of what a
longer pause has over that. A load is held for the same pauses every time, so its time goes up in step with each.
"""
import itertools
import statistics

import numpy as np

import compare_loads

USUAL = (50, 10)
# How far either way a share is looked at, and how close together.
SHARES = range(0, 101, 5)
# Shares this close to the best, in frames a load, are as good: the loads themselves vary by more.
AS_GOOD = .25
# How far under the fastest time still counts as on it, in frames: only what rounding can do.
ROUNDING = 1e-6


def passes(result):
    """[(shares, {load: frames}, {piece of disc work: frames})] for each pass of a test, in order."""
    test = result["load_test"]
    found = []
    for index, shares in enumerate(test["shares"]):
        boots = range(index * test["parts"], (index + 1) * test["parts"])
        rows = [row for row in result["transitions"] if row["boot"] in boots]
        loads = {row["status"]: round(row["frames"] + 1, 3) for row in rows
                 if row["kind"] == "opening" and not row["music"]}
        pieces = {}
        for start in compare_loads.work({"transitions": rows}):
            for key, frames in start.items():
                pieces.setdefault(key, []).append(frames)
        pieces = {key: statistics.median(values) for key, values in pieces.items()}
        if loads or pieces:
            found.append((tuple(shares), loads, pieces))
    return found


def line(samples):
    """`samples`: [((short, long), frames)]. Fits frames = at 0 and 0 + short x its slope + long x its slope.
    Returns (those three, how far off it is by one sample), or None if the samples can't tell."""
    shares = np.array([[1, short / 100, long / 100] for (short, long), _ in samples], float)
    times = np.array([frames for _, frames in samples], float)
    if np.linalg.matrix_rank(shares) < 3:
        return None
    # A hold can't make a load shorter, so a slope under 0 is noise.
    for kept in ([0, 1, 2], [0, 1], [0, 2], [0]):
        found, *_ = np.linalg.lstsq(shares[:, kept], times, rcond=None)
        slopes = np.zeros(3)
        slopes[kept] = found
        if (slopes[1:] >= 0).all():
            break
    off = times - shares @ slopes
    spare = max(len(times) - len(kept), 1)
    return tuple(map(float, slopes)), float(np.sqrt((off ** 2).sum() / spare))


def at(slopes, shares):
    return slopes[0] + slopes[1] * shares[0] / 100 + slopes[2] * shares[1] / 100


def targets(disc_channel, same_wii, names):
    """{("load", name) or ("piece", key): (fastest allowed, what to aim for, where from)}. A load goes by the Disc
    Channel runs, whose video is good to a frame, and a piece by the same Wii's own, which only recordings have."""
    found = {}
    filmed = [compare_loads.openings(run, names) for run in disc_channel]
    for name in names:
        times = [run[name] for run in filmed if name in run]
        if times:
            found["load", name] = min(times) - 1, statistics.median(times), (min(times), max(times))
    pieces = {}
    for start in (start for run in same_wii for start in compare_loads.work(run)):
        for key, frames in start.items():
            pieces.setdefault(key, []).append(frames)
    for key, times in pieces.items():
        if len(times) >= compare_loads.REPEATS:
            found["piece", key] = min(times), statistics.median(times), (min(times), max(times))
    return found


def fit(results, disc_channel, same_wii, names):
    """Everything `render` shows, from load tests (time_recording's results)."""
    runs = [run for result in results for run in passes(result)]
    samples = {}
    for shares, loads, pieces in runs:
        for name in names:
            if name in loads:
                samples.setdefault(("load", name), []).append((shares, loads[name]))
        for key in sorted(pieces):
            samples.setdefault(("piece", key), []).append((shares, pieces[key]))
    wanted = targets(disc_channel, same_wii, names)
    own = {}
    for run in same_wii:
        for name, frames in compare_loads.openings(run, names).items():
            own.setdefault(name, []).append(frames)
    rows = {key: dict(samples=times, line=line(times), target=wanted.get(key),
                      same_wii=own.get(key[1], []) if key[0] == "load" else [])
            for key, times in samples.items()}
    judged = [row for row in rows.values() if row["line"] and row["target"]]
    best, good = None, []
    if judged:
        tried = []
        for shares in itertools.product(SHARES, SHARES):
            times = [(at(row["line"][0], shares), row["target"]) for row in judged]
            if all(time >= least - ROUNDING for time, (least, _, _) in times):
                tried.append((statistics.mean((time - aim) ** 2 for time, (_, aim, _) in times) ** .5, shares))
        if tried:
            least, best = min(tried)
            good = [shares for off, shares in tried if off <= least + AS_GOOD]
    return dict(passes=runs, rows=rows, best=best, good=good, judged=len(judged))


def spread(values):
    return compare_loads.spread([round(v, 1) for v in values])


def render(result):
    shares = [run[0] for run in result["passes"]]
    lines = [f'{len(shares)} passes, with short and long pauses held by: '
             + ", ".join(f"{short}/{long}" for short, long in shares) + ". Times are frames."]
    repeated = shares.count(USUAL)
    best = result["best"]

    def table(title, kind, aim, name):
        rows = {key[1]: row for key, row in result["rows"].items() if key[0] == kind}
        if not rows:
            return
        lines.extend(["", f"| {title} | At {USUAL[0]}/{USUAL[1]} | All passes | 10 more short | 10 more long | Off by | "
                          f"{aim} | {'Same Wii | ' if kind == 'load' else ''}At the best |",
                      "|---" + "|---:" * (8 if kind == "load" else 7) + "|"])
        for key, row in rows.items():
            usual = [frames for shares, frames in row["samples"] if shares == USUAL]
            slopes = ["", "", ""]
            if row["line"]:
                (_, short, long), off = row["line"]
                slopes = [f"{short / 10:+.1f}", f"{long / 10:+.1f}", f"{off:.1f}"]
            reach = spread(row["target"][2]) if row["target"] else ""
            there = f'{at(row["line"][0], best):.1f}' if best and row["line"] else ""
            same = f'{spread(row["same_wii"])} | ' if kind == "load" else ""
            lines.append(f'| {name(key)} | {spread(usual)} | {spread([f for _, f in row["samples"]])} | '
                         + " | ".join(slopes) + f" | {reach} | {same}{there} |")

    table("Load", "load", "Disc Channel", str)
    table("Disc work: level, next level, DVD requests, bytes", "piece", "Same Wii",
          lambda key: f'{key[0]}, {"-" if key[1] == 255 else key[1]}, {key[2]}, {key[3]}')
    lines.append("")
    if repeated > 1:
        apart = [max(usual) - min(usual) for row in result["rows"].values()
                 if len(usual := [f for s, f in row["samples"] if s == USUAL]) == repeated]
        if apart:
            lines.append(f"The {repeated} passes at {USUAL[0]}/{USUAL[1]} are {statistics.median(apart):.1f} frames apart "
                         f"in the middle load or piece, and {max(apart):.1f} at most.")
    if best:
        low = [min(s[i] for s in result["good"]) for i in (0, 1)]
        high = [max(s[i] for s in result["good"]) for i in (0, 1)]
        lines.append(f'**Best shares: {best[0]} for short pauses and {best[1]} for long ones**, by {result["judged"]} loads '
                     f'and pieces. Within {AS_GOOD:g} frames a load of it: {low[0]}-{high[0]} and {low[1]}-{high[1]}. '
                     "None of them is then under its fastest time.")
    elif result["judged"]:
        lines.append("**No shares up to 100 keep every load and piece from being under its fastest time.**")
    else:
        lines.append("There is nothing to recommend: that takes three passes or more with different shares, and runs to "
                     "compare with.")
    return "\n".join(lines) + "\n"
