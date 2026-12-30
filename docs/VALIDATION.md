# What was checked

One radio, a Radtel RT-880 without GPS, 2026-12-21 to 2026-12-30. **Measured:** with an instrument (an uncalibrated SDR) or read back from the radio. **By ear:** used and
heard. **Tests:** automatic, on a PC. This is a hobby project's record, not a certificate: nothing here says the radio meets a standard.

v0.82's receive-only build went on the radio on 2026-12-23, v0.84's and v0.87's on 2026-12-24. v0.88's never was: what is said of v0.88 here is the private v0.88's. v0.92's on 2026-12-25, v0.95's (never published: it lost most pages, see below) and v0.96's on 2026-12-26. v0.96's is v0.95's with one line more: on the radio it was installed and its pages tried; the rest of what is said of v0.95 wasn't tried again with it. What is said of the private v0.91 is about the same start of the radio chips. Some of v0.87's results are the private v0.87's, the same code but for the transmit rules ([what differs](PRIVATE-AND-PUBLIC.md)). The other results are v0.78's to v0.81's, which it is made from. What it changes is in the [changelog](../CHANGELOG.md), checked by tests.

**v0.109's receive-only build, this exact file, was on the radio for a quarter of an hour on 2026-12-30:** installed over the private v0.108, looked at over the cable, PTT pressed by hand; then the private v0.109 went on. What is said of a private version below was done with that one: the same code but for the transmit rules and the test commands. **Of the fixes made after a review only one was looked at on the radio** (below), and none in daily use.

## New in v0.109

| What | State | How |
|---|---|---|
| The screens and fonts in one place, over the original firmware's voice prompts | Pass | The private v0.107 over v0.104, then v0.108: the firmware, the fonts and 80 parts read back right, 19 menu pages opened, the channels, settings and the calibration as before but for 12 bytes of the settings' own. The writing stopped once after 3 minutes, home flickering, and was finished with the menu open. v0.108 has the cure, tried in an emulator (4 passes a second before, 205 after) |
| **From v0.96 to v0.109 and back,** cut in the middle and done again; from the original firmware's flash memory | Emulator | Both public files, the bootloader's own code, this version's tools and a dump of a real radio's flash memory. Compared before and after the update, every 4 KB of it: only the block 0x343000-0x3AAFFF changed. PTT on home and eleven screens then: never keyed |
| **The voice prompts saved and put back** | Tests, emulator | All 556 KB the same to the byte, by the installer's own copy and by a full backup made under v0.96 (`dump-spi`: all 4 MB right, 7 minutes); cut at many places and done again. **Not done on a radio, and nobody has heard the original firmware without them or after** |
| Older tools refuse the file before anything is changed | Tests | v0.96's `rt880_flash.py` and its check |
| Watch on Zones and scans: speed | Pass | The private v0.104, v0.107, v0.108 and v0.109: 51 to 52 channels a second on 18 frequencies, 14 with v0.103 measured the same way just before. **That is with the cable in use, which keeps the processor awake.** With nothing asked over the cable, the private v0.109: about 32 (29 to 38, worked out from where the round stood after 118 short waits); an emulator says 33, and 12.5 for v0.96; a two-channel scan 44 steps a second. In the receive-only file a scan started, went round 16 frequencies and stopped; its speed can't be measured there |
| The same: calls found | Emulator | With the noise as measured on the radio: 80 of 80 on Zones, 16 of 16 in a scan. **No real call yet** |
| The boot picture sent and stored | Pass | The private v0.107 and v0.108: by the tool, and by the private RT880 Console; read back, all 76,800 pixels right |
| The boot picture shown | Emulator | Pixel for pixel, 1.6 s after switching on; a key, PTT or a call ends it; a damaged one gives the logo |
| Menus redraw only what changed | Pass | The private v0.98 and v0.99: a row in 44 ms, 143 before; 166 menu screens read over the cable, the same as before |
| The fixes after a review, listed in the [changelog](../CHANGELOG.md): Watch on Zones, scans, renumbered channels, channel-only mode, settings that change at MENU, satellites, Console's lists, GPS in Low Power Mode | Tests, emulator | For each a test that failed before the fix and passes with it (`linktest/tests`: watchscan, renumber, chanonly, previews, sats, lists, gps), then all the other tests. The private v0.109 with them passed the usual checks in an emulator but for one, a known false alarm; v0.108 to v0.109 and back is among them. They don't try each fix by itself. On the radio, with the private v0.109: looking through APRS mode and leaving with EXIT changed nothing, on the screen or in the flash memory. **The others weren't tried on a radio** |
| One DTMF digit reported twice counts once; DTMF decode on and off | Pass | The private v0.97 and v0.100, digits from an SDR on 446.09375 MHz: about 200 heard, one doubled by the chip and left out. A digit can still be missed or made up on a weak signal |
| 10 and 50 kHz steps | Pass | The private v0.102: tuned up and down; the scope opened at both |
| ACARS on weak signals; the battery's new curve | Tests | No ACARS message heard; the battery was charging |
| A whole day without a restart | Pass | The private v0.100, 25 hours and 48 minutes; v0.101, 19 and a half |
| A second receiver, to scan with both | It can't | The transmit-only chip works as a receiver but hears nothing of the antenna: at least 48 dB deafer ([HARDWARE.md](HARDWARE.md)) |

