#!/usr/bin/env python3
"""Exit 0 when nothing the emulator is built from changed: PREVIOUS [REF] [--tests].

With --key instead of PREVIOUS, print a name for what the emulator is built from: two commits with the same
name build the same one, so a pull request brought up to date with main needn't build it again.

A change to the launcher, the PC version, docs or CI must not compile the emulator again. The
release workflow and the Linux package script do both jobs, so only their emulator parts count.
REF defaults to HEAD. --tests also counts the pull request checks' own emulator job.
"""

import fnmatch
import hashlib
import re
import subprocess
import sys

RELEASE = ".github/workflows/podrace-release.yml"
CHECKS = ".github/workflows/podrace-checks.yml"
LINUX_PACKAGE = "Tools/podrace-package-linux.sh"
# The FFmpeg that ships in the emulator's part of a package, though nothing of the emulator's is built from it:
# the script that builds it, and the file of Podrace's own that is built into it.
FFMPEG = ("Tools/podrace/build-ffmpeg.sh", "Tools/podrace/ffmpeg")
# Everything else counts. Data/Sys is packaged fresh each time.
NOT_EMULATOR = ("Launcher", "Tools/podrace", "Data/Sys", "docs", ".github/workflows", "*.md", LINUX_PACKAGE)


def git(*args):
    return subprocess.run(["git", *args], check=True, capture_output=True, encoding="utf-8").stdout


def without_comments(text):
    return "\n".join(line.rstrip() for line in text.splitlines() if not line.lstrip().startswith("#"))


def jobs(workflow):
    return re.split(r"(?m)^(?=  [\w-]+:$)", without_comments(workflow))


def emulator_jobs(workflow):
    """The jobs that build the emulator part from source."""
    return [job for job in jobs(workflow) if re.match(r"  (linux|windows)-emulator:$", job, re.MULTILINE)]


def emulator_tests(workflow):
    return [job for job in jobs(workflow) if job.startswith("  emulator:")]


def emulator_package(script):
    return [
        line for line in without_comments(script).splitlines()
        if not re.search(r"podrace-pc|PODRACE_PC|dxvk|Launcher/pc|Launcher/licenses", line, re.IGNORECASE)
    ]


def within(path, places):
    return any(path == place or path.startswith(place + "/") for place in places)


def key(ref, tests):
    """The same rules as reason(), for one commit. The tests also read Data/Sys."""
    skip = [p for p in NOT_EMULATOR if not (tests and p == "Data/Sys")]
    keep = []
    for entry in git("ls-tree", "-r", "-z", ref).split("\0"):
        path = entry.partition("\t")[2]
        if path and (within(path, FFMPEG) and not tests or not any(
                within(path, [p]) or fnmatch.fnmatchcase(path, p) for p in skip)):
            keep.append(entry)
    parts = [emulator_jobs(git("show", f"{ref}:{RELEASE}")), emulator_package(git("show", f"{ref}:{LINUX_PACKAGE}"))]
    if tests:
        parts.append(emulator_tests(git("show", f"{ref}:{CHECKS}")))
    return hashlib.sha256(repr((keep, parts)).encode()).hexdigest()[:20]


def reason(previous, ref, tests):
    """Why the emulator has to build, or None."""
    changed = git("diff", "--name-only", previous, ref, "--", ".", *(f":!{p}" for p in NOT_EMULATOR)).split("\n")
    if changed[0]:
        return changed[0]
    # The checks' emulator job builds no FFmpeg.
    ffmpeg = git("diff", "--name-only", previous, ref, "--", *FFMPEG).split("\n")
    if not tests and ffmpeg[0]:
        return ffmpeg[0]
    if len(emulator_jobs(git("show", f"{ref}:{RELEASE}"))) != 2:
        sys.exit(f"{RELEASE}: could not find the jobs that build the emulator. Update {sys.argv[0]}.")
    parts = [(RELEASE, emulator_jobs), (LINUX_PACKAGE, emulator_package)]
    if tests:
        parts.append((CHECKS, emulator_tests))
    for path, part in parts:
        if part(git("show", f"{previous}:{path}")) != part(git("show", f"{ref}:{path}")):
            return f"the emulator's part of {path}"
    return None


if __name__ == "__main__":
    refs = [arg for arg in sys.argv[1:] if arg not in ("--tests", "--key")]
    if "--key" in sys.argv:
        print(key(refs[0] if refs else "HEAD", "--tests" in sys.argv))
        sys.exit()
    why = reason(refs[0], refs[1] if len(refs) > 1 else "HEAD", "--tests" in sys.argv)
    print(f"Emulator changed: {why}" if why else "Emulator unchanged.")
    sys.exit(1 if why else 0)
