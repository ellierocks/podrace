ENTRY(hook)
read_pads = 0x800340e0;
EXISelect = 0x801645e0;
EXIDeselect = 0x8016470c;
EXILock = 0x80164da0;
EXIUnlock = 0x80164e94;
PADRead = 0x8016ee88;
SECTIONS {
  . = 0x80001820;
  .text : { *(.text.start) *(.text.init) *(.text*) *(.rodata*) *(.data*) *(.bss*) }
  ASSERT(. <= 0x80002980, "resident code overlaps journal")
  /DISCARD/ : { *(.eh_frame*) *(.comment*) }
}
