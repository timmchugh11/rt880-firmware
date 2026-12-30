# Installing

**Only on a Radtel RT-880 without GPS.** Nothing in the radio stops you putting this on the wrong one: [which radios](HARDWARE.md#which-radios).

## What you need

- The radio, charged, and its USB programming cable. The computer shows it as a serial port: `COM5` or the like on Windows, `/dev/ttyUSB0` on Linux. Below, `PORT`.
- Python 3 with pyserial: `pip install pyserial`, and this repository, for its `tools` folder (Code, Download ZIP).
- The file: `rt880-ui-v0.109-receive-only-slot.bin` from the [releases](https://github.com/timmchugh11/rt880-firmware/releases), and its line in `SHA256SUMS.txt` to compare (`certutil -hashfile FILE SHA256` on Windows, `sha256sum FILE` on Linux).
- **Your channels saved first,** with Radtel's own programming software. This firmware doesn't read them. It leaves them in the radio, but keep a copy.
- Radtel's firmware file for the RT-880, from Radtel, so you can go back.
- **A folder where files stay.** The installer saves a copy of the original firmware's voice prompts in the folder you run it from. You need that file to go back with the voice.

Close any other program that uses the cable.

## The first time

1. Switch the radio **off**.
2. `python tools/rt880_flash.py PORT rt880-ui-v0.109-receive-only-slot.bin --recover`
3. It asks whether this is an RT-880 without GPS. Look at the radio's label, and type `yes` only if it is.
4. Hold **PTT** and switch the radio on. The screen stays dark: that is right. Let go when the program says `erasing`.
5. Leave it alone for a minute or two. It writes the firmware, starts it and reads it back.
6. **It asks about the voice prompts.** Its fonts and the code of its screens go where the original firmware keeps its voice prompts, which this firmware doesn't use. Type `yes`: it saves them as
   `rt880-old-data-….json` and then writes the fonts and the screens, a few minutes more. **Keep that file:** nothing else brings them back, unless you have a full backup of the flash memory.
   With anything else they stay, and nearly every menu page says "Page missing" until you run `python tools/rt880_flash.py PORT rt880-ui-v0.109-receive-only-slot.bin --fonts` and say yes. More: [RECOVERY.md](RECOVERY.md).

If it stops part way: switch the radio off, and start again at 1. The part that does this is never overwritten.

**With a program instead:** [RT880 Console](https://github.com/timmchugh11/rt880-console-app)'s Firmware page does the same steps from the same file, under **First install and Recover**.

## After it starts

- MENU 0 9 8 (About): the version, "RX only", and **Bootloader: Known**. If it says *Untried*, your radio isn't quite the one this was made on. It
  receives, but never transmits. Please open an issue saying so.
- MENU 0 9 4: your region.
- The channels there are examples, and receive only. Make your own on the radio: tune to it, then hold 9 on the home screen. Or on the computer with [RT880 Console](https://github.com/timmchugh11/rt880-console-app): channels, zones, settings and the clock.

## Updating

With this firmware running, no PTT: `python tools/rt880_flash.py PORT NEW-FILE.bin`, or RT880 Console's Firmware page. Channels and settings stay.

**To v0.109 from any older version: use this version's tools, or RT880 Console 0.5.0.** The older ones don't know where the screens go now. They refuse the file ("cut short", they say; it isn't), before they change anything.

**The first time it asks about the voice prompts,** as in a first install, but before anything is changed: with a no, the old version stays as it was. What the old version had in its own places is left there.
