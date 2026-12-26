//! Where the radio is: Ferrite's order (GPS-3), a recent fix of the RT-880G's receiver ([`crate::gps`]), then the fixed position
//! (MENU 0 6 9, set by hand or by Console). Everything that needs a position asks [App::place]; what also needs the way it
//! moves (a beacon) asks [App::motion].
use crate::gps::Found;
use crate::{App, Screen};
use ferrite_core::msg::GpsFix;
use ferrite_app::data::Fix;
use ferrite_app::gpsdata::FIXED_AGE;
pub use ferrite_app::data::Pos;

/// Where a position came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum From {
    /// A receiver's fix, and its age in seconds.
    Gps(u16),
    /// Typed in, or set by Console.
    Fixed,
}

/// How the radio moves, from the last fix, in the units Ferrite's beacons take them (radio_data.rs's `fix_of`; SmartBeaconing's
/// `Beaconer::due` wants `kmh` and `course`, a position report the course and whole knots).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Motion {
    pub kmh: u16,
    pub knots: u16,
    /// Degrees from true north, 0-359. Noise when standing still: SmartBeaconing looks at it above its slow speed alone.
    pub course: u16,
    pub three_d: bool,
    /// Above the sea, metres; with a 3D fix.
    pub alt_m: i32,
    /// How old the fix is, seconds. One older than ten isn't where the radio is now (Ferrite's STALE_MS).
    pub age_s: u16,
}

impl App {
    /// The fix's age, seconds.
    fn age(&self, f: &GpsFix) -> u16 {
        (self.now.wrapping_sub(f.at_ms) / 1000) as u16
    }

    /// The last fix's movement; None without one, the fixed position too: it stands still.
    pub fn motion(&self) -> Option<Motion> {
        self.fix().map(|f| Motion {
            kmh: (f.speed_kn10 as u32 * 1852 / 10_000) as u16,
            knots: f.speed_kn10 / 10,
            course: f.course10 / 10,
            three_d: f.fix >= 3,
            alt_m: f.alt_dm / 10,
            age_s: self.age(f),
        })
    }

    /// Beacons that need the receiver in Auto (GPS-1.5 a: APRS on with any beacon mode, or a beacon after voice, and no fixed position; and one
    /// that waits for its fix, GPS-33.1).
    pub(crate) fn beacons_want_fix(&self) -> bool {
        self.aprs_on() && ((self.acfg.mode() != 0 || self.acfg.after_voice) && !self.set.fixed_on || self.aprs.beacon.wait.is_some())
    }

    /// Beacons go by the receiver, and it is there and on: the fixed position doesn't stand in for its fix, they wait for one (APRS-31). So they do
    /// while it is looked for after a start: beacons left on sent the fixed position at once then, from wherever the radio was.
    pub(crate) fn awaits_fix(&self) -> bool {
        // (the receiver's page looks for one for as long as it is open, on a radio without one too)
        let there = self.gps.seen || self.gps.found == Found::Looking && self.cur().s != Screen::GpsRx;
        there && self.set.gps != ferrite_app::settings::GPS_OFF && !(self.set.aprs_fixed && self.set.fixed_on)
    }

    /// The radio's position and where it is from; None: none is known (no fix, and nobody has set one).
    pub fn place(&self) -> Option<(Pos, From)> {
        match self.fix() {
            Some(f) => Some((Pos { lat: f.lat, lon: f.lon }.on_globe(), From::Gps(self.age(f)))),
            None => self.set.fixed_on.then(|| (self.set.fixed.on_globe(), From::Fixed)),
        }
    }

    /// What our beacons send (APRS-31), as Ferrite's own `beacon_fix`: the fixed position when MENU 0 5 5 4 says so and there is one; else the
    /// receiver's fix, with the way it moves; the fixed position in its place only while no receiver is on.
    #[inline(always)]
    pub(crate) fn beacon_fix(&self) -> Option<Fix> {
        let m = self.motion().filter(|_| !(self.set.aprs_fixed && self.set.fixed_on));
        if m.is_none() && self.awaits_fix() {
            return None;
        }
        let pos = match m {
            None => self.set.fixed_on.then(|| self.set.fixed.on_globe())?,
            Some(_) => self.place()?.0,
        };
        let f = Fix { pos, three_d: false, alt_m: 0, speed_kmh: 0, heading: 0, hdop_x10: 0, used: 0, age_s: FIXED_AGE, utc_s: 0, phone: false, phone_send: false };
        Some(m.map_or(f, |m| Fix { three_d: m.three_d, alt_m: m.alt_m, speed_kmh: m.kmh, heading: m.course, age_s: m.age_s, ..f }))
    }
}
