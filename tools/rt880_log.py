#!/usr/bin/env python3
"""The RT-880's event log (the DTMF heard), over the cable, as Console's Event Log page reads it (LOG_READ, LINK-42).

  python tools/rt880_log.py PORT                    # the whole log, newest first
  python tools/rt880_log.py PORT --test B 101#      # digits for slot B's log as if heard there (DEBUG 20)
  python tools/rt880_log.py PORT --clear            # the log emptied, for good (DEBUG 21)
"""
import struct, sys, time

from rt880_link import Link

LOG_READ, DEBUG = 0x40, 0x7E
SOURCES = ["APRS", "Pager", "SAME", "DSC", "AIS", "DTMF", "Selcall", "GPS", "CW"]


def read_log(link):
    """(the next number, how many are held, the records newest first)."""
    before, out, head = 0xFFFFFFFF, [], None
    while True:
        st, b = link.ask(LOG_READ, struct.pack("<IB", before, 0))
        if st != 0:
            raise SystemExit(f"LOG_READ answered {st}" + (" (unknown type: firmware before v0.57)" if st == 2 else ""))
        nxt, held, n = struct.unpack_from("<IHB", b)
        head = head or (nxt, held)
        i = 7
        for _ in range(n):
            seq, ago, src, slot, flags, freq, _id, _x, _y = struct.unpack_from("<IIBBBIIHH", b, i)
            i += 23 + (8 if flags & 2 else 0)
            name = b[i + 1:i + 1 + b[i]]
            i += 1 + len(name)
            text = b[i + 1:i + 1 + b[i]]
            i += 1 + len(text)
            out.append(dict(seq=seq, ago=ago, src=src, slot=slot, freq=freq, name=name.decode("latin1"), text=text.decode("latin1")))
        if n == 0 or len(out) >= head[1]:
            return head[0], head[1], out
        before = out[-1]["seq"]


def refused(status):
    return f"refused: {status}" + (" (needs --diag or --bench)" if status == 3 else "")


def main():
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    link, rest = Link(sys.argv[1]), sys.argv[2:]
    if rest[:1] == ["--clear"]:
        st, _ = link.ask(DEBUG, bytes([0x21]))
        print("emptied" if st == 0 else refused(st))
        return
    if rest[:1] == ["--test"] and len(rest) == 3:
        for c in rest[2]:
            st, _ = link.ask(DEBUG, bytes([0x20, "ABC".index(rest[1].upper()), "0123456789ABCD*#".index(c)]))
            if st != 0:
                raise SystemExit(refused(st))
            time.sleep(0.1)
        time.sleep(3.5)  # a string ends 3 s after its last digit
    nxt, held, recs = read_log(link)
    print(f"{held} held, {nxt} logged since the log was new")
    now = time.time()
    for r in recs:
        when = "before a restart" if r["ago"] == 0xFFFFFFFF else time.strftime("%d %b %H:%M:%S", time.localtime(now - r["ago"]))
        src = SOURCES[r["src"]] if r["src"] < len(SOURCES) else r["src"]
        print(f"{r['seq']:5}  {when:16}  {'ABC'[r['slot'] % 3]}  {r['freq'] / 1e5:10.5f}  {src}  {r['text']}")


if __name__ == "__main__":
    main()
