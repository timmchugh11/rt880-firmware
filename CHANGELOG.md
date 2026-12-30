# Changelog

## v0.109 (public beta, 2026-12-30)

v0.97 to v0.108 weren't published. It still receives only, unless built with `--transmit`.

- **Read this first: installing it overwrites the original firmware's voice prompts.** The code of the screens needs one large place on the flash memory, and theirs is the only one. This firmware doesn't use them. If you go back to Radtel's
  firmware, it has no voice, or noise, until they are back. The installer asks first, and saves a copy on your computer: **keep that file.** `rt880_flash.py PORT THAT-FILE --voice`, or RT880 Console 0.5.0, puts it back
  ([RECOVERY.md](docs/RECOVERY.md)). That works in an emulator; it hasn't been done on a radio.
- **To install it, use this version's tools or RT880 Console 0.5.0:** older ones refuse the file. Channels and settings stay.
- **Scans and Watch on Zones are much faster:** Watch on Zones looks at about 32 channels a second on the radio (before: 12, by an emulator), and at 52 with a cable in use (before: 14, on the radio). (This gave only the figures with a cable at first; a cable keeps the processor awake.) An empty channel is left as soon as its noise says so ([RECEIVE.md](docs/RECEIVE.md)). No real call has been tried with it yet: tell us if it passes one over.
- **Your own picture at the start** ([SYSTEM.md](docs/SYSTEM.md)): sent by Console or `tools/rt880_picture.py`, then MENU 0 7 3 3, Picture.
- **Menus are quicker:** a step takes 44 ms, 143 before. Only what changed is drawn.
- **On Ferrite 0.9.20.** Two menu numbers are other ones: a scan's Advanced is 0 1 7 (was 0 1 6), Airband 8.33 is 0 7 3 5 (was 0 7 3 4).
- **New settings:** DTMF decode (0 4 3), Message card (0 4 8), steps of 10 and 50 kHz.
- **The battery's percentage is lower than before under half:** a measured cell's curve, not a guess ([HARDWARE.md](docs/HARDWARE.md)).
- **Fixed after a review of the whole firmware.** Each fix has a test that failed before it. **None of them has been on a radio yet** ([VALIDATION.md](docs/VALIDATION.md)).
  - **Watch on Zones:** a call on the frequency of a slot's own channel leaves the slot on that channel. Before, another channel with the same frequency could take its place. A channel you pick during a call stays picked.
  - **Back to its own channel:** a scan, V/M, APRS mode or a satellite started during a call gives the slot back to its own channel afterwards, not to the one the call was on.
  - **Scans:** with every channel or frequency skipped, a scan ends and says "Nothing to scan, all skipped". A busy priority channel no longer keeps it from the rest of its list; one that never goes quiet still holds it until you press UP, DOWN or \*.
    A scan of a range steps from the range's start, as Ferrite's, wherever the VFO was: PMR446 from 446.00625. Opening the channel editor ends a scan, whose next step could have put your change into another channel.
  - **Channels:** one given another number, on the radio or in Console, keeps its position and its place as a priority channel. Moved to a free number, it keeps the slots it is on too; in a swap a slot stays on the number.
  - **Channel-only mode (0 9 3)** can't be left by the frequency counter, the scope, the event log or a stored broadcast station any more, and Reverse (hold ALARM) no longer changes the channel there.
  - **Settings:** APRS mode, the pager, Watch, Low Power Mode and GPS change only at MENU, not while you look through the choices. EXIT leaves everything as it was.
  - **Satellites:** one that doesn't fit in the list any more is refused, and no longer deletes the one in its place. When Console writes a new list, an open pass and an alarm stay with their satellite; if it isn't in the new list,
    they end, and the radio says so.
  - **Console's lists:** a range preset or waypoint you are changing on the radio isn't mixed up with another when Console writes the list.
  - **With a GPS receiver** (built in, never run): Low Power Mode has it off, also with GPS at On.
- **Fixed:** one long DTMF digit sometimes counted as two; ACARS mends more of a weak message; a message that came while you were in a menu now has its card afterwards; home flickered while an update's screens were written.
- **For `--transmit` builds:** APRS waits by chance on a clear channel, so that two radios don't always send together; the transmit time-out goes in steps of 30 s, up to 3 minutes. Nothing is written to the flash memory any more while the transmitter is still on:
  letting go of PTT with another key held could do that, and writing takes a tenth of a second and more, on the air. A key held since before PTT now does nothing after it. After going back to an older version, check MENU 0 8 1.
- **The tools:** `rt880_link.py PORT dump-spi` saves all of the flash memory. More tests of their own.

## The installer, after v0.96 (2026-12-26)

The firmware is the same: v0.96's file doesn't change.

