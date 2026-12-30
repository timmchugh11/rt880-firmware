//! The SI4732's SSB patch: USB, LSB and CW need it, and Ferrite never ships it (HF-18). This radio's stock firmware
//! keeps it in the SPI flash. Here it is only read: it is outside [`crate::store`]'s areas and the name fonts', so
//! nothing can write it, over the cable either, and no byte of it is in this repository.
//!
//! It is checked once after power-on, before it can be used (a slot below 30 MHz, or its line on the Status page):
//! Ferrite's framing check, then the SHA-256 of the one patch Ferrite knows. The whole of it is some 25 ms of reading
//! and hashing, done a piece a pass, so the full hash is cheap enough and no shorter check is needed.
use crate::model::{Freq10, SLOTS};
use crate::{App, Screen};
use ferrite_core::sha256::Sha256;
use ferrite_core::ssb;

/// Where stock keeps it, and its length: 1,979 records of 8 bytes.
pub const AT: u32 = crate::flashmap::SSB_PATCH.at;
pub const LEN: usize = 15_832;
/// What one pass reads and hashes.
const PIECE: usize = 512;
/// USB, LSB and CW are received below this (Ferrite's HF-10.1).
pub const TOP: Freq10 = 3_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Not looked at since power-on.
    Unknown,
    Checking,
    Verified,
    /// None there, or not the one Ferrite knows.
    Missing,
}

/// One place for it, so that every new App is the same to the byte (linktest's start.rs).
static KNOWN: [u8; 32] = ssb::KNOWN_SHA256;

pub(crate) struct Patch {
    pub state: State,
    at: u16,
    hash: Sha256,
    /// The hash it must have (another in the tests, for a made-up patch).
    pub known: &'static [u8; 32],
}

impl Patch {
    pub(crate) const fn new() -> Self {
        Patch { state: State::Unknown, at: 0, hash: Sha256::new(), known: &KNOWN }
    }
}

/// One pass: starts the check when something needs its answer, then a piece of it.
pub(crate) fn tick(app: &mut App) {
    match app.ssb.state {
        State::Unknown if matches!(app.cur().s, Screen::Status | Screen::Group(9)) || (0..SLOTS).any(|s| app.slots[s].f < TOP) => {
            (app.ssb.state, app.ssb.at, app.ssb.hash) = (State::Checking, 0, ssb::hasher());
        }
        State::Checking => {
            let at = app.ssb.at as usize;
            let mut b = [0u8; PIECE];
            let b = &mut b[..PIECE.min(LEN - at)];
            let good = app.store.read_raw(AT + at as u32, b) && (at > 0 || ssb::records_ok(b));
            app.ssb.hash.update(b);
            app.ssb.at = (at + b.len()) as u16;
            if !good {
                app.ssb.state = State::Missing; // blank, or something else: no need to read on
            } else if at + b.len() == LEN {
                app.ssb.state = if app.ssb.hash.clone().finish() == *app.ssb.known { State::Verified } else { State::Missing };
            } else {
                return;
            }
            app.part = true; // the screen in view may say so
        }
        _ => {}
    }
}

/// Its state as Ferrite's SSB patch page says it (HF-20).
pub(crate) fn text(s: State) -> &'static str {
    match s {
        State::Unknown | State::Checking => "Checking",
        State::Verified => "Verified",
        State::Missing => "Not installed",
    }
}
