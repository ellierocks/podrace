#!/bin/bash
# Builds the FFmpeg that comes with Podrace and puts it in OUTDIR as ffmpeg (or ffmpeg.exe), with
# ffmpeg-LICENSE.txt. Save as video… runs it (Launcher/podrace/src/video.rs), and finds it beside the launcher.
#
# It has only what that needs, which keeps it to a few megabytes: the games' raw pictures and sound in, H.264
# from a graphics card (NVIDIA, AMD) or from x264, AAC, and MP4 out. AAC also on its own (ADTS), out and in: a
# long run's sound is encoded in shares by several at once, and their frames are put together. That needs the
# AAC decoder too: without it FFmpeg doesn't find out the rate of the sound it reads back. With x264 it is
# under the GNU GPL v2 or later, as Podrace is. Every source is pinned by SHA-256.
#
# One file of Podrace's own is built into it, ffmpeg/podrace_ring.c beside this script: it reads the games'
# pictures from the memory they are left in, which saves copying each one through a pipe.
#
#   Tools/podrace/build-ffmpeg.sh linux|windows OUTDIR
#
# Needs curl, make, nasm, pkg-config and a C compiler: the system's for linux, and for windows llvm-mingw's
# x86_64-w64-mingw32-clang on PATH (Tools/podrace/fetch-llvm-mingw.sh).
set -euo pipefail
export LC_ALL=C

TARGET="${1:?usage: build-ffmpeg.sh linux|windows OUTDIR}"
OUT="${2:?usage: build-ffmpeg.sh linux|windows OUTDIR}"

FFMPEG=9.1
FFMPEG_SHA256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
# The stable branch.
X264=b35605ace3ddf7c1a5d67a2eb553f034aef41d55
X264_SHA256=6eeb82934e69fd51e043bd8c5b0d152839638d1ce7aa4eea65a3fedcf83ff224
# The oldest that FFmpeg takes, so that a driver from 2021 on still encodes.
NVIDIA=11.1.5.3
NVIDIA_SHA256=2974b91062197e0527dffa3aadd8fe3bfa6681ae45f5ff9181bc0ca6479abd59
AMF=1.5.3
AMF_SHA256=0f521ad98041f8001147cded4a660127f18b1c27a801a5cd691bda1fa48381be

fail() {
  echo "build-ffmpeg: $*" >&2
  exit 1
}

case "$TARGET" in
linux)
  NAME=ffmpeg
  X264_CROSS=()
  FFMPEG_CROSS=(--extra-ldflags=-static-libgcc)
  ;;
windows)
  NAME=ffmpeg.exe
  HOST=x86_64-w64-mingw32
  command -v "$HOST-clang" >/dev/null || fail "needs $HOST-clang on PATH (Tools/podrace/fetch-llvm-mingw.sh)"
  X264_CROSS=("--host=$HOST" "--cross-prefix=$HOST-")
  FFMPEG_CROSS=(--enable-cross-compile --target-os=mingw32 --arch=x86_64 "--cross-prefix=$HOST-" "--cc=$HOST-clang"
    --pkg-config=pkg-config --disable-pthreads --enable-w32threads --extra-ldflags=-static)
  ;;
*) fail "the target is linux or windows, not $TARGET" ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
# What it is built from is written beside it. Asked to build from the same again, this leaves OUT as it is.
BUILT_BY="$TARGET $(cat "$HERE/build-ffmpeg.sh" "$HERE"/ffmpeg/* | sha256sum | cut -d' ' -f1)"
if [ -x "$OUT/$NAME" ] && [ "$(cat "$OUT/built-by" 2>/dev/null)" = "$BUILT_BY" ]; then
  echo "FFmpeg $FFMPEG for $TARGET is in $OUT already"
  exit 0
fi
for tool in curl make nasm pkg-config sha256sum tar; do
  command -v "$tool" >/dev/null || fail "needs $tool"
done
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
DEPS="$WORK/deps"
mkdir -p "$DEPS/include" "$DEPS/lib/pkgconfig"
JOBS="$(nproc)"

