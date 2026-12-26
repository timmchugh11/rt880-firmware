//! The tone picker: Ferrite's (TONE-2, TONE-2.1, MENU-17, MENU-20) on the RT-880's keys. The RX and TX tones
//! apart, each a mode (Off, CTCSS, DCS-N, DCS-I) and a value in it, so every cross mode is just a pair; any
//! CTCSS from 60.0 to 260.0 Hz and any DCS code D000-D777 can be typed (TONE-15). Ferrite's own tone code
//! (`ferrite_app::screens::tones`, `ferrite_app::slot`) does the modes, the steps and the typing.
//!
//! Keys: ▲▼ pick RX or TX (as Ferrite). The RT-880 has no ◀▶ and no tuning knob: \* changes the mode (Ferrite's
//! ▶; hold \* the other way, its ◀) and SIDE2 + ▲▼ step the value within the mode (the knob). Digits type a tone
//! (885 is 88.5 Hz, 100 is 100.0 Hz) or, on a DCS mode, the code in octal; # turns the tone off; MENU keeps (on a
//! channel, into its record, EDIT-4); EXIT puts both back. Ferrite's second page (a channel's end tone and tail)
//! is left out with transmit.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::{App, Item, Screen};
use ferrite_app::screens::tones::{mode_of, step_in_mode, typed_tone, with_mode, MODE_NAMES};
use ferrite_app::slot::{tone_at, tone_custom, tone_index, DCS_FLAG, DCS_INV};
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

#[derive(Clone, Copy)]
pub(crate) struct Tones {
    /// 0 RX, 1 TX.
    pub row: u8,
    /// Both tones when it opened (RX, TX): EXIT puts them back.
    pub old: (u16, u16),
    /// Digits typed so far and when the last came (a pause of TYPE_MS starts a new number).
    pub typed: u16,
    pub nt: u8,
    pub at: u32,
}

impl Tones {
    pub(crate) const fn new() -> Self {
        Tones { row: 1, old: (0, 0), typed: 0, nt: 0, at: 0 }
    }
}

const TYPE_MS: u32 = 1500;

fn get(app: &App, rx: bool) -> u16 {
    let s = &app.slots[app.active as usize];
    if rx { s.rx_tone } else { s.tone }
}

/// One tone on the active slot, live (MENU-19: the receiver follows at once).
fn set(app: &mut App, rx: bool, t: u16) {
    let s = &mut app.slots[app.active as usize];
    if rx {
        s.rx_tone = t;
    } else {
        s.tone = t;
    }
    app.part = true;
}

/// MENU on Tones (Quick): opens on the TX row, as Ferrite's.
pub(crate) fn open(app: &mut App) {
    if app.refused(Item::Tones) {
        return;
    }
    let s = app.slots[app.active as usize];
    app.tones = Tones { row: 1, old: (s.rx_tone, s.tone), typed: 0, nt: 0, at: 0 };
    app.go(Screen::Tones);
}

/// Where a mode's values start in `tone_at`'s order, and how many it has (Ferrite's mode_range).
fn mode_range(m: u8) -> (i32, i32) {
    match m {
        1 => (1, 50),
        2 => (51, 104),
        3 => (155, 104),
        _ => (0, 1),
    }
}

/// "CTCSS", "DCS normal", "DCS inverted", "" off; "... custom" off the lists (TONE-15).
fn kind(t: u16) -> &'static str {
    match t {
        0 => "",
        _ if t & DCS_FLAG == 0 && tone_custom(t) => "CTCSS custom",
        _ if t & DCS_FLAG == 0 => "CTCSS",
        _ if tone_custom(t) => "DCS custom",
        _ if t & DCS_INV == 0 => "DCS normal",
        _ => "DCS inverted",
    }
}

fn text(t: u16, b: &mut Buf<16>) {
    ferrite_app::slot::tone_text(t, b);
    if b.is_empty() {
        b.set(b"Off");
    }
}

/// EDIT-4: on a channel, the tones kept into its record.
fn save_channel(app: &mut App) {
    let a = app.active as usize;
    let sl = app.slots[a];
    let Some(num) = sl.chan else { return };
    let Some(mut c) = app.store.get(num) else { return };
    let old = c;
    if c.cfg.rx_tone == sl.rx_tone && c.cfg.tx_tone == sl.tone {
        return;
    }
    c.cfg.rx_tone = sl.rx_tone;
    c.cfg.tx_tone = sl.tone;
    app.ched.undo = Some(old); // from the channel editor: \* undoes this, not the change before it
    crate::chans::put(app, c);
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let mut s = app.tones;
    let rx = s.row == 0;
    match ev {
        // the knob: SIDE2 + ▲▼ step the value within its mode
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if app.side_down[1] => {
            app.side_used[1] = true;
            let d = if ev.key() == Key::Up { 1 } else { -1 };
            set(app, rx, step_in_mode(get(app, rx), d));
            s.nt = 0;
        }
        // ▲▼: RX or TX
        Ev::Down(Key::Up) | Ev::Down(Key::Down) => {
            s.row ^= 1;
            s.nt = 0;
        }
        // TONE-2.1: the mode (Ferrite's ▶; hold \* its ◀), the value starts again in it
        Ev::Short(Key::Star) | Ev::Long(Key::Star) => {
            let t = get(app, rx);
            let d = if matches!(ev, Ev::Short(_)) { 1 } else { -1 };
            let m = (mode_of(t) as i32 + d).rem_euclid(4) as u8;
            set(app, rx, with_mode(t, m));
            s.nt = 0;
        }
        Ev::Short(Key::Digit(d)) => {
            if s.nt == 0 || s.nt >= 4 || app.now.wrapping_sub(s.at) > TYPE_MS {
                (s.typed, s.nt) = (0, 0);
            }
            (s.typed, s.nt, s.at) = (s.typed * 10 + d as u16, s.nt + 1, app.now);
            let t = get(app, rx);
            let dcs = (t & DCS_FLAG != 0).then_some(t & DCS_INV);
            if let Some(t) = typed_tone(s.typed, dcs) {
                set(app, rx, t);
            }
        }
        // MENU-18: off is the default
        Ev::Short(Key::Hash) => set(app, rx, 0),
        // MENU-20: MENU keeps, EXIT puts both back
        Ev::Short(Key::Menu) => {
            save_channel(app);
            return app.back();
        }
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => {
            set(app, true, s.old.0);
            set(app, false, s.old.1);
            return if matches!(ev, Ev::Short(_)) { app.back() } else { app.home() };
        }
        _ => return,
    }
    app.tones = s;
    app.part = true;
}

