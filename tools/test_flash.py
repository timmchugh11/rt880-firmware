#!/usr/bin/env python3
"""tools/rt880_flash.py against the stock bootloader's behaviour, with faults on the cable. No radio, no port.

  python tools/test_flash.py

FakeBoot follows the bootloader's own code (read out of a radio; its bytes are not in this repository): its receive interrupt at
0x08000760 (a frame starts with 0x57 or 0x39, any other first byte is answered 0xFF; the checksum; the page taken from
the count of blocks at 0x20000410) and its main loop at 0x08001088 (a second 0x06 at the 246th block, the count cleared,
the image started).
"""
import os
import struct
import sys
import unittest
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from rt880_flash import BLOCKS, DATA_READ, DATA_WRITE, Boot, Failed, fonts, fonts_after  # noqa: E402
from rt880_slot import BASE, SLOT, TRAILER, WANTS, check, split, trailer  # noqa: E402


class FakeBoot:
    def __init__(self):
        self.t = 0.0
        self.flash = bytearray(b"\xa5" * SLOT)
        self.out = bytearray()
        self.buf = bytearray()
        self.count = self.page = 0
        self.started = False
        self.rx = self.tx = 0
        self.lose_rx, self.flip_rx, self.add_rx, self.lose_ack = set(), set(), set(), set()

    # the port
    def now(self):
        return self.t

    def read(self, n):
        if not self.out:
            self.t += 0.02
            return b""
        b, self.out = bytes(self.out[:n]), self.out[n:]
        return b

    def write(self, b):
        self.t += len(b) * 10 / 115200
        for x in b:
            i, self.rx = self.rx, self.rx + 1
            if i in self.lose_rx:
                continue
            self.byte(x ^ 0x10 if i in self.flip_rx else x)
            if i in self.add_rx:
                self.byte(0x00)

    # the bootloader
    def answer(self, x):
        i, self.tx = self.tx, self.tx + 1
        if i not in self.lose_ack:
            self.out.append(x)

    def power_cycle(self):
        self.buf.clear()
        self.count = self.page = 0
        self.started = False

    def byte(self, x):
        if self.started:
            return
        self.buf.append(x)
        if self.buf[0] not in (0x57, 0x39):
            self.buf.clear()
            self.answer(0xFF)
        elif self.buf[0] == 0x39 and len(self.buf) == 5:
            f = bytes(self.buf)
            self.buf.clear()
            if (sum(f[:4]) + 82) & 0xFF != f[4]:
                return self.answer(0xFF)
            if f[3] == 0x55:
                self.flash[:] = b"\xff" * SLOT
                self.t += 4
            self.answer(0x06)
        elif len(self.buf) == 1028:
            f = bytes(self.buf)
            self.buf.clear()
            if (sum(f[:1027]) + 82) & 0xFF != f[1027]:
                return self.answer(0xFF)
            at = (f[1] << 8 | f[2]) + self.page * 0x10000
            for k, v in enumerate(f[3:1027]):
                if at + k < SLOT:
                    self.flash[at + k] &= v
            self.count += 1
            if self.count in (64, 128, 192):
                self.page = self.count // 64
            self.answer(0x06)
            if self.count == 246:
                self.count = self.page = 0
                self.answer(0x06)
                self.started = True


BUILD = b"abc1234".ljust(16, b"\0")


def image(build=None):
    """A slot image; with `build`, one whose fonts are on the SPI flash."""
    body = bytearray(struct.pack("<II", 0x2000B000, BASE + 0x201))
    body += b"rt880-radio v0.99: A" + bytes((k * 37 ^ k >> 8) & 0xFF for k in range(180_000))
    body += WANTS + build if build else b""
    raw = len(body)
    body += b"\xff" * (SLOT - TRAILER - raw)
    return bytes(body) + trailer(bytes(body), raw, "0.99")


def part(build=BUILD, n=17_211):
    """The fonts as they follow the image."""
    px = bytes((k * 73 ^ k >> 7) & 0xFF for k in range(n))
    return b"FNMF\x01\0\0\0" + build + struct.pack("<II", n, zlib.crc32(px)) + px


