//! The startup screen (Ferrite's BOOT-9 and SETUP-11; MENU 0 7 3 2 and 0 7 3 3), drawn our own way: RT-880, the version and
//! the callsign or a text; or the owner card. It only stands in front of home: everything runs under it from the start,
//! and a key, PTT, a call or its time ends it. Not after a crash: that popup matters more.
use crate::draw::AnyPanel;
use crate::App;
use ferrite_ui::assets::NAME_26;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{H, W};

/// Ferrite's times: the owner card stays long enough for a finder to read.
const LOGO_MS: u32 = 1_500;
const CARD_MS: u32 = 8_000;

/// The owner card is chosen, and has something on it.
fn card(app: &App) -> bool {
    app.set.boot_card && (!app.call().is_empty() || app.set.owner.iter().any(|t| !t.is_empty()))
}

/// Once at the start, when all that can put a popup up has.
pub(crate) fn start(app: &mut App, now: u32) {
    if app.popup.is_none() {
        app.hello = now.wrapping_add(if card(app) { CARD_MS } else { LOGO_MS });
    }
}

#[inline(never)]
pub(crate) fn end(app: &mut App) {
    if app.hello != 0 {
        (app.hello, app.full) = (0, true);
    }
}

pub(crate) fn tick(app: &mut App) {
    if crate::past(app.now, app.hello) || app.live.rx.iter().any(|&r| r) {
        end(app);
    }
}

/// Each row's baseline: the card's, whose name, line and foot the logo has too, lower down.
const Y: [u16; 8] = [44, 84, 112, 164, 192, 218, 234, 306];

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>) {
    lcd.fill(0, 0, W, H, BG);
    const V: &[u8] = concat!("RT-880 v", crate::build!()).as_bytes();
    let (s, call) = (&app.set, app.call());
    let (dy, t): (i32, [&[u8]; 7]) = if card(app) {
        let [name, phone, mail] = &s.owner;
        (0, [b"THIS RADIO BELONGS TO", call, name.as_bytes(), b"IF FOUND, PLEASE CONTACT", phone.as_bytes(), mail.as_bytes(), s.email_more.as_bytes()])
    } else {
        lcd.fill(W / 2 - 48, 152, 96, 3, BLUE);
        (60, [b"", &V[..6], [b"" as &[u8], call, s.pon_text.as_bytes()][s.pon as usize % 3], b"", b"", b"", b""])
    };
    for (i, (s, y)) in t.into_iter().chain([V]).zip(Y).enumerate() {
        let (f, c) = match i {
            1 => (&NAME_26, FREQ),
            2 | 4 => (&TITLE, TEXT),
            0 | 3 => (&BODY_B, SUB),
            _ => (&BODY, SUB),
        };
        lcd.text4_aligned(W / 2, y as i32 + if i < 7 { dy } else { 0 }, Align::Center, s, f, c, BG);
    }
}
