# Known issues

v0.109, worst first. What was never tried is in [VALIDATION.md](VALIDATION.md), and for the functions that came with v0.96 that is a lot.

**In every version before v0.92:** the radio can start deaf, with only FM broadcast working, and stay so when it is switched off and on. The radio chips weren't reset at the start.
Install this one over it. Built with `--transmit`, an earlier version may also have transmitted wrongly in that state: don't use one.

**In the build that transmits**

1. **High, Mid and Low have never been shown to differ.** The one try, over the air, couldn't tell them apart. It needs a power meter.
2. **The USB cable's adapter drops off the computer while transmitting,** at every press in the tests. It comes back by itself or by unplugging it. Probably radio signal in the cable; not established.
3. **DCS looks weaker than recommended:** 226 Hz of deviation in one recording, which had a fault of its own, against 300 to 500 (ETSI TS 103 236). It was decoded all the same.
4. **Extend TX** is a plain On/Off. On, PTT transmits anywhere from 32 to 660 MHz in FM, whoever's band it is. It is off until you turn it on.

**In every build**

5. **The original firmware's voice prompts are gone from the radio** once the screens are installed (v0.109). The installer saves a copy first. Putting it back has only been tried in an emulator: [RECOVERY.md](RECOVERY.md).
6. **The new, faster scan hasn't caught a real call yet,** only made-up ones (all 96 of them). If a scan or Watch on Zones passes over a station that you hear on Monitor, please open an issue.
7. **Most of what came with v0.96 has only been opened on the radio.** Its rules are tested on a PC. Expect faults in range scans, HF mode, fox hunt, satellites, sounds, Low Power Mode, auto power off and the PIN.
8. **"Page missing" on a screen:** its code isn't on the flash memory, or is another build's. The install stopped before it, or a tool too old was used. `rt880_flash.py PORT FILE --fonts` puts it right ([RECOVERY.md](RECOVERY.md)).
9. **Data that was already where the screens' code goes** is replaced only once you say so. Left there, nearly every menu page says "Page missing",
   and the radio still receives. More in [RECOVERY.md](RECOVERY.md).
10. **APRS mode reads the APRS channel only between looks at the active slot,** so some packets are missed. While it is on, Watch on Zones looks at the slots' own channels only, not at their zones. The receive-only build can't acknowledge a message: its sender sees it fail.
11. **A restart that isn't a crash, with PTT held,** ends in the bootloader: dark, until the radio is switched off and on.
12. **No hardware watchdog,** on purpose: it would reset the bootloader in the middle of an update. A processor stopped dead stays so until it is switched off. The transmitter's
   own clock runs apart from the main program, but on the same processor.
13. **The battery's percentage** is a measured cell's curve since v0.109, and reads lower than before under half: 7.4 V was 48 %, and is 29 %. How far it is right on this radio isn't known.
14. **The clock gains some 6 minutes a day,** and starts unset. [RT880 Console](https://github.com/timmchugh11/rt880-console-app), the PC program, sets it each
   time it connects, or you type it in (MENU 0 6 6). Until then the radio shows no time, and the satellites have no passes.
15. **The S-meter's dBm** can be 10 dB out: never checked against a known signal.
16. **Airband AM** gave only hiss so far; no station near enough to say why.
17. **In a noisy place an FM channel's squelch needs a stronger signal than an NFM one's:** a test signal that opened NFM every time didn't open FM. Monitor hears it.
18. **A radio whose flash memory isn't the Puya part** tried here (JEDEC 0x856016) receives, but saves nothing and can't take its fonts or its screens.
19. RT880 Console offers a few things this firmware refuses (the SSB patch's check). It says so.
20. **Pages, Morse and ACARS sent to others** can be read with this. In some countries that is restricted: it is yours to know.
21. The stock bootloader takes any file. Nothing can stop this one going onto another radio but you. It sets some 40 of the processor's pins at the start, for this radio's
    board: on another board that may damage something.
