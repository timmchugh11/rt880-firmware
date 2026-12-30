# Receiving, channels and scanning (v0.96)

What v0.96 adds for receiving, as Ferrite has it. Tested on a PC, against Console's own code and in the simulator; on the radio the screens were
opened, and little more: the list at the end says what waits.

## Where it is

| What | Where | Keys |
|---|---|---|
| Range presets, 16 | MENU 0 1 4 | MENU opens one, SIDE2 scans it, # makes one, \* deletes it (it asks) |
| One preset | | UP and DOWN move; SIDE2 + UP or DOWN changes a value; MENU types the name or an edge |
| Skip list | MENU 0 1 5 | The hits this scan leaves out (8): MENU takes one off, # all of them |
| Pause time, direction, scan inputs, return to | MENU 0 1 7 | |
| A running scan | SIDE2 | UP and DOWN the direction; \* skips the hit for this scan, # for good (the channel's Skip, or the preset's own list); digits add a zone; MENU the hits; held MENU holds it; SIDE2 stops it. With everything skipped it ends where it began. A VFO's goes by the range's steps, from the range's start |
| The Local zone | MENU 0 2 5 | The channels with a position within 10 to 80 km, the nearest 48; a zone in the list, and on home UP and DOWN step through it |
| Views of the channels | Hold EXIT, past the zones | Local, All, 2 m, 70 cm, Air, Marine, Broadcast, Recent |
| Hidden channels | In a list of channels | 0 hides one from the lists, or shows it again; held 0 shows the hidden ones |
| Saved stations | Quick on a broadcast, 5 | MENU plays one on the slot's VFO |
| HF mode | MENU 0 3 3 | Below |
| Fox hunt | MENU 0 4 7 | UP and DOWN the history's length; 1 starts again; 2 clears the peak |

Home: a card that receives says RX, in a frame on the active card, and the other cards' frames turn green while they receive; the
meter is grey while the squelch is shut.

**A scan and Watch on Zones are much faster since v0.109.** An empty channel is left after 20 to 30 ms, not 70 to 80: its noise is read twice, and both times it has to be well over the squelch's limit. On any doubt, on AM and at squelch 0 a channel gets its
whole time as before. Timed on the radio: Watch on Zones about 32 channels a second, and 52 while a cable is in use, which keeps the processor from resting between two looks (14 before; without a cable 12, by an emulator); a scan of two channels 44. In an emulator, with the noise as measured on that radio, all 96 calls made up for it were found.
No real call has been tried yet.

## HF mode

0.15 to 64 MHz on the active slot, which goes back to where it was afterwards; everything else pauses. AM, USB, LSB and CW below
30 MHz are the SI4732's (USB, LSB and CW with the SSB patch), FM from 18 MHz and AM from 30 MHz the BK4819's. It never transmits.

| Key | |
|---|---|
| UP, DOWN | Tune by the step; with SIDE2 1 MHz; with SIDE1 a bigger or smaller step |
| SIDE1 | The next band, held the one before: each as it was left |
| SIDE2 | The next mode |
| \*, # | A narrower or wider filter |
| Digits | A frequency: \* is the point, MENU goes |
| Held 1, 3 | Seek down, up (AM below 18 MHz: the SI4732's own); nothing in 30 s: back to where it began |
| Held 4 | AGC |
| Held 7 | The last ten frequencies it stayed on for 10 s |
| Held 9 | Save as a channel |
| MENU | The HF memories: every channel below 64 MHz. MENU tunes HF mode to one, held it edits it, HF mode's tuning staying |
| Held MENU | More |

## The zones' list

Held EXIT on home, or MENU 0 2 1: Ferrite's page. A letter marks the zone the active slot is on. Under the list is what is in the
zone picked: its bands, its first four channels with how far each is, how many more, and with ★ its first priority channel.
Local, All, the bands and Recent are in the list too. MENU opens a zone's channels, held it opens the zone's settings, # makes a
new zone, \* deletes one after asking.

On home, with the slot on a channel, SIDE2 + EXIT goes to the next zone and SIDE1 + EXIT to the one before (Ferrite's ◀▶, keys the
RT-880 lacks): those with "Shown on home" on (a zone's settings; else HID in the list) and a channel for the slot, then Local. A
zone comes back on the channel it was left on, until the radio restarts.

## Different from Ferrite

- **One receiver.** Fox hunt and HF mode have it alone: no Watch, no APRS and no Battery Save meanwhile. A scan ends when
  either opens. Fox hunt's history is kept where the scan's hits are: those are gone.
- **Slot C in APRS mode:** HF mode takes it and gives it back; no packet goes out meanwhile. A scan started on it ends at once.
- **HF mode never transmits.** Ferrite's does from 18 MHz.
- **HF mode has no page of options:** each has a key. No fine tuning (the BFO) and no LNA setting.
- **A preset's edges** are from 30 MHz: a scan is the BK4819's.
- **Ferrite's Nearby view and Local are one here:** Local, with its range from MENU 0 2 5.
- **A channel's own step** (Console's channel page) names an 8.33 kHz channel and goes to the VFO with hold 9's copy, as Ferrite's.
  V/M leaves the VFO its own; 50 Hz, which this radio hasn't, does nothing.
- **A channel's APRS mark** (the editor's APRS cell) decodes packets on the active slot without APRS mode, as Ferrite's:
  into the stations heard and the messages, with nothing sent for them, then or later. Not during a scan.
- **Not there:** the zone's "Scan all" and "Sort by distance" (Ferrite keeps both and uses neither).

## Stored

| Where | What |
|---|---|
| 0x0D2000, 0x0D3000 | The channels' positions, 504 of 8 bytes in each; given and taken by Console |
| 0x0D4000 | The range presets, HF mode's memory (written as it is left), and the presets' skipped frequencies (704 in all, 48 a preset) |

Each sector has a head of its own. One with something else in it is left alone, and what belongs there is refused. A change goes
through the store's scratch sector, so a power cut leaves the old or the new (tests: `a_cut_leaves_`...). A version before v0.90
knows nothing of them and leaves them there. The reset (0 9 7 2) erases all three sectors.

## Tone search and the counter

As Ferrite's newest: tones from 203.5 Hz up need a wider detector (its TSRCH-3). It is tried first; after 2 s of carrier with
nothing found, v0.89's own setting. The counter's reading goes to the nearest channel's frequency (TSRCH-17). Not here: a tone read
while the counter counts (TSRCH-18): the chip does one at a time, so MENU goes on to the tone search.

## Not tried on the radio yet

1. A call on a slot: the RX in its frame, another slot's green frame, the meter grey then green.
2. A range preset's scan, skips kept in the preset, scan inputs on a repeater's channel, the pause.
3. Local with a made-up position from Console; a channel's position written and read back.
4. HF mode with an antenna on A2: each mode's sound, the filters, the AGC, a seek on 49 m; the slot as before afterwards.
5. Fox hunt: how fast the level follows a handheld's (every 100 ms), and on a broadcast.
6. Tone search on 203.5 to 254.1 Hz, and that 67 to 199.5 Hz are found as before.
7. The first opening of each screen: its page from the flash.
