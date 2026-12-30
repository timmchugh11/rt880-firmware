//! Local (CHAN-34, MENU 0 2 5): a zone the radio works out for itself: the channels with a position (Console's to give)
//! within so many km of where the radio is ([`App::place`]), the nearest first, 48 at the most. Ferrite's: 50 km until it is
//! set otherwise.
//!
//! Nothing is stored. It is found again, in one pass over the channels' positions, when the radio has moved about a
//! kilometre, the channels changed (once they have been quiet for 2 s) or the range did. A channel stays in it until it is
//! 10 % past the range.
use crate::geo::{compass_name, dist_bearing};
use crate::place::Pos;
use crate::App;
use ufmt::uwrite;
use ferrite_app::local::{LOCAL_MAX, RANGES_KM, SETTLE_MS};
pub(crate) use ferrite_app::local::LOCAL;
use ferrite_ui::text::Buf;

/// Its members' numbers, and what they were found for.
#[derive(Clone, Copy)]
pub(crate) struct Local {
    pub nums: [u16; LOCAL_MAX],
    pub n: u8,
    /// The range's place in the list plus 1; 0: nothing found (off, or no position).
    range: u8,
    at: Pos,
    ver: u32,
    /// The channels' version last seen changing, and when.
    seen: u32,
    seen_at: u32,
}

impl Local {
    pub(crate) const NEW: Local = Local { nums: [0; LOCAL_MAX], n: 0, range: 0, at: Pos { lat: 0, lon: 0 }, ver: 0, seen: 0, seen_at: 0 };

    /// Nearest first.
    pub(crate) fn nums(&self) -> &[u16] {
        &self.nums[..self.n as usize]
    }
}

/// Moved this far in latitude or longitude (1e-7 degree) from where it was found: found again.
const MOVE: u32 = 90_000;

pub(crate) fn km(app: &App) -> u32 {
    RANGES_KM[app.set.local as usize % RANGES_KM.len()] as u32
}

/// Whether there is a Local zone: 0 2 5 isn't Off.
pub(crate) fn on(app: &App) -> bool {
    km(app) != 0
}

/// Local has nothing to go to or scan: why.
pub(crate) fn refuse(app: &mut App) {
    app.note("Local", if app.place().is_none() { "no position" } else { "no channels in range" });
}

pub(crate) fn tick(app: &mut App) {
    let range = app.set.local + 1;
    let Some((here, _)) = app.place().filter(|_| on(app)) else {
        if app.local.range != 0 {
            app.local = Local::NEW;
            app.slots.iter_mut().for_each(|s| s.local = false);
            app.full = true;
        }
        return;
    };
    let ver = app.store.versions()[0];
    let l = &mut app.local;
    let near = l.at.lat.abs_diff(here.lat) < MOVE && l.at.lon.abs_diff(here.lon) < MOVE;
    if l.range == range && near {
        if l.ver == ver {
            return;
        }
        if l.seen != ver {
            (l.seen, l.seen_at) = (ver, app.now);
        }
        if app.now.wrapping_sub(l.seen_at) < SETTLE_MS {
            return;
        }
    }
    if !app.find_local() {
        // on the air, or without its page: again in SETTLE_MS, and nothing new to draw. (To v0.107 it asked again in every pass from
        // then on, each with all of the screen drawn: a new version's pages were written 25 times slower.)
        (app.local.range, app.local.at, app.local.ver) = (range, here, !ver);
        (app.local.seen, app.local.seen_at) = (ver, app.now);
        return;
    }
    app.full |= matches!(app.cur().s, crate::Screen::Channels(_) | crate::Screen::Zones | crate::Screen::Home);
}

/// One pass over the positions: those within the range, or within 10 % more for the ones already in.
#[inline(never)]
pub(crate) fn find(app: &mut App) -> bool {
    let Some((here, _)) = app.place() else { return false };
    let (range, ver, max) = (app.set.local + 1, app.store.versions()[0], km(app) * 1000);
    let old = &app.local;
    let mut l = Local { range, at: here, ver, ..Local::NEW };
    let mut dist = [0u32; LOCAL_MAX];
    for num in app.store.nums() {
        let Some(p) = app.store.position(num) else { continue };
        let m = dist_bearing(here, p).0;
        if m > max && !(m <= max + max / 10 && old.range == range && old.nums().contains(&num)) {
            continue;
        }
        let n = l.n as usize;
        let i = dist[..n].iter().position(|&d| m < d).unwrap_or(n);
        if i < LOCAL_MAX {
            let end = n.min(LOCAL_MAX - 1);
            dist.copy_within(i..end, i + 1);
            l.nums.copy_within(i..end, i + 1);
            (dist[i], l.nums[i], l.n) = (m, num, end as u8 + 1);
        }
    }
    app.local = l;
    true
}

/// [`place_text`], for App::near (tools/pages.py reads a plain name there).
#[inline(never)]
pub(crate) fn near(app: &App, num: u16) -> Buf<12> {
    place_text::<0>(app, num)
}

/// Where channel `num` is from here, as Ferrite's lists have it ("NW 23.4km"); empty without both positions.
#[inline(never)]
pub(crate) fn place_text<const P: u8>(app: &App, num: u16) -> Buf<12> {
    core::hint::black_box(P); // (a copy for each page that has it, as chans.rs's lists)
    let mut b = Buf::new();
    let (Some((a, _)), Some(p)) = (app.place(), app.store.position(num)) else { return b };
    let (m, deg) = dist_bearing(a, p);
    b.push(compass_name(deg).as_bytes());
    b.push(b" ");
    // tenths of the unit (0 6 4)
    let (unit, per) = match app.set.units {
        1 => ("mi", 1_609_344),
        2 => ("nm", 1_852_000),
        _ => ("km", 1_000_000),
    };
    let t = ((m as u64 * 10_000 + per / 2) / per) as u32;
    let _ = if t < 1000 { uwrite!(b, "{}.{}{}", t / 10, t % 10, unit) } else { uwrite!(b, "{}{}", (t + 5) / 10, unit) };
    b
}

/// A zone's channels whichever it is: Local's by distance, a stored one's (or all of them, past the last) by number.
impl App {
    pub(crate) fn zlen(&self, z: u16) -> usize {
        if z == LOCAL { self.local.n as usize } else { self.store.zone_len(z) }
    }

    pub(crate) fn znum(&self, z: u16, k: usize) -> Option<u16> {
        if z == LOCAL { self.local.nums().get(k).copied() } else { self.store.zone_nums(z).nth(k) }
    }

    pub(crate) fn zpos(&self, z: u16, num: u16) -> Option<usize> {
        if z == LOCAL { self.local.nums().iter().position(|&n| n == num) } else { self.store.place_of(z, num) }
    }
}
