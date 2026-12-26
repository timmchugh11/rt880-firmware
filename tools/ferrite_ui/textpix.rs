//! Not Ferrite's (tools/ferrite_ui.py puts this here): on the RT-880 the pixels of three of its four text fonts, the bold body, the
//! menus' and the titles', are on the SPI flash, after the pages of code (rt880-app's overlay.rs). Their tables stay built in, so
//! measuring and fitting a text reads nothing. The body font is built in and has all their characters, each narrower: without
//! good pixels every text is drawn in it, never blank and nowhere too wide.
//!
//! Such a font has no `bits` in the radio's image and says in `spi` which it is (`at`: 0, 1, 2) and how long. The pixels
//! themselves are in the build's ELF alone (`.text_font.N`, radio/memory.x), where tools/pages.py takes them from. On the PC
//! they are built in as any font's.
use crate::font4::{Font4, SpiBits};
use core::sync::atomic::{AtomicPtr, Ordering::Relaxed};

/// Font `n`'s bytes from `off` on; false: that font isn't there, or isn't good. (No bytes: only asks.)
pub type Read = fn(n: u32, off: u32, to: &mut [u8]) -> bool;

static READ: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

/// The radio's reader.
pub fn set_reader(r: Read) {
    READ.store(r as *mut (), Relaxed);
}

