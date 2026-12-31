#!/usr/bin/env bash
# Puts out a beta with everything merged into main since the last release. Only when Ellie asks.
#
#   Tools/podrace/publish-beta.sh [--list]
#
# Lists the pull requests that are still open, what players will read under What's new, what each pull request
# says to try, and whether both players have to update. Then it waits for main's checks, deploys the room server
# if it's behind main, and starts the release workflow, which builds both platforms and publishes them. --list
# only lists. Tools/podrace/promote-release.sh makes a beta stable.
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
Tools/podrace/check-link-compat.sh "$last" "$main"

[ "${1-}" != --list ] || exit 0
if [ "$(Tools/podrace/release-gate.py "$last" "$main")" != release ]; then
  echo "There's nothing to put out." >&2
  exit 1
fi

# Pull requests are checked one by one, so two that pass alone can still break main together.
run=$(gh run list -R "$repo" -w podrace-checks.yml -b main -c "$main" -L 1 --json databaseId --jq '.[].databaseId')
if [ -z "$run" ]; then
  echo "main's checks haven't started for $main. Try again in a minute." >&2
  exit 1
fi
if ! gh run watch "$run" -R "$repo" --exit-status >/dev/null; then
  echo "main's checks failed: https://github.com/$repo/actions/runs/$run" >&2
  exit 1
fi

if ! Tools/podrace/check-room-server.sh "$main"; then
  if [ "$(git rev-parse HEAD:Launcher/cloudflare)" != "$(git rev-parse "$main:Launcher/cloudflare")" ]; then
    echo "This checkout's Launcher/cloudflare isn't main's. Run this from an up-to-date main." >&2
    exit 1
  fi
  echo "Deploying it from main."
  (cd Launcher/cloudflare && npm ci && npm run deploy)
fi

gh workflow run podrace-release.yml -R "$repo" --ref main -f beta=true
echo "Building $next: https://github.com/$repo/actions/workflows/podrace-release.yml"
