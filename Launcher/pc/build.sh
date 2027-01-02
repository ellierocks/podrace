#!/usr/bin/env bash
set -euo pipefail
mkdir -p "${1:?pass the output directory}"
out=$(cd "$1" && pwd)
# Folders of mods are named from where this was started.
folders=
IFS=: read -ra named <<<"${PODRACE_PC_MOD_FOLDERS:-}"
for folder in "${named[@]}"; do
  folders+=":$(cd "$folder" && pwd)"
done
export PODRACE_PC_MOD_FOLDERS="${folders#:}"
cd "$(dirname "$0")"
ver="${PODRACE_VERSION:-}"
if [ -z "$ver" ] && [ -f ../Cargo.toml ]; then
  ver=$(sed -n 's/^version = "\(.*\)"$/\1/p' ../Cargo.toml | head -n 1)
fi
sha=$(git rev-parse --short HEAD 2>/dev/null || true)
if [ -n "$sha" ]; then
  dirty=""
  if ! git diff --quiet HEAD -- . 2>/dev/null; then
    dirty="-dirty"
  fi
  ver="${ver:+$ver-}$sha$dirty"
fi
: "${ver:=unknown}"
# For unzstd.h. Two builds may start at once.
if [ ! -f ../../Externals/zstd/zstd/lib/zstd.h ]; then
  flock "$(git rev-parse --git-dir)" ../../Tools/podrace/fetch-submodules.sh --only Externals/zstd/zstd >&2
fi
cc=i686-w64-mingw32-clang
flags=(-O2 -Wall -Wextra -Werror)
# Every file is compiled once, several at a time, and the DLL and the test programs are linked from the same
# objects. With ccache, a file that hasn't changed since any earlier build, in any worktree, isn't compiled at all.
launcher=()
if command -v ccache >/dev/null 2>&1; then
  launcher=(ccache)
fi
# Each mod in mods/ on its own, so that mods.py can check what is in it.
objects=$(mktemp -d)
trap 'rm -rf "$objects"' EXIT
python3 mods.py build "$objects"
mkdir "$objects/exe" "$objects/dll" "$objects/test"
# $1: which set of objects, $2: the file, then what this set adds to the flags.
compile() {
  local set=$1 file=$2
  shift 2
  "${launcher[@]}" "$cc" "${flags[@]}" "$@" -c "$file" -o "$objects/$set/${file%.c}.o"
}
running=0
limit=$(nproc)
# Starts a compile, and waits for one to end when $limit are going. A compile that fails ends the build.
start() {
  compile "$@" &
  running=$((running + 1))
  if [ "$running" -ge "$limit" ]; then
    wait -n
    running=$((running - 1))
  fi
}
exe=(runner.c game-start.c watch.c pads.c devices.c)
# Without hooks.c and stats.c, which the DLL has and input-test.exe doesn't have, or has differently.
shared=(link.c seal.c priority.c audit.c cost.c snapshot.c effects.c music.c movie.c pacing.c present.c repair.c replay.c replay-cache.c
  replay-graphics.c replay-saves.c replay-audio.c replay-ui.c replay-art.c replay-write.c replayed.c splits.c video.c soft-sound.c)
shared_after_stats=(ahead.c smooth.c crash.c late.c affinity.c devices.c tour.c code.c mods.c added.c textures.c shot.c show-input.c volume.c)
for file in "${exe[@]}"; do
  start exe "$file" -municode
done
# The library is for seal.c, and the emulator's too.
for file in hooks.c "${shared[@]}" "${shared_after_stats[@]}"; do
  start dll "$file" -I. -I../../Externals/mbedtls/include
done
# Only stats.c reads the version. Keeping it off the other files lets ccache reuse them across commits.
start dll stats.c -I. -DPODRACE_BUILD_VERSION="\"$ver\""
start test stats.c -I.
start test watch.c
for file in game-start-test.c watch-test.c snapshot-test.c soft-sound-test.c video-test.c device-table-test.c; do
  start test "$file"
done
start test input-test.c -I.
start test seal-test.c -I../../Externals/mbedtls/include
# Not through ccache: it has #embed, and the textures it takes in aren't part of what ccache checks.
"$cc" "${flags[@]}" -I. -c "$objects/catalogue.c" -o "$objects/dll/catalogue.o" &
running=$((running + 1))
while [ "$running" -gt 0 ]; do
  wait -n
  running=$((running - 1))
done
built() {
  local set=$1
  shift
  printf "$objects/$set/%s\n" "${@/%.c/.o}"
}
mapfile -t exe_objects < <(built exe "${exe[@]}")
mapfile -t before < <(built dll "${shared[@]}")
mapfile -t after < <(built dll "${shared_after_stats[@]}")
"$cc" -municode "${exe_objects[@]}" \
  -Wl,--large-address-aware -lbcrypt -lshell32 -lws2_32 -lxinput9_1_0 -lhid -lsetupapi -lole32 -o "$out/podrace-pc.exe"
# At an address of its own, so that what replay-cache.c keeps of one game fits the next.
"$cc" -shared "$objects/dll/hooks.o" "${before[@]}" "$objects/dll/stats.o" "${after[@]}" \
  "$objects/dll/catalogue.o" "$objects"/*.o \
  -lgdi32 -lws2_32 -liphlpapi -lbcrypt -lwinmm -lxinput9_1_0 \
  -Wl,--disable-dynamicbase -Wl,--image-base=0x2c000000 -lhid -lsetupapi -lole32 -ldsound -o "$out/podrace-pc.dll"
# Not part of a release: the checks run these on Windows.
"$cc" "$objects/test/game-start-test.o" -lbcrypt -lshell32 -o "$out/game-start-test.exe"
"$cc" -Wl,--large-address-aware "$objects/test/watch-test.o" "$objects/test/watch.o" \
  "$objects/dll/"{crash,late,pacing}.o -lgdi32 -lwinmm -o "$out/watch-test.exe"
"$cc" -Wl,--large-address-aware "$objects/test/snapshot-test.o" "$objects/dll/audit.o" "$objects/dll/cost.o" \
  -o "$out/snapshot-test.exe"
"$cc" "$objects/test/soft-sound-test.o" -o "$out/soft-sound-test.exe"
"$cc" "$objects/test/video-test.o" -o "$out/video-test.exe"
"$cc" "$objects/test/device-table-test.o" -o "$out/device-table-test.exe"
"$cc" "$objects/test/seal-test.o" -o "$out/seal-test.exe"
"$cc" "$objects/test/input-test.o" "${before[@]}" "$objects/test/stats.o" "${after[@]}" \
  "$objects/dll/catalogue.o" "$objects"/*.o \
  -lgdi32 -lws2_32 -liphlpapi -lbcrypt -lwinmm -lxinput9_1_0 \
  -lhid -lsetupapi -lole32 -ldsound -o "$out/input-test.exe"
