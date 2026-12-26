//! An alert over whatever is on the screen (Ferrite's B17): what it is, its headline and up to four rows, with the alert tone
//! each second until MENU, for whoever has one to give (`App::alert`: a decoded warning). The screen lights up for it; EXIT
//! leaves it; PTT works as ever. Not while the PIN of the start is asked for: then it waits as the popup it also is.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::{App, Screen};
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// What it says: "WEATHER ALERT", "Severe thunderstorm warning", and a row for each of [`ROWS`] that isn't empty.
#[derive(Clone, Copy)]
pub struct Alert {
    pub kind: Buf<16>, // (a copy: what decodes one runs from RAM, and its words are gone with its page)
    pub head: Buf<40>,
    pub rows: [Buf<24>; 4],
}

pub const ROWS: [&str; 4] = ["Issued", "Until", "From", "Heard"];
/// Ferrite's (its themes know it by this value).
const ALERT_BG: u16 = rgb565(0x1A, 0x0E, 0x10);
/// How often the tone sounds.
const TONE_MS: u32 = 1_000;

impl Alert {
    pub(crate) const NONE: Alert = Alert { kind: Buf::new(), head: Buf::new(), rows: [Buf::new(); 4] };
}

impl App {
    /// SND-6: an alert to be seen and heard now.
    pub fn alert(&mut self, a: Alert) {
        (self.alert, self.alert_at) = (a, self.now.max(1));
        self.wake();
        if self.guarded() || self.on_air() {
            return self.pop_bytes(a.kind.as_bytes(), b"");
        }
        if self.cur().s != Screen::Alert {
            self.go(Screen::Alert);
        }
        self.full = true;
        self.alert_tone();
    }
}

/// Each pass while one is up.
pub(crate) fn tick(app: &mut App) {
    if app.alert_at != 0 && app.now.wrapping_sub(app.alert_at) >= TONE_MS {
        app.alert_at = app.now.max(1);
        app.alert_tone();
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Short(Key::Menu) => (app.alert_at, app.part) = (0, true),
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => {
            app.alert_at = 0;
            app.back();
        }
        _ => {}
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let bg = ALERT_BG;
    let a = &app.alert;
    if d == Draw::Full {
        lcd.fill_r(4, 24, 232, 272, 3, bg);
        lcd.frame_r(4, 24, 232, 272, 3, RED);
        w::warn_icon(lcd, 14, 35, RED, bg);
        w::field(lcd, 32, 196, 33, 51, 46, a.kind.as_bytes(), &w::st(&BODY_B, RED, bg, Align::Left));
        w::wrap(lcd, 14, 212, 54, 118, 70, 21, a.head.as_bytes(), &TITLE, TEXT, bg);
        for (i, (k, v)) in ROWS.iter().zip(&a.rows).filter(|(_, v)| !v.is_empty()).enumerate() {
            let y = 134 + 18 * i as i32;
            w::field(lcd, 14, 60, y - 13, y + 4, y, k.as_bytes(), &w::st(&BODY, SUB, bg, Align::Left));
            w::field(lcd, 76, 152, y - 13, y + 4, y, v.as_bytes(), &w::st(&BODY_B, TEXT, bg, Align::Left));
        }
    }
    let t: &[u8] = match (app.alert_at, app.set.alert_tones) {
        (0, _) => b"Silenced",
        (_, false) => b"Alert tones are off: MENU 0 7 5 3",
        _ => b"Tone sounding",
    };
    let c = if app.alert_at == 0 { SUB } else { ferrite_ui::theme::ALERT_TONE };
    w::bell(lcd, 14, 273, c, bg, app.alert_at == 0 || !app.set.alert_tones);
    w::field(lcd, 31, 195, 270, 288, 283, t, &w::st(&BODY, c, bg, Align::Left));
}
