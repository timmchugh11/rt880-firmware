# Known issues

v0.92, worst first. What was never tried is in [VALIDATION.md](VALIDATION.md).

**In every version before this one:** the radio can start deaf, with only FM broadcast working, and stay so when it is switched off and on. The radio chips weren't reset at the start.
Install v0.92 over it. Built with `--transmit`, an earlier version may also have transmitted wrongly in that state: don't use one.

**In the build that transmits**

1. **High, Mid and Low have never been shown to differ.** The one try, over the air, couldn't tell them apart. It needs a power meter.
2. **The USB cable's adapter drops off the computer while transmitting,** at every press in the tests. It comes back by itself or by unplugging it. Probably radio signal in the cable; not established.
3. **DCS looks weaker than recommended:** 226 Hz of deviation in one recording, which had a fault of its own, against 300 to 500 (ETSI TS 103 236). It was decoded all the same.
4. **Extend TX** is a plain On/Off. On, PTT transmits anywhere from 32 to 660 MHz in FM, whoever's band it is. It is off until you turn it on.

**In every build**

5. **APRS mode reads the APRS channel only between looks at the active slot,** so some packets are missed. While it is on, Watch on Zones looks at the slots' own channels only, not at their zones. The receive-only build can't acknowledge a message: its sender sees it fail.
6. **A restart that isn't a crash, with PTT held,** ends in the bootloader: dark, until the radio is switched off and on.
7. **No hardware watchdog,** on purpose: it would reset the bootloader in the middle of an update. A processor stopped dead stays so until it is switched off. The transmitter's
   own clock runs apart from the main program, but on the same processor.
8. **The clock gains some 6 minutes a day,** and starts unset. Only [RT880 Console](https://github.com/timmchugh11/rt880-console-app), the PC program, sets it, each
   time it connects. Until then the radio shows no time.
9. **The S-meter's dBm** can be 10 dB out: never checked against a known signal.
10. **Airband AM** gave only hiss so far; no station near enough to say why.
11. **In a noisy place an FM channel's squelch needs a stronger signal than an NFM one's:** a test signal that opened NFM every time didn't open FM. Monitor hears it.
12. **A radio whose flash memory isn't the Puya part** tried here (JEDEC 0x856016) receives, but saves nothing and can't take its fonts.
13. RT880 Console offers a few things this firmware refuses (the SSB patch's check, satellites). It says so.
14. The stock bootloader takes any file. Nothing can stop this one going onto another radio but you. It sets some 40 of the processor's pins at the start, for this radio's
    board: on another board that may damage something.
