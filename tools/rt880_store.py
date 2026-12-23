#!/usr/bin/env python3
"""The radio's store (channels, zones, settings, slots) on the PC: a backup, and what changed between two. Read only.

  python tools/rt880_store.py save PORT OUT.bin      # SPI flash 0x0D8000-0x0E9FFF, read twice
  python tools/rt880_store.py diff A.bin B.bin       # channel by channel, zone by zone

Before a build that changes the store is flashed, its code can be run on a backup:
  cd linktest; RT880_STORE=/path/to/OUT.bin cargo test a_backup -- --nocapture
"""
import hashlib
import os
import pathlib
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_link import READ_MAX, Link  # noqa: E402

LO, HI = 0x0D8000, 0x0EA000


def save(port, out):
    if pathlib.Path(out).exists():
        sys.exit(f"{out} is already there")
    l = Link(port)
    reads = []
    for _ in range(2):
        b = bytearray()
        while LO + len(b) < HI:
            b += l.read(LO + len(b), min(READ_MAX, HI - LO - len(b)))
        reads.append(bytes(b))
    if reads[0] != reads[1]:
        sys.exit("the two readings differ: nothing saved")
    pathlib.Path(out).write_bytes(reads[0])
    print(f"{out}: {len(reads[0])} bytes, two readings the same, sha256 {hashlib.sha256(reads[0]).hexdigest()}")


def records(b):
    """{name: record} for what is in use: the settings and values, the slots, each zone, each channel."""
    slot = lambda s, i: b[s * 0x1000 + i * 64:s * 0x1000 + i * 64 + 64]
    out = {"header": b[:8], "values": slot(0, 1), "settings": b[128:18 * 64], "slots": slot(0, 42)}
    for z in range(24):
        r = slot(0, 18 + z)
        if r[0] == 0xFE:
            out[f"zone {z + 1} {r[2:18].rstrip(bytes(1)).decode('ascii', 'replace')}"] = r[:2 + r[1]]
    for m in range(16):
        r = slot(0, 43 + m)
        if r[0] == 0xFE:
            out[f"DTMF memory {m + 1} {r[3:3 + r[2]].decode('ascii', 'replace')}"] = r[:2 + r[1]]
    for s in range(16):
        for k in range(63):
            r = slot(2 + s, 1 + k)
            if r[0] == 0xFE:
                out[f"channel {s * 63 + k + 1} {r[10:26].rstrip(bytes(1)).decode('ascii', 'replace')}"] = r[:2 + r[1]]
    return out


def diff(a, b):
    a, b = (records(pathlib.Path(p).read_bytes()) for p in (a, b))
    chans = lambda r: sum(k.startswith("channel") for k in r)
    print(f"channels {chans(a)} -> {chans(b)}")
    n = 0
    for k in sorted(set(a) | set(b)):
        if a.get(k) != b.get(k):
            n += 1
            print(f"  {k}: " + ("gone" if k not in b else "new" if k not in a else "changed"))
    print("the same" if not n else f"{n} differ")


if __name__ == "__main__":
    if len(sys.argv) != 4 or sys.argv[1] not in ("save", "diff"):
        sys.exit(__doc__)
    (save if sys.argv[1] == "save" else diff)(*sys.argv[2:])
