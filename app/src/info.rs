//! Status, About (Ferrite's D6 and D7) and the key test.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Screen};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, SBAR_H, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const STATUS_N: usize = 13;
const ABOUT_N: usize = 8;
/// Status's row of the SSB patch: MENU 0 9 6 opens there.
pub(crate) const SSB_ROW: usize = 11;
/// HOME-10 (# on home): the keys, the RT-880's layout of Ferrite's (v0.31), and the digits held (KEY-11), Ferrite's names;
/// "HF" is a VFO below 30 MHz (home.rs's hf_key).
/// One string (a table of names is 16 bytes a row more).
const HELP: &[u8] = b"\
    EXIT|Next slot\
    |Hold EXIT|Zones\
    |MENU|Quick menu\
    |Hold MENU|More\
    |*|Mute; * * off\
    |Hold *|VFO / channel\
    |#|Keys; watch pause\
    |Hold #|Lock\
    |SIDE1|Monitor\
    |SIDE1 + UP/DN|Squelch\
    |SIDE2|Scan; seek on FM\
    |SIDE2 + UP/DN|Big steps\
    |Hold SIDE2|Counter\
    |ALARM|Antenna A1 / A2\
    |Hold ALARM|Reverse\
    |0-9|Channel, frequency\
    |Hold 0|Home channel\
    |Hold 1|Band scope\
    |Hold 2|TX power\
    |Hold 3|Squelch\
    |Hold 4|Watch on/off\
    |Hold 5|Tones\
    |Hold 6|Step\
    |Hold 7|Shift\
    |Hold 8|Offset\
    |Hold 9|Copy VFO/channel\
    |MENU 0 0|Status\
    |HF: SIDE1|Next band\
    |HF: hold SIDE1|Band before\
    |HF: SIDE1 + UP/DN|Step\
    |HF: SIDE2|Mode\
    |Scan: *|Skip once\
    |Scan: #|Skip for good\
";
const HELP_N: usize = 33;
const ROW: i32 = 18;
/// The rows of it on the screen.
const HELP_ROWS: usize = 15;

const LICENCE: &[u8] = b"Experimental. Built from Ferrite, not supported by it. PolyForm Noncommercial 1.0.0. Required Notice: Copyright 2026 Alex Harvey (https://ferritefw.dev)";

