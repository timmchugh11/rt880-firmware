#!/usr/bin/env python3
"""Installs a slot image over the cable through the RT-880's stock bootloader.

  python tools/rt880_flash.py PORT IMAGE-slot.bin              # this firmware running: REBOOT, no PTT
  python tools/rt880_flash.py PORT IMAGE-slot.bin --recover    # any state: switch off, hold PTT, switch on
  ... --recover --other                                        # an image that isn't this firmware (Radtel's own, say)
  python tools/rt880_flash.py PORT IMAGE-slot.bin --fonts      # its fonts and pages alone, the firmware left as it is
  python tools/rt880_flash.py PORT COPY.json --voice           # before going back to the original firmware: its voice prompts put back,
                                                               # from the copy an install saved, or from a full backup (.880spi)

An image that isn't this firmware goes in with PTT held at power-on, never after a REBOOT: that leaves PTT reading pressed until the
radio is switched off, and this firmware alone puts that right when it starts. Another would start as if PTT were held, and may transmit.

Where the fonts and the pages go there may already be some data; from v0.106 on that is the original firmware's voice prompts. Then it says
so and asks: with "yes" it saves a copy on this PC and replaces it. With anything else it stays: a firmware that needs that place isn't
installed when the one that is running can be asked first, else what belongs there is missing. --voice puts the prompts back, from that copy
or from a full backup of the SPI flash (4 MB); this firmware then works without its fonts and some of its screens, until it is installed again.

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
from rt880_slot import BASE, MORE, PART_HEAD, PLAIN, SLOT, V089, V090, V106, V106_FONTS, check, frees_ptt, home, more_at, pages_of, split, wants  # noqa: E402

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
PAGES_MORE = b"\x82"  # where those go that don't fit in the first place (v0.90 to v0.105)
SECTOR = 4096
VOICE = range(0x352000, 0x3DD000)  # the original firmware's voice prompts
PICTURE_END = 0x3D1000  # after the pages, the fonts and the boot picture: from here on they are always there
READ = 232  # the most bytes a DATA_READ answers
POWER = "Switch the radio OFF, then hold PTT, switch it on, and run this again with --recover."


class Failed(Exception):
    pass


class Unread(Failed):
    """What is there couldn't be read."""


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
            raise Unread(f"couldn't read what is at {k:#08x}, so nothing was written there")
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


def agreed(ask, what, full, old, also=()):
    """There is data in the sectors `full`, where `what` goes: it is erased only if `old` says so, which is given what is in each, and in
    `also`, for its copy."""
    if not (old and old(what, {a: b"".join(sector(ask, a)) for a in (*full, *also)})):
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


class Block:
    """Where v0.106 on keeps its pages and then its fonts: one block, most of it in the original firmware's voice prompts. Whether all of
    it may be erased is one question for both, looked into and asked once. `old`: `agreed`."""

    def __init__(self, old=None, say=lambda s: None):
        self.old, self.say, self.said = old, say, None

    def ours(self, ask):
        """All of it may be erased; False: all but its two first sectors is blank already."""
        if self.said is None:
            try:
                self.said = self.look(ask)
            except Unread:
                raise
            except Failed as e:
                self.said = e
        if isinstance(self.said, Failed):
            raise self.said
        return self.said

    def look(self, ask):
        if block_marked(ask):
            return True
        (at, room), (to, more) = V106, V106_FONTS
        # its first 60 KB were the second place of v0.90 to v0.105, whose table is somewhere else
        rows = table(ask, V090[0][0])
        end = sum(V090[1]) if marked(ask, V090[1][0]) or leads(rows, *V090[0]) and leads(rows, *V090[1]) else at + SECTOR
        if full := taken(ask, end, at + room) + taken(ask, to + SECTOR, to + more):
            # the copy has all of the voice prompts: a boot picture, whoever sends it, goes over more of them
            also = range(to + more, VOICE.stop, SECTOR) if any(a in VOICE for a in full) else ()
            if self.old:
                self.say(f"there is some data where its screens and letters go: reading it ({(len(full) + len(also)) * 4} KB, about {(len(full) + len(also)) // 2} s)")
            firsts = [k for k in (at, to) if (k == to or end == at + SECTOR) and not blank(ask, k)]
            agreed(ask, "the code of its screens and the letters of names and frequencies", sorted(firsts + full), self.old, also)
        return bool(full) or end > at + SECTOR


def leads(rows, at, room):
    """How many of a table's pages are in this place."""
    return sum(at + 16 <= a < at + room and 0 < size <= 0x2000 for a, size in rows)


def block_marked(ask):
    """The block says that it is this firmware's: its fonts' header, which goes in first and only once all of the block may go, or its
    pages' table. (Going back to v0.105 writes over that table and leaves the fonts.)"""
    return ask(DATA_READ, struct.pack("<BIB", 0, V106_FONTS[0], 4)) == (0, b"FNMF") or leads(table(ask, V106[0])[:14], *V106) >= 7


