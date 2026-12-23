#!/usr/bin/env python3
"""Installs a slot image over the cable through the RT-880's stock bootloader.

  python tools/rt880_flash.py PORT IMAGE-slot.bin              # this firmware running: REBOOT, no PTT
  python tools/rt880_flash.py PORT IMAGE-slot.bin --recover    # any state: switch off, hold PTT, switch on
  ... --other                                                  # an image that isn't this firmware (Radtel's own, say)
  python tools/rt880_flash.py PORT IMAGE-slot.bin --fonts      # its fonts alone, the firmware left as it is

The bootloader (0x08000000, never written) takes: the connect frame, three times, each answered 0x06; the update
frame, answered once it has erased the application area (seconds); 246 blocks of 1 KB; the end frame. fagci's facts,
and read in the bootloader's own code (read out of a radio; its bytes are not in this repository):

- It keeps no address of its own to check: a block carries only 16 bits of its offset, and the 64 KB page comes from a
  count of the blocks taken. Only a start of the bootloader, or the 246th block, clears that count. So a block it has
  taken must never be sent twice, and an install that stopped part way must start from a radio switched off and on.
- 0xFF means a frame it refused (not counted): sent again. No answer means nothing is known: this stops.
- At the 246th block it answers 0x06, then a second 0x06, and starts the image. The second one says its count and
  this tool's agree.

After this firmware's own images the radio is asked for the CRC-32 of its slot, read back from its flash. Then the fonts
that follow the image in the file (rt880_slot.py) go to the SPI flash through the running firmware, which takes them in
their own area alone, reads back every write and checks them whole; when it has them already, nothing is written.
"""
import os
import struct
import sys
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_slot import BASE, PART_HEAD, PLAIN, SLOT, check, split, wants  # noqa: E402

BLOCK = 1024
BLOCKS = SLOT // BLOCK
CONNECT = bytes([57, 51, 5, 16, 211])
UPDATE = bytes([57, 51, 5, 85, 24])
END = bytes([57, 51, 5, 238, 177])
ACK, NAK = 0x06, 0xFF
REBOOT, DEBUG, INFO = 0x21, 0x7E, 0x02
DATA_READ, DATA_WRITE = 0x61, 0x62
FONTS = b"\x80"  # DATA_READ's own op here: what the radio has of its fonts (app/src/fonts.rs)
POWER = "Switch the radio OFF, then hold PTT, switch it on, and run this again with --recover."


class Failed(Exception):
    pass


class Boot:
    """The bootloader's side of the cable. `p` reads and writes as a pyserial port with a short timeout; `now` is its
    clock (tools/test_flash.py gives both, to test this against the bootloader's behaviour with faults)."""

    def __init__(self, p, now=time.monotonic):
        self.p, self.now = p, now

    def wait(self, want, timeout):
        end = self.now() + timeout
        while self.now() < end:
            b = self.p.read(1)
            if b and b[0] in want:
                return b[0]
        return None

    def drain(self, quiet=0.15):
        """What is still coming in, until the line has been quiet."""
        got, end = b"", self.now() + quiet
        while self.now() < end:
            b = self.p.read(64)
            if b:
                got, end = got + b, self.now() + quiet
        return got

    def connect(self, timeout):
        acks, end = 0, self.now() + timeout
        while acks < 3:
            if self.now() > end:
                raise Failed("no answer from the bootloader. " + POWER)
            self.p.write(CONNECT)
            if self.wait((ACK,), 0.25) == ACK:
                acks += 1
        self.drain()  # a late answer here must not pass for the erase's

    def erase(self):
        for _ in range(3):
            self.p.write(UPDATE)
            r = self.wait((ACK, NAK), 30)  # it answers after the erase; 3 s was too short on the radio (12-21)
            if r == ACK:
                self.drain()
                return
            if r is None:
                break
            self.drain()
        raise Failed("the update frame wasn't taken. " + POWER)

    def resync(self):
        """After a refused frame: the bootloader back at the start of a frame, or this stops. A byte of the block may
        have opened a frame of its own there, which swallows what comes next: filled until it is refused too."""
        for _ in range(3):
            if ACK in self.drain():
                raise Failed("the bootloader took something that wasn't a block. " + POWER)
            self.p.write(CONNECT)  # changes nothing there, answered only at the start of a frame
            if self.wait((ACK, NAK), 0.3) == ACK:
                self.drain()
                return
            self.p.write(bytes(BLOCK + 4))
        raise Failed("the bootloader doesn't answer as it should. " + POWER)

    def send(self, img, progress=lambda i: None):
        for i in range(BLOCKS):
            off = i * BLOCK
            pkt = bytearray([0x57, off >> 8 & 0xFF, off & 0xFF]) + img[off:off + BLOCK]
            pkt.append(sum(pkt) + 82 & 0xFF)
            for _ in range(4):
                self.p.write(bytes(pkt))
                r = self.wait((ACK, NAK), 3)
                if r == ACK:
                    break
                if r is None:
                    # taken or not? sent again, a taken one would put everything after it in the wrong place
                    raise Failed(f"block {i + 1} of {BLOCKS} got no answer, and it can't be told whether it was written. " + POWER)
                self.resync()
            else:
                raise Failed(f"block {i + 1} of {BLOCKS} was refused four times. " + POWER)
            progress(i + 1)
        if self.wait((ACK,), 1.0) != ACK:
            raise Failed("all blocks sent, but the bootloader didn't say it has all 246: its count is out of step. " + POWER)
        self.p.write(END)


