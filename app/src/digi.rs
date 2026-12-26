//! The digipeater (MENU 0 5 7), Ferrite's fill-in one (APRS-12, APRS-26; its `aprs_live::digipeat`): off until it is switched on. A packet
//! heard whose next digipeater is WIDE1-1, or our own callsign where that is chosen, goes out once more with our callsign in that place,
//! marked used. Not one heard within the last 30 s; one waits at a time, the newest; and one in 5 s at the most, what is over that is
//! dropped. It goes the one way out, after the acknowledgements owed ([`crate::link::Link::packet_due`]).
//!
//! The packet waits in the link's room for a record, which is Console's first: one that is written meanwhile ends the wait.
use crate::{tx, App, Item};
use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame};
use ferrite_app::aprs_live::FRAME_MAX;
use ferrite_core::liveview::{fnv, FNV0};

const SEEN: usize = 16;
const SEEN_S: u16 = 30;
const GAP_S: u16 = 5;
/// How long one waits for a clear channel once its time has come (Ferrite's `CLEAR_WAIT_MS`).
const CLEAR_S: u16 = 5;

/// (All zeros at the start. The seconds are the clock's low 16 bits, never 0.)
pub(crate) struct Digi {
    /// The length of the packet that waits, 0: none; and when it may go.
    pub n: u16,
    at: u16,
    /// When the last went.
    last: u16,
    /// What was given out last is one.
    pub going: bool,
    seen_at: u8,
    /// The packets heard lately, against copies.
    seen: [(u16, u16); SEEN],
}

impl Digi {
    pub const fn new() -> Digi {
        Digi { n: 0, at: 0, last: 0, going: false, seen_at: 0, seen: [(0, 0); SEEN] }
    }

    /// Every second: one whose time is over is gone, whether or not anybody asks what is due (in HF mode nobody does). The clock here goes round
    /// in 18.2 hours: it went out then.
    pub fn old(&mut self, s: u32) {
        if (CLEAR_S + 1..u16::MAX / 2).contains(&(s as u16).wrapping_sub(self.at)) {
            self.n = 0;
        }
    }
}

/// A packet heard. One for us to repeat, as it is to go out, is in `out` (nothing in it: no room now) until [`App::digi_due`].
#[inline(never)]
pub(crate) fn hear(app: &mut App, frame: &[u8], out: &mut [u8]) -> Option<usize> {
    let f = Frame::parse(frame)?;
    let me = Address::from_text(app.me().as_bytes())?;
    if f.src.same(&me) {
        return None;
    }
    let (s, d) = ((app.msgs.s as u16).max(1), &mut app.aprs.digi);
    // (who it is from, and what it says: its way here is another in each copy)
    let k = fnv(fnv(fnv(FNV0, f.src.call()), &[f.src.ssid]), f.info) as u16;
    let copy = d.seen.iter().any(|&(key, at)| key == k && at != 0 && s.wrapping_sub(at) < SEEN_S);
    d.seen[d.seen_at as usize % SEEN] = (k, s);
    d.seen_at = (d.seen_at + 1) % SEEN as u8;
    let i = f.digis().iter().position(|d| !d.repeated).filter(|_| !copy)?;
    let next = &f.digis()[i];
    if !(next.call() == b"WIDE1" && next.ssid == 1 || app.acfg.digi_mycall() && next.same(&me)) {
        return None;
    }
    out.get_mut(..FRAME_MAX)?.get_mut(..frame.len())?.copy_from_slice(frame);
    // our own in that place, used; the mark of the last one there stays as it is
    let at = 14 + 7 * i;
    let last = out[at + 6] & 1 != 0;
    let mut us = me;
    us.repeated = true;
    out[at..at + 7].copy_from_slice(&us.to_field(last));
    (d.n, d.at) = (frame.len() as u16, s.wrapping_add(app.acfg.digi_wait_s() as u16));
    Some(frame.len())
}

impl App {
    /// The digipeater is on, and what it hears may go out: we have a callsign, APRS mode has its slot, and KISS isn't on.
    pub(crate) fn digi_on(&self) -> bool {
        self.acfg.digi_on() && !self.me().is_empty() && !self.kiss_set() && self.on_c()
    }

    /// The channel is clear: the length of the packet to repeat now, if one waits. It asks what the radio's own packets ask. (Not while the
    /// digipeater's settings are open: they are being chosen.)
    pub(crate) fn digi_due(&mut self) -> Option<usize> {
        if self.aprs.digi.n == 0 {
            return None;
        }
        let half = matches!(self.cur().s, crate::Screen::Edit(Item::Digi | Item::DigiAlias | Item::DigiWait));
        if half || !self.digi_on() || tx::refusal_for(self, crate::APRS_SLOT, false, true).is_some() {
            self.aprs.digi.n = 0;
            return None;
        }
        // (the acks are owed: first)
        if self.aprs.acks.iter().any(Option::is_some) {
            return None;
        }
        let (s, d) = ((self.msgs.s as u16).max(1), &mut self.aprs.digi);
        let late = s.wrapping_sub(d.at);
        if late > u16::MAX / 2 {
            return None;
        }
        let n = core::mem::take(&mut d.n) as usize;
        if late > CLEAR_S || d.last != 0 && s.wrapping_sub(d.last) < GAP_S {
            return None;
        }
        (d.last, d.going) = (s, true);
        Some(n)
    }
}
