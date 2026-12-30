#!/usr/bin/env python3
"""tools/rt880_picture.py against a made-up radio, its transfer cut at every step. No radio, no port.

  python tools/test_picture.py
"""
import io
import json
import os
import struct
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from unittest import mock
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rt880_flash  # noqa: E402
import rt880_picture as P  # noqa: E402
from rt880_flash import Failed  # noqa: E402

AT, ROOM, SECTOR = 0x3AB000, 0x26000, 4096
QUIET = lambda *_: None  # noqa: E731


def picture(k=1):
    return P.made(b"".join(struct.pack("<H", (i * k * 40503 >> 7) & 0xFFFF) for i in range(P.W * P.H)))


class Radio:
    """The firmware's side (app/src/link.rs): DATA_READ and DATA_WRITE, and what a start would show."""

    def __init__(self, fill=0x80, has_it=True):
        self.mem = bytearray([0xA5]) * (4 << 20)
        self.mem[AT:AT + ROOM] = bytes([fill]) * ROOM
        self.around = bytes(self.mem[:AT] + self.mem[AT + ROOM:])
        self.has_it, self.writes, self.cut, self.busy, self.bad, self.each = has_it, 0, None, 0, None, None

    def good(self):
        return P.wrong(self.mem[AT:AT + P.SIZE]) is None

    def __call__(self, ty, p):
        if self.cut is not None and self.writes >= self.cut:
            return None
        if self.busy:
            self.busy -= 1
            return 7, b""
        if ty == rt880_flash.DATA_READ:
            if p == b"\x83":
                return (0, struct.pack("<BII", self.good(), AT, ROOM)) if self.has_it else (2, b"")
            if p[0] == 1:
                a, n = struct.unpack("<II", p[1:])
                assert 0 < n <= 0x20000
                return 0, struct.pack("<I", zlib.crc32(self.mem[a:a + n]))
            op, a, n = struct.unpack("<BIB", p)
            assert op == 0 and 0 < n <= 232
            return 0, bytes(self.mem[a:a + n])
        assert ty == rt880_flash.DATA_WRITE
        op, a, d = p[0], struct.unpack("<I", p[1:5])[0], p[5:]
        n = len(d) if op else SECTOR
        assert AT <= a and a + n <= AT + ROOM, hex(a)
        if op == 0:
            assert not d and a % SECTOR == 0
            self.mem[a:a + n] = b"\xff" * n
        else:
            assert op == 1 and 1 <= n <= 64 and a // 256 == (a + n - 1) // 256
            for k, x in enumerate(d):
                self.mem[a + k] &= x
            if self.bad is not None and a <= self.bad < a + n:
                self.mem[self.bad] ^= 4
        self.writes += 1
        if self.each:
            self.each()
        return 0, b""


