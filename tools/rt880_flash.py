#!/usr/bin/env python3
"""Installs a slot image over the cable through the RT-880's stock bootloader.

  python tools/rt880_flash.py PORT IMAGE-slot.bin              # this firmware running: REBOOT, no PTT
  python tools/rt880_flash.py PORT IMAGE-slot.bin --recover    # any state: switch off, hold PTT, switch on
  ... --recover --other                                        # an image that isn't this firmware (Radtel's own, say)
  python tools/rt880_flash.py PORT IMAGE-slot.bin --fonts      # its fonts and pages alone, the firmware left as it is

An image that isn't this firmware goes in with PTT held at power-on, never after a REBOOT: that leaves PTT reading pressed until the
radio is switched off, and this firmware alone puts that right when it starts. Another would start as if PTT were held, and may transmit.

Where the fonts and the pages go there may already be some data. Then it says so and asks: with "yes" it saves a copy on this PC and
replaces it, with anything else it stays, and what belongs there is missing.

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
and the pages (screens kept there) that follow the image in the file (rt880_slot.py) go to the SPI flash through the
running firmware, which takes them in their own areas alone, reads back every write and checks them whole; what it has
already isn't written again.
"""
import json
import os
import struct
import sys
import time
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_slot import BASE, MORE, PART_HEAD, PLAIN, SLOT, V089, check, frees_ptt, more_at, pages_of, split, wants  # noqa: E402

BLOCK = 1024
BLOCKS = SLOT // BLOCK
CONNECT = bytes([57, 51, 5, 16, 211])
UPDATE = bytes([57, 51, 5, 85, 24])
END = bytes([57, 51, 5, 238, 177])
ACK, NAK = 0x06, 0xFF
REBOOT, DEBUG, INFO = 0x21, 0x7E, 0x02
DATA_READ, DATA_WRITE = 0x61, 0x62
FONTS = b"\x80"  # DATA_READ's own op here: what the radio has of its fonts (app/src/fonts.rs)
PAGES = b"\x81"  # and of its pages (app/src/overlay.rs)
PAGES_MORE = b"\x82"  # where those go that don't fit in the first place (v0.90 on)
SECTOR = 4096
READ = 232  # the most bytes a DATA_READ answers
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

    def quiet(self, timeout=120):
        """Waits until nothing answers as a bootloader, three times in a row: the radio is off, or runs its firmware. One that a REBOOT
        left waiting still has PTT locked as pressed; only switched off does it let go."""
        end, n, told = self.now() + timeout, 0, False
        while n < 3:
            if self.now() > end:
                raise Failed("the radio is still on. Nothing was changed. " + POWER)
            self.p.write(bytes(BLOCK + 8))  # more than a block: one it had begun is filled, then it refuses each byte
            n = 0 if self.drain(0.4) else n + 1
            if not n and not told:
                print("The radio is waiting in its bootloader. Switch it off first.")
                told = True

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


def insist(ask, ty, p, what):
    """An answer to a request that may be refused for a while: 7, it is transmitting; 9, the flash didn't take it."""
    end = time.monotonic() + 20
    while True:
        r = ask(ty, p)
        if r is None:
            raise Failed(f"{what}: no answer")
        if r[0] not in (7, 9):
            return r
        if time.monotonic() > end:
            raise Failed(f"{what}: " + ("the radio is transmitting" if r[0] == 7 else f"refused ({r[0]}) {r[1].decode(errors='replace')}"))
        time.sleep(0.2)


def has(ask, op, form, what):
    """What the radio says of its fonts or its pages; None: the firmware that is running has no such part."""
    r = insist(ask, DATA_READ, op, what)
    return struct.unpack(form, r[1]) if r[0] == 0 and len(r[1]) == struct.calcsize(form) else None


