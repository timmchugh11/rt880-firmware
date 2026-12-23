# Getting back

The radio's own bootloader is never written, so these work whatever state the firmware is in.

**It doesn't start, or an install stopped.** Switch the radio **off** first: the bootloader keeps count of what it was sent, and only a restart clears that. Then the steps
of a first install ([INSTALL.md](INSTALL.md)).

**Back to Radtel's firmware.** Use Radtel's own update program and firmware file, both from Radtel: radio off, hold PTT, switch on, and send it. Or with
this project's tool, if the file is a plain image of 246 KB (251,904 bytes): `python tools/rt880_flash.py PORT FILE.bin --recover --other`. Your stock channels are where
they were. This firmware's own data stays in a part of the flash memory that stock doesn't use.

**It keeps restarting.** After three crashes in a row it stops, with the transmitter off. Switch it off and on; if it happens again, install again.

**The radio stays dark after a crash or a flat battery while PTT was held.** The bootloader saw PTT and is waiting for an update. Let go, switch off and on.

**Names and frequencies in a plain font, and About says "Fonts missing".** `python tools/rt880_flash.py PORT FILE.bin --fonts`

**The installer says there is something in the fonts' area that this firmware didn't put there.** The firmware is installed and works, with the plain font.
Please open an issue with what it said: it won't write over data it doesn't know.

## What this firmware never writes

The factory calibration (SPI flash 0x000000 and 0x001000), the bootloader, the processor's option bytes, the stock firmware's data. Its driver refuses
them, and where its own area holds something it doesn't know it saves nothing there. The fonts have an area of their own (0x0F4000-0x0FBFFF): the installer looks at it
first, and writes nothing over something that isn't this firmware's.

**A copy of the calibration** is still worth having. With this firmware running: `python tools/rt880_link.py PORT read 0x0 0x2000` prints it. Keep it to
yourself: it is your radio's own.

## Tried, and not

Going from this firmware to a newer one over the cable: done many times, read back the same. With PTT held at switch-on, which is how a first install goes: twice, the second time
with this release's file and installer. A radio that has Radtel's firmware on it hasn't been tried with this version. An install broken off
and tried again: only against a model of the bootloader. Going back to Radtel's firmware from this one: **not tried yet.**
