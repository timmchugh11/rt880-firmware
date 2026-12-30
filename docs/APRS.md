# APRS messages

The rules are Ferrite's, as far as one receiver and the flash allow. Messages since v0.84, the stations since v0.88, the rest since v0.96.

**The receive-only build only listens.** With APRS mode on it shows messages sent to your callsign, and keeps them. It can't acknowledge them, so the
sender's radio tries again a few times and then calls the message failed. Writing one says "Receive only". Everything below about sending is the `--transmit` build's.

## Using it

1. MENU 0 8 6 1: your callsign, 6 characters at the most. MENU 0 5 5 1: the SSID after it, 7 until you change it.
2. MENU 0 5 3: APRS mode on. It takes slot C: the region's frequency (UK and Europe 144.800, no region 144.390), FM, its speaker muted. Off gives slot C back.
3. MENU 0 5 2: a row for each station you have messages from, newest first. MENU opens the conversation. One that comes in while home shows opens as a card over it; MENU held goes from there to the list.

Sending (`--transmit` only): hold MENU in the list, Write; MENU on a conversation replies, MENU or PTT sends it. An empty message offers the nine quick ones. The list says waiting, try 1/5, delivered, failed,
rejected or stopped. RT880 Console's Messages page does the same from the computer.

## The rules

| What | |
|---|---|
| APRS mode | Off by default |
| **It transmits by itself** (`--transmit` only) | With APRS mode on and a callsign set: acknowledgements and repeats go out with nobody at PTT, at Low, about a second each. With no callsign nothing is sent |
| Is it for us | Our callsign and SSID, or our callsign with none. CQ, QST and ALL are shown and never acknowledged |
| Before a transmission | The channel heard clear for 300 ms, then a wait by chance, as Ferrite's (since v0.109: before it two of these radios that waited for the same transmission always sent together) |
| Our messages | To a callsign, or a service that is none (WHO-IS): 1 to 9 capitals, digits and hyphens. Up to 67 characters, four at once, numbered 1 to 99, going on over a restart (v0.109). Sent again after 30, 60, 120 and 240 s, failed 240 s after the fifth try |
| Path | WIDE1-1,WIDE2-1; destination APZ880 |
| Kept | The newest 96 to 128, over a power-off: 0x0EA000-0x0EDFFF of the SPI flash |

Different from Ferrite:

- **One receiver.** It stays on the APRS slot and looks at the active one every 0.4 s, for 70 ms (120 at a squelch under 4): a packet that starts then may be missed.
  On a PC, with the usual 300 ms before each packet none of 1,000 was lost; with 150 ms, one in five.
- **Watch on Zones doesn't run while APRS mode is on:** one receiver can't do both well. Only the slots' own channels are looked at. The Watch setting is kept,
  and the zones are watched again once APRS mode is off.
- The squelch doesn't stop packets: weak ones are read without it opening.
- The tones come from the BK4819's generator, not a DAC. A busy channel is waited out, not given up after 5 s.
- No battery saving while APRS mode is on: the receiver never sleeps. Expect shorter battery life.
- **KISS** (MENU 0 5 3): one cable for it and RT880 Console, whose first question ends it.
- Left out: sending objects and items, FX.25, the decode log. Their rows are grey, with why.

## More settings (v0.96)

| Row | What |
|---|---|
| 0 5 1 | The stations heard. Hold MENU there: messages, what was sent, the event log, Traffic (every packet lately, whatever it was) |
| 0 4 8 | Message card: a message to you opens over home, also when it came while you were in a menu (v0.109). Off: a notice for 3 s |
| 0 5 3 | APRS mode Off, On, or KISS: the PC's APRS program has the radio as its modem, at 115200 baud, port 0. The receive-only build gives it what is heard and sends nothing of its |
| 0 5 5 | SSID, symbol, comment, position source, the fixed position, Mic-E |
| 0 5 6 | Beacons (`--transmit` only): off, by hand, every 1 to 60 minutes, after voice; the battery's voltage in them; Smart with a GPS receiver |
| 0 5 7 | A fill-in digipeater (`--transmit` only), off. Don't switch it on without need: a hand-held one in the wrong place makes a busy channel busier |
| 0 5 9 | Path, TX delay, automatic reply |
| 0 6 3, 0 6 4, 0 6 9 | How coordinates are written, the units, the fixed position, typed in: distances and bearings are from it |

**What a `--transmit` build sends by itself** beside acknowledgements: beacons, once a position is set and a timed mode chosen; answers to other stations' questions (`?APRSP`,
`?APRSS`, `?APRSD`, `?APRSH`, `?APRST`, `?PING?`, `?VER`), only while automatic beacons are on; the digipeater's packets; the automatic reply, once in 30 minutes to a station. All are off
until you switch them on, and each asks what an acknowledgement asks: APRS mode, a callsign, the region, a clear channel. None of it has been on the air.

## The stations heard (v0.88)

With APRS mode on, MENU 0 5 1 lists the stations heard, newest first. MENU opens one: how far and which way (from the fixed position), course, altitude, weather, path and comment. UP and DOWN go to
the next, EXIT back to the list. MENU there writes it a message (`--transmit` only). RT880 Console's Heard stations page shows the same list.

- **What counts:** every packet read, whoever it is for. One a gateway passes on from the internet counts for the gateway, and for its own sender with the
  gateway as its path.
- **Kept:** the last 48 stations, 36 of them over a power-off (saved every half hour at the most often on a quiet channel, every quarter on a busy one). Hold MENU on a station's page saves it as a contact, 24 at the most.
- **What is read:** positions plain, compressed and Mic-E, objects and items, course, speed, altitude, the symbol, the comment. A new position without an altitude
  takes the old altitude away, as in Ferrite. The reader is a small one of this firmware's own (`app/src/report.rs`), tested against Ferrite's.
- **Not here:** a map.
