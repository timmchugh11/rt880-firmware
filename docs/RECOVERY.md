# Getting back

The radio's own bootloader is never written, so these work whatever state the firmware is in.

**It doesn't start, or an install stopped.** Switch the radio **off** first: the bootloader keeps count of what it was sent, and only a restart clears that. Then the steps
of a first install ([INSTALL.md](INSTALL.md)).

**Back to Radtel's firmware.** You can go back, and forth again: V1.16 was put back on one radio and works ([below](#tried-and-not)). Use Radtel's own update program and firmware file, both from Radtel: radio off, hold PTT, switch on, and send it. Or with
this project's tool, if the file is a plain image of 246 KB (251,904 bytes): `python tools/rt880_flash.py PORT FILE.bin --recover --other`. RT880 Console does it under
**First install and Recover**. Your stock channels are where they were. This firmware's own data stays in a part of the flash memory that stock doesn't use.

- **Let go of PTT as soon as it says it is erasing.** The other firmware starts by itself at the end, and transmits if PTT is still held.
- **Always with PTT held at switch-on, never from the running firmware.** An update from the running firmware leaves PTT reading as pressed until the radio is switched off. This
  firmware puts that right when it starts. Another one starts as if you held PTT, and may transmit. The tools refuse that way now. `rt880_flash.py` from before 26 December 2026
  and RT880 Console up to 0.4.1 allowed it: if you used it, switch the radio off and on at once.
- **Hold no other key at switch-on.** Two others make Radtel's V1.16 rewrite the factory calibration (read in its code, not tried).

**It keeps restarting.** After three crashes in a row it stops, with the transmitter off. Switch it off and on; if it happens again, install again.

**The radio stays dark after a crash or a flat battery while PTT was held.** The bootloader saw PTT and is waiting for an update. Let go, switch off and on.

**Names and frequencies in a plain font, and About says "Fonts missing".** `python tools/rt880_flash.py PORT FILE.bin --fonts`

**A screen says "Page missing: install again".** Its code isn't on the flash memory. The same command puts it there, from the file that was installed: `python tools/rt880_flash.py PORT FILE.bin --fonts`

**The installer says the radio already has some data where the screens' code or the fonts go.** It may be settings or records that were saved on the radio before this firmware was installed:
installing doesn't clear them. A write that was cut short can leave some too. It is never written over unasked. The firmware is installed by then and receives, but without what belongs there: most
menu pages say "Page missing", or names are in the plain font.

- **To replace it:** type `yes` when `rt880_flash.py` asks, or press **Save a copy…** and then **Replace it** on RT880 Console's Firmware page. The data is gone from the radio then. A copy is saved on the computer first
  (`rt880-old-data-….json`: where each block was, and what was in it), but no tool here puts it back. This firmware's own channels and settings are somewhere else and stay, and so does the calibration.
- **To leave it:** answer anything else. The same command with `--fonts`, or **Write what is missing**, asks again later.

## What this firmware never writes

The factory calibration (SPI flash 0x000000 and 0x001000), the bootloader, the processor's option bytes, the stock firmware's data. Its driver refuses
them, and where its own area holds something it doesn't know it saves nothing there. The fonts have an area of their own (0x0F4000-0x0FBFFF), and the screens' code three (0x3DD000-0x3FEFFF, 0x343000-0x351FFF, 0x0C6000-0x0D1FFF):
the installer looks at them first, and writes nothing over something that isn't this firmware's.

**A copy of the calibration** is still worth having. With this firmware running: `python tools/rt880_link.py PORT read 0x0 0x2000` prints it. Keep it to
yourself: it is your radio's own.

## Tried, and not

Going from this firmware to a newer one over the cable: done many times, read back the same. With PTT held at switch-on, which is how a first install goes: several times, once
over Radtel's V1.16. A radio that never had this firmware on it hasn't been tried with this version. An install broken off
and tried again: once on the radio, the rest against a model of the bootloader.

Going back to Radtel's firmware from this one: twice, on 26 December 2026. The first time V1.16 went in with `rt880_flash.py`, started, had its channels and received. Then a newer build of this firmware went back over it, with
PTT held: read back the same, and its channels, settings, fonts and screens, and the factory calibration, were the same to the byte as before V1.16. Stock had changed 6 bytes on the flash memory, in its own settings. V1.16 itself was sent the way the tool now refuses, from the running firmware, and the radio was switched off and on right after; whether it transmitted before that wasn't measured.
The second time V1.16 went in with PTT held at switch-on, the way the tool sends it now: it started by itself, not transmitting, and received. The tool sent nothing until the radio, which was waiting in its bootloader, had been switched off.
**Not tried:** sending it from RT880 Console, and Radtel's own program.
