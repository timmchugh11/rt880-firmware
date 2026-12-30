# The decoders: Morse, pagers, ACARS

Ferrite's CW decode (MENU 0 4 6), Pager mode (0 4 2) and ACARS (0 3 8), on this radio's own audio path. New to the public in
v0.96. **Morse and pages were read off the air by the radio** (see "On the radio"); ACARS hasn't been tried there. The other tables were measured
on a PC: with made-up signals through a model of the audio path, against Ferrite's own code (`linktest`), and with the
real image in an emulator. The model and the emulator aren't in this repository. All three are off until they are switched on. Reading messages that aren't meant for you is restricted in some countries.

## One decoder at a time

The APRS modem and the three decoders share one piece of RAM (2,120 bytes, `app/src/decoders.rs`), as Ferrite's do. Who has it
(`App::decoder`):

1. APRS mode or Pager mode: one of the two, on slot C (0 5 3 and 0 4 2 2). Switching one on takes the other off, at
   MENU: to go through the choices and leave with EXIT changes neither.
2. ACARS, while its screen is open.
3. CW decode, on whatever FM slot is heard.
4. Nobody in Low Power Mode; and CW not while the counter, the scope, the tone search or the transmitter has the receiver.

A decoder is written straight into the RAM (never built on the stack and moved), by the main loop, with the sample timer off. It
runs in the lowest interrupt (PendSV), 48 samples (2 ms) at a time, and is never on one of the SPI flash's pages: the interrupt can't
meet a page being changed. What it has read goes to the main loop in the packets' queue. The main loop hands it to the app
(`App::decoded`), and the code that takes pages and ACARS frames apart is on a page of the SPI flash, through a dispatcher of its own,
`App::frame` (page 59, with the ACARS screen's keys). While the radio is keyed nothing is taken out, since each is written to the
flash; a full queue drops the newest.

Console starting or stopping Listen no longer makes the decoder afresh: before, a packet, page or ID being received was lost.

## The audio path

BK4819, its audio filters (REG_2B), an RC filter, the MCU's ADC (12 bits, 24,000 a second). REG_2B as each decoder has it, set only
while its audio is what is heard, and put back after (`own_af` in radio/src/main.rs):

| Decoder | REG_2B | Why |
|---|---|---|
| CW, packets | 0x0100, as FM's | Nothing changes |
| Pager | 0x0500: the 300 Hz high-pass out too | With it in, POCSAG's long runs of one bit sag: 0, 8 and 0 pages of 40 read at 512, 1200 and 2400 baud. Out: 40, 40, 40 |
| ACARS | 0x0100: the de-emphasis out, not AM's 0x0400 | 2400 baud needs the highs: with AM's own setting 3 and 0 of 40 read |

The bits are those of docs/HARDWARE.md, REG_2B. Bit 10 does take the high-pass out (static on the radio: -15 dB at 100 to 250 Hz with it
in, -3 to 0 without). Two things the model hadn't, found on the radio on 25 December:

- **The board passes nothing under some 105 Hz** (one pole: -11 dB at 30 Hz, -6 at 60, -3 at 100), whatever the chip's registers say. At
  512 baud only the start of a run of one bit was left. `decoders::Pager` puts back what it took, down to 4 Hz; the model has the pole.
- **The line rests at 3580 of 4095, not at mid-scale**, the amp on or off: a voice's tops are cut off 515 counts above it. The Morse decoder
  took the offset for sound and found no tone. Every decoder now follows the line's level and takes it off (`Rest`). The model has signals
  at 1/2.2 of the radio's height (a 3 kHz tone: 326 counts, the radio's own samples 710). At the radio's, the cut tops cost it pages, how many
  depends on the text: 15, 40 and 30 of 40 at the three speeds, and 35 to 23 of 40 of the very pages sent at 1200
  baud. With 6 dB less or more none is lost. So BK-A's gain is 12 dB down while pages are listened for (v0.95, `PAGES_GAIN`): the line then stays between 3150
  and 3940, none of it at the top, and every page is read.

**Slot C is muted in Pager mode,** as Ferrite's Mute speaker (0 5 9 6, on by default) has it for whatever holds slot C. A page opens
the chip's squelch, at 1200 baud for most of it, and was heard as a rasp.

Ferrite's radio has none of this for pages: the BK4829's own FSK modem finds the sync and gives the bits (DEC-23), at one speed at a time
(0 4 2 5), where this one reads all three at once. BK-A's modem hasn't been tried for it.