class FakeFonts:
    """The firmware's side of its fonts (app/src/fonts.rs, link.rs): NOR flash, its area alone."""
    AT, ROOM = 0x0F4000, 0x8000

    def __init__(self, build=BUILD):
        self.build, self.mem = build, bytearray(b"\xff" * self.ROOM)
        self.erased = self.programmed = 0
        self.busy = 0        # so many writes are answered Busy
        self.stuck = None    # a byte that doesn't take what is written
        self.silent = False
        self.built_in = False
        self.needs = 0       # the least its pixels may be: the digits after the names (firmware after v0.69)

    def good(self):
        n, crc = struct.unpack_from("<II", self.mem, 24)
        return self.mem[:6] == b"FNMF\x01\0" and self.mem[8:24] == self.build and self.needs <= n <= self.ROOM - 32 and zlib.crc32(self.mem[32:32 + n]) == crc

    def ask(self, ty, p):
        if self.silent:
            return None
        if ty == DATA_READ and p == b"\x80":
            return (3, b"") if self.built_in else (0, struct.pack("<BII16s", self.good(), self.AT, self.ROOM, self.build))
        if ty == DATA_READ:
            op, a, n = struct.unpack("<BIB", p)
            assert op == 0
            return 0, bytes(self.mem[a - self.AT:a - self.AT + n])
        assert ty == DATA_WRITE
        op, a = struct.unpack_from("<BI", p)
        a, d = a - self.AT, p[5:]
        if self.built_in:
            return 4, b""
        if self.busy:
            self.busy -= 1
            return 7, b""
        if op == 0:
            assert not d and a % 4096 == 0 and 0 <= a < self.ROOM
            self.mem[a:a + 4096] = b"\xff" * 4096
            self.erased += 1
        else:
            assert op == 1 and 1 <= len(d) <= 64 and 0 <= a and a + len(d) <= self.ROOM and a // 256 == (a + len(d) - 1) // 256
            for k, v in enumerate(d):
                if a + k != self.stuck:
                    self.mem[a + k] &= v
            self.programmed += 1
            if self.mem[a:a + len(d)] != d:
                return 9, b"flash: a write failed"
        return 0, b""


HEAD = 4 * 5  # the connect frames and the update frame


class Install(unittest.TestCase):
    def setUp(self):
        self.f, self.img = FakeBoot(), image()

    def install(self):
        b = Boot(self.f, self.f.now)
        b.connect(10)
        b.erase()
        b.send(self.img)

    def good(self):
        self.install()
        self.assertTrue(self.f.started)
        self.assertEqual(bytes(self.f.flash), self.img)

    def at(self, block, byte):
        return HEAD + block * 1028 + byte

    def test_clean(self):
        self.good()

    def test_a_damaged_byte_is_sent_again(self):
        for block, byte in ((0, 500), (63, 9), (64, 1027), (200, 3), (245, 700)):
            with self.subTest(block=block):
                self.f = FakeBoot()
                self.f.flip_rx = {self.at(block, byte)}
                self.good()

    def test_an_added_byte_is_resynced(self):
        for block in (0, 21, 100, 245):
            with self.subTest(block=block):
                self.f = FakeBoot()
                self.f.add_rx = {self.at(block, 300)}
                self.good()

    def test_a_damaged_first_byte(self):
        # the whole block refused a byte at a time, and frames opened by its own 0x57s and 0x39s
        self.f.flip_rx = {self.at(30, 0)}
        try:
            self.good()
        except Failed:
            self.assertFalse(self.f.started)  # stopping is right too; a wrong image called good is not

    def test_a_lost_answer_stops_and_never_says_installed(self):
        for ack in (4, 5, 14, 100, 200, 249):
            with self.subTest(ack=ack):
                self.f = FakeBoot()
                self.f.lose_ack = {ack}
                with self.assertRaises(Failed):
                    self.install()

    def test_a_lost_byte_stops(self):
        for block in (0, 20, 130):
            with self.subTest(block=block):
                self.f = FakeBoot()
                self.f.lose_rx = {self.at(block, 77)}
                with self.assertRaises(Failed):
                    self.install()

    def test_after_a_stop_without_a_power_cycle_it_never_says_installed(self):
        for n in (1, 5, 30, 63, 64, 100, 150, 245):
            with self.subTest(after=n):
                self.f = FakeBoot()
                self.f.count, self.f.page = n, n // 64
                with self.assertRaises(Failed):
                    self.install()
                self.f.power_cycle()
                self.good()

    def test_random_faults_never_end_in_a_wrong_image_called_good(self):
        import random
        for seed in range(60):
            r = random.Random(seed)
            self.f = FakeBoot()
            total = HEAD + 1028 * BLOCKS
            for s in (self.f.flip_rx, self.f.add_rx, self.f.lose_rx):
                s.update(r.randrange(total) for _ in range(r.randrange(3)))
            self.f.lose_ack = {r.randrange(255) for _ in range(r.randrange(2))}
            with self.subTest(seed=seed):
                try:
                    self.install()
                except Failed:
                    continue
                self.assertEqual(bytes(self.f.flash), self.img)