## The receive-only build

| What | State | How |
|---|---|---|
| No way to transmit | Pass | No key-up function in the image (its symbols read); every value of the four transmit registers tried against the rule as it is compiled; PTT in every region and band, and 200,000 random keys: no transmit command. On the radio, PTT says "Receive only" and another radio on the frequency hears nothing (v0.109: it says so, and the radio's own state never said it transmits; no other radio listened) |
| Every other way to send: messages, beacons, Console's beacon, acknowledgements, answers, the digipeater, KISS, the repeater | Pass | Tests (`linktest/tests/sends.rs`, v0.96): each tried in both builds with everything set for it. The build that transmits sends each; this one none |
| All the automatic tests of v0.109 | Pass | 620 of the build that transmits, against Console's and Ferrite's code; the 4 of long random use again, ten times as long; 7 of the receive-only build |
| The same source, the same file | Pass | Built in several folders on one PC: identical. On another PC or system: untested |
| Installed on the radio over the cable, starts, read back the same; channels and settings unchanged | Pass | v0.82, v0.84, v0.87, v0.92, v0.95, v0.96 (the last two with RT880 Console 0.4.0), v0.109 (over the private v0.108, with the private version of these tools; the calibration, the channels, the settings and the boot picture the same to the byte, 19 menu pages opened) |
| The calibration unchanged; the bootloader recognised; register writes over the cable refused | Pass | v0.82 |
| Receives calls as before; About says RX only and that the bootloader is known; a channel renamed on the radio is still there after switching off | Pass | v0.82, by hand |

## The radio chips' start (new in v0.92)

| What | State | How |
|---|---|---|
| A chip with the 37 wrong values of 2026-12-25 put right by the start | Pass | The private v0.91: the values written into the chip on purpose, the radio deaf (-137 dBm on 70 cm); after the start one reset, all 52 registers looked at right on both chips, the usual -78 dBm and the FM stations back |
| The same with v0.90, which doesn't reset | Fail, as expected | The radio stayed deaf. In an emulator v0.90 transmitted with the crystal's setting wrong |
| Random values in the chip; no ID; a chip that no reset helps, either one: four tries, said on the screen, nothing keyed | Pass | An emulator running the whole firmware |
| Normal starts | Pass | The private v0.91, off for about 2, 9, 12 and 76 seconds and 9 minutes: 5 of 5 right after one reset, the usual levels. Switching on had cleared the chips by itself each time, so the fault didn't come back to be cured. After hours off: not done yet |
| Why switching on didn't clear the chip | Not known | |

## New in v0.96

| What | State | How |
|---|---|---|
| The screens' code on the flash memory: written, checked, run | Pass | The private v0.89 to v0.96, over the cable: read back the same, channels and settings unchanged. 126 screens opened. One bit cleared on purpose: "Page missing" there, the others worked, and `--fonts` put it right |
| An install cut short anywhere, then done again; v0.92 to v0.96 and back | Tests | Against a model of the bootloader and the flash memory, and in an emulator. This build hasn't been written over v0.92 on a radio |
| Data already where the screens go: said, copied to a file, replaced only when asked to | Tests | Against the same model, the power gone in the middle too; and RT880 Console 0.4.0 with this build in an emulator: the copy the same to the byte |
| Pages | Pass | This build and the private v0.96, a test signal on 446.09375 MHz, nothing on the cable: 24 of 24 each, 8 at each speed. v0.95 read 7 of 24 like that, and all of them only while the cable was busy ([why](DECODERS.md)) |
| Morse IDs | Pass | v0.95 and the private v0.93 and v0.96, the same signal: 2 of 2 each |
| APRS stations heard | Pass, with a doubt | 144.800 MHz. The private v0.95 at 0.013 mW: 15 of 15. v0.95 at 0.003 mW: 20 of 20 in the last two runs; in the runs before, half or more were lost, until the SDR's connection dropped and came back. Probably the SDR's fault; not established |
| ACARS; other radios' pages and IDs; weak ones | Untested | |
| Range scans, the Local zone, HF mode, fox hunt, satellites, sounds, the red LED, the key light, Low Power Mode, auto power off, the PIN, KISS with a PC's program | Tests | Opened on the radio, not used in earnest |
| An RT-880G's GPS receiver | Untested | No RT-880G here |
| Restarts, faults | None seen | A few hours of tests with v0.96; later versions ran for a day (above) |

## Receiving

| What | State | How |
|---|---|---|
| FM, NFM, squelch, CTCSS, DTMF, FM broadcast, RDS | Pass | By ear, daily use |
| DCS | Pass | By ear: opened and rejected |
| Watch, scan, scope, counter, tone search | Pass | Used on the radio |
| Watch on Zones with real calls; a channel renamed on the radio | Pass | v0.82, by hand |
| Watch on Zones finds a call by itself | Pass | v0.87, v0.92 and v0.95, a test signal on 446.09375 MHz: 3 of 3 each, within 1.5 s |
| A stored channel receives | Pass | v0.92 and v0.95, the same signal, 0.005 mW beside the radio: 6 of 6 each, about -58 dBm |
| Watch off watches nothing | Pass | v0.92 and v0.95, slot B active and the signal on slot A's channel: not opened in 3 sends. With A+B: opened in 3 of 3 |
| Watch A+B+C with the active slot where the radio has no receiver (700 MHz) | Pass | v0.87, the same signal: 3 of 3 on the next slot. v0.86: 0 of 3 |
| A channel stored as WFM off the broadcast band | Pass | v0.86, the same signal: heard in FM, 3 of 3 at -51 dBm; v0.87 3 of 3 at -42 dBm. At -59 dBm in a noisy place 0 of 3, and the same on a channel stored as FM; in NFM 3 of 3 |
| Sensitivity, squelch levels, rejection of the next channel, against stock | Untested | Needs a signal source and attenuators |
| Airband AM | Inconclusive | Hiss alone |
| AM, SSB and CW below 30 MHz | Untested | No antenna |

## APRS (messages v0.84, stations heard v0.88)

A test signal from an SDR beside the radio, 0.005 mW or less. On 433.525 MHz the radio had the bench image: the same receiving code, its power stage held off.

| What | State | How |
|---|---|---|
| This build on 144.800 MHz: messages read and kept, none answered | Pass | v0.84 and v0.87, 10 of 10 each; the SDR heard nothing from the radio after any of them. The signal was 17 dB over the noise; at 4 dB none was read |
| Messages to the radio read, shown and kept, on 433.525 MHz | Pass | 10 of 10, at two levels |
| Acknowledged; the radio's own messages sent and seen delivered (`--transmit`'s code) | Pass, with the power stage off | 10 of 10 acknowledged, 3 of 3 delivered. In a later talk by hand three acknowledgements in a row weren't heard by the SDR: not explained |
| The message rules, the packets | Pass | Tests, against Ferrite's own code |
| The message screens: the card over home, the list, a message, and back | Pass | v0.87, 10 messages to the radio over two runs |
| Menus with APRS mode on | Pass | A menu row in 169 ms, 124 without |
| The receive-only build never answers a message | Pass | On the air as above. Tests: 60 s after one, and 200,000 random keys: nothing to send |
| RT880 Console's Messages page | Pass | With this build: the kept messages shown, sending one refused |
| The stations heard: a status, positions, Mic-E, one passed on by a gateway, weather, a station heard twice | Pass | The private v0.88 on 144.800 MHz, 15 dB over the noise: 7 of 7 kept right, nothing sent back. The list, a station's page and the way out read back from the radio |
| The same on this build | Pass, one packet missed | v0.92 on 144.800 MHz: 6 of 7 packets read and kept right, nothing sent back. The list and a station's page read back from the radio |
| RT880 Console's Heard stations page | Pass | The private v0.88 and the private Console: the same seven, over the cable |
| What a packet says of its station | Pass | Tests, against Ferrite's own parser: its sample packets, and 400,000 damaged ones |
| Stations heard: compressed positions, objects and items, more than 24 stations | Tests | Not tried on the radio |
| Another make of radio; real stations; a busy channel; the power stage on; battery life | Untested | |

