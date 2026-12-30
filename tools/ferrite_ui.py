#!/usr/bin/env python3
"""ferrite-ui/: Ferrite's drawing crate as it is at the commit this project pins, with the RT-880's font changes.

  python tools/ferrite_ui.py            # makes ferrite-ui/ again (after the pin moved, or the change)
  python tools/ferrite_ui.py --check    # stops if ferrite-ui/ isn't what this makes

Glyphs use two indices for their measurements (tools/ferrite_ui/glyph.rs). The pixels of three text fonts are on the
SPI flash (tools/ferrite_ui/textpix.rs). Cargo.toml's [patch] gives this copy to every crate of the build, Ferrite's own too. It is made
from the clone beside this repository (../ferrite), out of git: what is checked out there doesn't matter. Tested with v0.9.20.
"""
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
CLONE = ROOT.parent / "ferrite"
OUT = ROOT / "ferrite-ui"
CRATE = "crates/ferrite-ui"
FONTS = ("UI_12B", "UI_14", "UI_15B")  # their numbers: overlay.rs's FONTS says how many


def git(*a):
    r = subprocess.run(["git", "-C", str(CLONE), *a], capture_output=True)
    if r.returncode:
        sys.exit(f"git {' '.join(a)}: {r.stderr.decode(errors='replace').strip()}")
    return r.stdout.decode("utf-8")


def manifest(rev):
    """The crate's Cargo.toml, with what it takes from Ferrite's workspace written out."""
    root, t = git("show", f"{rev}:Cargo.toml"), git("show", f"{rev}:{CRATE}/Cargo.toml")
    own = re.search(r"^\[workspace\.package\]\n(.*?)(?=^\[|\Z)", root, re.M | re.S)[1]
    head, rest = t.split("\n[", 1)
    for k in re.findall(r"^(\w+)\.workspace = true$", head, re.M):
        head = head.replace(f"{k}.workspace = true", re.search(rf"^{k} = .*$", own, re.M)[0])
    t = head + "\n[" + rest
    lints = re.search(r"^\[workspace\.lints\.clippy\]\n(.*?)(?=^\[|\Z)", root, re.M | re.S)[1]
    t = t.replace("[lints]\nworkspace = true\n", "[lints.clippy]\n" + "".join(l + "\n" for l in lints.splitlines() if re.match(r"\w+ = ", l)))
    t = re.sub(r"^\[\[example\]\]\n(?:.+\n)*\n?", "", t, flags=re.M)
    return "# Made by tools/ferrite_ui.py from Ferrite's own: change that, not this.\n" + t


def change(name, t):
    """Our lines in the crate's file `name`."""

    def sub(pat, new, count=1):
        nonlocal t
        t, n = re.subn(pat, new, t, flags=re.M)
        if n != count:
            sys.exit(f"{CRATE}/src/{name}: {n} places for {pat!r}, not {count}: Ferrite changed it; look at tools/ferrite_ui.py")

    if name == "lib.rs":
        sub(r"^pub mod text;$", "pub mod text;\npub mod textpix;")
    elif name == "fonts.rs":
        # (our glyphs have no empty one: the RM-08's overlay font, built only for its test, starts from a real one)
        sub(r"\[const \{ Glyph4::new\(0, 0, 0, 0, 0, 0\) \}; N\]", "[*at(0); N]")
    elif name == "font4.rs":
        glyph = (ROOT / "tools/ferrite_ui/glyph.rs").read_text(encoding="utf-8")
        sub(r"^/// A glyph in six bytes:[\s\S]+?(?=^pub struct Font4 )", glyph + "\n")
    elif name == "assets.rs":
        for k, f in enumerate(FONTS):
            sub(rf'^#\[cfg_attr\(target_os = "none", link_section = "[.\w]+"\)\]\nstatic {f}_BITS', f'#[cfg_attr(target_os = "none", used, link_section = ".text_font.{k}")]\nstatic {f}_BITS')
            sub(rf"(^pub static {f}: Font4 = .*)bits: &{f}_BITS, spi: None", rf"\1bits: crate::textpix::bits(&{f}_BITS), spi: crate::textpix::spi({k}, &{f}_BITS)")
    elif name == "names.rs":
        # (a text font isn't on the names' part)
        sub(r"^    f\.spi\.is_some\(\) && ", "    f.rle && f.spi.is_some() && ")
        sub(r"^        return &TITLE;\n    \}\n    f$", "        return crate::textpix::usable(&TITLE);\n    }\n    crate::textpix::usable(f)")
    elif name == "bootanim.rs":
        sub(r"(\btext_row\(.*), None\);", r"\1, None, None);")
    elif name == "gfx.rs":
        sub(r"^(pub\(crate\) fn text_row\(.*, mut win: Option<&mut Win>)\) \{$", r"\1, mut pix: Option<&mut crate::textpix::Line>) {")
        sub(r"^        text_row\((.*), (Some\(&mut \*?win\))\);$", r"        text_row(\1, \2, None);")
        sub(r"^( *)text_row\((.*), at, None\);$", r"\1text_row(\2, at, None, None);")
        sub(
            r"^( *)for i in 0\.\.(g\.w(?:\(\)| as i32)) \{\n(.*\n.*\n)( *let v = )nib\(&f\.bits\[g\.off as usize\.\.\], \(gy \* g\.w(?:\(\)| as i32) \+ i\) as usize\);",
            r"""\1// RT-880: a text font whose pixels are on the SPI flash
\1let (bits, first) = match pix.as_mut() {
\1    Some(l) => {
\1        let left = (l.end - row).min(GH - gy) as usize;
\1        let (b, half) = l.row(k, g.off, \2 as usize, gy as usize, left);
\1        (b, half as i32)
\1    }
\1    None => (&f.bits[g.off as usize..], gy * \2),
\1};
\1for i in 0..\2 {
\3\4nib(bits, (first + i) as usize);""",
        )
        t = t.replace("GH", "g.h()" if "g.h()" in t else "g.h as i32")
        if "fn glyph_cols(" in t:  # until Ferrite's fonts were cut to their ink (da8952fe): a centred text's ink is looked for
            sub(
                r"^        _ => &f\.bits\[g\.off as usize\.\.\],$",
                """        _ => match crate::textpix::on_spi(f) {
            Some(n) => {
                let n = crate::textpix::read(n, g.off as u32, &mut tmp[..(g.w as usize * g.h as usize).div_ceil(2)]);
                if n { &tmp[..] } else { return None }
            }
            None => &f.bits[g.off as usize..],
        },""",
            )
        sub(
            r"^pub trait Gfx: Panel \{$",
            """/// RT-880: the same for a text font whose pixels are on the SPI flash ([`crate::textpix`]).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn text_rows_spi(line: &mut [u16], lut: &[u16; 16], s: &[u8], (f, n): (&Font4, u32), (x, x0, baseline): (i32, i32, i32), (y0, y1): (i32, i32), at: &mut RleAt, push: &mut dyn FnMut(&[u16])) {
    let mut pix = crate::textpix::Line::new(n, y1);
    for row in y0..y1 {
        text_row(line, lut, s, f, x, x0, baseline, row, at, None, Some(&mut pix));
        push(line);
    }
}

pub trait Gfx: Panel {""",
        )
        sub(
            r"^( *)(text_rows_part\(&mut line.*\n)        \} else \{$",
            r"""\1\2        } else if let Some(k) = crate::textpix::on_spi(f) {
            text_rows_spi(&mut line[..n], &lut, s, (f, k), (x, x0, baseline), (y0, y1), at, &mut |l| self.push_buf(l));
        } else {""",
        )
    # Ferrite's later releases build the drawing loops for speed: 1,440 bytes here, and 0.6 % of a screen's time, which is the
    # panel's. (Counted in the emulator, 25 December 2026.)
    return re.sub(r'^ *#\[cfg_attr\(target_os = "none", optimize\(speed\)\)\].*\n', "", t, flags=re.M)


