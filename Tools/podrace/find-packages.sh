#!/usr/bin/env bash
# Prints the ID of a finished build of main whose packages can go out as VERSION, or nothing:
#
#   Tools/podrace/find-packages.sh VERSION
#
# It has to have built HEAD, or a commit that only docs have changed since. A build made before the
# last release has an older version. Needs GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail
version=$1
head=$(git rev-parse HEAD)

runs=$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/podrace-release.yml/runs?branch=main&event=push&status=success&per_page=10" \
  --jq '.workflow_runs[] | "\(.id) \(.head_sha)"')
while read -r id sha; do
  [ -n "$id" ] || continue
  [ "$sha" = "$head" ] || [ -n "$(Tools/podrace/docs-only.sh "$sha")" ] || continue
  names=$(gh api "repos/$GITHUB_REPOSITORY/actions/runs/$id/artifacts?per_page=100" \
    --jq '.artifacts[] | select(.expired | not) | .name')
  for name in podrace-linux-x64 podrace-windows-x64 podrace-dol "podrace-version-$version"; do
    grep -qx "$name" <<<"$names" || continue 2
  done
  echo "$id"
  exit 0
done <<<"$runs"
