#!/usr/bin/env python3
"""The slot image: what the stock bootloader writes at 0x08002800, always the whole 246 KB (251,904 bytes); and after it,
in the same file, the fonts of the channel names and the large digits, which that firmware keeps on the SPI flash.

  python tools/rt880_slot.py target/radio/rt880-radio.bin dist/NAME-slot.bin target/radio/names.bin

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


def split(data):
    """(the slot's bytes, the fonts' part or nothing)."""
    return data[:SLOT], data[SLOT:]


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
    part, build = data[SLOT:], wants(data)
    if part:
        bad += [p for p in [part_problem(part, build)] if p]
        kind += ", with its fonts"
    elif build is not None:
        kind += f", WITHOUT its fonts: {PLAIN} unless the radio has them already"
    return bad, kind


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
    if len(sys.argv) not in (3, 4):
        sys.exit(__doc__)
    raw = open(sys.argv[1], "rb").read()
    part = open(sys.argv[3], "rb").read() if len(sys.argv) == 4 else b""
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
    bad, kind = check(img)
    if bad:
        sys.exit("; ".join(bad))
    open(sys.argv[2], "wb").write(img)
    print(f"slot image: {sys.argv[2]}: {kind}, sha256 {hashlib.sha256(img).hexdigest()}")


if __name__ == "__main__":
    main()
