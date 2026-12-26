#!/usr/bin/env python3
"""The radio build's last link: the screens that run from RAM (app/src/overlay.rs) put apart from the program.

  python tools/pages.py REPRO.tar RAW.bin PAGES.bin      # tools/build.py runs this

REPRO.tar is the build's own link as rust-lld keeps it (--reproduce): the compiled object and its linker script. Needs
pyelftools and capstone (pip). What it does:

1. Reads which functions each page has: overlay.rs's table of screens, and App's dispatchers in lib.rs. So a page's number
   and its code can't differ.
2. Finds what only those functions reach (code and constants), and links again with each page's in a section of its own, all
   at the window's address. The rest is the image, in the slot's real 246 KB.
3. Checks the result, and stops at anything wrong:
   - nothing but the dispatchers refers to a page, no page to another, and none can reach the loader (it would load over
     itself);
   - nothing that can load a page is handed on by its address, where a page could come to call it: HANDED;
   - no interrupt can reach a page, the loader, the SPI flash or what starts a transmission: so a load is never cut in two by
     another, by a page or by a key-up;
   - no pointer the statics can hold (App's too, from the ELF's debug information) is one a page could have left behind: HELD;
   - each fits the window;
   - every branch and address in every page comes to the very function or constant the compiler meant (then once more with
     one jump spoiled on purpose, which has to be found).
4. Writes the raw image, and the pages' part: for each an entry of the image's CRC-32 (as in the slot's trailer), its own
   CRC-32, its address on the SPI flash and its length; then the pages. In the same way the text fonts' pixels that aren't in
   the image (ferrite-ui/src/textpix.rs), out of the ELF. Each goes in the first of overlay.rs's places that has room for it,
   the fonts before the pages; so there is something for a further place only once the first is full.

target/radio/rt880-radio.elf is the image as it is installed: what size_report.py reads, and a disassembly. (cargo's own ELF still has
the pages in the program.) stack_report.py reads REPRO.tar, where every page's functions have a place of their own.
"""
import collections
import pathlib
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import zlib

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import rt880_slot  # noqa: E402
from rt880_slot import SLOT, TRAILER  # noqa: E402
from size_report import llvm  # noqa: E402

try:
    from capstone import CS_ARCH_ARM, CS_MODE_MCLASS, CS_MODE_THUMB, Cs
    from capstone.arm import ARM_CC_AL, ARM_CC_INVALID, ARM_GRP_JUMP, ARM_OP_IMM, ARM_REG_PC
    from elftools.elf.elffile import ELFFile
except ImportError:
    sys.exit("tools/pages.py needs two packages: pip install pyelftools capstone")

FLASH = range(0x0800_0000, 0x0804_0000)
# Not for an interrupt: the SPI flash, and the one way to key the transmitter (radio/src/main.rs).
MAIN_LOOP = r"_RNv\w+11rt880_radio\w*(8SpiFlash\w+|5tx_on)$"
# Every pointer in the statics, and what sees to it that it is never a page's. A page's own constants and functions are gone
# once another is loaded, and a pointer to them would then read another page's bytes. New here? If a page can set it, hold a
# copy instead (Buf), or a number.
HELD = {
    "APP.live.tx_why": "the radio's alone (radio/src/main.rs)",
    "APP.live.dtmf_why": "the radio's alone",
    "APP.drawn_live.tx_why": "a copy of live",
    "APP.drawn_live.dtmf_why": "a copy of live",
    "APP.store.f": "the radio's flash driver, at the start",
    "APP.ssb.known": "the radio's, at the start",
    "READ": "ferrite-ui/src/textpix.rs: the radio's, at the start",
}
# What can load a page and is handed on by its address (a closure, say), and why no page ever has it to call: a page that did
# would load another over itself, and the call isn't in the graph below.
HANDED = {
    r"_RNCN\w+_9rt880_app4linkN\w+_4Link6handle\w+$": "link::many's, for the satellites' records and the contacts: called outside the cable's own pages",
}
# App's functions that choose what runs, a match with a page's function an arm, and whether it is the screen's keys' (or goes with them).
# One that isn't in lib.rs is left out: a screen whose function is found in none stops the build.
DISPATCHERS = {
    "pub(crate) fn draw_screen(": False, "pub fn tick(": False, "fn key(&mut self": True, "pub(crate) fn work(": False, "pub(crate) fn draw_more(": False,
    "pub(crate) fn job(": False, "pub(crate) fn serve(": True, "pub(crate) fn near(": False, "pub(crate) fn find_local(": False, "pub(crate) fn said(": False,
    "fn hf_key(&mut self": True, "fn cable_asks(": False, "fn cable_writes(": True,
}
# The build's own object: compiler_builtins has functions of the same outlined names (OUTLINED_FUNCTION_12), which would come along.
OBJECT = "*rt880_radio*.rcgu.o"
LOADER = r"_RNvNtCs\w+_9rt880_app7overlay(?:5ready|9ready_for|3get)$|_RNvNtNtCs\w+_9rt880_app7overlay2on4load$"


