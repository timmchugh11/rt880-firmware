#!/usr/bin/env python3
"""The deepest the radio's stack can go, worked out from the build: the main loop's worst chain of calls, the interrupts and a
crash on top, against the room there is.

  python tools/stack_report.py [LINK.tar [IMAGE.elf]]   # target/radio/link.tar and rt880-radio.elf, as tools/build.py leaves them
                                                        # (link-bench.tar after --bench); -q: the figures alone

It reads the object the last link is made of, before tools/pages.py puts the pages apart: there each page's functions have a place
and a name of their own. (In the finished image sixteen pages lie at one address.) Then:

- Each function's own frame is the compiler's figure (-Zemit-stack-sizes); for the shared pieces it cuts out (OUTLINED_...) and for
  assembly, what they push.
- Direct calls and tail calls are followed (a tail call's caller has given its frame back).
- A call through a register goes to where it can go: a trait object's method to that slot of every vtable that isn't a panel's or a
  closure's; a function or a closure it was handed, to those its callers take the address of. For
  the drawing the kind of panel is followed down the chain, because Ferrite's canvas runs each picture up to three ways: onto the
  display itself (L), into a recording (R) and out of that into a band's buffer (B), or into Console's readback (T). Without that
  a closure calls every other one and the answer is a multiple of the truth.
- What it can't follow is listed under "Not followed" and NOT counted: a new line there wants a look, and a line in AFTER.
- A function that calls itself again, over others too, is counted three times at most, and listed.

So: an upper bound where the calls are known, not a proof. The radio's own high-water mark (tools/rt880_stack.py) must stay below it.
Exit code 1 when less than 4 KB (what the firmware's own guard keeps, STACK_GUARD) would be left.
"""
import collections
import functools
import pathlib
import re
import struct
import subprocess
import sys
import tarfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from pages import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs, ELFFile, Obj, units  # noqa: E402
from size_report import llvm  # noqa: E402

GUARD = 4096
BIG = 1536  # a frame worth a look
FRAME = 104 + 4  # what the core stacks for an interrupt with the FPU's registers, and a word to align it
BL, JUMPS = 10, (30, 51)  # relocations: R_ARM_THM_CALL; R_ARM_THM_JUMP24, _JUMP19
C = "ferrite_ui::canvas::"
# The canvas's bodies that run a closure they are given. region() draws straight through when the panel is a listener, a recording
# or a band, and only for the display goes to band_out; fresh() and over() return at once for those.
CANVAS = {C + x for x in ("region", "band_out", "bands", "over", "band_over", "fresh", "replay", "band_rec", "cover")}
LEAF = {
    "L": "<rt880_radio::Lcd as ferrite_ui::panel::Panel>::",
    "T": "<rt880_app::readback::Listener as ferrite_ui::panel::Panel>::",
    "R": "<ferrite_ui::canvas::Rec as ferrite_ui::panel::Panel>::",
}
BAND, ANY = "<ferrite_ui::canvas::Band as ferrite_ui::panel::Panel>::", "<rt880_app::draw::AnyPanel as ferrite_ui::panel::Panel>::"
# Calls through a stored function: where each goes. (The bootloader's start never comes back, on a stack of its own.)
READER = ["rt880_radio::font_read"]
AFTER = {
    "ferrite_core::part::read_body": READER,
    "ferrite_core::part::check": READER,
    "ferrite_ui::gfx::text_rows_spi": READER,
    "ferrite_ui::textpix::read": READER,
    "<rt880_app::link::Link>::poll": ["rt880_radio::debug", "<rt880_radio::Uart as rt880_app::link::Port>::write"],
    "rt880_radio::enter_loader": [],
}


def run(tool, *args):
    return subprocess.run([llvm(tool), *map(str, args)], capture_output=True, text=True, check=True).stdout


