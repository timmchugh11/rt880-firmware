#!/usr/bin/env python3
"""The slot image: what the stock bootloader writes at 0x08002800, always the whole 246 KB (251,904 bytes); and after it,
in the same file, what that firmware keeps on the SPI flash: the fonts of the channel names and the large digits, and its
pages, the screens that run from RAM.

  python tools/rt880_slot.py target/radio/rt880-radio.bin dist/NAME-slot.bin target/radio/names.bin target/radio/pages.bin

Makes one from the radio build's raw binary (tools/build.py runs this): checked (stack top 0x2000B000, reset vector a
Thumb address inside the image), padded with 0xFF, and closed with a 32-byte trailer in the slot's last bytes:

  "RT880SLT", the base address, the raw length, the CRC-32 of everything before the trailer (three u32, little
  endian), the version as 12 bytes of text.

So a file cut short, damaged, or linked for another address is caught before anything is erased. `check` is what
tools/rt880_flash.py asks of a file; images without a trailer (nicFW, stock, this firmware before v0.46) pass on
their vectors alone and are named as what they are.

The fonts are Ferrite's part (crates/ferrite-core/src/part.rs; `rt880-sim fonts FILE` writes it): "FNMF", the format
(u16, 1), two bytes unused, the build it is for (16 bytes, 0-filled), the length and the CRC-32 of what follows (u32),
then the pixels. The image says which build it wants: "RT880FNT" and 16 bytes of it (app/src/fonts.rs). An image
without that has its fonts built in (v0.65 and before). The bootloader is sent the first 251,904 bytes; the firmware
takes the fonts itself once it runs. A file may have no fonts: the firmware works, its names and frequencies in a plain
font. v0.67 to v0.69's part has the names alone; they come first in this one too, so those take it.

The pages (v0.89: app/src/overlay.rs, tools/pages.py) come after the fonts: "RT880PGS", their length and their CRC-32 (u32),
then what goes to the SPI flash. That starts with an entry of 16 bytes for each: the image's CRC-32 as in its trailer, the
page's own, where it goes, its length. The firmware takes them itself too; without them those screens can't be opened.

All of them are in one place since v0.106 (app/src/flashmap.rs). In v0.90 to v0.105's files those that didn't fit in the table's place
(136 KB) follow for a further one, and then for the last: "RT880PG2", the image's CRC-32, where they go, their length and their CRC-32
(u32 each), then they. All of that is written there, so the head says whose the place is. Where the first page is says which it is
(home). A tool that doesn't know a file's places says that its pages are cut short, before anything is changed.
"""
import hashlib
import re
import struct
import sys
import zlib

BASE = 0x08002800
SLOT = 246 * 1024
MAGIC = b"RT880SLT"
TRAILER = 32
MARK = b"rt880-radio v"
WANTS = b"RT880FNT"
PART = b"FNMF\x01\0"
PART_HEAD = 32
PART_ROOM = 0x8000
PLAIN = "names and frequencies will be in a plain font"
PAGES = b"RT880PGS"
MORE = b"RT880PG2"
MORE_HEAD = 24
# where the pages go, and how much is kept for them. From v0.106 on: one place, and the fonts right after it (app/src/flashmap.rs;
# tools/pages.py checks that they are the same)
V106, V106_FONTS = (0x343000, 0x60000), (0x3A3000, 0x8000)
# v0.90 to v0.105: the table's place, then the further ones. The last is where v0.89 had its own, table and all
V090 = ((0x3DD000, 0x22000), (0x343000, 0xF000), (0x0C6000, 0xC000))
V089 = V090[2]


def split(data):
    """(the slot's bytes, the fonts' part or nothing)."""
    f = data[SLOT:]
    i = f.find(PAGES)
    return data[:SLOT], f if i < 0 else f[:i]


def framed(parts):
    """The pages' parts as a file has them: the table's place, then the further ones' (more_part)."""
    return PAGES + struct.pack("<II", len(parts[0]), zlib.crc32(parts[0])) + b"".join(parts)


def more_part(build, at, body):
    """A further place's part: its head, and the pages in it. `build`: the image's CRC-32."""
    return MORE + struct.pack("<4I", build, at, len(body), zlib.crc32(body)) + body


