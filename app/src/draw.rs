//! Shared drawing for the screens, all through ferrite-ui's widgets, fonts and colours (Ferrite's look, unchanged).
use crate::model::*;
use crate::store::Store;
use crate::App;
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B, SBAR_H};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// What a screen draws: everything, what a key changed, or what the radio's readings changed.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Draw {
    Full,
    Part,
    Live,
}

/// The line under the status bar, the list under it (Ferrite's 23 px rows) and the help box above the hints.
pub(crate) const HEAD_Y: i32 = SBAR_H;
pub(crate) const LIST_Y: i32 = 41;
pub(crate) const ROW_H: i32 = 23;
pub(crate) const HELP_H: i32 = 44;
pub(crate) const HELP_Y: i32 = w::HINT_Y - HELP_H - 2;
pub(crate) const ROWS: usize = ((HELP_Y - LIST_Y) / ROW_H) as usize;

pub(crate) fn header(lcd: &mut AnyPanel<'_>, left: &[u8], right: &[u8]) {
    canvas::banded(lcd, 0, HEAD_Y, W, LIST_Y - HEAD_Y, BG, |b| {
        b.text4(8, HEAD_Y + 15, left, &BODY, SUB, BG);
        if !right.is_empty() {
            b.text4_aligned(W - 8, HEAD_Y + 15, Align::Right, right, &BODY, SUB, BG);
        }
    });
}

/// The active slot's line over its settings: letter, where it is, frequency, mode.
pub(crate) fn slot_line(app: &App, lcd: &mut AnyPanel<'_>) {
    let s = app.active;
    let sl = app.slots[s as usize];
    let mut head = Buf::<28>::new();
    head_text(&app.store, &sl, &mut head);
    let f3 = w::freq3(sl.f);
    canvas::banded(lcd, 0, HEAD_Y, W, LIST_Y - HEAD_Y, BG, |b| {
        w::badge(b, 8, HEAD_Y + 4, s, true, BG);
        let x = 28 + b.text4(28, HEAD_Y + 15, head.as_bytes(), &BODY, SUB, BG);
        b.text4(x + 6, HEAD_Y + 15, f3.as_bytes(), &BODY_B, TEXT, BG);
        b.text4_aligned(W - 8, HEAD_Y + 15, Align::Right, mode_name(sl.mode).as_bytes(), &BODY, SUB, BG);
    });
}

/// "VFO · 2 m" or "005 · Repeaters" (a channel's number from 1, its zone).
pub(crate) fn head_text<const N: usize>(st: &Store, sl: &Slot, out: &mut Buf<N>) {
    match sl.chan {
        Some(num) => {
            num3(out, num + 1);
            out.push(" · ".as_bytes());
            match st.get(num).map(|c| c.zone).filter(|&z| z < st.zones()) {
                Some(z) => out.push(crate::store::trim(&st.zone_name(z))),
                None => out.push(b"No zone"),
            }
        }
        None => {
            out.push("VFO · ".as_bytes());
            out.push(band(sl.f).as_bytes());
        }
    }
}

/// "NFM  T 88.5  -600k".
pub(crate) fn sub_text<const N: usize>(sl: &Slot, out: &mut Buf<N>) {
    out.push(mode_name(sl.mode).as_bytes());
    if sl.sent_tone() != 0 {
        out.push(b"  ");
        out.push(card_tone(sl.sent_tone(), sl.heard_tone()).as_bytes());
    }
    if sl.offset != 0 {
        out.push(b"  ");
        out.push(sl.shift_text().as_bytes());
    }
}

pub(crate) fn num3<const N: usize>(b: &mut Buf<N>, n: u16) {
    b.push(&[b'0' + (n / 100 % 10) as u8, b'0' + (n / 10 % 10) as u8, b'0' + (n % 10) as u8]);
}

pub(crate) fn mmss<const N: usize>(b: &mut Buf<N>, s: u32) {
    let _ = ufmt::uwrite!(b, "{}:", s / 60);
    let r = s % 60;
    b.push(&[b'0' + (r / 10) as u8, b'0' + (r % 10) as u8]);
}

