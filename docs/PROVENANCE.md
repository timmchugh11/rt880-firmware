# Where it comes from

For rt880-ui. RT880 Console has its own. What is there and what the licences say; not legal advice.

## Used under a licence

| What | Where | Licence |
|---|---|---|
| Ferrite's crates at its release v0.9.20 (commit a6859551), unchanged but for the next line | Fetched by Cargo from Ferrite's repository; in the image | PolyForm Noncommercial 1.0.0 |
| ferrite-ui, changed: three fonts' pixels read from the SPI flash, and a smaller table of the letters | `ferrite-ui/`, made by `tools/ferrite_ui.py`; in the image | The same |
| JetBrains Mono, Ferrite Mono Tight | In the image, through ferrite-ui | SIL OFL 1.1 |
| cortex-m-rt, ufmt, ufmt-write, Rust's core | In the image | MIT (or Apache-2.0) |
| sgp4, serde_json (tests); the simulator's crates | On the PC alone, fetched by Cargo | MIT, or MIT or Apache-2.0; the simulator's not gone through one by one |

Checked 2026-12-23: Ferrite's LICENSE, TRADEMARKS, CONTRIBUTING and AGENTS files at v0.9.17 and at its newest commit say the same.

## Written here

The rest of the Rust (`app/`, `radio/`, `sim/`, `linktest/`) and the Python tools. Where a screen or a rule is Ferrite's the code names Ferrite's own rule. It was written
against Ferrite's manual and source, so it counts as a work based on Ferrite, under Ferrite's terms.

## Hardware knowledge from others

Written into code of our own; no source text, binary or GPL code of theirs is here. Writing a thing again in another language doesn't by itself make it free
of the first author's rights, so this is what came from whom:

| Source | Its licence | What was taken | Where |
|---|---|---|---|
| **fagci's rt880-fw** | **None published** | The BK4819's register values for receive, AM, FM, squelch and DTMF: of the 51 register and value pairs in `BK_RX_INIT`, `FM_REGS` and `AM_REGS`, 49 have values found in its source. The transmit filters' six values. The key-up's order | `radio/src/main.rs` |
| | | Pins, clock set-up, the display's start-up, the keys' ladder, the battery's divider, the calibration's layout, the jump into the bootloader and its protocol | `radio/src/main.rs`, `tools/rt880_flash.py` |
| **nicFW** (closed) | None | The pins it sets at start-up (`mirror_nicfw_gpio`), read in its disassembly. Watch on Zones and the scope as ideas. How it sets up the RT-880G's GPS line, and how it keys the second BK4819 | `radio/src/main.rs`, `app/src/zwatch.rs` |
| **Radtel's stock firmware and bootloader** (closed) | None | The calibration's windows, the 1750 Hz burst's level, the bootloader's rules, its GPS settings and how its crossband repeater works, read in their disassembly and told in our own words. `tools/test_flash.py` has a model of the bootloader's behaviour | `radio/src/main.rs`, `tools/` |
| **egzumer's UV-K5 firmware**, from DualTachyon's | Apache-2.0 | The microphone gain's lowest value, a fact. At least seven of the BK4819 pairs above are in its driver too. No code | `app/src/model.rs` |
| Beken's BK4819 note, Skyworks' AN332 | The makers' documents | Register meanings | |
| The board's V2 circuit diagram | Not known | Pins and parts, read. It isn't here | [HARDWARE.md](HARDWARE.md), [CROSSBAND.md](CROSSBAND.md) |
| The radio itself | | Everything marked [radio] in [HARDWARE.md](HARDWARE.md) | |

**fagci's work has no published licence, so no written permission stands behind that part.** The project's owner decided on 2026-12-23 to go ahead as a noncommercial
community beta, with credit. Anything its author asks to have changed or removed will be.

## Never here, nor in any file given out

- The SI4732's SSB patch: the firmware reads it from the radio's own flash, where stock leaves it, and knows it only by its SHA-256.
- Radtel's firmware or bootloader, nicFW, or any part of them.
- Any radio's calibration, flash backup, channels or recordings.