/// Ferrite's picker column (forms::picker): the values around the current one, the current in the middle, blue.
fn picker(lcd: &mut impl Panel, x: i32, y: i32, w_: i32, rows: i32, rh: i32, cur: i32, n: i32, text: impl Fn(i32, &mut Buf<16>), bg: u16) {
    let mid = rows / 2;
    let mut b = Buf::<16>::new();
    for r in 0..rows {
        let ry = y + r * rh;
        let k = r - mid;
        if !(n > rows || (cur + k >= 0 && cur + k < n)) {
            lcd.fill(x, ry, w_, rh, bg);
            continue;
        }
        text((cur + k).rem_euclid(n), &mut b);
        let base = ry + rh / 2 + 5;
        if k == 0 {
            canvas::banded(lcd, x, ry, w_, rh, bg, |lcd| {
                lcd.fill_r(x, ry, w_, rh, 1, BLUE);
                w::field(lcd, x + 8, w_ - 16, ry + 1, ry + rh - 1, base, b.as_bytes(), &w::st(&BODY_B, BLUE_FG, BLUE, Align::Center));
            });
        } else {
            let c = if k.abs() == 1 { TEXT } else { DIM };
            w::field(lcd, x, w_, ry, ry + rh, base, b.as_bytes(), &w::st(&BODY, c, bg, Align::Center));
        }
    }
}

/// Ferrite's drawing (ui/rt950/tones.rs): the two tone rows, the modes, the values in this one, the typing note.
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let s = app.tones;
    if d == Draw::Full {
        slot_line(app, lcd);
        help_at(lcd, crate::helptext::words::APART, b"MENU 4");
    }
    let (rx, tx) = (get(app, true), get(app, false));
    for (i, (label, t)) in [("RX tone", rx), ("TX tone", tx)].into_iter().enumerate() {
        let f = s.row as usize == i;
        let y = 46 + i as i32 * 36;
        let (bg, border) = if f { (FOCUS, BLUE) } else { (BG, LINE) };
        canvas::banded(lcd, 6, y, 228, 33, BG, |lcd| {
            lcd.fill_r(6, y, 228, 33, 2, bg);
            let mut b = Buf::<16>::new();
            text(t, &mut b);
            w::field(lcd, 14, 70, y + 2, y + 30, y + 21, label.as_bytes(), &w::st(&UI_12, if f { BLUE } else { SUB }, bg, Align::Left));
            w::field(lcd, 84, 54, y + 2, y + 30, y + 21, b.as_bytes(), &w::st(&UI_12B, TEXT, bg, Align::Left));
            w::field(lcd, 138, 88, y + 2, y + 30, y + 21, kind(t).as_bytes(), &w::st(&UI_12, SUB, bg, Align::Right));
            if f {
                w::knob_mark(lcd, 14 + text4_width(label.as_bytes(), &UI_12) + 4, y + 9, BLUE, bg);
            }
            lcd.frame_r(6, y, 228, 33, 2, border);
        });
    }
    let t = if s.row == 0 { rx } else { tx };
    let m = mode_of(t);
    let names: [&[u8]; 4] = MODE_NAMES.map(|n| n.as_bytes());
    canvas::banded(lcd, 8, 122, 224, 17, BG, |lcd| w::chips_sel(lcd, 8, 122, 224, &names, Some(m as usize), BG));
    canvas::banded(lcd, 40, 140, 160, 72, BG, |lcd| {
        if m == 0 {
            w::field(lcd, 40, 160, 146, 200, 177, b"No tone", &w::st(&UI_12, DIM, BG, Align::Center));
        } else {
            let (lo, n) = mode_range(m);
            picker(lcd, 40, 146, 160, 3, 18, tone_index(t) - lo, n, |i, b| text(tone_at(lo + i), b), BG);
        }
    });
    let mut typed = Buf::<32>::new();
    if s.nt > 0 && app.now.wrapping_sub(s.at) <= TYPE_MS {
        let _ = ufmt::uwrite!(typed, "Typed {}", s.typed);
    }
    let note: &[u8] = if typed.is_empty() { b"885 is 88.5 Hz; any 60-260 Hz" } else { typed.as_bytes() };
    w::field(lcd, 8, 224, 216, 233, 229, note, &w::st(&UI_12, if typed.is_empty() { DIM } else { TEXT }, BG, Align::Center));
}