pub(crate) fn value_text(it: Item, v: u8) -> Buf<16> {
    let mut b = Buf::new();
    match it.opts() {
        Opts::List(l) => b.push(l[(v as usize).min(l.len() - 1)].as_bytes()),
        Opts::Range(..) => {
            let _ = ufmt::uwrite!(b, "{}", v);
        }
    }
    b
}

/// One of a list's visible rows (Ferrite's menu row: number, name, value at the right; blue when selected).
#[allow(clippy::too_many_arguments)]
pub(crate) fn row(lcd: &mut AnyPanel<'_>, vi: usize, num: Option<u8>, name: &[u8], value: &[u8], selected: bool, grey: bool, cue: w::Cue) {
    let y = LIST_Y + vi as i32 * ROW_H;
    w::list_row(lcd, y, ROW_H, &w::Row { num, name, value, dot: false, selected, grey }, cue, true);
}

/// The list's rows from visible row `from` down, cleared.
pub(crate) fn clear_rows(lcd: &mut AnyPanel<'_>, from: usize) {
    let y = LIST_Y + from as i32 * ROW_H;
    let y1 = LIST_Y + ROWS as i32 * ROW_H;
    if y1 > y {
        lcd.fill(0, y, W, y1 - y, BG);
    }
}

pub(crate) fn cue(top: usize, n: usize) -> w::Cue {
    if n > ROWS {
        w::Cue::new(LIST_Y, ROWS as i32 * ROW_H, top as u32, ROWS as u32, n as u32)
    } else {
        w::Cue::default()
    }
}

pub(crate) fn keep_visible(sel: usize, top: usize) -> usize {
    if sel < top {
        sel
    } else if sel >= top + ROWS {
        sel + 1 - ROWS
    } else {
        top
    }
}

pub(crate) fn help(lcd: &mut AnyPanel<'_>, text: &str, path: &[u8]) {
    w::help_box(lcd, HELP_Y, HELP_H, text.as_bytes(), path);
}

/// The S-meter: 20 segments, green, the top three amber (Ferrite's colours).
pub(crate) fn meter(lcd: &mut AnyPanel<'_>, x: i32, y: i32, lit: u8, bg: u16) {
    canvas::banded(lcd, x, y, 20 * 9, 7, bg, |b| {
        for i in 0..20u8 {
            let c = if i < lit {
                if i < 17 {
                    GREEN
                } else {
                    AMBER
                }
            } else {
                LINE
            };
            b.fill_r(x + i as i32 * 9, y, 7, 7, 2, c);
        }
    });
}

/// A card's ground and border (Ferrite's home cards: blue around the active one).
pub(crate) fn card_frame(lcd: &mut impl Panel, y: i32, h: i32, c: u16, active: bool) {
    lcd.fill_r(6, y, 228, h, 3, SURFACE);
    w::card_border(lcd, 6, y, 228, h, c, active, BG);
}

/// The panel the screens draw on, whichever it is: the radio's own, or Live View's listener (readback.rs). Behind a table
/// of functions (v0.64), so there is one copy of the drawing code: made for each of the two it was 20.6 KB more.
pub(crate) struct AnyPanel<'a>(pub(crate) &'a mut dyn Panel);

impl Panel for AnyPanel<'_> {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.0.window(x0, y0, x1, y1)
    }
    fn push(&mut self, c: u16, n: u32) {
        self.0.push(c, n)
    }
    fn push_buf(&mut self, px: &[u16]) {
        self.0.push_buf(px)
    }
    fn text_hint(&mut self, a: i32, b: i32, c: i32, d: i32, s: &[u8]) {
        self.0.text_hint(a, b, c, d, s)
    }
    fn text_style(&mut self, f: &'static ferrite_ui::font4::Font4, a: u16, b: u16) {
        self.0.text_style(f, a, b)
    }
    fn mask_hint(&mut self, a: i32, b: i32, c: i32, d: i32, k: u16) {
        self.0.mask_hint(a, b, c, d, k)
    }
    fn text_only(&self) -> bool {
        self.0.text_only()
    }
    fn rows(&self) -> (i32, i32) {
        self.0.rows()
    }
    fn input_pending(&self) -> bool {
        self.0.input_pending()
    }
    fn offscreen(&self) -> bool {
        self.0.offscreen()
    }
    fn rec(&mut self) -> Option<&mut dyn ferrite_ui::canvas::Record> {
        self.0.rec()
    }
}
