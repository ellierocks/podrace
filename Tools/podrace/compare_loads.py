# SPDX-License-Identifier: GPL-2.0-or-later
"""Compare another way of running the disc with Wii runs that are already timed (LSW1.md, "Another way
of running the disc").

The reference runs say how much a load varies by itself, so they set what counts as a difference.
Nothing here knows how a run was started: it compares the times it is given.
"""
import math
import statistics

# Fewer reference runs than this can't show how much a load varies by itself.
REPEATS = 3
# A lean this unlikely by chance counts, whatever its size.
CHANCE = 0.05
SAME, FASTER, SLOWER, UNKNOWN = "same", "faster", "slower", "can't tell"
# Some loads one way and some the other.
DIFFERENT = "different"


def source(result):
    """How a result was measured: each way has its own boundaries, so two don't compare."""
    return "recording" if "transitions" in result else "video"


def sign_test(below, above):
    """How likely a split at least this uneven is when either side is as likely."""
    total = below + above
    if not total:
        return 1.0
    tail = sum(math.comb(total, i) for i in range(min(below, above) + 1))
    return min(1.0, 2 * tail / 2 ** total)


def judge(reference, candidate, error, paired):
    """One load over the runs. A run that lacks it has None. `paired`: the nth of each were made one after
    the other, so their difference is what counts. Otherwise the middle of each side is compared."""
    ours = [v for v in reference if v is not None]
    theirs = [v for v in candidate if v is not None]
    differences = []
    if paired:
        differences = [c - r for r, c in zip(reference, candidate) if r is not None and c is not None]
    row = dict(reference=ours, candidate=theirs, differences=differences, band=None, difference=None,
               outside=0, verdict=UNKNOWN)
    if ours:
        # Two reference runs differ by up to this, and a video is off by up to `error` besides.
        row["band"] = max(ours) - min(ours) + error
        row["outside"] = sum(not min(ours) - error <= v <= max(ours) + error for v in theirs)
    if differences:
        row["difference"] = statistics.median(differences)
    elif not paired and ours and theirs:
        row["difference"] = statistics.median(theirs) - statistics.median(ours)
    if len(ours) >= REPEATS and row["difference"] is not None:
        if abs(row["difference"]) <= row["band"]:
            row["verdict"] = SAME
        else:
            row["verdict"] = FASTER if row["difference"] < 0 else SLOWER
    return row


def openings(result, names):
    """{load: frames} for one run. A load it made more than once counts once."""
    return {name: statistics.median(result["loads"][name]) for name in names if result["loads"].get(name)}


def rooms(result):
    """{(level, target): frames} from a recording: each request for a room, until the game had it."""
    found = {}
    for row in result.get("transitions", []):
        if row["kind"] == "request" and row["status"] == "cleared":
            found.setdefault((row["level"], row["target"]), []).append(row["frames"])
    return {key: statistics.median(values) for key, values in found.items()}


def requests(result, names):
    """{load: (DVD requests, bytes asked for)} from a recording that counted them."""
    found = {}
    for row in result.get("transitions", []):
        if (row["kind"] == "opening" and row["status"] in names and "reads" in row
                and row["music"] == result["music"]):
            found.setdefault(row["status"], []).append((row["reads"], row["requested_bytes"]))
    return {name: tuple(statistics.median(column) for column in zip(*rows)) for name, rows in found.items()}


def compare(reference, candidate, names, footage_error=1, paired=False):
    """`reference` and `candidate`: results from load-times.py. `paired`: they are in the order the runs
    were made, and the nth of each were made one after the other on one Wii."""
    runs = reference + candidate
    if not reference:
        raise ValueError("no reference runs")
    if len({bool(r.get("music")) for r in runs}) > 1:
        raise ValueError("some of these have the game's music on and some off; compare like with like")
    sources = {source(r) for r in runs}
    mixed = len(sources) > 1
    error = footage_error if "video" in sources else 0

    def table(per_run, keys):
        rows = {}
        for key in keys:
            row = judge([run.get(key) for run in per_run[:len(reference)]],
                        [run.get(key) for run in per_run[len(reference):]], error, paired)
            if mixed:
                row["verdict"] = UNKNOWN
            rows[key] = row
        return rows

    per_run = [openings(r, names) for r in runs]
    loads = table(per_run, names)

    # Over a run: the loads that every run has, so that the sums are of the same things.
    common = [name for name in names if all(name in run for run in per_run)]
    totals = [sum(run[name] for name in common) for run in per_run] if common else [None] * len(runs)
    total = judge(totals[:len(reference)], totals[len(reference):], 0, paired)
    total["loads"] = len(common)
    if mixed:
        total["verdict"] = UNKNOWN

    # A small gain hides in what a run varies by, but not in which way each pair went. The loads of one
    # run can all be off together, so they don't count one by one here: only whole pairs do.
    lean = None
    if paired:
        below, above = (sum(d < 0 for d in total["differences"]), sum(d > 0 for d in total["differences"]))
        chance = sign_test(below, above)
        lean = dict(faster=below, slower=above, chance=chance, verdict=None)
        if chance < CHANCE and not mixed:
            lean["verdict"] = FASTER if below > above else SLOWER

    # Any load that differs counts, as does the sum or the lean, since each can show what the others hide.
    found = {row["verdict"] for row in loads.values()} | {total["verdict"], lean and lean["verdict"]}
    if FASTER in found and SLOWER in found:
        verdict = DIFFERENT
    elif found & {FASTER, SLOWER}:
        verdict = FASTER if FASTER in found else SLOWER
    else:
        verdict = SAME if total["verdict"] == SAME else UNKNOWN

    room_runs = [rooms(r) for r in runs]
    shared = sorted(set().union(*room_runs[:len(reference)]) & set().union(*room_runs[len(reference):]))
    counted = [requests(r, names) for r in runs]
    counts = {}
    for name in names:
        ours = [run[name] for run in counted[:len(reference)] if name in run]
        theirs = [run[name] for run in counted[len(reference):] if name in run]
        if ours and theirs:
            counts[name] = tuple((statistics.median(a), statistics.median(b))
                                 for a, b in zip(zip(*ours), zip(*theirs)))
    return dict(music=bool(runs[0].get("music")), sources=sorted(sources), paired=paired,
                reference_runs=len(reference), candidate_runs=len(candidate), loads=loads, total=total,
                lean=lean, verdict=verdict, rooms=table(room_runs, shared) if sources == {"recording"} else {},
                requests=counts)


