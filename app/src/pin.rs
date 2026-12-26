//! The PIN (Ferrite's chapter 34, its screens/pin.rs): asked at power on, and with "Power on + unlock" by hold # too; set and
//! changed at MENU 0 9 3. Four to six digits, dots as they are typed; three wrong ones and it waits 30 s, kept over a power
//! cycle. And the ways out of what it guards: PIN lock off and channel-only mode (PIN-5) ask for it first.
//!
//! **It can't lock the radio's owner out:** MENU held on it at power on is the reset (PIN-6), Console on the cable reads and writes
//! everything, and a radio whose pages are missing (this one is on the SPI flash) doesn't ask.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::{App, Screen};
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{H, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Misses before the wait, and the wait (PIN-3).
const TRIES: u8 = 3;
const WAIT_S: u16 = 30;
const MIN: usize = 4;
const MAX: usize = 6;

/// What it is asked for: at power on, to unlock the keys, then PIN lock off, then a new one, then channel-only mode off; a new
/// one for PIN lock mode `n - SET`, and that again.
pub(crate) const POWER_ON: u8 = 0;
pub(crate) const UNLOCK: u8 = 1;
pub(crate) const OFF: u8 = 2;
const CHANGE: u8 = 3;
pub(crate) const LEAVE: u8 = 7;
pub(crate) const SET: u8 = 4;
const AGAIN: u8 = 8;

const fn new(p: u8) -> bool {
    p >= SET && p != LEAVE
}

pub(crate) fn open(app: &mut App, p: u8) {
    app.text = Buf::new();
    app.go(Screen::Pin(p));
}

/// 0 9 3 3: the old one first, when there is one.
pub(crate) fn change(app: &mut App) {
    open(app, if app.set.pin_len > 0 { CHANGE } else { SET + app.set.pin_mode });
}

/// PIN-3, each pass while a wait is owed: it counts from this start's first, and is over once it has run.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    if app.pin_at == 0 {
        app.pin_at = app.now.max(1);
    } else if waiting(app) == 0 {
        (app.set.pin_wait, app.pin_at, app.dirty) = (0, 0, true);
    }
    app.live_dirty |= matches!(app.cur().s, Screen::Pin(_));
}

/// The seconds still to wait.
fn waiting(app: &App) -> u32 {
    let owed = app.set.pin_wait.min(WAIT_S) as u32 * 1000;
    let gone = if app.pin_at == 0 { 0 } else { app.now.wrapping_sub(app.pin_at) };
    owed.saturating_sub(gone).div_ceil(1000)
}

fn value(t: &[u8]) -> u32 {
    t.iter().fold(0, |v, d| v * 10 + (d - b'0') as u32)
}

#[inline(never)]
pub(crate) fn key(app: &mut App, p: u8, ev: Ev) {
    let n = app.text.len();
    match ev {
        Ev::Short(Key::Digit(d)) if waiting(app) == 0 && n < MAX => app.text.push(&[b'0' + d]),
        Ev::Short(Key::Menu) if waiting(app) == 0 => submit(app, p),
        Ev::Short(Key::Exit) if n > 0 => app.text = Buf::from(&app.text.as_bytes()[..n - 1]),
        Ev::Short(Key::Exit) if p != POWER_ON => app.back(),
        Ev::Long(Key::Exit) if p != POWER_ON => app.home(),
        // PIN-6: forgotten
        Ev::Long(Key::Menu) if p == POWER_ON => crate::zones::ask(app, crate::zones::Ask::Reset(false)),
        _ => return,
    }
    app.part = true;
}

fn put(app: &mut App, p: u8) {
    app.text = Buf::new();
    let d = app.depth - 1;
    app.nav[d].s = Screen::Pin(p);
    (app.full, app.hints_dirty) = (true, true);
}