/// Font `n`'s `bits` and `spi` (assets.rs).
pub(crate) const fn bits(b: &'static [u8]) -> &'static [u8] {
    if cfg!(target_os = "none") { &[] } else { b }
}
pub(crate) const fn spi(n: u32, b: &[u8]) -> Option<SpiBits> {
    if cfg!(target_os = "none") { Some(SpiBits { at: n, len: b.len() as u32 }) } else { None }
}

/// Which font on the SPI flash `f` is, if it is one of these.
#[inline]
pub(crate) fn on_spi(f: &Font4) -> Option<u32> {
    match f.spi {
        Some(s) if !f.rle && f.bits.is_empty() => Some(s.at),
        _ => None,
    }
}

/// `f`, or the body font while `f`'s pixels aren't there.
pub(crate) fn usable(f: &'static Font4) -> &'static Font4 {
    match on_spi(f) {
        Some(n) if !read(n, 0, &mut []) => &crate::fonts::BODY,
        _ => f,
    }
}

#[inline(never)]
pub(crate) fn read(n: u32, off: u32, to: &mut [u8]) -> bool {
    let r = READ.load(Relaxed);
    if r.is_null() {
        return false;
    }
    // SAFETY: only set_reader stores it, from a Read
    unsafe { core::mem::transmute::<*mut (), Read>(r)(n, off, to) }
}

/// The characters of a line that keep their pixels, the most a line on the screen has, and the bytes for them all: about what
/// a line of the widest text takes. A character past either is read again for each of its rows (slower, same pixels).
const CHARS: usize = 40;
const BYTES: usize = 1024;
/// The most bytes one row of a glyph takes.
const ROW: usize = 32;

/// One line's glyphs, off the SPI flash: of each the rows drawn, read once. On the stack of the one text being drawn.
pub(crate) struct Line {
    font: u32,
    buf: [u8; BYTES],
    used: usize,
    /// Per character: where its first row read is in `buf`, plus 1, and which row that is.
    at: [(u16, u8); CHARS],
    /// The rows drawn end here (a row on the screen, not included).
    pub end: i32,
}

impl Line {
    pub fn new(font: u32, end: i32) -> Line {
        Line { font, buf: [0; BYTES], used: 0, at: [(0, 0); CHARS], end }
    }

    /// Row `gy` of character `k`'s glyph, which starts at byte `off` of its font and is `w` wide: its first byte on, and
    /// whether it starts in that byte's low half. `left`: how many rows are still to draw, this one the first.
    #[inline(never)]
    pub fn row(&mut self, k: usize, off: u16, w: usize, gy: usize, left: usize) -> (&[u8], bool) {
        let byte = |row: usize| row * w / 2;
        let (at, first) = match self.at.get(k) {
            Some(&(at, first)) if at != 0 => (at as usize - 1, first as usize),
            _ => {
                let len = |rows: usize| ((gy + rows) * w).div_ceil(2) - byte(gy);
                // the rows to come too, if there is room to keep them; or this one alone, over the last bytes
                let keep = k < CHARS && self.used + len(left) <= BYTES - ROW;
                let (at, n) = if keep { (self.used, len(left)) } else { (BYTES - ROW, len(1)) };
                let to = &mut self.buf[at..at + n];
                if !read(self.font, off as u32 + byte(gy) as u32, to) {
                    to.fill(0);
                }
                if keep {
                    self.at[k] = (at as u16 + 1, gy as u8);
                    self.used += n;
                }
                (at, gy)
            }
        };
        (&self.buf[at + byte(gy) - byte(first)..], gy * w % 2 != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::{UI_12, UI_12B, UI_14, UI_15B};
    use crate::fb::FrameBuffer;
    use crate::gfx::{text4_ink, text4_width, Align, Gfx, BG, TEXT};
    use crate::panel::W;
    use std::{string::String, vec::Vec};

    const fn moved(f: &'static Font4, n: u32) -> Font4 {
        Font4 { line_h: f.line_h, ascent: f.ascent, rle: false, codes: f.codes, glyphs: f.glyphs, bits: &[], spi: Some(SpiBits { at: n, len: f.bits.len() as u32 }) }
    }
    static SPI: [Font4; 3] = [moved(&UI_12B, 0), moved(&UI_14, 1), moved(&UI_15B, 2)];
    static BUILT: [&Font4; 3] = [&UI_12B, &UI_14, &UI_15B];
    /// A font that is missing.
    static GONE: Font4 = moved(&UI_15B, 7);

    fn flash(n: u32, off: u32, to: &mut [u8]) -> bool {
        let Some(f) = BUILT.get(n as usize) else { return false };
        // (never past the font's end: what is after it on the flash is another's)
        to.copy_from_slice(&f.bits[off as usize..][..to.len()]);
        true
    }

    fn drawn(f: &'static Font4, x: i32, s: &[u8], y0: i32, y1: i32) -> Vec<u16> {
        let mut fb = FrameBuffer::new();
        fb.px.fill(0x5555);
        fb.text4_rows(x, 60, s, f, TEXT, BG, y0, y1);
        fb.px.to_vec()
    }

    /// The same pixels as from the font built in: every character, each part of a line's rows (a band's), text off either
    /// edge, more characters than keep their pixels, and the widest ones, more than there is room for.
    #[test]
    fn the_same_pixels_from_the_flash() {
        set_reader(flash);
        for (f, b) in SPI.iter().zip(BUILT) {
            let all: Vec<char> = b.codes.chunks(2).flat_map(|r| (r[0]..r[0] + r[1]).map(|c| char::from_u32(c as u32).unwrap())).collect();
            assert!(all.len() == b.glyphs.len());
            let mut lines: Vec<String> = all.chunks(24).map(|c| c.iter().collect()).collect();
            lines.extend(["Decoders and alerts", "", " ", "&W%&W%", "iiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiiii"].map(Into::into));
            lines.push("@W%&".repeat(15));
            for s in &lines {
                assert_eq!(text4_width(s.as_bytes(), f), text4_width(s.as_bytes(), b));
                assert_eq!(text4_ink(s.as_bytes(), f), text4_ink(s.as_bytes(), b), "where the ink of {s:?} is");
                for x in [-200, -3, 0, 8, W - 30] {
                    for (y0, y1) in [(0, 320), (50, 55), (55, 61), (61, 70), (58, 59), (30, 47)] {
                        assert!(drawn(f, x, s.as_bytes(), y0, y1) == drawn(b, x, s.as_bytes(), y0, y1), "{s:?} at {x}, rows {y0}..{y1}");
                    }
                }
            }
        }
    }

    /// And through the box most texts are drawn in, cut and centred there.
    #[test]
    fn the_same_in_a_field() {
        set_reader(flash);
        for (f, b) in SPI.iter().zip(BUILT) {
            for align in [|| Align::Left, || Align::Center, || Align::Right] {
                for s in ["Menu", "A text longer than its box is, by far", "&&", ""] {
                    let [a, b] = [f, b].map(|f| {
                        let mut fb = FrameBuffer::new();
                        crate::widgets::field(&mut fb, 20, 130, 40, 70, 60, s.as_bytes(), &crate::widgets::st(f, TEXT, BG, align()));
                        fb.px.to_vec()
                    });
                    assert!(a == b, "{s:?}");
                }
            }
        }
    }

    /// Without its pixels a text is drawn in the body font, which has every character of the three, none wider or taller.
    #[test]
    fn without_them_the_body_font() {
        set_reader(flash);
        let s = "Channels \u{b1} 26".as_bytes();
        assert!(drawn(&GONE, 8, s, 0, 320) == drawn(&UI_12, 8, s, 0, 320));
        for f in BUILT {
            for r in f.codes.chunks(2) {
                for c in r[0]..r[0] + r[1] {
                    let mut b = [0; 4];
                    let s = char::from_u32(c as u32).unwrap().encode_utf8(&mut b).as_bytes();
                    assert!(UI_12.has(char::from_u32(c as u32).unwrap()) && text4_width(s, &UI_12) <= text4_width(s, f));
                }
            }
            assert!(UI_12.line_h <= f.line_h && UI_12.ascent <= f.ascent);
        }
    }
}