def sector(ask, a):
    """The bytes of the sector at `a`, in pieces: 0.4 s over the cable."""
    for k in range(a, a + SECTOR, READ):
        n = min(READ, a + SECTOR - k)
        r = ask(DATA_READ, struct.pack("<BIB", 0, k, n))
        if r is None or r[0] != 0 or len(r[1]) != n:
            raise Failed(f"couldn't read what is at {k:#08x}, so nothing was written there")
        yield r[1]


def blank(ask, a):
    """The sector at `a` has nothing in it. By its CRC-32 (v0.90 on); an older firmware, which refuses that, is asked for its bytes."""
    r = ask(DATA_READ, struct.pack("<BII", 1, a, SECTOR))
    if r and r[0] == 0 and len(r[1]) == 4:
        return r[1] == struct.pack("<I", zlib.crc32(bytes([0xFF]) * SECTOR))
    return all(b.count(0xFF) == len(b) for b in sector(ask, a))


def taken(ask, at, end):
    """The sectors of a place that have data in them, where nothing says that it is this firmware's."""
    return [a for a in range(at, end, SECTOR) if not blank(ask, a)]


def agreed(ask, what, full, old):
    """There is data in the sectors `full`, where `what` goes: it is erased only if `old` says so, which is given what is in each."""
    if not (old and old(what, {a: b"".join(sector(ask, a)) for a in full})):
        raise Failed(f"there is already some data at {full[0]:#08x}, and it was left as it is")


def put(ask, part, at, room, ours):
    """`part` into its area of the SPI flash, `room` bytes at `at`, through the running firmware, which erases and programs
    nothing but its own areas and reads each write back.

    The first sector says whose the area is, so it is erased last and written first: an install that stopped can be done
    again. With `ours` (it says so, or what was there may go) the whole area is erased. Without, all past the first sector is
    blank (`taken` found nothing). The first may hold anything, an erase or a write of it that stopped; and it alone is erased then: the power lost
    in the erase of a blank one would leave noise, and nothing to say whose it is."""
    def write(p, what):
        r = insist(ask, DATA_WRITE, p, what)
        if r[0] != 0:
            raise Failed(f"{what}: refused ({r[0]}) {r[1].decode(errors='replace')}")

    for a in reversed(range(at, at + (room if ours else SECTOR), SECTOR)):
        write(struct.pack("<BI", 0, a), f"erasing at {a:#08x}")
    for a in range(0, len(part), 64):
        write(struct.pack("<BI", 1, at + a) + part[a:a + 64], f"writing at {at + a:#08x}")


def fonts(ask, part, say=print, old=None):
    """The fonts put on the radio through its running firmware; True when it has good ones at the end. `old`: `agreed`.

    `ask(type, payload)` gives (status, answer), or None without one; it may send a request again, which is fine for all
    of these. The radio says at the end whether what it has there is whole and its own."""
    state = lambda: has(ask, FONTS, "<BII16s", "asking for its fonts")
    if (now := state()) is None:
        say("fonts: built into the firmware that is running" + (" (the file's aren't needed)" if part else ""))
        return True
    good, at, room, build = now
    if not part:
        say("fonts: the radio has them" if good else f"FONTS MISSING: the radio has none for this firmware, and none came with it: {PLAIN}")
        return bool(good)
    if part[8:24] != build or len(part) > room:
        raise Failed("the file's fonts are for another build than the firmware that is running")
    if good and ask(DATA_READ, struct.pack("<BIB", 0, at, PART_HEAD)) == (0, part[:PART_HEAD]):
        say("fonts: the radio has them already")
        return True
    say(f"fonts: writing {len(part)} bytes")
    ours = ask(DATA_READ, struct.pack("<BIB", 0, at, 4)) == (0, b"FNMF")
    if not ours and (full := taken(ask, at + SECTOR, at + room)):
        agreed(ask, "the letters of names and frequencies", taken(ask, at, at + SECTOR) + full, old)
        ours = True
    put(ask, part, at, room, ours)
    if not state()[0]:
        raise Failed("written, but the radio finds them damaged, or another version's")
    say("fonts: written, read back and checked by the radio")
    return True


