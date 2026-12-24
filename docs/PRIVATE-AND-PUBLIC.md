# The private firmware and this one

This firmware is developed in a private repository. This is what was changed for the public one, as of v0.87.

| | Private (v0.87) | Public (v0.87) |
|---|---|---|
| Transmitting | Always built in | Only with `--transmit` |
| APRS mode | Acknowledges and sends messages | The same with `--transmit`; else it only shows them |
| The DEBUG message | All of it | What is read; the rest with `--diag` |
| Another bootloader than the one tried | Not looked at | Receive only |
| No region set | 144-146 and 430-440 MHz, as Ferrite | Nothing |
| The example channels, slot B | May transmit; slot B on Mid | Receive only; Low |
| About | "Private" | Beta, unofficial, built from Ferrite, whether it transmits |
| `rt880_flash.py --recover` | Doesn't ask | Asks which radio it is |
| Built files | Beside the repository | `dist/`, with what they are in the name |
| Tests | Some use the maintainer's own channels | Made-up ones |
| Tools | One-off lab scripts, an installer for the maintainer's own set-up | Left out |
| Documents | A diary of every build | These |

The rest of the code is the same.
