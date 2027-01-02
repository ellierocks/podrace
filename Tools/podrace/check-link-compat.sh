#!/usr/bin/env bash
# Checks that each game's number in Launcher/proto/src/lib.rs (GC_LINK_COMPAT, PC_LINK_COMPAT) went up if its
# co-op isn't the last release's. Launchers that send the same number run together whatever their versions, so a
# release that changes co-op without a raise lets two different games link and desync, and a raise without a
# change stops players who could have played.
#
#   Tools/podrace/check-link-compat.sh [PREVIOUS [REF]]             fails if a game needs a room test or a raise
#   Tools/podrace/check-link-compat.sh --untested [PREVIOUS [REF]]  prints those games, gc or pc
#   Tools/podrace/check-link-compat.sh --digest GAME [REF]          what test-link-compat.py tested, for the list
#
# REF defaults to HEAD, PREVIOUS to the last podrace-v* tag before it. A game whose files are all the last
# release's has nothing to test. Replay, video and display code is in the same files and programs as co-op, so
# when any of them changed, a room between the two builds says whether co-op did: test-link-compat.py plays it.
# What stayed the same is listed in link-compat-tested.txt, and then the number stays. publish-beta.sh does
# all of this, so pull requests leave the numbers alone.
set -euo pipefail

root=$(git rev-parse --show-toplevel)
lib=Launcher/proto/src/lib.rs

# The files that a game runs in a room, from a list of paths.
#
# GameCube: everything but docs, art, T3 Code's settings, CI and release tools, the Podrace Dolphin window, unit
# tests, the MSVC precompiled header (build speed only) and the launcher, except game.rs, which sets up the emulator.
# PC: Launcher/pc, which runs inside the game, and the two libraries built into it. Its tests and scripts aren't
# co-op, and neither are its mods and examples: a room compares those one by one.
co_op() {
  case $1 in
    gc)
      sed -E '\|^Launcher/podrace/src/game\.rs$|b; \|^Launcher/|d' |
        grep -v -E '(\.md$|^t3\.json$|^assets/|^\.github/|^Tools/podrace/|^Tools/podrace-package-linux\.sh$|^Source/UnitTests/|^Source/PCH/|^Source/Core/DolphinQt/|^Source/Android/)' || true
      ;;
    pc)
      grep -E '^(Launcher/pc|Externals/mbedtls|Externals/zstd)/' |
        grep -v -E '(-test\.c|\.py|\.md)$|^Launcher/pc/((test-)?mods|examples)/' || true
      ;;
    *) echo "The games are gc and pc." >&2; return 1 ;;
  esac
}

# One checksum of all of a game's files in a commit.
digest() {
  local files
  files=$(git -C "$root" ls-tree -r --name-only "$2" | co_op "$1")
  git -C "$root" ls-tree -r "$2" | awk -F '\t' 'NR == FNR { want[$0]; next } $2 in want { print }' <(echo "$files") - |
    sha256sum | cut -c1-40
}

# Releases up to 1.2.3 have one number for both games.
number() {
  local text name
  text=$(git -C "$root" show "$2:$lib" 2>/dev/null || true)
  for name in "${1^^}_LINK_COMPAT" LINK_COMPAT; do
    sed -n "s/^pub const $name: u32 = \([0-9][0-9]*\);$/\1/p" <<<"$text" | grep . && return
  done
  true
}

if [ "${1-}" = --digest ]; then
  digest "$2" "${3:-HEAD}"
  exit 0
fi
untested=
if [ "${1-}" = --untested ]; then
  untested=1
  shift
fi
ref=${2:-HEAD}
prev=${1:-$(git describe --tags --abbrev=0 --match 'podrace-v*' "$ref^")}
tested=$(git -C "$root" show "$ref:Tools/podrace/link-compat-tested.txt" 2>/dev/null || true)
failed=

for game in gc pc; do
  case $game in gc) name=GameCube ;; pc) name=PC ;; esac
  const=${game^^}_LINK_COMPAT
  now=$(number "$game" "$ref")
  before=$(number "$game" "$prev")
  if [ -z "$now" ]; then
    echo "No $const in $ref's $lib." >&2
    exit 1
  fi
  if [ -z "$before" ]; then
    [ -n "$untested" ] || echo "$name: $const is $now, the first since $prev."
    continue
  fi
  if [ "$now" -lt "$before" ]; then
    echo "$name: $const went down from $before ($prev) to $now ($ref)." >&2
    exit 1
  fi
  if [ "$now" -gt "$before" ]; then
    [ -n "$untested" ] || echo "$name: $const went from $before to $now, so both players need this release."
    continue
  fi
  files=$(digest "$game" "$ref")
  if [ "$files" = "$(digest "$game" "$prev")" ]; then
    [ -n "$untested" ] || echo "$name: co-op is as in $prev, and $const stays $now, so this release runs with it."
  elif grep -qxF "$game $now $files" <<<"$tested"; then
    [ -n "$untested" ] ||
      echo "$name: a room with the last release stayed the same, and $const stays $now, so this release runs with it."
  elif [ -n "$untested" ]; then
    echo "$game"
  else
    failed=1
    echo "$name: files that co-op runs changed since $prev. A room between the two decides whether both players" >&2
    echo "have to update: Tools/podrace/test-link-compat.py $game, which publish-beta.sh runs. What changed:" >&2
    git -C "$root" diff --no-renames --name-only "$prev" "$ref" | co_op "$game" | sed 's/^/  /' >&2
  fi
done
[ -z "$failed" ]
