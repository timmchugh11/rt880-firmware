#!/usr/bin/env python3
"""The firmware stopped on purpose (DEBUG 1F, v0.54), to see the radio start again by itself: a fault at once, then a
main loop that stands still (its 30 s limit). Nothing is transmitted. The two are a minute apart: three crashes with
less than a minute's running between them leave the radio stopped, as they should.

  python tools/rt880_crash.py PORT
"""
import os
import struct
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_link import Link  # noqa: E402

CASES = ((1, "a fault", 1, 10), (2, "the main loop standing still", 2, 45))


def ask(l, *op):
    try:
        status, data = l.ask(0x7E, bytes(op), timeout=0.4, tries=1)
    except SystemExit:  # no answer
        return None
    if op[0] == 0x1F and status != 0:
        raise SystemExit(f"crash test refused ({status}), needs --diag or --bench and an idle transmitter")
    return data


def start(l):
    """Why this start happened: (the reset flags, the crash before it), None while it doesn't answer."""
    b = ask(l, 0x19)
    if not b:
        return None
    why, = struct.unpack("<I", b[:4])
    return why & 0xFF, why >> 12 & 0xF


def main():
    l, bad = Link(sys.argv[1]), 0
    for k, (op, what, want, limit) in enumerate(CASES):
        if k:
            time.sleep(65)
        t0 = time.time()
        ask(l, 0x1F, op)
        got = None
        while got is None and time.time() - t0 < limit:
            got = start(l)
        took = time.time() - t0
        ok = got is not None and got[1] == want
        bad += not ok
        print(f"{what}: " + (f"answering again after {took:.1f} s, reset flags {got[0]:#04x}, cause {got[1]}" if got else f"no answer in {limit} s: switch the radio off and on") + (" ok" if ok else " WRONG"), flush=True)
        if got is None:
            break
    sys.exit(bad != 0)


if __name__ == "__main__":
    main()
