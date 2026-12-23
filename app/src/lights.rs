//! The screen's light, the auto key lock and the menus' time-out (v0.50), by Ferrite's rules (its lights.rs, MENU-28)
//! and from its settings record, so Console's Settings page sets them too:
//! - Dark after 0 7 4 1's time with no key, PTT or (0 7 4 4) receiving. The key that wakes the screen only wakes it; PTT
//!   acts at once, and so does a key from Console.
//! - Dim on (0 7 4 6): dimmed instead, dark after its longer time (0 7 4 7) if one is set.
//! - A transmission holds a lit screen, or darkens it with On transmit off (0 7 4 3, DISP-26).
//! - KEY-20: the keys lock after 0 9 1 1's time with no key. MENU-28: an idle menu goes home after 0 7 9's.
use crate::keys::{Ev, Key};
use crate::{App, Screen};
use ferrite_app::lights::{BRIGHTNESS, DIM_DUTY};
use ferrite_app::settings::{AUTO_LOCK_TIMES, BACKLIGHT_TIMES, DIM_OFF_TIMES, MENU_TIMEOUTS_S};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lit {
    On,
    Dim,
    Dark,
}

#[derive(Clone, Copy)]
pub(crate) struct Lights {
    /// The last of what keeps the screen lit, and the last key.
    seen: u32,
    pub input: u32,
    pub lit: Lit,
    tx_dark: bool,
    /// The key that woke the screen, until it is let go: it does nothing else.
    swallow: Option<Key>,
}

impl Lights {
    pub(crate) const fn new() -> Self {
        Lights { seen: 0, input: 0, lit: Lit::On, tx_dark: false, swallow: None }
    }
}

/// A key event: true when it only wakes the screen (or belongs to the key that did).
pub(crate) fn key(app: &mut App, ev: Ev) -> bool {
    let l = &mut app.lights;
    (l.seen, l.input) = (app.now, app.now);
    if let Some(k) = l.swallow {
        if ev == Ev::Up(k) {
            l.swallow = None;
            return true;
        }
        if ev.key() == k && !matches!(ev, Ev::Down(_)) {
            return true;
        }
    }
    let was = core::mem::replace(&mut l.lit, Lit::On);
    match ev {
        Ev::Down(k) if was != Lit::On && k != Key::Ptt => {
            l.swallow = Some(k);
            true
        }
        _ => false,
    }
}

impl App {
    /// The screen lit now, as by a key (a key from Console acts at once: it isn't pressed in the dark).
    pub(crate) fn wake(&mut self) {
        (self.lights.seen, self.lights.input, self.lights.lit) = (self.now, self.now, Lit::On);
    }

    /// The screen lit now for something it says, where receiving may light it (0 7 4 4).
    pub(crate) fn light(&mut self) {
        if self.set.wake_on >= 1 {
            self.lights.seen = self.now;
        }
    }

    /// The key down now does nothing else until it is let go.
    pub(crate) fn swallow(&mut self, k: Key) {
        self.lights.swallow = Some(k);
    }

    /// The screen is dark: nothing needs drawing.
    pub fn dark(&self) -> bool {
        self.lights.lit == Lit::Dark || self.lights.tx_dark
    }

    /// DISP-16: the screen's light, Ferrite's curve for the level 1-10, thousandths; 0 dark.
    pub fn backlight_duty(&self) -> u16 {
        if self.dark() {
            return 0;
        }
        let d = BRIGHTNESS[self.set.brightness.clamp(1, 10) as usize - 1];
        if self.lights.lit == Lit::Dim { d.min(DIM_DUTY) } else { d }
    }
}

/// A menu, a list or an editor whose value is already in use: nothing typed is lost by leaving it.
fn times_out(s: Screen) -> bool {
    matches!(s, Screen::Quick | Screen::More | Screen::Group(_) | Screen::Edit(_) | Screen::Zones | Screen::Channels(_) | Screen::Zone(_) | Screen::Confirm | Screen::Help)
}

pub(crate) fn tick(app: &mut App) {
    let now = app.now;
    let rx = app.live.rx.iter().any(|&r| r);
    let tx = app.keyed();
    let s = &app.set;
    let l = &mut app.lights;
    if rx && s.wake_on >= 1 || tx && (s.wake_on >= 2 || s.tx_light && l.lit != Lit::Dark) {
        l.seen = now;
    }
    l.tx_dark = tx && !s.tx_light;
    let idle = now.wrapping_sub(l.seen);
    let after = BACKLIGHT_TIMES[s.backlight as usize % BACKLIGHT_TIMES.len()] as u32 * 1000;
    l.lit = if after == 0 || idle < after {
        Lit::On
    } else {
        let more = DIM_OFF_TIMES[s.dim_off as usize % DIM_OFF_TIMES.len()] as u32 * 60_000;
        if s.dim && (more == 0 || idle - after < more) { Lit::Dim } else { Lit::Dark }
    };
    let still = now.wrapping_sub(l.input);
    let lock = AUTO_LOCK_TIMES[s.auto_lock as usize % AUTO_LOCK_TIMES.len()] as u32 * 1000;
    let menu = MENU_TIMEOUTS_S[s.menu_timeout as usize % MENU_TIMEOUTS_S.len()] as u32 * 1000;
    if tx {
        return;
    }
    if lock != 0 && still >= lock && app.lock == 0 && app.cur().s != Screen::KeyTest {
        app.lock = 1;
        app.part = true;
    }
    if menu != 0 && still >= menu && times_out(app.cur().s) {
        app.home();
    }
}
