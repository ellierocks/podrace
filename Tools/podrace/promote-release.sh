#!/usr/bin/env bash
# Makes a beta (a prerelease, from publish-beta.sh) the stable release: the Latest release that
# every launcher without Beta releases on updates to (Launcher/podrace/src/update.rs).
#
#   Tools/podrace/promote-release.sh [--unverified] [--no-notes] [VERSION]
#
# VERSION defaults to the newest release. It needs every file launchers update from, so a beta whose
# Windows build hasn't finished can't be promoted yet.
#
# Its files have to be the ones that verify-release.sh checked on this computer: run that first.
# --unverified promotes without.
#
# The release's notes are docs/releases/VERSION.md on origin/main, whatever this checkout has. With
# --no-notes a release without that file keeps the list of changes GitHub made.
set -euo pipefail
repo=ellierocks/podrace
unverified='' no_notes='' version=''
for arg; do
  case "$arg" in
    --unverified) unverified=1 ;;
    --no-notes) no_notes=1 ;;
    -*) echo "usage: $0 [--unverified] [--no-notes] [VERSION]" >&2; exit 2 ;;
    *) version=$arg ;;
  esac
done
if [ -n "$version" ]; then
  tag=podrace-v${version#podrace-v}
else
  tag=$(gh release list -R "$repo" --exclude-drafts --limit 1 --json tagName --jq '.[0].tagName')
fi
assets=$(gh release view "$tag" -R "$repo" --json assets --jq '.assets[] | "\(.name) \(.digest)"' | LC_ALL=C sort)
base=podrace-${tag#podrace-v}
for file in "$base"-{linux,windows}-x64{,-update}.zip "$base-windows-x64.msi" SHA256SUMS; do
  if ! grep -q "^$file " <<<"$assets"; then
    echo "$tag doesn't have $file yet." >&2
    exit 1
  fi
done

stamp=$HOME/.cache/podrace/verify/$tag.verified.json
if [ -n "$unverified" ]; then
  echo "WARNING: promoting $tag without verify-release.sh having checked its files." >&2
elif [ ! -s "$stamp" ]; then
  echo "$tag's files haven't been checked here. Run Tools/podrace/verify-release.sh $tag first (--unverified promotes without)." >&2
  exit 1
else
  checked=$(python3 -I -c '
import json, sys
stamp = json.load(open(sys.argv[1]))
print("\n".join(sorted(f"{name} {digest}" for name, digest in stamp["assets"].items())))
for check in stamp["checks"]:
    if check["result"] != "PASS":
        print("WARNING: verify-release.sh did not run " + check["name"] + ": " + check["reason"], file=sys.stderr)
' "$stamp")
  if [ "$checked" != "$assets" ]; then
    echo "$tag's files have changed since verify-release.sh checked them:" >&2
    diff <(echo "$checked") <(echo "$assets") >&2 || true
    echo "Run Tools/podrace/verify-release.sh $tag again (--unverified promotes without)." >&2
    exit 1
  fi
fi

root=$(cd "$(dirname "$0")/../.." && pwd)
notes=$(mktemp)
trap 'rm -f "$notes"' EXIT
git -C "$root" fetch --quiet origin main
if git -C "$root" show "origin/main:docs/releases/${tag#podrace-v}.md" >"$notes" 2>/dev/null && [ -s "$notes" ]; then
  gh release edit "$tag" -R "$repo" --notes-file "$notes" --prerelease=false --latest
elif [ -n "$no_notes" ]; then
  echo "WARNING: origin/main has no docs/releases/${tag#podrace-v}.md: the release keeps GitHub's list of changes as its notes." >&2
  gh release edit "$tag" -R "$repo" --prerelease=false --latest
else
  echo "origin/main has no docs/releases/${tag#podrace-v}.md. Write the notes and merge them first (--no-notes promotes without)." >&2
  exit 1
fi
echo "$tag is the stable release."
