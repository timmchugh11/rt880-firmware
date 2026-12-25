# The private firmware and this one

This firmware is developed in a private repository. This is what was changed for the public one, as of v0.92.

| | Private (v0.92) | Public (v0.92) |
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

The private v0.89 and v0.90 brought features that aren't here yet. The public v0.92 is v0.88 with the start of the radio chips and the Watch setting of the private v0.91 and v0.92. The rest of the code is the same.
