/* Official Xbox 360 PE32/XEX2-compatible PowerPC Big-Endian Linker Script.
 *
 * Memory layout (base = 0x8200_0000, 64 KiB page granularity matching Xbox 360 XEX heap):
 *   0x8200_0000 .. 0x8200_FFFF : PE32 MZ/NT/Section headers + XEX2 IAT slots (injected by elf2xex)
 *   0x8201_0000 .. 0x8201_01FF : Official Xbox 360 Import Thunks (xboxkrnl.exe + xam.xex, 16 B each)
 *   0x8201_0200 .. <64K align> : .text (_start + Rust PowerPC machine code) [XEX_SECTION_CODE]
 *   <next 64 KiB page>         : .rodata, .data, .bss                       [XEX_SECTION_DATA]
 */

ENTRY(_start)

SECTIONS
{
  . = 0x82010200;

  .text ALIGN(0x10) : {
    KEEP(*(.text._start))
    *(.text .text.*)
  }

  /* Start read-only & writable data on a fresh 64 KiB XEX2 page boundary */
  . = ALIGN(0x10000);

  .rodata : {
    *(.rodata .rodata.* .sdata2 .sdata2.*)
  }

  .data ALIGN(0x10) : {
    *(.data .data.* .sdata .sdata.*)
  }

  .bss ALIGN(0x10) : {
    __bss_start = .;
    *(.bss .bss.* .sbss .sbss.* COMMON)
    __bss_end = .;
  }

  /DISCARD/ : {
    *(.comment)
    *(.eh_frame*)
    *(.note*)
  }
}
