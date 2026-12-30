#!/usr/bin/env python3
"""Run the emulator's GoogleTest binary in isolated parallel processes."""

import argparse
import concurrent.futures
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time


# Other suites may depend on test order, such as CoreTiming.BasicOrder setting
# up CoreTiming.SharedSlot. These suites create independent sessions or links
# with system-assigned ports, so their tests can run in separate processes.
SPLIT_SUITES = {"OrcaCoSeats", "OrcaDirectLink", "OrcaDoubles", "OrcaSessionRelay"}
# These wait for real time to pass and hardly use the processor, so they run beside the others
# instead of holding up a core.
WAITING_SUITES = {"OrcaDirectLink", "OrcaUXControllerStream"}


def list_suites(binary, test_filter, workdir):
    listing = subprocess.check_output(
        [binary, "--gtest_list_tests", f"--gtest_filter={test_filter}"], cwd=workdir, text=True
    )
    suites = {}
    suite = None
    for line in listing.splitlines():
        name = line.split("#", 1)[0].strip()
        if not name:
            continue
        if not line.startswith(" "):
            suite = name[:-1] if name.endswith(".") else None
        elif suite:
            test = f"{suite}.{name}"
            parts = suite.split("/") + name.split("/")
            if not any(part.startswith("DISABLED_") for part in parts):
                suites.setdefault(suite, []).append(test)
    return suites


def group_tests(suites, jobs):
    """The batches of tests that need a core each, the long ones first, and those that mostly wait."""
    batches = []
    waiting = []
    grouped = [[] for _ in range(jobs)]
    quick_suites = []
    for suite, tests in suites.items():
        if suite in WAITING_SUITES:
            waiting.extend([[test] for test in tests] if suite in SPLIT_SUITES else [tests])
        elif suite in SPLIT_SUITES:
            batches.extend([test] for test in tests)
        else:
            quick_suites.append(tests)
    # Balance the number of tests while keeping each suite intact.
    for tests in sorted(quick_suites, key=len, reverse=True):
        min(grouped, key=len).extend(tests)
    # The groups take longer than all but a few single tests: started last, they ran on alone.
    return [batch for batch in grouped if batch] + batches, waiting


def run_tests(binary, tests, workdir):
    with tempfile.TemporaryDirectory(dir=os.environ.get("RUNNER_TEMP")) as directory:
        root = Path(directory).resolve()
        env = os.environ.copy()
        for key, subdir in (
            ("HOME", "home"),
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("TMPDIR", "tmp"),
        ):
            path = root / subdir
            path.mkdir()
            env[key] = str(path)
        report = root / "report.json"
        # A large batch can exceed the operating system's argument length limit.
        flags = root / "gtest.flags"
        flags.write_text("--gtest_filter=" + ":".join(tests) + "\n")
        start = time.monotonic()
        result = subprocess.run(
            [binary, "--gtest_brief=1", f"--gtest_flagfile={flags}",
             f"--gtest_output=json:{report}"],
            cwd=workdir, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        count = json.loads(report.read_text())["tests"] if report.exists() else 0
        return result, time.monotonic() - start, count


def main():
    cores = len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count()
    default_jobs = max(1, min(4, (cores or 1) // 2))
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path,
                        help="path to an existing tests binary (default: build/Binaries/Tests/tests)")
    parser.add_argument("--workdir", type=Path,
                        help="directory used by tests (default: build, or . with --binary)")
    parser.add_argument("--filter", default="*", help="GoogleTest filter (default: %(default)s)")
    parser.add_argument("--jobs", type=int, default=default_jobs,
                        help="maximum concurrent test processes, and as many again that only wait (default: %(default)s)")
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be at least 1")
    binary = (args.binary or Path("build/Binaries/Tests/tests")).resolve()
    # Local ccache builds can embed source fixture paths relative to build/.
    # CI maps the source paths to the checkout root and supplies --workdir.
    workdir = args.workdir or Path("." if args.binary else "build")
    suites = list_suites(binary, args.filter, workdir)
    if not suites:
        parser.error("the filter matched no enabled tests")
    batches, waiting = group_tests(suites, args.jobs)
    summaries = []
    failed = False
    with (concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool,
          concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as waiting_pool):
        runs = [(tests, pool.submit(run_tests, binary, tests, workdir)) for tests in batches]
        runs += [(tests, waiting_pool.submit(run_tests, binary, tests, workdir)) for tests in waiting]
        for tests, run in runs:
            result, seconds, count = run.result()
            name = tests[0] if len(tests) == 1 else f"{tests[0]} and {len(tests) - 1} others"
            summaries.append((seconds, count, name))
            if result.returncode or count != len(tests):
                failed = True
                print(f"=== {name} FAILED (exit {result.returncode}, {seconds:.1f}s, "
                      f"reported {count}/{len(tests)} tests)\n{result.stdout}", flush=True)

    print(f"{sum(count for _, count, _ in summaries)} tests in {len(runs)} processes. Slowest:")
    for seconds, _, name in sorted(summaries, reverse=True)[:10]:
        print(f"  {seconds:6.1f}s  {name}")
    return int(failed)


if __name__ == "__main__":
    raise SystemExit(main())