def spread(values):
    if not values:
        return ""
    low, high = min(values), max(values)
    return f"{low:g}" if low == high else f"{low:g}-{high:g}"


def signed(value):
    return "" if value is None else f"{value:+g}"


def seconds(frames):
    value = round(frames / 59.94, 1)
    return f"{value:+.1f}" if value else "0.0"


def number(value):
    return f"{value:.0f}" if float(value).is_integer() else f"{value:.1f}"


def render(result, reference="reference", candidate="candidate"):
    """`reference` and `candidate`: what to call the two, as they read in the middle of a sentence."""
    first, second = (name[:1].upper() + name[1:] for name in (reference, candidate))
    difference = "Difference in a pair" if result["paired"] else "Difference"
    lines = [f'{result["reference_runs"]} {reference} runs and {result["candidate_runs"]} '
             f'{candidate} runs{", in pairs" if result["paired"] else ""}, '
             f'music {"on" if result["music"] else "off"}, '
             f'from {" and ".join(result["sources"])}. Frames.']
    if len(result["sources"]) > 1:
        lines.append("A video and a recording put a load's ends in different places, so these can't be "
                     "compared. Measure both the same way.")
    if result["reference_runs"] < REPEATS:
        lines.append(f"Under {REPEATS} {reference} runs can't show how much a load varies by itself.")

    def table(title, rows, name):
        lines.extend(["", f"| {title} | {first} | {second} | {difference} | "
                          f"{first} varies by | Outside it | Verdict |", "|---|---:|---:|---:|---:|---:|---|"])
        for key, row in rows.items():
            outside = f'{row["outside"]} of {len(row["candidate"])}' if row["candidate"] and row["reference"] else ""
            band = "" if row["band"] is None else f'{row["band"]:g}'
            lines.append(f'| {name(key)} | {spread(row["reference"])} | {spread(row["candidate"])} | '
                         f'{signed(row["difference"])} | {band} | {outside} | {row["verdict"]} |')

    table("Load", result["loads"], str)
    total, lean = result["total"], result["lean"]
    lines.append("")
    if not result["candidate_runs"]:
        # Only what the reference varies by, to know before the other runs are made.
        if total["band"] is not None:
            lines.append(f'Over the {total["loads"]} loads that every run has, runs differ by {total["band"]:g} '
                         f'frames ({total["band"] / 59.94:.1f} s). A smaller difference than these can\'t be seen.')
        return "\n".join(lines) + "\n"
    if total["difference"] is None:
        lines.append("No load is in every run, so there is no sum over a run.")
    else:
        lines.append(f'Over the {total["loads"]} loads that every run has: {signed(total["difference"])} frames '
                     f'({seconds(total["difference"])} s) a run, where {reference} runs differ by '
                     f'{total["band"]:g}. {total["verdict"].capitalize()}.')
    if lean:
        lines.append(f'Over a run, {candidate} was faster in {lean["faster"]} pairs and slower in '
                     f'{lean["slower"]}. '
                     + (f'That is unlikely by chance ({lean["chance"]:.3f}): it leans {lean["verdict"]}.'
                        if lean["verdict"] else "Chance alone does that often enough. Six pairs that all go "
                                                "one way are the fewest that count.")
                     if total["differences"] else "No pairs to compare.")
    lines.append(f'**Verdict: {result["verdict"]}.**')
    if result["rooms"]:
        table("Room, from level to level", result["rooms"], lambda key: f"{key[0]} to {key[1]}")
        lines.append("")
        lines.append("A room's time runs from the game asking for it to having it, which the player's way "
                     "through the door changes too.")
    elif result["sources"] == ["video"]:
        lines.extend(["", "Rooms aren't timed from video."])
    if result["requests"]:
        lines.extend(["", f"| Load | DVD requests, {reference} | {second} | Bytes asked for, "
                          f"{reference} | {second} |", "|---|---:|---:|---:|---:|"])
        for name, ((reads, theirs), (size, their_size)) in result["requests"].items():
            lines.append(f"| {name} | {number(reads)} | {number(theirs)} | {number(size)} | "
                         f"{number(their_size)} |")
    else:
        lines.extend(["", "No DVD request counts: they are only in recordings from a podrace.dol that keeps them."])
    return "\n".join(lines) + "\n"