class Fonts(unittest.TestCase):
    """The fonts, through the running firmware."""

    def setUp(self):
        self.r, self.said = FakeFonts(), []

    def put(self, p):
        return fonts(self.r.ask, p, self.said.append)

    def test_written_whole_and_checked(self):
        self.assertTrue(self.put(part()))
        self.assertEqual(bytes(self.r.mem[:len(part())]), part())
        self.assertEqual((self.r.erased, self.r.programmed), (5, 270))
        self.assertTrue(self.r.good())

    def test_the_same_ones_are_not_written_again(self):
        self.put(part())
        self.r.erased = self.r.programmed = 0
        self.assertTrue(self.put(part()))
        self.assertEqual((self.r.erased, self.r.programmed), (0, 0))
        self.assertIn("has them already", self.said[-1])
        # the header as it should be over damaged pixels: the radio says they aren't good, so they are
        self.r.mem[5_000] ^= 1
        self.assertTrue(self.put(part()))
        self.assertTrue(self.r.erased and self.r.good())

    def test_a_longer_one_goes_over_an_older_one(self):
        # v0.67 to v0.69's has the names alone; a firmware that wants digits says it isn't good, an older one that it is
        for needs in (22_825, 0):
            with self.subTest(needs=needs):
                self.r = FakeFonts()
                self.assertTrue(self.put(part()))
                self.r.needs, self.r.erased, self.r.programmed = needs, 0, 0
                self.assertEqual(self.r.good(), not needs)
                self.assertTrue(self.put(part(n=22_825)))
                self.assertEqual((self.r.erased, self.r.programmed), (6, 358))
                self.assertEqual(bytes(self.r.mem[:32 + 22_825]), part(n=22_825))
        # and back: the older firmware's own file writes its own
        self.assertTrue(self.put(part()))
        self.assertEqual(bytes(self.r.mem[:len(part())]), part())

    def test_somebody_elses_data_is_left_alone(self):
        for at in (0, 40, 5_000, 17_300, 32_760):
            with self.subTest(at=at):
                self.r = FakeFonts()
                self.r.mem[at:at + 3] = b"abc"
                with self.assertRaises(Failed) as e:
                    self.put(part())
                self.assertIn("didn't put there", str(e.exception))
                self.assertEqual((self.r.erased, self.r.programmed), (0, 0))

    def test_stopped_anywhere_it_can_be_done_again(self):
        # the cable gone after each write in turn, over an older one: the next try is taken
        for n in (1, 2, 4, 5, 6, 7, 20, 200):
            with self.subTest(n=n):
                self.r = FakeFonts()
                self.put(part(n=17_000))
                left, ask = [n], self.r.ask

                def cut(ty, p):
                    if ty == DATA_WRITE:
                        left[0] -= 1
                        if left[0] < 0:
                            return None
                    return ask(ty, p)
                with self.assertRaises(Failed):
                    fonts(cut, part(), self.said.append)
                self.assertTrue(self.put(part()))
                self.assertTrue(self.r.good())

    def test_an_older_one_alone_isnt_enough(self):
        self.put(part())
        self.r.needs = 22_825
        self.assertFalse(self.put(b""))
        self.assertIn("FONTS MISSING", self.said[-1])
        with self.assertRaisesRegex(Failed, "damaged"):
            self.put(part())

    def test_ptt_held_a_moment(self):
        self.r.busy = 3
        self.assertTrue(self.put(part()))

    def test_a_flash_that_doesnt_take_it(self):
        self.r.stuck = 700
        import rt880_flash
        clock = iter(range(0, 10_000, 5))
        real, rt880_flash.time = rt880_flash.time, type("T", (), {"monotonic": staticmethod(lambda: next(clock)), "sleep": staticmethod(lambda s: None)})
        try:
            with self.assertRaisesRegex(Failed, "a write failed"):
                self.put(part())
        finally:
            rt880_flash.time = real
        self.assertFalse(self.r.good())

    def test_no_answer(self):
        self.r.silent = True
        with self.assertRaisesRegex(Failed, "doesn't answer"):
            self.put(part())

    def test_another_builds(self):
        with self.assertRaisesRegex(Failed, "another build"):
            self.put(part(b"0000000".ljust(16, b"\0")))
        self.assertEqual(self.r.erased, 0)

    def test_a_firmware_with_them_built_in(self):
        self.r.built_in = True
        self.assertTrue(self.put(part()))
        self.assertEqual(self.r.erased, 0)

    def test_after_an_install(self):
        say = self.said.append
        fonts_after(self.r.ask, image(), "again", say)  # v0.65 and before: nothing asked, nothing said
        self.assertEqual(self.said, [])
        fonts_after(self.r.ask, image(BUILD), "again", say)  # none in the file, none there
        self.assertRegex(self.said[-1], "FONTS MISSING.*names and frequencies will be in a plain font")
        fonts_after(self.r.ask, image(BUILD) + part(), "again", say)
        self.assertTrue(self.r.good())
        fonts_after(self.r.ask, image(BUILD), "again", say)  # none in the file, but the radio has them
        self.assertEqual(self.said[-1], "fonts: the radio has them")
        self.r.silent = True
        with self.assertRaisesRegex(Failed, "the firmware is installed and works.*plain font.*by themselves: again"):
            fonts_after(self.r.ask, image(BUILD) + part(), "again", say)