# ---- 1. the source's own tables ----
def number(name, text):
    return int(re.search(rf"pub const {name}: \w+ = (0x[0-9A-Fa-f_]+|\d+);", text).group(1).replace("_", ""), 0)


def body(text, head):
    """A function's lines, to its closing brace."""
    i = text.index(head)
    indent = text[text.rindex("\n", 0, i) + 1 : i]
    return text[i : text.index(f"\n{indent[:len(indent) - len(indent.lstrip())]}}}\n", i)]


def units():
    """[(page's name, {(module, function)})] in the part's order."""
    ov, lib = ((ROOT / "app/src" / f).read_text(encoding="utf-8") for f in ("overlay.rs", "lib.rs"))
    one = r"(?:Screen|Work)::\w+(?:\([^)]*\))?"
    names = lambda text: re.findall(r"(?:Screen|Work)::(\w+)", text)  # noqa: E731
    runs = collections.defaultdict(set)  # screen (or work) -> {(its key's or not, module, function)}
    for head, key in DISPATCHERS.items():
        if head not in lib:
            continue
        for screens, mod, fn in re.findall(rf"({one}(?:\s*\|\s*{one})*)\s*=>\s*(\w+)::(\w+)\(", body(lib, head)):
            for s in names(screens):
                runs[s].add((key, mod, fn))
    if "pub(crate) fn frame(" in lib:  # what the decoders read: all with one screen's keys
        frame = body(lib, "pub(crate) fn frame(")
        for mod, fn in re.findall(r"Kind::\w+\s*=>\s*(\w+)::(\w+)\(", frame):
            runs[re.search(r"overlay::ready\(self, Screen::(\w+), true\)", frame)[1]].add((True, mod, fn))
    out, owner = [], collections.defaultdict(set)
    table = ""
    for head, of in (("const fn unit(", "match s {"), ("const fn work_unit(", "match w {")):
        if head in ov:
            table += body(ov, head).split(of, 1)[1].split("\n", 1)[1] + "\n"
    arms = []
    for line in table.splitlines():
        if line.strip() in ("_ => None,", "}"):
            continue
        m = re.fullmatch(rf"\s*({one}(?: \| {one})*)(?: if (!?key))? => (?:Some\((\d+)\)|(\d+)),", line)
        if not m:
            sys.exit(f"overlay.rs, unit() and work_unit(): not an arm this reads: {line.strip()}")
        arms.append((int(m[3] or m[4]), m))
    arms.sort(key=lambda a: a[0])
    if [n for n, _ in arms] != list(range(len(arms))):
        sys.exit(f"overlay.rs, unit() and work_unit(): the pages' numbers aren't 0 to {len(arms) - 1}, each once: {[n for n, _ in arms]}")
    for _, m in arms:
        fns = set()
        for s in names(m[1]):
            mine = {(mod, fn) for key, mod, fn in runs[s] if m[2] is None or key == (m[2] == "key")}
            if not mine:
                sys.exit(f"overlay.rs, unit(): nothing in App's dispatchers for {s}")
            fns |= mine
        name = names(m[1])[0].lower() + {None: "", "key": "_keys", "!key": "_draw"}[m[2]]
        out.append((name, fns))
        for f in fns:
            owner[f].add(name)
    paged = {f: {s for s in runs if any(f == x[1:] for x in runs[s])} for f in owner}
    table_screens = set(names(table))
    for f, names in owner.items():
        if len(names) > 1 or paged[f] - table_screens:
            sys.exit(f"{'::'.join(f)} is in more than one page, or some of its screens are in none: {sorted(names)} {sorted(paged[f])}")
    if len(out) != number("PAGES", ov):
        sys.exit(f"overlay.rs: PAGES isn't {len(out)}")
    places = [(int(a, 0), int(n, 0)) for a, n in re.findall(r"\((0x\w+), (0x\w+)\)", re.search(r"pub const PLACES: [^=]*= (.*);", ov)[1].replace("_", ""))]
    if places != list(rt880_slot.PLACES):
        sys.exit(f"overlay.rs's PLACES aren't tools/rt880_slot.py's: {places}")
    return out, number("AREA", ov), number("SIZE", ov), places, number("FONTS", ov)