def fonts(ask, part, say=print, old=None, block=None):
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
    if not ours and at == V106_FONTS[0]:
        ours = (block or Block(old)).ours(ask)
    elif not ours and (full := taken(ask, at + SECTOR, at + room)):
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


def pages(ask, parts, say=print, old=None, block=None):
    """The pages (the screens that run from RAM, v0.89: app/src/overlay.rs), as the fonts; True when all are good at the end.
    `parts`: the file's (pages_of), the table's place first.

    Each has a check of its own, so those written before a stop already work. From v0.106 on they have one place ([Block]). v0.90 to
    v0.105 have three, looked at before any is written. The first is ours when its table leads into it. A further one is when it says so itself, or when that table leads there:
    it is written after the table, so a stop in it leaves one of the two. Or v0.106's pages are there ([block_marked]).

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
    if at == V106[0]:
        ours = (block or Block(old)).ours(ask)
        say(f"pages: writing {len(first)} bytes")
        put(ask, first, at, room, ours)
        return written(state, say)
    rows = table(ask, at)
    ours = leads(rows[:n // 16], at, room) >= max(n // 32, 1) or at == V089[0] and marked(ask, at)
    full = [] if ours else taken(ask, at + SECTOR, at + room)
    places = [(first, at, room, ours or bool(full))]
    if full:
        full = taken(ask, at, at + SECTOR) + full
    for p in more:
        a, size = more_at(p), rooms[more_at(p)]
        known = marked(ask, a) or ours and leads(rows, a, size) > 0 or a == V089[0] and leads(table(ask, a)[:1], *V089) > 0 or a == V106[0] and block_marked(ask)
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
    return written(state, say)


def written(state, say):
    good, count, *_ = state()
    if good != count:
        raise Failed("written, but the radio finds some damaged")
    say(f"pages: {count} written, read back and checked by the radio")
    return True


def first_look(ask, data, block, say=print):
    """Before an install, through the firmware that is running: a file whose pages go to v0.106's block needs that, so its owner is asked
    while nothing has been changed. One that can't be read now is looked at after the install."""
    if (parts := pages_of(data)) and home(parts[0], parts[1:]) == V106:
        try:
            block.ours(ask)
        except Unread:
            say("what is where its screens go can't be read now: that is looked at after the install")


def rest(ask, data, again, say=print, old=None, block=None):
    """After an install, or alone: what goes to the SPI flash, the file's fonts and its pages. The firmware works without
    them (home, tuning, transmitting, the menus, the next install), so a fault here says that; one's doesn't stop the other.
    `block`: what [first_look] found."""
    img, part = split(data)
    block = block or Block(old)
    bad = []
    try:
        if part or wants(img) is not None:  # (an image before v0.66 has its fonts built in)
            fonts(ask, part, say, old, block)
    except Failed as e:
        bad.append(f"its fonts aren't on the radio ({e}): {PLAIN}")
    try:
        pages(ask, pages_of(data), say, old, block)
    except Failed as e:
        bad.append(f"some of its screens can't be opened ({e})")
    if bad:
        raise Failed(f"the firmware is installed and works, but {'; and '.join(bad)}. Try again by themselves: {again}")


def copied(data):
    """{address: its 4 KB} of the copy that [replace] saved, or Console, which saves all of the voice prompts."""
    try:
        j = json.loads(data)
        there = {int(b["at"], 16): bytes.fromhex(b["data"]) for b in j["blocks"]}
        good = (j["format"], j["version"]) == ("rt880-old-data", 1) and there and all(0 <= a < 4 << 20 and a % SECTOR == 0 and len(d) == SECTOR for a, d in there.items())
    except (ValueError, KeyError, TypeError):
        good = False
    if not good:
        raise Failed("this isn't a copy that an install saved, or it is damaged. Nothing was changed")
    return there


