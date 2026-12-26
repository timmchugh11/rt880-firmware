//! The event log (Ferrite's INBOX-6; Console's Event Log page reads it with `LOG_READ`, LINK-42).
//!
//! **What is logged:** the DTMF heard on a slot, the pages of Pager mode ([`crate::pager`]) and the callsigns heard in Morse
//! ([`crate::cw`]): the sources of Ferrite's this radio decodes (docs/DECODERS.md). A DTMF string is the digits
//! no more than [`GAP_MS`] apart on one slot and frequency, as its card shows them (Ferrite's dtmfrx), but whole up to
//! [`TEXT`] digits, and one record when it has ended. Only digits that came with a carrier count.
//!
//! **Where:** two sectors of the SPI flash ([`crate::store::EV`]), so it outlives a restart: 64 to 128 records, the oldest
//! sector dropped when the newest is full. Nothing is written while keyed: what ends meanwhile waits here.
//!
//! **When:** a record has the time since the start, and the time of day when Console had set the clock. After a restart
//! only the second still says how long ago it was; without it the age is unknown (INBOX-6.1).
use crate::{App, SLOTS};
use ferrite_app::data::{Src, AGO_UNKNOWN};
use ferrite_core::dtmfrx::GAP_MS;
use ferrite_ui::text::Buf;

/// The most digits kept of one string; more are left out.
pub const TEXT: usize = 32;
/// How many wait for the flash (while keyed); more are lost.
const WAITING: usize = 4;

#[derive(Clone, Copy)]
pub struct Event {
    /// Its number, one more for each ever logged (the store gives it).
    pub seq: u32,
    /// Ferrite's source byte ([`Src`]).
    pub src: u8,
    pub slot: u8,
    /// 10 Hz units.
    pub freq: u32,
    /// When: the time of day (0 not known), and ms since that start.
    pub utc: u32,
    pub at: u32,
    pub text: Buf<TEXT>,
}

/// The digits as the receiver hears them, put together per slot.
pub struct Digits {
    now: [Option<(Event, u32)>; SLOTS],
    ended: [Option<Event>; SLOTS],
}

impl Default for Digits {
    fn default() -> Self {
        Digits::new()
    }
}

impl Digits {
    pub const fn new() -> Digits {
        Digits { now: [None; SLOTS], ended: [None; SLOTS] }
    }

    /// A digit (the BK4819's code) on `slot` at `freq`.
    pub fn digit(&mut self, slot: usize, code: u8, freq: u32, now: u32) {
        let Some(s) = self.now.get_mut(slot) else { return };
        if s.is_some_and(|(e, last)| e.freq != freq || now.wrapping_sub(last) >= GAP_MS) {
            self.ended[slot] = s.take().map(|(e, _)| e);
        }
        let (e, last) = s.get_or_insert((Event { seq: 0, src: Src::Dtmf as u8, slot: slot as u8, freq, utc: 0, at: now, text: Buf::new() }, now));
        e.text.push(&[b"0123456789ABCD*#"[code as usize & 15]]);
        *last = now;
    }

    /// Every pass: a string that has ended, if there is one.
    pub fn ended(&mut self, now: u32) -> Option<Event> {
        for (s, end) in self.now.iter_mut().zip(self.ended.iter_mut()) {
            if end.is_none() && s.is_some_and(|(_, last)| now.wrapping_sub(last) >= GAP_MS) {
                *end = s.take().map(|(e, _)| e);
            }
            if end.is_some() {
                return end.take();
            }
        }
        None
    }
}

/// What waits for the flash, oldest first.
pub(crate) type Waiting = [Option<Event>; WAITING];
pub(crate) const NONE: Waiting = [None; WAITING];

impl App {
    /// An event that has ended, for the log.
    pub fn log_event(&mut self, e: Event) {
        if let Some(w) = self.events.iter_mut().find(|w| w.is_none()) {
            *w = Some(e);
        }
    }

    /// The log emptied.
    pub fn clear_events(&mut self) -> crate::store::Done {
        self.events = NONE;
        self.store.clear_events()
    }

    /// How long ago, in seconds, or [`AGO_UNKNOWN`].
    pub(crate) fn event_ago(&self, e: &Event) -> u32 {
        self.ago(crate::store::EVENTS, e.seq, e.utc, e.at)
    }

    /// The same for a record of log `k`: its number, its time of day (0 not known), and since that start.
    pub(crate) fn ago(&self, k: usize, seq: u32, utc: u32, at: u32) -> u32 {
        if self.store.log_new(k, seq) {
            return self.now.wrapping_sub(at) / 1000;
        }
        match self.utc() {
            Some(t) if utc != 0 && t >= utc => t - utc,
            _ => AGO_UNKNOWN,
        }
    }
}

/// One waiting event into the flash (never while keyed: [`App::tick`] stops before this).
pub(crate) fn tick(app: &mut App) {
    let Some(mut e) = app.events[0].take() else { return };
    app.events.rotate_left(1);
    let ago = app.now.wrapping_sub(e.at) / 1000;
    e.utc = app.utc().map_or(0, |t| t.saturating_sub(ago));
    // a log that can't be written isn't worth a popup; the store counts the flash's faults
    if app.store.log_event(&e).is_ok() {
        crate::log::logged(app, e.src);
    }
}
