//! Morse heard (0 4 6; Ferrite's DEC-25): a repeater's callsign, or a beacon's, on the card of the slot it is heard on
//! ("CW QB3ABC"), and into the event log if there is a callsign in it. The decoder (`udsp::cw`) finds the tone and the speed
//! itself; the text is kept as Ferrite's `cwrx` keeps it: finished 5 s after its last character, shown for 30.
use crate::events::Event;
use crate::{App, SLOTS};
use ferrite_app::cw::RELOG_S;
use ferrite_app::data::Src;
use ferrite_core::cwrx::{callsign, END_MS, HOLD_MS, MAX};
use ferrite_ui::text::Buf;

/// A slot's text: Ferrite's `cwrx::Track`, its characters as they are (packed in six bits there, for its live snapshot).
#[derive(Clone, Copy)]
pub struct Track {
    pub text: Buf<MAX>,
    /// When its last character came.
    at: u32,
    /// Finished: logged, and shown a while longer.
    ended: bool,
    /// The squelch at the last tick.
    open: bool,
}

impl Track {
    pub const NEW: Track = Track { text: Buf::new(), at: 0, ended: false, open: false };

    /// A character: the first of a new text once the last one is finished. Full, the oldest goes; no space first, nor two.
    pub fn char(&mut self, c: u8, now: u32) {
        if core::mem::take(&mut self.ended) {
            self.text.clear();
        }
        self.at = now;
        let b = self.text;
        let mut t = b.as_bytes();
        if c == b' ' && matches!(t.last(), None | Some(b' ')) {
            return;
        }
        if t.len() == MAX {
            t = &t[1..];
            t = t.strip_prefix(b" ").unwrap_or(t);
        }
        self.text.set(t);
        self.text.push(&[c]);
    }

    /// Whether the text has just finished (it goes into the log), and whether it leaves the card now: after its time, or at
    /// the next transmission.
    pub fn tick(&mut self, now: u32, open: bool) -> (bool, bool) {
        let was = core::mem::replace(&mut self.open, open);
        let rise = open && !was;
        let age = now.wrapping_sub(self.at);
        let done = !self.text.is_empty() && !self.ended && age >= END_MS;
        let gone = !self.text.is_empty() && (age >= HOLD_MS || self.ended && rise);
        self.ended = (self.ended || done) && !gone;
        if gone {
            self.text.clear();
        }
        (done, gone)
    }
}

pub(crate) struct Cw {
    pub of: [Track; SLOTS],
    /// The slot last heard: a character in progress ends after its squelch has shut.
    on: u8,
    /// The callsign last logged with its frequency, hashed, and when (s): the same again within [`RELOG_S`] isn't.
    logged: (u32, u32),
}

impl Cw {
    pub const fn new() -> Cw {
        Cw { of: [Track::NEW; SLOTS], on: 0, logged: (0, 0) }
    }
}

/// A character from the decoder.
pub(crate) fn heard(app: &mut App, b: &[u8]) {
    if let (Some(&c), Some(t)) = (b.first(), app.cw.of.get_mut(app.cw.on as usize)) {
        t.char(c, app.now);
    }
    app.part |= app.cur().s == crate::Screen::Home;
}

pub(crate) fn tick(app: &mut App) {
    for s in 0..SLOTS {
        let open = app.live.rx[s];
        if open {
            app.cw.on = s as u8;
        }
        let text = app.cw.of[s].text;
        let (done, gone) = app.cw.of[s].tick(app.now, open);
        app.part |= gone && app.cur().s == crate::Screen::Home;
        if done {
            log(app, s, text.as_bytes());
        }
    }
}

/// DEC-25.3: a finished text with a callsign in it.
fn log(app: &mut App, s: usize, text: &[u8]) {
    let Some(call) = callsign(text) else { return };
    let (freq, now) = (app.slots[s].f, app.now / 1000);
    let h = call.iter().fold(freq, |h, &b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    let (last, at) = app.cw.logged;
    if last == h && at != 0 && now.wrapping_sub(at) < RELOG_S {
        return;
    }
    app.cw.logged = (h, now.max(1));
    app.log_event(Event { seq: 0, src: Src::Cw as u8, slot: s as u8, freq, utc: 0, at: app.now, text: Buf::from(text) });
}
