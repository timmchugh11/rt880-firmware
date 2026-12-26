#!/usr/bin/env python3
"""tools/pages.py's own checks: the last build with each of its rules broken, one at a time; every break has to be found.

  python tools/test_pages.py REPRO.tar      # tools/build.py runs this after tools/pages.py

What is broken: the graph of what refers to what, the final bytes, the source's table. The compiler isn't run again.
"""
import contextlib
import io
import pathlib
import re
import struct
import sys
import tempfile
import types
import unittest
import zlib
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import pages as P  # noqa: E402
import rt880_slot as slot  # noqa: E402

LINK = P.ROOT / "target/radio/link"


class Rules(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.table, cls.area, cls.size, *_ = P.units()
        cls.d = next(LINK.iterdir())
        cls.o = P.Obj(next(cls.d.rglob("rt880_radio*.rcgu.o")))
        cls.own, cls.names, bad = P.split(cls.o, cls.table)
        assert not bad, bad
        cls.im = P.Image(cls.d / "out.elf")
        cls.code = {u: cls.im.e.get_section_by_name(".page_" + u).data() for u in cls.own}
        cls.entries = {v for u in cls.names for n in cls.names[u] for v, _ in cls.im.addr[n]}

    # ---- who refers to whom ----
    def inner(self, u):
        """A page's function that isn't its entry."""
        entry = {self.o.by[n] for n in self.names[u]}
        return min(i for i in self.own[u] - entry if self.o.exec[i])

    def find(self, pattern):
        return next(i for n, i in self.o.by.items() if re.search(pattern, n))

    def with_edge(self, a, b):
        """What split says when `a` refers to `b` too."""
        had = b in self.o.edges[a]
        self.assertFalse(had, "that reference is there already")
        self.o.edges[a].add(b)
        try:
            return " / ".join(P.split(self.o, self.table)[2])
        finally:
            self.o.edges[a].remove(b)

    def test_nothing_wrong_in_the_build_itself(self):
        self.assertEqual(P.split(self.o, self.table)[2], [])
        for u in self.own:
            self.assertEqual(P.relocations(self.o, self.im, u, self.own[u], self.code[u])[0], [])
        self.assertEqual(P.addresses(self.im, self.code, self.area, self.size, self.entries), [])
        self.assertEqual(P.pointers(self.d / "out.elf"), [])

    def test_a_page_called_without_asking(self):
        menu = self.find(r"9rt880_app4menu4draw$")
        for u in self.own:
            for n in self.names[u]:
                self.assertIn("doesn't ask overlay::ready", self.with_edge(menu, self.o.by[n]), n)

    def test_the_image_or_another_page_refers_into_a_page(self):
        a, b = "counter", "heard"
        # what the image uses too is no longer that page's own, so no build can have such a reference: it goes to the image
        was = {self.o.name[i] for i in self.own[a]}
        self.o.edges[self.find(r"9rt880_app4menu4draw$")].add(self.inner(a))
        try:
            own, _, bad = P.split(self.o, self.table)
            self.assertNotIn(self.inner(a), own[a])
            self.assertLess(len(own[a]), len(was))
            self.assertEqual(bad, [])
        finally:
            self.o.edges[self.find(r"9rt880_app4menu4draw$")].remove(self.inner(a))
        # a page's entry called from another page
        self.assertRegex(self.with_edge(self.inner(b), self.o.by[min(self.names[a])]), "counter: (called from|its own)")

    def test_a_page_that_reaches_the_loader(self):
        for name in (r"9rt880_app7overlay5ready$", r"3App11draw_screen$"):
            for u in self.own:
                i = max(i for i in self.own[u] if self.o.exec[i])
                self.assertIn(f"{u}: it can reach the loader", self.with_edge(i, self.find(name)))

    def test_an_address_that_is_only_called(self):
        """ldr r5, then blx r5, and what comes after it on each way."""
        for yes, *after in (
            (True, 0xE000, 0x2D02, 0x2500, 0x4770),  # b over a cmp r5, which another way comes to with something else in r5
            (False, 0xE000, 0x2500, 0x6005, 0x4770),  # b over a movs r5 to a str r5
            (False, 0xE7FF, 0x2D02, 0x2500, 0x4770),  # b to the cmp
            (False, 0xD000, 0x2D02, 0x2500, 0x4770),  # beq: the cmp is read when it isn't taken
            (False, 0xD000, 0xE000, 0x6005, 0x4770),  # and the str when it is
            (True, 0xBF08, 0x2500, 0x47A8, 0x4770),  # only sometimes another (it eq), and called again
            (False, 0xBF08, 0x2500, 0x6005, 0x4770),
        ):
            code = struct.pack("<8H", 0x4D02, 0x47A8, *after, 0, 0)
            self.assertEqual(P.called(code, 0), yes, after)
        self.assertFalse(P.called(struct.pack("<6H", 0x4902, 0xF000, 0xF800, 0x2100, 0x4770, 0), 0))  # ldr r1, bl: given to it
        self.assertFalse(P.called(struct.pack("<6H", 0x4D02, 0x2500, 0x4770, 0, 0, 0), 0))  # never called

    def test_what_can_load_a_page_handed_on_by_its_address(self):
        with mock.patch.object(P, "HANDED", {}):
            bad = P.split(self.o, self.table)[2]
        # (whether a call goes through a register is the compiler's choice, so not each of HANDED is in every build)
        self.assertTrue(bad and all(any(re.search(p.rstrip("$"), b) for p in P.HANDED) for b in bad), bad)
        self.assertRegex(" ".join(bad), "4link.*6handle")
        # a function that is only called now, its address in a constant
        every, f = self.o.reach(self.o.roots()), self.find(r"3App11draw_screen$")
        self.assertNotIn(f, P.handed_on(self.o, every))
        i = next(i for i in every if self.o.name[i].startswith(".rodata") and self.o.rel[i])
        sym = next(y for y in self.o.syms if y["st_shndx"] == f and y["st_info"]["type"] == "STT_FUNC")
        self.o.rel[i].append((0, 2, sym))
        try:
            self.assertIn("draw_screen can load a page and is handed on", " ".join(P.split(self.o, self.table)[2]))
        finally:
            self.o.rel[i].pop()

    def test_an_interrupt_that_reaches_what_it_must_not(self):
        # (a receive-only build has no key-up: its `tx_on` only refuses, and the compiler leaves nothing of it)
        keys = [n for n in self.o.by if re.search(r"2Rx5tx_on$", n)]
        for who in (r"^SysTick$", r"^PendSV$", r"11rt880_radio8tmr6_irq$", r"11rt880_radio10usart6_irq$", r"11rt880_radio5crash$"):
            for what in (r"9rt880_app7overlay5ready$", r"3App11draw_screen$", r"8SpiFlash\w+5Flash4read$", *keys):
                self.assertIn("an interrupt can reach", self.with_edge(self.find(who), self.find(what)), (who, what))
            self.assertIn("an interrupt can reach", self.with_edge(self.find(who), self.o.by[min(self.names["scope_draw"])]))

    # ---- a pointer that outlives its page ----
    def test_a_static_that_can_hold_a_pages_pointer(self):
        got, n = P.held(self.d / "out.elf")
        self.assertGreater(n, 40)
        self.assertEqual(set(got), set(P.HELD), "HELD says what is there, and no more")
        for p in got:
            with mock.patch.dict(P.HELD):
                del P.HELD[p]
                self.assertRegex(" ".join(P.pointers(self.d / "out.elf")), re.escape(p))

    # ---- the final bytes ----
    def test_every_kind_of_address_spoiled_in_every_page(self):
        kinds = set()
        for u in self.own:
            base, seen = self.im.e.get_section_by_name(".page_" + u)["sh_addr"], set()
            for i in self.own[u]:
                if self.o.name[i] not in self.im.place:
                    continue  # (the linker kept another of the same bytes for it, --icf: that one is here too)
                for off, ty, sy in self.o.rel[i]:
                    # (one of each kind; a merged constant's word is a kind of its own)
                    kind = (ty, sy["st_info"]["type"] == "STT_SECTION")
                    if kind in seen:
                        continue
                    seen.add(kind)
                    b = bytearray(self.code[u])
                    # the lowest bits of the target: 4 in a word, a halfword's in a branch and in a move
                    k = self.im.place[self.o.name[i]][1] + off - base + (0 if ty == 2 else 2)
                    b[k] ^= 4
                    self.assertTrue(P.relocations(self.o, self.im, u, self.own[u], bytes(b))[0], (u, kind))
            kinds |= seen
        self.assertGreaterEqual({ty for ty, _ in kinds}, {2, 10})

    def test_the_wrong_page_in_the_window(self):
        a, b = "counter", "heard"
        im = types.SimpleNamespace(e=self.im.e, addr=self.im.addr, peek=self.im.peek, place=dict(self.im.place))
        i = self.inner(a)
        im.place[self.o.name[i]] = (".page_" + b, self.im.place[self.o.name[i]][1])
        self.assertIn("isn't in it", " ".join(P.relocations(self.o, im, a, self.own[a], self.code[a])[0]))

    def test_an_address_in_the_window_that_isnt_the_loaded_pages(self):
        # the image's code and constants, and a page's own, checked with a window that begins 0x40 later: what was right isn't
        self.assertTrue(P.addresses(self.im, self.code, self.area, self.size, set()), "the dispatchers' calls are seen")
        short = {u: p[: len(p) // 2] for u, p in self.code.items()}
        self.assertTrue(P.addresses(self.im, short, self.area, self.size, self.entries), "a branch past a page's end is seen")
        # a constant of the image that points into the window
        real = self.im.e.get_section_by_name(".rodata")
        word = struct.pack("<I", self.area + 0x101)
        fake = mock.Mock(wraps=real)
        fake.data = lambda: word + real.data()[4:]
        fake.__getitem__ = lambda s, k: real[k]
        fake.__getitem__ = mock.Mock(side_effect=lambda k: real[k])
        e = types.SimpleNamespace(get_section_by_name=lambda n: fake if n == ".rodata" else self.im.e.get_section_by_name(n))
        im = types.SimpleNamespace(e=e, runs=self.im.runs, consts=self.im.consts)
        self.assertIn("the image: a constant", " ".join(P.addresses(im, self.code, self.area, self.size, self.entries)))

    # ---- the whole tool, with less room ----
    def test_too_long(self):
        long = max(len(p) for p in self.code.values())
        t = P.units()
        small = [(t[3][0][0], 40000), (t[3][1][0], 20000)]
        broken = (((t[0], t[1], long - 1, *t[3:]), "more than the window's"), ((*t[:3], small, t[4]), "more than their places take (40000 and 20000)"), ((*t[:4], t[4] + 1), "text fonts"))
        for k, (changed, says) in enumerate(broken):
            tmp = P.ROOT / f"target/radio/broken/{k}"
            out = tmp / "pages.bin"
            tmp.mkdir(parents=True, exist_ok=True)
            with mock.patch.object(P, "units", lambda c=changed: c), mock.patch.object(sys, "argv", ["pages.py", REPRO, str(tmp / "raw.bin"), str(out)]):
                with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(SystemExit) as x:
                    P.main()
            self.assertIn(says, str(x.exception.code))
            self.assertFalse(out.exists(), "nothing is written")

    # ---- where they go on the SPI flash ----
    def test_the_third_place_is_filled_last(self):
        items = [bytes((k * 7 ^ n) & 0xFF for k in range(n)) for n in (4096, 3999, 4090, 1000, 3000, 2001)]
        order = [4, 5, 0, 1, 2, 3]
        lay = lambda *rooms: P.lay(0x1234, [(at, room) for (at, _), room in zip(slot.PLACES, rooms)], items, order)  # noqa: E731
        # what needs two is what it was when there were two
        self.assertEqual(lay(0x3000, 0xF000, 0xC000), lay(0x3000, 0xF000))
        parts = lay(0x3000, 0x1100, 0xC000)
        self.assertEqual([slot.more_at(p) for p in parts[1:]], [0x343000, 0x0C6000])
        where = [next(i for i, (at, room) in enumerate(slot.PLACES) if at <= struct.unpack_from("<I", parts[0], 16 * k + 8)[0] < at + room) for k in range(6)]
        self.assertEqual(where, [0, 1, 2, 0, 0, 0])
        f = bytes(slot.SLOT - 16) + struct.pack("<I", 0x1234) + bytes(12) + slot.framed(parts)
        self.assertEqual((slot.pages_of(f), slot.pages_problem(f)), (parts, None))
        self.assertIsNone(lay(0x3000, 0x1100, 0x1000))

    def test_a_second_place_for_what_the_first_has_no_room_for(self):
        items = [bytes((k * 7 ^ n) & 0xFF for k in range(n)) for n in (4096, 3999, 4090, 1000, 3000, 2001)]
        order = [4, 5, 0, 1, 2, 3]
        for rooms, second in (((0x22000, 0xF000), []), ((0x4000, 0xF000), [2]), ((0x3000, 0xF000), [1, 2]), ((0x1000, 0xF000), [5, 0, 1, 2]), ((0x4000, 4000), None)):
            with self.subTest(rooms):
                places = [(at, room) for (at, _), room in zip(slot.PLACES, rooms)]
                parts = P.lay(0x1234, places, items, order)
                if second is None:
                    self.assertIsNone(parts)
                    continue
                self.assertEqual(len(parts), 2 if second else 1)
                self.assertTrue(all(len(p) <= room for p, room in zip(parts, rooms)))
                for k, p in enumerate(items):
                    st, crc, a, n = struct.unpack_from("<4I", parts[0], 16 * k)
                    at, part = (places[1][0], parts[1]) if k in second else (places[0][0], parts[0])
                    self.assertEqual((st, a % 4, n, part[a - at :][: len(p)]), (0x1234, 0, len(p) + -len(p) % 4, p))
                    self.assertEqual(crc, zlib.crc32(part[a - at :][:n]))
                # as a file has them
                f = bytes(slot.SLOT - 16) + struct.pack("<I", 0x1234) + bytes(12) + slot.framed(parts)
                self.assertEqual((slot.pages_of(f), slot.pages_problem(f)), (parts, None))

    # ---- the source's table ----
    def table_with(self, changes):
        files = {f: (P.ROOT / "app/src" / f).read_text(encoding="utf-8") for f in ("overlay.rs", "lib.rs")}
        for f, old, new in changes:
            self.assertEqual(files[f].count(old), 1, old)
            files[f] = files[f].replace(old, new)
        with tempfile.TemporaryDirectory() as tmp:
            for f, t in files.items():
                p = pathlib.Path(tmp) / "app/src" / f
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text(t, encoding="utf-8")
            with mock.patch.object(P, "ROOT", pathlib.Path(tmp)):
                return P.units()

    # ---- the start's own check ----
    def test_the_first_check_is_at_the_images_very_start(self):
        """radio/src/whole.rs: what a cut image needs to say so and start the loader, in its first blocks, nothing of it elsewhere."""
        s, bad = P.firsts(self.o)
        self.assertEqual(bad, [])
        said = [self.o.name[i] for i in s if re.search("5whole(6say_so|5first|4TEXT)|12start_loader", self.o.name[i])]
        self.assertEqual(len(said), 4, said)
        base = min(self.im.addr["__vector_table"])[0]
        for i in s:
            sec, a = self.im.place[self.o.name[i]]
            self.assertTrue(sec == ".text" and base <= a and a + self.o.sec[i]["sh_size"] <= base + 4096, (self.o.name[i], sec, hex(a)))
        # a call of what is in another object (memcpy), a first value or a variable in the RAM
        i, away = next((i, r) for i in range(len(self.o.sec)) for r in self.o.rel[i] if r[1] == 10 and r[2]["st_shndx"] == "SHN_UNDEF")
        self.o.rel[s[-1]].append(away)
        try:
            self.assertIn(away[2].name, " ".join(P.firsts(self.o)[1]))
        finally:
            self.o.rel[s[-1]].pop()
        ram = self.find(r"5whole5WHOLE")
        self.o.edges[s[0]].add(ram)
        try:
            self.assertIn(self.o.name[ram], " ".join(P.firsts(self.o)[1]))
        finally:
            self.o.edges[s[0]].remove(ram)

    def test_an_image_whose_last_block_looks_never_written(self):
        """A whole one that ends in a block of 0xFF would be sent to the bootloader at every start."""
        start, limit = min(self.im.addr["__vector_table"])[0], min(self.im.addr["__veneer_limit"])[0]
        img = (LINK.parent / "rt880-radio.bin").read_bytes()
        self.assertEqual(P.ends(img, start, limit), [])
        last = len(img) - 1 & ~1023
        for n, bad in ((1, True), (1000, True), (1024, True), (0, False)):  # (0: it ends with the block before)
            self.assertEqual("nothing but 0xFF" in " ".join(P.ends(img[:last] + b"\xff" * n, start, start + last + n)), bad, n)
        self.assertEqual(P.ends(img[:last] + b"\xff" * 700 + b"\0", start, start + last + 701), [])
        self.assertIn("__veneer_limit", " ".join(P.ends(img, start, limit + 32)))

    def test_the_table_of_screens(self):
        n = len(self.table)
        self.assertEqual(len(self.table_with([])[0]), n)
        broken = {
            "a number twice": [("overlay.rs", "Screen::Save => Some(9),", "Screen::Save => Some(8),")],
            "PAGES not the count": [("overlay.rs", f"pub const PAGES: u8 = {n};", f"pub const PAGES: u8 = {n + 1};")],
            "a screen that shares its code left in the image": [("overlay.rs", "Screen::Events | Screen::Event =>", "Screen::Events =>")],
            "one function in two pages": [("overlay.rs", "Screen::Events | Screen::Event => Some(15),", "Screen::Events => Some(15),"), ("overlay.rs", "Screen::Dtmf | Screen::DtmfMems => Some(11),", "Screen::Dtmf | Screen::DtmfMems | Screen::Event => Some(11),")],
            "a place the installers don't know": [("overlay.rs", "(0x34_3000, 0xF000)", "(0x34_4000, 0xE000)")],
            "a screen no dispatcher knows": [("overlay.rs", "Screen::Save => Some(9),", "Screen::Nothing => Some(9),")],
            "an arm this can't read": [("overlay.rs", "Screen::Save => Some(9),", "Screen::Save if s.x() => Some(9),")],
        }
        for what, change in broken.items():
            with self.assertRaises(SystemExit, msg=what):
                self.table_with(change)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    REPRO = sys.argv.pop(1)
    unittest.main(warnings="ignore")
