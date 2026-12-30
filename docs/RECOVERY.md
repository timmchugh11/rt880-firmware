# Getting back

The radio's own bootloader is never written, so these work whatever state the firmware is in.

**It doesn't start, or an install stopped.** Switch the radio **off** first: the bootloader keeps count of what it was sent, and only a restart clears that. Then the steps
of a first install ([INSTALL.md](INSTALL.md)).

**Back to Radtel's firmware: its voice prompts first.** From v0.109 on this firmware's fonts and screens are where the original one keeps its voice prompts, and so is a boot picture. While this firmware still
runs, put back the copy that the installer saved:

`python tools/rt880_flash.py PORT rt880-old-data-….json --voice`

It takes a few minutes, writes only there and has the radio check it. RT880 Console 0.5.0 does the same on its Firmware page, **Put a saved copy back…**, and either takes the other's file. If more than one copy was saved (an install that stopped and was done again), do
it with each, the oldest last. A full backup of the flash memory works as well as the copy ([below](#copies-worth-having)). From then on most of this firmware's pages say "Page missing", which is right. Without a
copy there is no way to get the prompts back from this project: Radtel's firmware then starts and receives, but it says nothing, or noise. If you have gone back already and miss them: install this firmware again, put the
copy back, and go back again.

**Then Radtel's firmware.** You can go back, and forth again: V1.16 was put back on one radio and works ([below](#tried-and-not)). Use Radtel's own update program and firmware file, both from Radtel: radio off, hold PTT, switch on, and send it. Or with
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

**The installer says the radio already has some data where the screens' code or the fonts go.** On most radios that is the original firmware's voice prompts, at 0x352000. Elsewhere, or as well, it may be settings or
records that were saved on the radio before this firmware was installed: installing doesn't clear them. A write that was cut short can leave some too. It is never written over unasked.

- **To replace it:** type `yes` when `rt880_flash.py` asks, or save the copy that RT880 Console's Firmware page asks for. The data is gone from the radio then. The copy on the computer has it
  (`rt880-old-data-….json`: where each block was, and what was in it), and `--voice` puts it back where it was, as above. (Copies from v0.96's tools have blocks where v0.109 doesn't write: those can't be put back.)
  This firmware's own channels and settings are somewhere else and stay, and so does the calibration.
- **To leave it:** answer anything else. If an older version of this firmware was running, it stays on, and nothing is changed. After a first install the new one is on by then and receives, but without what belongs
  there: most menu pages say "Page missing", and names are in the plain font. `rt880_flash.py PORT FILE.bin --fonts`, or Console's **Write what is missing**, asks again later.

**Back to v0.96 or before.** With this version's `rt880_flash.py`: the older ones may find v0.109's screens where they want to write, and stop. Nothing is asked, and a boot picture stays. While it writes the screens home may
flicker and the writing go very slowly, if the Local zone is on (MENU 0 2 5): press MENU, and keep the menu open until it is done. v0.109 doesn't do that.

## What this firmware never writes

The factory calibration (SPI flash 0x000000 and 0x001000), the bootloader, the processor's option bytes, the stock firmware's data. Its driver refuses
them, and where its own area holds something it doesn't know it saves nothing there. The one exception is the voice prompts (0x352000-0x3DCFFF): the screens' code, the fonts and the boot
picture have 0x343000-0x3D0FFF, and the installer asks before it writes there. Before v0.109 the fonts were at 0x0F4000-0x0FBFFF and the screens at 0x3DD000-0x3FEFFF, 0x343000-0x351FFF and 0x0C6000-0x0D1FFF. What is
there stays.

## Copies worth having

With this firmware running, v0.96 or v0.109: `python tools/rt880_link.py PORT dump-spi OUT.880spi` reads all 4 MB of the flash memory into a file and changes nothing. It takes some 8 minutes. The voice prompts are in it, if they are still on the radio, and the
factory calibration. **Before you update from v0.96** is the time for it. Keep the file to yourself: the calibration is your radio's own. No tool here writes a calibration back.

## Tried, and not

Going from this firmware to a newer one over the cable: done many times, read back the same. With PTT held at switch-on, which is how a first install goes: several times, once
over Radtel's V1.16. A radio that never had this firmware on it hasn't been tried with this version. An install broken off
and tried again: once on the radio, the rest against a model of the bootloader.

Going back to Radtel's firmware from this one: twice, on 26 December 2026. The first time V1.16 went in with `rt880_flash.py`, started, had its channels and received. Then a newer build of this firmware went back over it, with
PTT held: read back the same, and its channels, settings, fonts and screens, and the factory calibration, were the same to the byte as before V1.16. Stock had changed 6 bytes on the flash memory, in its own settings. V1.16 itself was sent the way the tool now refuses, from the running firmware, and the radio was switched off and on right after; whether it transmitted before that wasn't measured.
The second time V1.16 went in with PTT held at switch-on, the way the tool sends it now: it started by itself, not transmitting, and received. The tool sent nothing until the radio, which was waiting in its bootloader, had been switched off.
**Not tried:** sending it from RT880 Console, and Radtel's own program.

**The voice prompts:** installing over them was done on one radio, by the private v0.107 and v0.108, and so was going on from there. Saving the copy, putting it back and going back to v0.96 were done with this version's exact file
and tools in an emulator that had a real radio's flash memory in it, with cuts on the way: all 556 KB came back the same to the byte. **Nobody has heard Radtel's firmware without them, or after they were put back.**
