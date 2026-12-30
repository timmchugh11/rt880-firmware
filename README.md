# rt880-ui

**Experimental, unofficial firmware for the Radtel RT-880.** It puts Ferrite's screens, menus and Console link on that radio. So far it has only run on the standard model, without GPS.
Support for the RT-880G's GPS is built in, but no RT-880G has run it yet.

Built from [Ferrite](https://ferritefw.dev) by Alex Harvey, on Ferrite's own libraries. It isn't a Ferrite release, and the Ferrite project
doesn't support it: please don't take its faults to them. What is known of the RT-880's hardware comes largely from
[fagci's rt880-fw](https://github.com/fagci/rt880-fw): without that work this wouldn't exist. More in [NOTICE.md](NOTICE.md).

![Home](docs/screens/home.png) ![Band scope](docs/screens/scope.png) ![Tones](docs/screens/tones.png) ![About](docs/screens/about.png)

## Before you install it

- **For now, install it only on the standard RT-880, without GPS.** The RT-880G's board may differ in ways nobody here knows. If you have one and would take the risk, open an issue first: [GPS.md](docs/GPS.md).
- **Not for the RT-950 Pro or anything else.** The radio's bootloader checks nothing: it would
  take this file on the wrong radio, and that may damage it. See [the radios](docs/HARDWARE.md#which-radios).
- **It has run on one radio.** It is a beta by a hobbyist: expect faults, and don't rely on it for anything that matters.
- **Transmitting is switched off in this release.** Not because it doesn't work: see [below](#why-it-doesnt-transmit).
- **Your factory calibration and the stock bootloader are never written.** So you can go back to Radtel's firmware: V1.16 was put back on
  one radio and works, and this firmware went on again after it. Do it the way [RECOVERY.md](docs/RECOVERY.md) says, with PTT held at switch-on. Your stock channels stay in the radio but aren't read: this firmware keeps its own.
- **From v0.109 on it takes the place of the original firmware's voice prompts.** This firmware doesn't use them; without them the original one says nothing, or noise. The installer asks first and saves them on your computer:
  **keep that file.** It goes back in before you return to the original firmware ([RECOVERY.md](docs/RECOVERY.md)). Putting it back has been tried in an emulator, not on a radio yet.
- No warranty of any kind. It's free, for noncommercial use ([LICENSE.md](LICENSE.md)).

## What it does

| | How far it has been tried |
|---|---|
| Receive FM and NFM, squelch, CTCSS, DCS, DTMF decoding, S-meter | Daily use |
| FM broadcast with RDS | Daily use |
| Watch over three slots, scan, monitor, mute, band scope with waterfall, frequency counter, tone search | Used on the radio |
| **[New in v0.109](CHANGELOG.md)**: much faster scans and Watch on Zones | Timed on the radio: about 32 channels a second, and 52 with a cable in use, where it was 14. No real call caught with it yet, only made-up ones |
| [A picture of your own at the start](docs/SYSTEM.md), v0.109 | Sent to the radio and read back the same |
| **[New in v0.96](CHANGELOG.md)** | **Much of it has only been opened on the radio and tested on a PC** |
| [Pager](docs/DECODERS.md) (POCSAG 512, 1200, 2400) and Morse IDs, read off the air | Test signals: 48 of 48 pages, 2 of 2 IDs. No other radio's yet |
| [ACARS](docs/DECODERS.md) | Built; not tried on the radio |
| [Range scans, the Local zone, HF mode, fox hunt, bands and recent channels as lists](docs/RECEIVE.md) | Automatic tests; screens opened on the radio |
| [Satellites](docs/SAT.md): passes, Doppler, pointing. Receiving only | Automatic tests; no pass followed yet |
| [GPS on the RT-880G](docs/GPS.md): position, satellites, waypoints, go to, the clock | Automatic tests and an emulator; never run on an RT-880G |
| [Sounds, LEDs, Low Power Mode, auto power off, PIN](docs/SYSTEM.md) | Automatic tests; hardly used on the radio |
| Watch on Zones (every channel of the slots' zones; not while APRS mode is on), the channel editor on the radio | Used on the radio |
| The zone editor, key lock modes, DTMF memories, home layouts | Automatic tests; little or no use on the radio |
| [APRS messages](docs/APRS.md), as conversations: this release shows and keeps those sent to you, and can't acknowledge them | 10 of 10 read from a test signal on 144.800 MHz; none from anybody else's radio yet |
| [The APRS stations heard](docs/APRS.md): who, where, how far, course, comment | Test packets read and kept right: 15 of 15 with v0.95, whose APRS code this is; no real station yet |
| Airband AM | Built; no station heard yet |
| AM, USB, LSB and CW below 30 MHz (the SI4732; SSB needs the patch the stock firmware leaves in the radio) | Built; no antenna to try it with |
| [RT880 Console](https://github.com/timmchugh11/rt880-console-app), a program for the PC: channels, settings, live screen, sound, updates over the cable | Daily use |
| Transmit FM and NFM on 2 m and 70 cm, tones, DTMF, end tone, 1750 Hz | Works, used on the air. Not in this release: [why](#why-it-doesnt-transmit) |

Only in a build that transmits: APRS acknowledgements, messages, beacons, a digipeater, KISS to the PC's programs both ways. Built and switched off in every build: the
[crossband repeater](docs/CROSSBAND.md) and the satellites' uplinks.

Not there: SSTV, other digital modes, Bluetooth, VOX, transmitting on HF or 800 MHz.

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
| [KEYS.md](docs/KEYS.md), [RECEIVE.md](docs/RECEIVE.md), [SYSTEM.md](docs/SYSTEM.md) | What each key does; scanning, lists and HF mode; sound, light, power, the PIN |
| [APRS.md](docs/APRS.md), [DECODERS.md](docs/DECODERS.md), [SAT.md](docs/SAT.md), [GPS.md](docs/GPS.md), [CROSSBAND.md](docs/CROSSBAND.md) | APRS; pagers, Morse and ACARS; satellites; the RT-880G's GPS; the repeater that is switched off |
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
- **Every other way to send asks the same first:** messages, beacons, answers, the digipeater, KISS and the repeater are all refused in the receive-only build, and a
  test tries each of them in both builds.
- **Nothing sent over the cable makes it transmit,** with one exception in the build that transmits: a message Console writes goes out when APRS mode is on.
  APRS mode is also the one thing that transmits with nobody at PTT. It is off until you turn it on, and sends nothing without a callsign.
- **A crash** turns the transmitter off and restarts the radio.
- **It writes only its own part of the flash memory.** Where that holds data it doesn't know, the firmware saves nothing, and the installer asks before it replaces it, and saves a copy first.
- **The screens' code on the flash memory is checked each time** before it runs: a damaged or foreign one is never run, and the screen says "Page missing".

## Layout

| Path | What |
|---|---|
| `app/` | The user interface, one state machine for the radio and the simulator |
| `ferrite-ui/` | Ferrite's drawing library with one small change, made by `tools/ferrite_ui.py` |
| `radio/` | The hardware side: display, keys, receivers, transmitter, cable |
| `sim/` | A simulator for the PC: `cargo sim` |
| `linktest/` | The tests, against Console's and Ferrite's own code |
| `tools/` | Building, installing, checking |