class Graph(Obj):
    """The object's functions: each one's name, frame and calls."""

    def __init__(self, path):
        super().__init__(path)
        last = lambda *a: [x.split(None, 2)[-1] for x in run("llvm-nm", "--no-sort", *a, path).splitlines()]  # noqa: E731
        plain = {a.split()[-1]: b[2:] if b[1:2] == " " else b for a, b in zip(last(), last("-C"))}
        self.called = {}
        for y in self.syms:
            if isinstance(y["st_shndx"], int) and y["st_info"]["type"] in ("STT_FUNC", "STT_OBJECT") and y.name:
                self.called.setdefault(y["st_shndx"], plain.get(y.name, y.name))
        self.stated = collections.defaultdict(int)
        for m in re.finditer(r"Functions?: \[([^\]]*)\]\s*(?:Stack )?Size: (0x[0-9A-Fa-f]+|\d+)", run("llvm-readobj", "--stack-sizes", path)):
            for i in (self.by[n.strip()] for n in m[1].split(", ") if n.strip() in self.by):
                self.stated[i] = max(self.stated[i], int(m[2], 0))
        maps = collections.defaultdict(list)
        for y in self.syms:
            if y.name[:2] in ("$t", "$d") and isinstance(y["st_shndx"], int):
                maps[y["st_shndx"]].append((y["st_value"], y.name[1]))
        self.md = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
        self.calls, self.tails, self.through, self.refs, self.pushed = {}, {}, {}, {}, {}
        for i in range(len(self.sec)):
            if self.alloc[i] and self.exec[i]:
                self.read(i, sorted(maps[i]) or [(0, "t")])

    def read(self, i, spans):
        data, calls, tails, through, pushed = self.sec[i].data(), [], [], [], 0
        rel = {off: (ty, sy["st_shndx"]) for off, ty, sy in self.rel[i] if isinstance(sy["st_shndx"], int)}
        recent = []
        for k, (a, t) in enumerate(spans):
            for ins in self.md.disasm(data[a : spans[k + 1][0] if k + 1 < len(spans) else len(data)], a) if t == "t" else ():
                mn, op = ins.mnemonic, ins.op_str
                ty, to = rel.get(ins.address, (0, 0))
                if ty == BL or ty in JUMPS:
                    (calls if ty == BL else tails).append(to)
                elif mn == "blx" or (mn.startswith("bx") and op != "lr"):
                    through.append((self.slot(op, recent), mn != "blx"))
                if mn.startswith("push") or (mn.startswith("stmdb") and op.startswith("sp!")):
                    pushed += 4 * (op.count(",") + 1 + sum(int(b) - int(a) for a, b in re.findall(r"r(\d+)-r(\d+)", op)) - ("sp!" in op))
                if m := re.match(r"sp(?:, sp)?, #(0x[0-9a-f]+|\d+)$", op) if mn.startswith("sub") else re.search(r"\[sp, #-(0x[0-9a-f]+|\d+)\]!", op):
                    pushed += int(m[1], 0)
                recent = [*recent[-13:], (mn, op)]
        self.calls[i], self.tails[i], self.through[i], self.pushed[i] = calls, tails, through, pushed
        self.refs[i] = {t for ty, t in rel.values() if ty != BL and ty not in JUMPS}

    def slot(self, reg, recent):
        """The offset the called address was loaded from, just before: which method of a vtable."""
        for mn, op in reversed(recent):
            if mn == "ldrd" and op.split(", ")[1] == reg:
                m = re.search(r"\[\w+(?:, #((?:0x)?[0-9a-f]+))?\]", op)
                return int(m[1] or "0", 0) + 4 if m else None
            if op.startswith(reg + ","):
                m = re.search(r"\[(\w+)(?:, #(-?(?:0x)?[0-9a-f]+))?\]", op) if mn.startswith("ldr") else None
                return None if not m or m[1] in ("sp", "pc") else int(m[2] or "0", 0)
        return None

    def nm(self, i):
        return self.called.get(i) or self.name[i]

    def cut(self, i):
        return self.nm(i).startswith("OUTLINED")

    def frame(self, i):
        return self.stated[i] if i in self.stated else self.pushed.get(i, 0)


