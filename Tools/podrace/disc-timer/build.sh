#!/usr/bin/env bash
# Builds lsw1-disc-timer.dol into the folder given, or here. Needs podman. The compiler is
# devkitPro's own image, which gets no network and sees nothing but a copy of these sources.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$(realpath "${1:-$here}")
image=docker.io/devkitpro/devkitppc@sha256:04bab308c032848c1ca5a09c02b4aaa4d505efd7996aab05b9a4eb15231b2868
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
cp "$here/main.c" "$here/console.h" "$work"
python3 "$here/table.py" build -o "$work/table.bin"
podman run --rm --network none -v "$work:/work:Z" -w /work "$image" bash -euc '
  ogc=$DEVKITPRO/libogc
  machine="-DGEKKO -DHW_DOL -mogc -mcpu=750 -meabi -mhard-float"
  echo ".section .rodata; .balign 32; .global table; table: .incbin \"table.bin\"" > table.s
  $DEVKITPPC/bin/powerpc-eabi-gcc $machine -O2 -std=gnu11 -Wall -Wextra -Werror \
    -I$ogc/include main.c table.s -L$ogc/lib/cube -lfat -logc -lm -o tool.elf
  $DEVKITPRO/tools/bin/elf2dol tool.elf tool.dol'
cp "$work/tool.dol" "$out/lsw1-disc-timer.dol"
echo "$out/lsw1-disc-timer.dol"
