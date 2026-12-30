#!/usr/bin/env bash
# Puts Ubuntu's ffmpeg and ffprobe in DIR with the libraries they load, for the launcher's tests of
# saving a run as a video: Tools/podrace/test-ffmpeg.sh DIR
#
# The FFmpeg that ships can't check its own videos: it has no H.264 decoder and no ffprobe. Installing
# Ubuntu's took over 100 packages and ten seconds or more in each run. The workflow caches DIR instead.
set -euo pipefail
dir=$1
[ ! -x "$dir/ffprobe" ] || exit 0

sudo apt-get update -qq
sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends ffmpeg
rm -rf "$dir"
mkdir -p "$dir/lib"
dir=$(cd "$dir" && pwd)
for name in ffmpeg ffprobe; do
  # glibc's own libraries have to be the machine's.
  ldd "/usr/bin/$name" | sed -n 's/^\s*\S* => \(\/\S*\) .*$/\1/p' |
    grep -Ev '/(ld-linux[^/]*|lib(c|m|mvec|dl|pthread|rt|resolv|util))\.so[^/]*$' |
    xargs -d '\n' cp -L -n -t "$dir/lib"
  cp "/usr/bin/$name" "$dir/lib/$name"
  cat >"$dir/$name" <<EOF
#!/bin/sh
here=\$(dirname "\$0")
LD_LIBRARY_PATH="\$here/lib" exec "\$here/lib/$name" "\$@"
EOF
  chmod +x "$dir/$name"
done