**The core doesn't rest in Pager mode** (v0.96). Resting, it wakes every 10 ms; most likely its supply's steps, 100 a second, get into
the sound, where a page's bits are and the decoder lifts them (not measured, but the core's rest is what makes the difference). Found on 26 December with the cable quiet: 7 pages of 24 (512 baud: none of 8), against 18 of 18 with a
question on the cable every 0.15 s, which keeps the core awake. The tests before had all asked the radio something while a page was on, so
none had met it: **what v0.93 to v0.95 read below counts for a busy cable alone.** The emulator, which has no supply, reads them all either
way. Packets (10 of 10 with the cable quiet) and Morse (2 of 2) are well above 100 Hz and don't mind: the core rests there. It costs battery
in Pager mode alone: out of it the core still rests 89 % of the time (v0.96, measured).

## On the radio

An SDR beside it sending on 446.09375 MHz, 0.005 mW, 25 and 26 December, the private versions and the receive-only v0.95 and v0.96, whose decoders are the same; what counts is the radio's event log, the text whole:

| | v0.92, cable busy | v0.93, busy | v0.94, busy | v0.95, busy | v0.95, quiet | v0.96, quiet |
|---|---|---|---|---|---|---|
| Pages, 512 baud | none | 7 of 7 | 1 of 1 | 8 of 8 | 0 of 8 | 16 of 16 |
| Pages, 1200 baud | some | heard 7 of 12, muted 6 of 6 | 7 of 10 | 26 of 26 | 2 of 8 | 16 of 16 |
| Pages, 2400 baud | most, one cut short | 6 of 6 | 1 of 1 | 8 of 8 | 5 of 8 | 16 of 16 |
| Morse, 3 kHz deviation, 20 and 22 words a minute | none | 2 of 2 | | | 2 of 2 | 2 of 2 |

No other radio's pages or IDs have been tried, nor weak ones.

## CW decode (0 4 6)

Ferrite's decoder (udsp::cw) and its rules: the text on the slot's card ("CW QB3ABC"), and in the event log when there is a callsign
in it, the same one on the same frequency once in 30 minutes. The tone and the speed are found by the decoder.

**One thing is added (`decoders::Cw`):** Ferrite's decoder keeps the tone that speech gave it for 5 s, and a repeater's ID comes right after
speech. After a silence longer than a string's own gaps, with nothing read yet, it starts afresh.

