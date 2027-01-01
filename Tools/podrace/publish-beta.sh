#!/usr/bin/env bash
# Puts out a beta with everything merged into main since the last release. Only when Ellie asks.
#
#   Tools/podrace/publish-beta.sh [--list]
#
# Lists the pull requests that are still open, what players will read under What's new, what each pull request
# says to try, and whether both players have to update. Then it waits for main's checks, raises LINK_COMPAT in
# main if co-op changed since the last release, deploys the room server if it's behind main, and starts the
# release workflow, which builds both platforms and publishes them. --list only lists. Tools/podrace/promote-release.sh makes a beta stable.
set -euo pipefail
repo=ellierocks/podrace
cd "$(dirname "$0")/../.."
git fetch -q --tags origin main
main=$(git rev-parse origin/main)
last=$(git describe --tags --match 'podrace-v*' --abbrev=0 "$main")

# The version the workflow will pick, from main's files and not this checkout's.
next=$(
  dir=$(mktemp -d)
  trap 'rm -rf "$dir"' EXIT
  git archive "$main" Launcher/Cargo.toml Launcher/Cargo.lock Tools/podrace/release-version.sh | tar -x -C "$dir"
  GIT_DIR=$(git rev-parse --absolute-git-dir) "$dir/Tools/podrace/release-version.sh"
)
echo "The next version is $next. The last release is ${last#podrace-v}."

echo
echo "Still open, so not in it (dependency updates left out):"
gh pr list -R "$repo" --limit 100 \
  --json number,title,headRefName,isDraft,mergeable,autoMergeRequest,statusCheckRollup --jq '
  [.[] | select(.headRefName | startswith("renovate/") | not)
   | (if .isDraft then "draft"
      elif .mergeable == "CONFLICTING" then "conflicts with main"
      elif any(.statusCheckRollup[]; .conclusion == "FAILURE" or .conclusion == "TIMED_OUT") then "a check failed"
      elif .autoMergeRequest == null then "auto-merge is off"
      else "merges when its checks pass" end) as $state
   | "  #\(.number) \(.title): \($state)"]
  | if length == 0 then "  nothing" else .[] end'

echo
echo "In main since $last:"
changes=$(git log --no-merges --format='%s' "$last..$main" | grep -E '^(feat|fix|perf)[(!:]' || true)
echo "${changes:-nothing players would notice}" | sed 's/^/  /'

echo
echo "To try, from their pull requests:"
while read -r number; do
  [ -n "$number" ] || continue
  # The "To try" section, up to the next heading or the line that says what made the pull request.
  try=$(gh pr view "$number" -R "$repo" --json body --jq .body | tr -d '\r' |
    awk '/^#+ /{on = tolower($0) ~ /^#+ to try/; next} /^🤖/{on = 0} on && NF')
  echo "  #$number"
  echo "${try:-its description does not say}" | sed 's/^/    /'
done < <(sed -n 's/.*(#\([0-9]*\))$/\1/p' <<<"$changes")

echo
raise=
Tools/podrace/check-link-compat.sh "$last" "$main" 2>&1 || raise=1

[ "${1-}" != --list ] || exit 0
if [ "$(Tools/podrace/release-gate.py "$last" "$main")" != release ]; then
  echo "There's nothing to put out." >&2
  exit 1
fi

# Pull requests are checked one by one, so two that pass alone can still break main together.
# GitHub takes a few seconds to start them after a merge.
for _ in {1..12}; do
  run=$(gh run list -R "$repo" -w podrace-checks.yml -b main -c "$main" -L 1 --json databaseId --jq '.[].databaseId')
  if [ -n "$run" ]; then break; fi
  sleep 5
done
if [ -z "$run" ]; then
  echo "main's checks haven't started for $main. Try again in a minute." >&2
  exit 1
fi
if ! gh run watch "$run" -R "$repo" --exit-status >/dev/null; then
  echo "main's checks failed: https://github.com/$repo/actions/runs/$run" >&2
  exit 1
fi

# The commit is made from main without touching this checkout. When it's merged, start again from the new main.
if [ -n "$raise" ]; then
  lib=Launcher/proto/src/lib.rs
  before=$(git show "$last:$lib" | sed -n 's/^pub const LINK_COMPAT: u32 = \([0-9]*\);$/\1/p')
  number=$((before + 1))
  title="build: raise LINK_COMPAT to $number for $next"
  # One that an earlier try left open.
  branch=$(gh pr list -R "$repo" --json headRefName --jq "
    [.[].headRefName | select(startswith(\"build/link-compat-$number-\"))][0] // empty")
  if [ -z "$branch" ]; then
    branch=build/link-compat-$number-${main:0:10}
    index=$(mktemp -u)
    blob=$(git show "$main:$lib" |
      sed "s/^pub const LINK_COMPAT: u32 = [0-9]*;$/pub const LINK_COMPAT: u32 = $number;/" | git hash-object -w --stdin)
    GIT_INDEX_FILE=$index git read-tree "$main"
    GIT_INDEX_FILE=$index git update-index --cacheinfo "100644,$blob,$lib"
    tree=$(GIT_INDEX_FILE=$index git write-tree)
    rm -f "$index"
    commit=$(git commit-tree "$tree" -p "$main" -m "$title")
    git push -q origin "$commit:refs/heads/$branch"
    gh pr create -R "$repo" --base main --head "$branch" --title "$title" \
      --body "Co-op changed since ${last#podrace-v}, so both players need $next. Made by \`Tools/podrace/publish-beta.sh\`."
  fi
  gh pr merge "$branch" -R "$repo" --auto --squash
  echo "Waiting for it to merge."
  while true; do
    state=$(gh pr view "$branch" -R "$repo" --json state,statusCheckRollup --jq '
      if any(.statusCheckRollup[]; .conclusion == "FAILURE" or .conclusion == "TIMED_OUT") and .state == "OPEN"
      then "FAILED" else .state end')
    case "$state" in
      MERGED) break ;;
      OPEN) sleep 10 ;;
      *) echo "$title: $state. See to it, then run this again." >&2; exit 1 ;;
    esac
  done
  exec Tools/podrace/publish-beta.sh
fi

if ! Tools/podrace/check-room-server.sh "$main"; then
  if [ "$(git rev-parse HEAD:Launcher/cloudflare)" != "$(git rev-parse "$main:Launcher/cloudflare")" ]; then
    echo "This checkout's Launcher/cloudflare isn't main's. Run this from an up-to-date main." >&2
    exit 1
  fi
  echo "Deploying it from main."
  (cd Launcher/cloudflare && npm ci && npm run deploy)
fi

# The workflow builds main as it is now, so what was merged meanwhile has to be listed and checked too.
git fetch -q origin main
if [ "$(git rev-parse origin/main)" != "$main" ]; then
  echo "main has moved on. Starting again."
  exec Tools/podrace/publish-beta.sh
fi

gh workflow run podrace-release.yml -R "$repo" --ref main -f beta=true
echo "Building $next: https://github.com/$repo/actions/workflows/podrace-release.yml"
