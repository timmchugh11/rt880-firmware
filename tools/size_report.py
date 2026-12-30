#!/usr/bin/env python3
"""The finished image's flash and RAM against the RT-880's budget, by crate and by module; and what is on the SPI flash: each
page's code (the screens that run from RAM) and the text fonts' pixels.

  python tools/size_report.py [IMAGE.elf]     # target/radio/rt880-radio.elf, from tools/build.py NAME

It prints a Markdown report and writes it to target/size-report.md. Everything is measured from the ELF that tools/pages.py linked:
section sizes (llvm-size), symbols (llvm-nm, one per address, so folded duplicates count once) and stack frames (llvm-readobj
--stack-sizes, from -Zemit-stack-sizes). String constants have no symbols: they show as "unattributed".
"""
import collections
import os
import pathlib
import re
import shutil
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
ELF = ROOT / "target" / "radio" / "rt880-radio.elf"
FLASH_START = 0x0800_2800
FLASH_BUDGET = 246 * 1024 - 32  # 0x08002800..0x0803FFFF: the stock bootloader's slot, less its trailer (rt880_slot.py)
RAM_BUDGET = 44 * 1024  # 0x20000000..0x2000AFFF: the top 4 KB are the window of the screens that run from RAM
# fagci/rt880-fw 1ad12da, built and measured 2026-12-21 (feasibility/RT880-Ferrite-feasibility.md)
BASELINE_FLASH = 203_948
BASELINE_RAM = 38_904


def rustc():
    exe = "rustc.exe" if os.name == "nt" else "rustc"
    return shutil.which("rustc") or str(pathlib.Path.home() / ".cargo" / "bin" / exe)


def llvm(tool):
    rc = rustc()
    sysroot = subprocess.check_output([rc, "--print", "sysroot"], cwd=ROOT, text=True).strip()
    host = re.search(r"host: (\S+)", subprocess.check_output([rc, "-vV"], cwd=ROOT, text=True)).group(1)
    exe = tool + (".exe" if os.name == "nt" else "")
    return str(pathlib.Path(sysroot) / "lib" / "rustlib" / host / "bin" / exe)


def run(tool, *args):
    return subprocess.check_output([llvm(tool), *args], text=True, errors="replace")


def in_flash(a):
    return 0x0800_0000 <= a < 0x0810_0000


def in_ram(a):
    return 0x2000_0000 <= a < 0x2000_0000 + RAM_BUDGET


def kb(n):
    return f"{n / 1024:.1f} KB"


def owner(name, deep):
    n = re.sub(r"^_?<", "", name)
    if n.startswith("core::ptr::drop_in_place"):
        return "core"
    parts = [p for p in re.split(r"::|[<> ]", n) if p]
    if not parts:
        return "?"
    if deep and parts[0] in ("rt880_app", "ferrite_ui", "rt880_radio") and len(parts) > 1:
        return "::".join(parts[:2])
    return parts[0]


def table(rows, head):
    out = [f"| {head[0]} | {head[1]} |", "|---|---:|"]
    out += [f"| `{k}` | {kb(v)} |" for k, v in rows]
    return "\n".join(out)