def fonts(ask, part, say=print):
    """The fonts put on the radio through its running firmware; True when it has good ones at the end.

    `ask(type, payload)` gives (status, answer), or None without one; it may send a request again, which is fine for all
    of these. The firmware erases and programs nothing but the fonts' area, reads each write back, and says at the end
    whether what it has there is whole and its own."""
    def state():
        r = ask(DATA_READ, FONTS)
        if r is None:
            raise Failed("the radio doesn't answer")
        return struct.unpack("<BII16s", r[1]) if r[0] == 0 and len(r[1]) == 25 else None

    def write(p, what):
        end = time.monotonic() + 20
        while True:
            r = ask(DATA_WRITE, p)
            if r is not None and r[0] == 0:
                return
            # 7: PTT is held; 9: the flash didn't take it
            if r is None or r[0] not in (7, 9) or time.monotonic() > end:
                raise Failed(f"{what}: " + ("no answer" if r is None else "the radio is transmitting" if r[0] == 7 else f"refused ({r[0]}) {r[1].decode(errors='replace')}"))
            time.sleep(0.2)

    has = state()
    if has is None:
        say("fonts: built into the firmware that is running" + (" (the file's aren't needed)" if part else ""))
        return True
    good, at, room, build = has
    if not part:
        say("fonts: the radio has them" if good else f"FONTS MISSING: the radio has none for this firmware, and none came with it: {PLAIN}")
        return bool(good)
    if part[8:24] != build or len(part) > room:
        raise Failed("the file's fonts are for another build than the firmware that is running")
    if good and ask(DATA_READ, struct.pack("<BIB", 0, at, PART_HEAD)) == (0, part[:PART_HEAD]):
        say("fonts: the radio has them already")
        return True
    # what is there is this firmware's own, or the whole area is blank: somebody else's data isn't erased
    if ask(DATA_READ, struct.pack("<BIB", 0, at, 4)) != (0, b"FNMF"):
        for a in range(at, at + room, 128):
            r = ask(DATA_READ, struct.pack("<BIB", 0, a, 128))
            if r is None or r[0] != 0 or len(r[1]) != 128:
                raise Failed(f"couldn't read what is at {a:#08x}, so nothing was written there")
            if r[1].count(0xFF) != 128:
                raise Failed(f"there is something at {a:#08x} that this firmware didn't put there, so nothing was written over it")
    say(f"fonts: writing {len(part)} bytes")
    for a in reversed(range(0, len(part), 4096)):  # the header's sector last: stopped before that, it still says whose this is
        write(struct.pack("<BI", 0, at + a), f"erasing at {at + a:#08x}")
    for a in range(0, len(part), 64):
        write(struct.pack("<BI", 1, at + a) + part[a:a + 64], f"writing at {at + a:#08x}")
    if not state()[0]:
        raise Failed("written, but the radio finds them damaged, or another version's")
    say("fonts: written, read back and checked by the radio")
    return True


