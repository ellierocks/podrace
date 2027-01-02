#!/usr/bin/env bash
# Puts out a beta with everything merged into main since the last release. Only when Ellie asks.
#
#   Tools/podrace/publish-beta.sh [--list]
#
# Lists the pull requests that are still open, what players will read under What's new, what each pull request
# says to try, and which game's co-op changed or might have. Then it waits for main's checks, plays rooms between
# the last release and main's build for a game whose co-op files changed (test-link-compat.py), raises that game's
# number in main if the two differ or lists main as tested if they don't, deploys the room server if it's behind
# main, and starts the release workflow, which builds both platforms and publishes them. --list only lists.
# Tools/podrace/promote-release.sh makes a beta stable.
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
Tools/podrace/check-link-compat.sh "$last" "$main" 2>&1 || true
untested=$(Tools/podrace/check-link-compat.sh --untested "$last" "$main")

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
if [ -n "$untested" ]; then
  lib=Launcher/proto/src/lib.rs
  list=Tools/podrace/link-compat-tested.txt
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  git show "$main:$lib" >"$work/lib.rs"
  git show "$main:$list" >"$work/tested.txt"
  raised=() same=()
  for game in $untested; do
    const=${game^^}_LINK_COMPAT
    number=$(sed -n "s/^pub const $const: u32 = \([0-9]*\);$/\1/p" "$work/lib.rs")
    result=0
    Tools/podrace/test-link-compat.py "$game" --previous "$last" || result=$?
    case $result in
      0)
        printf '\n# %s with %s.\n%s %s %s\n' "$next" "${last#podrace-v}" "$game" "$number" \
          "$(Tools/podrace/check-link-compat.sh --digest "$game" "$main")" >>"$work/tested.txt"
        same+=("$game")
        ;;
      1)
        sed -i "s/^pub const $const: u32 = [0-9]*;$/pub const $const: u32 = $((number + 1));/" "$work/lib.rs"
        raised+=("$const to $((number + 1))")
        ;;
      *)
        echo "The rooms between $last and main didn't say whether $game co-op changed. See to it, then run this again." >&2
        exit 1
        ;;
    esac
  done
  body=
  title="build: list $next as tested in co-op with ${last#podrace-v}"
  if [ ${#raised[@]} -gt 0 ]; then
    title="build: raise $(printf '%s\n' "${raised[@]}" | paste -sd '+' | sed 's/+/ and /') for $next"
    body="A room between ${last#podrace-v} and \`main\` didn't stay the same, so both players of that game need $next. "
  fi
  if [ ${#same[@]} -gt 0 ]; then
    body+="Rooms between ${last#podrace-v} and \`main\` stayed the same for ${same[*]}, whose number stays. "
  fi
  branch=build/co-op-${main:0:10}
  # An earlier try may have left it open. It's the same main, so the same result.
  if [ -z "$(gh pr list -R "$repo" --head "$branch" --json number --jq '.[].number')" ]; then
    index=$work/index
    GIT_INDEX_FILE=$index git read-tree "$main"
    GIT_INDEX_FILE=$index git update-index --cacheinfo "100644,$(git hash-object -w "$work/lib.rs"),$lib"
    GIT_INDEX_FILE=$index git update-index --cacheinfo "100644,$(git hash-object -w "$work/tested.txt"),$list"
    commit=$(git commit-tree "$(GIT_INDEX_FILE=$index git write-tree)" -p "$main" -m "$title")
    git push -q origin "+$commit:refs/heads/$branch"
    gh pr create -R "$repo" --base main --head "$branch" --title "$title" --body "${body}Made by \`Tools/podrace/publish-beta.sh\`."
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
  rm -rf "$work"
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
