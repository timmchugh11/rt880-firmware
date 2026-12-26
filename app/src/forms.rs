//! Ferrite's form parts (screens/forms.rs): a labelled field box, the keypad legend, a grid cell.
use crate::draw::AnyPanel;
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::widgets as w;

/// A field: its label then its value in one box (two rows when it is 36 px or taller), blue when focused, a text
/// cursor after the value when typing.
pub(crate) fn field_box(lcd: &mut AnyPanel<'_>, x: i32, y: i32, w_: i32, h: i32, label: &[u8], value: &[u8], focused: bool, cursor: bool) {
    let (bg, border) = if focused { (FOCUS, BLUE) } else { (BG, LINE) };
    let lc = if focused { BLUE } else { SUB };
    canvas::banded(lcd, x, y, w_, h, BG, |lcd| {
        lcd.fill_r(x, y, w_, h, 2, bg);
        let two = h >= 36 && !label.is_empty();
        let (vx, vb) = if two {
            lcd.text4(x + 8, y + 15, label, &BODY, lc, bg);
            (x + 8, y + h - 10)
        } else if label.is_empty() {
            (x + 8, y + h / 2 + 5)
        } else {
            (x + 14 + lcd.text4(x + 8, y + h / 2 + 5, label, &BODY, lc, bg), y + h / 2 + 5)
        };
        let v = w::fit_name(value, &BODY_B, x + w_ - vx - if cursor { 14 } else { 4 });
        let vw = lcd.text4(vx, vb, v, &BODY_B, TEXT, bg);
        if cursor {
            lcd.fill(vx + vw + 1, vb - 12, 7, 15, TEXT);
        }
        lcd.frame_r(x, y, w_, h, 2, border);
    });
}

/// The keypad's legend for multi-tap (Ferrite's forms::keypad): a 3 x 4 grid of keys, each with what it types.
pub(crate) fn keypad(lcd: &mut AnyPanel<'_>, y: i32, legend: impl Fn(u8) -> &'static [u8], star: &[u8], hash_: &[u8]) {
    const COLS: i32 = 3;
    const ORDER: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0, 11];
    const PITCH: i32 = (W - 12) / COLS;
    const KW: i32 = PITCH - 4;
    const DIG: [u8; 10] = *b"0123456789";
    for (i, &k) in ORDER.iter().enumerate() {
        let (cx, cy) = (8 + (i as i32 % COLS) * PITCH, y + (i as i32 / COLS) * 24);
        canvas::banded(lcd, cx, cy, KW, 22, BG, |lcd| {
            lcd.frame_r(cx, cy, KW, 22, 1, LINE);
            let (key, text): (&[u8], &[u8]) = match k {
                10 => (b"*", star),
                11 => (b"#", hash_),
                d => (core::slice::from_ref(&DIG[d as usize]), legend(d)),
            };
            let kw = lcd.text4(cx + 6, cy + 16, key, &BODY_B, TEXT, BG);
            let t = w::fit(text, &BODY, KW - 18 - kw);
            lcd.text4(cx + 12 + kw, cy + 16, t, &BODY, SUB, BG);
        });
    }
}

/// One cell of the editor's grid: its label small at the top, its value under it; blue when focused, the value
/// dim when the field is greyed.
pub(crate) fn grid_cell(lcd: &mut AnyPanel<'_>, x: i32, y: i32, w_: i32, h: i32, label: &[u8], value: &[u8], focused: bool, grey: bool) {
    let (bg, border) = if focused { (FOCUS, BLUE) } else { (SURFACE, LINE) };
    canvas::banded(lcd, x, y, w_, h, BG, |lcd| {
        lcd.fill_r(x, y, w_, h, 2, bg);
        lcd.text4(x + 5, y + 11, w::fit(label, &UI_12, w_ - 8), &UI_12, if focused { BLUE } else { SUB }, bg);
        lcd.text4(x + 5, y + 25, w::fit(value, &UI_12B, w_ - 8), &UI_12B, if grey { DIM } else { TEXT }, bg);
        lcd.frame_r(x, y, w_, h, 2, border);
    });
}
