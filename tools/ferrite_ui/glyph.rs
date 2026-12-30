/// Four bytes per glyph. The font generator collects the distinct horizontal and
/// vertical measurements separately. The indices are checked at compile time.
#[derive(Clone, Copy)]
pub struct Glyph4 {
    pub off: u16,
    horizontal: u8,
    vertical: u8,
}

include!("metrics.rs");

const fn index(table: &[u16], v: u16) -> u8 {
    let mut k = 0;
    while k < table.len() {
        if table[k] == v {
            assert!(k <= 255);
            return k as u8;
        }
        k += 1;
    }
    panic!("missing glyph metrics")
}

impl Glyph4 {
    pub const fn new(off: u16, w: u8, h: u8, x: i8, y: i8, adv: u8) -> Self {
        assert!(w < 32 && h < 64 && x >= -1 && x <= 6 && y <= 1);
        let horizontal = index(&X, w as u16 | ((x + 1) as u16) << 5 | (adv as u16) << 8);
        let vertical = index(&Y, h as u16 | ((1 - y as i16) as u16) << 6);
        let g = Glyph4 { off, horizontal, vertical };
        assert!(g.w() == w as i32 && g.h() == h as i32);
        assert!(g.x() == x as i32 && g.y() == y as i32 && g.adv() == adv as i32);
        g
    }

    /// How many pixels it has.
    pub const fn pixels(&self) -> usize {
        (self.w() * self.h()) as usize
    }

    /// The same glyph with its pixels at `off`.
    pub const fn moved(&self, off: u16) -> Self {
        Glyph4 { off, horizontal: self.horizontal, vertical: self.vertical }
    }

    pub const fn w(&self) -> i32 {
        (X[self.horizontal as usize] & 31) as i32
    }

    pub const fn h(&self) -> i32 {
        (Y[self.vertical as usize] & 63) as i32
    }

    pub const fn x(&self) -> i32 {
        (X[self.horizontal as usize] >> 5 & 7) as i32 - 1
    }

    pub const fn y(&self) -> i32 {
        1 - (Y[self.vertical as usize] >> 6) as i32
    }

    pub const fn adv(&self) -> i32 {
        (X[self.horizontal as usize] >> 8) as i32
    }
}
