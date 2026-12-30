/* Xbox 360 PowerPC Xenon XEX2 Memory Layout (Base = 0x8200_0000) */
ENTRY(_start)

SECTIONS
{
    . = 0x82000000;

    .text : ALIGN(4) {
        KEEP(*(.text._start))
        *(.text .text.*)
    }

    .rodata : ALIGN(16) {
        *(.rodata .rodata.*)
        *(.sdata2 .sdata2.*)
    }

    .data : ALIGN(16) {
        *(.data .data.*)
        *(.sdata .sdata.*)
        *(.got .got.*)
        *(.got2 .got2.*)
    }

    .bss : ALIGN(16) {
        __bss_start = .;
        *(.bss .bss.*)
        *(.sbss .sbss.*)
        *(COMMON)
        . = ALIGN(16);
        __bss_end = .;
    }

    __image_end = .;
}
