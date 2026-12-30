# The RT-880G's GPS

The RT-880G is the RT-880 with a GPS receiver on a second board. This firmware is one image for both: it finds the receiver by
listening for it, and a radio without one works as if this weren't there. **No RT-880G has run it yet:** the
wiring below is read out of other firmware, everything else is proven with made-up sentences, the simulator and an emulator.

**This firmware isn't offered for the RT-880G.** Its board may differ in ways nobody here knows, and the installer asks for an RT-880 without GPS. If you have an
RT-880G and would take the risk of trying it, open an issue first. The last part is a checklist for that.

## What is known of the hardware, and what isn't

| | What | How sure |
|---|---|---|
| The line | The receiver's output goes to PA3, USART2's receive (0x40004400, interrupt 38, pin mux 7), 9600 baud, 8N1 | Two sources: fagci's AGENTS.md (connector J507's GPS-RXD) and nicFW v5.18.05's set-up at 0x08009460 |
| Back to it | Nothing. The receiver can't be set up, put to sleep or asked anything | The same two; J507 has no line for it |
| What it says | At least $GNGGA and $GNRMC, once a second; an ATGM336H type | nicFW reads those two. The other sentences are read here too when they come |
| Its rate | 9600. Stock V1.16 lets its owner choose 4800 to 256000, so another one is possible | Stock's menu |
| Its power | **PB9, high.** nicFW drives it high with its GPS setting on and low with it off, also around receive and transmit when told to. Stock V1.16 drives it high with the GPS on | Two firmwares written apart do the same. Not proven on a radio: it might be an enable, a supply or something the receiver doesn't mind |
| ANC POWER-EN | PC3, on J507 too. Stock raises it only while its extra modem (a CMX868) is sending. Left alone here | Read out of stock |
| A radio without a receiver | PA3 floats: it gets the MCU's pull-up, so nothing is heard | The data sheet. The private v0.90 to v0.96 ran on a standard RT-880 with no harm seen from the search |

PB9 is also the reset of the SI4732, the broadcast receiver. It is held high while either the GPS or the SI4732 wants it, and the reset's
short pulse at the SI4732's start stays: the receiver may lose its supply for a millisecond then, and find its fix again. On a standard
radio the one thing that changes in the hardware is that PB9 is high for the ten seconds of the search after each start.

## How it works

- **Is there one?** After each start the line is listened to for ten seconds. One whole sentence with a good checksum: this is an
  RT-880G until it is switched off. Silence: a standard RT-880, the port and its interrupt go off, MENU 0 6 has its grey "no GPS here"
  rows as before, and nothing of a GPS shows anywhere or is told to Console. Bytes but no sentence: 38400, 115200, 57600, 19200 and
  4800 are tried too, 2.5 seconds each; if none reads, it is noise and the port goes off.
- **On** is Ferrite's MENU 0 6 1: Off, Auto (on for what needs a position, and a minute after; the default) or On. Off is off for the
  search too. MENU 0 6 8 turns it off while receiving, transmitting or both.
- **Low Power Mode (0 7 7 2) comes before all of them,** On too: the receiver is off while it lasts and back by itself after it, with a
  new fix to wait for. That is Ferrite's rule (PWR-24.4), and what sends a position by itself, APRS mode with its beacons, is off in
  the mode, as the satellites' pages are (an alarm already set goes by the clock). The pages of 0 6, a waypoint's arrival and the clock
  from GPS wait. Until v0.108 On went on in it. Two things still switch it on:
  the search of the first ten seconds, or a radio started in the mode would not know that it is an RT-880G, and the receiver's own
  page (hold MENU in 0 6), which is there to try it. The broadcast receiver, which shares PB9, is off in the mode as well, so the pin
  is low then.
- **Receiving:** an interrupt a byte into 256 bytes, taken out by the main loop. A lost or spoilt byte costs its sentence, never a wrong
  one. While the radio transmits what comes is thrown away and counted (nothing runs from the SPI flash then); it goes on with the next
  sentence afterwards.
- **Reading** is Ferrite's own reader, unchanged, run from RAM ([INTERNALS.md](INTERNALS.md#screens-that-run-from-ram)).
- **The position** (App::place): the last fix up to 3 minutes old, then the fixed position, then none. After 10 seconds its age is
  shown. APRS distances, the satellites and Console use it, and say which it is. So do the channels with a position of their own: how far
  each is, and the Local zone (MENU 0 2 5), found again as the radio moves. Those two don't switch the receiver on in Auto (Ferrite's
  don't either): for driving with them choose On.
