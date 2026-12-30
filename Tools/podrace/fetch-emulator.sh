#!/usr/bin/env bash
# Downloads the package a build takes its emulator part from, for the release workflow:
#
#   Tools/podrace/fetch-emulator.sh FROM linux-x64|windows-x64 DIR
#
# FROM is a release's tag (podrace-vX.Y.Z), or run-ID for a build of main that wasn't released.
# Leaves only the package's zip in DIR. Needs GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail
from=$1 platform=$2 dir=$3

rm -rf "$dir"
mkdir -p "$dir"
case "$from" in
  run-*)
    gh run download "${from#run-}" -R "$GITHUB_REPOSITORY" -n "podrace-$platform" -D "$dir"
    find "$dir" -type f ! -name "podrace-*-$platform.zip" -delete
    ;;
  *) gh release download "$from" -R "$GITHUB_REPOSITORY" -p "*-$platform.zip" -D "$dir" ;;
esac
