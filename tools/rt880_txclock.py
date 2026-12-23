#!/usr/bin/env python3
"""The transmitter's own clock, tried on the radio (DEBUG 1B, v0.47): the transmit guard is armed with nothing keyed (no
transmit register is written, nothing goes out), and SysTick has to disarm it.

  python tools/rt880_txclock.py PORT
"""
import os
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_link import Link  # noqa: E402

CASES = ((1, "PTT let go", 300), (2, "the main loop stopped", 1500), (3, "the time limit (0.5 s here)", 500))


def reg(l, r):
    st, b = l.ask(0x7E, bytes([2, 0, r]))
    return struct.unpack("<H", b[:2])[0] if st == 0 else None


def main():
    l, bad = Link(sys.argv[1]), 0
    before = {r: reg(l, r) for r in (0x30, 0x33, 0x36, 0x51)}
    for n, what, want in CASES:
        st, b = l.ask(0x7E, bytes([0x1B, n]), timeout=6, tries=1)
        why, ms = struct.unpack("<BH", b[:3]) if st == 0 else (None, None)
        ok = why == n and ms is not None and want - 20 <= ms <= want + 60
        bad += not ok
        print(f"{what}: {'cut after' if why else 'NOT CUT'} {ms} ms (cause {why}) {'ok' if ok else 'WRONG, expected about ' + str(want)}")
        time.sleep(0.5)
    after = {r: reg(l, r) for r in before}
    print("BK4819 A before and after:", *(f"REG_{r:02X} {before[r]:04X}/{after[r]:04X}" for r in before))
    if any(after[r] is None or (after[0x30] & 0xE) or after[0x33] & 0xC for r in before):
        bad += 1
        print("a transmit bit is on")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