| Signal | Read right |
|---|---|
| IDs at 8 to 25 words a minute, 600 to 1200 Hz | 125 of 125 |
| After 3 s of speech: 0 s later | 5 of 40 (22 not at all) |
| After 3 s of speech: 1 s or more later | 40 of 40 (Ferrite's own decoder: 8 after 1 s, 9 after 2 s, 40 after 5 s) |
| 1500 Hz, carrier to noise in 20 kHz of 20, 12, 9, 7, 5, 3 dB | 40, 40, 40, 40, 38, 27 of 40 |
| 700 Hz, the same | 40, 40, 40, 40, 23, 0 |
| 400 Hz, the same | 40, 40, 40, 40, 0, 0 |
| An hour of static, an empty carrier, speech | No callsign. In 4 of 90 stretches a character or two |

An ID under speech isn't read, nor one weaker than its own tail of noise.

## Pager (0 4 2)

Ferrite's Pager mode: slot C on its frequency (439.9875 MHz until another is typed), its card with the count, the pages in the event log
(MENU 0 4 2 1, or PTT on slot C), unread ones counted in the status bar. All three speeds are read at once (udsp's upocsag), so there is
no speed to choose. The rules for what is shown are Ferrite's: the capcode filter, repeats within ten minutes and pages with nothing to
read left out and counted as hidden. **Names:** Console gives up to sixteen capcodes a name (Decoders › Pager names), shown in the
capcode's place in the popup, on the card, in the list and over the page, for pages logged before it too; a named one's pages with nothing to
read are shown, and Named only (0 4 2 6) leaves the others out. They are in the store's meta sector, after the DTMF memories: a power
cut leaves the old or the new (`every_write` in powercut.rs). Nothing is ever sent on slot C in this mode, nor
after it until the slot is back on its own frequency; and the crossband repeater doesn't start beside it.

| Signal | 512 | 1200 | 2400 baud |
|---|---|---|---|
| Carrier to noise in 20 kHz: 10 dB | 40 of 40 | 40 | 40 |
| 6 dB | 40 | 40 | 40 |
| 5 dB | 40 | 40 | 39 |
| 4 dB | 40 | 40 | 39 |
| 3 dB | 40 | 40 | 33 |
| 2 dB | 39 | 39 | 13 |

45 minutes of static, an empty carrier, speech and Morse gave no page with anything to read. The receiver stays on C while there
is a signal there; otherwise it looks at the other slots as with APRS mode, and a page that starts meanwhile is lost: how many, on a
real channel, isn't known. For 30 s after an over it stays on the active slot, as with APRS mode: no pages are read then.

The sound for a page comes once its transmission has ended, 10 s after the page at most, and one for all of its pages: the decoder hears
nothing while the radio makes a sound, and a sound at once cut the page after it in two. A key's beep still costs what is sent during it.

A page is written to the flash: the first 32 characters in the event log, the whole of a longer one in the sectors below. On a busy
pager channel that is a lot of writing: each of the log's two sectors is erased once in 128 pages, each of the long texts' once in 32.
A sector is good for some 100,000 erases: a long page every ten seconds, day and night, gets there in a year, one every three seconds in
under four months. Only these four sectors wear, and a worn one takes no more records. The capcode filter stops that.

## ACARS (0 3 8)

Ferrite's screen on the slot's receiver: 131.550 MHz at first (its default), 131.725, Europe's, next. The list, the message's page, messages of
several blocks put together, repeats counted, the scan of the frequencies.

| Carrier to noise in 10 kHz | 14 dB up | 13 | 12 | 11 | 10 | 9 |
|---|---|---|---|---|---|---|
| Frames right, of 40 | 40 | 39 | 34 | 24 | 11 | 2 |

1.5 kHz off to either side: 40. A modulation of 0.3 only: 36. The level a hundredth to ten times the usual: 40. Never a wrong frame
with a good check, and none out of 30 minutes of static, a carrier and speech.

**Different from Ferrite's:** # steps the frequencies (there is no strip for slot B) and SIDE2 scans; UP and DOWN past the ends of a
message go to the next one; a message is in the list from its first block, not only when it has ended; the scan waits while a message
is read. The blocks are on the SPI flash, 32 records shared with the long pages, and the list is only what came since the start.
It isn't opened in HF mode (its receiver is the BK4819), as the crossband repeater and the satellites aren't.
A block heard twice, one of the two with a bad check, is one row, the better one's (v0.101, Ferrite's ACARS-2.6; a better copy goes to the top of
the list here, in its row's place there). A message whose bits turn over partway, on a weak signal, is mended (v0.101, Ferrite's decoder of v0.9.19).
The table above is the decoder's before that.
Left out: airline names, a squitter's position, one's own frequencies, the second frequency's rows, Console's ACARS (LINK-77).

## Storage

0x0FE000 to 0x0FFFFF, two sectors of the SPI flash, 32 records of 256 bytes each with its own check, written in turn like the event log: the
texts of pages longer than 32 characters, and ACARS's blocks. They are blank in both dumps of this radio; the first write asks that they are
blank or already ours. A power cut leaves the last record whole or not at all, and the area ours even when it came in the first record ever
(linktest/tests/powercut.rs). The reset (0 9 7 2) erases it. Over the link a page over 192 characters is two
records, as Ferrite's (DEC-4.5), in LOG_READ and as events.

## What it costs

Measured on the private image, with them against without.

| | Bytes |
|---|---|
| The program flash | 12,992 more |
| RAM, fixed | 1,032 more (the slot is 2,120, the modem alone was 1,364) |
| Three pages on the SPI flash: ACARS's list, its keys and the frames, its message (58 to 60) | 3,691, 3,528, 3,870 |
| The event log's page | 3,452 |
| The interrupt's stack | 1,536 (packets alone: 976) |

The time the interrupt takes, in the emulator's model of the core at 135 MHz, as a part of each 2 ms:

| | Mean | Longest | Mean, with Listen on | Longest, with Listen on |
|---|---|---|---|---|
| Nothing but Listen | | | 5.6 % | 17 % |
| CW | 4.0 % | 5 % | 9.5 % | 22 % |
| Packets (APRS) | 5.3 % | 15 % | 9.2 % | 19 % |
| Pager | 6.0 % | 19 % | 11.4 % | 36 % |
| ACARS | 9.8 % | 47 % | 15.2 % | 51 % (64 % seen once) |

ACARS's longest is one block, as a frame ends and its errors are mended, met by Listen's own longest. The samples' buffer holds more than one, and none was
lost. On the radio it is still to be measured.

## SAME, DSC and the rest

- **Weather alerts (SAME, 0 4 5):** greyed "US/CA only", Ferrite's own words for a region without it. Nothing of SAME is here.
- **Marine DSC (channel 70):** in Ferrite's library (udsc), not in any radio image of Ferrite's, and it has no screen there. Not built: the
  others used up this feature's share of the flash.
- **Selcall and AIS:** names in Ferrite's list of the log's sources and nothing else. There is no decoder of them to bring over.

## Not tried yet

Other radios' pages and IDs, weak signals, a busy pager channel; ACARS at all (131.725 MHz in Europe, with an outside antenna); the processor's load and the
battery's life with each of them on. If you can try one, open an issue with what you saw.
