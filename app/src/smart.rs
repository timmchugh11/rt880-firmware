//! SmartBeaconing's settings (MENU 0 5 6 6; Ferrite's APRS-24.2 and its screens/smartbeacon.rs), on a radio with a GPS receiver: the preset,
//! and its seven values. A value changed makes it Custom, from the preset's. There is no knob here: MENU or # is a step up, * a step
//! down. When a beacon is due by them: [crate::aprs::Aprs::smart]. All of it is on a page of the SPI flash.
use crate::draw::*;
use crate::geo::speed_text;
use crate::keys::{Ev, Key};
use crate::App;
use ferrite_app::aprs::{SB_ANGLE, SB_FAST_10S, SB_FAST_KMH, SB_N, SB_NAMES, SB_SLOPE_5, SB_SLOW_KMH, SB_SLOW_MIN};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const NAMES: [&str; 1 + SB_N] = ["Preset", "Slow speed", "Slow rate", "Fast speed", "Fast rate", "Turn angle", "Turn slope", "Turn time"];
/// What each does (Ferrite's manual, APRS-24.2).
const HELP: [&str; 1 + SB_N] = [
    "Walking, Cycling, Driving, or your own values.",
    "Below it a beacon goes at the slow rate.",
    "The longest between two beacons.",
    "From it on a beacon goes at the fast rate.",
    "Between two beacons at speed.",
    "A turn this wide sends one, and more when slow.",
    "How much wider a turn has to be when slow.",
    "The shortest after a beacon for a turn's.",
];

/// A rate in seconds: "3 min", "90 s".
fn rate(b: &mut Buf<16>, s: u32) {
    let _ = if s % 60 == 0 { uwrite!(b, "{} min", s / 60) } else { uwrite!(b, "{} s", s) };
}

/// (Of the menu's row too: not on the page.)
pub(crate) fn preset(app: &App) -> &'static str {
    SB_NAMES[app.acfg.sb_preset as usize % SB_NAMES.len()]
}

fn value(app: &App, row: usize) -> Buf<16> {
    let mut b = Buf::new();
    let Some(i) = row.checked_sub(1) else {
        b.push(preset(app).as_bytes());
        return b;
    };
    let x = app.acfg.sb_values()[i % SB_N] as u32;
    match i {
        SB_SLOW_KMH | SB_FAST_KMH => speed_text(&mut b, x as u16, app.set.units),
        SB_SLOW_MIN => rate(&mut b, x * 60),
        SB_FAST_10S => rate(&mut b, x * 10),
        SB_ANGLE => {
            let _ = uwrite!(b, "{}\u{b0}", x);
        }
        SB_SLOPE_5 => {
            let _ = uwrite!(b, "{}", x * 5);
        }
        _ => {
            let _ = uwrite!(b, "{} s", x);
        }
    }
    b
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let k = app.depth - 1;
    let sel = app.nav[k].sel as usize % NAMES.len();
    let d = match ev {
        Ev::Long(Key::Exit) => return app.home(),
        Ev::Short(Key::Exit) => return app.back(),
        Ev::Short(Key::Menu | Key::Hash) => 1,
        Ev::Short(Key::Star) => -1,
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => return app.move_sel(NAMES.len(), -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => return app.move_sel(NAMES.len(), 1),
        Ev::Short(Key::Digit(n @ 1..=8)) => return app.set_sel(n as usize - 1),
        _ => return,
    };
    match sel.checked_sub(1) {
        Some(i) => app.acfg.sb_step(i, d),
        None => app.acfg.sb_preset = (app.acfg.sb_preset as i32 + d).rem_euclid(SB_NAMES.len() as i32) as u8,
    }
    (app.keep.now, app.part) = (true, true);
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if d == Draw::Full {
        header(lcd, b"Smart beacon", b"MENU 0 5 6 6");
        clear_rows(lcd, NAMES.len());
    }
    let sel = app.cur().sel as usize % NAMES.len();
    for (i, n) in NAMES.iter().enumerate() {
        row(lcd, i, Some(i as u8 + 1), n.as_bytes(), value(app, i).as_bytes(), i == sel, false, w::Cue::default());
    }
    help(lcd, HELP[sel].as_bytes(), b"MENU 0 5 6 6");
}