def fonts_after(ask, data, again, say=print):
    """After an install, or alone: the file's fonts. The firmware works without them, so a fault here says that."""
    img, part = split(data)
    if not part and wants(img) is None:
        return  # an image with its fonts built in
    try:
        fonts(ask, part, say)
    except Failed as e:
        raise Failed(f"the firmware is installed and works, but its fonts aren't on the radio ({e}): {PLAIN}. Try the fonts again by themselves: {again}")


def port_ask(link):
    """The cable's `ask`, with None for no answer."""
    def ask(ty, p):
        try:
            return link.ask(ty, p)
        except SystemExit:
            return None
    return ask


def verify(port, data):
    """The slot read back by the radio itself (DEBUG 1A, v0.46 on): its CRC-32 against the image's. Then its fonts."""
    from rt880_link import Link
    img = data[:SLOT]
    link = Link(port)
    try:
        _, b = link.ask(INFO)
        print("running:", b[1:1 + b[0]].decode(errors="replace"))
        st, b = link.ask(DEBUG, struct.pack("<BII", 0x1A, BASE, SLOT))
        if st != 0 or len(b) != 4:
            print("not verified: this firmware can't check itself (before v0.46)")
            return
        got, want = struct.unpack("<I", b)[0], zlib.crc32(img)
        if got != want:
            raise Failed(f"the radio's flash doesn't match the image (CRC {got:08X}, not {want:08X}). Install it again. " + POWER)
        print(f"verified: the radio's flash matches the image (CRC {got:08X})")
        fonts_after(port_ask(link), data, "this command with --fonts")
    finally:
        link.p.serial.close()


def fonts_alone(port, data):
    from rt880_link import Link
    link = Link(port)
    try:
        if not split(data)[1]:
            raise Failed("this file has no fonts in it")
        fonts(port_ask(link), split(data)[1])
    finally:
        (link.p.serial or link.p.s).close()


def reboot(port):
    from rt880_link import Link
    link = Link(port)
    try:
        st, _ = link.ask(REBOOT, tries=1)
    except SystemExit:
        print("REBOOT got no answer: trying the bootloader anyway")
        st = 0
    link.p.serial.close()
    if st == 7:
        sys.exit("the radio is transmitting: let PTT go and try again. Nothing was changed.")
    if st != 0:
        sys.exit(f"REBOOT refused ({st}). Nothing was changed. " + POWER)
    time.sleep(0.7)


def main():
    import serial
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    if len(args) != 2 or set(a for a in sys.argv[1:] if a.startswith("--")) - {"--recover", "--other", "--fonts"}:
        sys.exit(__doc__)
    port, path = args
    data = open(path, "rb").read()
    bad, kind = check(data)
    if bad:
        sys.exit(f"{path}: " + "; ".join(bad) + ". Nothing was changed.")
    print(f"{path}: {kind or 'not this firmware'}")
    if "--fonts" in sys.argv:
        try:
            return fonts_alone(port, data)
        except Failed as e:
            sys.exit(f"FONTS NOT WRITTEN: {e}")
    if not kind and "--other" not in sys.argv:
        sys.exit("It replaces this firmware: add --other if that is what you want. Nothing was changed.")
    recover = "--recover" in sys.argv
    if recover:
        # with PTT held any radio with this bootloader takes any image: nothing but this question stands in the way
        if kind and input("Is this a Radtel RT-880 WITHOUT GPS (not an RT-880G, nor another model)? Type yes: ").strip().lower() != "yes":
            sys.exit("Nothing was changed.")
        print("Switch the radio off, hold PTT and switch it on (let go once it says erasing).")
    else:
        reboot(port)
    s = serial.Serial(port, 115200, timeout=0.02)
    boot = Boot(s)
    try:
        boot.connect(600 if recover else 10)
        print("erasing")
        boot.erase()
        boot.send(data[:SLOT], lambda i: print(f"\r  block {i}/{BLOCKS}", end="", flush=True))
    except Failed as e:
        sys.exit(f"\nNOT INSTALLED: {e}")
    finally:
        s.close()
    print("\nsent: the bootloader counted all 246 blocks and started the image")
    if kind:
        time.sleep(3)
        try:
            verify(port, data)
        except Failed as e:
            sys.exit(f"NOT RIGHT: {e}")
        except SystemExit as e:
            sys.exit(f"installed, but not verified: the new firmware didn't answer ({e})")


if __name__ == "__main__":
    main()
