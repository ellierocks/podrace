#!/usr/bin/env bash
# Makes a beta (a prerelease main's build published) the stable release: the Latest release that
# every launcher without Beta releases on updates to (Launcher/podrace/src/update.rs).
#
#   Tools/podrace/promote-release.sh [VERSION]
#
# The release's notes come from docs/releases/VERSION.md in this checkout. Without that file they
# stay the list of changes GitHub made.
#
# VERSION defaults to the newest release. It needs every file launchers update from, so a beta whose
# Windows build hasn't finished can't be promoted yet.
set -euo pipefail
repo=ellierocks767/podrace
if [ $# -gt 0 ]; then
  tag=podrace-v${1#podrace-v}
else
  tag=$(gh release list -R "$repo" --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName')
fi
assets=$(gh release view "$tag" -R "$repo" --json assets --jq '.assets[].name')
base=podrace-${tag#podrace-v}
for file in "$base"-{linux,windows}-x64{,-update}.zip "$base-windows-x64.msi" SHA256SUMS; do
  if ! grep -qxF "$file" <<<"$assets"; then
    echo "$tag doesn't have $file yet." >&2
    exit 1
  fi
done
notes=$(cd "$(dirname "$0")/../.." && pwd)/docs/releases/${tag#podrace-v}.md
if [ -s "$notes" ]; then
  gh release edit "$tag" -R "$repo" --notes-file "$notes" --prerelease=false --latest
else
  echo "WARNING: no $notes: the release keeps GitHub's list of changes as its notes." >&2
  gh release edit "$tag" -R "$repo" --prerelease=false --latest
fi
echo "$tag is the stable release."
