# Crossband repeating: what the second BK4819 can do

Can this radio receive on one band and send what it hears on the other, at the same time? This is the desk's answer
(2026-12-25): what stock's own firmware does, what the schematic draws, where the two agree, what nobody has measured here,
and the bench test that would settle it. **Nothing here has been tried on the radio by this firmware, and the everyday build
can't do any of it:** `XB_TX_ENABLED` is false in `app/src/model.rs`.

Sources: the V2 schematic of 2025-04-14 (parts and nets named as it names them); the decompiled code of stock v1.12, v1.14
and v1.16 and of nicFW v5.18.05 (facts in our own words, with addresses); fagci's notes (facts only); this firmware's own
code. The addresses are those of the running image, which starts at 0x08002800. BK-A is U201, BK-B is U400.

## The answer

**Feasible, by design.** Stock has a working crossband repeater of its own ("UV Repeater" in its menu) in all three versions
looked at, and every link it needs is drawn in the schematic. BK-A never stops receiving; BK-B sends on the other band.
**Not measured by us:** how deaf BK-A gets next to the transmitter, how strong the repeated audio is, what comes out of the
antenna besides the carrier, and the heat. Until the bench test below has been done it stays off.

| Question | Answer |
|---|---|
| Crossband repeater, 2 m to 70 cm and back | Yes, one direction at a time (whichever side opens first), as stock does |
| Both directions at the same moment | No. Only BK-A receives |
| Two frequencies in one band | No. The receiver would sit in the transmitter's own band, on the same filter and antenna |
| Talk through it with the radio's own microphone | No. The microphone reaches BK-A alone. PTT makes BK-A transmit as always, and the repeater waits |
| Satellites: hear the downlink while talking | No, for the same reason: what BK-B can send is what BK-A hears, or its own tones |
| Satellites: Doppler on both sides | Yes, but BK-B isn't needed: BK-A is retuned for each over, for the downlink while listening and the uplink while talking |
| Watch a second channel, or a second receiver | No. BK-B's receive input isn't connected, and it hears nothing by leakage (measured 2026-12-30, HARDWARE.md) |
| A talk-around (the repeater's output frequency used directly) | Needs one chip only; BK-B adds nothing |
| Beacon, tone or data on one band while BK-A listens on the other | Possible with the same hardware path; no use planned |

## Link by link

"Stock" means that v1.12, v1.14 and v1.16 all do it. It is what the maker ships for this radio; how well a radio does it
has not been measured.

| Link | Schematic | Code | So |
|---|---|---|---|
| BK-A receives while the repeater sends | Its receive supplies are apart from the transmitter's: a receive rail of one band and a PA rail of the other can be on together | Stock leaves BK-A receiving and keeps its receive bit in REG_33 while it sets the other band's PA bit | Agree |
| BK-A's audio to BK-B | BK-A's audio output, R135 and R545 (both 0 ohm, fitted), C489 (1 uF), BK-B's microphone input. No attenuator between them | Stock's monitor setting drives PC4 low and it still repeats, so the audio goes through R545 | Agree. The level isn't known |
| PC4 | The switch U501: low, BK-A's audio also goes to the speaker's path; high, only to BK-B | Stock: low with its monitor on, high with it off. This firmware sets PC4 low at the start and leaves it | Agree. The speaker is silenced by its amplifier (PF8), as always here |
| The microphone to BK-B | Not drawn: the other half of U501 feeds BK-A only | Stock refuses PTT while it repeats | Agree: not possible |
| BK-B's receive input | L400 and C461 to a stub; its audio output's C433 not fitted | Neither firmware reads a signal from it; fagci says the same | Agree: BK-B can't receive. Measured 2026-12-30: at least 48 to 66 dB deafer than BK-A |
| BK-B's carrier to the amplifiers | Its output through D412 (UHF) or D413 (VHF) to the same driver and PA as BK-A's, each chip's diodes biased from the PA's supply through the switch U403 | Stock sets BK-B's REG_33 GPIO 2 (0x10), which turns U403 and U402 to BK-B, before the drive | Agree with stock. **nicFW never sets it** (below) |
| The PA's supply | 5TV (VHF) and 5TU (UHF), switched by **BK-A's** REG_33 GPIO 3 (0x08) and GPIO 4 (0x04) | Stock: BK-A's 0x08 or 0x04 for BK-B's transmission; nicFW too | Agree. So whatever takes BK-A's two bits away takes the PA's supply from BK-B too |
| The PA's level | Both chips' ramp outputs meet, through diodes, in one power loop | Stock and nicFW write BK-B's REG_36 as they write BK-A's | Agree. That BK-A's calibration codes give the same power from BK-B is not known |
| The antenna | The relay at rest puts both bands on A1, through a real diplexer: a low-pass for VHF, a high-pass for UHF. Each band's transmit/receive diodes are switched by its own PA supply | Stock doesn't touch the relay while it repeats | Agree. The receiver and the transmitter share **A1**; A2 takes no part |
| Sub-tones | Each chip makes its own | Stock sends the output slot's CTCSS or DCS from BK-B, and while it sends DCS it inverts the code again every 200 ticks (0x08023264 in v1.12), why isn't known | CTCSS as BK-A's. DCS from BK-B to be checked |
| The supply | One 5 V regulator (U200) feeds the receive and transmit rails of both chips; one 26 MHz oscillator (X100) clocks both | | Not measured: a sag or the oscillator's harmonics could be heard by BK-A |

Where stock does it (v1.12 / v1.14 / v1.16): starting the repeater 0x0800AB10 / 0x0800AED4 / 0x0800AFCC; keying BK-B
0x08003F4C / 0x08003F74 / 0x08003F58; BK-B's transmitter on 0x08003ECA / 0x08003EF2 / 0x08003ED6; BK-B to sleep 0x08003EB4 /
0x08003EDC / 0x08003EC0; a write to BK-B 0x0801DB90 / 0x0801E438 / 0x0801E6D4. nicFW's loop is at 0x0802022C, its keying of BK-B
at 0x08007724, its write of BK-A's switches at 0x0801576A.

### What stock's repeater doesn't have

Worth knowing before anybody tries stock's to compare:

- **No time-out.** A signal that stays (or noise that holds the squelch) keeps it transmitting.
- **Its power setting is off by a step on BK-B:** the first choice sends with the middle code, the second with the low one, the
  third with the high one.
- It doesn't check that its two areas are on different bands, nor whether transmitting is allowed on them.
- Repeating to 400-480 MHz overwrites its note of which band BK-A receives on.

### Where the sources disagree

- **BK-B's REG_33 GPIO 2 (the A/B switch).** Stock sets it for each transmission. nicFW's crossband never does: its only write
  of BK-B's REG_33 is 0. By the schematic BK-B's diodes then have no bias, and next to nothing should reach the PA. Either
  nicFW's repeater sends almost nothing on this board, or the switch isn't as drawn. Step 4 below settles it. The
  schematic draws no pull resistor on that line, so what it does while BK-B sleeps isn't known either.
- **PC4 while repeating.** High in stock with its monitor off; nicFW uses the pin as an audio mute. R545 makes it the same for BK-B.

### What to expect from the band plan

- **2 m in, 70 cm out is the better direction.** The third harmonic of a 2 m transmission is in the 70 cm band (145.5 MHz: 436.5
  MHz), so sending on 2 m can deafen the receiver on 70 cm, or hold its squelch open by itself until the time-out. Keep the
  70 cm side at least 100 kHz away from three times the 2 m side.
- **The receiver hears its own transmitter through one connector.** The signal to be repeated has to come in where the transmission goes
  out: a test needs both on A1.

## What this firmware has

- **The screens and the rules** are Ferrite's (manual chapter 19; its engine `ferrite_core::xb`, unchanged): MENU 0 3 4, the start
  page with its checks (`app/src/xb.rs`), the running page and what stops it (`app/src/xbrun.rs`). The start is refused, "Not
  tried on this radio yet", while `XB_TX_ENABLED` is false: on the radio the start page and its settings are there, but neither
  the running page nor anything that sends BK-B more than its sleep is in the image.
- **The key-up and the unkey** are lists of register writes (`app/src/xbkey.rs`, run by `radio/src/xb.rs`), in stock's order with the values this
  firmware has proven on BK-A, and with BK-B's frequency read back before the PA has its supply. The radio's guard lets each
  through by a rule of its own; the tests run the same lists into a model of the two chips drawn from the schematic, and check
  after every single write what would be on the air.
- **Limits:** Low power only and 10 s a pass while `XB_TX_FIRST` is true; then Low or Mid, 30 s to 3 minutes a pass, half of any 10
  minutes, the transmitter's heat, the battery's cut-off. A side that timed out can't pass again until its signal has gone.
  The duty is counted here and not by Ferrite's engine, whose strip keeps one number for each half minute, side 1's less side
  2's, so that overs both ways within one cancel out. Any key but PTT and SIDE1 stops it. Console can't start it, and any key of
  Console's stops it. SysTick's cut-off holds for it as for PTT, without PTT's rule.
- **Tested in the simulator and on the PC only.**

## Before it is switched on

A bench test comes first, with attenuators, dummy loads and a power meter, none of which this project has. It has to show, in both directions: that BK-B's carrier is on
frequency and only as strong as BK-A's; that the switch between the two chips works as the schematic says (step by step: stock and nicFW disagree); how much deafer BK-A gets while
BK-B sends; that the audio's deviation is right through a link with no attenuator in it; that every stop works (the signal gone, the time-out, a key, PTT, the main loop
standing still); the heat after ten minutes; and the harmonics.

Until then `XB_TX_ENABLED` is false in every build, and in a receive-only build it can't be made true: the compiler stops. Whether your licence allows a repeater that nobody
attends is another question.