def voice(ask, data, say=print):
    """The original firmware's voice prompts put back, where this firmware's pages, fonts and boot picture are (v0.106 on). `data`: the copy
    an install saved ([copied]), or a full backup. What it has where this firmware never writes, the prompts from [PICTURE_END] on, has to be
    on the radio as it is: else it is another radio's. The table of pages goes first of all, so that nothing says any more that the block is
    this firmware's; stopped, it can be done again."""
    same = lambda a, d: insist(ask, DATA_READ, struct.pack("<BII", 1, a, len(d)), f"reading at {a:#08x}") == (0, struct.pack("<I", zlib.crc32(d)))  # noqa: E731
    copy = data[:1] == b"{"
    if copy:
        there = copied(data)
    elif len(data) != 4 << 20 or not data[VOICE.start:VOICE.stop].strip(b"\xff"):
        raise Failed("this is neither a copy that an install saved nor a full backup of the SPI flash (4 MB) with voice prompts in it. Nothing was changed")
    else:
        there = {a: data[a:a + SECTOR] for a in range(VOICE.start, VOICE.stop, SECTOR)}
    r = has(ask, FONTS, "<BII16s", "asking where its fonts are")
    if r is None or r[1] != V106_FONTS[0]:
        raise Failed("the firmware that is running is from before v0.106 and doesn't write there. Install a newer one first. Nothing was changed")
    todo = [a for a in sorted(there) if not same(a, there[a])]
    if out := [a for a in todo if not V106[0] <= a < PICTURE_END]:
        raise Failed(f"it differs from the radio at {out[0]:#08x}, where this firmware never writes: it isn't a copy of this radio's. Nothing was changed")
    if not todo:
        say("all of it is there already")
        return
    say(f"writing back what was there: {len(todo) * 4} KB")
    if min(there) < sum(V106_FONTS) and V106[0] not in there and not blank(ask, V106[0]):
        put(ask, b"", V106[0], SECTOR, True)
    for a in todo:
        put(ask, there[a], a, SECTOR, True)
    if any(not same(a, there[a]) for a in there):
        raise Failed("written, but the radio reads something else there. Do it again")
    say("it is there again. " + ("Was more than one copy saved (an install done again, a boot picture)? Do this with each, the oldest last. " if copy else "")
        + "Then the original firmware, with PTT held at power-on (--recover --other)")


def replace(what, found, ask=input, say=print, folder="."):
    """What is already there, told to the owner: True once they said yes and a copy is saved on this PC."""
    n = len(found)
    it = """It may be settings or records that were saved on the radio before this firmware was installed: installing doesn't clear them.
A write that was cut short can leave some too."""
    if any(a in VOICE for a in found):
        it = """It is where the radio's original firmware keeps its voice prompts. This firmware doesn't use them. Should you go back to the original one,
its voice says nothing, or noise, until they are put back (--voice), from the copy this saves or a full backup of the SPI flash."""
        if all(a in found for a in range(VOICE.start, VOICE.stop, SECTOR)):
            it += "\nThe copy has all of them: a boot picture of your own would go over some more."
    back = ": keep it, this tool can put it back (--voice)" if all(V106[0] <= a < VOICE.stop for a in found) else ", but no tool here puts that back"
    say(f"""
The radio already has some data where this firmware keeps {what}: {n} block{"s" if n > 1 else ""} of 4 KB, the first at {min(found):#08x}.
{it}

If you replace it, it is gone from the radio. A copy is saved on this PC first{back}. This firmware's own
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


def verify(port, data, block):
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
        rest(port_ask(link), data, "this command with --fonts", block=block)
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


def reboot(port, data, block):
    from rt880_link import Link
    link = Link(port)
    try:
        first_look(port_ask(link), data, block)
    except Failed as e:
        link.p.serial.close()
        sys.exit(f"{e}. This version needs that place, so nothing was changed.")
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
    if len(args) != 2 or set(a for a in sys.argv[1:] if a.startswith("--")) - {"--recover", "--other", "--fonts", "--voice"}:
        sys.exit(__doc__)
    port, path = args
    with open(path, "rb") as f:
        data = f.read()
    if "--voice" in sys.argv:
        from rt880_link import Link
        link = Link(port)
        try:
            return voice(port_ask(link), data)
        except Failed as e:
            sys.exit(f"NOT DONE: {e}")
        finally:
            link.p.serial.close()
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
    recover, lets_go, block = "--recover" in sys.argv, frees_ptt(data), Block(replace, print)
    if not recover and not lets_go:
        sys.exit("This image has to go in with PTT held at power-on: add --recover. Without that the radio would start it as if PTT were "
                 "held, and may transmit, until it is switched off. Nothing was changed.")
    if recover:
        if (parts := pages_of(data)) and home(parts[0], parts[1:]) == V106:
            print("Its screens go where the original firmware keeps its voice prompts. Once it runs you are asked about those, and a copy is saved here first.")
        # with PTT held any radio with this bootloader takes any image: nothing but this question stands in the way
        if kind and input("Is this a Radtel RT-880 WITHOUT GPS (not an RT-880G, nor another model)? Type yes: ").strip().lower() != "yes":
            sys.exit("Nothing was changed.")
        print("Switch the radio off, hold PTT and switch it on (let go once it says erasing).")
    else:
        reboot(port, data, block)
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
            verify(port, data, block)
        except Failed as e:
            sys.exit(f"NOT RIGHT: {e}")
        except SystemExit as e:
            sys.exit(f"installed, but not verified: the new firmware didn't answer ({e})")


if __name__ == "__main__":
    main()
