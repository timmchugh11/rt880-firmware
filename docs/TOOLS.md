# Tools

Python 3 scripts in `tools/`. Those that talk to the radio need `pyserial` and the cable; `PORT` is its serial port. Close any other program that uses it. Most also
take `tcp:127.0.0.1:7300`, the simulator's cable (`cargo sim serve`).

## Building and installing

| Tool | What |
|---|---|
| `build.py` | The tests, the build, the file to install: [BUILDING.md](BUILDING.md) |
| `pages.py LINK.tar RAW PAGES` | The screens that run from RAM ([INTERNALS.md](INTERNALS.md#screens-that-run-from-ram)) put apart from the image, every address in them checked. `build.py` runs it. Needs `pip install pyelftools capstone` |
| `test_pages.py LINK.tar` | Its own test: the finished build with each of its rules broken in turn, and each has to be found. `build.py` runs it |
| `ferrite_ui.py [--check]` | `ferrite-ui/` made again from Ferrite's own, with this project's change to it. `--check`, which `build.py` runs with the tests: whether it is that |
| `rt880_slot.py RAW OUT NAMES PAGES` | The build's raw binary into that file: checked, padded, a trailer with its CRC and version, then the fonts and the screens. `build.py` runs it |
| `rt880_flash.py PORT FILE` | Installs over the cable, this firmware running: [INSTALL.md](INSTALL.md) |
| `rt880_flash.py PORT FILE --recover` | The same from any state, PTT held at switch-on |
| `rt880_flash.py PORT FILE --fonts` | That file's fonts and screens alone. All three ask before they replace data that is already where those go (at first the original firmware's voice prompts), and save a copy first |
| `rt880_flash.py PORT COPY --voice` | That copy (`rt880-old-data-….json`, this tool's or RT880 Console's), or the voice prompts of a full backup, put back where they were: [RECOVERY.md](RECOVERY.md). v0.109 has to be running |
| `rt880_picture.py IMAGE --to PORT` | A picture of your own for the start ([SYSTEM.md](SYSTEM.md)), cropped to 240 x 320 (`--crop X,Y,ZOOM`), sent and read back. `--preview OUT.png` needs no radio. `--read OUT.png` and `--remove`. Needs `pip install pillow` |
| `test_flash.py` | The installer against a model of the bootloader, with faults on the cable. `build.py` runs it |
| `test_picture.py`, `test_build.py` | The picture's sending, cut at every step; what each kind of build is built with. `build.py` runs them |
| `rt880_store.py save PORT OUT.bin` | The channels, zones and settings backed up, read twice. `diff A.bin B.bin` shows what changed. There is no way to write one back: Console's own export is for that |

## Looking at the radio

| Tool | What | Needs |
|---|---|---|
| `rt880_link.py PORT info` | The firmware's version | |
| `rt880_link.py PORT read ADDR LEN` | SPI flash bytes, as hex | |
| `rt880_link.py PORT dump-spi OUT.880spi` | All 4 MB of the SPI flash into a file, some 8 minutes. It has your calibration in it: keep it to yourself | |
| `rt880_link.py PORT fonts` | Whether it has its fonts | |
| `rt880_link.py PORT dump-boot OUT.bin` | The stock bootloader, read twice. Radtel's: keep it to yourself | |
| `rt880_log.py PORT` | The event log | `--test` and `--clear`: a `--diag` build |
| `rt880_audio.py PORT OUT.wav [seconds]` | What the speaker gets, into a WAV | |
| `rt880_stack.py PORT` | The deepest the stack has been | |
| `rt880_txclock.py PORT` | The transmitter's own clock, tried with nothing keyed | `--diag` |
| `rt880_crash.py PORT` | Two crashes on purpose; the radio has to start again and name the cause | `--diag` |

## The DEBUG message

Message type 0x7E, this firmware's own. **A normal build answers only 18, 19, 1A, 23 and 24,** which read. The rest needs `build.py --diag`, or `--bench`.

**The DEBUG message's ops** (`fn debug` in `radio/src/main.rs`):
- 01 on/off: pause the receiver loop.
- 02 chip reg: read a BK4819 register.
- 03 chip reg lo hi: write a BK4819 register. It goes through the transmit guard and is refused while transmitting.
- 13: the SI4732's state (0 off, 1 booting, 2 warming, 3 on, 4 tuning,
  5 seeking, 6 the SSB patch going in; then its last error, the error count and the part number).
- 14: the receiver's state.
- 16: the battery.
- 17: the transmit calibration.
- 18: the stack.
- 19: this start: the reset flags, whether PTT was found locked, the crash before it, the keys ignored.
- 1A addr n: the CRC-32 of the MCU's flash (the flasher's check).
- 1B n: the transmitter's own clock tried (1 PTT let go, 2 the main loop stopped, 3 the time limit). Nothing is keyed.
- 1D: Battery Save since the start (ms asleep and awake, wakes, looks), the receiver's state, the screen's light, ms the
  processor slept, the main loop's passes, the clock.
- 1E s: carriers hidden from the receiver loop for s seconds (60 at the most), so a signal can be made to appear.
- 1F k: the firmware stopped on purpose (1 a fault, 2 the main loop standing still).
- 20 s c: DTMF code c for the event log, as if slot s had heard it.
- 21: the event log emptied (not while transmitting).
- 22: the last key-up's registers as the chip had them (v0.80): REG_36, REG_33, REG_43, REG_40. Zeros: none, or it was refused.
- 23: how the radio chips started (v0.92): for BK-A, then BK-B, how many of the registers looked at were wrong before the first reset (255: no ID) and
  the resets it took; how often they were started again before a transmission; whether they are right now.
- 24: 16 of BK-A's registers as the power-on left them (`SEEN` in `app/src/bkchip.rs`).

10 to 12 (the SI4732's I2C by hand), 15 (the side-key ladder) and 1C (how the squelch opens) were for measurements finished long ago. They went
in v0.88, for their space.

The receiver loop starts again 30 s after the last of these messages, if a tool left it paused.

## Size and stack

| Tool | What |
|---|---|
| `size_report.py [IMAGE.elf]` | The last build's flash and RAM by crate, module and symbol, and what of it is on the SPI flash |
| `stack_report.py [LINK.tar [IMAGE.elf]]` | The deepest the stack can go: the worst chain of calls, the worst through each screen that runs from RAM, every interrupt and a crash on top. `build.py` runs it and stops with less than 4 KB left |