def metrics(assets):
    """Two independent indices keep all the fonts' measurements in four bytes per glyph including the offset."""
    def rows(text):
        return [tuple(map(int, args.split(","))) for args in re.findall(r"Glyph4::new\(([^()]+)\)", text)]

    def table(name, values):
        values = sorted(set(values))
        if not 0 < len(values) <= 256:
            sys.exit(f"{name}: {len(values)} distinct glyph measurements, expected 1 to 256")
        lines = [f"const {name}: [u16; {len(values)}] = ["]
        for start in range(0, len(values), 12):
            lines.append("    " + ", ".join(map(str, values[start:start + 12])) + ",")
        return "\n".join([*lines, "];", ""])

    # Glyph4::new checks every argument against the decoded result during compilation.
    glyphs = rows(assets)
    x = table("X", (w | (left + 1) << 5 | advance << 8 for _, w, _, left, _, advance in glyphs))
    y = table("Y", (h | (1 - top) << 6 for _, _, h, _, top, _ in glyphs))
    # app/src/digits.rs repacks these pixels at compile time. linktest uses upstream's
    # non-const getters, so give both builds the same constructor arguments.
    digits = re.search(r"^static DIG_26_GLYPHS: .*?= \[(.*?)\];", assets, re.M | re.S)
    if not digits or not rows(digits[1]):
        sys.exit("DIG_26 glyphs missing from Ferrite's assets.rs")
    args = "[\n" + "".join(f"    {row},\n" for row in rows(digits[1])) + "]\n"
    return {"src/metrics.rs": x + y, "dig26.in": args}


def made(rev):
    """{file: text} of ferrite-ui/."""
    files = git("ls-tree", "-r", "--name-only", rev, f"{CRATE}/src", f"{CRATE}/build.rs").split()
    out = {pathlib.PurePosixPath(f).relative_to(CRATE).as_posix(): git("show", f"{rev}:{f}") for f in files}
    out = {f: change(pathlib.PurePosixPath(f).name, t) if f.startswith("src/") else t for f, t in out.items()}
    out.update(metrics(out["src/assets.rs"]))
    out["src/textpix.rs"] = (ROOT / "tools/ferrite_ui/textpix.rs").read_text(encoding="utf-8")
    out["Cargo.toml"] = manifest(rev)
    return out


def main():
    pin = re.search(r'^ferrite-ui = \{.*\b(?:tag|rev) = "([^"]+)"', (ROOT / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
    new = made(pin)
    there = {p.relative_to(OUT).as_posix() for p in OUT.rglob("*") if p.is_file()} - {"README.md"}
    if "--check" in sys.argv:
        off = sorted(there ^ set(new)) + [f for f in sorted(there & set(new)) if (OUT / f).read_bytes().replace(b"\r\n", b"\n") != new[f].encode()]
        if off:
            sys.exit(f"ferrite-ui/ isn't Ferrite's {pin} with our change: {', '.join(off)} (python tools/ferrite_ui.py makes it)")
        print(f"ferrite-ui/: Ferrite's {pin}, with our change")
        return
    for f in there - set(new):
        (OUT / f).unlink()
    for f, t in new.items():
        (OUT / f).parent.mkdir(parents=True, exist_ok=True)
        (OUT / f).write_bytes(t.encode())
    print(f"ferrite-ui/: made from Ferrite's {pin}, {len(new)} files")


if __name__ == "__main__":
    main()
