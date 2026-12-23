#!/usr/bin/env python3
"""The embedded build's deepest stack: each function's own frame (-Zemit-stack-sizes, `llvm-readobj --stack-sizes`)
along the worst call chain from the reset handler, from the disassembly's call graph (`llvm-objdump`).

- Direct calls (bl) and tail calls (b to another function's start) are followed. A tail call is counted on top of
  its caller's frame (the caller's frame is gone by then: an over-estimate).
- Calls through a register (blx rN) are resolved where they can be: a trait object's method, loaded from its vtable
  at a fixed offset just before the call, goes to every function at that offset in any vtable found in the image's
  read-only data. A call that can't be resolved (a plain function pointer) goes to every function whose address is
  stored anywhere in the image: an upper bound. Each such call is listed.
- Recursion is reported; each cycle is counted once round.
- Interrupts come on top: each stacks 32 bytes (104 with the FPU's registers) and whatever its own handler takes.

The result is an upper bound for the main loop, not a measurement: tools/rt880_stack.py reads the radio's own
high-water mark.

Usage: python tools/stack_report.py [ELF]
"""
import glob
import os
import re
import struct
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ELF = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "target/thumbv7em-none-eabihf/release/rt880-radio"


def tool(name):
    for d in glob.glob(os.path.expanduser("~/.rustup/toolchains/*/lib/rustlib/*/bin")):
        for cand in (Path(d) / (name + ".exe"), Path(d) / name):
            if cand.exists():
                return str(cand)
    return name


def run(name, *args):
    return subprocess.run([tool(name), *args], capture_output=True, text=True, check=True).stdout


# ---- symbols: address, size, name ----
funcs = {}  # address -> (size, [names])
for line in run("llvm-nm", "-S", "--defined-only", str(ELF)).splitlines():
    p = line.split()
    if len(p) == 4 and p[2] in "tTW":
        a, s = int(p[0], 16) & ~1, int(p[1], 16)
        funcs.setdefault(a, [s, []])
        funcs[a][0] = max(funcs[a][0], s)
        funcs[a][1].append(p[3])
by_name = {n: a for a, (s, ns) in funcs.items() for n in ns}

demangled = {}
for line in run("llvm-nm", "-S", "--defined-only", "-C", str(ELF)).splitlines():
    p = line.split(None, 3)
    if len(p) == 4 and p[2] in "tTW":
        demangled.setdefault(int(p[0], 16) & ~1, p[3])


def name(a):
    n = demangled.get(a) or (funcs.get(a, [0, ["?"]])[1][0])
    n = re.sub(r"::h[0-9a-f]{16}$", "", n)
    return n if len(n) <= 100 else n[:97] + "..."


# ---- each function's own frame ----
frame = {}
text = run("llvm-readobj", "--stack-sizes", str(ELF))
for m in re.finditer(r"Functions: \[([^\]]*)\]\s*Size: (0x[0-9A-Fa-f]+)", text):
    size = int(m.group(2), 16)
    for n in m.group(1).split(","):
        a = by_name.get(n.strip())
        if a is not None:
            frame[a] = max(frame.get(a, 0), size)

# ---- the image's words: vtables, and every stored function address ----
data = ELF.read_bytes()
shoff, = struct.unpack_from("<I", data, 0x20)
shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x2E)
secs = [struct.unpack_from("<IIIIIIIIII", data, shoff + i * shentsize) for i in range(shnum)]
strtab = secs[shstrndx]


def sec_name(s):
    o = strtab[4] + s[0]
    return data[o:data.index(b"\0", o)].decode()


words = []  # (section, [u32 words])
for s in secs:
    nm, typ, flags, addr, off, size = sec_name(s), s[1], s[2], s[3], s[4], s[5]
    if typ == 1 and flags & 2 and size:  # PROGBITS, ALLOC
        n = size // 4
        words.append((nm, addr, list(struct.unpack_from("<%dI" % n, data, off))))

fn_starts = set(funcs)


def is_fn(w):
    return w & 1 and (w & ~1) in fn_starts


taken = set()
for nm, addr, ws in words:
    for w in ws:
        if is_fn(w):
            taken.add(w & ~1)

# Rust vtables: drop (a function or 0), size, align (1, 2, 4, 8), then the methods
slots = {}  # byte offset -> set of functions
for nm, addr, ws in words:
    if nm.startswith(".text") or nm == ".vector_table":
        continue
    i = 0
    while i + 3 < len(ws):
        d, sz, al, m0 = ws[i], ws[i + 1], ws[i + 2], ws[i + 3]
        if (d == 0 or is_fn(d)) and sz < 0x10000 and al in (1, 2, 4, 8) and is_fn(m0):
            j = i + 3
            while j < len(ws) and is_fn(ws[j]):
                slots.setdefault((j - i) * 4, set()).add(ws[j] & ~1)
                j += 1
            i = j
        else:
            i += 1

