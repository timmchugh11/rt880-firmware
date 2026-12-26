# Sound, light, power, the PIN and Console's link

What this radio does of Ferrite's settings around the radio itself, how, and what has not been tried on it yet. The menu paths
are Ferrite's. New in v0.96. "Tried" means on the real radio; the rest is proven by `linktest/tests/system.rs` and the simulator.

| Path | What | How here | Not tried on the radio yet |
|---|---|---|---|
| 0 7 5 2, 5 to 8 | Beep, message and talk permit volumes, the message sound | The MCU's tone line into the speaker's amp (PA5), as the beep always was: a square wave, quieter with narrower pulses (sounds.rs). "Max" is what the beep was before | How loud each level is |
| 0 7 5 7 | Talk permit | On the speaker, by the same tone line, once PTT has keyed the radio. **The carrier is on the air meanwhile** (up to half a second), with the channel's sub-tone and its usual deviation setting; the microphone is off and the chip's tone generators, then the transmitter's only source, are set to nothing. Off by default | That nothing of it is on the air |
| 0 7 5 1 | Key beep | The keys' alone, as Ferrite's: off, a refused PTT, an alert and a message still sound. Those have settings of their own (0 7 5 3, 0 7 5 5). In v0.89 Off silenced them too | |
| 0 7 5 3 | Alert tones | For an alert screen (alert.rs). Nothing raises one yet | |
| 0 7 6 | LEDs | Green (PA13) on receive as before; red (PA14) on transmit; the heartbeat, while the screen is dark or dimmed: a flash in the battery's colour every 5 s, red, green and red with a message unread. The default, RX and TX, lights the red one | The red one: its pin is known from the bootloader's code only |
| 0 7 4 5 | Key light | PA9, on or off (no levels). Off by default; always off on the air and in Low Power Mode. With the screen dark only "Always" leaves it on | Whether PA9 is the keys' light at all |
| 0 7 7 2, 3 | Low Power Mode | The active slot alone, whichever it is (v0.91), no Watch, scan, scope, counter, tone search, broadcast, HF or APRS mode, Battery Save at its longest, the screen's light at a quarter at most. Nothing stored changes. Home is Ferrite's own for it: amber, the active slot alone, its last reception (without its page on the SPI flash home is as always); LOW on every other screen's bar. Off by default. SIDE1 and SIDE2 held, or the menu, end it; Auto goes on below the level and off at 80 % | What it saves |
| 0 7 8 | Auto power off | This radio's switch cuts its supply, the firmware can't: the receivers, the screen's light and the lamps go off and the MCU idles until a key (not PTT) or the cable, then it restarts. Off by default | The current drawn, and waking |
| 0 8 5 4 | DTMF sidetone | The digits sent, on the speaker too (REG_47's AF route 3). Off by default | How it sounds |
| 0 8 8 1 | Subtone level | Low, Normal, High. Normal is what was measured ([VALIDATION.md](VALIDATION.md)) and stays the default; the other two are worked out from it | The deviation of Low and High |
| 0 9 3 | PIN and lock, channel-only mode | As Ferrite's: at power on, and at unlock. The cable never tells the PIN, and a settings record written over it leaves the radio's own | |
| 0 9 7 2 | Reset | Our settings, channels with their positions, zones, range presets, HF mode's memory, waypoints, logs, messages, satellites, APRS's contacts and stations, and what the decoders heard. Not the calibration, the stock firmware's area, the fonts or the pages | |
| 0 6 5, 0 6 6 | Time zone, the clock by hand | `#` on the Clock's editor types the date and time | |

## What stays grey, and why

- **VOX (0 8 2): "not proven here".** The microphone reaches the BK4819 alone, so the firmware can't listen to it itself. That chip
  has a detector of its own: other open firmware for it turns it on with REG_31 bit 2, gives it the levels to open and close at
  in REG_46 and REG_79 and the time to close in REG_7A, reads the level in REG_64 and waits for its VOX interrupts (REG_3F, REG_02).
  None of that has been tried here, and three things would have to be known first: whether the detector runs while the chip
  receives, with the microphone's amplifier on (REG_30's bit 2, which this firmware has off outside a transmission); what the
  speaker does to it, a few centimetres from the microphone; and what level a quiet room reads. A detector set wrong keys the transmitter by
  itself, so it isn't built.
  - *To find out, with nothing transmitted:* the DEBUG message's register read: REG_30's microphone bit on in receive, REG_31
    bit 2, then REG_64 read for ten seconds quiet, ten talking and ten with the speaker playing. If the three are well apart it is worth building,
    behind the setting, through the same checks as PTT.
- **Speaker mic gain (0 8 3 2): "same input here".** No second input, and no switch for the socket's microphone, was found on this board: as far
  as is known it reaches the BK4819 where the radio's own does. Mic gain (0 8 3 1) sets both.
- **Connections (0 9 2): "the cable only".** No Bluetooth, no KISS port.
- **Squelch (0 9 5): "the chip decides".** Ferrite's software squelch wants samples of the audio; the squelch level is MENU 1.
- **Advanced (0 9 9): "not on the RT-880".** Its three: the squelch's thresholds, the calibration (never touched here) and the MCU's
  clock (one speed here).
- **Run setup again (0 9 7 1): "not built yet".** The questions of Ferrite's first start are all in the menu: 0 9 4, 0 8 6 1, 0 6 5, 0 7 1.
- **RX noise gate (0 7 5 9): "not proven here"**, as before.

## Console's link

- **SUBSCRIBE (LINK-46), `app/src/link/sub.rs`:** a station heard, a message in or out, a message's state, an event logged, the radio
  state's parts that changed. One event a pass, within Ferrite's byte rate for a cable, never ahead of an answer. The answer's
  mask says what is given: not Live View's screen (its tracker wants 2 KB of RAM), the lists' changes, ACARS or frames. It ends
  with a new HELLO, or after ten seconds with nothing asked.
- **SLOT (LINK-33)** sets a slot as the keypad would: on its VFO, or into the channel it is on; all of it or, with the reason,
  nothing. Not on the air, while that slot scans, under an editor open on the radio, on slot C in APRS mode, or in channel-only mode.
- **TUNE's group** steps the zones on a channel.
- **RADIO (LINK-66)** has the message sound.
- **The writes' code is on two pages** (`link::writes`, `link::asks`), which gave 4.5 KB of the flash back: an install needs none of them. So nothing is written while
  the transmitter is on, and with the pages missing or for another build the writes are refused.
- **Left out:** the terminal; a raw restore of the store (Console's Restore everything writes the records, and the store is a log
  that would have to be stopped and started again under it); PTT over the link, refused as ever.
