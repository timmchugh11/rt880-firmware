#!/usr/bin/env python3
"""Hear the radio's receive audio over the cable (v0.59 on), as Ferrite Console's Listen does, into a WAV file.

  python tools/rt880_audio.py PORT OUT.wav [SECONDS]     # 10 s unless said; Ctrl-C ends it sooner

The cable goes to 230400 for it and back to 115200 after. Only what the speaker has is sent: with the squelch shut the
WAV has silence. Prints what came: blocks, gaps in their numbers, the slots heard.
"""
import os, struct, sys, time, wave
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rt880_link as L

HELLO, BAUD, AUDIO, AUDIO_DATA = 0x01, 0x20, 0x56, 0x57


def ulaw(u):
    u = ~u & 0xFF
    t = (((u & 15) << 3) + 0x84) << (u >> 4 & 7)
    return 0x84 - t if u & 0x80 else t - 0x84


def rate(l, baud):
    st, _ = l.ask(BAUD, struct.pack("<I", baud))
    if st:
        raise SystemExit(f"the radio refused {baud} baud: status {st}")
    time.sleep(0.05)
    l.p.serial.baudrate = baud


def listen(l, seconds):
    """(blocks as (time, seq, slot, flags, codes), the answer to AUDIO)."""
    st, a = l.ask(AUDIO, b"\x01")
    if st:
        raise SystemExit(f"the radio refused to send audio: status {st}")
    print("listening", flush=True)  # (for a script that waits for it)
    out, t0, asked = [], time.time(), time.time()
    try:
        while time.time() - t0 < seconds:
            f = l.p.frame(0.5)
            d = f and L.cobs_decode(f)
            if d and len(d) >= 8 and L.crc16(d[:-2]) == struct.unpack("<H", d[-2:])[0] and d[0] == AUDIO_DATA:
                seq, slot, flags = struct.unpack("<HBB", d[2:6])
                out.append((time.time() - t0, seq, slot, flags, d[6:-2]))
            if time.time() - asked > 3:  # as Console: asked again, so the radio knows someone is there
                asked = time.time()
                l.seq = (l.seq + 1) & 0xFF
                b = bytes([AUDIO, l.seq, 1])
                l.p.write(L.cobs_encode(b + struct.pack("<H", L.crc16(b))) + b"\x00")
    except KeyboardInterrupt:
        pass
    l.ask(AUDIO, b"\x00")
    return out, struct.unpack("<HH", a[:4])


def main():
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    l = L.Link(sys.argv[1])
    secs = float(sys.argv[3]) if len(sys.argv) > 3 else 10.0
    rate(l, 230400)
    try:
        l.ask(HELLO, b"\x01" + bytes(8) + b"rt880_audio")
        blocks, (hz, size) = listen(l, secs)
    finally:
        rate(l, 115200)
    with wave.open(sys.argv[2], "wb") as w:
        w.setnchannels(1), w.setsampwidth(2), w.setframerate(hz)
        at = 0
        for t, _, _, _, codes in blocks:
            if not codes:
                continue
            gap = int(t * hz) - at - len(codes)
            if gap > hz // 4:  # a quiet stretch
                w.writeframes(bytes(2 * gap))
                at += gap
            w.writeframes(b"".join(struct.pack("<h", ulaw(u)) for u in codes))
            at += len(codes)
    heard = [b for b in blocks if b[4]]
    lost = sum((b[1] - a[1] - 1) & 0xFFFF for a, b in zip(blocks, blocks[1:]))
    print(f"{hz} a second in blocks of {size}: {len(heard)} blocks heard, {len(blocks) - len(heard)} keep-alives, {lost} lost; slots", sorted({"ABC"[b[2]] for b in heard if b[2] < 3}))


if __name__ == "__main__":
    main()
