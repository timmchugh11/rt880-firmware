#!/usr/bin/env python3
"""The boot picture (v0.107; app/src/bootpic.rs): makes one of an image, and sends it to the radio. Shown at the start with Boot screen
(MENU 0 7 3 3) at Picture, for Picture time (0 7 3 4).

  python tools/rt880_picture.py IMAGE --preview OUT.png          # how it will look; no radio needed
  python tools/rt880_picture.py IMAGE --save OUT.bin             # the picture as the radio keeps it
  python tools/rt880_picture.py IMAGE --to PORT                  # sent over the cable (tcp:HOST:PORT: the simulator's)
  python tools/rt880_picture.py --read OUT.png --to PORT         # what is stored, as an image (or .bin)
  python tools/rt880_picture.py --remove --to PORT

An image fills the screen, 240 x 320, its middle kept; one of just that size is taken pixel for pixel. --crop X,Y,ZOOM keeps another part: the middle of what is shown, 0 to 1 across
and down, and how much closer than filling (1 or more), as Console has them.

Where the picture goes the original firmware has some of its voice prompts. What is there and isn't a picture is replaced only once you say yes, or
with --replace; a copy is saved on this PC first, and rt880_flash.py --voice puts it back. A transfer that is cut leaves no picture, never half of one: send it again.

An image needs Pillow (pip install pillow); a .bin doesn't.
"""
import argparse
import os
import struct
import sys
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_flash import DATA_READ, DATA_WRITE, READ, SECTOR, Failed, agreed, has, insist, port_ask, replace, taken  # noqa: E402

W, H = 240, 320
ASK = b"\x83"  # DATA_READ's own op here: whether a good picture is stored, its place and its room
MAGIC = b"FPIC"
BODY = struct.pack("<BBHHH", 1, 0, W, H, 0)
HEAD = 32
SIZE = HEAD + len(BODY) + 2 * W * H
CRC_MAX = 0x20000


def made(rows):
    """The picture as the radio keeps it (ferrite_core::bootpic): the part's header, the body's head, the rows."""
    if len(rows) != 2 * W * H:
        raise ValueError(f"a picture is {2 * W * H} bytes, not {len(rows)}")
    body = BODY + rows
    return MAGIC + struct.pack("<HH16xII", 1, 0, len(body), zlib.crc32(body)) + body


def wrong(v):
    """Why these bytes are no picture for this screen; None when they are one."""
    if len(v) < SIZE or v[:4] != MAGIC or v[4:6] != b"\1\0" or any(v[8:24]) or v[24:28] != struct.pack("<I", SIZE - HEAD) or v[HEAD:HEAD + 8] != BODY:
        return "not a boot picture of 240 x 320"
    return None if v[28:32] == struct.pack("<I", zlib.crc32(v[HEAD:SIZE])) else "damaged: its check doesn't match"


def crop(w, h, x=0.5, y=0.5, zoom=1.0):
    """The part of a w x h image shown: (left, top, right, bottom)."""
    k = min(w / W, h / H) / max(1.0, zoom)
    cw, ch = W * k, H * k
    left, top = min(max(x * w - cw / 2, 0), w - cw), min(max(y * h - ch / 2, 0), h - ch)
    return left, top, left + cw, top + ch


