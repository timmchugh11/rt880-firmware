//! The RT-880G's GPS receiver (Ferrite's manual, chapter 28): whether there is one, when it is on, what it said. The wires are the
//! radio's (radio/src/gps.rs), the sentences are read by a page ([`crate::gpsread`]), the screens are pages too
//! ([`crate::gpsui`]). docs/GPS.md has the wiring, what is known of it and what isn't: **no RT-880G has run this yet.**
//!
//! **Is there one?** After every start, and when MENU 0 6 1 is changed, the line is listened to for ten seconds. A whole sentence with a good
//! checksum: there is ([`Gps::seen`]), and MENU 0 6 has its rows. Silence: this is a standard RT-880, the port goes off again and
//! everything is as in a radio that never had one. Bytes no rate makes sense of: noise, the port off, and the receiver's page
//! ([`Screen::GpsRx`]) says so. That page listens on any radio while it is open.
//!
//! **On** as Ferrite's 0 6 1: Off, On, or Auto, with something that needs a position (GPS-1.5) and a minute after. Off is off for the
//! search too.
use crate::overlay::Work;
use crate::place::Pos;
use crate::{App, Screen};
use ferrite_app::gpsdata::{GpsAuto, RECENT_MS};
use ferrite_app::settings::GPS_OFF;
use ferrite_core::gps::Nmea;
use ferrite_core::msg::{GpsFix, GpsState};

/// What the radio's side has counted on the line, since the start.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Line {
    /// Every one, good or not.
    pub bytes: u32,
    pub framing: u16,
    pub noise: u16,
    pub overrun: u16,
    /// How often there was no room; what follows is left out up to the next sentence's start (the radio's side sees to it, as after
    /// a framing error or an overrun).
    pub lost: u16,
}

/// The rates tried, 9600 first: what nicFW and stock use, and the ATGM336H's own.
pub const BAUDS: [u32; 6] = [9600, 38400, 115_200, 57600, 19200, 4800];
/// How long a quiet line is listened to, and a rate that gives bytes but no sentence (a receiver talks once a second).
pub const FIND_MS: u32 = 10_000;
pub const TRY_MS: u32 = 2_500;
/// With a receiver known: so long without a good sentence, though something comes, and the rates are tried again; and after
/// noise the next try.
pub(crate) const LOST_MS: u32 = 10_000;
pub(crate) const AGAIN_MS: u32 = 60_000;
/// An open page is drawn this often, and what is wanted of the receiver looked at.
const DRAW_MS: u32 = 500;
const STEP_MS: u32 = 250;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Found {
    Looking,
    /// A quiet line.
    Nothing,
    /// Something on the line, at no rate a sentence.
    Noise,
    There,
}

pub struct Gps {
    /// Ferrite's reader: the sentence under way, the satellites, its counts.
    pub nmea: Nmea,
    /// The last report with a position (its `fix` 0: none).
    pub(crate) good: GpsFix,
    pub line: Line,
    /// Bytes thrown away because the radio was transmitting (no page runs then).
    pub dropped: u32,
    pub found: Found,
    /// A sentence has come since the start: this radio has a receiver.
    pub seen: bool,
    /// The receiver is powered and listened to now.
    pub on: bool,
    /// Bytes are missing: nothing is read before the next sentence's start.
    pub(crate) skip: bool,
    /// The clock is the receiver's, not Console's.
    pub(crate) clock: bool,
    /// PB9 held low, to see on the page whether the receiver minds.
    pub(crate) low: bool,
    pub(crate) rate: u8,
    /// MENU 0 6 1 as last seen.
    pub(crate) mode: u8,
    pub(crate) auto: GpsAuto,
    /// When the search began, the rate was set, and what had come by then.
    pub(crate) since: u32,
    pub(crate) rate_at: u32,
    pub(crate) heard: u32,
    /// The last good sentence, when.
    pub(crate) ok_at: u32,
    drawn: u32,
    stepped: u32,
    /// The waypoint being gone to (its place in the flash, its position), and that the arrival has been said.
    pub(crate) to: Option<(u8, Pos)>,
    pub(crate) arrived: bool,
    /// What a key asked for, still to be done; and that Delete was chosen once.
    pub(crate) ask: Option<crate::wps::Ask>,
    pub(crate) sure: bool,
}

impl Gps {
    pub(crate) const fn new() -> Gps {
        Gps {
            nmea: Nmea::new(),
            good: GpsFix { on: false, fix: 0, used: 0, view: 0, lat: 0, lon: 0, alt_dm: 0, speed_kn10: 0, course10: 0, hdop10: 0, unix: 0, at_ms: 0 },
            line: Line { bytes: 0, framing: 0, noise: 0, overrun: 0, lost: 0 },
            dropped: 0,
            found: Found::Looking,
            seen: false,
            on: false,
            skip: false,
            clock: false,
            low: false,
            rate: 0,
            mode: GPS_OFF,
            auto: GpsAuto::new(),
            since: 0,
            rate_at: 0,
            heard: 0,
            ok_at: 0,
            drawn: 0,
            stepped: 0,
            to: None,
            arrived: false,
            ask: None,
            sure: false,
        }
    }