pub(crate) fn key(app: &mut App, ev: Ev) {
    let n = match app.cur().s {
        Screen::Status => STATUS_N,
        Screen::Help => HELP_N,
        _ => ABOUT_N,
    };
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(n, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(n, 1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

fn status_row(app: &App, i: usize) -> (&'static str, Buf<24>) {
    let mut v = Buf::<24>::new();
    let l = match i {
        0 => {
            // what PTT would say now
            v.push(crate::tx::refusal(app).map_or("Ready", |(why, _)| why).as_bytes());
            "Transmit"
        }
        1 => {
            v.push(REGIONS[(app.vals[Item::Region as usize] as usize).min(REGIONS.len() - 1)].as_bytes());
            "Region"
        }
        2 => {
            v.push(WATCH[app.vals[Item::Watch as usize] as usize].as_bytes());
            "Watch"
        }
        3 => {
            v.push(if app.scan.on { "Scanning" } else { "Off" }.as_bytes());
            "Scan"
        }
        4 => {
            v.push(BATT_SAVE[app.vals[Item::BattSave as usize] as usize].as_bytes());
            "Battery Save"
        }
        5 => {
            let mv = app.live.battery_mv;
            let _ = ufmt::uwrite!(v, "{}% · {}.{}{} V", app.live.battery_pct, mv / 1000, mv / 100 % 10, mv / 10 % 10);
            "Battery"
        }
        6 => {
            v.push(if app.live.charging { "Charging" } else { "Not charging" }.as_bytes());
            "Charger"
        }
        7 => {
            match app.clock() {
                Some(m) => {
                    let (h, mm) = (m / 60, m % 60);
                    v.push(&[b'0' + (h / 10) as u8, b'0' + (h % 10) as u8, b':', b'0' + (mm / 10) as u8, b'0' + (mm % 10) as u8]);
                }
                None => v.push(b"not set (Console sets it)"),
            }
            "Clock"
        }
        8 => {
            v.push(THEMES[app.vals[Item::Theme as usize] as usize].as_bytes());
            "Theme"
        }
        9 => {
            let _ = ufmt::uwrite!(v, "Cable \u{b7} {}", app.cable);
            "Link"
        }
        10 => {
            v.push(if app.lock == 0 { "Off" } else { ferrite_app::settings::LOCK_MODES[app.lock as usize - 1] }.as_bytes());
            "Key lock"
        }
        SSB_ROW => {
            v.push(crate::ssb::text(app.ssb.state).as_bytes());
            "SSB patch"
        }
        // v0.44: the stack's high-water mark (SBAR-23's measurement), of its room
        _ => {
            let (p, r) = (app.live.stack_peak as u32, app.live.stack_room as u32);
            if r == 0 {
                v.push(b"not measured");
            } else {
                let _ = ufmt::uwrite!(v, "{}.{} of {}.{} KB", p / 1024, p % 1024 * 10 / 1024, r / 1024, r % 1024 * 10 / 1024);
            }
            "Stack peak"
        }
    };
    (l, v)
}

fn about_row(app: &App, i: usize) -> (&'static str, Buf<24>) {
    let mut v = Buf::<24>::new();
    let no_fonts = crate::fonts::missing();
    let (l, s) = match i {
        #[cfg(feature = "tx-bench")]
        0 => ("Unofficial", concat!("bench v", crate::build!(), ", dry TX")),
        #[cfg(all(feature = "transmit", not(feature = "tx-bench")))]
        0 => ("Unofficial", concat!("v", crate::build!(), " beta")),
        #[cfg(not(feature = "transmit"))]
        0 => ("Unofficial", concat!("v", crate::build!(), " beta, RX only")),
        1 => ("Radio", "RT-880 without GPS"),
        2 => ("MCU", "AT32F423"),
        3 => ("Flash", "256 KB"),
        4 if app.live.known => ("Bootloader", "Known"),
        4 => ("Bootloader", "Untried, RX only"),
        5 if no_fonts => ("SPI flash", "Fonts missing"), // names or digits draw in a plain one (fonts.rs)
        5 => ("SPI flash", "4 MB"),
        6 => ("Calibration", "Factory, read only"),
        _ => ("UI", "ferrite-ui 0.9.17"),
    };
    v.push(s.as_bytes());
    (l, v)
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    match app.cur().s {
        Screen::KeyTest => keytest(app, lcd, d),
        Screen::Help => help(app, lcd, d),
        Screen::About => list(app, lcd, d, true),
        _ => list(app, lcd, d, false),
    }
}

fn list(app: &App, lcd: &mut AnyPanel<'_>, d: Draw, about: bool) {
    if d == Draw::Live && about {
        return;
    }
    let n = if about { ABOUT_N } else { STATUS_N };
    let sel = app.cur().sel as usize;
    for i in 0..n {
        let (l, v) = if about { about_row(app, i) } else { status_row(app, i) };
        w::kv(lcd, SBAR_H + 1 + i as i32 * ROW, ROW, &w::KV_STATUS, l.as_bytes(), v.as_bytes(), TEXT, i == sel, w::Cue::default());
    }
    if d == Draw::Full && about {
        canvas::banded(lcd, 0, 190, W, 108, BG, |b| {
            b.fill_r(8, 192, 224, 104, 3, SURFACE);
            w::wrap(b, 16, 208, 194, 294, 211, 15, LICENCE, &BODY, TEXT, SURFACE);
        });
    }
}

fn help(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let sel = app.cur().sel as usize;
    let top = sel.saturating_sub(HELP_ROWS - 1);
    let cue = w::Cue::new(SBAR_H + 1, HELP_ROWS as i32 * ROW, top as u32, HELP_ROWS as u32, HELP_N as u32);
    let mut words = HELP.split(|&c| c == b'|');
    for i in 0..top + HELP_ROWS {
        let (Some(k), Some(v)) = (words.next(), words.next()) else { return };
        if i >= top {
            w::kv(lcd, SBAR_H + 1 + (i - top) as i32 * ROW, ROW, &w::KV_STATUS, k, v, TEXT, i == sel, cue);
        }
    }
}

fn keytest(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if d == Draw::Full {
        header(lcd, b"Key test", b"hold EXIT to leave");
    }
    let last = app.keylog[0];
    canvas::banded(lcd, 0, 50, W, 70, BG, |b| match last {
        Some(ev) => {
            b.text4_aligned(W / 2, 92, Align::Center, ev.key().name().as_bytes(), &TITLE, FREQ, BG);
            b.text4_aligned(W / 2, 112, Align::Center, ev.kind().as_bytes(), &BODY, SUB, BG);
        }
        None => {
            b.text4_aligned(W / 2, 92, Align::Center, b"Press a key", &BODY, SUB, BG);
        }
    });
    for k in 0..5usize {
        let y = 130 + k as i32 * 20;
        let mut t = Buf::<24>::new();
        if let Some(ev) = app.keylog[k] {
            t.push(ev.key().name().as_bytes());
            t.push(b"  ");
            t.push(ev.kind().as_bytes());
        }
        canvas::banded(lcd, 0, y, W, 20, BG, |b| {
            b.text4(8, y + 14, t.as_bytes(), &BODY, if k == 0 { TEXT } else { SUB }, BG);
        });
    }
}
