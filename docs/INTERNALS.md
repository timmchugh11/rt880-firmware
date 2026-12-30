# Inside

The cable link, the storage and the fonts. The version numbers say when something came.

## Console link

Console is [RT880 Console](https://github.com/timmchugh11/rt880-console-app), the PC program.

`app/src/link.rs` speaks Ferrite's link protocol v1: COBS frames with a CRC-16, at 115200 on the cable. The codec
is `ferrite-core::link`. Every record is written field by field through ferrite-app's `Persist`, in the order
Ferrite's own link session writes it, so Console decodes it exactly as it decodes a Ferrite radio's.

| Requests | What the link does |
|---|---|
| HELLO, INFO | Answered. Model byte 0xF8, an id this project took from the top of the range, so no Console takes it for an RT-950, with the unofficial build bit. The version is the build's own |
| CLOCK | Sets the radio's clock (LINK-65); Console sends it when it connects |
| KEY | Console's keypad on the RT-880's keys, short, long, down and up; never the dialler's sending. Remote PTT is refused with a reason |
| READ, WRITE of the settings and radio records | Ferrite's own records. A write is loaded and sanitised as Ferrite does it; the protected settings (PIN, region, setup, ports) keep the radio's |
| USED, READ_MANY, STREAM, WRITE_MANY, DELETE of channels and zones | Each record is checked as Ferrite checks it, plus the RT-880's range (0.153-1300 MHz) and the store's (channels 1-1000, 24 zones). A deleted zone goes as Ferrite's does (CHAN-12) |
| BEGIN, END | A write session |
| STATE, TUNE, SLOT | Ferrite's layouts: Console stops a scan before it writes. SLOT reads a slot, makes it the active one (v0.70) or sets it as the keypad would (v0.96); busy while an editor is open on the radio. TUNE's group steps the zones on a channel |
| SUBSCRIBE (v0.96) | What happens, as it happens: a station heard, a message in or out and its state, an event logged, the slots' state. One a pass, never ahead of an answer. Not the screen |
| The APRS record, contacts, quick messages, waypoints, range presets, channel positions, pager names, SAT and SAT_INFO (v0.96) | Ferrite's records, read and written. Waypoints only on a radio with a GPS receiver |
| UI, MORE, STREAM of UI | The screen readback (LINK-19), home as cards, every other screen as drawn (LINK-19.5) |
| STREAM of MSGS and HEARD; MSG_SEND, MSG_STOP, MSG_DELETE, MSG_READ | The APRS messages (LINK-44, LINK-45, LINK-49, LINK-52; v0.84) and the stations heard (LINK-44; v0.88), Ferrite's records. MSG_SEND is refused by the receive-only build |
| LOG_READ, and STREAM of it | The event log (LINK-42, v0.57), Ferrite's records byte for byte, newest first. DTMF, and since v0.96 pages and Morse callsigns |
| BAUD | 115200 and 230400 (v0.59, Console's High speed). Back to 115200 with no HELLO in 3 s, or when bytes come that don't fit |
| AUDIO, AUDIO_DATA | Listen (LINK-13, v0.59): at 230400 only, ended by a HELLO, by 10 s of quiet or by going back to 115200 |
| REBOOT | Into the stock bootloader for an update (v0.45); refused while transmitting |
| DATA_READ | The SPI flash; on the radio the MCU's flash too (the bootloader's backup) |
| DEBUG (0x7E) | This firmware's own, not Ferrite's, never sent by Console but for its flash checksum. Only what is read without the feature `diag`: [TOOLS.md](TOOLS.md) |
| Raw flash writes (but the fonts' own area), restore, the SSB patch | Refused |
| Anything else | "Unknown type", as Console expects |

`linktest` checks the link in memory, with no cable or radio, against Console's own code. Console's client session frames the requests and reads the answers, and its parsers read HELLO and INFO. Ferrite's own radio side (Console's `RadioSide`: ferrite-app's real link session), holding the same channels and zones, answers the same requests. The tests check:

- **HELLO and INFO:** parsed by Console. The settings record has the length Console's build expects.
- **Channels:** every channel record decodes with Ferrite's decoders to the demo channel. Ferrite's radio side, holding it, writes the very same bytes.
- **Stream:** a STREAM of all channels is byte-identical to Ferrite's, frame for frame.
- **USED:** answers match Ferrite's.
- **Settings:** the settings record matches Ferrite's default record, window by window.
- **Refusals and unknown types:** what isn't done yet is refused, or answered "unknown type".
- **Writes:** the same BEGIN, WRITE_MANY, DELETE and END go to the RT-880 and to Ferrite's own radio side, with the same answers (a refused record included), and then every channel and zone reads back byte for byte the same. A slot on a channel written follows it, and goes back to VFO when the channel is deleted. A frequency the RT-880 can't tune is refused with a reason.
- **Settings write:** Ferrite's settings record, written in 200-byte parts, reads back the same as Ferrite's radio side holds it, and the RT-880 draws in the new theme.
- **STATE and TUNE:** Console's own parser reads the state record; Console's own TUNE payloads start and stop a scan, tune a channel and step.
- **Zone delete:** the same DELETEs to both, then every channel and zone, and USED, the same; and after a restart.
- **Restart:** channels, a new one, a deletion, a zone and the settings written by Console read back byte for byte after a restart on the same flash; the theme stays.
- **Power cut:** a channel change is cut short after every one of its flash operations in turn; at the next start each channel is whole, the changed one either old or new, every other one untouched.
- **The store's sectors only:** the test flash stops on any erase or program outside them, in every test; and the calibration and the sectors around the store, filled as a used chip, are unchanged after a format, writes, a zone deletion and a restart.
- **The event log:** the same events read byte for byte as Ferrite's radio side sends them; they are there after a restart, after the log has gone round, and after a power cut at each flash operation; one that comes while transmitting waits.
- **Erase cost:** 26 new channels into empty numbers, no erase; 26 changed, 2 erases each; a delete, none.

A change to a record's field order fails these tests (checked by swapping two fields). So does each of these, checked one at a time: no name check on a channel written, a zone record's dwell byte skipped, a slot not retuned when its channel changes, a slot left on a deleted channel, the rewrite's scratch marker written before its copy, the recovery at a start turned off.

`linktest` is its own workspace for a build reason. Console's core builds against the Ferrite clone beside it (`../ferrite`), and ferrite-ui allows only one copy in a build. So `linktest` patches the pinned git Ferrite to that clone: the pinned commit and what Console needs for the RT-880, all of it keyed to the model Ferrite's `radio-rt880` feature picks, which these tests leave off. A test checks the version. The image itself is built from the pinned commit.

## SPI flash layout (layout 1)

`app/src/flashmap.rs` has every address, and the firmware doesn't compile if two areas overlap or one is in the calibration or in the original firmware's data. The one exception is made on purpose: **what an install writes** is in one block since v0.109
(the private v0.106), 0x343000-0x3D0FFF, and from 0x352000 on the original firmware had its voice prompts there. An installer asks before it replaces them.

On the one radio read, 0x0C6000-0x0D5FFF, 0x0D8000-0x0FFFFF, 0x343000-0x351FFF and 0x3DD000-0x3FFFFF were free: outside every area stock and nicFW use (another radio may have data there from before: [RECOVERY.md](RECOVERY.md)), far from the factory
calibration at 0x000000 and 0x001000. On a radio where the store's part isn't blank nothing is saved. The fonts' area is only written
over the cable, and so are the screens' and the picture's: `tools/rt880_flash.py` looks at them first, but the firmware itself doesn't, so another program on the cable has to.

| Sectors | What |
|---|---|
| 0x0D2000-0x0D3FFF | The channels' positions, 504 of 8 bytes in each sector (v0.96) |
| 0x0D4000 | The range presets, HF mode's memory, the presets' skipped frequencies (v0.96) |
| 0x0D5000 | Waypoints, 63 (v0.96; a radio with a GPS receiver) |
| 0x0D8000 | Meta: the header, the firmware's values, Ferrite's settings record (1 KB set aside; it is 482 bytes), zones 1-24, the slots record |
| 0x0D9000 | Scratch: a sector's new copy while it is rewritten |
| 0x0DA000-0x0E9FFF | Channels: 16 sectors of 63 slots, channels 1-1000 |
| 0x0EA000-0x0EDFFF | The APRS messages (v0.84): 128-byte records, 32 to a sector, the oldest sector erased when all are full |
| 0x0EE000-0x0EFFFF | The satellites, two lists by turns (v0.96) |
| 0x0F0000-0x0F1FFF | The event log (v0.57) |
| 0x0F2000-0x0F3FFF | The slots' log (v0.49) |
| 0x0FC000-0x0FDFFF | APRS: settings, contacts, quick messages, the stations heard; two copies by turns (v0.96) |
| 0x0FE000-0x0FFFFF | The texts of long pages, and ACARS's blocks (v0.96) |
| 0x343000-0x3A2FFF | Screens that run from RAM: their table, then the screens, then the pixels of three text fonts: 231 KB of 384 |
| 0x3A3000-0x3AAFFF | The fonts of the channel names (v0.67), the large digits (v0.72) and the help texts (v0.85, the page of the keys and more hints since v0.88): 29.7 KB of 32 |
| 0x3AB000-0x3D0FFF | The boot picture (v0.109), 153,640 bytes in Ferrite's layout |
| 0x3D1000-0x3FEFFF | Not used. v0.96 had screens in 0x3DD000-0x3FEFFF, 0x343000-0x351FFF and 0x0C6000-0x0D1FFF and its fonts at 0x0F4000-0x0FBFFF; what it left there stays |

Each of v0.96's areas has a head of its own and is written only when it is blank or already this firmware's. Anything else there is left alone, and what belongs there isn't
kept. An older version knows nothing of them and leaves them. The reset (MENU 0 9 7 2) empties all but the fonts and the screens; the boot picture goes with it.

- **Slots** are 64 bytes: a state byte (empty, in use, deleted), the length, then Ferrite's record (a channel is 41 bytes, a zone 26). Slot 0 of each sector is its header.
- **Writes:** a record into an empty slot is programmed in place, with no erase. Any other change rewrites the sector through the scratch: the new copy, its marker last; then the sector erased and copied back; then the scratch marked done. A rewrite cut short is finished at the next start. A delete clears one byte.
- **Guard:** every erase and program passes a check that stops anything outside the store's sectors. The embedded build's driver also refuses the calibration sectors, and the simulator's flash stops on them.
- **Read back (v0.48):** every erase and program is checked, and a change that wasn't stored is said on the screen and to Console. A sector is erased only once its new copy is whole in the scratch, with a sum.
- **Never wiped by mistake (v0.48):** the store is made new only on blank flash, or to finish a format cut short. A header that can't be read is read again, and put back alone when the channels are there; anything else is left alone, read only.
- **RAM:** each channel's zone (1,000 bytes) and a count per zone; records are read from the flash when needed.
- **Versions** (LINK-71) start from a checksum of the contents, so a restart with the same data gives the same versions.
- **The slots record** (v0.20) holds each slot's frequency, mode, squelch, power, step, tones, shift and channel, the
  active slot and the antenna connector. It is saved 5 s after the slots settle, and before a REBOOT. Since v0.49 it
  goes to a log of 64 records in two sectors of its own: one erase in 32 saves, and the settings' sector left alone.
- **Watch on Zones** (v0.60, MENU 0 1 1): the app makes one list from the slots' zones (at most 64 channels a slot) and
  the receiver looks at each in turn, as long as a scan's step (some 80 ms; since v0.109 some 20 to 30 when its noise says that it is empty). Each frequency is looked at once: an
  untoned channel hears whatever is there, so toned ones on its frequency are left out. So are channels marked Skip and
  muted or off slots. A slot's own channel is always its own card's (v0.61); the rest of a zone two slots share is the
  active slot's. The slot that hears something goes to that channel
  and back to its own after 10 s of quiet; only its own is ever saved. PTT is the active slot's, on what its card shows.
  Battery Save doesn't sleep meanwhile. With APRS mode on only the slots' own channels are looked at. Two toned channels on one frequency with no untoned one: a carrier with another
  tone holds the round up to a second for each.
- **Listen** (v0.59): TMR6 reads PA5 through ADC1 at 24 kHz, PendSV turns each 2 ms into Ferrite's stream, and frames
  go into a 2 KB send ring that USART6's interrupt empties. The link's own answers use half of that ring at most, so
  neither holds the other up, and a slow redraw can't cut the sound.
- **The event log** (v0.57) is 64-byte records in two sectors, the older one erased when both are full: the newest 64
  to 128 events are kept, one erase in 64. An entry's age is known until the radio restarts; after that only if
  Console had set the clock before it was logged and has set it again since. The radio's own page for the log (MENU 0 4 1) came with v0.70.

**Readback:** UI (paged with MORE) and STREAM of UI send the screen readback (LINK-19) built from the app's own state: `screen`, `state`, `bar`, home's three `card`s, a list's `row`s and `help`, a value, `toast`, `popup` and `hints`. With what 3, what Live View asks for, every screen but home is sent as drawn (LINK-19.5): it is drawn again into a recording panel, after ferrite-app's `Listener`, which writes each text, fill and icon as `t` lines. Home keeps its structured cards, as Ferrite's does. The tests run Console's own `ui::parse` over it.

## Screens that run from RAM

Since v0.96 (the private v0.89) nearly every screen's code, in 77 parts, isn't in the MCU's flash but on the SPI flash. The one that is opened is copied into 4 KB of RAM that nothing
else uses (0x2000B000-0x2000BFFF, above the stack) and runs there. It takes under 10 ms.

- **What needs none of it:** the start, home, tuning, receiving, transmitting, the menus' lists, the cable's reads, and the next install. A setting's value is changed on such a part, and the cable's writes run from one.
- **Checked each time:** a part has the CRC-32 of the very image it was built with, and its own. A blank, damaged or another build's part is never run: the screen says "Page missing: install again", EXIT goes back.
  The memory protection unit lets nothing run from RAM but the checked part, and nothing write over it.
- **Never while transmitting:** then none is loaded and none runs. PTT over such a screen shows Transmit, which is in the MCU's flash.
- **Built** by `tools/pages.py`: it reads the table of screens in `app/src/overlay.rs`, links their code apart, and stops the build if anything but App's own dispatchers refers to it, an address in it is wrong, an
  interrupt could reach a part, the loader or the SPI flash, or something could keep a pointer into a part that is gone. `tools/test_pages.py` breaks each of these rules in the finished build and has to see it found.
- **Where:** 0x343000, 384 KB. It begins with the table, 16 bytes a part: the image's CRC-32, the part's own, where it is, how long. The fonts have the 32 KB after it. v0.96 had three places; the tools still read its file and install it there.
  An installer looks at the place before anything is changed, when a version of this firmware is running: blank or this firmware's own, and it goes on; else it asks, once for the screens and the fonts together.
- **Installed** after the image and the fonts, from the same file. An install cut short is finished with `rt880_flash.py PORT FILE --fonts`, or RT880 Console's "Write what is missing". An older installer refuses the file, before it changes anything.
- **The stack** has the rest of the RAM, about 23 KB. Its deepest use is worked out by `tools/stack_report.py`, and the radio restarts with "out of stack" if it ever gets into the last 4 KB.

## Fonts

The pixels of the channel names' fonts (NAME_26, NAME_22; v0.67) and of the frequencies' large digits (DIG_46, DIG_28, DIG_26; v0.72) are on the SPI flash, in one part of Ferrite's own form: a header with the build it is for, its length and its CRC-32, then the pixels. The rest is in the MCU. The file `tools/build.py` makes is the slot image with the part after it: the bootloader takes the image, then the new firmware takes the part over the cable, reading back each write (`app/src/fonts.rs`, `app/src/digits.rs`). The radio checks the part at each start. Without a good one, or with v0.67 to v0.69's, which has no digits, nothing is blank: names are in the title font and frequencies in the small digits, and About says "Fonts missing".

Since v0.85 the help box's words (a line for each setting and menu) follow the digits in that part (`app/src/helptext.rs`), which frees 4 KB of the MCU's flash. With an older part, or none, the box shows the menu's path alone. An older firmware takes this part as its own.

**The text fonts** (v0.96): of the four that all other text is in, the pixels of three are on the SPI flash too, after the screens: each with the CRC-32 of the image it belongs to and its own. Without good ones all text is in the fourth, narrower, never blank. It takes a copy of ferrite-ui with a few lines changed ([ferrite-ui/README.md](../ferrite-ui/README.md)).

The home cards draw names as Ferrite's do (HOME-4): on the active card the name large (26 px when it fits, else 22) with the frequency small under it; on the others in 22 px when it fits 150 px, else the title font.

**Why a `.bin` and not an `.ffw`:** the RT-880's stock bootloader takes the raw 246 KB slot, a block at a time, and RMS flashes the same file. An `.ffw` is a zip of an RT-950 or RM-08 image, its SPI parts and a manifest signed with Ferrite's key. The version and checksum are in the `.bin`'s own trailer.
