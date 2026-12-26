//! Ferrite's arrows (its screens/lists.rs): the small one beside a distance, and a station's compass.
use crate::draw::AnyPanel;
use crate::geo::{cos10, isqrt, sin10};
use ferrite_ui::fonts::BODY;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;

/// A dart with a notched tail around (cx, cy), `r` from there to its tip, pointing `deg` clockwise from up. Its box is
/// (cx - r, cy - r), 2r + 1 square, `bg` around it.
#[inline(never)]
pub(crate) fn arrow(lcd: &mut dyn Panel, cx: i32, cy: i32, r: i32, deg: u16, c: u16, bg: u16) {
    dart(lcd, cx, cy, r, deg, c, bg);
}

/// The same, for another page's one call: what two pages share stays in the image, so each has its own.
#[inline(always)]
pub(crate) fn dart(lcd: &mut dyn Panel, cx: i32, cy: i32, r: i32, deg: u16, c: u16, bg: u16) {
    let lcd = &mut AnyPanel(lcd);
    lcd.fill(cx - r, cy - r, 2 * r + 1, 2 * r + 1, bg);
    let (s, co) = (sin10(deg as i32 * 10), cos10(deg as i32 * 10));
    // the tip, the right wing, the notch, the left wing: sixteenths of r, turned
    let mut p = [(0, -16), (11, 14), (0, 6), (-11, 14)];
    for q in &mut p {
        let (x, y) = *q;
        *q = ((x * co - y * s) * r / 65_536, (x * s + y * co) * r / 65_536);
    }
    // each half, its corners clockwise: a pixel is in it when it is on the right of all three sides (plain loops: closures would
    // stay in the image, for every page)
    for h in [1, 2] {
        let t = [p[0], p[h], p[h + 1]];
        for y in -r..=r {
            // (a triangle's pixels in a line are one run)
            let (mut from, mut to) = (0, -1);
            for x in -r..=r {
                let mut inside = true;
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    inside &= (b.0 - a.0) * (y - a.1) >= (b.1 - a.1) * (x - a.0);
                }
                if inside {
                    from = if to < from { x } else { from };
                    to = x;
                }
            }
            lcd.fill(cx + from, cy + y, to - from + 1, 1, c);
        }
    }
}

/// A ring with N at its top and an arrow to the station; a dash when nothing says where that is.
#[inline(never)]
pub(crate) fn compass(lcd: &mut dyn Panel, cx: i32, cy: i32, r: i32, deg: Option<u16>) {
    let lcd = &mut AnyPanel(lcd);
    for dy in -r..=r {
        let half = |r: i32| isqrt((r * r - dy * dy).max(0) as u64) as i32;
        let (xo, xi) = (half(r), if dy.abs() < r - 2 { half(r - 2) } else { -1 });
        lcd.fill(cx - xo, cy + dy, xo - xi, 1, LINE);
        lcd.fill(cx + xi + 1, cy + dy, xo - xi, 1, LINE);
    }
    lcd.text4(cx - 4, cy - r + 17, b"N", &BODY, SUB, BG);
    match deg {
        Some(d) => {
            arrow(lcd.0, cx, cy, r / 2, d, BLUE, BG);
            lcd.fill_r(cx - 2, cy - 2, 5, 5, 2, TEXT);
        }
        None => lcd.fill(cx - 6, cy, 13, 2, SUB),
    }
}
