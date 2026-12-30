#!/usr/bin/env bash
# Prints the ID of a build of main whose packages can go out as VERSION, or nothing:
#
#   Tools/podrace/find-packages.sh VERSION
#
# It has to have built HEAD, or a commit that only docs have changed since. A build that is still going is
# waited for until its packages are there. One that hasn't started, because an older merge's build is still
# going, isn't: building now is sooner. A build made before the last release has an older version. Needs
# GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail
version=$1
head=$(git rev-parse HEAD)
api="repos/$GITHUB_REPOSITORY/actions"

packaged() {
  local names name
  names=$(gh api "$api/runs/$1/artifacts?per_page=100" --jq '.artifacts[] | select(.expired | not) | .name')
  for name in podrace-linux-x64 podrace-windows-x64 podrace-dol "podrace-version-$version"; do
    grep -qx "$name" <<<"$names" || return 1
  done
}

runs=$(gh api "$api/workflows/podrace-release.yml/runs?branch=main&event=push&per_page=20" \
  --jq '.workflow_runs[] | "\(.id) \(.head_sha)"')
while read -r id sha; do
  [ -n "$id" ] || continue
  [ "$sha" = "$head" ] || [ -n "$(Tools/podrace/docs-only.sh "$sha")" ] || continue
  waiting=
  while true; do
    # Asked before the packages: a build that has finished has uploaded them.
    state=$(gh api "$api/runs/$id" --jq '.conclusion // .status')
    case "$state" in
      success)
        packaged "$id" || break
        echo "$id"
        exit 0
        ;;
      queued | in_progress)
        [ -n "$waiting" ] || echo "Waiting for https://github.com/$GITHUB_REPOSITORY/actions/runs/$id" >&2
        waiting=1
        sleep 15
        ;;
      *) break ;;
    esac
  done
done <<<"$runs"