## Keeping going

| What | State | How |
|---|---|---|
| Every menu and setting opened and closed on the radio | Pass | v0.87: 155 rows, 66 settings, no restart seen |
| An install cut off half way, then done again with `--recover` | Pass | v0.87: a USB hub dropped out at block 52 of 246. Written whole through the bootloader; channels, settings and calibration unchanged |
| Hours of random keys, calls and cable traffic; the clock's wrap at 49.7 days | Pass | Tests |
| Power lost at every step of a write: at most the change being made is lost | Pass | Tests |
| Install over the cable, read back; channels, settings and calibration the same before and after | Pass | v0.80 to v0.82, byte for byte |
| Install with PTT held at switch-on, the way a first install goes | Pass | v0.82: this release's file with this installer, read back the same; channels and calibration unchanged. The radio had this firmware before, not Radtel's. RT880 Console's Windows program did the same with v0.81. Over Radtel's V1.16: a build after v0.96, read back the same; its channels, settings, fonts and screens and the calibration as before V1.16, byte for byte |
| The installer writing the fonts onto a radio that has none | Tests | Its look at the area first, and the order it erases in, are new and were tried against a model of the radio only |
| A crash restarts the radio | Pass | v0.81: about 3 s after a fault, 30 s after the program stops. With PTT held: untested |
| Back to Radtel's firmware | Pass | V1.16, twice, with `rt880_flash.py`: it started, had its channels and received. The second time with PTT held at switch-on, the only way the tool sends it now ([RECOVERY.md](RECOVERY.md)): it started by itself, not transmitting. From RT880 Console, and with Radtel's own program: untested |

