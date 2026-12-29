#!/usr/bin/env bash
# Puts out a beta with everything merged into main since the last release. Only when Ellie asks.
#
#   Tools/podrace/publish-beta.sh [--list]
#
# Lists what players will read under What's new, then starts the release workflow, which builds both
# platforms and publishes them. --list only lists. Tools/podrace/promote-release.sh makes a beta stable.
set -euo pipefail
repo=ellierocks/podrace
cd "$(dirname "$0")/../.."
git fetch -q --tags origin main
last=$(git describe --tags --match 'podrace-v*' --abbrev=0 origin/main)
echo "In main since $last:"
git log --no-merges --format='  %s' "$last..origin/main" | grep -E '^  (feat|fix|perf)[(!:]' || echo "  nothing players would notice"
[ "${1-}" != --list ] || exit 0
if [ "$(Tools/podrace/release-gate.py "$last" origin/main)" != release ]; then
  echo "There's nothing to put out." >&2
  exit 1
fi
gh workflow run podrace-release.yml -R "$repo" --ref main -f beta=true
echo "Building the beta: https://github.com/$repo/actions/workflows/podrace-release.yml"
