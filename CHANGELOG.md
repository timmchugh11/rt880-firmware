# Changelog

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
