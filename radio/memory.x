/* The RT-880's application slot as nicFW and the stock firmware use it: after the stock bootloader (0x08000000,
 * 10 KB, never written), 246 blocks of 1 KB from 0x08002800, flashed by the stock bootloader (RMS, PTT held at
 * power-on). RAM below 0x2000B000: the top 4 KB are left to the bootloaders, as fagci leaves them. */
MEMORY
{
  FLASH : ORIGIN = 0x08002800, LENGTH = 246K
  RAM   : ORIGIN = 0x20000000, LENGTH = 44K
}