def rows_of(path, *part):
    """An image file's rows in RGB565, low byte first."""
    from PIL import Image, ImageOps
    with Image.open(path) as im:
        im = ImageOps.exif_transpose(im).convert("RGBA")
    im = Image.alpha_composite(Image.new("RGBA", im.size, (0, 0, 0, 255)), im).convert("RGB")
    if (box := crop(*im.size, *part)) != (0, 0, *im.size) or im.size != (W, H):  # (one of 240 x 320 as it is)
        im = im.resize((W, H), Image.LANCZOS, box=box)
    out = bytearray()
    d = im.tobytes()
    for r, g, b in zip(d[::3], d[1::3], d[2::3]):
        out += struct.pack("<H", (r * 31 + 127) // 255 << 11 | (g * 63 + 127) // 255 << 5 | (b * 31 + 127) // 255)
    return bytes(out)


def image_of(v):
    """The picture as the screen shows it."""
    from PIL import Image
    px = struct.unpack(f"<{W * H}H", v[HEAD + 8:SIZE])
    return Image.frombytes("RGB", (W, H), bytes(c for p in px for c in ((p >> 11) * 255 // 31, (p >> 5 & 63) * 255 // 63, (p & 31) * 255 // 31)))


def state(ask):
    """(a good one is stored, its place)."""
    r = has(ask, ASK, "<BII", "asking for its boot picture")
    if r is None:
        raise Failed("the firmware that is running has no boot picture (v0.107 has). Nothing was changed")
    good, at, room = r
    if at % SECTOR or room < SIZE or at + room > 0x3FF000:
        raise Failed(f"the radio's place for it isn't one ({at:#x}, {room} bytes). Nothing was changed")
    return bool(good), at, room


def read(ask, at, n, what):
    r = insist(ask, DATA_READ, struct.pack("<BIB", 0, at, n), what)
    if r[0] != 0 or len(r[1]) != n:
        raise Failed(f"{what}: refused ({r[0]})")
    return r[1]


def write(ask, p, what):
    r = insist(ask, DATA_WRITE, p, what)
    if r[0] != 0:
        raise Failed(f"{what}: refused ({r[0]}) {r[1].decode(errors='replace')}")


def erase(ask, at, room):
    """All of it, the header's sector first: from then on there is no picture."""
    for a in range(at, at + room, SECTOR):
        write(ask, struct.pack("<BI", 0, a), f"erasing at {a:#08x}")


def program(ask, at, d, step=lambda n: None):
    k = 0
    while k < len(d):
        n = min(64 - (at + k) % 64, len(d) - k)
        write(ask, struct.pack("<BI", 1, at + k) + d[k:k + n], f"writing at {at + k:#08x}")
        k += n
        step(k)


def send(ask, v, say=print, old=None):
    """The picture `v` onto the radio through its running firmware: the body, read back by its CRC, then the header, so a transfer cut anywhere
    leaves none. `old`: asked before anything that isn't a picture is erased (rt880_flash.agreed)."""
    if why := wrong(v):
        raise Failed(f"{why}. Nothing was changed")
    good, at, room = state(ask)
    head = read(ask, at, HEAD, "reading what is there")
    if good and head == v[:HEAD]:
        say("the radio has this picture already")
        return
    if head[:4] != MAGIC and (full := taken(ask, at, at + room)):
        agreed(ask, "its boot picture (the original firmware has some of its voice prompts there)", full, old)
    say("erasing")
    erase(ask, at, room)
    say(f"writing {SIZE} bytes")
    told = [0]

    def step(n):
        if n * 10 // (SIZE - HEAD) > told[0]:
            told[0] = n * 10 // (SIZE - HEAD)
            say(f"  {told[0] * 10} %")
    program(ask, at + HEAD, v[HEAD:SIZE], step)
    for k in range(HEAD, SIZE, CRC_MAX):
        n = min(CRC_MAX, SIZE - k)
        r = insist(ask, DATA_READ, struct.pack("<BII", 1, at + k, n), "checking it")
        if r != (0, struct.pack("<I", zlib.crc32(v[k:k + n]))):
            raise Failed("written, but it doesn't read back right, so the radio has no picture now. Send it again")
    program(ask, at, v[:HEAD])
    if not state(ask)[0]:
        write(ask, struct.pack("<BI", 0, at), "taking it away")
        raise Failed("written, but the radio finds it damaged, so it has no picture now. Send it again")
    say("the picture is on the radio, read back and checked. To see it at the start: MENU 0 7 3 3, Picture")


def remove(ask, say=print):
    _, at, room = state(ask)
    if read(ask, at, 4, "reading what is there") != MAGIC:
        say("no picture is stored. Nothing was changed")
        return
    erase(ask, at, room)
    say("the picture is gone; the radio starts with its logo")


def stored(ask, say=print):
    """What is stored, read back and checked."""
    good, at, _ = state(ask)
    if not good:
        raise Failed("the radio has no picture, or a damaged one")
    v = b""
    while len(v) < SIZE:
        v += read(ask, at + len(v), min(READ, SIZE - len(v)), "reading the picture")
    if why := wrong(v):
        raise Failed(f"what was read is {why}")
    say(f"read {len(v)} bytes")
    return v


def opened(to):
    """`ask` for this radio, and how to let it go."""
    from rt880_link import Link
    link = Link(to)
    return port_ask(link), (link.p.serial or link.p.s).close


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("image", nargs="?")
    p.add_argument("--crop", default="0.5,0.5,1", metavar="X,Y,ZOOM")
    p.add_argument("--preview", metavar="PNG")
    p.add_argument("--save", metavar="BIN")
    p.add_argument("--to", metavar="PORT")
    p.add_argument("--read", metavar="OUT")
    p.add_argument("--remove", action="store_true")
    p.add_argument("--replace", action="store_true")
    a = p.parse_args(argv)
    if (a.image is not None) + a.remove + (a.read is not None) != 1:
        p.error("an image, --read or --remove: one of them")
    if not a.to and (a.remove or a.read):
        p.error("which radio? --to")
    if a.image and not (a.to or a.preview or a.save):
        p.error("--preview, --save or --to")
    v = None
    if a.image:
        with open(a.image, "rb") as f:
            v = f.read()
        if v[:4] == MAGIC:
            if why := wrong(v):
                sys.exit(f"{a.image}: {why}")
            v = v[:SIZE]
        else:
            try:
                part = [float(x) for x in a.crop.split(",")]
                assert len(part) == 3 and 0 <= part[0] <= 1 and 0 <= part[1] <= 1 and part[2] >= 1
            except (ValueError, AssertionError):
                p.error("--crop X,Y,ZOOM: 0 to 1, 0 to 1, and 1 or more")
            v = made(rows_of(a.image, *part))
        if a.preview:
            image_of(v).save(a.preview)
            print(f"preview: {a.preview}")
        if a.save:
            with open(a.save, "xb") as f:
                f.write(v)
            print(f"saved: {a.save}")
    if not a.to:
        return
    ask, close = opened(a.to)
    try:
        if a.remove:
            remove(ask)
        elif a.read:
            v = stored(ask)
            if a.read.endswith(".bin"):
                with open(a.read, "xb") as f:
                    f.write(v)
            else:
                image_of(v).save(a.read)
            print(f"saved: {a.read}")
        else:
            send(ask, v, old=(lambda what, found: replace(what, found, ask=lambda _: "yes")) if a.replace else replace)
    except Failed as e:
        sys.exit(f"NOT DONE: {e}")
    finally:
        close()


if __name__ == "__main__":
    main()