- **The clock** (MENU 0 6 6, "24 h, GPS" or "12 h, GPS"; GPS is Ferrite's default) comes from a valid $..RMC alone.
- **Waypoints:** 63, at 0x0D5000-0x0D5FFF on the SPI flash, Ferrite's records. The sector is written only when it is blank or already
  has our mark; anything else there is left alone and the list stays empty. A power cut at any point loses the change under way and
  nothing else. The reset (MENU 0 9 7 2) empties it.
- **APRS beacons** ([APRS.md](APRS.md) for when one may go at all; only in a build that transmits), all as Ferrite's:
  - **From where:** MENU 0 5 5 "Position source". At GPS, with a receiver there and switched on, the fix and nothing else: the fixed
    position doesn't stand in for it. At Fixed, or on a radio without a receiver, the fixed position. The course, the speed and the height
    go with a fix.
  - **At a start,** while the receiver is still looked for, beacons left on wait as with one there: ten seconds on a radio without a
    receiver, then its fixed position goes.
  - **How old:** a fix older than the time between two beacons isn't sent (APRS "Every 1 min": 60 s; at the most the 3 minutes above).
  - **No fix:** a beacon that is due waits up to 2 minutes for one, with GPS "Auto" switching the receiver on for it, then it is
    skipped: "No beacon sent, no GPS fix".
  - **Smart beacons** (MENU 0 5 6 1 "Smart", off until chosen, there only once a receiver has been found): slowly when standing, often when
    fast, and at a turn. If they were left on in a radio whose receiver isn't found any more, none is sent.

| Page | Keys |
|---|---|
| MENU 0 6 2, position | ▲▼ or MENU: the satellites; # marks a waypoint here; hold MENU: the options |
| The satellites | The sky and a bar for each satellite's signal |
| MENU 0 6 7, waypoints | ▲▼, MENU goes to one (distance, bearing, an arrow, time to go); hold MENU: the options (arrival alarm, delete) |
| MENU 0 5 6 6, smart beacons | Their preset (Walking, Cycling, Driving, Custom) and its seven values: ▲▼ a row, MENU or # up, * down. Changing a value makes it Custom |
| **The receiver** | **Hold MENU in MENU 0 6, on any radio.** What comes from it, counted. * lets PB9 go low and high again, # tries the next rate |

The receiver's page listens for as long as it is open, on a radio where nothing was found too. It doesn't say where the radio is, so a
photo of it can be shared.

**Not here:** a track log (Ferrite has none), a waypoint typed in on the radio (Console adds them; the fixed position can be typed, also as a
grid square: MENU 0 6 9), sleep for the receiver (there is no line to it).

## What it costs, and what was measured

Beside the same firmware without it (2026-12-25, the decoders and everything else in):

| | |
|---|---:|
| Program flash | +4,800 bytes: 242,074 in all, 9,798 free |
| RAM always taken | +715 bytes: 256 the line's ring, 424 the reader, the satellites and the last fix, 16 for pages that are missing |
| Nine pages that run from RAM (61 to 69) | 26,000 bytes of the SPI flash, the longest 3,940 of 4,096 |
| Waypoints | 4 KB of the SPI flash, 0x0D5000 |

The reader runs from a page, not from the program flash: 3,136 bytes less there. The pages no longer fitted in two places on the SPI flash and took a
third; since v0.106 all are in one (docs/HARDWARE.md).

In the emulator, with the real image: a receiver at 9600 was found by the first sentence, at 38400 after 6 s, at 4800 after 16. Over some
minutes of sentences on every page not one byte was lost. A line of noise at up to 460,800 baud never held up the main loop, the cable or
the APRS samples (24,000 a second, each within about 1 microsecond), and was given up 13 seconds after it began. During 20 seconds of transmitting no page was
loaded, and the next sentence after it was read; PTT over each of the GPS's pages came back to the page. A standard radio got no interrupt, wrote
nothing and loaded no page.

## Checklist for an RT-880G

Thank you for trying it. Back up the radio first, with the tool you already use, and keep that file. Do this
outdoors, with nothing being transmitted. **A photo of the receiver's page answers most questions on its own.**

1. Switch the radio on and wait 15 seconds. Press MENU, 0, 6: is **GPS** black, or grey with "no GPS here"?
2. In that list **hold MENU**. Photograph the page after 10 seconds. The first line says what is wrong, if anything:

   | It says | It means | Then |
   |---|---|---|
   | The receiver talks | The line, the rate and the power are right | Go on with 3 |
   | Nothing on the line | No bytes: no power, or another pin | Press *, wait 10 s, photograph it, press * again |
   | No bytes: noise, or another rate | Something is sent, not at this rate | It tries the other rates by itself: wait 20 s, photograph. # tries the next by hand |
   | Bytes, but no sentence | The rate may be right, the words aren't what was expected | Photograph it twice, 10 s apart |
   | It talked, now it doesn't | It stopped | Say what you did just before |

3. Press * on that page: "Power PB9" says "held low". Does "Bytes" stop counting within a few seconds? Press * again: does it start again, and how long
   until there is a fix? (This is the one thing nobody knows: whether PB9 is its power.)
4. "Bad sum", "Framing", "Overrun", "lost": which of them grow, over a minute?
5. "Last" shows a sentence's name. Write down the names that pass: GNGGA, GNRMC, GNGSA, GPGSV, BDGSV, ...
6. Wait for a fix (a few minutes outdoors the first time). MENU 0 6 2: position, height, speed and the grid square, against a phone.
   Hold the photo back if you don't want to say where you are: the receiver's page says nothing of it.
7. MENU on that page: the satellites. Do the bars move, are some of them "used"?
8. Set the clock to "24 h, GPS" (MENU 0 6 6) and the time zone (0 6 5): right to the second?
9. Switch the radio off and on: seconds to the first sentence, and to the fix.
10. Walk 100 m: speed and course right? Mark a waypoint (#), walk away, open it (MENU 0 6 7): distance and arrow right?
11. **FM and shortwave:** listen to a broadcast station (its receiver shares PB9). Does the GPS lose its fix when it is opened or
    closed? Does the broadcast receiver still work with the GPS on, and with it off?
12. Set "GPS off during" to "Transmit" (MENU 0 6 8), and into a dummy load on a channel you may use, transmit for 5 seconds. Does "Dropped
    on TX" or "Framing" jump? Does the fix come back, and after how long?
13. Only if you are licensed for APRS and use it already: position source GPS (MENU 0 5 5), one "Beacon now". Does another station or
    aprs.fi put you where you are? Then Smart (MENU 0 5 6 1, preset in 0 5 6 6) on a short drive: more beacons at turns than on the straight?
14. Set GPS to Off (MENU 0 6 1). Does the receiver's own light, if it has one, or the battery's current change?

Send back: the photos of steps 2 and 3, the names of step 5, the answers, the radio's label (model, hardware version) and the firmware's
version from the last line of the receiver's page. If the radio has another connector or board inside, a photo of it helps most of all.
