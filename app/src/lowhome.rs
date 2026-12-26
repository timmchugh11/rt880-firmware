//! Low Power Mode's home (PWR-24.7: Ferrite's screens/lowpower.rs, its RT-950 drawing): while the mode is on, home is drawn
//! this way instead of MENU 0 7 2's layout; the keys are home's. Its own colours in every theme: an amber band at the top
//! (LOW POWER, the clock, the battery) and at the bottom (the hints), amber sides, and the active slot alone, large, on black.
//! While SIDE1 and SIDE2 are held a box over the frequency fills until the mode ends.
//!
//! On a page of the SPI flash (App::draw_more). Without that page, and for whatever is drawn on the air, home is as
//! always; PTT's own screen is the same in the mode as out of it.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::model::*;
use crate::scope::{all_dirty, dirty, hash};
use crate::{home, tx, App};
use ferrite_app::lpm::LPM_COMBO_MS;
use ferrite_ui::fonts::{BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{H, W};
use ferrite_ui::text::{Buf, Zero};
use ferrite_ui::widgets as w;

const AMBER: u16 = rgb565(0xFF, 0xB0, 0x00);
const BLACK: u16 = 0;
const WHITE: u16 = rgb565(0xFF, 0xFF, 0xFF);
const SUB: u16 = rgb565(0xE8, 0xE4, 0xD8);
const DIM: u16 = rgb565(0xC8, 0xC2, 0xB2);
const EMPTY: u16 = rgb565(0x8A, 0x84, 0x74);
const GREEN: u16 = rgb565(0x4C, 0xFF, 0x8F);

/// The bands, the sides, the text's column.
const TOP_H: i32 = 26;
const BOTTOM_Y: i32 = H - 26;
const SIDE: i32 = 4;
const X: i32 = 14;
const TW: i32 = W - 28;
/// The rows: each part's box, and its text's baseline.
const HEAD: (i32, i32, i32) = (34, 64, 56);
const FREQ: (i32, i32, i32) = (64, 130, 120);
const INFO: (i32, i32, i32) = (130, 172, 158);
const METER: (i32, i32, i32) = (172, 270, 210);
const HEARD_BASE: i32 = 284;
/// The meter: 8 blocks of 23 x 32, 27 apart.
const BLOCKS: i32 = 8;
const METER_Y: i32 = 228;

/// What is drawn again when what it shows changed (scope.rs's dirty).
const R_FRAME: usize = 0;
const R_TOP: usize = 1;
const R_HEAD: usize = 2;
const R_FREQ: usize = 3;
const R_INFO: usize = 4;
const R_METER: usize = 5;
const R_HEARD: usize = 6;
const R_LINE: usize = 7;
const R_BOX: usize = 8;

/// The black between the sides, from `y0` to `y1`.
fn clear(lcd: &mut AnyPanel<'_>, y0: i32, y1: i32) {
    lcd.fill(SIDE, y0, W - 2 * SIDE, y1 - y0, BLACK);
}

fn text(lcd: &mut AnyPanel<'_>, (y0, y1, base): (i32, i32, i32), wide: i32, s: &[u8], c: u16) {
    w::field(lcd, X, wide, y0, y1, base, w::fit_name(s, &TITLE, wide), &w::st(&TITLE, c, BLACK, Align::Left));
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    let a = app.active as usize;
    let sl = app.slots[a];
    let (rx, rssi) = (app.live.rx[a], app.live.rssi[a]);
    // the box over the frequency going: what was under it again
    let hold = app.leaving().map(|ms| 200 * ms.min(LPM_COMBO_MS) as i32 / LPM_COMBO_MS as i32);
    let boxed = dirty(app, R_BOX, hold.map_or(1, |f| f as u32 + 2));
    if boxed && hold.is_none() {
        [R_HEAD, R_FREQ, R_INFO].iter().for_each(|&r| app.scope_hash[r].set(0));
    }
    if dirty(app, R_FRAME, 1) {
        lcd.fill(0, TOP_H, SIDE, BOTTOM_Y - TOP_H, AMBER);
        lcd.fill(W - SIDE, TOP_H, SIDE, BOTTOM_Y - TOP_H, AMBER);
        clear(lcd, TOP_H, HEAD.0);
    }
    // LOW POWER, the clock, the battery
    let (clock, pct) = (app.clock(), app.live.battery_pct);
    if dirty(app, R_TOP, hash(&[&clock.unwrap_or(u16::MAX).to_le_bytes(), &[pct]])) {
        lcd.fill(0, 0, W, TOP_H, AMBER);
        let band = |lcd: &mut AnyPanel<'_>, x: i32, wide: i32, s: &[u8], al: Align| {
            w::field(lcd, x, wide, 0, TOP_H, 18, s, &w::st(&BODY_B, BLACK, AMBER, al));
        };
        band(lcd, 8, 90, b"LOW POWER", Align::Left);
        if let Some(m) = clock {
            let mut t = Buf::<8>::new();
            let _ = ufmt::uwrite!(t, "{}:{}", Zero((m / 60) as u32, 2), Zero((m % 60) as u32, 2));
            band(lcd, 98, 44, t.as_bytes(), Align::Center);
        }
        let mut p = Buf::<6>::new();
        let _ = ufmt::uwrite!(p, "{}%", pct);
        band(lcd, 172, 60, p.as_bytes(), Align::Right);
    }
    // where it is, and RX: black on a filled block, an outline is all but gone at the mode's light
    let mut h = Buf::<28>::new();
    head_text(&app.store, &sl, &mut h);
    if dirty(app, R_HEAD, hash(&[h.as_bytes(), &[rx as u8]])) {
        clear(lcd, HEAD.0, HEAD.1);
        text(lcd, HEAD, TW - if rx { 44 } else { 0 }, h.as_bytes(), SUB);
        if rx {
            let wide = text4_width(b"RX", &TITLE) + 12;
            let _tag = w::over_screen();
            w::field(lcd, X + TW - wide, wide, HEAD.2 - 16, HEAD.2 + 4, HEAD.2, b"RX", &w::st(&TITLE, BLACK, GREEN, Align::Center));
        }
    }
    let f = app.shown(&sl);
    if dirty(app, R_FREQ, f | 1 << 31) {
        clear(lcd, FREQ.0, FREQ.1);
        w::freq(lcd, 10, 232, FREQ.2, f, &DIG_46, &DIG_28, WHITE, SUB, BLACK);
    }
    // mode, tone, shift, power: two spaces between them where they fit, else one
    let power = if tx::refusal_with(app, true).is_some_and(|(why, _)| why != tx::COOLING) { "No TX" } else { POWER_CHIP[sl.power as usize % 3] };
    let (tone, shift) = (card_tone(sl.sent_tone(), sl.heard_tone()), home::shift_or_step(&sl));
    let mut line = Buf::<40>::new();
    for gap in [&b"  "[..], b" "] {
        line.clear();
        line.push(mode_name(sl.mode).as_bytes());
        for part in [tone.as_bytes(), shift.as_bytes(), power.as_bytes()].into_iter().filter(|p| !p.is_empty()) {
            line.push(gap);
            line.push(part);
        }
        if text4_width(line.as_bytes(), &TITLE) <= TW {
            break;
        }
    }
    if dirty(app, R_INFO, hash(&[line.as_bytes()])) {
        clear(lcd, INFO.0, INFO.1);
        let font = if text4_width(line.as_bytes(), &TITLE) > TW { &BODY_B } else { &TITLE };
        w::field(lcd, X, TW, INFO.0, INFO.1, INFO.2, line.as_bytes(), &w::st(font, SUB, BLACK, Align::Left));
    }
    // the signal and its blocks, or Quiet
    let lit = if rx { (w::meter_level(rssi) as u32 * BLOCKS as u32).div_ceil(w::METER_SEGS as u32) as i32 } else { 0 };
    let level = if rx { home::level(app, rssi) } else { Buf::from(b"Quiet") };
    if dirty(app, R_METER, hash(&[level.as_bytes(), &[lit as u8, rx as u8]])) {
        clear(lcd, METER.0, METER.1);
        text(lcd, (METER.0, METER_Y - 4, METER.2), TW, level.as_bytes(), if rx { GREEN } else { DIM });
        for i in 0..BLOCKS {
            let x = X + i * 27;
            if i < lit {
                lcd.fill(x, METER_Y, 23, 32, GREEN);
            } else {
                lcd.frame(x, METER_Y, 23, 32, EMPTY);
                lcd.frame(x + 1, METER_Y + 1, 21, 30, EMPTY);
            }
        }
    }
    // PWR-24.8: the last reception on this slot
    let mut heard = Buf::<32>::new();
    if let Some((s, peak)) = app.heard_last().filter(|_| !rx) {
        heard.push(b"Heard ");
        age(&mut heard, s);
        heard.push(" ago \u{b7} ".as_bytes());
        heard.push(home::level(app, peak).as_bytes());
    }
    if dirty(app, R_HEARD, hash(&[heard.as_bytes()])) {
        clear(lcd, METER.1, BOTTOM_Y);
        text(lcd, (METER.1, BOTTOM_Y - 4, HEARD_BASE), TW, heard.as_bytes(), SUB);
    }
    // home's hints, PTT in the middle; a toast covers the hint bar's rows alone
    let hints = app.hints().pairs();
    let l = hints.all();
    let toast = app.toast.is_some();
    w::hint_from(BOTTOM_Y);
    let _own = w::hint_own();
    if dirty(app, R_LINE, l.iter().fold(toast as u32 + 1, |k, p| k.rotate_left(5) ^ hash(&[p.0.as_bytes(), p.1.as_bytes()]))) {
        lcd.fill(0, BOTTOM_Y, W, if toast { w::HINT_Y } else { H } - BOTTOM_Y, AMBER);
        if let (false, [first, .., last]) = (toast, l) {
            let mut put = |x: i32, (k, t): (&str, &str), draw: bool| w::key_label_in(lcd, x, 312, k, t, (BLACK, BLACK, AMBER), draw);
            let end = 8 + put(8, *first, true);
            let last_x = W - 8 - put(0, *last, false);
            put(last_x, *last, true);
            let talk = ("PTT", "Talk");
            let wide = put(0, talk, false);
            put(end + (last_x - end - wide) / 2, talk, true);
        }
    }
    if let Some(fill) = hold.filter(|_| boxed) {
        let _box = w::over_screen();
        let (x, y, bw, bh) = (8, 74, W - 16, 96);
        lcd.fill(x, y, bw, bh, AMBER);
        lcd.fill(x + 2, y + 2, bw - 4, bh - 4, BLACK);
        w::field(lcd, x + 12, bw - 24, y + 10, y + 36, y + 32, b"Leaving", &w::st(&TITLE, AMBER, BLACK, Align::Left));
        w::field(lcd, x + 12, bw - 24, y + 36, y + 62, y + 58, b"Keep both held.", &w::st(&TITLE, WHITE, BLACK, Align::Left));
        lcd.fill(x + 12, y + 72, bw - 24, 10, EMPTY);
        lcd.fill(x + 12, y + 72, fill, 10, AMBER);
    }
}