class Bound:
    """The worst chain from a function, for the panel under it (L, T, R, B; x: a panel nothing is done on) and how many bands
    deep it draws straight through, with the closures and functions its caller made for it."""

    def __init__(self, g):
        self.g, self.by = g, collections.defaultdict(list)
        for i in g.calls:
            self.by[g.nm(i)].append(i)
        self.consts, self.vtables, self.slots = {}, set(), collections.defaultdict(set)
        panel = collections.defaultdict(collections.Counter)
        for i in range(len(g.sec)):
            fns = {off: sy["st_shndx"] for off, ty, sy in g.rel[i] if ty == 2 and sy["st_shndx"] in g.calls} if g.alloc[i] and not g.exec[i] else {}
            if not fns:
                continue
            self.consts[i] = fns
            b = g.sec[i].data()  # a vtable: drop (or 0), size, align, the methods
            if len(b) >= 16 and len(b) % 4 == 0 and struct.unpack_from("<I", b, 8)[0] in (1, 2, 4, 8) and 4 not in fns and 8 not in fns and 12 in fns:
                self.vtables.add(i)
                mine = [(off, m[1]) for off, f in fns.items() if (m := re.search(r"panel::Panel>::(\w+)$", g.nm(f)))]
                for off, n in mine:
                    panel[off][n] += 1
                if not mine and not self.shuts(i):
                    for off, f in fns.items():
                        self.slots[off].add(f)
        self.panel = {off: c.most_common(1)[0][0] for off, c in panel.items()}
        self.memo, self.on, self.again, self.lost = {}, [], set(), collections.Counter()
        self.like, self.made, self.handed = functools.cache(self.like), functools.cache(self.made), functools.cache(self.handed)
        self.callers = collections.defaultdict(set)
        for i in g.calls:
            for t in g.calls[i] + g.tails[i]:
                self.callers[t].add(i)

    def like(self, rx):
        return [i for n, v in self.by.items() if re.search(rx, n) for i in v]

    def shuts(self, t):
        """Whether this vtable is a closure's."""
        return any("FnMut" in self.g.nm(f) or "{closure" in self.g.nm(f) for f in self.consts[t].values())

    def handed(self, i):
        """What the functions that call this one take the address of, or make a closure of: what it may be handed to call."""
        seen, todo, out = {i}, [i], set()
        while todo:
            for c in self.callers[todo.pop()] - seen:
                seen.add(c)
                if self.g.cut(c):
                    todo.append(c)
                else:
                    out |= set().union(*self.made(c))
        return out

    def made(self, i):
        """The functions whose addresses this one takes (its cut-out pieces too), and those of the closures it makes."""
        plain, tables, seen, todo = set(), set(), {i}, [i]
        while todo:
            k = todo.pop()
            for t in self.g.refs[k]:
                if t in self.g.calls:
                    plain.add(t)
                elif t in self.vtables:
                    tables.add(t)
                elif t in self.consts:
                    plain |= set(self.consts[t].values())
            new = {t for t in self.g.calls[k] + self.g.tails[k] if self.g.cut(t)} - seen
            seen |= new
            todo += new
        return frozenset(plain), frozenset(f for t in tables if self.shuts(t) for off, f in self.consts[t].items() if off >= 12)

    def panels(self, method, mode, deep):
        """Who answers a dyn Panel's method."""
        if deep > 0:
            return [(x, mode, deep - 1) for x in self.by[BAND + method]]
        out = [(x, mode, -1) for x in self.by[ANY + method]] if deep == 0 and mode in "LT" else []
        if mode in LEAF:
            return out + [(x, mode, -1) for x in self.by[LEAF[mode] + method]]
        return out + ([(x, mode, -1) for x in self.by[BAND + method]] if deep == 0 else [])

    def next(self, i, mode, deep, shut, given):
        """(callee, mode, depth, closures, functions, a tail call or not) for each call."""
        g, n, out = self.g, self.g.nm(i), []
        plain, closures = self.made(i)
        if g.cut(i):
            plain, closures = plain | given, closures | shut
        none = frozenset()

        def go(t, tail=False):
            to, m = g.nm(t), mode
            if to.startswith(("rt880_app::readback::", "rt880_app::link::")) or "::link::Link>" in to:
                m = "T"
            if to in CANVAS:
                if m != "L" and to[len(C) :] in ("band_out", "band_over", "cover", "band_rec"):
                    return
                if m != "L" and to == C + "fresh":
                    m = "x"
                out.append((t, m, deep, shut if n in CANVAS else plain | closures, none, tail))
            elif g.cut(t):
                out.append((t, m, deep, closures, plain, False))
            else:
                out.append((t, m, deep, none, none, tail))

        if mode == "x":
            return out
        for t in g.calls[i]:
            go(t)
        for t in g.tails[i]:
            go(t, True)
        if n in AFTER:
            for x in AFTER[n]:
                for t in self.by[x]:
                    go(t)
            return out
        if n in CANVAS:
            k = n[len(C) :]
            runs = {"region": (mode, deep + 1), "over": (mode, deep + 1), "band_out": ("R", 1), "band_over": ("B", 0), "fresh": ("R", 1), "bands": ("B", 0)}
            if k in runs:
                out += [(t, *runs[k], none, none, False) for t in shut]
            if k == "bands":  # what it plays back goes into the band
                out = [(t, "B", 0, *x) if g.nm(t).startswith((C + "replay", "<ferrite_ui::canvas::Band")) else (t, m, d, *x) for t, m, d, *x in out]
        elif g.through[i] or g.cut(i):
            for t in plain:
                go(t)
        everything = lambda: [out.append((t, m, d, none, none, False)) for x in set(self.panel.values()) for t, m, d in self.panels(x, mode, deep)]  # noqa: E731
        flash = [t for k in (12, 16, 20, 24) for t in self.slots[k] if " as rt880_app::store::Flash>" in g.nm(t)]
        source = self.like(r" as ferrite_app::persist::Source>::take$")
        for slot, _tail in g.through[i]:
            if slot in self.panel and not re.search(r"store::|link::Link|__cortex_m|persist|App>::save", n):
                out += [(t, m, d, none, none, False) for t, m, d in self.panels(self.panel[slot], mode, deep)]
            elif n in CANVAS or (n.startswith("<dyn ferrite_ui::panel::Panel") and slot is None) or n == "ferrite_ui::gfx::text_rows_part":
                everything()
            elif "canvas::Record" in n:
                out += [(t, mode, deep, none, none, False) for k in ("put", "fail") for t in self.by[f"<{C}Rec as {C}Record>::{k}"]]
            elif slot is not None and slot >= 12:
                for t in self.slots[slot] | {t for t in self.handed(i) if "FnMut" in g.nm(t) or "{closure" in g.nm(t)}:
                    go(t)
            elif g.cut(i):
                everything()
                for t in source + flash:
                    go(t)
            elif not plain:
                for rx, to in (
                    ("rt880_app::msgs::", lambda: self.like(r"rt880_app::(msgs|home|link|readback|lib).*\{closure")),
                    ("rt880_app::chedit::", lambda: self.like(r"rt880_app::chedit::(?!.*thunk).*\{closure")),
                    ("store::", lambda: flash + self.like(r"rt880_app::store::.*\{closure")),
                    ("persist", lambda: source),
                ):
                    if rx in n:
                        for t in to():
                            go(t)
                        break
                else:
                    for t in self.handed(i):
                        go(t)
                    if not self.handed(i):
                        self.lost[n] += 1
        return out

    def cost(self, i, t, below, tail):
        """This function's part on top of a callee's chain. (Around a cut-out piece the return address is kept.)"""
        return below + (8 if self.g.cut(t) else 0) + (0 if tail else self.g.frame(i))

    def worst(self, i, mode="L", deep=0, shut=frozenset(), given=frozenset()):
        key = (i, mode, deep, shut, given)
        if key in self.memo:
            return self.memo[key]
        if key in self.on or sum(x[0] == i for x in self.on) >= 3:
            self.again.add(i)
            return 0, ()
        self.on.append(key)
        best = self.g.frame(i), ((i, mode),)
        for t, m, d, c, f, tail in self.next(i, mode, deep, shut, given):
            v, chain = self.worst(t, m, max(d, -1), c, f)
            if (v := self.cost(i, t, v, tail)) > best[0]:
                best = v, ((i, mode), *chain)
        self.on.pop()
        self.memo[key] = best
        return best

    def by_way_of(self, goal, i, mode="L", deep=0, shut=frozenset(), given=frozenset(), seen=()):
        """The worst chain from i that goes through goal; None: none does."""
        if i == goal:
            return self.worst(i, mode, deep, shut, given)
        key = (goal, i, mode, deep, shut, given)
        if key in self.memo:
            return self.memo[key]
        if key in seen or sum(x[1] == i for x in seen) >= 2:
            return None
        best = None
        for t, m, d, c, f, tail in self.next(i, mode, deep, shut, given):
            if (r := self.by_way_of(goal, t, m, max(d, -1), c, f, (*seen, key))) and (best is None or self.cost(i, t, r[0], tail) > best[0]):
                best = self.cost(i, t, r[0], tail), ((i, mode), *r[1])
        self.memo[key] = best
        return best


