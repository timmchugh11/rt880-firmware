#!/usr/bin/env python3
"""tools/rt880_flash.py against the stock bootloader's behaviour, with faults on the cable. No radio, no port.

  python tools/test_flash.py

FakeBoot follows the bootloader's own code (read out of a radio; its bytes are not in this repository): its receive interrupt at
0x08000760 (a frame starts with 0x57 or 0x39, any other first byte is answered 0xFF; the checksum; the page taken from
the count of blocks at 0x20000410) and its main loop at 0x08001088 (a second 0x06 at the 246th block, the count cleared,
the image started).
"""
import json
import os
import struct
import sys
import tempfile
import types
import unittest
from unittest import mock
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rt880_flash  # noqa: E402
import rt880_link  # noqa: E402
from rt880_flash import BLOCKS, DATA_READ, DATA_WRITE, VOICE, Block, Boot, Failed, first_look, fonts, pages, replace, rest, voice  # noqa: E402
from rt880_slot import BASE, MORE, SLOT, TRAILER, V089, V090, V106, V106_FONTS, WANTS, check, framed, frees_ptt, home, more_at, more_part, pages_of, split, trailer, wants  # noqa: E402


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


def image(build=None, other=b""):
    """A slot image; with `build`, one whose fonts are on the SPI flash. `other`: what makes it another."""
    body = bytearray(struct.pack("<II", 0x2000B000, BASE + 0x201))
    body += b"rt880-radio v0.99: A" + bytes((k * 37 ^ k >> 8) & 0xFF for k in range(180_000))
    body += (WANTS + build if build else b"") + other
    raw = len(body)
    body += b"\xff" * (SLOT - TRAILER - raw)
    return bytes(body) + trailer(bytes(body), raw, "0.99")


def part(build=BUILD, n=17_211):
    """The fonts as they follow the image."""
    px = bytes((k * 73 ^ k >> 7) & 0xFF for k in range(n))
    return b"FNMF\x01\0\0\0" + build + struct.pack("<II", n, zlib.crc32(px)) + px


