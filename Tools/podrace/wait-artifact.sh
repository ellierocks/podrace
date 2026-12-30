#!/usr/bin/env bash
# Waits for another job of this run to upload an artifact, then downloads it:
#
#   Tools/podrace/wait-artifact.sh JOB ARTIFACT DIR
#
# With `needs`, a job starts only once the other has finished, and then sets up its machine and builds. This
# way both start at once, and only the last steps wait. Fails as soon as JOB does. Needs GH_TOKEN,
# GITHUB_REPOSITORY and GITHUB_RUN_ID, and the actions: read permission.
set -euo pipefail
job=$1 artifact=$2 dir=$3
run="repos/$GITHUB_REPOSITORY/actions/runs/$GITHUB_RUN_ID"

started=$SECONDS
misses=0
while true; do
  # Asked before the artifact: a job that has finished has uploaded it.
  state=$(gh api "$run/jobs?per_page=100" --jq ".jobs[] | select(.name == \"$job\") | .conclusion // .status") || state=unknown
  id=$(gh api "$run/artifacts?name=$artifact" --jq '.artifacts[0].id // ""') || id=
  if [ -n "$id" ]; then
    mkdir -p "$dir"
    gh run download "$GITHUB_RUN_ID" -R "$GITHUB_REPOSITORY" -n "$artifact" -D "$dir"
    echo "$artifact from $job after $((SECONDS - started)) s"
    exit 0
  fi
  case "$state" in
    failure | cancelled | timed_out | skipped) echo "::error::$job ended ($state) without $artifact."; exit 1 ;;
    success)
      # An artifact can take a moment to be listed.
      misses=$((misses + 1))
      [ "$misses" -lt 6 ] || { echo "::error::$job finished without $artifact."; exit 1; }
      ;;
  esac
  # GitHub allows a repository's workflows 1,000 requests an hour.
  if [ $((SECONDS - started)) -lt 120 ]; then sleep 3; else sleep 20; fi
done