# fetch URL SHA256 FILE: downloads it and checks it.
fetch() {
  curl -fsSL --retry 3 -o "$WORK/$3" "$1"
  echo "$2  $WORK/$3" | sha256sum -c - >/dev/null || fail "$1 isn't the file that was pinned"
  mkdir -p "$WORK/${3%%.*}"
  tar -xf "$WORK/$3" -C "$WORK/${3%%.*}" --strip-components=1
}

fetch "https://ffmpeg.org/releases/ffmpeg-$FFMPEG.tar.xz" "$FFMPEG_SHA256" ffmpeg.tar.xz
# Podrace's reader goes beside FFmpeg's own, and is named where configure and make look for them.
cp "$HERE/ffmpeg/podrace_ring.c" "$WORK/ffmpeg/libavformat/podrace_ring.c"
sed -i '/^extern const FFInputFormat  *ff_rawvideo_demuxer;/a extern const FFInputFormat  ff_podrace_ring_demuxer;' \
  "$WORK/ffmpeg/libavformat/allformats.c"
sed -i '/^OBJS-\$(CONFIG_RAWVIDEO_DEMUXER)/a OBJS-$(CONFIG_PODRACE_RING_DEMUXER)       += podrace_ring.o' \
  "$WORK/ffmpeg/libavformat/Makefile"
grep -q podrace_ring "$WORK/ffmpeg/libavformat/allformats.c" && grep -q podrace_ring "$WORK/ffmpeg/libavformat/Makefile" ||
  fail "FFmpeg $FFMPEG names its readers somewhere else now"
fetch "https://code.videolan.org/videolan/x264/-/archive/$X264/x264-$X264.tar.bz2" "$X264_SHA256" x264.tar.bz2
fetch "https://github.com/FFmpeg/nv-codec-headers/releases/download/n$NVIDIA/nv-codec-headers-$NVIDIA.tar.gz" \
  "$NVIDIA_SHA256" nvidia.tar.gz
fetch "https://github.com/GPUOpen-LibrariesAndSDKs/AMF/releases/download/v$AMF/AMF-headers-v$AMF.tar.gz" \
  "$AMF_SHA256" amf.tar.gz

# The graphics cards' encoders are headers alone: their libraries come with the drivers and are loaded when
# an encoder is tried.
make -C "$WORK/nvidia" install "PREFIX=$DEPS" >/dev/null
cp -R "$WORK/amf/AMF" "$DEPS/include/AMF"

# x264, for a computer whose graphics card encodes nothing: eight bits and 4:2:0, which is all the games send.
(
  cd "$WORK/x264"
  ./configure "--prefix=$DEPS" --enable-static --enable-pic --disable-cli --disable-opencl --disable-avs \
    --disable-swscale --disable-lavf --disable-ffms --disable-gpac --disable-lsmash \
    --bit-depth=8 --chroma-format=420 "${X264_CROSS[@]}" >/dev/null
  make -j"$JOBS" install >/dev/null
)

CONFIGURE=(
  --disable-everything --disable-autodetect --disable-doc --disable-debug --disable-network
  --disable-ffplay --disable-ffprobe --disable-avdevice
  --enable-gpl --enable-libx264 --enable-ffnvcodec --enable-nvenc --enable-cuda --enable-amf
  --enable-encoder=libx264,h264_nvenc,h264_amf,aac
  --enable-decoder=rawvideo,wrapped_avframe,pcm_s16le,aac
  --enable-demuxer=rawvideo,podrace_ring,pcm_s16le,concat,mov,aac
  --enable-muxer=mp4,null,adts
  --enable-parser=h264,aac
  --enable-bsf=h264_mp4toannexb,extract_extradata,aac_adtstoasc
  --enable-protocol=file,pipe
  --enable-filter=scale,format,aformat,aresample,null,anull
)
(
  cd "$WORK/ffmpeg"
  PKG_CONFIG_LIBDIR="$DEPS/lib/pkgconfig" ./configure "--prefix=$DEPS" --pkg-config-flags=--static \
    "--extra-cflags=-I$DEPS/include" "--extra-ldflags=-L$DEPS/lib" \
    "${CONFIGURE[@]}" "${FFMPEG_CROSS[@]}" >/dev/null
  make -j"$JOBS" "$NAME" >/dev/null
)

