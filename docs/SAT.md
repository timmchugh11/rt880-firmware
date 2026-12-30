# Satellites (MENU 0 3 6): the rules, and what is built

New in v0.96. On the radio its screens were opened; no pass has been followed yet. Ferrite's satellite mode, as far as one receiver and the flash allow. It works from the position set by
hand (MENU 0 6 9, `App::place`), the clock Console sets and the satellites Console's Satellites page writes.

| What | Ferrite's rule, ours too |
|---|---|
| The satellites | 32 at the most, up to 4 transponders each, from Console: nothing is built in. Their names, frequencies, tones and orbits are the record's |
| The passes (SAT-6) | The next 24 hours, the soonest first, 64 at the most, only those that rise to "Lowest pass" (10 degrees; the options) |
| The elements' age (SAT-9) | Green, amber after 7 days (3 for the ISS), red after 30 |
| Doppler (SAT-8) | The receiver is retuned once the downlink has moved 1 kHz; the uplink is worked out every second. Both sides, or 70 cm alone |
| Arming (SAT-10) | A transponder that wants it: the first key-up of a pass carries the arming tone, the next ones its access tone |
| The alarm (SAT-12) | One pass, 1, 2, 5 or 10 minutes before it rises: a toast, the light and a beep; MENU then opens the pass |
| The pointing page (SAT-17 to SAT-19) | Azimuth, elevation, how it moves, the compass bearing with Console's declination, and where from the sun |
| No clock, no position, no satellites | The list says which, and what sets it |

**Keys** (no ◀▶ and no knob here): in the list ▲▼ a pass, MENU opens it, # the alarm, * one satellite or all. On a pass ▲▼ the trim,
1-5 the transponder, 0 the pointing page, # the alarm, hold 2 the uplink's power, hold MENU the options, EXIT back, hold EXIT home.

Different here:

- **Half duplex.** One receiver, off while transmitting. Where Ferrite offers full duplex (* on a pass, "Duplex" in the options) this
  radio says "Half duplex, one receiver here"; the row stays, greyed.
- **The active slot** is the satellite's while its pass is open, in RAM only: its own frequency, tones, power and mute are back when
  the pass is closed, and never saved otherwise. Not slot C with APRS mode on: the page says "C is APRS mode's".
- **The uplink is off:** `SAT_TX_ENABLED` in model.rs is false, so PTT on a pass says "Disabled, uplinks: not tried yet". With it
  on, a key-up goes through every check PTT has (region, band edges, battery, heat, Extend TX), on a frequency worked out before it,
  and nothing is retuned until PTT is let go. PTT on a pass never goes out on the slot's own frequency.
- **"time ±N min"** on a pass: this radio's clock gains about a minute in four hours, so it says how far out it may be since Console
  last set it. A minute out is nearly 50 degrees at the top of
  a pass of the ISS overhead: set the clock before one.
- **SSTV** isn't here: the records keep its marks, no screen shows them. APRS digipeaters are a transponder like any other.
- **The alarm's box** and the options are drawn as Ferrite's; while transmitting the ordinary Transmit screen shows, not Ferrite's
  red pass page (no page runs from RAM then).

## The records

0x0EE000-0x0EFFFF, two sectors, one list each. Console's link messages are Ferrite's (LINK-63 to LINK-65: SAT, SAT_INFO, CLOCK), a
record byte for byte as it was sent. A list goes into the sector that isn't read, and counts once its header is there, the last thing
written: a power cut leaves the old list or the new one. The area is written only when it is blank or has this list's own mark.
Each satellite's choices (transponder, trim, power, Doppler) are kept by its catalogue number, through a new list too, and written
2 s after the last change. A satellite there is no room for is refused with "no room", before anything is written: the one in its place stays, and a whole list that turns out too long leaves the one before it. Layout: app/src/satstore.rs.

**Which satellite.** Passes name a satellite by its place in the list, as Ferrite's do, and Console's Write is a new list each time. So with
every list the open pass, the alarm and the one satellite listed are looked for again by catalogue number (bytes 4-7 of a record, there in every
version's records) before anything else is done:

- In another place: the pass goes on there, in the same second.
- Not in the list: the slot goes back as it was, the page says "Pass gone", a message says so, and an alarm is off. Ferrite's alarm
  waits for its satellite instead: its list is empty while Console writes, this one's is whole until the new one is.
- The Write broken off part way (no SAT_INFO at its end): what came is the list, as Ferrite's, and the pass or the alarm waits for the next
  one, until the pass is over. Nothing is tuned meanwhile. The choices of all of them are kept for it. After a restart nothing is followed.
- A record without a number (0), or two with the same one: which was meant can't be told in a new list, so it counts as gone.

## The calculation

Ferrite's own SGP4 and look angles, single precision as there (nothing in the image works in f64). Ten parts run from RAM
([INTERNALS.md](INTERNALS.md#screens-that-run-from-ram)): five for the screens and their keys, three for the calculation, one that writes the records, one for the
lower half of a pass. A third dispatcher beside draw and key, `App::work`, runs what is no screen's. The calculation is split so that
one satellite's constants, the scan's place and the list stay in RAM between the parts:

- `set`: starts a prediction, picks the next satellite, works out its constants.
- `run`: 100 places of the scan, or where the open pass is this second.
- `tune`: from that the frequencies, the slot on them, the compass and the sun; the alarm's words.

What was found is drawn in a pass of the main loop of its own, a piece at a time.

| Measured on the PC (the emulator's times are estimates) | |
|---|---:|
| Flash in the MCU, over v0.89 | 6.3 KB |
| the same with the calculation in the MCU's flash too | 15.2 KB |
| Pages on the SPI flash, 10 | 27.8 KB, the longest 3,977 bytes of 4,096 |
| Static RAM | 1,432 bytes |
| The list of 6, 16 and 32 satellites at 135 MHz, from the keys on | 1.4, 2.8 and 4.6 s |
| The longest stop of the main loop while it works or follows a pass | 18 to 24 ms, once 30 (13 for the calculation, 9 of it loading its page) |
| The stack at its deepest, random keys and readbacks for 18 minutes | 13,016 of 26,624 bytes, as at home |

**Against Ferrite's own results** (linktest/tests/sats.rs: CelesTrak's six satellites of its tests, eight made-up places in both
hemispheres, either side of the date line and near both poles, days 0 to 13 after the elements): 1,106 passes, each the same as
Ferrite's Plan gives, to the second. Against the f64 reference its tests use: rise and set within 1 s, the highest point within 0.7
degrees (whole degrees are shown), a place in the sky within 0.23 degrees, Doppler within 42 Hz at 437.8 MHz. That is the arithmetic's
error; the elements' own grows with their age (kilometres a day), and the clock's is the biggest of all.

## Not tried on the radio yet

1. The Satellites page of RT880 Console: write the list, and read it back. (That app has no list of satellites: you paste in each one's orbit elements.)
2. The time a list takes, and whether the receiver and keys stay as quick.
3. A pass: the downlink heard, the retuning's click, the azimuth and elevation against another program.
4. The uplink, which is off in every build: into a dummy load first.
