# APRS messages

The rules are Ferrite's (v0.9.17), as far as one receiver and the flash allow. New in v0.84.

**The receive-only build only listens.** With APRS mode on it shows messages sent to your callsign, and keeps them. It can't acknowledge them, so the
sender's radio tries again a few times and then calls the message failed. Writing one says "Receive only". Everything below about sending is the `--transmit` build's.

## Using it

1. MENU 0 8 6 1: your callsign, 6 characters at the most. MENU 0 5 5 1: the SSID after it, 7 until you change it.
2. MENU 0 5 3: APRS mode on. It takes slot C: the region's frequency (UK and Europe 144.800, no region 144.390), FM, its speaker muted. Off gives slot C back.
3. MENU 0 5 2: the messages, newest first. MENU opens one. One that comes in while home shows opens as a card over it; MENU held goes from there to the list.

Sending (`--transmit` only): # in the list writes one, MENU on an open message replies, MENU or PTT sends it. The list says waiting, try 1/5, delivered, failed,
rejected or stopped. RT880 Console's Messages page does the same from the computer.

## The rules

| What | |
|---|---|
| APRS mode | Off by default |
| **It transmits by itself** (`--transmit` only) | With APRS mode on and a callsign set: acknowledgements and repeats go out with nobody at PTT, at Low, about a second each. With no callsign nothing is sent |
| Is it for us | Our callsign and SSID, or our callsign with none. CQ, QST and ALL are shown and never acknowledged |
| Before a transmission | The channel heard clear for 300 ms |
| Our messages | Up to 67 characters, four at once. Sent again after 30, 60, 120 and 240 s, failed 240 s after the fifth try |
| Path | WIDE1-1,WIDE2-1; destination APZ880 |
| Kept | The newest 96 to 128, over a power-off: 0x0EA000-0x0EDFFF of the SPI flash |

Different from Ferrite:

- **One receiver.** It stays on the APRS slot and looks at the active one every 0.4 s, for about 0.16 s: a packet that starts then may be missed.
- **Watch on Zones doesn't run while APRS mode is on:** one receiver can't do both well. Only the slots' own channels are looked at. The Watch setting is kept,
  and the zones are watched again once APRS mode is off.
- The squelch doesn't stop packets: weak ones are read without it opening.
- The tones come from the BK4819's generator, not a DAC. A busy channel is waited out, not given up after 5 s.
- No battery saving while APRS mode is on, and the processor is nearly always busy: expect shorter battery life.
- Left out: beacons, digipeating, queries, FX.25, KISS, automatic replies.

## The stations heard (v0.88)

With APRS mode on, MENU 0 5 1 lists the stations heard, newest first. MENU opens one: its position, course, altitude, path and comment. UP and DOWN go to
the next, EXIT back to the list. MENU there writes it a message (`--transmit` only). RT880 Console's Heard stations page shows the same list, asked for every 3 s.

- **What counts:** every packet read, whoever it is for. One a gateway passes on from the internet counts for the gateway, and for its own sender with the
  gateway as its path.
- **Kept:** the last 24 stations, until the radio is switched off. Ferrite keeps more, and over a restart.
- **What is read:** positions plain, compressed and Mic-E, objects and items, course, speed, altitude, the symbol, the comment. A new position without an altitude
  takes the old altitude away, as in Ferrite. The reader is a small one of this firmware's own (`app/src/report.rs`), tested against Ferrite's.
- **Not here:** distance and bearing (this radio has no GPS), weather in words (it stays as it was sent, in the comment), a map.