class Nor:
    """The firmware's side of one area of the SPI flash (link.rs, DATA_READ and DATA_WRITE): NOR flash, that area alone."""

    def __init__(self):
        self.mem = bytearray(b"\xff" * self.ROOM)
        self.erased = self.programmed = 0
        self.busy = 0        # so many writes are answered Busy
        self.stuck = None    # a byte that doesn't take what is written
        self.silent = False
        self.built_in = False
        self.die = None      # the power goes in write n: what it was doing is left half done
        self.crcs = True     # DATA_READ's CRC (v0.90); a firmware before it finds the request too long
        self.reads = 0
        self.erases = []     # which of its writes were erases

    def says(self):
        """The answer to its own question."""

    def off(self, a, n):
        """Where `n` bytes at the flash's address `a` are in `mem`: all in one of its places."""
        assert self.AT <= a and a + n <= self.AT + self.ROOM, f"{n} bytes at {a:#x}"
        return a - self.AT

    def ask(self, ty, p):
        if self.silent:
            return None
        if ty == DATA_READ and len(p) == 1:
            return (3, b"") if self.built_in or p != self.ASK else self.says()
        if ty == DATA_READ:
            self.reads += 1
            if p[0] == 1:
                _, a, n = struct.unpack("<BII", p)
                k = self.off(a, n)
                return (0, struct.pack("<I", zlib.crc32(self.mem[k:k + n]))) if self.crcs else (3, b"")
            op, a, n = struct.unpack("<BIB", p)
            assert op == 0 and 1 <= n <= 232
            k = self.off(a, n)
            return 0, bytes(self.mem[k:k + n])
        assert ty == DATA_WRITE
        op, a = struct.unpack_from("<BI", p)
        d = p[5:]
        a = self.off(a, len(d) or 4096)
        if self.built_in:
            return 4, b""
        if self.busy:
            self.busy -= 1
            return 7, b""
        dead = self.die is not None and self.erased + self.programmed + 1 >= self.die
        if op == 0:
            assert not d and a % 4096 == 0
            self.mem[a:a + 4096] = bytes((k * 97 ^ k >> 3) & 0xFF for k in range(4096)) if dead else b"\xff" * 4096
            self.erased += 1
            self.erases.append(self.erased + self.programmed)
        else:
            assert op == 1 and 1 <= len(d) <= 64 and a // 256 == (a + len(d) - 1) // 256
            for k, v in enumerate(d[:len(d) // 2] if dead else d):
                if a + k != self.stuck:
                    self.mem[a + k] &= v
            self.programmed += 1
        if dead:
            self.silent = True
            return None
        if op == 1 and self.mem[a:a + len(d)] != d:
            return 9, b"flash: a write failed"
        return 0, b""

    def on_again(self):
        self.silent, self.die, self.erased, self.programmed = False, None, 0, 0


class FakeFonts(Nor):
    """The firmware's side of its fonts (app/src/fonts.rs)."""
    AT, ROOM, ASK = 0x0F4000, 0x8000, b"\x80"

    def __init__(self, build=BUILD):
        super().__init__()
        self.build = build
        self.needs = 0       # the least its pixels may be: the digits after the names (firmware after v0.69)

    def says(self):
        return 0, struct.pack("<BII16s", self.good(), self.AT, self.ROOM, self.build)

    def good(self):
        n, crc = struct.unpack_from("<II", self.mem, 24)
        return self.mem[:6] == b"FNMF\x01\0" and self.mem[8:24] == self.build and self.needs <= n <= self.ROOM - 32 and zlib.crc32(self.mem[32:32 + n]) == crc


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


class Others(unittest.TestCase):
    """An image that isn't this firmware: a REBOOT leaves PTT reading pressed, and only this firmware puts that right."""

    def run_main(self, *args, img=None, port=None):
        """main() with the radio's side faked: (what it exited with, what it said, whether it asked for a REBOOT)."""
        said, rebooted = [], []
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.bin")
            with open(path, "wb") as f:
                f.write(img)
            serial = types.SimpleNamespace(Serial=lambda *a, **k: port or self.fail("the port was opened"))
            boot = (lambda s: Boot(s, s.now)) if port else None
            with mock.patch.dict(sys.modules, serial=serial), mock.patch.object(sys, "argv", ["rt880_flash.py", "COMX", path, *args]), \
                    mock.patch.object(rt880_flash, "reboot", lambda p, *a: rebooted.append(p)), mock.patch.object(rt880_flash, "Boot", boot), \
                    mock.patch("builtins.print", lambda *a, **k: said.append(" ".join(map(str, a)))):
                try:
                    rt880_flash.main()
                    end = None
                except SystemExit as e:
                    end = str(e)
        return end, "\n".join(said), bool(rebooted)

    def other(self):
        img = bytearray(b"\xff" * SLOT)
        img[:8], img[0x200:0x202] = struct.pack("<II", 0x200099C8, BASE + 0x201), b"\x80\xb5"
        self.assertEqual(check(bytes(img)), ([], ""))
        return bytes(img)

    def test_never_after_a_reboot(self):
        end, _, rebooted = self.run_main("--other", img=self.other())
        self.assertIn("add --recover", end)
        self.assertIn("Nothing was changed", end)
        self.assertFalse(rebooted)

    def test_an_old_one_of_ours_neither(self):
        img = bytearray(self.other())
        img[100:117] = b"rt880-radio v0.45"
        self.assertFalse(frees_ptt(img))
        end, _, rebooted = self.run_main(img=bytes(img))
        self.assertIn("add --recover", end)
        self.assertFalse(rebooted)

    def test_with_ptt_held(self):
        class Later(FakeBoot):
            """A bootloader a REBOOT left waiting; switched off after 5 s, on with PTT held 5 s later."""
            def byte(self, x):
                if self.t > 5 and not hasattr(self, "off"):
                    self.off = True
                    self.power_cycle()
                if not 5 < self.t < 10:
                    super().byte(x)
        img, p = self.other(), Later()
        p.close = lambda: None
        end, said, rebooted = self.run_main("--other", "--recover", img=img, port=p)
        self.assertEqual((end, rebooted, p.started), (None, False, True))
        self.assertTrue(p.off, "not before it was switched off")
        self.assertEqual(bytes(p.flash), img)
        self.assertLess(said.index("Switch it off first"), said.index("Let go of PTT"))

    def test_a_first_install_asks_which_radio(self):
        # and says before anything else that this version takes the voice prompts' place; an older file has nothing to say of them
        stamp = struct.unpack("<I", image(BUILD)[-16:-12])[0]
        for at, said_so in ((V106[0], True), (V090[0][0], False), (None, False)):
            img = image(BUILD) + part() + (framed(pages_part(stamp, at=at)) if at else b"")
            self.assertEqual(check(img)[0], [])
            with mock.patch("builtins.input", lambda q: "no"):
                end, said, rebooted = self.run_main("--recover", img=img)
            self.assertEqual((end, rebooted), ("Nothing was changed.", False))
            self.assertEqual("keeps its voice prompts" in said, said_so)
            self.assertNotIn("Switch the radio off", said)

    def test_still_on(self):
        p = FakeBoot()
        p.close = lambda: None
        end, _, _ = self.run_main("--other", "--recover", img=self.other(), port=p)
        self.assertIn("still on", end)
        self.assertEqual(bytes(p.flash), b"\xa5" * SLOT, "nothing erased")


class Fonts(unittest.TestCase):
    """The fonts, through the running firmware."""

    def setUp(self):
        self.r, self.said = FakeFonts(), []

    def put(self, p):
        return fonts(self.r.ask, p, self.said.append)

    def test_written_whole_and_checked(self):
        self.assertTrue(self.put(part()))
        self.assertEqual(bytes(self.r.mem[:len(part())]), part())
        self.assertEqual((self.r.erased, self.r.programmed), (1, 270), "a blank sector isn't erased, but for the first")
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
                self.assertEqual((self.r.erased, self.r.programmed), (8, 358), "the whole area")
                self.assertEqual(bytes(self.r.mem[:32 + 22_825]), part(n=22_825))
        # and back: the older firmware's own file writes its own
        self.assertTrue(self.put(part()))
        self.assertEqual(bytes(self.r.mem[:len(part())]), part())

    def test_somebody_elses_data_is_left_alone(self):
        for at, crcs in ((a, c) for a in (4_096, 5_000, 17_300, 32_765) for c in (True, False)):
            with self.subTest(at=at, crcs=crcs):
                self.r = FakeFonts()
                self.r.crcs = crcs
                self.r.mem[at:at + 3] = b"abc"
                with self.assertRaises(Failed) as e:
                    self.put(part())
                self.assertIn("already some data", str(e.exception))
                self.assertEqual((self.r.erased, self.r.programmed), (0, 0))
                # shown to its owner: a no leaves it, a yes has all of it and then the fonts go in
                asked = []
                with self.assertRaisesRegex(Failed, "left as it is"):
                    fonts(self.r.ask, part(), self.said.append, lambda what, found: asked.append(found))
                self.assertEqual((self.r.erased, self.r.programmed), (0, 0))
                a = self.r.AT + at // 4096 * 4096
                self.assertEqual(asked, [{k: bytes(self.r.mem[k - self.r.AT:][:4096]) for k in (a, a + 4096) if self.r.mem[k - self.r.AT:][:4096].strip(b"\xff")}])
                self.assertTrue(fonts(self.r.ask, part(), self.said.append, lambda what, found: True) and self.r.good())
                self.assertEqual(bytes(self.r.mem).rstrip(b"\xff"), part().rstrip(b"\xff"))

    def test_the_power_gone_in_any_write(self):
        # a first install, over an older one, over a longer one: what that write was doing left half done. The next try is
        # taken (v0.88 and before refused for good after a first erase that stopped: noise, and no header to say whose)
        every_write(self, FakeFonts, lambda r, p: fonts(r.ask, p, self.said.append), part(), (b"", part(n=17_000), part(n=30_000)))

    def test_the_cable_gone(self):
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
        with self.assertRaisesRegex(Failed, "no answer"):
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
        rest(self.r.ask, image(), "again", say)  # v0.65 and before: nothing asked, nothing said
        self.assertEqual(self.said, [])
        rest(self.r.ask, image(BUILD), "again", say)  # none in the file, none there
        self.assertRegex(self.said[-1], "FONTS MISSING.*names and frequencies will be in a plain font")
        rest(self.r.ask, image(BUILD) + part(), "again", say)
        self.assertTrue(self.r.good())
        rest(self.r.ask, image(BUILD), "again", say)  # none in the file, but the radio has them
        self.assertEqual(self.said[-1], "fonts: the radio has them")
        self.r.silent = True
        with self.assertRaisesRegex(Failed, "the firmware is installed and works.*plain font.*can't be opened.*by themselves: again"):
            rest(self.r.ask, image(BUILD) + part(), "again", say)


def every_write(t, fake, put, new, olds, flat=lambda p: p):
    """The power gone in each write of an install in turn, over each of `olds`; then done again. `flat`: how a part lies in the
    fake's `mem`."""
    for old in map(flat, olds):
        r = fake()
        r.mem[:len(old)] = old
        put(r, new)
        n = r.erased + r.programmed
        for k in sorted({*range(1, 30), *range(30, n, 37), n, *(e + d for e in r.erases for d in (0, 1, 2) if e + d <= n)}):
            with t.subTest(old=len(old), write=k):
                r = fake()
                r.mem[:len(old)] = old
                r.die = k
                with t.assertRaises(Failed):
                    put(r, new)
                r.on_again()
                t.assertTrue(put(r, new))
                t.assertTrue(r.good() and bytes(r.mem[:len(flat(new))]) == flat(new))


STAMP = 0x1234_5678


def pages_part(stamp=STAMP, sizes=(1960, 3792, 1460, 3424), more=0, last=0, at=V090[0][0]):
    """The pages' parts, as v0.90 to v0.105's tools/pages.py wrote them: the last `last` in the third place, `more` before them in the
    second. At another place (`at`): v0.89's, or v0.106's."""
    ps = [bytes((k * 41 ^ n ^ k >> 6) & 0xFF for k in range(n)) for n in sizes]
    head, to, body = b"", [at + 16 * len(ps), *(a + 24 for a, _ in V090[1:])], [b""] * 3
    for k, p in enumerate(ps):
        i = (k >= len(ps) - more - last) + (k >= len(ps) - last)
        head += struct.pack("<4I", stamp, zlib.crc32(p), to[i] + len(body[i]), len(p))
        body[i] += p
    return [head + body[0]] + [more_part(stamp, a, b) for (a, _), b in zip(V090[1:], body[1:]) if b]


class FakePages(Nor):
    """v0.90 to v0.105's side of its pages (app/src/overlay.rs): each page's own check. `mem`: the first place, then the second and
    the third. `old`: v0.89's own (the third place is its only one)."""
    (AT, FIRST), (MORE, SECOND), (LAST, THIRD), ASK = *V090, b"\x81"
    ROOM = FIRST + SECOND + THIRD
    old = False

    def __init__(self, stamp=STAMP, count=4):
        super().__init__()
        self.stamp, self.count = stamp, count
        self.on_air = 0  # so many questions are answered Busy

    def off(self, a, n):
        for at, room, k in ((self.AT, self.FIRST, 0), (self.MORE, self.SECOND, self.FIRST), (self.LAST, self.THIRD, self.FIRST + self.SECOND)):
            if at <= a and a + n <= at + room and (at == self.LAST or not self.old):
                return a - at + k
        raise AssertionError(f"{n} bytes at {a:#x}")

    @classmethod
    def flat(cls, parts):
        """The parts as `mem` has them; the first alone without what follows it."""
        b, at = b"", {cls.AT: 0, cls.MORE: cls.FIRST, cls.LAST: cls.FIRST + cls.SECOND}
        for k, p in enumerate(parts):
            b = b.ljust(at[more_at(p) if p[:8] == MORE else V089[0] if struct.unpack_from("<I", p, 8)[0] < sum(V089) else cls.AT], b"\xff") + p
        return b

    def ask(self, ty, p):
        if (ty, p) == (DATA_READ, b"\x82") and not self.silent:
            return (3, b"") if self.built_in or self.old else (0, struct.pack("<4I", self.MORE, self.SECOND, self.LAST, self.THIRD))
        if ty == DATA_READ and len(p) == 6 and struct.unpack_from("<I", p, 1)[0] in VOICE and not self.silent:
            return 0, b"\x80" * p[5]  # (v0.106's fonts would be there)
        return super().ask(ty, p)

    def good(self):
        n = 0
        for k in range(self.count):
            st, crc, a, m = struct.unpack_from("<4I", self.mem, self.FIRST + self.SECOND + 16 * k if self.old else 16 * k)
            if st == self.stamp and m <= 4096:
                n += zlib.crc32(self.mem[self.off(a, m):][:m]) == crc
        return n

    def says(self):
        if self.on_air:
            self.on_air -= 1
            return 7, b""
        return 0, struct.pack("<BBIII", self.good(), self.count, *(V089 if self.old else (self.AT, self.FIRST)), self.stamp)


class Pages(unittest.TestCase):
    """The pages, through the running firmware."""

    def put(self, r, p):
        return pages(r.ask, p, lambda s: None)

    def test_the_power_gone_in_any_write(self):
        every_write(self, FakePages, self.put, pages_part(), ([], pages_part(99, (3000, 200, 4096, 1024)), pages_part(99, (4096,) * 11)), FakePages.flat)

    def test_the_power_gone_in_any_write_of_two_places(self):
        # over nothing, over an older build's in both places, over one's that needed the first alone
        olds = ([], pages_part(99, (4096,) * 40, more=9), pages_part(99, (3000, 200, 4096, 1024)))
        every_write(self, FakePages, self.put, pages_part(more=2), olds, FakePages.flat)

    def test_the_power_gone_in_any_write_of_three_places(self):
        # over nothing, over an older build's in all three, over v0.89's, and over v0.89's beside an older build's in the other two
        v089 = pages_part(89, (3000,) * 14, at=V089[0])
        olds = ([], pages_part(99, (4096,) * 40, more=9, last=6), v089, pages_part(99, (4096,) * 20, more=3) + v089)
        every_write(self, FakePages, self.put, pages_part(more=1, last=1), olds, FakePages.flat)

    def test_a_third_place(self):
        new, r = pages_part(more=1, last=1), FakePages()
        self.assertEqual(len(new), 3)
        self.assertTrue(self.put(r, new) and r.good() == 4)
        self.assertEqual((r.erased, bytes(r.mem).rstrip(b"\xff")), (3, FakePages.flat(new)), "where it was blank the first sector of each")
        r.erased = r.programmed = 0
        self.assertTrue(self.put(r, new))
        self.assertEqual((r.erased, r.programmed), (0, 0), "there already")
        # a build that needs two leaves the third as it is; the next that needs it knows it for its own
        r.stamp, k = 7, r.FIRST + r.SECOND
        was = bytes(r.mem[k:])
        self.assertTrue(self.put(r, pages_part(7, more=2)) and r.good() == 4)
        self.assertEqual((r.erased, bytes(r.mem[k:])), (k // 4096, was))
        r.stamp, r.erased = 8, 0
        self.assertTrue(self.put(r, pages_part(8, more=1, last=1)) and r.good() == 4)
        self.assertEqual(r.erased, r.ROOM // 4096)

    def test_up_from_v089(self):
        # its pages are where the third place is now: known by their table, and left whole until all that goes elsewhere is right
        v089, k = pages_part(89, (3000,) * 14, at=V089[0])[0], FakePages.FIRST + FakePages.SECOND
        for how, at in ((None, 0), *((how, a) for how in ("doesn't take", "goes bad") for a in (900, 5000, FakePages.FIRST + 100, FakePages.FIRST + 1000))):
            with self.subTest(how, at=at):
                r = FakePages()
                r.mem[k:k + len(v089)] = v089
                r.stuck, real, seen = at if how == "doesn't take" else None, r.ask, []

                def ask(ty, p):  # noqa: B023
                    if ty == DATA_WRITE and r.LAST <= struct.unpack_from("<I", p, 1)[0] < r.LAST + r.THIRD:
                        seen.append(r.good())
                    if how == "goes bad" and p == r.ASK and r.programmed:
                        r.mem[at] = 0
                    return real(ty, p)
                if how is None:
                    self.assertTrue(pages(ask, pages_part(more=1, last=1), lambda s: None) and r.good() == 4)
                    self.assertTrue(seen and min(seen) >= 3)
                    continue
                with self.assertRaisesRegex(Failed, "some damaged" if how == "goes bad" else "refused"):
                    pages(ask, pages_part(more=1, last=1), lambda s: None)
                self.assertEqual((seen, bytes(r.mem[k:k + len(v089)])), ([], v089), "v0.89 still has all of it")

    def test_back_to_v089(self):
        # its firmware runs again and has the one place, with a later version's part in it, or what a stop left of that
        new, v089, k = pages_part(more=1, last=1), pages_part(89, (3000,) * 14, at=V089[0]), FakePages.FIRST + FakePages.SECOND

        def radio(there):
            r = FakePages(89, 14)
            r.old, r.mem[:len(there)] = True, there
            return r
        for there in (FakePages.flat(new), FakePages.flat(v089), b""):
            r = radio(there)
            self.assertTrue(self.put(r, v089) and r.good() == 14)
            self.assertEqual(bytes(r.mem[:k]), radio(there).mem[:k], "the others aren't its")
            n = r.erased + r.programmed
            for die in range(1, n + 1, 1 if n < 60 else 7):
                r = radio(there)
                r.die = die
                with self.assertRaises(Failed):
                    self.put(r, v089)
                r.on_again()
                self.assertTrue(self.put(r, v089) and r.good() == 14, die)
        # and up again
        r.old, r.stamp, r.count = False, STAMP, 4
        self.assertTrue(self.put(r, new) and r.good() == 4)
        # v0.88 has them all in its image: nothing is asked of the flash
        r = radio(FakePages.flat(new))
        r.built_in, r.erased, r.programmed = True, 0, 0
        self.assertTrue(self.put(r, []))
        self.assertEqual((r.erased, r.programmed, bytes(r.mem).rstrip(b"\xff")), (0, 0, FakePages.flat(new)))

    def test_a_stop_in_the_third_place_then_v089(self):
        # the way up stopped in any write of that place: v0.89, installed again, knows it for its own, whatever is left there; that
        # install stopped too; and up again
        # (as in a build most of the first pages are in the first place)
        sizes = (1000,) * 10 + (3000, 1460) + (4096, 2222, 3333, 4096)
        new, v089 = pages_part(sizes=sizes, more=2, last=4), pages_part(89, (3400,) * 14, at=V089[0])
        self.assertGreater(len(new[2]), 3 * 4096)

        def up(die, r):
            r.old, r.stamp, r.count, r.die = False, STAMP, len(sizes), die
            if die is None:
                return self.assertTrue(self.put(r, new) and r.good() == len(sizes))
            with self.assertRaises(Failed):
                self.put(r, new)
            return r.on_again()

        def down(r, die=None):
            r.old, r.stamp, r.count = True, 89, 14
            if die is not None:
                r.die = die
                with self.assertRaises(Failed):
                    self.put(r, v089)
                r.on_again()
            self.assertTrue(self.put(r, v089) and r.good() == 14)

        def radio():
            r = FakePages()
            r.mem[: len(v089_flat)] = v089_flat
            return r
        v089_flat = FakePages.flat(v089)
        r = radio()
        up(None, r)
        n, sectors = r.erased + r.programmed, FakePages.THIRD // 4096
        begin = n - sectors - -(-len(new[2]) // 64)
        for die in sorted({*range(begin + 1, begin + sectors + 8), *range(begin + sectors + 8, n, 23), n}):
            for again in (None, 1, sectors - 1, sectors, sectors + 1, sectors + 9):
                with self.subTest(die=die - begin, again=again):
                    r = radio()
                    up(die, r)
                    down(r, again)
                    up(None, r)

    def test_a_second_place(self):
        new, r = pages_part(more=2), FakePages()
        self.assertTrue(self.put(r, new) and r.good() == 4)
        self.assertEqual((r.erased, bytes(r.mem).rstrip(b"\xff")), (2, FakePages.flat(new)), "where it was blank the first sector of each")
        r.erased = r.programmed = 0
        self.assertTrue(self.put(r, new))
        self.assertEqual((r.erased, r.programmed), (0, 0), "there already")
        # a build that needs the first alone leaves the second as it is; the next that needs it knows it for its own
        r.stamp, was = 7, bytes(r.mem[r.FIRST:])
        self.assertTrue(self.put(r, pages_part(7)) and r.good() == 4)
        self.assertEqual((r.erased, bytes(r.mem[r.FIRST:])), (r.FIRST // 4096, was))
        r.stamp, r.erased = 8, 0
        self.assertTrue(self.put(r, pages_part(8, more=1)) and r.good() == 4)
        self.assertEqual(r.erased, (r.FIRST + r.SECOND) // 4096)

    def test_somebody_elses_data_in_a_place(self):
        # (the second's first sector is looked at too: nothing of ours is lost there without a table that says so)
        both = FakePages.FIRST + FakePages.SECOND
        for at, crcs in ((a, c) for a in (4096, FakePages.FIRST - 1, FakePages.FIRST, FakePages.FIRST + 5000, both - 1, both, both + 8, both + 5000, FakePages.ROOM - 1) for c in (True, False)):
            with self.subTest(at=at, crcs=crcs):
                r = FakePages()
                r.crcs, r.mem[at] = crcs, 0x41
                with self.assertRaisesRegex(Failed, "already some data"):
                    self.put(r, pages_part(more=1, last=1))
                self.assertEqual((r.erased, r.programmed), (0, 0), "none is written")
                if at >= both:  # one that needs two isn't stopped by what is in the third
                    self.assertTrue(self.put(r, pages_part(more=1)) and r.good() == 4 and r.mem[at] == 0x41)
                if at >= r.FIRST:  # a file that needs the first alone isn't stopped by what is in the second
                    self.assertTrue(self.put(r, pages_part()) and r.good() == 4 and r.mem[at] == 0x41)

    def full(self, *at):
        r = FakePages()
        for a in at:
            r.mem[a:a + 6] = b"stored"
        return r

    def test_old_data_replaced(self):
        # in the first place's blocks and in all three: asked once, everything that is there given to be copied, the first block's too
        for at in ((0x3000, 0x3400, 0x9FFE), (10, FakePages.FIRST - 6), (0x3000, FakePages.FIRST + 9, FakePages.FIRST + FakePages.SECOND + 4096)):
            with self.subTest(at=at):
                r, asked = self.full(*at), []
                was = bytes(r.mem)

                def old(what, found):  # noqa: B023
                    self.assertEqual((r.erased, r.programmed), (0, 0), "nothing before the answer")  # noqa: B023
                    asked.append(found)  # noqa: B023
                    return True
                self.assertTrue(pages(r.ask, pages_part(more=1, last=1), lambda s: None, old) and r.good() == 4)
                self.assertEqual(len(asked), 1)
                have = {r.off(a, 4096): b for a, b in asked[0].items()}
                self.assertEqual(have, {k: was[k:k + 4096] for k in range(0, r.ROOM, 4096) if was[k:k + 4096].strip(b"\xff")})
                self.assertEqual(bytes(r.mem).rstrip(b"\xff"), FakePages.flat(pages_part(more=1, last=1)), "nothing of it is left")

    def test_old_data_and_the_power_gone_in_any_write(self):
        # the next try asks again while any of it is left, and finishes by itself once none is
        new = pages_part(more=1, last=1)
        ask = lambda what, found: True  # noqa: E731
        r = self.full(0x3000, FakePages.FIRST - 6, FakePages.FIRST + 9)
        pages(r.ask, new, lambda s: None, ask)
        n = r.erased + r.programmed
        for die in sorted({*range(1, 60), *range(60, n, 11), n}):
            with self.subTest(die=die):
                r = self.full(0x3000, FakePages.FIRST - 6, FakePages.FIRST + 9)
                left, real = [die], r.ask

                def cut(ty, p):  # noqa: B023
                    if ty == DATA_WRITE:
                        left[0] -= 1  # noqa: B023
                        if left[0] < 0:  # noqa: B023
                            return None
                    return real(ty, p)  # noqa: B023
                if die < n:
                    with self.assertRaises(Failed):
                        pages(cut, new, lambda s: None, ask)
                self.assertTrue(pages(r.ask, new, lambda s: None, ask) and r.good() == 4)

    def test_what_the_owner_is_told(self):
        found = {0x3E0000: b"\x01" + b"\xff" * 4095, 0x3E1000: bytes(4096)}
        with tempfile.TemporaryDirectory() as d:
            for answer in ("", "no", "y", EOFError):
                said = []

                def ask(q):  # noqa: B023
                    if answer is EOFError:  # noqa: B023
                        raise EOFError
                    return answer  # noqa: B023
                self.assertFalse(replace("the code of its screens", found, ask, said.append, d))
                self.assertEqual(os.listdir(d), [])
                self.assertRegex(said[0], "already has some data where this firmware keeps the code of its screens: 2 blocks of 4 KB, the first at 0x3e0000")
                self.assertRegex(said[0], "saved on the radio before this firmware was installed")
                self.assertNotRegex(said[0].lower(), "fagci|nicfw|radtel|stock")
            self.assertTrue(replace("x", found, lambda q: " Yes ", said.append, d))
            (name,) = os.listdir(d)
            self.assertIn(name, said[-1])
            with open(os.path.join(d, name), encoding="ascii") as f:
                j = json.load(f)
            self.assertEqual({int(b["at"], 16): bytes.fromhex(b["data"]) for b in j["blocks"]}, found)
            r = self.full(0x3000)
            with self.assertRaisesRegex(Failed, "copy couldn't be saved .*nothing was replaced"):
                pages(r.ask, pages_part(), said.append, lambda what, found: replace(what, found, lambda q: "yes", said.append, os.path.join(d, "none")))
            self.assertEqual((r.erased, r.programmed), (0, 0))

    def test_a_firmware_without_that_place(self):
        r = FakePages()
        real = r.ask
        for answer in ((3, b""), (0, b""), (0, struct.pack("<II", 0x344000, 0xE000)), (0, struct.pack("<II", 0x343000, 0x800))):
            r.ask = lambda ty, p: answer if p == b"\x82" else real(ty, p)  # noqa: B023
            with self.assertRaisesRegex(Failed, "another build"):
                self.put(r, pages_part(more=1))
        self.assertEqual((r.erased, r.programmed), (0, 0))

    def test_a_blank_place_is_seen_quickly(self):
        # 33 sectors by their CRC; a firmware without it is read: 18 requests of 232 bytes a sector, and the one it refuses
        for crcs, most in ((True, 42), (False, 33 * 19 + 10)):
            r = FakePages()
            r.crcs = crcs
            self.assertTrue(self.put(r, pages_part()) and r.good() == 4)
            self.assertLess(r.reads, most)

    def test_on_the_air(self):
        r = FakePages()
        r.on_air, r.busy = 2, 3
        self.assertTrue(self.put(r, pages_part()) and r.good() == 4)

    def test_after_the_fonts(self):
        # one can't go in: the other does
        f, p = FakeFonts(), FakePages()
        img = image(BUILD)
        p.stamp = struct.unpack("<I", img[-16:-12])[0]
        new = pages_part(p.stamp)
        data = img + part() + framed(new)
        both = lambda ty, q: (p if q in (b"\x81", b"\x82") or len(q) > 4 and struct.unpack_from("<I", q, 1)[0] >= p.AT else f).ask(ty, q)
        f.mem[9_000] = 0
        with self.assertRaisesRegex(Failed, "works, but its fonts aren't on the radio.*plain font. Try again by themselves: again"):
            rest(both, data, "again", lambda s: None)
        self.assertEqual((f.erased, p.good()), (0, 4))
        f.mem[9_000], p.mem[:] = 0xFF, (b"abc" * p.ROOM)[:p.ROOM]
        with self.assertRaisesRegex(Failed, "works, but some of its screens can't be opened .there is already some data"):
            rest(both, data, "again", lambda s: None)
        self.assertTrue(f.good())
        asked = []
        rest(both, data, "again", lambda s: None, lambda what, found: asked.append((what, len(found))) or True)
        self.assertEqual((asked, p.good()), ([("the code of its screens", p.FIRST // 4096)], 4), "asked once, of the place this file needs")

    def test_not_written_again_and_refused(self):
        r = FakePages()
        self.assertTrue(self.put(r, pages_part()))
        r.erased = r.programmed = 0
        self.assertTrue(self.put(r, pages_part()))
        self.assertTrue(self.put(r, []))
        self.assertEqual((r.erased, r.programmed), (0, 0))
        with self.assertRaisesRegex(Failed, "another build"):
            self.put(r, pages_part(99))
        r.mem[5000] ^= 1  # one bit: written again
        self.assertTrue(self.put(r, pages_part()) and r.good() == 4)
        r = FakePages(99)  # a new image over old pages, none in the file
        r.mem[:len(pages_part()[0])] = pages_part()[0]
        self.assertFalse(self.put(r, []))
        self.assertEqual((r.erased, r.programmed), (0, 0))
        r = FakePages()
        r.built_in = True
        self.assertTrue(self.put(r, pages_part()))
        self.assertEqual((r.erased, r.programmed), (0, 0))
        r = FakePages()
        r.mem[:] = (b"abc" * r.ROOM)[:r.ROOM]
        with self.assertRaisesRegex(Failed, "already some data"):
            self.put(r, pages_part())
        self.assertEqual((r.erased, r.programmed), (0, 0))

    def test_in_a_file(self):
        img = image(BUILD)
        st = struct.unpack("<I", img[-16:-12])[0]
        for more in (0, 1, 3):
            p = pages_part(st, more=more)
            data = img + part() + framed(p)
            self.assertEqual((check(data)[0], split(data), pages_of(data)), ([], (img, part()), p))
            for what, d, why in (("cut", data[:-1], "cut short"), ("something after it", data + b"\0", "cut short"), ("another build's", img + part() + framed(pages_part(99, more=more)), "another build"),
                                 ("damaged", data[:-9] + b"\0" + data[-8:], "damaged"), ("no fonts before them", img + part()[:-1] + framed(p), "fonts"),
                                 ("too long", img + part() + framed([p[0] + bytes(0x22000), *p[1:]]), "cut short"), ("a page changed", img + part() + framed([p[0][:-1] + b"\0", *p[1:]]), "belong together")):
                with self.subTest(what, more=more):
                    self.assertRegex("; ".join(check(d)[0]), why)
        # the second place's: gone, its head for another build or place, too long for it
        first, far = pages_part(st, more=1)
        body = far[24:]
        for what, more, why in (("gone", [], "belong together"), ("cut in its head", [far[:20]], "cut short"), ("another build's", [more_part(99, V090[1][0], body)], "another build"),
                                ("another place's", [more_part(st, 0x280000, body)], "doesn't know"), ("out of order", [more_part(st, V090[2][0], body), far], "doesn't know"), ("twice", [far, far], "doesn't know"), ("too long", [more_part(st, V090[1][0], body + bytes(0xF000))], "doesn't know"),
                                ("another page's bytes", [more_part(st, V090[1][0], body[:-1] + b"\0")], "belong together")):
            with self.subTest(what):
                self.assertRegex("; ".join(check(img + part() + framed([first, *more]))[0]), why)
        # some for the third place too, and the first page of all there: not taken for v0.89's
        for more, last in ((1, 1), (0, 1), (0, 4), (2, 2)):
            p = pages_part(st, more=more, last=last)
            data = img + part() + framed(p)
            self.assertEqual((check(data)[0], pages_of(data)), ([], p), (more, last))
        # v0.89's file, for its own place
        old = pages_part(st, at=V089[0])
        self.assertEqual(check(img + part() + framed(old))[0], [])
        self.assertTrue(check(img + part() + framed([old[0] + bytes(V089[1])]))[0])


class Whole(Nor):
    """All of the SPI flash as one radio's was dumped, and the firmware of the file last installed: v0.89, one with three places, or
    v0.106. It reads all of it, writes its own areas alone, and nothing of anybody else's may ever be written."""
    AT, ROOM = 0, 4 << 20
    BLANK = (range(0x0C6000, 0x0D2000), range(0x0F4000, 0x0FC000), range(0x343000, 0x352000), range(0x3DD000, 0x3FF000))
    STOCK = bytes((a >> 12 ^ a * 13 ^ a >> 5) & 0x7F for a in range(1 << 16)) * 64

    def __init__(self):
        super().__init__()
        self.mem[:] = self.STOCK
        for b in self.BLANK:
            self.mem[b.start:b.stop] = b"\xff" * len(b)

    def runs(self, data):
        """The firmware of `data` is installed and running."""
        first, *more = pages_of(data)
        self.at = home(first, more)
        self.fonts_at = V106_FONTS if self.at == V106 else (0x0F4000, 0x8000)
        self.places = [self.at] if self.at in (V106, V089) else list(V090)
        self.stamp, self.build = struct.unpack("<I", data[SLOT - 16:SLOT - 12])[0], wants(data)
        self.count = next(k for k in range(256) if struct.unpack_from("<I", first, 16 * k)[0] != self.stamp or 16 * k >= struct.unpack_from("<I", first, 8)[0] - self.at[0] > 0)
        return self

    def missing(self):
        """What this firmware finds missing: (its fonts, how many pages)."""
        at, room = self.fonts_at
        n, crc = struct.unpack_from("<II", self.mem, at + 24)
        letters = self.mem[at:at + 24] == b"FNMF\x01\0\0\0" + self.build and n <= room - 32 and zlib.crc32(self.mem[at + 32:at + 32 + n]) == crc
        good = 0
        for k in range(self.count):
            st, crc, a, m = struct.unpack_from("<4I", self.mem, self.at[0] + 16 * k)
            good += st == self.stamp and 0 < m <= 8192 and any(p <= a and a + m <= p + r for p, r in self.places) and zlib.crc32(self.mem[a:a + m]) == crc
        return not letters, self.count - good

    def ask(self, ty, p):
        if ty == DATA_READ and len(p) == 1 and not self.silent:
            letters, gone = self.missing()
            if p == b"\x82" and len(self.places) > 1:
                return 0, struct.pack("<4I", *V090[1], *V090[2])
            return {b"\x80": (0, struct.pack("<BII16s", not letters, *self.fonts_at, self.build)), b"\x81": (0, struct.pack("<BBIII", self.count - gone, self.count, *self.at, self.stamp))}.get(p, (3, b""))
        if ty == DATA_WRITE:
            a, n = struct.unpack_from("<I", p, 1)[0], len(p) - 5 or 4096
            assert any(at <= a and a + n <= at + room for at, room in [self.fonts_at, *self.places, *[(0x3AB000, 0x26000)][:self.at == V106]]), f"{n} bytes written at {a:#x}"
        return super().ask(ty, p)


class OneBlock(unittest.TestCase):
    """v0.106's one place for all an install writes, most of it in the voice prompts of the original firmware: up to it, cut at any write, and
    back to what was before."""
    SIZES = (1000,) * 10 + (3000, 1460) + (4096, 2222, 3333, 4096)
    ASKS = range(0x352000, 0x3DD000, 4096)  # what the owner is asked for, and a copy of which is saved: all of the prompts

    @classmethod
    def setUpClass(cls):
        def file(name, fonts, **k):
            img = image(BUILD, name)
            return img + part(n=fonts) + framed(pages_part(struct.unpack("<I", img[-16:-12])[0], **{"sizes": cls.SIZES, **k}))
        cls.new = file(b"v0.106", 30_000, at=V106[0])
        cls.newer = file(b"v0.107", 30_000, at=V106[0], sizes=(4000,) * 57)
        cls.v105 = file(b"v0.105", 30_000, more=2, last=4)
        cls.v089 = file(b"v0.89", 26_000, at=V089[0], sizes=(3400,) * 14)

    def asked(self):
        """An owner who says yes, and what they were asked."""
        found = []
        return found, lambda what, there: found.append((what, there)) or True

    def put(self, r, data, old=None, die=None, look=False):
        """An install of `data`: the running firmware's own look at the place first when asked for, then `data`'s own firmware takes the rest."""
        block = Block(old)
        if look:
            was = r.erased, r.programmed
            first_look(r.ask, data, block, lambda s: None)
            self.assertEqual((r.erased, r.programmed), was, "a look alone")
        r.runs(data).on_again()
        r.erases, r.die = [], die
        rest(r.ask, data, "again", lambda s: None, block=block)
        self.assertEqual(r.missing(), (False, 0))

    def radio(self, *files):
        """A radio that has had these, one after another; its owner said yes when asked."""
        r = Whole()
        for f in files:
            self.put(r, f, lambda what, there: True)
        r.on_again()
        return r

    def cuts(self, r):
        """Which writes of an install to stop at: each erase and what follows it, the first of each part, some of the rest."""
        n = r.erased + r.programmed
        return sorted({1, 2, n, *(e + d for e in r.erases for d in (0, 1, 2) if e + d <= n), *range(3, n, 41)})

    def test_the_first_look_changes_nothing(self):
        for before in ((self.v105,), (self.v089,), (self.v089, self.v105)):
            r = self.radio(*before)
            was = bytes(r.mem)
            for _ in range(2):
                with self.assertRaisesRegex(Failed, "already some data at 0x352000, and it was left as it is"):
                    first_look(r.ask, self.new, Block(), lambda s: None)
            found, yes = self.asked()
            block = Block(yes)
            first_look(r.ask, self.new, block, lambda s: None)
            self.assertTrue(block.ours(None), "not looked at twice")
            (what, there), = found
            self.assertEqual(there, {a: was[a:a + 4096] for a in self.ASKS}, "all of it given to be copied, nothing of this firmware's own")
            self.assertEqual((bytes(r.mem), r.missing()), (was, (False, 0)))
            # an older file has its own places: nothing to ask
            first_look(r.ask, self.v105, Block(), lambda s: None)
        # a radio that doesn't answer for it is looked at later
        r.silent, said = True, []
        first_look(r.ask, self.new, Block(), said.append)
        self.assertIn("after the install", said[0])

    def test_up_and_what_stays(self):
        for before in ((), (self.v089,), (self.v105,), (self.v089, self.v105)):
            with self.subTest(before=len(before)):
                r = self.radio(*before)
                was, (found, yes) = bytes(r.mem), self.asked()
                self.put(r, self.new, yes, look=bool(before))
                self.assertEqual([sorted(there) for _, there in found], [list(self.ASKS)], "asked once, for the screens and the letters")
                f, (p,) = split(self.new)[1], pages_of(self.new)
                want = bytearray(was)
                want[V106[0]:sum(V106)] = p.ljust(V106[1], b"\xff")
                want[V106_FONTS[0]:sum(V106_FONTS)] = f.ljust(V106_FONTS[1], b"\xff")
                self.assertEqual(bytes(r.mem), bytes(want), "everything else as it was: the older version's too")
                # the same again: nothing written. The next version: not asked again
                self.put(r, self.new)
                self.assertEqual((r.erased, r.programmed), (0, 0))
                self.put(r, self.newer, look=True)
                self.assertEqual(len(r.erases), V106[1] // 4096, "the letters are there already")

    def test_not_without_a_yes(self):
        for before in ((), (self.v105,)):
            r = self.radio(*before)
            was = bytes(r.mem)
            r.runs(self.new)
            said = []
            for old in (None, lambda what, there: said.append(sorted(there))):
                with self.assertRaisesRegex(Failed, "installed and works, but its fonts aren't on the radio .*left as it is.*; and some of its screens can't be opened .*left as it is"):
                    rest(r.ask, self.new, "again", lambda s: None, old)
                self.assertEqual((r.erased, r.programmed, bytes(r.mem), r.missing()), (0, 0, was, (True, len(self.SIZES))))
            self.assertEqual(said, [list(self.ASKS)], "a no is a no for both")

    def test_a_blank_block(self):
        # nobody's voice prompts there: nothing is asked, and the first sector of each part is all that is erased
        r = Whole()
        r.mem[0x343000:0x3AB000] = b"\xff" * 0x68000
        self.put(r, self.new)
        self.assertEqual(r.erased, 2)
        # a power cut in either of those leaves noise there: the next try is taken
        for die in (1, r.erases[1]):
            r = Whole()
            r.mem[0x343000:0x3AB000] = b"\xff" * 0x68000
            with self.assertRaises(Failed):
                self.put(r, self.new, die=die)
            self.put(r, self.new)

    def test_the_power_gone_in_any_write_on_the_way_up(self):
        for before in ((), (self.v105,)):
            r = self.radio(*before)
            start = bytes(r.mem)
            self.put(r, self.new, lambda what, there: True)
            letters = V106_FONTS[1] // 4096  # erased; the next write says whose the block is, even half done
            for die in self.cuts(r):
                with self.subTest(before=len(before), die=die):
                    r.mem[:] = start
                    with self.assertRaises(Failed):
                        self.put(r, self.new, lambda what, there: True, die=die)
                    self.assertNotEqual(r.missing(), (False, 0), "the radio says that something is missing")
                    r.on_again()
                    if die <= letters:  # some of the prompts are left and nothing says whose the block is: asked again, for what is left
                        cut = bytes(r.mem)
                        with self.assertRaisesRegex(Failed, "left as it is"):
                            self.put(r, self.new)
                        self.assertEqual(bytes(r.mem), cut)
                        self.put(r, self.new, lambda what, there: self.assertTrue(set(there) <= {0x343000, *self.ASKS}) or True)
                    else:
                        self.put(r, self.new)

    def test_the_power_gone_in_any_write_of_the_next_version(self):
        r = self.radio(self.v105, self.new)
        start = bytes(r.mem)
        self.put(r, self.newer)
        for die in self.cuts(r):
            with self.subTest(die=die):
                r.mem[:] = start
                with self.assertRaises(Failed):
                    self.put(r, self.newer, die=die)
                self.put(r, self.newer)

    def test_back_again(self):
        # to what was there before, and to a version this radio never had; cut anywhere; and up again. Nobody is asked anything
        for before, to in (((self.v105,), self.v105), ((), self.v105), ((self.v089, self.v105), self.v089), ((), self.v089)):
            r = self.radio(*before, self.new)
            start = bytes(r.mem)
            self.put(r, to)
            self.assertEqual(r.mem[V106_FONTS[0]:0x3DD000], start[V106_FONTS[0]:0x3DD000], "the block's letters, and what is after them")
            if before and to is self.v105:
                self.assertEqual(len(r.erases), sum(room for _, room in V090) // 4096)
            for die in self.cuts(r):
                with self.subTest(before=len(before), to=to is self.v089, die=die):
                    r.mem[:] = start
                    with self.assertRaises(Failed):
                        self.put(r, to, die=die)
                    self.put(r, to)
                    self.put(r, self.new, look=True)
                    if die % 5 == 0:  # or up at once from what the cut left
                        r.mem[:] = start
                        with self.assertRaises(Failed):
                            self.put(r, to, die=die)
                        self.put(r, self.new)

    def test_the_voice_prompts_put_back(self):
        for files in ((self.new,), (self.v105, self.newer), (self.v105, self.new, self.v105)):
            r = self.radio(*files)
            if files[-1] is self.v105:
                r.runs(self.new)  # (v0.105 itself doesn't write there)
            start = bytes(r.mem)
            voice(r.ask, r.STOCK, lambda s: None)
            want = bytearray(start)
            want[0x343000:0x344000], want[0x352000:0x3AB000] = b"\xff" * 4096, r.STOCK[0x352000:0x3AB000]
            self.assertEqual(bytes(r.mem), bytes(want))
            n = r.erased + r.programmed
            voice(r.ask, r.STOCK, lambda s: None)
            self.assertEqual(r.erased + r.programmed, n, "there already")
            # it is the original firmware's again: asked before the next install takes it
            with self.assertRaisesRegex(Failed, "left as it is"):
                self.put(r, self.new)
            for die in (1, 2, 3, 70, 900, n):
                r.mem[:] = start
                r.on_again()
                r.runs(self.new).die = die
                with self.assertRaises(Failed):
                    voice(r.ask, r.STOCK, lambda s: None)
                r.on_again()
                voice(r.ask, r.STOCK, lambda s: None)
                self.assertEqual(bytes(r.mem[0x352000:0x3DD000]), r.STOCK[0x352000:0x3DD000], die)
        for spi, why in ((r.STOCK[:-1], "nor a full backup"), (b"\xff" * (4 << 20), "nor a full backup"), (r.STOCK[:0x3D8000] + b"x" + r.STOCK[0x3D8001:], "at 0x3d8000, where this firmware never writes")):
            r.on_again()
            with self.assertRaisesRegex(Failed, why):
                voice(r.ask, spi, lambda s: None)
            self.assertEqual((r.erased, r.programmed), (0, 0))

    def saved(self, r, *files, look=True):
        """`files` installed with the owner's yes: the copies saved, as they are on the PC."""
        copies = []
        with tempfile.TemporaryDirectory() as d:
            def old(what, there):
                self.assertTrue(replace(what, there, lambda q: "yes", lambda s: None, d))
                (name,) = os.listdir(d)
                with open(os.path.join(d, name), "rb") as f:
                    copies.append(f.read())
                os.remove(os.path.join(d, name))
                return True
            for f in files:
                self.put(r, f, old, look=look)
        r.on_again()
        return copies

    def test_the_saved_copy_put_back(self):
        # what an install takes from a radio, stock before or an older version, is put back by the copy it saved alone
        for before in ((), (self.v105,), (self.v089, self.v105)):
            r = self.radio(*before)
            was = bytes(r.mem)
            (copy,) = self.saved(r, self.new, look=bool(before))
            self.assertEqual(self.saved(r, self.newer), [])
            start = bytes(r.mem)
            self.assertNotEqual(start[0x352000:0x3AB000], was[0x352000:0x3AB000])
            voice(r.ask, copy, lambda s: None)
            self.assertEqual(bytes(r.mem[0x352000:0x3DD000]), was[0x352000:0x3DD000])
            self.assertEqual(bytes(r.mem[0x343000:0x344000]), b"\xff" * 4096)
            self.assertEqual(bytes(r.mem[:0x343000]) + bytes(r.mem[0x3DD000:]), start[:0x343000] + start[0x3DD000:])
            n = r.erased + r.programmed
            voice(r.ask, copy, lambda s: None)
            self.assertEqual(r.erased + r.programmed, n, "there already")
            with self.assertRaisesRegex(Failed, "left as it is"):
                self.put(r, self.new)
            for die in (1, 2, 3, 70, 900, n):
                r.mem[:] = start
                r.on_again()
                r.runs(self.newer).die = die
                with self.assertRaises(Failed):
                    voice(r.ask, copy, lambda s: None)
                r.on_again()
                voice(r.ask, copy, lambda s: None)
                self.assertEqual(bytes(r.mem[0x352000:0x3DD000]), was[0x352000:0x3DD000], die)

    def test_more_than_one_copy(self):
        # an install whose first erases were cut asks again and saves what was left, a block the cut spoilt with it: so the oldest goes in
        # last. The boot picture's place has a copy of its own
        for die in (1, 5, 8, 9):
            r, copies = self.radio(self.v105), []
            was = bytes(r.mem)

            def old(what, there):
                with tempfile.TemporaryDirectory() as d:
                    self.assertTrue(replace(what, there, lambda q: "yes", lambda s: None, d))
                    with open(os.path.join(d, *os.listdir(d)), "rb") as f:
                        copies.append(f.read())
                return True
            with self.assertRaises(Failed):
                self.put(r, self.new, old, die=die, look=True)
            self.put(r, self.new, old)
            picture = {a: bytes(r.mem[a:a + 4096]) for a in range(0x3AB000, 0x3D1000, 4096)}
            old("its boot picture", picture)
            for a in picture:  # (another tool writes it: rt880_picture.py)
                r.mem[a:a + 4096] = b"P" * 4096
            self.assertGreaterEqual(len(copies), 2)
            for c in reversed(copies):
                r.on_again()
                voice(r.ask, c, lambda s: None)
            self.assertEqual(bytes(r.mem[0x352000:0x3DD000]), was[0x352000:0x3DD000])

    def test_consoles_copy(self):
        # it has all of the prompts, those that are never written over too: they have to be as on the radio
        for change in (0, 1):
            r = self.radio(self.v105, self.new)
            r.mem[0x3AB000:0x3D1000] = b"P" * 0x26000  # (a boot picture)
            blocks = [{"at": f"0x{a:06x}", "data": r.STOCK[a:a + 4096].hex()} for a in range(0x352000, 0x3DD000, 4096)]
            if change:
                blocks[-1]["data"] = "00" * 4096
            copy = json.dumps({"format": "rt880-old-data", "version": 1, "blocks": blocks}, indent=1).encode()
            if change:
                with self.assertRaisesRegex(Failed, "at 0x3dc000, where this firmware never writes: it isn't a copy of this radio's"):
                    voice(r.ask, copy, lambda s: None)
                self.assertEqual((r.erased, r.programmed), (0, 0))
            else:
                voice(r.ask, copy, lambda s: None)
                self.assertEqual(bytes(r.mem[0x352000:0x3DD000]), r.STOCK[0x352000:0x3DD000])

    def test_a_full_backup(self):
        r = self.radio(self.v105)
        link = types.SimpleNamespace(ask=r.ask, read=lambda a, n: r.ask(DATA_READ, struct.pack("<BIB", 0, a, n))[1])
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.880spi")
            rt880_link.full(link, path, say=lambda s: None)
            with open(path, "rb") as f:
                spi = f.read()
            self.assertEqual(spi, bytes(r.mem))
            with self.assertRaisesRegex(SystemExit, "already there"):
                rt880_link.full(link, path)
            good = link.read
            link.read = lambda a, n: bytes(n) if a == 0x9000 else good(a, n)  # (the cable spoilt a piece)
            with self.assertRaisesRegex(SystemExit, "0x009000 .*nothing saved"):
                rt880_link.full(link, path + "2", say=lambda s: None)
            self.assertEqual(os.listdir(d), ["x.880spi"])
        self.put(r, self.new, lambda what, there: True)
        voice(r.ask, spi, lambda s: None)
        self.assertEqual(bytes(r.mem[0x352000:]), spi[0x352000:])

    def test_a_copy_that_isnt_one(self):
        r = self.radio(self.v105, self.new)
        block = lambda at, n=4096: b'{"format": "rt880-old-data", "version": 1, "blocks": [{"at": "%#08x", "data": "%s"}]}' % (at, b"41" * n)  # noqa: E731
        for copy, why in ((b"{", "damaged"), (b"{}", "damaged"), (block(0x352000)[:-9], "damaged"), (block(0x352000, 4095), "damaged"), (block(0x352001), "damaged"),
                          (block(0x352000).replace(b"old-data", b"new-data"), "damaged"), (b'{"format": "rt880-old-data", "version": 1, "blocks": []}', "damaged"),
                          (block(4 << 20), "damaged"), (block(-4096), "damaged"),
                          (block(0x0), "at 0x000000, where this firmware never writes"), (block(0x3D1000), "at 0x3d1000, where"), (block(0x3DD000), "0x3dd000, where"), (block(0x0F4000), "0x0f4000, where")):
            r.on_again()
            with self.assertRaisesRegex(Failed, why):
                voice(r.ask, copy, lambda s: None)
            self.assertEqual((r.erased, r.programmed), (0, 0))
        # an older firmware is running: it has no way to write there, and its own place isn't touched
        r = self.radio(self.v105)
        r.runs(self.v105)
        for data in (block(0x352000), r.STOCK):
            with self.assertRaisesRegex(Failed, "before v0.106"):
                voice(r.ask, data, lambda s: None)
            self.assertEqual((r.erased, r.programmed), (0, 0))

    def test_what_the_owner_is_told(self):
        said, found = [], {a: b"\x80" * 4096 for a in self.ASKS}
        self.assertFalse(replace("the code of its screens", found, lambda q: "no", said.append))
        self.assertRegex(said[0], "139 blocks of 4 KB, the first at 0x352000")
        self.assertRegex(said[0], "original firmware keeps its voice prompts")
        self.assertRegex(said[0], "put back \\(--voice\\), from the copy this saves")
        self.assertRegex(said[0], "keep it, this tool can put it back")
        self.assertRegex(said[0], "The copy has all of them")
        replace("its boot picture", {a: b"\x80" * 4096 for a in range(0x3AB000, 0x3D1000, 4096)}, lambda q: "no", said.append)
        self.assertRegex(said[-1], "38 blocks .*\n.*voice prompts(.|\n)*this tool can put it back")
        self.assertNotIn("all of them", said[-1])
        replace("the code of its screens", {0x3DD000: b"x" * 4096}, lambda q: "no", said.append)
        self.assertRegex(said[-1], "no tool here puts that back")
        self.assertNotIn("settings or records", said[0])
        self.assertTrue(all(a in VOICE for a in self.ASKS))

    def test_in_a_file(self):
        self.assertEqual([check(f)[0] for f in (self.new, self.newer, self.v105, self.v089)], [[]] * 4)
        self.assertEqual([home(f[0], f[1:]) for f in map(pages_of, (self.new, self.newer, self.v105, self.v089))], [V106, V106, V090[0], V089])
        img, (p,) = self.new[:SLOT] + split(self.new)[1], pages_of(self.new)
        stamp = struct.unpack("<I", p[:4])[0]
        for what, parts, why in (("too long", [p + bytes(V106[1])], "cut short"), ("a page changed", [p[:-1] + b"\0"], "belong together"), ("a further place", [p, more_part(stamp, V090[1][0], b"abcd")], "cut short|belong together|doesn't know")):
            with self.subTest(what):
                self.assertRegex("; ".join(check(img + framed(parts))[0]), why)
        self.assertRegex("; ".join(check(self.new[:-1])[0]), "cut short")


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