fn submit(app: &mut App, p: u8) {
    let t = app.text;
    let (n, v) = (t.len(), value(t.as_bytes()));
    if n < MIN {
        return app.note("PIN", "4 to 6 digits");
    }
    if p >= AGAIN {
        // the second must be the first
        if app.entry.as_bytes() != t.as_bytes() {
            put(app, p - AGAIN + SET);
            return app.note("PINs differ", "type it again");
        }
        app.entry = Buf::new();
        (app.set.pin, app.set.pin_len, app.set.pin_mode, app.dirty) = (v, n as u8, p - AGAIN, true);
        app.back();
        return app.note("PIN set", "");
    }
    if new(p) {
        app.entry = Buf::from(t.as_bytes());
        return put(app, p - SET + AGAIN);
    }
    let s = &mut app.set;
    app.dirty = true;
    if v != s.pin || n != s.pin_len as usize {
        s.pin_misses = s.pin_misses.saturating_add(1);
        if s.pin_misses >= TRIES {
            (s.pin_misses, s.pin_wait, app.pin_at) = (0, WAIT_S, app.now.max(1));
        }
        app.text = Buf::new();
        return app.note("Wrong PIN", "");
    }
    (s.pin_misses, s.pin_wait) = (0, 0);
    match p {
        CHANGE => {
            let m = s.pin_mode;
            put(app, SET + m)
        }
        POWER_ON => {
            app.nav[1].s = Screen::Home;
            app.home();
        }
        _ => {
            let (head, body) = match p {
                UNLOCK => {
                    app.lock = 0;
                    ("Keys unlocked", "")
                }
                OFF => {
                    s.pin_mode = 0;
                    ("PIN lock off", "")
                }
                _ => {
                    s.chan_only = false;
                    ("Channel-only mode", "off")
                }
            };
            app.back();
            app.note(head, body);
        }
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, p: u8, d: Draw) {
    let (head, t): (&str, &str) = match p {
        AGAIN.. => ("New PIN again", "The same digits once more."),
        _ if new(p) => ("New PIN", "4 to 6 digits."),
        CHANGE | OFF => ("Current PIN", "The PIN set on this radio."),
        _ => ("Enter PIN", "This radio has a PIN."),
    };
    let mut line = |y: i32, t: &[u8], f, c| w::field(lcd, 10, 220, y, y + 22, y + 18, t, &w::st(f, c, BG, Align::Center));
    // how many tries are left, or the wait
    let (wait, left) = (waiting(app), TRIES.saturating_sub(app.set.pin_misses));
    let mut b = Buf::<24>::new();
    let mut c = AMBER;
    if wait > 0 {
        let _ = ufmt::uwrite!(b, "Wait {} s", wait);
    } else if !new(p) {
        let _ = ufmt::uwrite!(b, "{} attempt{} left", left, if left == 1 { "" } else { "s" });
        c = if left < TRIES { AMBER } else { SUB };
    }
    line(152, b.as_bytes(), &BODY, c);
    if d == Draw::Live {
        return;
    }
    line(42, head.as_bytes(), &TITLE, TEXT);
    line(66, t.as_bytes(), &BODY, SUB);
    if p == POWER_ON {
        line(H - 54, b"Forgotten: hold MENU", &BODY, DIM);
    }
    // six boxes: a dot for each digit typed (PIN-2), the digit itself in a new one
    let typed = app.text.as_bytes();
    for i in 0..MAX {
        let x = 36 + 29 * i as i32;
        lcd.fill(x, 110, 24, 32, BG);
        lcd.frame_r(x, 110, 24, 32, 2, if i == typed.len() { BLUE } else { LINE });
        if i < typed.len() {
            if new(p) {
                lcd.text4_aligned(x + 12, 132, Align::Center, &typed[i..=i], &TITLE, TEXT, BG);
            } else {
                lcd.fill_r(x + 8, 122, 8, 8, 4, TEXT);
            }
        }
    }
    // PIN-2.1: at power on, whose radio it is
    let s = &app.set;
    if d == Draw::Full && p == POWER_ON && s.owner.iter().any(|t| !t.is_empty()) {
        lcd.fill(10, 186, 220, 1, LINE);
        let mut y = 206;
        let own = [&b"IF FOUND, PLEASE CONTACT"[..], s.owner[0].as_bytes(), app.call(), s.owner[1].as_bytes(), s.owner[2].as_bytes(), s.email_more.as_bytes()];
        for (i, t) in own.into_iter().enumerate().filter(|(_, t)| !t.is_empty()) {
            let (f, c) = match i {
                0 => (&BODY, SUB),
                1 => (&TITLE, TEXT),
                _ => (&BODY_B, TEXT),
            };
            lcd.text4_aligned(W / 2, y, Align::Center, w::fit(t, f, 220), f, c, BG);
            y += if i < 2 { 21 } else { 17 };
        }
    }
}