    pub(crate) fn events(&self) -> u32 {
        self.line.bytes
    }

    pub(crate) fn try_rate(&mut self, now: u32, k: usize) {
        self.rate = k as u8;
        (self.rate_at, self.heard, self.skip) = (now, self.events(), true);
    }

    /// The search, from the first rate.
    pub(crate) fn look(&mut self, now: u32) {
        (self.found, self.since) = (Found::Looking, now);
        self.try_rate(now, 0);
    }

    pub fn baud(&self) -> u32 {
        BAUDS[self.rate as usize % BAUDS.len()]
    }

    /// Nothing was read for a while, and none of that is the receiver's fault: the reading starts with the next sentence, the search's
    /// times now.
    pub(crate) fn rest(&mut self, now: u32) {
        (self.skip, self.ok_at, self.rate_at, self.heard) = (true, now, now, self.events());
    }

    /// The next rate, by hand (the receiver's page).
    pub(crate) fn next_rate(&mut self, now: u32) {
        self.found = Found::Looking;
        self.try_rate(now, (self.rate as usize + 1) % BAUDS.len());
    }
}

/// The screens that need the receiver (GPS-1.5 b).
pub(crate) fn screen(s: Screen) -> bool {
    matches!(s, Screen::GpsPos | Screen::GpsSky | Screen::GpsRx | Screen::Waypoints | Screen::GoTo | Screen::WpOpts)
}

/// Every pass. What is wanted of the receiver is worked out by a page ([crate::gpsread::step]), four times a second at the most;
/// never again on a radio that has none. A key's wish too: its own page would have to load another over itself.
pub(crate) fn tick(app: &mut App) {
    let (now, s) = (app.now, app.cur().s);
    let g = &mut app.gps;
    if screen(s) && now.wrapping_sub(g.drawn) >= DRAW_MS {
        g.drawn = now;
        app.live_dirty = true;
    }
    // nothing to look at: a radio without a receiver, or the receiver off
    let none = app.set.gps == GPS_OFF || !g.seen && matches!(g.found, Found::Nothing | Found::Noise);
    // (with it off Smart beacons go by the fixed position, once in their slow rate)
    let settled = none && !g.on && app.set.gps == g.mode && s != Screen::GpsRx && !(g.seen && app.acfg.smart());
    let every = if g.found == Found::Looking || screen(s) && !g.on || app.set.gps != g.mode { STEP_MS } else { 4 * STEP_MS };
    let w = if g.ask.is_some() {
        Work::WpKeep
    } else if !settled && now.wrapping_sub(g.stepped) >= every {
        g.stepped = now;
        // APRS-24: the Smart beacons' own look (none before the receiver is found)
        if g.seen && app.acfg.smart() && app.aprs_on() {
            app.job(Screen::AprsBeacon, &[], &mut []);
        }
        Work::GpsStep
    } else {
        return;
    };
    // (not on the air: then it waits)
    let _ = app.work(w);
}

impl App {
    /// What the radio's side is to do with the line: None off; else the rate, and whether PB9 is high.
    pub fn gps_line(&self) -> Option<(u32, bool)> {
        // GPS-4: off while a signal is received, or while transmitting
        let quiet = self.set.gps_rxtx & 1 != 0 && self.live.rx.iter().any(|&r| r) || self.set.gps_rxtx & 2 != 0 && self.on_air();
        (self.gps.on && (!quiet || self.cur().s == Screen::GpsRx)).then(|| (self.gps.baud(), !self.gps.low))
    }

    /// What came, and the counts. Read by a page, so not on the air: then it is dropped, and the reading goes on with the next
    /// whole sentence.
    pub fn gps_rx(&mut self, b: &[u8], line: Line) {
        self.gps.line = line;
        if !b.is_empty() && self.work(Work::GpsRead(b)).is_err() {
            self.gps.dropped = self.gps.dropped.wrapping_add(b.len() as u32);
            self.gps.rest(self.now);
        }
    }

    /// The receiver's side of the radio, for the tests and the simulator.
    pub fn gps(&self) -> &Gps {
        &self.gps
    }

    /// The last fix while it is recent (GPS-25), off or not: gone only with MENU 0 6 1 Off.
    pub fn fix(&self) -> Option<&GpsFix> {
        Some(&self.gps.good).filter(|f| f.fix != 0 && self.now.wrapping_sub(f.at_ms) < RECENT_MS)
    }

    /// The status bar's mark and the status message's (GPS-6), and the satellites used. Off on a radio without a receiver, listened
    /// for or not.
    pub fn gps_state(&self) -> (GpsState, u8) {
        match self.fix() {
            _ if !self.gps.seen || self.gps_line().is_none() => (GpsState::Off, 0),
            Some(f) => (GpsState::Fix, f.used),
            None => (GpsState::Searching, self.gps.nmea.sats_used),
        }
    }
}
