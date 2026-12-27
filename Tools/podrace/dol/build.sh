#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$(realpath "${1:-$here}")
image=docker.io/devkitpro/devkitppc@sha256:04bab308c032848c1ca5a09c02b4aaa4d505efd7996aab05b9a4eb15231b2868
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
cp "$here/main.c" "$here/stage.c" "$here/../disc-timer/console.h" "$work"
podman run --rm --network none -v "$work:/work:Z" -w /work "$image" bash -euc '
  ogc=$DEVKITPRO/libogc
  machine="-DGEKKO -DHW_DOL -mogc -mcpu=750 -meabi -mhard-float"
  $DEVKITPPC/bin/powerpc-eabi-gcc $machine -Os -Wall -Wextra -Werror -nostdlib -ffreestanding \
    -msdata=none -Wl,-Ttext=0x81000000,-e,start stage.c -o stage.elf
  $DEVKITPPC/bin/powerpc-eabi-nm stage.elf | grep -q "^81000000 T start$"
  $DEVKITPPC/bin/powerpc-eabi-objcopy -O binary stage.elf stage.bin
  echo ".section .rodata; .global stage,stage_end; stage: .incbin \"stage.bin\"; stage_end:" > stage.s
  $DEVKITPPC/bin/powerpc-eabi-gcc $machine -O2 -std=gnu11 -Wall -Wextra -Werror \
    -I$ogc/include main.c stage.s -L$ogc/lib/cube -lfat -logc -lm -o tool.elf
  $DEVKITPRO/tools/bin/elf2dol tool.elf tool.dol'
cp "$work/tool.dol" "$out/podrace.dol"
echo "$out/podrace.dol"