def main():
    elf = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else ELF
    if not elf.exists():
        sys.exit("No ELF: run `python tools/build.py NAME` first.")
    sections = []
    for line in run("llvm-size", "-A", "-d", str(elf)).splitlines():
        m = re.match(r"^(\.\S+)\s+(\d+)\s+(\d+)", line)
        if m:
            sections.append((m.group(1), int(m.group(2)), int(m.group(3))))
    flash = max(a + s for n, s, a in sections if in_flash(a)) - FLASH_START
    ram = sum(s for n, s, a in sections if in_ram(a))
    pages = [(n[6:], s) for n, s, a in sections if n.startswith(".page_")]
    fonts = [(f"text font {n[11:]}", s) for n, s, a in sections if n.startswith(".text_font.")]

    syms, seen = [], set()
    for line in run("llvm-nm", "-S", "-C", "--radix=d", str(elf)).splitlines():
        m = re.match(r"^(\d+) (\d+) (\w) (.*)$", line)
        if not m:
            continue
        a, s, name = int(m.group(1)), int(m.group(2)), m.group(4).strip()
        if s == 0 or a in seen:
            continue
        seen.add(a)
        syms.append((a, s, name))
    fsyms = [x for x in syms if in_flash(x[0])]
    rsyms = [x for x in syms if in_ram(x[0])]
    crates, mods = collections.Counter(), collections.Counter()
    for a, s, n in fsyms:
        crates[owner(n, False)] += s
        mods[owner(n, True)] += s
    unattributed = flash - sum(s for _, s, _ in fsyms)

    stacks = []
    try:
        text = run("llvm-readobj", "--stack-sizes", "--demangle", str(elf))
        for m in re.finditer(r"Functions: \[(.*?)\]\s*\n\s*Size: (0x[0-9a-fA-F]+|\d+)", text):
            stacks.append((int(m.group(2), 0), m.group(1)))
    except subprocess.CalledProcessError:
        pass
    stacks.sort(reverse=True)

    app = next((s for a, s, n in rsyms if n.endswith("APP")), 0)
    window = 4096
    lines = [
        "# rt880-radio size report",
        "",
        f"Measured from `{elf.name}`, the image as it is installed.",
        "",
        "| | Used | Budget | Left |",
        "|---|---:|---:|---:|",
        f"| Flash | {flash:,} B | {FLASH_BUDGET:,} B | **{FLASH_BUDGET - flash:,} B** |",
        f"| RAM, static | {kb(ram)} | {kb(RAM_BUDGET)} | {kb(RAM_BUDGET - ram)} for the stack |",
        "",
        f"The App state machine itself: {app} B of RAM. For comparison, fagci's whole firmware: flash {kb(BASELINE_FLASH)},"
        f" static RAM {kb(BASELINE_RAM)}.",
        "",
        f"On the SPI flash, not in the figures above: {len(pages)} pages, {sum(s for _, s in pages)} B, the longest {max((s for _, s in pages), default=0)} of the window's {window};"
        f" the text fonts' pixels, {sum(s for _, s in fonts)} B.",
        "",
        "## Sections",
        "",
        "| Section | Bytes | Address |",
        "|---|---:|---:|",
    ]
    lines += [f"| `{n}` | {s} | 0x{a:08X} |" for n, s, a in sections if (in_flash(a) or in_ram(a)) and s]
    lines += ["", "## On the SPI flash", "", "| Part | Bytes | Window left (bytes) |", "|---|---:|---:|"]
    lines += [f"| {n} | {s} | {window - s} |" for n, s in sorted(pages, key=lambda x: -x[1])]
    lines += [f"| {n} | {s} | n/a |" for n, s in fonts]
    lines += ["", "## Flash by crate", "", table(crates.most_common(), ("Crate", "Flash"))]
    lines += [f"| (unattributed: strings, padding) | {kb(unattributed)} |"]
    lines += ["", "## Flash by module", "", table(mods.most_common(25), ("Module", "Flash"))]
    lines += ["", "## Largest flash symbols", "", table([(n[:90], s) for a, s, n in sorted(fsyms, key=lambda x: -x[1])[:20]], ("Symbol", "Flash"))]
    lines += ["", "## Static RAM", "", table([(n[:90], s) for a, s, n in sorted(rsyms, key=lambda x: -x[1])[:15]], ("Symbol", "RAM"))]
    if stacks:
        lines += ["", "## Largest stack frames (each function's own frame, not the call chain)", "", "| Function | Bytes |", "|---|---:|"]
        lines += [f"| `{n[:90]}` | {s} |" for s, n in stacks[:15]]
    else:
        lines += ["", "No stack sizes in the ELF (needs -Zemit-stack-sizes)."]
    report = "\n".join(lines) + "\n"
    print(report)
    (ROOT / "target").mkdir(exist_ok=True)
    (ROOT / "target" / "size-report.md").write_text(report, encoding="utf-8")


if __name__ == "__main__":
    main()