def pages_of(data):
    """The pages' parts of a file: the table's, its frame off, then the further places', their heads on (more_at); none without
    them. What follows and isn't one, or is cut short, comes last as it is."""
    i = data.find(PAGES, SLOT)
    if i < 0:
        return []
    n, = struct.unpack_from("<I", data.ljust(i + 16, b"\0"), i + 8)
    parts, rest = [data[i + 16:i + 16 + n]], data[i + 16 + n:]
    while rest:
        n = MORE_HEAD + struct.unpack_from("<I", rest, 16)[0] if rest[:8] == MORE and len(rest) >= MORE_HEAD else len(rest)
        parts, rest = parts + [rest[:n]], rest[n:]
    return parts


def more_at(part):
    """Where a further place's part goes."""
    return struct.unpack_from("<I", part, 12)[0]


def home(first, more):
    """The place of a file's table: where its first page is (v0.90 to v0.105 may have had that in a further place)."""
    to = struct.unpack_from("<I", first, 8)[0] if len(first) >= 16 and not more else 0
    return next(((at, room) for at, room in (V106, V089) if at <= to < at + room), V090[0])


def pages_problem(data):
    """Why a file's pages can't go with its image, or None (also without any)."""
    i = data.find(PAGES, SLOT)
    if i < 0:
        return None
    n, crc = struct.unpack_from("<II", data.ljust(i + 16, b"\0"), i + 8)
    (first, *more), build = pages_of(data), data[SLOT - 16:SLOT - 12]
    at, room = home(first, more)
    if len(first) != n or not 16 <= n <= room:
        return f"its pages are {len(first)} bytes, not {n}: cut short"
    for p in more:
        if p[:8] != MORE or len(p) < MORE_HEAD or len(p) != MORE_HEAD + struct.unpack_from("<I", p, 16)[0]:
            return "its pages are cut short, or something else follows them"
    # each place once, in their order: the last is written last
    to = [more_at(p) for p in more]
    if to != [a for a, _ in V090[1:] if a in to] or any(len(p) > dict(V090)[more_at(p)] for p in more):
        return "some of its pages go to a place this tool doesn't know: it needs the tools of its own version"
    if zlib.crc32(first) != crc or any(zlib.crc32(p[MORE_HEAD:]) != struct.unpack_from("<I", p, 20)[0] for p in more):
        return "its pages are damaged"
    if any(b != build for b in [first[:4], *(p[8:12] for p in more)]):
        return "its pages are for another build"
    # every page the table names is in the file, whole; the table ends where the first of them begins
    k, end, parts = 0, len(first), {at: first, **{more_at(p): p for p in more}}
    while k + 16 <= end:
        st, crc, a, n = struct.unpack_from("<4I", first, k)
        page = next((p[a - s:a - s + n] for s, p in parts.items() if s <= a and a + n <= s + len(p)), b"")
        if struct.pack("<I", st) != build or not page or zlib.crc32(page) != crc:
            return "its pages and their table don't belong together"
        k, end = k + 16, min(end, a - at) if at <= a < at + room else end
    return None


def wants(img):
    """The build an image's fonts must be for (16 bytes), or None: they are built in, or it isn't this firmware."""
    i = img[:SLOT].find(WANTS)
    return img[i + 8:i + 24] if i >= 0 else None


def part_problem(part, build):
    """Why these bytes aren't the fonts for `build`, or None."""
    if len(part) < PART_HEAD or part[:6] != PART:
        return "what follows the slot image isn't its fonts"
    n, crc = struct.unpack_from("<II", part, 24)
    if len(part) != PART_HEAD + n or not 0 < n <= PART_ROOM - PART_HEAD:
        return f"its fonts are {len(part) - PART_HEAD} bytes, not {n}: cut short"
    if zlib.crc32(part[PART_HEAD:]) != crc:
        return "its fonts are damaged"
    if part[8:24] != build:
        return "its fonts are for another build"
    return None


def version_of(img):
    m = re.search(rb"rt880-radio v([0-9][0-9.]*[0-9])", img)
    return m.group(1).decode() if m else None


def trailer(body, raw_len, version):
    return MAGIC + struct.pack("<III", BASE, raw_len, zlib.crc32(body)) + version.encode()[:12].ljust(12, b"\0")