- **`tools/rt880_flash.py` sends another firmware (Radtel's, say) only to a radio switched on with PTT held** (`--recover --other`). From the running firmware, that one would have started as if PTT were held, and
  might have transmitted until the radio was switched off. RT880 Console does the same from 0.4.2 on. More: [RECOVERY.md](docs/RECOVERY.md).
- **Going back to Radtel's firmware was tried,** on one radio: V1.16 started, had its channels and received, and this firmware went back over it.

## v0.96 (public beta, 2026-12-26)

v0.89 to v0.91 and v0.93 to v0.95 weren't published.

**Much of this has only been opened on the radio, and tested on a PC:** [VALIDATION.md](docs/VALIDATION.md) says what was tried. It still receives only, unless built with `--transmit`.

- **To install it, use this version's tools or RT880 Console 0.4.0:** older ones refuse the file. Nearly every screen's code is now on the flash memory and copied into RAM when it is opened, so an install
  writes that too, and takes longer. Channels and settings stay. If the radio already has some data in that place, the installer says so, and asks before it replaces it ([RECOVERY.md](docs/RECOVERY.md)).
- **Pagers, Morse IDs, ACARS** ([DECODERS.md](docs/DECODERS.md)): MENU 0 4 2, 0 4 6, 0 3 8. Pager mode uses more battery than the rest: the processor can't rest while pages are listened for.
- **APRS** ([APRS.md](docs/APRS.md)): conversations, contacts, distances from a fixed position, 48 stations kept over a power-off, the list of everything heard, KISS for the PC's programs. With `--transmit` also beacons, answers to
  questions, quick messages, an automatic reply and a fill-in digipeater, all off until switched on.
- **Receiving** ([RECEIVE.md](docs/RECEIVE.md)): scans of a range with 16 presets, a scan's hits, the Local zone, bands and recent channels as lists, HF mode, fox hunt, stations saved on FM broadcast.
- **Satellites** ([SAT.md](docs/SAT.md)): passes, Doppler, pointing, an alarm. Receiving only.
- **Sounds, LEDs, key light, Low Power Mode, auto power off, the PIN, the clock by hand** ([SYSTEM.md](docs/SYSTEM.md)).
- **RT880 Console** reads and writes all of it, and is told what happens as it happens.
- **Built and switched off in every build:** the crossband repeater ([CROSSBAND.md](docs/CROSSBAND.md)) and the satellites' uplinks. **Built and never tried:** the RT-880G's GPS ([GPS.md](docs/GPS.md)).
- **An image cut short never transmits** and says "Install again".
- Built from a newer Ferrite: its main branch, 312 commits after v0.9.18.

## v0.92 (public beta, 2026-12-25)

**Install this one over any earlier version.** v0.89 to v0.91 weren't published.

- **A radio could start deaf.** No version before this one resets the two radio chips (BK4819) at the start, as the stock firmware does: they took it
  that switching on clears the chips. On 2026-12-25 it didn't, twice: one chip came up with 37 wrong values, and the radio heard nothing but FM broadcast,
  which another chip receives. Now both are reset at every start and read back, and reset again if they aren't right. With the same wrong values put in
  on purpose, the first start of the fixed firmware put them right.
- **Nothing is transmitted while a radio chip isn't right** (only for `--transmit`: the download can't transmit). The chip is looked at again before each key-up. If no reset
  helps, the radio says "Radio chip fault".
- **Watch off watches nothing,** as in Ferrite. The setting was called "A", and slot A was still watched while B or C was active. Home says "off" on a slot that isn't
  watched, "paused" only while the watch is paused, and "Off" on a slot turned off.
- Two of the cable's DEBUG commands, 23 and 24, say how the chips started ([TOOLS.md](docs/TOOLS.md)).

## v0.88 (the source alone, 2026-12-24; its changes are in the v0.92 download)

- **The APRS stations heard** ([APRS.md](docs/APRS.md)): MENU 0 5 1 lists the last 24, with position, course, altitude, path and comment, as Ferrite's two pages do.
  They are forgotten when the radio is switched off. RT880 Console 0.3.0 shows them too.
- The page of the keys (# on home) and the hints under six screens moved to the flash memory with the help texts. An install writes them by itself; without them they are empty.
- Five of the cable's DEBUG commands, for measurements finished long ago, are gone.

## v0.87 (public beta, 2026-12-24)

- **APRS messages** ([APRS.md](docs/APRS.md)): with APRS mode on (MENU 0 5 3, off by default) messages sent to your callsign are shown and kept. This build receives only,
  so it doesn't acknowledge them. Built with `--transmit` it acknowledges by itself and sends messages, as Ferrite does.
- **10 KB smaller** through compiler settings alone. Menus draw about 4 % slower.
- RT880 Console showed this receive-only build as "tx" beside its version. It now says "receive".
- **The message pages, the event log and home's APRS card look as Ferrite's.** A message that comes in while home shows opens as a card over it.
- **A slot that receives has a green border on home,** as Ferrite's has. It had none before.
- **A channel stored as WFM outside 64-108 MHz is received in FM.** It was silent, and as the active slot it stopped Watch on the others. It stays receive only until its mode is set.
- **Watch goes on with the active slot at 660 to 840 MHz,** where the radio has no receiver.
- **The menus' help texts moved to the flash memory beside the fonts,** which an install writes by itself. Without them the help box shows the menu's path alone.
- Channels and settings stay. The messages use a part of the flash memory nothing used before.

## v0.82 (public beta, 2026-12-23)

The first version made for others. It comes from a private firmware (v0 to v0.81, begun 2026-12-21, one radio); its history isn't published.

Different from v0.81:

- **Receive only unless built with `--transmit`.** No key-up is in the normal image.
- **An untried bootloader** makes the radio receive only, and About says so.
- **Nothing is sent before a region is chosen.** Ferrite allows 144-146 and 430-440 MHz without one. An emergency frequency still passes, asked for twice.
- **The example channels are receive only,** and slot B starts on Low.
- **The cable's DEBUG message** answers only what is read: register writes and crashes on purpose need `--diag`.
- **About** says it is a beta, unofficial, built from Ferrite, and whether it transmits.
- The same source gives the same file, byte for byte, in any folder.