def table(ask, at):
    """What the table of pages at `at` names, of any build of this firmware: [(address, length)], as far as it looks like one."""
    rows = []
    while len(rows) < 255:
        r = ask(DATA_READ, struct.pack("<BIB", 0, at + 16 * len(rows), 224))
        if r is None or r[0] != 0 or len(r[1]) != 224:
            break
        new = [struct.unpack_from("<8xII", r[1], 16 * k) for k in range(14)]
        rows += new
        if not all(0 < n <= 0x2000 for _, n in new):
            break
    return rows


def marked(ask, a):
    """What a further place begins with (rt880_slot.py: more_part) is at `a`."""
    head = ask(DATA_READ, struct.pack("<BIB", 0, a, 16))
    return bool(head) and head == (0, MORE + head[1][8:12] + struct.pack("<I", a))


def pages(ask, parts, say=print, old=None):
    """The pages (the screens that run from RAM, v0.89: app/src/overlay.rs), as the fonts; True when all are good at the end.
    `parts`: the file's (pages_of), the table's place first.

    Each has a check of its own, so those written before a stop already work. Every place is looked at before any is written.
    The first is ours when its table leads into it. A further one is when it says so itself, or when that table leads there:
    it is written after the table, so a stop in it leaves one of the two.

    The last further one is where v0.89 had all of its own: that version's table there is ours too, and with v0.89 running the
    first place is that one, where a later version's mark is. What v0.89 needs isn't touched before the radio finds
    everything else of this file's good: up to there going back needs none of it written."""
    state = lambda: has(ask, PAGES, "<BBIII", "asking for its pages")
    if (now := state()) is None:
        if parts:
            say("pages: all in the firmware that is running (the file's aren't needed)")
        return True
    good, count, at, room, stamp = now
    if not parts:
        say("pages: the radio has them" if good == count else f"PAGES MISSING: {count - good} of {count}, and none came with this file: some screens can't be opened")
        return good == count
    first, more = parts[0], parts[1:]
    r = insist(ask, DATA_READ, PAGES_MORE, "asking where its pages go") if more else (0, b"")
    rooms = dict(struct.iter_unpack("<II", r[1])) if r[0] == 0 and len(r[1]) % 8 == 0 else {}
    if first[:4] != struct.pack("<I", stamp) or len(first) > room or any(len(p) > rooms.get(more_at(p), 0) for p in more):
        raise Failed("the file's pages are for another build than the firmware that is running")
    n = min(16 * count, 224)
    if good == count and ask(DATA_READ, struct.pack("<BIB", 0, at, n)) == (0, first[:n]):
        say("pages: the radio has them already")
        return True
    rows = table(ask, at)
    leads = lambda rows, at, room: sum(at + 16 <= a < at + room and 0 < size <= 0x2000 for a, size in rows)  # noqa: E731
    ours = leads(rows[:n // 16], at, room) >= max(n // 32, 1) or at == V089[0] and marked(ask, at)
    full = [] if ours else taken(ask, at + SECTOR, at + room)
    places = [(first, at, room, ours or bool(full))]
    if full:
        full = taken(ask, at, at + SECTOR) + full
    for p in more:
        a, size = more_at(p), rooms[more_at(p)]
        known = marked(ask, a) or ours and leads(rows, a, size) > 0 or a == V089[0] and leads(table(ask, a)[:1], *V089) > 0
        here = [] if known else taken(ask, a, a + size)
        full += here
        places.append((p, a, size, known or bool(here)))
    if full:
        agreed(ask, "the code of its screens", full, old)
    say(f"pages: writing {sum(map(len, parts))} bytes")
    for k, place in enumerate(places):
        if k and place[1] == V089[0]:
            others = sum(not V089[0] <= a < sum(V089) for a, in struct.iter_unpack("<8xI4x", first[:16 * count]))
            if state()[0] < others:
                raise Failed("written, but the radio finds some damaged")
        put(ask, *place)
    if state()[0] != count:
        raise Failed("written, but the radio finds some damaged")
    say(f"pages: {count} written, read back and checked by the radio")
    return True


def rest(ask, data, again, say=print, old=None):
    """After an install, or alone: what goes to the SPI flash, the file's fonts and its pages. The firmware works without
    them (home, tuning, transmitting, the menus, the next install), so a fault here says that; one's doesn't stop the other."""
    img, part = split(data)
    bad = []
    try:
        if part or wants(img) is not None:  # (an image before v0.66 has its fonts built in)
            fonts(ask, part, say, old)
    except Failed as e:
        bad.append(f"its fonts aren't on the radio ({e}): {PLAIN}")
    try:
        pages(ask, pages_of(data), say, old)
    except Failed as e:
        bad.append(f"some of its screens can't be opened ({e})")
    if bad:
        raise Failed(f"the firmware is installed and works, but {'; and '.join(bad)}. Try again by themselves: {again}")


def replace(what, found, ask=input, say=print, folder="."):
    """What is already there, told to the owner: True once they said yes and a copy is saved on this PC."""
    n = len(found)
    say(f"""
The radio already has some data where this firmware keeps {what}: {n} block{"s" if n > 1 else ""} of 4 KB, the first at {min(found):#08x}.
It may be settings or records that were saved on the radio before this firmware was installed: installing doesn't clear them.
A write that was cut short can leave some too.

If you replace it, it is gone from the radio. A copy is saved on this PC first, but no tool here puts it back. This firmware's own
channels and settings are kept somewhere else and stay, and the factory calibration is never touched.
If you don't, the radio still works, without what belongs there.
""")
    try:
        if ask("Save a copy and replace it? Type yes: ").strip().lower() != "yes":
            return False
    except EOFError:
        return False
    path = os.path.abspath(os.path.join(folder, time.strftime("rt880-old-data-%Y%m%d-%H%M%S.json")))
    try:
        with open(path, "x", encoding="ascii") as f:
            json.dump({"format": "rt880-old-data", "version": 1, "blocks": [{"at": f"{a:#08x}", "data": found[a].hex()} for a in sorted(found)]}, f, indent=1)
    except OSError as e:
        raise Failed(f"the copy couldn't be saved ({e}), so nothing was replaced") from e
    say(f"copy saved: {path}")
    return True


def port_ask(link):
    """The cable's `ask`, with None for no answer."""
    def ask(ty, p):
        try:
            return link.ask(ty, p)
        except SystemExit:
            return None
    return ask


def verify(port, data):
    """The slot read back by the radio itself (DEBUG 1A, v0.46 on): its CRC-32 against the image's. Then its fonts and pages."""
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
        rest(port_ask(link), data, "this command with --fonts", old=replace)
    finally:
        link.p.serial.close()


def fonts_alone(port, data):
    from rt880_link import Link
    link = Link(port)
    try:
        if not split(data)[1]:
            raise Failed("this file has no fonts in it")
        rest(port_ask(link), data, "this command", old=replace)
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
    with open(path, "rb") as f:
        data = f.read()
    bad, kind = check(data)
    if bad:
        sys.exit(f"{path}: " + "; ".join(bad) + ". Nothing was changed.")
    print(f"{path}: {kind or 'not this firmware'}")
    if "--fonts" in sys.argv:
        try:
            return fonts_alone(port, data)
        except Failed as e:
            sys.exit(f"NOT WRITTEN: {e}")
    if not kind and "--other" not in sys.argv:
        sys.exit("It replaces this firmware: add --other if that is what you want. Nothing was changed.")
    recover, lets_go = "--recover" in sys.argv, frees_ptt(data)
    if not recover and not lets_go:
        sys.exit("This image has to go in with PTT held at power-on: add --recover. Without that the radio would start it as if PTT were "
                 "held, and may transmit, until it is switched off. Nothing was changed.")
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
        if not lets_go:
            boot.quiet()
            print("Let go of PTT as soon as it says erasing: this image starts by itself, and transmits if PTT is still held.")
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
