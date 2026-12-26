/* The RT-880's application slot as nicFW and the stock firmware use it: after the stock bootloader (0x08000000,
 * 10 KB, never written), 246 blocks of 1 KB from 0x08002800, flashed by the stock bootloader (RMS, PTT held at
 * power-on). The stack's top is 0x2000B000: the 4 KB above are the window that screens kept on the SPI flash run in
 * (app/src/overlay.rs).
 * cargo's own link has those screens still in the program flash, more than the slot holds: FLASH is longer for it.
 * tools/pages.py then links with the real 246K, which is what an image has to fit. */
MEMORY
{
  FLASH : ORIGIN = 0x08002800, LENGTH = 512K
  RAM   : ORIGIN = 0x20000000, LENGTH = 44K
}

/* The pixels of three text fonts (ferrite-ui/src/textpix.rs): in the ELF, for tools/pages.py, not in the image. */
SECTIONS
{
  .text_font.0 0 (INFO) : { KEEP(*(.text_font.0)) }
  .text_font.1 0 (INFO) : { KEEP(*(.text_font.1)) }
  .text_font.2 0 (INFO) : { KEEP(*(.text_font.2)) }
}
INSERT AFTER .rodata;
