//! The frequencies' large digits, Ferrite's DIG_46, DIG_28 and DIG_26: their pixels follow the channel names' in the
//! part on the SPI flash ([`crate::fonts`]), which leaves the image 5.4 KB smaller. Their tables stay in it, and
//! Ferrite's code draws them as it draws the name fonts.
//!
//! **Use these, never Ferrite's own** (`ferrite_ui::assets::DIG_46`, which would bring its pixels back): `&DIG_46` goes
//! wherever a `&Font4` does. While the radio hasn't this firmware's digits it is DIG_17, which is built in and has the
//! same characters: smaller, never blank. That is with no part, a damaged one, one being written, and with the part of
//! v0.67 to v0.69: it ends after the names, and Ferrite's check, whose build is the same, calls it good.
//!
//! No file has these pixels: they come from Ferrite's assets.rs as this is compiled, DIG_26's packed on the way.
use crate::fonts;
use ferrite_core::part::HEADER;
use ferrite_ui::assets as a;
use ferrite_ui::font4::{Font4, Glyph4, SpiBits};
use ferrite_ui::names;

/// One of them: Ferrite's font, or DIG_17 for now.
pub struct Digits(Font4);

impl core::ops::Deref for Digits {
    type Target = Font4;
    #[inline(never)]
    fn deref(&self) -> &Font4 {
        if fonts::digits() || !names::from_part(&self.0) { &self.0 } else { &a::DIG_17 }
    }
}

pub static DIG_46: Digits = on_part(&a::DIG_46, a::DIG_46.bits, a::DIG_46.glyphs, AT);
pub static DIG_28: Digits = on_part(&a::DIG_28, a::DIG_28.bits, a::DIG_28.glyphs, AT + len(a::DIG_46.bits));
pub static DIG_26: Digits = on_part(&a::DIG_26, &PACKED, &PACKED_GLYPHS, AT + len(a::DIG_46.bits) + len(a::DIG_28.bits));

/// In the part's body: the digits after the names, then [`STAMP`].
const AT: u32 = match a::NAME_22.spi {
    Some(s) => s.at + s.len,
    None => panic!("the name fonts are on the part"),
};
pub(crate) const STAMP_AT: u32 = AT + len(a::DIG_46.bits) + len(a::DIG_28.bits) + len(&PACKED);
/// These digits' own mark (FNV-1a of their pixels): a part that has it here has them, and where they are looked for.
pub(crate) const STAMP: [u8; 4] = mark(mark(mark(0x811C_9DC5, a::DIG_46.bits), a::DIG_28.bits), &PACKED).to_le_bytes();
const _: () = assert!(HEADER as u32 + STAMP_AT + 4 <= fonts::ROOM);

const fn len(b: &[u8]) -> u32 {
    b.len() as u32
}

const fn mark(mut h: u32, b: &[u8]) -> u32 {
    let mut k = 0;
    while k < b.len() {
        h = (h ^ b[k] as u32).wrapping_mul(0x0100_0193);
        k += 1;
    }
    h
}

/// `f` with its pixels (`bits`, run-length encoded) at `at` in the part's body: built in as well where Ferrite's name
/// fonts are (the simulator, the tests), so not in the radio.
const fn on_part(f: &'static Font4, bits: &'static [u8], glyphs: &'static [Glyph4], at: u32) -> Digits {
    let spi = Some(SpiBits { at, len: len(bits) });
    let bits = if a::NAME_26.bits.is_empty() { &[] } else { bits };
    Digits(Font4 { line_h: f.line_h, ascent: f.ascent, rle: true, codes: f.codes, glyphs, bits, spi })
}

/// The part's body after the names' (the simulator writes the part, and the tests).
#[cfg(not(target_os = "none"))]
pub fn body() -> impl Iterator<Item = u8> {
    [a::DIG_46.bits, a::DIG_28.bits, &PACKED, &STAMP].into_iter().flatten().copied()
}

// ---- DIG_26 packed: Ferrite's is two pixels a byte, and from the part it draws run-length rows alone (font4.rs) ----