BUILT="$WORK/ffmpeg/$NAME"
[ -s "$BUILT" ] || fail "no $NAME was built"
if [ "$TARGET" = linux ]; then
  strip --strip-unneeded "$BUILT"
  # Only what every Linux has: nothing that only the build machine does.
  FOREIGN="$(readelf -d "$BUILT" | sed -n 's/.*(NEEDED).*\[\(.*\)\]$/\1/p' |
    grep -Ev '^(libc|libm|libdl|libpthread|librt|ld-linux-x86-64)\.so' || true)"
else
  "$HOST-strip" --strip-unneeded "$BUILT"
  # Only Windows' own libraries.
  FOREIGN="$("$HOST-objdump" -p "$BUILT" | sed -n 's/^\s*DLL Name: \(.*\)$/\1/p' |
    grep -Eiv '^(kernel32|msvcrt|advapi32|bcrypt|ole32|oleaut32|psapi|shell32|shlwapi|user32|gdi32|ntdll|api-ms-win-[a-z0-9-]+)\.dll$' || true)"
fi
[ -z "$FOREIGN" ] || fail "$NAME needs libraries a player may not have:
$FOREIGN"

install -m 755 "$BUILT" "$OUT/$NAME"
{
  cat <<EOF
The ffmpeg beside this file is FFmpeg $FFMPEG (https://ffmpeg.org), built with x264 and so under the GNU General
Public License, version 2 or later. That licence is in COPYING, beside this file. Podrace runs it as a
program of its own to save a run as a video.

It was built by Tools/podrace/build-ffmpeg.sh in Podrace's source, with one file added that is Podrace's own
(Tools/podrace/ffmpeg/podrace_ring.c there, which reads pictures from memory and is under FFmpeg's licence, the
GNU LGPL v2.1 or later), and otherwise unmodified, from:

  FFmpeg $FFMPEG
    https://ffmpeg.org/releases/ffmpeg-$FFMPEG.tar.xz
  x264, commit $X264 (GNU GPL v2 or later)
    https://code.videolan.org/videolan/x264/-/archive/$X264/x264-$X264.tar.bz2
  NVIDIA's encoder headers, nv-codec-headers $NVIDIA (MIT)
    https://github.com/FFmpeg/nv-codec-headers/releases/download/n$NVIDIA/nv-codec-headers-$NVIDIA.tar.gz
  AMD's encoder headers, AMF $AMF (MIT)
    https://github.com/GPUOpen-LibrariesAndSDKs/AMF/releases/download/v$AMF/AMF-headers-v$AMF.tar.gz

with these options:

  ${CONFIGURE[*]}

It makes H.264 video and AAC sound. Their patents are their holders', and this licence grants none.

----------------------------------------------------------------------------------------------------
FFmpeg's own statement of its licence
----------------------------------------------------------------------------------------------------

EOF
  cat "$WORK/ffmpeg/LICENSE.md"
  rule="$(printf -- '-%.0s' {1..100})"
  # The headers carry their licences themselves, at the top of each.
  printf '\n%s\n%s\n%s\n\n' "$rule" "The licence of NVIDIA's encoder headers" "$rule"
  awk '{ print } /\*\// { exit }' "$WORK/nvidia/include/ffnvcodec/nvEncodeAPI.h"
  printf '\n%s\n%s\n%s\n\n' "$rule" "The licence of AMD's encoder headers" "$rule"
  awk '!/^\/\// { exit } { print }' "$WORK/amf/AMF/core/Version.h"
} >"$OUT/ffmpeg-LICENSE.txt"
printf '%s\n' "$BUILT_BY" >"$OUT/built-by"
echo "FFmpeg $FFMPEG for $TARGET in $OUT ($(du -h "$OUT/$NAME" | cut -f1))"