def room(elf):
    """The stack's room in the finished image: from the statics' end to its top, under the pages' window."""
    e = ELFFile(open(elf, "rb"))
    at = {y.name: y["st_value"] for y in e.get_section_by_name(".symtab").iter_symbols() if y.name in ("_stack_start", "_stack_end")}
    return at["_stack_start"] - at["_stack_end"]


def report(tar, elf):
    sys.setrecursionlimit(100000)
    with tarfile.open(tar) as t:
        o = next(m for m in t.getmembers() if re.search(r"rt880_radio[^/]*\.rcgu\.o$", m.name))
        obj = tar.with_name("stack.o")
        obj.write_bytes(t.extractfile(o).read())
    g = Graph(obj)
    b = Bound(g)
    main = b.like(r"__cortex_m_rt_main$")[0]
    total, chain = b.worst(main)
    # every interrupt's handler there is, all at once: more than their priorities allow
    vectors = [i for i, n in enumerate(g.name) if g.alloc[i] and n.startswith((".vector_table.exceptions", ".vector_table.interrupts"))]
    irqs = {i for v in vectors for i in b.consts.get(v, {}).values() if not re.search("DefaultHandler|HardFault", g.nm(i))} | {g.by[n] for n in ("PendSV", "SysTick") if n in g.by}
    ints = {g.nm(i): b.worst(i)[0] + FRAME for i in irqs}
    crash = max(b.worst(i)[0] for i in b.like(r"HardFault")) + FRAME
    paged = []
    for name, fns in units()[0]:
        for f in sorted(fns):
            if r := b.by_way_of(g.by[g.symbol(*f)], main):
                paged.append((r[0], name, "::".join(f), any(m == "T" for _, m in r[1])))
            else:
                b.lost["(the main loop to " + "::".join(f) + ")"] += 1
    have = room(elf)
    need = total + sum(ints.values()) + crash
    lines = ["# rt880-radio stack report", "", f"From `{tar.name}` and `{elf.name}` (see tools/stack_report.py for what it is worth).", "", "| | Bytes |", "|---|---:|"]
    lines += [f"| The main loop's worst chain | {total} |"] + [f"| `{n}` on top | {v} |" for n, v in sorted(ints.items(), key=lambda x: -x[1])]
    lines += [f"| A crash on top of it all | {crash} |", f"| **Together** | **{need}** |", f"| The stack's room | {have} |", f"| Left | {have - need} |"]
    lines += ["", "## The worst chain", "", "| Function | Panel | Its frame |", "|---|---|---:|"] + [f"| `{g.nm(i)[:100]}` | {m} | {g.frame(i)} |" for i, m in chain]
    lines += ["", "## The deepest through each page that runs from RAM", "", "| Page | Function | Bytes |", "|---|---|---:|"]
    lines += [f"| {u} | `{f}`{', asked over the cable' if t else ''} | {v} |" for v, u, f, t in sorted(paged, reverse=True)]
    lines += ["", f"## Frames over {BIG} bytes", ""] + [f"- `{g.nm(i)[:100]}`: {g.frame(i)}" for i in sorted(g.calls, key=g.frame, reverse=True) if g.frame(i) > BIG]
    lines += ["", "## Not followed, and not counted", ""] + ([f"- `{n[:100]}`: {k}" for n, k in b.lost.most_common()] or ["Nothing."])
    lines += ["", "## Called again within itself (three times at most here)", ""] + [f"- `{n}`" for n in sorted({g.nm(i)[:110] for i in b.again})]
    return "\n".join(lines) + "\n", have - need


if __name__ == "__main__":
    args = [pathlib.Path(a) for a in sys.argv[1:] if a != "-q"]
    tar = args[0] if args else ROOT / "target/radio/link.tar"
    text, left = report(tar, args[1] if len(args) > 1 else tar.with_name("rt880-radio.elf"))
    print(text.split("\n## ")[0] if "-q" in sys.argv else text)
    (ROOT / "target/stack-report.md").write_text(text, encoding="utf-8", newline="\n")
    if left < GUARD:
        sys.exit(f"stack_report.py: {left} bytes left, less than the {GUARD} to keep")