# ---- 2. what only a page reaches ----
class Obj:
    """The compiled object as a graph: its sections, and which refers to which."""

    def __init__(self, path):
        e = ELFFile(open(path, "rb"))
        self.sec = list(e.iter_sections())
        self.name = [x.name for x in self.sec]
        self.alloc = [bool(x["sh_flags"] & 2) and x["sh_type"] in ("SHT_PROGBITS", "SHT_NOBITS") for x in self.sec]
        self.exec = [bool(x["sh_flags"] & 4) for x in self.sec]
        self.syms = list(e.get_section_by_name(".symtab").iter_symbols())
        self.edges, self.rel = collections.defaultdict(set), collections.defaultdict(list)
        for r in self.sec:
            t = r["sh_info"]
            if r["sh_type"] not in ("SHT_REL", "SHT_RELA") or not self.alloc[t]:
                continue
            for x in r.iter_relocations():
                sy = self.syms[x["r_info_sym"]]
                self.rel[t].append((x["r_offset"], x["r_info_type"], sy))
                if isinstance(sy["st_shndx"], int) and self.alloc[sy["st_shndx"]]:
                    self.edges[t].add(sy["st_shndx"])
        self.by = {y.name: y["st_shndx"] for y in self.syms if y.name and isinstance(y["st_shndx"], int)}

    def reach(self, start, without=frozenset()):
        seen, todo = set(), [r for r in start if r not in without]
        while todo:
            n = todo.pop()
            if n not in seen:
                seen.add(n)
                todo += self.edges[n] - seen - without
        return seen

    def roots(self):
        """What the start and the interrupts have, and what is kept whether used or not (#[used])."""
        starts = (".vector_table", ".Reset", ".HardFault", ".text.__pre_init")
        names = ("Reset", "HardFault", "SysTick", "PendSV", "__pre_init", "DefaultHandler", "DefaultHandler_", "main", "__cortex_m_rt_main", "DefaultPreInit")
        return [i for i, n in enumerate(self.name) if self.alloc[i] and (n.startswith(starts) or self.sec[i]["sh_flags"] & 0x200000)] + [self.by[n] for n in names if n in self.by]

    def interrupts(self):
        """What the interrupts and a fault have."""
        starts = (".vector_table.exceptions", ".vector_table.interrupts", ".HardFault")
        names = ("HardFault", "SysTick", "PendSV", "DefaultHandler", "DefaultHandler_")
        return [i for i, n in enumerate(self.name) if self.alloc[i] and n.startswith(starts)] + [self.by[n] for n in names if n in self.by]

    def symbol(self, mod, fn):
        want = re.compile(rf"_RNvNtCs\w+_9rt880_app{len(mod)}{mod}{len(fn)}{fn}$")
        found = [n for n in self.by if want.match(n)]
        if len(found) != 1:
            sys.exit(f"{mod}::{fn}: {len(found)} of it in the build (is it #[inline(never)]?)")
        return found[0]


def split(o, pages):
    """Each page's own sections and its entries; what is wrong with them."""
    bad, roots = [], o.roots()
    every = o.reach(roots)
    many = collections.Counter(o.name[i] for i in every)
    own, entry, names = {}, {}, {}
    for u, fns in pages:
        names[u] = {o.symbol(*f) for f in fns}
        entry[u] = {o.by[n] for n in names[u]}
        # (constants whose section the linker merges with others', .rodata.cst and .str, are everybody's)
        own[u] = {i for i in every - o.reach(roots, frozenset(entry[u])) if not o.name[i].startswith((".bss", ".uninit")) and not re.match(r"\.rodata\.(cst|str)", o.name[i]) and many[o.name[i]] == 1}
    loader = {i for n, i in o.by.items() if re.match(LOADER, n)}
    if not loader:
        bad.append("the loader (overlay::ready) isn't in the build")
    # (the call may be in a piece the compiler shares between functions)
    asks = lambda i: loader & o.edges[i].union(*(o.edges[j] for j in o.edges[i] if "OUTLINED_FUNCTION" in o.name[j]))  # noqa: E731
    for u, _ in pages:
        if not entry[u] <= own[u]:
            bad.append(f"{u}: its own functions aren't its alone")
        for i in every - own[u]:
            for m in o.edges[i] & own[u]:
                if m not in entry[u]:
                    bad.append(f"{u}: {o.name[i]} refers to {o.name[m]}")
                elif not asks(i):
                    bad.append(f"{u}: called from {o.name[i]}, which doesn't ask overlay::ready")
        if loader & o.reach(list(entry[u])):
            bad.append(f"{u}: it can reach the loader")
    for j in sorted(handed_on(o, every)):
        if loader & o.reach([j]) and not any(re.search(p, o.name[j]) for p in HANDED):
            bad.append(f"{o.name[j]} can load a page and is handed on by its address: see HANDED in tools/pages.py")
    if sum(map(len, own.values())) != len(set().union(*own.values())):
        bad.append("a section is in two pages")
    ints = o.reach(o.interrupts())
    alone = {i: n for n, i in o.by.items() if re.match(MAIN_LOOP, n)}
    if len(ints) < 5 or len(alone) < 5:
        bad.append("the interrupts, the SPI flash's reader or tx_on isn't found in the build (MAIN_LOOP)")
    for i in sorted(ints & (loader | alone.keys() | set().union(*own.values()))):
        bad.append(f"an interrupt can reach {o.name[i]}")
    return own, names, bad


