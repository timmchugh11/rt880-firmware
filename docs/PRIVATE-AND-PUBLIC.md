# The private firmware and this one

This firmware is developed in a private repository. This is what was changed for the public one, as of v0.109.

| | Private (v0.109) | Public (v0.109) |
|---|---|---|
| Transmitting | Always built in | Only with `--transmit` |
| APRS mode | Acknowledges, sends messages, beacons, answers, repeats packets | The same with `--transmit`; else it only shows what is heard |
| The crossband repeater, the satellites' uplink | Switched off in the code | The same, and a receive-only build with either switched on doesn't compile |
| The DEBUG message | Most of it | What is read; the rest with `--diag` |
| Another bootloader than the one tried | Not looked at | Receive only |
| No region set | 144-146 and 430-440 MHz, as Ferrite | Nothing |
| The example channels, slot B | May transmit; slot B on Mid | Receive only; Low |
| About | "Private" | Beta, unofficial, built from Ferrite, whether it transmits |
| `rt880_flash.py --recover` | Doesn't ask | Asks which radio it is |
| Built files | Beside the repository | `dist/`, with what they are in the name |
| Tests | Some use the maintainer's own channels | Made-up ones |
| Tools | One-off lab scripts, an installer for the maintainer's own set-up | Left out |
| Documents | A diary of every build | These |

The rest of the code is the same. **Numbers:** v0.89 to v0.91, v0.93 to v0.95 and v0.97 to v0.108 were private; where the documents name one, its change came to the public with the next one published, v0.96 or v0.109. The public v0.92 was v0.88 with the private v0.91's start of the radio chips and v0.92's Watch setting: it has none of the private v0.90's functions.
