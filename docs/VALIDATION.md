# What was checked

One radio, a Radtel RT-880 without GPS, 2026-12-21 to 2026-12-23. **Measured:** with an instrument (an uncalibrated SDR) or read back from the radio. **By ear:** used and
heard. **Tests:** automatic, on a PC. This is a hobby project's record, not a certificate: nothing here says the radio meets a standard.

v0.82's receive-only build went on the radio on 2026-12-23. The other results are v0.78's to v0.81's, which it is made from. What it changes is in the [changelog](../CHANGELOG.md), checked by tests.

## The receive-only build

| What | State | How |
|---|---|---|
| No way to transmit | Pass | No key-up function in the image (its symbols read); every value of the four transmit registers tried against the rule as it is compiled; PTT in every region and band, and 200,000 random keys: no transmit command. On the radio, PTT says "Receive only" and another radio on the frequency hears nothing |
| The same source, the same file | Pass | Built in several folders on one PC: identical. On another PC or system: untested |
| Installed on the radio over the cable, starts, read back the same; channels, settings and calibration unchanged; the bootloader recognised; register writes over the cable refused | Pass | v0.82 |
| Receives calls as before; About says RX only and that the bootloader is known; a channel renamed on the radio is still there after switching off | Pass | v0.82, by hand |

## Receiving

| What | State | How |
|---|---|---|
| FM, NFM, squelch, CTCSS, DTMF, FM broadcast, RDS | Pass | By ear, daily use |
| DCS | Pass | By ear: opened and rejected |
| Watch, scan, scope, counter, tone search | Pass | Used on the radio |
| Watch on Zones with real calls; a channel renamed on the radio | Pass | v0.82, by hand |
| Sensitivity, squelch levels, rejection of the next channel, against stock | Untested | Needs a signal source and attenuators |
| Airband AM | Inconclusive | Hiss alone |
| AM, SSB and CW below 30 MHz | Untested | No antenna |

## Keeping going

| What | State | How |
|---|---|---|
| Hours of random keys, calls and cable traffic; the clock's wrap at 49.7 days | Pass | Tests |
| Power lost at every step of a write: at most the change being made is lost | Pass | Tests |
| Install over the cable, read back; channels, settings and calibration the same before and after | Pass | v0.80 to v0.82, byte for byte |
| Install with PTT held at switch-on, the way a first install goes | Pass | v0.82: this release's file with this installer, read back the same; channels and calibration unchanged. The radio had this firmware before, not Radtel's. RT880 Console's Windows program did the same with v0.81 |
| The installer writing the fonts onto a radio that has none | Tests | Its look at the area first, and the order it erases in, are new and were tried against a model of the radio only |
| A crash restarts the radio | Pass | v0.81: about 3 s after a fault, 30 s after the program stops. With PTT held: untested |
| A whole day without a restart | Not done yet | |
| Back to Radtel's firmware | Untested | |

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
