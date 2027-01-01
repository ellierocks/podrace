#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
out=$(realpath "${1:-$here}")
mkdir -p "$out"
engine=${CONTAINER_ENGINE:-}
if [[ -z "$engine" ]]; then
  if command -v podman >/dev/null; then engine=podman; else engine=docker; fi
fi
image=docker.io/devkitpro/devkitppc@sha256:04bab308c032848c1ca5a09c02b4aaa4d505efd7996aab05b9a4eb15231b2868
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
cp "$here/main.c" "$here/stage.c" "$here/../disc-timer/console.h" "$here"/{script.h,load-test.h,card.c,test-device.h,resident.c,resident.ld,journal.h} "$work"
case "${2:-}" in
  "") flags=; name=podrace ;;
  --test-image) flags="-DMAILBOX -DSCRIPT"; name=podrace-test ;;
  --test-attempts) flags="-DMAILBOX -DSCRIPT -DATTEMPTS"; name=podrace-attempts ;;
  --control) flags="-DMAILBOX -DSCRIPT -DCONTROL_RUN"; name=podrace-control ;;
  --test-loads) flags="-DMAILBOX -DDIRECT -DTEST_STARTS=MEM(0x800029f8) -DFIRST_PART=MEM(0x800029fc)"; name=podrace-test-loads ;;
  *) echo "Unknown build variant" >&2; exit 1 ;;
esac
volume="$work:/work"
if [[ ${engine##*/} == podman ]]; then volume+=:Z; fi
"$engine" run --rm --network none -e flags="$flags" -v "$volume" -w /work "$image" bash -euc '
  ogc=$DEVKITPRO/libogc

  machine="-DGEKKO -DHW_DOL -mcpu=750 -meabi -mhard-float"
  # Keep the resident below the fixed journal without using a switch jump table.
  $DEVKITPPC/bin/powerpc-eabi-gcc $machine -Os -Wall -Wextra -Werror -nostdlib -ffreestanding \
    -msdata=none -fno-tree-loop-optimize -fno-ipa-cp -fno-move-loop-invariants -fno-jump-tables -fno-guess-branch-probability $flags -Wl,-T,resident.ld resident.c -lgcc -o resident.elf
  $DEVKITPPC/bin/powerpc-eabi-objcopy -O binary resident.elf resident.bin
  setup=$($DEVKITPPC/bin/powerpc-eabi-nm resident.elf | grep " T setup" | cut -d" " -f1)
  $DEVKITPPC/bin/powerpc-eabi-nm resident.elf | grep -q "^80001820 T hook$"
  echo ".section .rodata; .global resident,resident_end; resident: .incbin \"resident.bin\"; resident_end:" > resident.s
  $DEVKITPPC/bin/powerpc-eabi-gcc $machine -mogc -Os -DSETUP=0x$setup -Wall -Wextra -Werror -nostdlib -ffreestanding \
    -msdata=none -Wl,-Ttext=0x81000000,-e,start stage.c -o stage.elf
  $DEVKITPPC/bin/powerpc-eabi-nm stage.elf | grep -q "^81000000 T start$"
  $DEVKITPPC/bin/powerpc-eabi-objcopy -O binary stage.elf stage.bin
  echo ".section .rodata; .global stage,stage_end; stage: .incbin \"stage.bin\"; stage_end:" > stage.s
  $DEVKITPPC/bin/powerpc-eabi-gcc $machine -mogc -O2 -std=gnu11 -Wall -Wextra -Werror \
    -I$ogc/include $flags card.c main.c stage.s resident.s -L$ogc/lib/cube -lfat -logc -lm -o tool.elf
  $DEVKITPRO/tools/bin/elf2dol tool.elf tool.dol'
cp "$work/tool.dol" "$out/$name.dol"
echo "$out/$name.dol"
