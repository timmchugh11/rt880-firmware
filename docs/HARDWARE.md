# The RT-880's hardware, as this firmware uses it

Everything below is what `radio/src/main.rs` relies on. Each fact says where it came from:

- **[radio]**: measured or proven on the one RT-880 this was made on.
- **[nicFW]**: read from nicFW v5.18.05's own code (its disassembly).
- **[fagci]**: from [fagci's rt880-fw](https://github.com/fagci/rt880-fw), its notes and code. Used for facts; none of its source text is
  here ([PROVENANCE.md](PROVENANCE.md)).
- **[Ferrite]**: Ferrite's own value or behaviour, from its source (v0.9.17).
- **[schematic]**: the board's V2 schematic, used for facts; it isn't in this project.

## MCU and memory

| What | Value | Source |
|---|---|---|
| MCU | Artery AT32F423, Cortex-M4F | [nicFW] [fagci] |
| Stock bootloader | 0x08000000-0x080027FF, 10 KB. **Never written.** On the radio tried: 10,240 bytes, CRC-32 7F504417, SHA-256 starting 3520cdef9c187b34 | [radio] |
| Application slot | 0x08002800, 246 blocks of 1 KB (251,904 bytes), the slot stock and nicFW use | [nicFW] [fagci] |
| RAM | 0x20000000, 48 KB. This firmware's data and stack are in the 44 KB below 0x2000B000. The top 4 KB, which fagci leaves to the bootloaders, are where screens kept on the SPI flash run (v0.89): the stock bootloader's own code uses nothing above 0x20000A80 | [fagci; the bootloader's code, and run in an emulator] |
| Clock | 135 MHz from the internal 8 MHz oscillator (HICK) through the PLL. It runs 0.42 % fast on this radio, measured against the PC: 6 minutes a day | [fagci] [radio] |
| The PLL at start | The bootloader leaves the PLL running (ns 96, fr /16: 24 MHz). PLLCFG is ignored while the PLL runs: switch to HICK and turn the PLL off first. v0.9 ran at 24 MHz without knowing it | [radio] |
| External crystal | HEXT doesn't start on this radio: PF0 is the antenna relay | [radio] |
| Interrupts | Our own vector table: USART6 (IRQ 71, both ways since v0.59), SysTick every 10 ms (v0.47), and while Console listens TMR6 at 24 kHz (IRQ 54) with PendSV for its work (v0.59). SysTick first, then TMR6, USART6, PendSV. Everything else is polled | [radio] |
| Sleep | WFI, plain sleep (v0.53): the peripherals run on, either interrupt wakes it, and the cycle counter counts on through it | [radio] |
| RAM over a reset | Kept over a software reset and the bootloader: how a crash is named at the next start | [radio] |

The firmware's own figures: flash and RAM from `tools/size_report.py`, stack from `tools/stack_report.py`, or off the radio with `tools/rt880_stack.py`.

## Pins

| Pin | What | Source |
|---|---|---|
| PA4 | Display backlight: TMR14 channel 1 PWM (AF9, prescaler 134, period 2499); Ferrite's 10-step curve | [fagci] [radio] |
| PA5 | Tone line into the audio amp: the key beep, bit-banged. Also ADC1 channel 5: what goes to the speaker | [fagci] [radio] |
| PA7 | Battery: ADC1 channel 7, divider 347/47 on 3.3 V | [fagci] |
| PA8, PF6, PC9 | BK4819-A: select (SCN), clock (SCK), data (SDA) | [fagci] [radio] |
| PC7, PC8, PC6 | BK4819-B: select, clock, data | [fagci] |
| PA11, PA12 | USART6 TX, RX: the programming cable, 115200 8N1, 230400 when Console asks (v0.59) | [fagci] [radio] |
| PA13, PA14 | Green and red LEDs | [radio] (the bootloader's disassembly) |
| PA15, PC13, PC14 | Display chip select, data/command, reset | [nicFW] [radio] |
| PB3, PB5 | Display clock and data: SPI1 (AF5) | [nicFW] [radio] |
| PB6 | PTT: input with pull-up, low when pressed. The bootloader enters update mode when it is low at start | [fagci] [radio] |
| PB9, PC0, PC1 | SI4732 reset, I2C clock, I2C data | [fagci] [radio] |
| PB10, PB2, PB1, PB0 | Keypad columns, driven low in turn | [nicFW] [radio] |
| PC4 | Where BK-A's audio goes besides BK-B's microphone input (U501): low, to the speaker's amp. Low from the start here, and left so. Stock has it high while it repeats with its monitor off | [decompiled code, schematic] |
| PC10, PC11, PC12, PD2 | Keypad rows, with pull-ups | [nicFW] [radio] |
| PB11 | A transmit gate: held low, unused | [fagci] |
| PB12-PB15 | SPI flash: chip select, clock, data in, data out | [nicFW] [radio] |
| PC2 | Side-key resistor ladder: ADC1 | [fagci] [radio] |
| PC15 | HF transmit gate (route 1) | [fagci] |
| PF0 | Antenna relay: low = A1 (the main connector: VHF and UHF), high = A2 (the second connector: HF and 800 MHz) | [fagci] [radio] |
| PF8 | Speaker amp on (high), through Q506/Q507 to U510 | [fagci] [radio] |

At start-up, before anything else: the transmit gates (PC15, PB11) low, the relay on A1, BK4819-A deselected.

## Display

- **ST7789, 240x320**, drawn in portrait, on SPI1 mode 0 at 33.75 MHz. [radio]
- **The start-up that works:** reset, then 01 (software reset), 11 (sleep out), 3A 55 (16-bit colour), 36 00
  (MADCTL), 13, 29. Those are fagci's commands, as facts. They draw on this radio over hardware SPI at 33.75 or
  4 MHz and bit-banged in mode 3, whatever the drive strength. [fagci] [radio]
- **The white screen (v0.3-v0.9):** nicFW's own 130-byte start-up table contains RAMCTRL `B0 11 C2`. Sent by this
  firmware, that one entry leaves the panel white; without it the same table draws. This was repeated, with a
  control. nicFW sends the same bytes and works, and why is still unexplained. [radio]
- The backlight stays off through the start-up, as nicFW and fagci keep it. [fagci]
- The display's SPI traffic is heard by the receiver around 437-441 MHz, so the scope reads each bar at least 5 ms
  after a frame is drawn. [fagci]

## Keys

- **Keypad:** a 4x4 matrix plus PTT (pins above). [radio]
- **Side keys:** SIDE1, SIDE2 and ALARM on one resistor ladder into the ADC (PC2). The radio tried reads about 4087 at
  rest, SIDE1 2453, SIDE2 1307, ALARM 2988. fagci's ranges put SIDE2's floor at 1300, only 7 counts below this
  radio's reading, so v0.30 centres the ranges on these readings. [fagci] [radio] Each key puts a resistor of its own to ground
  (15 k, 4.7 k, 27 k, under R543's 10 k; 1 % parts) [schematic], so SIDE1 and SIDE2 together must read 1079: from v0.90
  that is both of them, which ends Low Power Mode. Worked out, not tried on the radio yet.
- **Volume:** the power knob is an analogue volume control. No software volume is needed, as on the RT-950 Pro.
  [radio]

## BK4819: receive and transmit

- **Two BK4819s, each on its own bit-banged bus.** Only BK-A receives, and in this firmware only BK-A
  transmits. BK-B has no receive input and is kept asleep (REG_30 0, REG_37 0x1D00). Both answer ID 0x4819.
  [fagci] [radio]
- **BK-B hears nothing of the aerial (measured on the radio, 2026-12-30, with a test build).** Woken as a receiver it works: the harmonics of
  the 26 MHz clock both chips share are 20 to 34 dB over its floor, 9 of 9, and its floor is -128 to -131 dBm. But of FM broadcast, TETRA and TV
  signals at -58 to -78 dBm on BK-A it shows nothing: 48 to 66 dB deafer at the least. Awake it costs BK-A nothing (0.8 dB at most), and
  both looked at 108 channels a second together, 55 alone. So a scan with both needs a wire to its input, not firmware. [radio]
- **BK-B can transmit while BK-A receives.** Stock's own crossband repeater ("UV Repeater", v1.12 to v1.16) works so, and the V2
  schematic agrees: BK-B's microphone input is BK-A's audio output (a 0 ohm link; the radio's microphone doesn't reach it),
  its output goes to the same amplifiers and to A1, its REG_33 0x10 turns them from BK-A's signal to its own, and their supply
  is switched by **BK-A's** REG_33 (0x08 VHF, 0x04 UHF). Never tried by this firmware, whose guard lets BK-B have nothing but
  its sleep values. All of it, and the bench test: [CROSSBAND.md](CROSSBAND.md). [decompiled code, schematic]
- **Bus timing:** a half clock of 150 ns, 1 µs after the address, and reads sampled 2.5 µs after each falling clock
  edge. [fagci]
- **The chips' reset** (v0.92): at every start, whatever is in them, each chip gets REG_00 0x8000, 10 ms, REG_00 0, 10 ms more,
  its bits sent slowly (a half clock of 2 µs); then REG_00 must read 0x4819 and 13 registers that this firmware never writes
  their defaults from the maker's list (`app/src/bkchip.rs`), the crystal (3B, 3C, 1A) and the GPIOs' functions (34, 35)
  first. If not, again, up to four times, each twice as long. The stock firmware resets both the same way before it sets
  them up; fagci's doesn't, because a reset sent fast sometimes left a chip without its ID. [decompiled code] [fagci]
- **A power-on doesn't always clear them.** On 2026-12-25 BK-A came up with 37 of its 52 registers that this firmware never
  writes wrong, twice, and the radio was deaf. Why isn't known. BK-B came up right each time. DEBUG 23 and 24
  ([TOOLS.md](TOOLS.md)) say what the last start found. [radio]
- **Ferrite's own driver is for the BK4829** (the RT-950 Pro's chip), whose registers differ in places. This
  firmware has a small BK4819 driver of its own in `radio/src/main.rs`. [Ferrite]

### Receive

| What | Registers | Source |
|---|---|---|
| Band filters | REG_33 outputs: HF 0x01, 800 MHz 0x02, VHF 0x10, UHF 0x20 | [fagci] [radio] |
| Ranges on BK-A | 18-660 MHz and 840-1300 MHz | [radio] |
| Signal strength | REG_67 low 9 bits; dBm = reading / 2 - 160. No offset is used; never checked against a known signal | [radio] |
| Squelch levels 0-9 | fagci's mapping: RSSI open at 60 + 12L, noise open at 64 - 5.2L, glitch open at 100 - 10L, hysteresis 4, into REG_78, REG_4F, REG_4D/4E, keeping the chip's own delays | [fagci] [radio] |
| Squelch open | REG_0C bit 1, but not alone: see the next two | [radio] |
| A strong signal on another channel | REG_0C bit 5 up, and bit 1 with it whatever the noise limit: a handheld in the room 87.5 kHz off, and 3.4 MHz off, opened squelch 5 with noise 68-74 (REG_65) against a limit of 38. Never up in a real call (noise 7-21) or on a quiet channel (53-62). Not in any register list we have; noise that high without bit 5 (gain down, wider filter) doesn't open it. So `gate.rs` checks REG_65 itself | [radio] |
| REG_77, what the squelch weighs | 0xA8FF at the start: strength, noise and clicks, as 0x88. 0xAA leaves the noise out, 0xCC the clicks, 0xFF both | [radio] |
| Strength on a quiet channel | About -76 dBm with the cable in, over every level's strength limit up to 8: the noise is what holds the squelch shut | [radio] |
| CTCSS receive | REG_51 = 1<<12 \| 74 (CTCSS mode, gain 74), REG_07 = the tone's CTC1 word (Hz x 20.64888), **REG_52 = 0x0292** (the detection threshold: without it a strong untoned signal 87.5 kHz away opened a toned channel). Tone heard: REG_0C bit 10 | [radio] |
| DCS receive | REG_51 0x0333 (23-bit, auto bandwidths, gain 51), REG_07 0x0AD7 (the 134.4 Hz bit rate), the Golay codeword into REG_08 in two halves. Heard: REG_0C bit 14 normal, bit 15 inverted | [fagci] [radio] |
| 55 Hz tail (tail elimination) | REG_07 0x21CD; REG_0C bit 10 mutes the slot | [Ferrite] [radio] |
| Tone search (sub-tone scan) | REG_51 0x0300, REG_07 0x0AD7. REG_68 bit 15 clear: a CTCSS tone, (REG_68 & 0x1FFF) x 0.4843 in 0.1 Hz. REG_69 bit 15 clear: a DCS word, (REG_69 & 0xFFF) << 12 \| (REG_6A & 0xFFF) | [fagci] [radio] |
| DTMF decode | Coefficients in REG_09, REG_21 0x06D8, REG_24 0x8C7E, interrupt REG_3F bit 11. A symbol: REG_02 bit 11, its code in REG_0B bits 11-8, which stays there; bit 12 is up while the tone is (95-122 ms for one of 100 ms, 46-76 for 50). Reported 30-50 ms into a tone, once in a while twice (8 ms apart seen: `app/src/once.rs`). It finds digits in noise as well: 3 in 285 s of static, bit 12 up for 46-56 ms | [fagci] [radio] |
| AM and narrow AM | fagci's AM set (audio out, REG_31 bit 0, the audio and noise gate, a faster AGC); IF filter 10 kHz (AM) or 6 kHz (NAM). Not yet proven on air | [fagci] |
| Frequency counter | Frequency-scan mode: REG_32 0x245/0x244; REG_0D bit 15 done; frequency = REG_0D bits 10-0 << 16 \| REG_0E. It reads low: a handheld on 446.006 came out at about 443.6 close by and 438.3 a few metres off, wherever BK-A was tuned; 0.8 s (0x8245) in place of 0.2 only steadies it. REG_67 at 446.006 read -47 dBm both times, its most; with nothing keyed, about -74 round 446 MHz, -63 round 145 (up to -56), and a steady -57 at 450.025 (12-23; from outside: an SDR hears a carrier at 450.030 on its own, and the radio others beside the multiples of 25 MHz, 150 to 525, all some 60 ppm high: some 25 MHz clock nearby) | [fagci] [radio] |
| Fast tune (scope) | A REG_30 pulse after the frequency; 10 ms dwell | [fagci] [radio] |
| Settle times | 40 ms after a retune before reading; a Watch look listens 120 ms (the squelch needs that long to open); a toned carrier gets 1 s for its tone | [radio] |
| Squelch opening, on a steady carrier (v0.51) | With REG_4E's high byte 0x6F, as the chip starts: 63 ms after a retune or a wake, 105 at the worst. With 0x42 or 0x40: 36-45 ms. RSSI is right by 6 ms | [radio] |
| Noise (REG_65) after a retune (2026-12-29) | Starts at 114 every time, whatever was there before, and falls to the channel's own with a time constant of 4.8 ms: right to 2 from 18 ms. Empty channels then read 50 to 65 through the 12 kHz filter and 73 to 80 through the 20 kHz one; a weak carrier (the radio's own at 456.000) 37 to 57, about 48. Any sooner a call reads as noise. 320 retunes, `linktest/tests/data/noise-settle.csv` has 77 | [radio] |
| False opens in 300 ms, 20 quiet channels | Squelch 4 and 5: none, at 0x6F, 0x48, 0x42 or 0x40. Squelch 2: 4, 12, 19 and 20 of 20. So a scan uses 0x42 from squelch 4 up | [radio] |
| Sleep (Battery Save) | REG_30 0 and REG_37's sleep value; awake again it is heard as after a retune | [fagci] [radio] |
| A steady test carrier | 156.000 MHz, a harmonic of the 26 MHz crystal; loud only while the main loop is paused (DEBUG 01) | [radio] |

### Transmit

- **The sequence** follows fagci's `Radio_TxStart` and `Radio_TxStop`, as facts. [fagci] [radio]
  - **On:**
    1. The receive path off.
    2. The relay to the path's connector, switched at most every 300 ms.
    3. REG_47, 43, 38, 39, 51, 71, 31, 74, 44, 45, 7D, 40, 37 and REG_52.
    4. REG_30 0x0200, then 0xC1FE for the microphone or 0xC3FA for the tone generators.
    5. The PA switch in REG_33.
    6. REG_36 = the drive code << 10 \| 0xFF.
  - **Off:**
    1. REG_33 0, REG_36 0x007F, REG_30 0, REG_47 0x6040.
    2. The relay back.
    3. BK-A set up for receive again.
- **Paths** (the calibration's routes):

  | Route | Band | How | Status |
  |---|---|---|---|
  | 1 | HF, 18-32 MHz | The HF gate PC15, no REG_33 switch, A2 | Built, disabled |
  | 3 | VHF, 32-260 MHz | REG_33 0x08, A1 | On air |
  | 4 | UHF, 260-660 MHz | REG_33 0x04, A1 | On air |
  | 5 | 800 MHz, 840-1300 MHz | REG_33 0x04, A2 | Built, disabled |

  660-840 MHz has no calibration window and is refused. [fagci] [radio]
- **Sub-tones on transmit:** REG_51 bit 15 sends the sub-tone.
  - CTCSS: 0x9000 \| 74 with the tone's word in REG_07.
  - DCS: 0x8333 with the codeword in REG_08. An inverted code is sent as the codeword's complement (^ 0x7FFFFF).
  - Both polarities were checked on air. [radio]
  - Stock v1.12 sends CTCSS at gain 65 (0x9041) and DCS at 44 (0x802C), both fixed, with the same calibrated REG_40
    (BK-A's key-up, 0x080053B0): this firmware's 74 and 51 are a little over it.
  - Measured with an SDR, dry (the bench's image, REG_40 low bits 0x43C, 12-23): CTCSS 259-264 Hz of deviation in NFM and
    537 in FM, DCS 145-146 in NFM. **On the air (v0.78, the calibrated REG_40, 12-23), NFM: CTCSS 88.5 398 Hz +-12, DCS 023N 226 +-11**
    (ETSI TS 103 236 asks for 300-500; the DCS recording held two presses, so its figure has to be measured again). It doesn't go in proportion to REG_40.
    The codes, the polarity and the tones' frequencies (within 0.03 %) are right.
- **The carrier:** 433.525 MHz comes out some 250 Hz low, +-36 (0.6 ppm), drifting under 2 Hz in 9 s; the same with a
  shift or a split (dry, 12-23). [radio]
- **DTMF and tones:** REG_30 0xC3FA with the generators in REG_70-72.
  - Ferrite's gain is 0x45 and its tone deviation REG_40 low bits 0x43C. The end tone's gain is 0x17.
  - The 1750 Hz burst switches REG_30 between 0xC1FE and 0xC3FA. [Ferrite] [radio]
  - On the air (v0.78, 12-23): DTMF 933 Hz of deviation a tone in NFM; the burst at gain 0x17 only 331 Hz in NFM and 677
    in FM, voice peaks being 1.4 and 4.4 kHz. Stock v1.12 sends its single tone at gain 0x40 (REG_70 0xC0xx, 0x080055E0)
    and leaves REG_40 at the channel's own; so does this firmware from v0.79: 1177 Hz in NFM on the air.
  - The end tone at gain 0x17: 350 Hz of deviation in NFM. The microphone gives way to the generator with a click under
    20 ms long, up to 1.9 kHz.
- **The power steps couldn't be told on the air:** at 433.525, the power set over the cable and read back, too few good
  presses and a level that wanders 2 to 5 dB within a press, the radio in a hand, left no figure for High against Low (v0.78 and v0.79, 12-23). Stock's
  BK-A key-up (0x080053B0) writes the same REG_33 bit 2 (but the whole word as 0x4004 on UHF, where this firmware writes 0x0004: not tried) and REG_36 = code << 10 | 0xFF (0x08004F00) from the same
  calibration codes. Which of the two is off needs a power meter.
- **Stock's frequency trim, not used here:** stock adds each band's first calibration word less 0x8000, in 10 Hz, to every
  frequency (0x08004B7C). On the radio tried it would bring 433.525 no nearer, so it is left out.
- **The microphone's gain:** REG_7D 0xE940 + gain, the gain its low 5 bits, 0.5 dB each: 10 is fagci's and this
  firmware's from the start, egzumer's are 3, 8, 16, 24 and 31. Mic gain 1-12 is
  3-10 in ones, then 15, 20, 25 and 31. [fagci]
- **Tail elimination on transmit:** Ferrite's 55 Hz tail (REG_51 0x9000 \| 74, REG_07 0x0471), or REG_52's phase
  shift. [Ferrite] [radio]

### Transmit calibration (SPI flash 0x000000, copy at 0x001000)

- Marker byte 0x9A, then 14 bands of 112 bytes. **Read only: never written.** [fagci] [radio]
- Each radio's own: none of its values are here. For each band: codes for High and Low, a deviation, a filter's index.
- Mid is halfway between Low and High, as stock does it. [radio]

### The transmit guard (this firmware)

- **Every BK4819 write passes `bk_write_ok`.** BK-B takes only its sleep values. On BK-A, the transmit bits are
  refused unless `TX_ARMED` is set:
  - REG_30's PA, microphone and transmit-DSP bits;
  - REG_33's PA switches;
  - REG_36 other than 0;
  - REG_51 bit 15.

  REG_7D takes the microphone's gain alone (0xE940-0xE95F). REG_00 (reset) is always refused: `Bk::reset` alone writes it, never while
  `TX_ARMED` is set. Since v0.92 `TX_ARMED` counts only while both chips have read right (`CHIPS_OK`).
- **`TX_ARMED`** is set inside `tx_on`, and cleared first in `tx_off` and `tx_kill`. (DEBUG 1B sets it too, for 4 s at most with
  nothing keyed, to time SysTick.) While armed, REG_36
  is capped at the chosen power level's code.
- **`tx_kill`** runs at start-up, in the panic handler and in the HardFault handler, and from SysTick.
- **SysTick, every 10 ms (v0.47),** turns the transmitter off whatever the main loop does: PTT up for 0.3 s, the main
  loop stopped for 1.5 s, or the time limit passed. Measured with the guard armed and nothing keyed: 294, 1494 and
  494 ms (limit set to 0.5 s). [radio] After PTT is let go the end tone and tail have 3 s, a CW ID its own length and 1 s.
- **PTT:**
  - The PTT line itself is checked: released for 150 ms means off, whatever the UI says.
  - Ferrite's Time-out setting ends a transmission. The radio side's own limit is 185 s.
- **A2 (HF and 800 MHz) is off:** `TX_A2_ENABLED = false` in `app/src/model.rs`, because there is no antenna on
  A2. Turned on, `TX_A2_FIRST` keeps the first key-ups at Low for 10 s at most.
- **The cable's DEBUG write** is refused while armed.

## SI4732: FM broadcast, and AM and SSB below 30 MHz

| What | Value | Source |
|---|---|---|
| Bus | Bit-banged I2C on PC0 (SCL) and PC1 (SDA), about 100 kHz, open drain with pull-ups; address 0x11; reset PB9, held low while off | [fagci] [radio] |
| Driver | Ferrite's `drivers/si4732`, unchanged | [Ferrite] |
| Who uses it | A slot on WFM in 64-108 MHz, or AM, NAM, USB, LSB and CW below 30 MHz. BK-A is then off (except for Watch's looks) | [radio] |
| Its antenna below 30 MHz | The second connector ("HF-ANT"). With the relay (PF0) on A2 the main antenna is said to be added to that path; not tried | [fagci] |
| Below 30 MHz | Ferrite's settings (`app/src/hf.rs`): AM through the 6 kHz filter (NAM 3), SSB 3 kHz of audio, CW 0.5 kHz and 700 Hz below; AVC at its most gain, no soft mute, the AGC on | [Ferrite] |
| SSB | Needs the patch from the SPI flash (below) after each power-up for SSB: 1,979 commands, streamed 64 bytes a pass of the main loop with the bus at 3 µs a half period (5 µs again if that fails). Then a 28 kHz grid and its BFO | [Ferrite] |
| The patch took | GET_REV's patch ID is the last record's last two bytes | [fagci] |
| Start | Polled until ready; 500 ms for its crystal. FM de-emphasis 50 µs | [radio] |
| Volume | 63 (the knob after it). Quietened with volume 0: its hard mute didn't interrupt it | [radio] |
| Signal | RSQ every 500 ms, shown as dBµV - 107 | [radio] |
| RDS | Its FIFO into Ferrite's decoder; the station name as the card's name | [radio] |
| Seek (FM) | FM_SEEK_START with wrap. Set before each: the band (0x1400, 0x1401: 87.5-108 MHz) and the spacing (0x1402: 50, 100 or 200 kHz). What counts as a station is left at the chip's defaults: an SNR of 3 dB (0x1403) and 20 dBµV (0x1404) or more. At most 60 ms a channel, so a round of the band by 100 kHz is 12.4 s; until it completes the chip may be sent nothing but its status. Not yet tried on the radio | AN332, [Ferrite] |
| Not tested | AM, USB, LSB and CW reception, and how long the patch takes (worked out: under 2 s) | |

## Audio

- **The speaker amp (PF8)** takes more than 25 ms to come up. Switching it per retune made FM broadcast stutter
  under Watch, so it is decided once per pass. [radio]
- **What the speaker gets can be read on PA5** (v0.59), with the pin as an analog input: it rests at about 3580 of
  4095 (measured 25 December, the amp on or off; "mid-scale" here until then), some 1.5 s after it has been held low. A channel's noise peaks near 200 of 2048 counts and FM broadcast near 40, so the
  broadcast is about 14 dB quieter there. The key beep drives the same pin: Listen sends silence meanwhile. [radio]
- **Switching BK-A's AF DAC (REG_30 bit 9) clicks on the speaker's line**, over the FM broadcast too. Stock and fagci write
  0x0200 (the DAC alone) ahead of the receive value; here the DAC is off until a squelch opens, so up to v0.76 that
  switched it on and off at every retune, a click each 70 ms under Watch's Zones. v0.77 writes 0: bursts above 3.5 kHz in
  10 s of an FM broadcast fell from 82 to 2. [radio]
- **REG_48:** Gain2 (bits 9-4, 0.5 dB each) and then the AF DAC (bits 3-0, about 1 dB each from 4 up). Stock's Gain2 is
  0x2B; fagci's 0x3A was used up to v0.61, 0x22 in v0.62, 0x3F (FM, de-emphasis off) since. [Ferrite] [radio]
- **BK-A's receive de-emphasis clips a voice** (REG_2B bit 8; off since v0.63 for FM and NFM). On one channel (NFM) the voice is nearly square, 5.7 dB from its average to its peaks
  where speech has 12 or more. 12 dB less Gain2 (v0.62) left it at 5.6. Then changed live during two calls (DEBUG 03,
  over the cable): Gain1 12 dB down (REG_48 0xBA2A) and the 20 kHz filter (REG_43 0x47A8), each the same
  square tops as before. The static after each call, which the RT-880 makes itself, has the same tops, so the other
  radio's microphone needn't be the cause. BK-A on an empty 446.08125 MHz with the speaker off, each 2 ms peak read from
  `audio`: 90 % over 10 % of them is 1.2-1.3 at every REG_48 gain tried (a model of unclipped static gives 1.7-1.8), and
  1.6 only with the receive de-emphasis off (REG_2B bit 8). So static clips in BK-A ahead of REG_48's gains, near the
  de-emphasis. A 15 s voice call switched every 3 s settled it: with the de-emphasis off the voice is unclipped
  (11.4-12.5 dB, kurtosis 4.0-4.5, against 7.3-7.7 and 2.3-2.7 with it on), but some 20 dB quieter. No gain ahead of it
  found: every bit of REG_43 and most of REG_47, latched, leave the static as it was (REG_47 bit 12 drops it 15 dB,
  unknown why). So it is off and REG_48 makes up the level (0xB3FB): static then peaks near 650 of 2048 counts against
  150 before, with some samples at the ADC's rail; a weak signal's hiss is louder too. [radio]
- **REG_2B, BK-A's audio filters:** a bit set takes one out. On receive 10 the 300 Hz high-pass, 9 the 3 kHz low-pass, 8
  the de-emphasis; on transmit 2 the 300 Hz high-pass, 1 the low-pass, 0 the pre-emphasis. From Beken's BK4819
  application note, and the same as Ferrite's table of the BK4829; bit 8 is proven here, and fagci's AM set-up uses bit
  10. MENU 0 8 8 6, 7 and 8 are bits 2, 0 and 10: not yet heard or measured on this radio.
- **REG_28, the noise gate (Ferrite's 0 7 5 9), is left at fagci's 0x0600:** the sources disagree. Beken's note and
  egzumer have a receive expander there: 15-14 its ratio, 13-7 the 0 dB point, 6-0 the noise point. Ferrite's gate on the
  BK4829 is bit 8, which would be a bit of that 0 dB point.
- **The key beep** is Ferrite's (1000 Hz, 30 ms), bit-banged on PA5, with the amp woken 40 ms before. With only
  20 ms the beep was just a click. [Ferrite] [radio]

## Battery

- **Reading:** PA7 into ADC1 channel 7, a 347/47 divider on 3.3 V. [fagci]
- **Gauge:** Ferrite's own (`ferrite_core::battery`) on stock's default thresholds. [Ferrite]
- **The percentage (v0.109)** is Ferrite's of v0.9.19: a measured lithium cell, twice, less the 0.10 to 0.16 V an RT-950 reads under its
  supply. What this radio reads under or over isn't known, and from 20 to 50 % a point is only 5 mV, so there the number can be
  several points out. The low warning and the transmit cut-off are on the thresholds, as before. Before and now: 8.0 V 87 % and 88 %;
  7.5 V 53 and 48; 7.4 V 48 and 29; 7.3 V 43 and 15; 7.0 V 24 and 4. So the icon is red (30 %) from 7.4 V down, not 7.1. [Ferrite]
- **Not yet checked against a meter:** Status (MENU 0 0) shows its reading.

## SPI flash

- **4 MB**, JEDEC ID 0x856016 (Puya). [radio]
- **Map:**
  - The factory calibration at 0x000000 and 0x001000. **Never written.**
  - 876 of 1,024 sectors are used by stock and nicFW.
  - 0x0C6000-0x0D5FFF, 0x0D8000-0x0FFFFF and 0x3DD000-0x3FFFFF were free in the radio tried. [radio] No address in the last is
    in stock's v1.12 to v1.16 nor nicFW's 5.08 and 5.18: every 32-bit constant there that looks like one is a pair of Thumb
    instructions. Another radio may have data there from before: an installer looks, and asks ([RECOVERY.md](RECOVERY.md)). [decompiled code]
  - 0x343000-0x351FFF (60 KB) is blank there too, between stock's pictures, whose last ends in zeros at 0x342FFF, and
    its voice prompts, which are read by an offset from 0x352000. No word and no movw/movt pair in stock's v1.12, v1.14, v1.16,
    the RT-880G's v1.14 or nicFW's 5.08 and 5.18 is an address in it: the few that look like one are pairs of instructions or
    text. Another version's pictures could be longer, so an installer asks the radio whether the place is blank, all of it.
    [radio, and the decompiled code]
  - 0x352000-0x3DCFFF (556 KB) is stock's voice prompts, 8-bit sound, the same in all four full dumps of this radio (CRC-32 0x66B3F785 for
    all of it). Stock's logo, the picture it starts with, is at 0x100000-0x1257FF. [radio]
  - The SI4732's SSB patch, stock's: 0x126000, 15,832 bytes (1,979 records of 8), the one whose hash Ferrite knows.
    **Only read**, never copied into this repository. Its check: `app/src/ssb.rs`. [radio]
- **This firmware's areas:**
  - The store: 0x0D8000-0x0E9FFF, the event log 0x0F0000-0x0F1FFF and the slots' log
    0x0F2000-0x0F3FFF ([INTERNALS.md](INTERNALS.md)). What the decoders keep: 0x0FE000-0x0FFFFF ([DECODERS.md](DECODERS.md)).
  - What an install writes is in one block since v0.109 (`app/src/flashmap.rs`): the screens that run from RAM and three text fonts' pixels at 0x343000-0x3A2FFF
    (384 KB), the fonts of the channel names, the large digits and the help texts at 0x3A3000-0x3AAFFF (32 KB), then the boot picture at 0x3AB000-0x3D0FFF.
    0x3D1000-0x3FEFFF isn't used; the flash's last sector is left alone.
  - **That takes stock's voice prompts,** all but the last 48 KB. Stock plays what is there, so its voice is gone or noise until they are back (not tried): [RECOVERY.md](RECOVERY.md).
  - v0.96 had the screens at 0x3DD000-0x3FEFFF (136 KB), then 0x343000-0x351FFF (60 KB), then 0x0C6000-0x0D1FFF (48 KB), and the fonts at 0x0F4000-0x0FBFFF. What is there stays.
    All of those were blank on the radio tried, and no address of stock's (v1.12 to v1.16) nor nicFW's (up to 0x08CFFF). [radio, and the decompiled code]
- **Writes** go only to the store's sectors, and to the fonts', the pages' and the boot picture's areas when they are written over the link. The
  driver checks the bounds and the JEDEC ID, and reads back each write. [radio]
- **Clock:** SPI2 at 8.4 MHz since v0.49 (2.1 before). [radio]

## The cable

- A CH340 USB-to-serial adapter in the cable (the maintainer's), 115200 8N1, into USART6. There is no native USB.
  [radio]

## The stock bootloader

- **When it updates:** at start, if PTT (PB6) is held it waits for an update; otherwise it starts the application
  at 0x08002800.
  - Its only pin work: PB6 as input, PA4 (backlight) low, PA11/12 for the serial port, and PA13/14 (LEDs) off.
  - [radio] (its disassembly)
- **Protocol:** 115200 8N1. Its answers are single bytes. [fagci] [radio]
  1. The connect frame `39 33 05 10 D3` (decimal 57, 51, 5, 16, 211), three times, each answered 0x06.
  2. The update frame `39 33 05 55 18` (decimal 57, 51, 5, 85, 24), answered 0x06 once the application area is
     erased. That takes **more than 3 s**.
     (The block frame has only 16 bits of address: the 64 KB page comes from the bootloader's count of blocks taken.)
  3. 246 blocks. Each is 0x57, the offset's bytes 1 and 0, the 1,024 bytes, and a checksum (their sum + 82, low
     byte). Each is answered 0x06, or 0xFF to send it again.
     Never send a block again unless it was refused: a block taken twice is counted twice. At the 246th the bootloader
     answers 0x06 twice, and only then is its count known to agree.
  4. The end frame `39 33 05 EE B1` (decimal 57, 51, 5, 238, 177). The radio then starts the new image.
  - A bootloader left by an update that stopped **must be switched off and on**: it answers a fresh connect frame, but
    its count of blocks is only cleared by a start or the 246th block, so a second try goes to the wrong place.
  - It starts the new image with a jump, not a reset, so the lock on PB6 (below) is still there and PTT reads pressed.
    Found at start, the firmware resets once (v0.46). No other firmware does, so another one would start as if PTT were
    held: the installers send it only to a radio switched on with PTT held.
- **Getting into it from the application** without PTT (fagci's method, re-written; proven here):
  1. PB6 an output at 0, its configuration locked with the AT32 write-protect sequence so the bootloader can't make
     it an input again.
  2. Interrupts and SysTick off, pending bits cleared.
  3. The bootloader's stack pointer and reset vector loaded from 0x08000000.
- **Doing it:** `tools/rt880_flash.py`, Console's RT-880 Firmware page, or RMS with PTT held at power-on.

## Which radios

| Radio | |
|---|---|
| **Radtel RT-880 without GPS** | **Supported.** Made and tried on one, whose stock bootloader's 10,240 bytes have the CRC-32 7F504417 |
| The same with another bootloader or board | **Not known.** It starts, but never transmits, and About (MENU 0 9 8) says "Bootloader: Untried". Tell us what you see |
| RT-880G (with GPS) | **Not supported, and it may be damaged.** Never tried; how its board differs isn't known. Whether its bootloader differs isn't known either, so the check above may not notice it |
| RT-950 Pro, RM-08, UV-98 and all others | **No: it may damage them.** Other chips or another memory layout. For the RT-950 Pro and RM-08 there is Ferrite itself |

The bootloader looks at nothing but an image's first words. It would take this one on a radio it isn't for, so the check is yours to make.