class Sending(unittest.TestCase):
    def setUp(self):
        self.v = picture()

    def test_the_layout(self):
        """Ferrite's (ferrite_core::bootpic; linktest's bootpic.rs has the radio read one made by Ferrite's own code)."""
        v = self.v
        self.assertEqual((len(v), v[:8], v[24:28], v[32:40]), (153640, b"FPIC\1\0\0\0", struct.pack("<I", 153608), bytes([1, 0, 240, 0, 64, 1, 0, 0])))
        self.assertIsNone(P.wrong(v))
        for at in (0, 4, 8, 23, 24, 28, 32, 36, 40, 153639):
            self.assertTrue(P.wrong(v[:at] + bytes([v[at] ^ 1]) + v[at + 1:]), at)
        self.assertTrue(P.wrong(v[:-1]) and P.wrong(b""))
        self.assertRaises(ValueError, P.made, bytes(10))

    def test_sent_and_read_back(self):
        r, old = Radio(0xFF), picture(3)
        P.send(r, old, QUIET)
        self.assertEqual(P.stored(r, QUIET), old)
        P.send(r, self.v, QUIET)  # over another: nothing is asked
        self.assertEqual(bytes(r.mem[AT:AT + P.SIZE]), self.v)
        self.assertEqual(bytes(r.mem[:AT] + r.mem[AT + ROOM:]), r.around)
        n = r.writes
        P.send(r, self.v, QUIET)
        self.assertEqual(r.writes, n, "the same one: nothing written")

    def test_no_picture_before_the_last_write(self):
        """The power gone after any write, over stock's data and over another picture: none is stored, until the last."""
        for before in (None, picture(3)):
            r = Radio(0xFF)
            if before:
                P.send(r, before, QUIET)
            seen = []
            r.each = lambda: seen.append(bytes(r.mem[AT:AT + 32]))
            P.send(r, self.v, QUIET)
            self.assertEqual(len(seen), 38 + 2402)
            self.assertEqual(set(seen[:-1]), {b"\xff" * 32}, "no header")
            self.assertEqual(seen[-1], self.v[:32])

    def test_cut_and_sent_again(self):
        for cut in [*range(0, 40), *range(40, 2440, 131), 2438, 2439]:
            r = Radio(0xFF)
            P.send(r, picture(3), QUIET)
            r.cut = r.writes + cut
            with self.assertRaises(Failed):
                P.send(r, self.v, QUIET, lambda *_: True)
            self.assertEqual(r.good(), cut == 0, cut)
            r.cut = None
            P.send(r, self.v, QUIET, lambda *_: True)
            self.assertEqual(bytes(r.mem[AT:AT + P.SIZE]), self.v, cut)
        # the last write done and its answer lost: it is there, and sending it again says so
        r = Radio(0xFF)
        r.cut = 38 + 2402
        self.assertRaises(Failed, P.send, r, self.v, QUIET)
        r.cut = None
        said = []
        P.send(r, self.v, said.append)
        self.assertTrue(r.good() and "already" in said[0])

    def test_a_byte_that_didnt_take(self):
        for bad in (AT + 32, AT + 40, AT + 80_000, AT + 0x20020, AT + P.SIZE - 1, AT, AT + 28):
            r = Radio(0xFF)
            r.bad = bad
            with self.assertRaisesRegex(Failed, "Send it again"):
                P.send(r, self.v, QUIET)
            self.assertFalse(r.good(), hex(bad))

    def test_what_is_there_is_kept_unless_told(self):
        r = Radio()
        before = bytes(r.mem)
        for old in (None, lambda *_: False):
            with self.assertRaisesRegex(Failed, "already some data"):
                P.send(r, self.v, QUIET, old)
        self.assertEqual((bytes(r.mem), r.writes), (before, 0))
        with tempfile.TemporaryDirectory() as d:
            P.send(r, self.v, QUIET, lambda what, found: rt880_flash.replace(what, found, ask=lambda _: "yes", say=QUIET, folder=d))
            with open(os.path.join(d, os.listdir(d)[0])) as f:
                kept = json.load(f)["blocks"]
        self.assertEqual((len(kept), {b["data"] for b in kept}), (38, {"80" * 4096}))
        self.assertTrue(r.good())

    def test_removed(self):
        r = Radio(0xFF)
        P.send(r, self.v, QUIET)
        for cut in range(1, 38, 6):
            r.cut = r.writes + cut
            self.assertRaises(Failed, P.remove, r, QUIET)
            self.assertFalse(r.good())
            r.cut = None
            r.mem[AT:AT + P.SIZE] = self.v
        P.remove(r, QUIET)
        self.assertEqual(bytes(r.mem[AT:AT + ROOM]), b"\xff" * ROOM)
        self.assertRaises(Failed, P.stored, r, QUIET)
        r = Radio()  # stock's data
        P.remove(r, QUIET)
        self.assertEqual(r.writes, 0)

    def test_radios_it_leaves_alone(self):
        r = Radio(0xFF, has_it=False)
        with self.assertRaisesRegex(Failed, "has no boot picture"):
            P.send(r, self.v, QUIET)
        with self.assertRaisesRegex(Failed, "not a boot picture"):
            P.send(Radio(0xFF), self.v[:1000], QUIET)
        for at, room in ((0x1000, ROOM), (AT + 1, ROOM), (AT, 0x25000), (0x3E0000, ROOM)):
            if at == 0x1000:
                continue
            ask = lambda ty, p, at=at, room=room: (0, struct.pack("<BII", 0, at, room))  # noqa: E731
            self.assertRaises(Failed, P.send, ask, self.v, QUIET)
        r = Radio(0xFF)
        r.busy = 3  # transmitting for a moment: it waits
        with mock.patch("time.sleep"):
            P.send(r, self.v, QUIET)
        self.assertTrue(r.good())


