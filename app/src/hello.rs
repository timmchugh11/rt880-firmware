//! The startup screen (Ferrite's BOOT-9 and SETUP-11; MENU 0 7 3 2 and 0 7 3 3), drawn our own way: RT-880, the version and
//! the callsign or a text; or the owner card; or the owner's picture (BOOT-20, [`crate::bootpic`]), and the logo when there is no good
//! one. It only stands in front of home: everything runs under it from the start,
//! and a key, PTT, a call or its time ends it. Not after a crash: that popup matters more.
//!
//! When the firmware isn't whole ([App::cut]) it says so, and how to put that right: until a key, and again at PTT.
use crate::draw::{AnyPanel, Draw};
use crate::keys::Key;
use crate::overlay::{self, Work};
use crate::{bootpic, App, Ev, Screen};
use ferrite_app::settings;
use ferrite_ui::assets::NAME_26;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{H, W};

/// Ferrite's times: the owner card stays long enough for a finder to read.
const LOGO_MS: u32 = 1_500;
const CARD_MS: u32 = 8_000;
/// Picture time's first (0 7 3 4); each of the others is twice the one before.
const PICTURE_MS: u32 = 2_500;
const _: () = {
    let [a, b, c] = settings::PICTURE_MS;
    assert!(a as u32 == PICTURE_MS && b as u32 == PICTURE_MS << 1 && c as u32 == PICTURE_MS << 2);
};

/// The owner card is chosen, and has something on it.
fn card(app: &App) -> bool {
    app.set.boot_card == settings::BOOT_CARD && (!app.call().is_empty() || app.set.owner.iter().any(|t| !t.is_empty()))
}

/// Once at the start, when all that can put a popup up has.
pub(crate) fn start(app: &mut App, now: u32) {
    if app.cut {
        say_cut(app);
    } else if app.popup.is_none() {
        app.hello = now.wrapping_add(if card(app) { CARD_MS } else { LOGO_MS });
        if app.set.boot_card == settings::BOOT_PICTURE && bootpic::stored(&app.store).is_some() {
            app.pic.set(bootpic::FIRST);
        }
    }
}

/// What to do about a firmware that isn't whole.
pub(crate) fn say_cut(app: &mut App) {
    (app.popup, app.hello, app.full) = (None, 1, true);
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    if !app.cut || matches!(ev, Ev::Down(k) if k != Key::Ptt) {
        end(app);
    }
}

#[inline(never)]
pub(crate) fn end(app: &mut App) {
    if app.hello != 0 {
        (app.hello, app.full) = (0, true);
        app.pic.set(bootpic::NO);
    }
}

pub(crate) fn tick(app: &mut App) {
    // (what comes up under the picture ends it: an alert, a popup)
    let over = app.pic.get() != bootpic::NO && (app.popup.is_some() || !matches!(app.cur().s, Screen::Home | Screen::Pin(_)));
    if !app.cut && (crate::past(app.now, app.hello) || over || app.live.rx.iter().any(|&r| r)) {
        end(app);
    }
}

/// What stands in front of home: the picture's next strip, or the rest, drawn once.
pub(crate) fn render(app: &mut App, lcd: &mut AnyPanel<'_>) {
    if app.painting() {
        if overlay::ready_for(app, &Work::Picture) {
            app.draw_more(Work::Picture, lcd, Draw::Full);
        } else {
            app.pic.set(bootpic::NO); // (no page of this firmware's: an install that isn't finished)
        }
        // the picture's time counts from its last strip; no good one: the logo, as with none stored
        app.hello = app.now.wrapping_add(if app.pic.get() == bootpic::NO { LOGO_MS } else { PICTURE_MS << app.set.picture_time % 3 });
    }
    if app.full && app.pic.get() == bootpic::NO {
        draw(app, lcd);
        app.full = false;
    }
}

/// Each row's baseline: the card's, whose name, line and foot the logo has too, lower down.
const Y: [u16; 8] = [44, 84, 112, 164, 192, 218, 234, 306];

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>) {
    lcd.fill(0, 0, W, H, BG);
    const V: &[u8] = concat!("RT-880 v", crate::build!()).as_bytes();
    let (s, call) = (&app.set, app.call());
    let (dy, t): (i32, [&[u8]; 7]) = if app.cut {
        const DO: [&[u8]; 7] = [b"THIS FIRMWARE ISN'T WHOLE", b"Install again", b"It doesn't transmit now.", b"IF THAT DOESN'T START", b"Hold PTT, switch on,", b"then Recover in Console", b"or --recover on the PC"];
        (0, DO)
    } else if card(app) {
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
