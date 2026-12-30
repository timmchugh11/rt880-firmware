//! The GPS receiver's two pages (overlay.rs), run from the main loop: what the receiver sent, some 130 bytes at a time ([read], from
//! [App::gps_rx]), and once to four times a second whether it is to be on and at what rate ([step]). The reader is Ferrite's own
//! (ferrite_core::gps), unchanged; here is what a sentence does to the radio.
use crate::gps::{screen, Found, Gps, AGAIN_MS, BAUDS, FIND_MS, LOST_MS, TRY_MS};
use crate::place::Pos;
use crate::{App, Cmd, Screen};
use ferrite_app::gpsdata::Needs;
use ferrite_app::settings::{ARRIVAL_M, GPS_OFF, GPS_ON};
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// 1 January 2026, UTC.
const Y2026: u32 = 1_767_225_600;

#[inline(never)]
pub(crate) fn read(app: &mut App, b: &[u8]) {
    let mut b = b;
    if app.gps.skip {
        let Some(i) = b.iter().position(|&c| c == b'$') else { return };
        (b, app.gps.skip) = (&b[i..], false);
    }
    for &c in b {
        if app.gps.nmea.feed(c) {
            sentence(app);
        }
    }
}

fn sentence(app: &mut App) {
    let now = app.now;
    let g = &mut app.gps;
    (g.seen, g.found, g.ok_at, g.heard) = (true, Found::There, now, g.line.bytes);
    app.store.wps = true;
    let g = &mut app.gps;
    let kind = g.nmea.last().get(2..5);
    let (rmc, gga) = (kind == Some(b"RMC"), kind == Some(b"GGA"));
    if !rmc && !gga {
        return;
    }
    // (its time worked out here: Ferrite's unix_time is the clock's by hand too, and would have to stay in the image)
    let date = core::mem::take(&mut g.nmea.date_dmy);
    let mut f = g.nmea.fix(now);
    g.nmea.date_dmy = date;
    f.unix = unix(date, g.nmea.utc_hms);
    // (this sentence's own word for it: Ferrite's reader still has the last RMC's when a GGA says that the fix is lost)
    let good = f.fix != 0 && if rmc { g.nmea.valid } else { g.nmea.quality != 0 };
    // GPS-7, the clock: from an RMC alone, whose date and time belong together, and only one that says it is valid: a receiver
    // that has just been powered makes a date up. None from before this firmware was made: a receiver whose count of weeks began again
    // is 1024 of them behind for good, its fix as good as ever
    if rmc && g.nmea.valid && f.unix >= Y2026 && app.set.clock_gps {
        app.set_clock(f.unix);
        app.gps.clock = true;
    }
    if !good {
        return;
    }
    app.gps.good = f;
    // GPS-12: said once within the radius, and again after leaving twice of it
    let Some((i, at)) = app.gps.to else { return };
    let r = ARRIVAL_M[app.set.arrival as usize % ARRIVAL_M.len()] as u32;
    let m = crate::geo::dist_bearing(Pos { lat: f.lat, lon: f.lon }, at).0;
    if r != 0 && m <= r && !app.gps.arrived {
        app.gps.arrived = true;
        let mut t = Buf::<28>::new();
        if let Some(w) = app.store.waypoint(i) {
            t.push(w.name.as_bytes());
        }
        let _ = uwrite!(t, ", {} m", m);
        app.note_buf("Arrived", t.as_bytes());
        if app.set.arrival_tone {
            app.push(Cmd::Beep);
        }
    } else if m > r * 2 {
        app.gps.arrived = false;
    }
}

/// Ferrite's unix_time, for this century: UTC seconds of RMC's ddmmyy and hhmmss, 0 for a date or a time that isn't one.
fn unix(dmy: u32, hms: u32) -> u32 {
    let (d, m, y) = (dmy / 10_000, dmy / 100 % 100, dmy % 100);
    let (h, min, s) = (hms / 10_000, hms / 100 % 100, hms % 100);
    if d.wrapping_sub(1) > 30 || m.wrapping_sub(1) > 11 || h > 23 || min > 59 || s > 60 {
        return 0;
    }
    // years that begin in March, the first in 1996: a leap day is a year's last
    let (y, m) = if m > 2 { (y + 4, m - 3) } else { (y + 3, m + 9) };
    let days = 9_555 + y * 365 + y / 4 + (153 * m + 2) / 5 + d;
    ((days * 24 + h) * 60 + min) * 60 + s
}

/// What is wanted of the receiver: Ferrite's 0 6 1 (its GpsAuto), and the search for one.
#[inline(never)]
pub(crate) fn step(app: &mut App) {
    let (now, mode, s) = (app.now, app.set.gps, app.cur().s);
    let page = s == Screen::GpsRx;
    let needs = Needs {
        aprs: app.beacons_want_fix(),
        screen: screen(s),
        alarm: app.gps.to.is_some() && app.set.arrival != 0,
        clock: app.set.clock_gps,
        sat: !app.set.fixed_on && matches!(s, Screen::Sats | Screen::SatPass | Screen::SatPoint | Screen::SatOpts | Screen::SatAlarm),
    };
    // (a beacon that waited for a fix and isn't wanted any more: the mode went off)
    if app.aprs.beacon.wait.is_some_and(|w| app.msgs.s.wrapping_sub(w.1) > 120) {
        app.aprs.beacon.wait = None;
    }
    let (fix, low, quiet) = (app.fix().is_some(), app.low_power(), app.gps_line().is_none());
    let g = &mut app.gps;
    if mode != g.mode {
        if mode == GPS_OFF {
            g.good.fix = 0;
        }
        if g.found != Found::There {
            g.look(now);
        }
        g.mode = mode;
    }
    let auto = g.auto.step(now, mode, low, needs, fix);
    if g.on && quiet {
        g.rest(now); // (GPS-4)
    }
    search(g, now, page);
    let on = match g.found {
        // (PWR-24.4: nothing in Low Power Mode, On or not; `auto` knows)
        Found::There => mode == GPS_ON && !low || auto,
        Found::Looking => mode != GPS_OFF,
        _ => false,
    } || page;
    if on != g.on {
        g.rest(now);
        g.on = on;
        (g.nmea.valid, g.nmea.quality, g.nmea.sats_used) = (false, 0, 0);
        if g.found == Found::Looking {
            g.since = now;
        }
    }
}

/// One look at the search; `page`: the receiver's page is open, and it goes on.
fn search(g: &mut Gps, now: u32, page: bool) {
    match g.found {
        // what comes is no longer a sentence: the receiver's rate changed, or its line is broken
        Found::There if g.on && now.wrapping_sub(g.ok_at) >= LOST_MS && g.events().wrapping_sub(g.heard) > 64 => g.look(now),
        Found::Nothing | Found::Noise if page || g.seen && now.wrapping_sub(g.since) >= AGAIN_MS => g.look(now),
        Found::Looking if g.on && now.wrapping_sub(g.rate_at) >= TRY_MS => {
            let next = g.rate as usize + 1;
            if g.events() != g.heard {
                if next == BAUDS.len() && !page {
                    (g.found, g.since) = (Found::Noise, now);
                }
                g.try_rate(now, next % BAUDS.len());
            } else if now.wrapping_sub(g.since) >= FIND_MS && !page {
                (g.found, g.since) = (if next == 1 { Found::Nothing } else { Found::Noise }, now);
            }
        }
        _ => {}
    }
}