const N: usize = a::DIG_26.glyphs.len();
/// Ferrite's glyph record as it is in memory: three u16, where its pixels start, its size and x, its advance and y. Its
/// fields are Ferrite's own, and what reads them isn't for constants; so each is found with a record made for it.
const fn raw(g: &Glyph4) -> [u16; 3] {
    // SAFETY: six bytes of three u16, whatever their order (transmute_copy's own check: no bigger than the record)
    unsafe { core::mem::transmute_copy(g) }
}
const fn field(g: Glyph4) -> usize {
    let (r, mut k) = (raw(&g), 0);
    while r[k] == 0 {
        k += 1;
    }
    k
}
const OFF: usize = field(Glyph4::new(1, 0, 0, 0, 0, 0));
const SIZE: usize = field(Glyph4::new(0, 1, 0, 0, 0, 0));
/// Its width and height.
const fn size(g: &Glyph4) -> (usize, usize) {
    let s = raw(g)[SIZE] as usize;
    (s & 63, s >> 6 & 63)
}
const _: () = {
    let g = Glyph4::new(12_345, 41, 52, -3, 5, 6);
    assert!(size_of::<Glyph4>() == 6 && raw(&g)[OFF] == 12_345 && size(&g).0 == 41 && size(&g).1 == 52);
};
/// The packed bytes (the rest of the array unused), how many, and where each glyph's start.
const PACK: ([u8; a::DIG_26.bits.len()], usize, [u16; N]) = {
    let (mut out, mut n, mut at, mut k) = ([0; a::DIG_26.bits.len()], 0, [0; N], 0);
    while k < N {
        let g = &a::DIG_26.glyphs[k];
        let (w, h) = size(g);
        at[k] = n as u16;
        let mut y = 0;
        while y < h {
            n = pack_row(g.off as usize * 2 + y * w, w, &mut out, n);
            y += 1;
        }
        k += 1;
    }
    (out, n, at)
};
static PACKED: [u8; PACK.1] = {
    let (mut b, mut k) = ([0; PACK.1], 0);
    while k < b.len() {
        b[k] = PACK.0[k];
        k += 1;
    }
    b
};
static PACKED_GLYPHS: [Glyph4; N] = {
    let (mut t, mut k) = ([const { Glyph4::new(0, 0, 0, 0, 0, 0) }; N], 0);
    while k < N {
        let mut g = raw(&a::DIG_26.glyphs[k]);
        g[OFF] = PACK.2[k];
        // SAFETY: a record of Ferrite's with another place in it ([`raw`]); any three u16 are one
        t[k] = unsafe { core::mem::transmute::<[u16; 3], Glyph4>(g) };
        k += 1;
    }
    t
};

/// Pixel `i` of Ferrite's DIG_26.
const fn px(i: usize) -> u8 {
    a::DIG_26.bits[i / 2] >> (4 - 4 * (i % 2)) & 15
}

/// How many pixels from `i` on, of `max`, are as it is.
const fn run(i: usize, max: usize) -> usize {
    let mut n = 1;
    while n < max && px(i + n) == px(i) {
        n += 1;
    }
    n
}

/// The row of `w` pixels from `at` in the fewest bytes, into `out` from `n`; where it ends.
const fn pack_row(at: usize, w: usize, out: &mut [u8], mut n: usize) -> usize {
    // from the right: what the rest of the row costs from each pixel, and how many literal pixels start it (0: a run)
    let (mut cost, mut literal, mut x) = ([0; 64], [0; 64], w);
    while x > 0 {
        x -= 1;
        let blank_or_full = px(at + x) % 15 == 0;
        cost[x] = if blank_or_full { 1 + cost[x + run(at + x, w - x)] } else { usize::MAX };
        let mut k = 1;
        while x + k <= w {
            let c = 1 + (k + 1) / 2 + cost[x + k];
            if c < cost[x] {
                (cost[x], literal[x]) = (c, k);
            }
            k += 1;
        }
    }
    while x < w {
        let k = literal[x];
        if k == 0 {
            let r = run(at + x, w - x);
            out[n] = (r - 1) as u8 | if px(at + x) == 15 { 0x40 } else { 0 };
            n += 1;
            x += r;
            continue;
        }
        out[n] = 0x80 | (k - 1) as u8;
        n += 1;
        let mut i = 0;
        while i < k {
            out[n + i / 2] |= px(at + x + i) << (4 - 4 * (i % 2));
            i += 1;
        }
        n += (k + 1) / 2;
        x += k;
    }
    n
}
