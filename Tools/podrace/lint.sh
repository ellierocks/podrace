#!/usr/bin/env bash
# Looks for mistakes, and for what nothing uses any more, in the launcher, the room server and Podrace's scripts:
#
#   Tools/podrace/lint.sh
#
# The pull request checks run it too. It leaves style alone: Launcher/Cargo.toml says so for Clippy.
# Needs ShellCheck, and ruff or pipx.
set -euo pipefail
cd "$(dirname "$0")/../.."

# SC2054 takes FFmpeg's lists of codecs for a mistake in an array.
git ls-files -z Launcher 'Tools/podrace*' | grep -z '\.sh$' | xargs -0 shellcheck --severity=warning --exclude=SC2054

ruff=(ruff)
command -v ruff >/dev/null || ruff=(pipx run ruff==0.17.8)
# B905 wants each zip() to say whether its lists are equally long.
git ls-files -z Launcher Tools/podrace Tools/orca | grep -z '\.py$' |
  xargs -0 "${ruff[@]}" check --isolated --select E9,F,PLE,B --ignore B905

# The app by itself first: the tests can see things that it can't.
cd Launcher
cargo clippy --workspace --locked -- -D warnings
cargo clippy --workspace --locked --all-targets -- -D warnings