def called(code, at):
    """Whether what the instruction at `at` puts in a register is called, and nothing else, on every way from there."""
    md = Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)
    md.detail = True
    todo, seen, reg, yes = [at], set(), None, False
    while todo:
        for x in md.disasm(code[(a := todo.pop()) :], a):
            if x.address in seen:
                break
            seen.add(x.address)
            reads, writes = x.regs_access()
            op, goes = x.mnemonic.split(".")[0], x.operands[-1].imm if x.operands and x.operands[-1].type == ARM_OP_IMM else None
            if reg is None:
                reg = x.operands[0].reg
            elif op == "movt" and x.operands[0].reg == reg:
                continue
            elif op in ("blx", "bx") and x.operands[0].reg == reg:
                yes = True
                if op == "bx" or x.reg_name(reg) in ("r0", "r1", "r2", "r3", "ip", "r12", "lr"):
                    break  # gone after a call
            elif op in ("tbb", "tbh") and x.operands[0].mem.base == ARM_REG_PC:
                table, size, k = x.address + 4, 1 if op == "tbb" else 2, 0  # its table comes next, up to the first place it names
                end = len(code)
                while (k := k + size) and table + k <= end:
                    goes = table + 2 * int.from_bytes(code[table + k - size : table + k], "little")
                    if table + k <= goes < len(code):
                        todo, end = [*todo, goes], min(end, goes)
                break
            elif reg in reads or op in ("tbb", "tbh") or op in ("bl", "blx") and x.reg_name(reg) in ("r0", "r1", "r2", "r3"):
                return False  # (the last: what a call may be given)
            elif reg in writes and x.cc in (ARM_CC_AL, ARM_CC_INVALID):
                break
            elif op in ("cbz", "cbnz") or op[0] == "b" and op not in ("bl", "blx") and x.group(ARM_GRP_JUMP):
                todo += [goes] if goes is not None and 0 <= goes < len(code) else []
                if op in ("b", "bx") and x.cc in (ARM_CC_AL, ARM_CC_INVALID):
                    break
            elif ARM_REG_PC in writes and op not in ("bl", "blx") or op in ("udf", "trap"):
                break
    return yes


