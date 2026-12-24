# rt880-ui

**Experimental, unofficial firmware for the Radtel RT-880 without GPS.** It puts Ferrite's screens, menus and Console link on that radio.

Built from [Ferrite](https://ferritefw.dev) by Alex Harvey, on Ferrite's own libraries. It isn't a Ferrite release, and the Ferrite project
doesn't support it: please don't take its faults to them. What is known of the RT-880's hardware comes largely from
[fagci's rt880-fw](https://github.com/fagci/rt880-fw): without that work this wouldn't exist. More in [NOTICE.md](NOTICE.md).

![Home](docs/screens/home.png) ![Band scope](docs/screens/scope.png) ![Tones](docs/screens/tones.png) ![About](docs/screens/about.png)

## Before you install it

- **One radio only: the Radtel RT-880 without GPS.** Not the RT-880G, the RT-950 Pro or anything else. The radio's bootloader checks nothing: it would
  take this file on the wrong radio, and that may damage it. See [the radios](docs/HARDWARE.md#which-radios).
- **It has run on one radio.** It is a beta by a hobbyist: expect faults, and don't rely on it for anything that matters.
- **Transmitting is switched off in this release.** Not because it doesn't work: see [below](#why-it-doesnt-transmit).
- **Your factory calibration and the stock bootloader are never written.** So going back to Radtel's firmware should work, with
  Radtel's own updater, but it hasn't been tried yet ([RECOVERY.md](docs/RECOVERY.md)). Your stock channels stay in the radio but aren't read: this firmware keeps its own.
- No warranty of any kind. It's free, for noncommercial use ([LICENSE.md](LICENSE.md)).

## What it does

| | How far it has been tried |
|---|---|
| Receive FM and NFM, squelch, CTCSS, DCS, DTMF decoding, S-meter | Daily use |
| FM broadcast with RDS | Daily use |
| Watch over three slots, scan, monitor, mute, band scope with waterfall, frequency counter, tone search | Used on the radio |
| Watch on Zones (every channel of the slots' zones; not while APRS mode is on), the channel editor on the radio | Used on the radio |
| The zone editor, key lock modes, DTMF memories, home layouts | Automatic tests; little or no use on the radio |
| [APRS messages](docs/APRS.md): this release shows and keeps those sent to you, and can't acknowledge them | New. 10 of 10 read from a test signal on 144.800 MHz; none from anybody else's radio yet |
| [The APRS stations heard](docs/APRS.md): who, where, course, comment. In the source since v0.88, not in a download yet | New. 7 of 7 test packets read and kept right; no real station yet |
| Airband AM | Built; no station heard yet |
| AM, USB, LSB and CW below 30 MHz (the SI4732; SSB needs the patch the stock firmware leaves in the radio) | Built; no antenna to try it with |
| [RT880 Console](https://github.com/timmchugh11/rt880-console-app), a program for the PC: channels, settings, live screen, sound, updates over the cable | Daily use |
| Transmit FM and NFM on 2 m and 70 cm, tones, DTMF, end tone, 1750 Hz | Works, used on the air. Not in this release: [why](#why-it-doesnt-transmit) |

Not there: GPS, APRS beacons and distances, other digital modes, Bluetooth, transmitting on HF or 800 MHz.

## Why it doesn't transmit

Transmitting is written and works: it has been used on the air on 2 m and 70 cm. On 70 cm its frequency, CTCSS tone, voice and time-out were measured with a software radio and
were right. But some of it hasn't been verified, and a fault in a transmitter is other people's problem too:

- **Low, Mid and High power** have not been measured. The one try, over the air, couldn't tell them apart.
- **2 m** has been used but never measured.
- **Harmonics and other unwanted signals** have not been measured on any band.
- **Restarting after a crash with PTT held** hasn't been tried on the radio.

So this release can only receive, and pressing PTT says "Receive only". The transmitter's code is all here. If you know what you are doing you can build it in with
`python tools/build.py --transmit`: at your own risk, into a dummy load first, on bands your licence covers. It then sends nothing until you have set your region. A release
that transmits comes once the list above is done. If you have a power meter or a spectrum analyser and an RT-880, your measurements would help.

Nothing here says the radio meets any standard, with this firmware or without it.

## The documents

| | |
|---|---|
| [INSTALL.md](docs/INSTALL.md), [RECOVERY.md](docs/RECOVERY.md) | Putting it on, and getting back |
| [KEYS.md](docs/KEYS.md), [APRS.md](docs/APRS.md) | What each key does; APRS messages |
| [KNOWN-ISSUES.md](docs/KNOWN-ISSUES.md) | What is wrong |
| [VALIDATION.md](docs/VALIDATION.md) | What was checked, how, and what wasn't |
| [BUILDING.md](docs/BUILDING.md), [TOOLS.md](docs/TOOLS.md) | Building it, the same file each time; the scripts |
| [HARDWARE.md](docs/HARDWARE.md), [INTERNALS.md](docs/INTERNALS.md) | The radio's hardware; the cable link, the storage |
| [PROVENANCE.md](docs/PROVENANCE.md), [NOTICE.md](NOTICE.md), [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md) | Whose work it is, and the licences |
| [CHANGELOG.md](CHANGELOG.md) | What changed |

## How it stays safe

- **Receive only** in the normal build: no key-up is in the image, and every value the receiver chip's transmit registers could be given is tried against
  the rule as it is compiled. A test presses 200,000 random keys and looks for a transmission.
- **On a radio with another bootloader** than the one tried, it never transmits.
- **The build that transmits:** nothing goes out until a region is set. A new radio's example channels are receive only, every slot starts on Low.
  A clock of its own turns the transmitter off when PTT is let go, when the firmware stops, or at the time limit.
- **Nothing sent over the cable makes it transmit,** with one exception in the build that transmits: a message Console writes goes out when APRS mode is on.
  APRS mode is also the one thing that transmits with nobody at PTT. It is off until you turn it on, and sends nothing without a callsign.
- **A crash** turns the transmitter off and restarts the radio.
- **It writes only its own part of the flash memory.** Where that holds data it doesn't know, it saves nothing there, and the installer stops before it writes the fonts.

## Layout

| Path | What |
|---|---|
| `app/` | The user interface, one state machine for the radio and the simulator |
| `radio/` | The hardware side: display, keys, receivers, transmitter, cable |
| `sim/` | A simulator for the PC: `cargo sim` |
| `linktest/` | The tests, against Console's and Ferrite's own code |
| `tools/` | Building, installing, checking |