# ---- the call graph ----
calls = {a: set() for a in funcs}
indirect = {}  # function -> list of (site, resolved slot or None)
cur = None
recent = []
hdr = re.compile(r"^([0-9a-f]+) <(.+)>:$")
ins = re.compile(r"^\s*([0-9a-f]+):\s+(\S+)\s*(.*)$")
for line in run("llvm-objdump", "-d", "--no-show-raw-insn", str(ELF)).splitlines():
    m = hdr.match(line)
    if m:
        a = int(m.group(1), 16)
        cur = a if a in funcs else None
        recent = []
        continue
    m = ins.match(line)
    if not m or cur is None:
        continue
    at, op, rest = int(m.group(1), 16), m.group(2), m.group(3)
    t = re.search(r"0x([0-9a-f]+) <([^>+]+)(\+0x[0-9a-f]+)?>", rest)
    if op in ("bl", "blx") and t:
        calls[cur].add(int(t.group(1), 16) & ~1)
    elif re.match(r"^b(eq|ne|cs|cc|mi|pl|vs|vc|hi|ls|ge|lt|gt|le|al)?(\.w|\.n)?$", op) and t and not t.group(3):
        tgt = int(t.group(1), 16) & ~1
        if tgt != cur and tgt in funcs:
            calls[cur].add(tgt)  # a tail call
    elif op == "blx" or (op == "bx" and not rest.startswith("lr")):
        reg = rest.split()[0].rstrip(",") if rest else ""
        slot = None
        for prev in reversed(recent[-8:]):
            pm = re.match(r"^ldr(\.w)?$", prev[0])
            if pm and prev[1].startswith(reg + ","):
                om = re.search(r"\[(?:r\d+|sp|ip|lr), #(0x[0-9a-f]+|\d+)\]", prev[1])
                slot = int(om.group(1), 0) if om else 0
                break
        indirect.setdefault(cur, []).append((at, slot))
    recent.append((op, rest))

# ---- the worst chain ----
sys.setrecursionlimit(100000)
memo, onstack, cycles = {}, set(), set()


def targets(a):
    out = set(calls.get(a, ()))
    for site, slot in indirect.get(a, ()):
        out |= slots.get(slot, taken) if slot is not None and slot >= 12 else taken
    return out


def worst(a):
    if a in memo:
        return memo[a]
    if a in onstack:
        cycles.add(a)
        return (0, [])
    onstack.add(a)
    best = (0, [])
    for t in targets(a):
        w = worst(t)
        if w[0] > best[0]:
            best = w
    onstack.discard(a)
    r = (frame.get(a, 0) + best[0], [a] + best[1])
    memo[a] = r
    return r


reset = by_name.get("Reset")
total, chain = worst(reset)
lines = [
    "# rt880-radio stack report",
    "",
    f"From `{ELF.relative_to(ROOT) if ELF.is_relative_to(ROOT) else ELF}`: the worst call chain from `Reset`, each function's own frame added up. An upper bound (see tools/stack_report.py).",
    "",
    f"**Worst chain: {total} bytes** ({total / 1024:.1f} KB).",
    "",
    "| Function | Frame | Total from here |",
    "|---|---:|---:|",
]
for a in chain:
    lines.append(f"| `{name(a)}` | {frame.get(a, 0)} | {memo[a][0]} |")
unres = [(a, s) for a, sites in indirect.items() for s, slot in sites if slot is None or slot < 12]
res = sum(1 for sites in indirect.values() for s, slot in sites if slot is not None and slot >= 12)
lines += [
    "",
    f"Functions: {len(funcs)}, with a frame size: {len(frame)}. Vtable slots found: {len(slots)}; address-taken functions: {len(taken)}.",
    f"Calls through a register: {res} resolved by vtable slot, {len(unres)} not (taken as any address-taken function).",
]
if unres:
    from collections import Counter
    lines += ["", "Not resolved, by caller:", ""]
    for a, k in Counter(a for a, s in unres).most_common(40):
        lines.append(f"- `{name(a)}`: {k}")
if cycles:
    lines += ["", "Recursion (each cycle counted once round):", ""]
    lines += [f"- `{name(a)}`" for a in sorted(cycles)]
out = "\n".join(lines) + "\n"
print(out)
(ROOT / "target").mkdir(exist_ok=True)
(ROOT / "target/stack-report.md").write_text(out, encoding="utf-8")