def check(data):
    """(problems, what it is): no problems, and it can be sent."""
    bad, kind = check_slot(data[:SLOT])
    part, build = split(data)[1], wants(data)
    bad += [p for p in [pages_problem(data)] if p]
    if part:
        bad += [p for p in [part_problem(part, build)] if p]
        kind += ", with its fonts"
        if PAGES in data[SLOT:]:
            kind += " and pages"
    elif build is not None:
        kind += f", WITHOUT its fonts: {PLAIN} unless the radio has them already"
    return bad, kind


def frees_ptt(data):
    """This firmware from v0.46 on (it has the trailer): started by the bootloader after a REBOOT, it finds PTT locked as pressed
    and restarts once, which frees it. No other image does."""
    return data[SLOT - TRAILER:SLOT - TRAILER + len(MAGIC)] == MAGIC


def check_slot(img):
    if len(img) < 8:
        return [f"only {len(img)} bytes"], ""
    bad = []
    if len(img) != SLOT:
        bad.append(f"{len(img)} bytes, not the slot's {SLOT}: cut short, or not a slot image")
    sp, reset = struct.unpack_from("<II", img, 0)
    # the bootloader starts an image only when its stack top is in 0x20000000-0x2000BFFF
    if not 0x20000000 < sp < 0x2000C000 or sp % 4:
        bad.append(f"stack top {sp:#010x}: the bootloader wouldn't start it")
    if not (reset & 1 and BASE <= reset & ~1 < BASE + SLOT):
        bad.append(f"reset vector {reset:#010x}: not a Thumb address in the slot")
    elif reset - 1 - BASE + 2 <= len(img) and img[reset - 1 - BASE:reset + 1 - BASE] == b"\xff\xff":
        bad.append(f"nothing at its reset vector {reset:#010x}: linked for another address?")
    ver = version_of(img)
    t = img[-TRAILER:]
    if t[:8] == MAGIC:
        base, raw, crc = struct.unpack_from("<III", t, 8)
        if base != BASE:
            bad.append(f"made for {base:#010x}, not {BASE:#010x}")
        if raw > SLOT - TRAILER or zlib.crc32(img[:-TRAILER]) != crc:
            bad.append("its checksum doesn't match: the file is damaged")
        return bad, f"this firmware, v{ver}, checksum good" if not bad else f"this firmware, v{ver}"
    if ver:
        major, minor = (int(x) for x in (ver.split(".") + ["0"])[:2])
        if (major, minor) >= (0, 46):
            bad.append("this firmware without its trailer: cut short or damaged")
        return bad, f"this firmware, v{ver} (before v0.46: no checksum in it)"
    return bad, ""


def main():
    if len(sys.argv) not in (3, 4, 5):
        sys.exit(__doc__)
    raw = open(sys.argv[1], "rb").read()
    part = open(sys.argv[3], "rb").read() if len(sys.argv) > 3 else b""
    pages = open(sys.argv[4], "rb").read() if len(sys.argv) > 4 else b""
    sp, reset = struct.unpack_from("<II", raw, 0)
    print(f"raw image: {len(raw)} bytes of {SLOT} ({len(raw) * 100 // SLOT}%)")
    print(f"initial SP {sp:#010x}, reset {reset:#010x}")
    if len(raw) > SLOT - TRAILER:
        sys.exit("too big for the slot")
    if sp != 0x2000B000:
        sys.exit("the stack top isn't 0x2000B000 (memory.x)")
    if not (reset & 1 and BASE <= reset < BASE + len(raw)):
        sys.exit("the reset handler isn't a Thumb address inside the image")
    ver = version_of(raw)
    if not ver:
        sys.exit("no 'rt880-radio vX' in it: not this firmware's build")
    body = raw + b"\xff" * (SLOT - TRAILER - len(raw))
    img = body + trailer(body, len(raw), ver) + part
    if part:
        print(f"fonts: {len(part)} bytes, for build {part[8:24].rstrip(bytes(1)).decode()}")
    img += pages  # (framed by tools/pages.py)
    for k, p in enumerate(pages_of(img)):
        print(f"pages: {len(p)} bytes" + (f" more at {more_at(p):#08x}" if k else ""))
    bad, kind = check(img)
    if bad:
        sys.exit("; ".join(bad))
    open(sys.argv[2], "wb").write(img)
    print(f"slot image: {sys.argv[2]}: {kind}, sha256 {hashlib.sha256(img).hexdigest()}")


if __name__ == "__main__":
    main()
