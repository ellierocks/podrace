ENTRY(hook)
SECTIONS {
  . = 0x80001820;
  .text : { *(.text.start) *(.text.init) *(.text*) *(.rodata*) *(.data*) *(.bss*) }
  ASSERT(. <= 0x80002980, "resident code overlaps journal")
  /DISCARD/ : { *(.eh_frame*) *(.comment*) }
}