class Images(unittest.TestCase):
    def test_the_crop(self):
        self.assertEqual(P.crop(240, 320), (0, 0, 240, 320))
        self.assertEqual(P.crop(640, 320), (200, 0, 440, 320))
        self.assertEqual(P.crop(240, 1000), (0, 340, 240, 660))
        self.assertEqual(P.crop(640, 320, 0, 0.5), (0, 0, 240, 320))
        self.assertEqual(P.crop(640, 320, 1, 1), (400, 0, 640, 320))
        self.assertEqual(P.crop(240, 320, 1, 0, 2), (120, 0, 240, 160))
        for w, h in ((1, 1), (4000, 3), (3, 4000), (1079, 1919)):
            for x in (0, .3, 1):
                a, b, c, d = P.crop(w, h, x, 1 - x, 1.7)
                self.assertTrue(-1e-9 <= a < c <= w + 1e-9 and -1e-9 <= b < d <= h + 1e-9)
                self.assertAlmostEqual((c - a) / (d - b), .75)

    def test_an_image_through_the_command(self):
        from PIL import Image
        with tempfile.TemporaryDirectory() as d:
            f = lambda n: os.path.join(d, n)  # noqa: E731
            im = Image.new("RGB", (640, 320), (0, 0, 255))
            im.paste((255, 0, 0), (200, 0, 440, 160))
            im.paste((0, 255, 0), (200, 160, 440, 320))
            im.save(f("a.png"))
            with redirect_stdout(io.StringIO()):
                P.main([f("a.png"), "--preview", f("p.png"), "--save", f("p.bin")])
                P.main([f("p.bin"), "--preview", f("q.png")])
            with open(f("p.bin"), "rb") as h:
                v = h.read()
            self.assertIsNone(P.wrong(v))
            self.assertEqual((v[40:42], v[40 + 480 * 319:42 + 480 * 319]), (b"\x00\xf8", b"\xe0\x07"), "red at the top, green at the bottom, low byte first")
            with Image.open(f("q.png")) as p:
                self.assertEqual((p.size, p.getpixel((0, 0)), p.getpixel((239, 319))), ((240, 320), (255, 0, 0), (0, 255, 0)))
            # one of the screen's own size: every pixel its own, in the screen's 65,536 colours
            im = Image.frombytes("RGB", (240, 320), bytes((i * 2654435761 >> 13) & 0xFF for i in range(3 * 240 * 320)))
            im.save(f("c.png"))
            want = b"".join(struct.pack("<H", round(r * 31 / 255) << 11 | round(g * 63 / 255) << 5 | round(b * 31 / 255)) for r, g, b in struct.iter_unpack("3B", im.tobytes()))
            self.assertEqual(P.rows_of(f("c.png")), want)
            # a phone's picture, lying on its side with a note that says so
            e = Image.Exif()
            e[0x112] = 6
            im = Image.new("RGB", (320, 240), (255, 0, 0))
            im.paste((0, 255, 0), (160, 0, 320, 240))
            im.save(f("b.png"), exif=e)
            rows = P.rows_of(f("b.png"))
            self.assertEqual((rows[:2], rows[-2:]), (b"\x00\xf8", b"\xe0\x07"))
            r = Radio()
            with mock.patch.object(P, "opened", lambda to: (r, QUIET)), redirect_stdout(io.StringIO()), mock.patch("os.path.abspath", lambda p: f("old.json")):
                P.main([f("p.bin"), "--to", "COM0", "--replace"])
                self.assertEqual(bytes(r.mem[AT:AT + P.SIZE]), v)
                P.main(["--read", f("back.bin"), "--to", "COM0"])
                with open(f("back.bin"), "rb") as h:
                    self.assertEqual(h.read(), v)
                P.main(["--remove", "--to", "COM0"])
                self.assertFalse(r.good())
                self.assertRaises(SystemExit, P.main, ["--read", f("none.png"), "--to", "COM0"])


if __name__ == "__main__":
    unittest.main()
