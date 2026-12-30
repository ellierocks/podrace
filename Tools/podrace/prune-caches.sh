#!/usr/bin/env bash
# Deletes main's Actions caches that a newer one replaced: Tools/podrace/prune-caches.sh PREFIX...
#
# GitHub keeps 10 GB for the repository and drops the least recently used caches past that, which
# would take the ones builds still need. Needs GH_TOKEN and GITHUB_REPOSITORY.
set -euo pipefail

for prefix in "$@"; do
  gh api --paginate "repos/$GITHUB_REPOSITORY/actions/caches?ref=refs/heads/main&key=$prefix&per_page=100" \
    --jq '.actions_caches[] | "\(.created_at) \(.id) \(.key)"' | sort -r | tail -n +2 |
    while read -r _ id key; do
      echo "Deleting $key"
      # Another run may have deleted it already.
      gh api -X DELETE "repos/$GITHUB_REPOSITORY/actions/caches/$id" || true
    done
done