def handed_on(o, among):
    """The functions whose address goes anywhere but into a call (which the compiler makes through a register when there are many)."""
    out = set()
    for i in among:
        if o.name[i].startswith(".vector_table"):
            continue
        for off, ty, sy in o.rel[i]:
            j = sy["st_shndx"]
            if ty in (10, 30, 48) or not isinstance(j, int) or not o.exec[j] or j in out:
                continue
            at, code = [off], b""
            if o.exec[i]:
                code = o.sec[i].data()
            if ty == 2:  # a constant among the code: what loads it
                half = struct.unpack(f"<{len(code) // 2}H", code[: len(code) & ~1])
                near = range(max(0, off - 4096) & ~1, min(off, len(code) - 3), 2)
                at = [a for a in near if (a + 4 & ~3) + (half[a // 2] & 255) * 4 == off and half[a // 2] >> 11 == 9 or half[a // 2] == 0xF8DF and (a + 4 & ~3) + (half[a // 2 + 1] & 0xFFF) == off]
            if not at or not code or not all(called(code, a) for a in at):
                out.add(j)
    return out


def held(elf):
    """The pointers the statics can hold: {static.field: its type}, from the debug information."""
    out, seen = {}, {}
    name = lambda d: d.attributes["DW_AT_name"].value.decode() if d is not None and "DW_AT_name" in d.attributes else "?"
    typ = lambda d: d.get_DIE_from_attribute("DW_AT_type") if "DW_AT_type" in d.attributes else None

    def inside(d):
        """[(path, type)] of the pointers in a type."""
        if d is None or d.offset in seen:
            return seen[d.offset] if d else []
        seen[d.offset], r = [], []
        if d.tag in ("DW_TAG_pointer_type", "DW_TAG_reference_type"):
            r = [("", name(d) if "DW_AT_name" in d.attributes else "*" + name(typ(d)))]
        elif d.tag == "DW_TAG_subroutine_type":
            r = [("", "a function")]
        elif d.tag in ("DW_TAG_structure_type", "DW_TAG_union_type", "DW_TAG_variant_part", "DW_TAG_variant"):
            for c in d.iter_children():
                if c.tag == "DW_TAG_member":
                    r += [("." + name(c) + p, k) for p, k in inside(typ(c))]
                elif c.tag in ("DW_TAG_variant_part", "DW_TAG_variant"):
                    r += inside(c)
        else:
            r = inside(typ(d))
        seen[d.offset] = r
        return r

    n = 0
    for cu in ELFFile(open(elf, "rb")).get_dwarf_info().iter_CUs():
        for d in cu.iter_DIEs():
            loc = d.attributes.get("DW_AT_location") if d.tag == "DW_TAG_variable" else None
            # (an address in the RAM: DW_OP_addr)
            # (a vtable is a constant, at an address of its own only once it is linked: in a page, that is the window's)
            if loc and isinstance(loc.value, list) and loc.value[0] == 3 and loc.value[4] == 0x20 and not name(d).endswith("{vtable}"):
                v = d if "DW_AT_type" in d.attributes or "DW_AT_specification" not in d.attributes else d.get_DIE_from_attribute("DW_AT_specification")
                n += 1
                for p, k in inside(typ(v)):
                    # the wrappers' own names left out: a cell's, an Option's, a slice's
                    out[re.sub(r"\.(value|v|p|Some|__0|data_ptr|length|pointer|vtable)(?=\.|$)", "", name(v) + p)] = k
    return out, n


def pointers(elf):
    got, n = held(elf)
    bad = [f"{p} ({k}) can hold a pointer a page left behind: see HELD in tools/pages.py" for p, k in got.items() if p not in HELD]
    if n < 40 or "APP.store.f" not in got:
        bad.append("the statics' types aren't in the ELF (debug = true in Cargo.toml?)")
    return bad


# ---- 3. the link, and its checks ----
def firsts(o):
    """What radio/src/whole.rs's first check has, which goes to the image's very start; what is wrong with it."""
    s = sorted(o.reach([o.by["__pre_init"]]))
    mine = ("__veneer_limit",)  # the linker script's: where the image ends
    # (R_ARM_NONE, 0: a mark, not an address)
    away = {y.name for i in s for _, ty, y in o.rel[i] if ty and not isinstance(y["st_shndx"], int) and y.name not in mine}
    ram = {o.name[i] for i in s if o.name[i].startswith((".bss", ".data", ".uninit"))}
    return s, [f"whole.rs's first check needs {n}, which a cut image may not have" for n in sorted(away | ram)]


def ends(img, start, limit):
    """What that check reads, the image's last block, at `limit`, the linker's end of the image: what is wrong with it."""
    bad = []
    if not 0 <= limit - (start + len(img)) < 32:
        bad.append("the image doesn't end at __veneer_limit, as whole.rs's first check has it")
    if not img[(len(img) - 1) & ~1023 :].strip(b"\xff"):
        bad.append("the image's last block has nothing but 0xFF: whole.rs's first check takes it for one never written, and the radio wouldn't start")
    return bad


def link(d, o, own, area):
    x = next(d.rglob("link.x"))
    t = x.read_text()
    over = f"  OVERLAY {area:#x} : AT(0x90000000) {{\n"
    for u, s in own.items():
        over += f"    .page_{u} {{\n" + "".join(f"      {OBJECT}({o.name[i]})\n" for i in sorted(s, key=lambda i: (not o.exec[i], i))) + "    }\n"
    new = t.replace("SECTIONS\n{\n", "SECTIONS\n{\n" + over + "  }\n", 1)
    head = "    *(.Reset);\n" + "".join(f"    {OBJECT}({o.name[i]})\n" for i in sorted(firsts(o)[0], key=lambda i: (not o.exec[i], i)))
    new = new.replace("    *(.Reset);\n", head, 1)
    new = new.replace("INCLUDE memory.x", f"INCLUDE memory.x\nMEMORY {{ PAGES (x) : ORIGIN = {area:#x}, LENGTH = 1M }}", 1)
    m = next(d.rglob("memory.x"))
    slot = re.sub(r"(FLASH\s*:.*LENGTH = )512K", r"\g<1>246K", m.read_text())
    if new.count("PAGES (x)") != 1 or over not in new or head not in new or "246K\n" not in slot:
        sys.exit("the linker script isn't as tools/pages.py knows it (cortex-m-rt, radio/memory.x)")
    x.write_text(new)
    m.write_text(slot)
    (d / "last.txt").write_text((d / "response.txt").read_text() + "\n-o out.elf\n--Map=out.map\n")
    lld = next(p for p in pathlib.Path(llvm("llvm-objcopy")).parent.glob("rust-lld*"))
    r = subprocess.run([str(lld), "-flavor", "gnu", "@last.txt"], cwd=d, capture_output=True, text=True)
    if r.returncode:
        sys.exit("the last link failed:\n" + r.stderr[-3000:])
    return d / "out.elf"


def branch(h, l, pc):
    s = h >> 10 & 1
    v = s << 24 | (1 - (l >> 13 & 1 ^ s)) << 23 | (1 - (l >> 11 & 1 ^ s)) << 22 | (h & 0x3FF) << 12 | (l & 0x7FF) << 1
    return pc + 4 + (v - (1 << 25) if s else v)


def mov(h, l):
    return (h & 15) << 12 | (h >> 10 & 1) << 11 | (l >> 12 & 7) << 8 | l & 255


class Image:
    """The linked image: where every section of the object went, from the linker's map."""

    def __init__(self, elf):
        self.e = ELFFile(open(elf, "rb"))
        self.secs = list(self.e.iter_sections())
        self.syms = list(self.e.get_section_by_name(".symtab").iter_symbols())
        self.addr = collections.defaultdict(set)
        for y in self.syms:
            if y.name and isinstance(y["st_shndx"], int):
                self.addr[y.name].add((y["st_value"] & ~1, self.secs[y["st_shndx"]].name))
        self.place, self.consts, cur = {}, {}, None
        for l in (elf.parent / "out.map").read_text().splitlines():
            p = l.split(None, 4)
            if len(p) < 5:
                continue
            if re.match(r"\.\w+$", p[4]):
                cur = p[4]
            if m := re.search(r"rt880_radio[^/\\]*\.o:\((\.[^)]*)\)$", p[4]):
                self.place.setdefault(m[1], (cur, int(p[0], 16)))
                if m[1].startswith(".rodata"):
                    self.consts.setdefault(cur, int(p[0], 16))  # they come last in a page: nothing after is code

    def peek(self, a, n):
        """Bytes of the program flash."""
        for s in self.secs:
            if s["sh_flags"] & 2 and s["sh_type"] == "SHT_PROGBITS" and s["sh_addr"] <= a < s["sh_addr"] + s["sh_size"] and a in FLASH:
                return s.data()[a - s["sh_addr"] :][:n]

    def runs(self, sec):
        """The section's stretches of code and of words in it."""
        k, b, base = self.secs.index(sec), sec.data(), sec["sh_addr"]
        m = sorted((y["st_value"], y.name[:2]) for y in self.syms if y["st_shndx"] == k and y.name[:2] in ("$t", "$d"))
        for (a, t), (end, _) in zip(m, m[1:] + [(base + len(b), "")]):
            if end > a:
                yield t, a, b[a - base : end - base]


def target(o, im, sy):
    """Where a symbol of the object is in the image: {(address, section)}."""
    n = o.name[sy["st_shndx"]] if isinstance(sy["st_shndx"], int) else None
    if sy.name.startswith("OUTLINED") and n in im.place:
        return {(im.place[n][1] + (sy["st_value"] & ~1), im.place[n][0])}
    return im.addr.get(sy.name) or ({(im.place[n][1] + (sy["st_value"] & ~1), im.place[n][0])} if n in im.place else set())


def same(o, im, sh, add, at, peek):
    """The bytes at `at` are what the object has at `add` in the constant's section `sh`, the addresses in it filled in."""
    s = o.sec[sh]
    src, size, rel = s.data(), s["sh_entsize"] or 1, []
    if s["sh_flags"] & 0x20:  # strings
        want = src[add : src.index(b"\0", add) + 1]
    elif s["sh_flags"] & 0x10:  # words of one size
        want = src[add : add + size - add % size]
    else:
        want, rel = src[add:], [(off - add, ty, sy) for off, ty, sy in o.rel[sh] if off >= add]
    got = peek(at, len(want))
    if got is None or len(got) != len(want):
        return False
    got, want = bytearray(got), bytearray(want)
    for off, ty, sy in rel:
        v, a = struct.unpack_from("<I", got, off)[0], struct.unpack_from("<I", want, off)[0]
        if ty != 2 or v & (~1 if sy["st_info"]["type"] == "STT_FUNC" else ~0) not in {t + a & 0xFFFF_FFFF for t, _ in target(o, im, sy)}:
            return False
        got[off : off + 4] = want[off : off + 4]
    return got == want


def relocations(o, im, u, own, code):
    """Every place in a page the compiler left for an address, in the page's final bytes (code)."""
    bad, n, out = [], 0, ".page_" + u
    base = im.e.get_section_by_name(out)["sh_addr"]
    peek = lambda a, n: code[a - base :][:n] if base <= a < base + len(code) else im.peek(a, n)
    half = lambda a: struct.unpack_from("<H", code, a - base)[0]
    word = lambda a: struct.unpack_from("<I", code, a - base)[0]
    for i in own:
        where, a0 = im.place.get(o.name[i], (None, 0))
        if where is None and {s for y in o.syms if y["st_shndx"] == i and y.name[:1] not in ("", "$") for _, s in im.addr.get(y.name, ())} == {out}:
            continue  # the linker found it the same as another of this page's and kept that one (--icf): it is checked there
        if where != out:
            bad.append(f"{u}: {o.name[i]} isn't in it")
            continue
        raw = o.sec[i].data()
        for off, ty, sy in o.rel[i]:
            a, sh, n = a0 + off, sy["st_shndx"], n + 1
            add = struct.unpack_from("<I", raw, off)[0]
            if sy["st_info"]["type"] == "STT_SECTION" and (o.sec[sh]["sh_flags"] & 0x10 or o.name[sh] not in im.place):
                # a constant the linker merged with another's, or found equal to one: its bytes have to be the same
                if ty != 2 or not same(o, im, sh, add, word(a), peek):
                    bad.append(f"{u}: {o.name[sh]} at {a:#x} isn't the constant it was")
                continue
            want = target(o, im, sy)
            if ty in (10, 30):  # a branch: inside the page, or through its own jump to the program flash
                t = branch(half(a), half(a + 2), a)
                if not any(v == t and s == out for v, s in want):
                    jump = base <= t <= base + len(code) - 10 and half(t + 8) == 0x4760
                    t = (mov(half(t), half(t + 2)) | mov(half(t + 4), half(t + 6)) << 16) if jump else 0
                    if not (t & 1 and t in FLASH and any(v == t & ~1 and s == ".text" for v, s in want)):
                        bad.append(f"{u}: {sy.name}, called at {a:#x}, isn't where that goes ({t:#x})")
            elif ty == 2:
                got = word(a) & (~1 if sy["st_info"]["type"] == "STT_FUNC" else ~0)
                if got not in {v + add & 0xFFFF_FFFF for v, _ in want}:
                    bad.append(f"{u}: {sy.name} at {a:#x} is {got:#x}")
            elif ty in (47, 48):  # movw, movt
                add = (mov(*struct.unpack_from("<HH", raw, off)) ^ 0x8000) - 0x8000
                got = mov(half(a), half(a + 2)) & (~1 if ty == 47 and sy["st_info"]["type"] == "STT_FUNC" else ~0)
                if got not in {v + add >> (16 if ty == 48 else 0) & 0xFFFF for v, _ in want}:
                    bad.append(f"{u}: {sy.name} at {a:#x} is {got:#x}")
            else:
                bad.append(f"{u}: a relocation of a kind not known here ({ty})")
    return bad, n


def addresses(im, pages, area, size, entries):
    """No branch or address of a page goes to another place in the window, and none of the image's but to the pages' entries."""
    bad, md = [], Cs(CS_ARCH_ARM, CS_MODE_THUMB | CS_MODE_MCLASS)

    def scan(sec, who, ok, stop):
        for t, a, b in im.runs(sec):
            if t == "$t":
                b, hi = b[: max(0, stop - a)], {}
                for at, _, mn, op in md.disasm_lite(b, a):
                    if b[at - a :][:2] == b"\xd4\xd4":
                        continue  # the linker's filler after a jump
                    m = re.fullmatch(r"#(0x[0-9a-f]+|\d+)", op)
                    if m and mn.startswith("b") and not mn.startswith(("bic", "bf", "bkpt")) and not ok(int(m[1], 0)):
                        bad.append(f"{who}: {mn} {op} at {at:#x}")
                    if mn in ("movw", "movt") and ", #" in op:
                        reg, v = op.split(", #")
                        if mn == "movw":
                            hi[reg] = int(v, 0)
                        elif reg in hi and area <= (v := int(v, 0) << 16 | hi[reg]) < area + size and not ok(v & ~1):
                            bad.append(f"{who}: address {v:#x} at {at:#x}")
                continue
            for k in range(-a % 4, len(b) - 3, 4):
                v = struct.unpack_from("<I", b, k)[0]
                if area <= v < area + size and not ok(v & ~1):
                    bad.append(f"{who}: word {v:#x} at {a + k:#x}")

    for u, p in pages.items():
        s = im.e.get_section_by_name(".page_" + u)
        scan(s, u, lambda v, n=len(p): area <= v < area + n, im.consts.get(".page_" + u, 1 << 32))
    # (the loader has the window's own address)
    scan(im.e.get_section_by_name(".text"), "the image", lambda v: v in FLASH or v in entries or v == area, 1 << 32)
    b = im.e.get_section_by_name(".rodata")
    for k in range(0, b["sh_size"] - 3, 4):
        v = struct.unpack_from("<I", b.data(), k)[0]
        if area <= v < area + size:
            bad.append(f"the image: a constant {v:#x} at {b['sh_addr'] + k:#x}")
    return bad


def lay(stamp, places, items, order):
    """`items` put into the places, in `order`, each in the first that has room for it: the parts as they go to the flash, the first
    with an entry for each item. None: they don't fit."""
    entries, bodies = [b""] * len(items), [bytearray(16 * len(items))] + [bytearray(rt880_slot.MORE_HEAD) for _ in places[1:]]
    for k in order:
        p = items[k] + bytes(-len(items[k]) % 4)
        for (at, room), b in zip(places, bodies):
            if len(b) + len(p) <= room:
                entries[k] = struct.pack("<4I", stamp, zlib.crc32(p), at + len(b), len(p))
                b += p
                break
        else:
            return None
    first = b"".join(entries) + bytes(bodies[0][16 * len(items) :])
    return [first] + [rt880_slot.more_part(stamp, at, bytes(b[rt880_slot.MORE_HEAD :])) for (at, _), b in zip(places[1:], bodies[1:]) if len(b) > rt880_slot.MORE_HEAD]


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    repro, raw, out = map(pathlib.Path, sys.argv[1:])
    table, area, size, places, fonts = units()
    d = raw.parent / "link"
    shutil.rmtree(d, ignore_errors=True)
    tarfile.open(repro).extractall(d, filter="data")
    d = next(d.iterdir())
    o = Obj(next(d.rglob("rt880_radio*.rcgu.o")))
    own, names, bad = split(o, table)
    bad += firsts(o)[1]
    if bad:
        sys.exit("pages.py stops:\n  " + "\n  ".join(bad[:20]))
    elf = link(d, o, own, area)
    im = Image(elf)
    pages = {u: im.e.get_section_by_name(".page_" + u).data() for u in own}
    bad += [f"{u}: {len(p)} bytes, more than the window's {size}" for u, p in pages.items() if len(p) > size]
    entries = {v for u in names for n in names[u] for v, _ in im.addr[n]}
    checked = 0
    for u, p in pages.items():
        b, n = relocations(o, im, u, own[u], p)
        bad, checked = bad + b, checked + n
        # one jump spoiled on purpose: found?
        k = max(i for i in range(0, len(p) - 9, 2) if p[i + 8 : i + 10] == b"\x60\x47" and p[i + 1] & 0xFB == 0xF2)
        if not relocations(o, im, u, own[u], p[: k + 2] + bytes([p[k + 2] ^ 2]) + p[k + 3 :])[0]:
            bad.append(f"{u}: the check didn't see a jump that was wrong")
    bad += addresses(im, pages, area, size, entries) + pointers(elf)
    if min(v for v, _ in im.addr["_stack_start"] or {(area, "")}) > area:
        bad.append("the stack's top is in the window")
    oc = llvm("llvm-objcopy")
    subprocess.check_call([oc, "-O", "binary", *[f"--remove-section=.page_{u}" for u in pages], str(elf), str(raw)])
    img = raw.read_bytes()
    bad += ends(img, min(im.addr["__vector_table"])[0], min(im.addr["__veneer_limit"])[0])
    if len(img) > SLOT - TRAILER:
        bad.append(f"the image is {len(img)} bytes, more than the slot takes ({SLOT - TRAILER})")
    pixels = [s.data() for s in im.secs if s.name.startswith(".text_font.")]
    if [s.name for s in im.secs if ".text_font" in s.name] != [f".text_font.{n}" for n in range(fonts)] or not all(pixels):
        bad.append(f"the text fonts' pixels aren't {fonts} sections in the ELF, in order (overlay.rs, radio/memory.x)")
    # the parts: the first place's with the entries; the fonts there first, so that no text hangs on a second one
    stamp = zlib.crc32(img.ljust(SLOT - TRAILER, b"\xff"))
    parts = lay(stamp, places, [*pages.values(), *pixels], [*range(len(pages), len(pages) + len(pixels)), *range(len(pages))])
    if parts is None:
        bad.append(f"the pages and the fonts are {sum(map(len, [*pages.values(), *pixels]))} bytes, more than their places take ({' and '.join(str(n) for _, n in places)})")
    if bad:
        sys.exit("pages.py stops:\n  " + "\n  ".join(bad[:20]))
    out.write_bytes(rt880_slot.framed(parts))
    shutil.copy(elf, raw.with_suffix(".elf"))
    on = " and ".join(f"{len(p)} bytes of {n} at {a:#08x}" for (a, n), p in zip(places, parts))
    print(f"pages: {len(pages)} and {fonts} text fonts, {on} on the SPI flash, the longest page {max(map(len, pages.values()))} of {size}; {checked} addresses in them checked")
    print(f"image: {len(img)} bytes, {SLOT - TRAILER - len(img)} free")


if __name__ == "__main__":
    main()