class Files(unittest.TestCase):
    def test_a_good_one(self):
        bad, kind = check(image())
        self.assertEqual((bad, kind), ([], "this firmware, v0.99, checksum good"))

    def test_what_is_refused(self):
        img = image()
        cut = img[:100_000]
        self.assertTrue(check(cut)[0], "cut short")
        self.assertTrue(check(cut + b"\xff" * (SLOT - len(cut)))[0], "cut short, then padded")
        self.assertTrue(check(img[:5000] + b"\0" + img[5001:])[0], "a byte changed")
        self.assertTrue(check(struct.pack("<I", 0x2000C000) + img[4:])[0], "a stack top the bootloader refuses")
        body = bytearray(img[:-TRAILER])
        body[4:8] = struct.pack("<I", 0x08004A01)
        other = bytes(body) + trailer(bytes(body), 1000, "0.99")
        t = bytearray(other)
        t[-TRAILER + 8:-TRAILER + 12] = struct.pack("<I", 0x08004800)
        self.assertTrue(check(bytes(t))[0], "linked for 0x08004800")
        self.assertTrue(check(b"")[0])

    def test_its_name_fonts(self):
        img = image(BUILD)
        bad, kind = check(img + part())
        self.assertEqual((bad, kind), ([], "this firmware, v0.99, checksum good, with its fonts"))
        self.assertEqual(split(img + part()), (img, part()))
        bad, kind = check(img)
        self.assertEqual(bad, [])
        self.assertIn("WITHOUT its fonts: names and frequencies will be in a plain font", kind)

    def test_name_fonts_that_dont_belong(self):
        img, p = image(BUILD), part()
        damaged = bytearray(p)
        damaged[9_000] ^= 1
        for what, data in (("cut short", img + p[:-1]), ("cut in its header", img + p[:20]), ("something after it", img + p + b"\0"),
                           ("damaged", img + bytes(damaged)), ("another build's", img + part(b"0000000".ljust(16, b"\0"))),
                           ("not fonts", img + b"\0" * len(p)), ("bigger than their place", img + part(n=0x8000)),
                           ("an image that has them built in", image() + p), ("the image cut", img[:-1] + p)):
            with self.subTest(what):
                self.assertTrue(check(data)[0])

    def test_other_firmware_is_named_as_that(self):
        img = struct.pack("<II", 0x20005000, BASE + 0x201) + bytes(range(256)) * 983
        img = (img + b"\xff" * SLOT)[:SLOT]
        self.assertEqual(check(img), ([], ""))


if __name__ == "__main__":
    unittest.main()
