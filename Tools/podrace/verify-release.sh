#!/usr/bin/env bash
# Checks the files of a published release as players get them, before promote-release.sh makes it stable:
#
#   Tools/podrace/verify-release.sh TAG
#
# It downloads the release's packages into ~/.cache/podrace/verify/TAG and prints PASS, FAIL or SKIP for each check:
# the Linux launcher and the Wine it gets, the GameCube and the PC game each recording and playing a replay and
# saving it as a video, the Windows package in that Wine, and an update from the stable release before. It takes a
# few minutes, on a hidden desktop without sound, and never uses the player's own settings, saves or Wine prefix.
# What it needs and what it leaves is in verify_release.py.
set -euo pipefail
exec python3 -I "$(dirname "$0")/verify_release.py" "$@"