## Transmitting (only in the `--transmit` build, not released)

433.525 MHz, over the air, v0.78 and v0.79, with an SDR.

| What | State | Result |
|---|---|---|
| Frequency | Pass | Some 250 to 300 Hz low (0.7 ppm) |
| CTCSS | Pass | 88.5 Hz, 398 Hz deviation |
| DCS | Decoded. **Level not settled, looks low** | 226 Hz of deviation, 300 to 500 recommended; but the recording held two presses instead of one, so it has to be measured again |
| The USB cable's adapter while transmitting | **Fail** | Dropped off the computer at every press |
| Voice deviation | Pass for one loud voice | 1.4 kHz NFM, 4.4 kHz FM. The limiter wasn't driven |
| The next channel, the same voice | Pass | -72 dB NFM, -70 dB FM, or less |
| DTMF, end tone, 1750 Hz, time-out, clean stop | Pass | |
| Cut off by its own clock | Pass | 0.3 s after PTT, 1.5 s after the program stops, or the time limit; tried with nothing keyed |
| **Low, Mid, High** | **Inconclusive** | Couldn't be told apart, and too few good presses for a figure. Needs a power meter |
| **2 m, and the rest of 70 cm** | **Never measured** | Used on the air |
| Harmonics, spurious signals, watts | Untested | No equipment |

**Before the build that transmits is released:** Low, Mid and High on a power meter, 2 m measured as 70 cm was, harmonics and other unwanted signals looked at, and a crash with PTT held.
