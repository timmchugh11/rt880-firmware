//! The GPS screens (Ferrite's manual, chapter 28; its screens/gps.rs and its RT-950 drawing): the position (MENU 0 6 2) and the satellites,
//! the waypoints (0 6 7) and going to one, their options, and the receiver's own page, which Ferrite hasn't: what the line
//! says, for a radio nobody here has seen. All of it runs from RAM (overlay.rs), a page to each function's group.
//!
//! Ferrite's ◀▶ are UP and DOWN here on the two pages, and MENU goes from one to the other as there.
use crate::compass::dart;
use crate::digits::DIG_46;
use crate::draw::*;
use crate::geo::*;
use crate::keys::{Ev, Key};
use crate::place::Pos;
use crate::scope::{all_dirty, dirty, hash};
use crate::wps::{Ask, MANY};
use crate::{App, Screen};
use ferrite_app::data::{Waypoint, WpSrc};
use ferrite_app::settings::{ARRIVAL_M, GPS_OFF};
use ferrite_core::msg::{GpsFix, GpsState};
use ferrite_ui::assets::{NAME_22, NAME_26};
use ferrite_ui::canvas::banded;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// GPS-17: below this the course is noise.
const MOVING_KMH: u16 = 3;
/// GPS-15: a fix older than this has its age in amber (s).
const OLD_S: u32 = 10;
const NO_FIX: &[u8] = b"no GPS fix";

fn kmh(f: &GpsFix) -> u16 {
    ((f.speed_kn10 as u32 * 1852 + 5000) / 10_000) as u16
}

fn here(f: &GpsFix) -> Pos {
    Pos { lat: f.lat, lon: f.lon }
}

/// The fix a page shows: a recent one, with the receiver on.
#[inline(always)]
fn shown(app: &App) -> Option<&GpsFix> {
    app.fix().filter(|_| app.gps_state().0 == GpsState::Fix)
}

/// Drawn by itself: only when something may have changed.
#[inline(always)]
fn skip(app: &App, d: Draw) -> bool {
    if d == Draw::Full {
        all_dirty(app);
    }
    d == Draw::Live && !app.live_dirty
}

/// Two lines in the middle of an empty page.
#[inline(always)] // (one in each page that says it, none in the image; ring and at too)
fn say(lcd: &mut AnyPanel<'_>, a: &[u8], b: &[u8]) {
    banded(lcd, 0, 41, W, 257, BG, |lcd| {
        lcd.text4_aligned(W / 2, 143, Align::Center, a, &BODY_B, SUB, BG);
        lcd.text4_aligned(W / 2, 165, Align::Center, b, &BODY, DIM, BG);
    });
}

// ---- The position (C16, GPS-15) ----

/// A time of day from minutes: "14:32", or "2:32 pm".
fn hhmm(b: &mut Buf<40>, t: u32, h12: bool) {
    let (h, m) = (t / 60 % 24, t % 60);
    let k = if h12 { (h + 11) % 12 + 1 } else { h };
    let two = |v: u32| [b'0' + (v / 10) as u8, b'0' + (v % 10) as u8];
    let t = two(k);
    b.push(&t[(h12 && k < 10) as usize..]);
    b.push(b":");
    b.push(&two(m));
    if h12 {
        b.push(if h < 12 { b" am" } else { b" pm" });
    }
}

/// The nearest waypoint: how far, which way, its slot.
fn nearest(app: &App, me: Pos) -> Option<(u32, u16, Waypoint)> {
    let mut l = [0; MANY];
    let n = app.store.waypoints(&mut l);
    let (mut to, mut best) = ((u32::MAX, 0), 0);
    for &i in &l[..n] {
        if let Some(p) = app.store.waypoint(i) {
            let o = dist_bearing(me, p.pos);
            if o.0 < to.0 {
                (to, best) = (o, i);
            }
        }
    }
    app.store.waypoint(best).filter(|_| best != 0).map(|p| (to.0, to.1, p))
}

#[inline(never)]
pub(crate) fn pos(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if skip(app, d) {
        return;
    }
    let (units, fmt, g) = (app.set.units, app.set.coord_fmt, &app.gps);
    let fix = shown(app);
    let mut l = Buf::<40>::new();
    let mut age = Buf::<12>::new();
    let mut old = false;
    match fix {
        None if app.gps_state().0 == GpsState::Off => l.set(b"GPS off"),
        None => {
            let _ = uwrite!(l, "Searching \u{b7} {} in view", g.nmea.nsat);
        }
        Some(f) => {
            let s = app.now.wrapping_sub(f.at_ms) / 1000;
            old = s > OLD_S;
            let _ = uwrite!(l, "{}D fix \u{b7} {}/{} sats \u{b7} \u{b1}{} m", f.fix, f.used, g.nmea.nsat, ((f.hdop10 as u32 * 5 + 5) / 10).max(1));
            let _ = uwrite!(age, "{} s", s);
        }
    }
    if dirty(app, 0, hash(&[l.as_bytes(), age.as_bytes()])) {
        banded(lcd, 0, 20, W, 21, BG, |lcd| {
            lcd.text4(8, 34, l.as_bytes(), &BODY, SUB, BG);
            lcd.text4_aligned(232, 34, Align::Right, age.as_bytes(), &BODY, if old { AMBER } else { SUB }, BG);
            lcd.fill(0, 40, W, 1, LINE);
        });
    }
    let off = fix.is_none() && app.set.gps == GPS_OFF;
    if dirty(app, 1, hash(&[&[fix.is_some() as u8, off as u8]])) {
        (2..12).for_each(|r| app.scope_hash[r].set(0));
        let (a, b): (&[u8], &[u8]) = match fix {
            Some(_) => (b"", b""),
            None if off => (b"GPS is off", b"MENU 0 6 1 turns it on"),
            None => (b"No fix yet", b"MENU: the satellites"),
        };
        say(lcd, a, b);
    }
    let Some(f) = fix else { return };
    let me = here(f);
    let line = pos_text(me, if fmt == 3 { 1 } else { fmt });
    if dirty(app, 2, hash(&[line.as_bytes(), &[fmt]])) {
        banded(lcd, 0, 42, W, 64, BG, |lcd| {
            if fmt == 3 {
                lcd.text4(10, 72, &grid(me), &NAME_26, TEXT, BG);
                lcd.text4(10, 98, line.as_bytes(), &BODY, SUB, BG);
            } else {
                for (i, s) in line.as_bytes().split(|&c| c == b' ').enumerate() {
                    lcd.text4(10, 67 + 30 * i as i32, s, &NAME_22, TEXT, BG);
                }
            }
        });
    }
    let (v, h12) = (kmh(f), app.set.clock == 1);
    for (k, label) in ["Grid", "Altitude", "Speed", "Course", "Local time", "UTC"].into_iter().enumerate() {
        let (mut b, mut c) = (Buf::<40>::new(), TEXT);
        match k {
            0 => b.push(&grid(me)),
            1 => alt_text(&mut b, f.alt_dm / 10, units),
            2 => speed_text(&mut b, v, units),
            3 if v < MOVING_KMH => {
                b.push(b"stopped");
                c = SUB;
            }
            3 => {
                let _ = uwrite!(b, "{} {}\u{b0}", compass_name(f.course10 / 10), f.course10 / 10);
            }
            4 => match app.clock() {
                Some(m) => hhmm(&mut b, m as u32, h12),
                None => b.push(b"--:--"),
            },
            _ if f.unix == 0 => b.push(b"--:--"),
            _ => {
                hhmm(&mut b, (f.unix + app.now.wrapping_sub(f.at_ms) / 1000) / 60, false);
                b.push(b" Z");
            }
        }
        if dirty(app, 3 + k, hash(&[b.as_bytes()])) {
            let (x, y) = (if k % 2 == 0 { 6 } else { 122 }, 108 + k as i32 / 2 * 45);
            banded(lcd, x, y, 112, 41, BG, |lcd| {
                lcd.text4(x + 8, y + 15, label.as_bytes(), &BODY, SUB, BG);
                lcd.text4(x + 8, y + 35, w::fit(b.as_bytes(), &TITLE, 98), &TITLE, c, BG);
                lcd.frame_r(x, y, 112, 41, 2, LINE);
            });
        }
    }
    // the nearest waypoint (GPS-15.4)
    if !dirty(app, 9, hash(&[&f.at_ms.to_le_bytes(), &[units]])) {
        return;
    }
    let near = nearest(app, me);
    let mut b = Buf::<16>::new();
    if let Some((m, deg, _)) = near {
        b.push(dist_text(m, units).as_bytes());
        let _ = uwrite!(b, " {}", compass_name(deg));
    }
    if dirty(app, 10, near.map_or(1, |(_, deg, p)| hash(&[p.name.as_bytes(), b.as_bytes(), &deg.to_le_bytes()]))) {
        let y = 246;
        banded(lcd, 6, y, 228, 47, BG, |lcd| {
            lcd.text4(14, y + 15, b"Nearest waypoint", &BODY, SUB, BG);
            match near {
                Some((_, deg, p)) => {
                    let dw = text4_width(b.as_bytes(), &BODY_B);
                    lcd.text4(14, y + 37, w::fit_name(p.name.as_bytes(), &TITLE, 176 - dw), &TITLE, TEXT, BG);
                    lcd.text4(196 - dw, y + 37, b.as_bytes(), &BODY_B, TEXT, BG);
                    dart(lcd, 215, y + 30, 10, deg, BLUE, BG);
                }
                None => {
                    lcd.text4(14, y + 37, b"None: # marks one here", &BODY, DIM, BG);
                }
            }
            lcd.frame_r(6, y, 228, 47, 2, LINE);
        });
    }
}

// ---- The satellites (C17, GPS-18), and going to a waypoint (C15, GPS-19): one page ----

#[inline(always)]
fn ring(lcd: &mut impl Panel, cx: i32, cy: i32, r: i32, t: i32, c: u16) {
    for dy in -r..=r {
        let half = |r: i32| if dy.abs() > r { -1 } else { isqrt((r * r - dy * dy) as u64) as i32 };
        let (xo, xi) = (half(r), half(r - t));
        lcd.fill(cx - xo, cy + dy, xo - xi, 1, c);
        lcd.fill(cx + xi + 1, cy + dy, xo - xi, 1, c);
    }
}

/// Each satellite's colour: used, GPS (and the rest) or BeiDou; heard only.
fn sat_c(flags: u8) -> u16 {
    match flags & 3 {
        1 => BLUE,
        3 => VIOLET,
        _ => DIM,
    }
}

#[inline(never)]
pub(crate) fn sky(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if skip(app, d) {
        return;
    }
    let sky = app.gps.nmea.sky();
    let on = app.gps_state().0 != GpsState::Off;
    let list = &sky.sat[..if on { sky.n.min(12) as usize } else { 0 }];
    let (mut l, mut r) = (Buf::<32>::new(), Buf::<16>::new());
    let _ = uwrite!(l, "{} in view \u{b7} {} used", list.len(), list.iter().filter(|s| s.flags & 1 != 0).count());
    match shown(app) {
        Some(f) => {
            let _ = uwrite!(r, "\u{b1}{} m", ((f.hdop10 as u32 * 5 + 5) / 10).max(1));
        }
        None => r.set(b"no fix"),
    }
    if dirty(app, 0, hash(&[l.as_bytes(), r.as_bytes()])) {
        header(lcd, l.as_bytes(), r.as_bytes());
    }
    if dirty(app, 1, 1 + list.is_empty() as u32) {
        (2..15).for_each(|r| app.scope_hash[r].set(0));
        if list.is_empty() {
            say(lcd, if on { b"No satellites in view" } else { b"GPS is off" }, b"");
        } else {
            lcd.fill(0, 41, W, 257, BG);
            // GPS-18.1 (ferrite#874): each colour as a dot, since a theme draws them in its own
            let mut x = 8;
            for (c, t) in [(BG, b"Used:".as_slice()), (BLUE, b"GPS"), (VIOLET, b"BeiDou")] {
                if x > 8 {
                    lcd.fill_r(x, 282, 9, 9, 4, c);
                    x += 14;
                }
                lcd.text4(x, 291, t, &BODY, DIM, BG);
                x += text4_width(t, &BODY) + if c == BG { 8 } else { 14 };
            }
        }
    }
    let mut h = 1;
    for s in list {
        h = hash(&[&u32::to_le_bytes(h), &[s.prn, s.elev, s.azim_2, s.flags]]);
    }
    if !list.is_empty() && dirty(app, 2, h) {
        let (cx, cy, rr) = (120, 117, 70);
        banded(lcd, 0, cy - rr - 4, W, 2 * rr + 9, BG, |lcd| {
            for k in 1..=3 {
                ring(lcd, cx, cy, rr * k / 3, 1, LINE);
            }
            lcd.fill(cx - rr, cy, 2 * rr + 1, 1, LINE);
            lcd.fill(cx, cy - rr, 1, 2 * rr + 1, LINE);
            for (t, x, y) in [(b"N", cx - 3, cy - rr + 14), (b"S", cx - 3, cy + rr - 4), (b"E", cx + rr - 11, cy + 5), (b"W", cx - rr + 4, cy + 5)] {
                lcd.text4(x, y, t, &BODY, SUB, BG);
            }
            for s in list {
                let r = rr * (90 - s.elev.min(90) as i32) / 90;
                let a = s.azim_2 as i32 * 20;
                let (x, y) = (cx + r * sin10(a) / 4096, cy - r * cos10(a) / 4096);
                if s.flags & 1 != 0 {
                    lcd.fill_r(x - 4, y - 4, 9, 9, 4, sat_c(s.flags));
                } else {
                    ring(lcd, x, y, 4, 1, DIM);
                }
                let mut p = Buf::<4>::new();
                let _ = uwrite!(p, "{}", s.prn);
                // right of the dot, unless that would cross the horizon (or the E)
                let pw = text4_width(p.as_bytes(), &BODY);
                let lx = if x + 6 + pw > cx + rr - 12 { x - 6 - pw } else { x + 6 };
                lcd.text4(lx, y + 4, p.as_bytes(), &BODY, if s.flags & 1 != 0 { TEXT } else { SUB }, BG);
            }
        });
    }
    // the signals, dB-Hz: 50 fills a bar
    let (top, base) = (204, 254);
    for (i, s) in list.iter().enumerate() {
        let bw = 224 / list.len() as i32;
        if !dirty(app, 3 + i, hash(&[&[s.prn, s.snr, s.flags, bw as u8]])) {
            continue;
        }
        let (x, h) = (8 + i as i32 * bw, (s.snr.min(50) as i32 * (base - top) / 50).max(2));
        banded(lcd, x, top, bw, base - top + 21, BG, |lcd| {
            lcd.fill_r(x + 2, base - h, bw - 4, h, 1, sat_c(s.flags));
            let mut p = Buf::<4>::new();
            let _ = uwrite!(p, "{}", s.prn);
            lcd.text4_aligned(x + bw / 2, base + 16, Align::Center, p.as_bytes(), &BODY, if s.flags & 1 != 0 { TEXT } else { SUB }, BG);
        });
    }
}

/// The waypoint the list is on.
#[inline(always)]
fn at(app: &App) -> Option<Waypoint> {
    let mut l = [0; MANY];
    let n = app.store.waypoints(&mut l);
    let sel = app.nav[..app.depth].iter().rev().find(|k| k.s == Screen::Waypoints).map_or(0, |k| k.sel as usize);
    l[..n].get(sel).and_then(|&i| app.store.waypoint(i))
}

#[inline(never)]
pub(crate) fn go(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if skip(app, d) {
        return;
    }
    let Some(p) = at(app) else {
        if dirty(app, 0, 2) {
            say(lcd, b"No such waypoint", b"MENU 0 6 7 lists them");
        }
        return;
    };
    let (units, fmt, fix) = (app.set.units, app.set.coord_fmt, shown(app));
    let off = fix.map(|f| dist_bearing(here(f), p.pos));
    let course = fix.map(|f| (f.course10 / 10, kmh(f))).filter(|c| c.1 >= MOVING_KMH);
    if dirty(app, 0, hash(&[p.name.as_bytes(), &p.pos.lat.to_le_bytes(), &p.pos.lon.to_le_bytes(), &[fmt]])) {
        banded(lcd, 0, 20, W, 50, BG, |lcd| {
            lcd.text4(8, 42, p.name.as_bytes(), &BODY_B, TEXT, BG);
            lcd.text4(8, 60, w::fit(pos_text(p.pos, if fmt == 3 { 1 } else { fmt }).as_bytes(), &BODY, 224), &BODY, SUB, BG);
        });
    }
    // GPS-19: course up while moving, the ring turning under the arrow; else north up
    let (up, way) = (course.map_or(0, |c| c.0), off.map(|o| o.1));
    if dirty(app, 1, hash(&[&up.to_le_bytes(), &[course.is_some() as u8, way.is_some() as u8], &way.unwrap_or(0).to_le_bytes()])) {
        let (cx, cy, r) = (120, 142, 58);
        banded(lcd, cx - r - 7, cy - r - 9, 2 * r + 15, 2 * r + 17, BG, |lcd| {
            ring(lcd, cx, cy, r, 2, LINE);
            let a = (360 - up as i32) * 10;
            let (nx, ny) = (cx + r * sin10(a) / 4096, cy - r * cos10(a) / 4096);
            lcd.fill(nx - 6, ny - 7, 13, 14, BG);
            lcd.text4(nx - 3, ny + 5, b"N", &BODY_B, if course.is_some() { AMBER } else { SUB }, BG);
            if course.is_some() {
                lcd.tri(cx - 4, cy - r - 9, 9, 1, TEXT);
            }
            match way {
                Some(b) => {
                    dart(lcd, cx, cy, r / 2, (b + 360 - up) % 360, BLUE, BG);
                    lcd.fill_r(cx - 2, cy - 2, 5, 5, 2, TEXT);
                }
                None => lcd.fill(cx - 6, cy, 13, 2, SUB),
            }
        });
    }
    let mut t = Buf::<32>::new();
    match course {
        Some((_, v)) => {
            t.push("Course up \u{b7} ".as_bytes());
            speed_text(&mut t, v, units);
        }
        None => t.set(b"North up"),
    }
    if dirty(app, 2, hash(&[t.as_bytes()])) {
        w::field(lcd, 8, 224, 204, 221, 217, t.as_bytes(), &w::st(&BODY, SUB, BG, Align::Center));
    }
    let (mut far, mut b) = (Buf::<12>::new(), Buf::<40>::from(b"No GPS fix: no distance"));
    if let Some((m, deg)) = off {
        far = dist_text(m, units);
        b.clear();
        let _ = uwrite!(b, "{} {}\u{b0}", compass_name(deg), deg);
        if let Some((_, v)) = course {
            // at the present speed (3.6 s a metre at 1 km/h)
            let s = m / v as u32 * 18 / 5;
            b.push(" \u{b7} ETA ".as_bytes());
            if s >= 3600 {
                let _ = uwrite!(b, "{} h {}", s / 3600, s / 60 % 60);
            } else {
                let _ = uwrite!(b, "{} min", (s / 60).max(1));
            }
        }
    }
    if dirty(app, 3, hash(&[far.as_bytes(), b.as_bytes()])) {
        banded(lcd, 0, 222, W, 76, BG, |lcd| {
            let (num, unit) = far.as_bytes().split_at(far.as_bytes().iter().position(|&c| c == b' ').unwrap_or(0));
            let unit = unit.trim_ascii_start();
            let x = 120 - (text4_width(num, &DIG_46) + 4 + text4_width(unit, &BODY_B)) / 2;
            let x = x + lcd.text4(x, 270, num, &DIG_46, TEXT, BG);
            lcd.text4(x + 4, 270, unit, &BODY_B, TEXT, BG);
            lcd.text4_aligned(120, if off.is_some() { 292 } else { 255 }, Align::Center, b.as_bytes(), &BODY_B, if off.is_some() { TEXT } else { SUB }, BG);
        });
    }
}

// ---- The waypoints (C14, GPS-11), and the options of both ----

#[inline(never)]
pub(crate) fn list(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if skip(app, d) {
        return;
    }
    let mut slots = [0; MANY];
    let n = app.store.waypoints(&mut slots);
    let (nav, fix) = (app.cur(), shown(app));
    let mut l = Buf::<16>::new();
    let _ = uwrite!(l, "{} waypoint{}", n, if n == 1 { "" } else { "s" });
    let from: &[u8] = if fix.is_some() { b"from here" } else { NO_FIX };
    if dirty(app, 15, hash(&[l.as_bytes(), from])) {
        header(lcd, l.as_bytes(), from);
    }
    let sel = (nav.sel as usize).min(n.saturating_sub(1));
    let top = (nav.top as usize).clamp((sel + 1).saturating_sub(ROWS2), sel);
    let mut y = LIST_Y;
    for (k, &i) in slots[..n].iter().enumerate().skip(top).take(ROWS2) {
        let Some(p) = app.store.waypoint(i) else { break };
        let (mut far, sub) = (Buf::<16>::new(), pos_text(p.pos, app.set.coord_fmt));
        let off = fix.map(|f| dist_bearing(here(f), p.pos));
        if let Some((m, _)) = off {
            far.push(dist_text(m, app.set.units).as_bytes());
            far.push(b"     "); // (the arrow's room)
        }
        let deg = off.map_or(0, |o| o.1);
        if dirty(app, k - top, hash(&[p.name.as_bytes(), far.as_bytes(), sub.as_bytes(), &[(k == sel) as u8, n as u8, k as u8], &deg.to_le_bytes()])) {
            let tag: &[u8] = match p.src {
                WpSrc::Marked => b"Mark",
                WpSrc::Aprs => b"APRS",
                WpSrc::Link => b"Link",
                WpSrc::Grid => b"Grid",
            };
            row2(lcd, y, &Row2 { tag, title: p.name.as_bytes(), right: far.as_bytes(), sub: sub.as_bytes(), selected: k == sel, ..Row2::default() }, cue2(top, n));
            if off.is_some() {
                let (fg, bg) = if k == sel { (BLUE_FG, BLUE) } else { (TEXT, BG) };
                banded(lcd, W - 22, y + 6, 13, 13, bg, |b| dart(b, W - 16, y + 12, 6, deg, fg, bg));
            }
        }
        y += ROW2_H;
    }
    if dirty(app, 14, 1 + (n.min(ROWS2)) as u32) {
        end2(lcd, y, b"No waypoints: # marks one here");
    }
}

/// The options' rows, and what the help box says: Ferrite's of a waypoint and of the GPS pages (its opts.rs), the last mine.
const WP_OPTS: [(&str, &str); 6] = [
    ("Mark here", "A waypoint at this fix"),
    ("Add a grid square", "Not here: Console adds one"),
    ("Arrival alarm", "Off, 50 m to 1 km from the one you go to"),
    ("Use as fixed position", "This waypoint, used when there's no fix"),
    ("GPS position", "Fix, satellites, grid square"),
    ("Delete", "This waypoint only: MENU twice"),
];
const GPS_OPTS: [(&str, &str); 4] = [
    ("Mark here", "A waypoint at this fix"),
    ("Waypoints", "Distance and bearing to each"),
    ("GPS settings", "On or off, format, units, time zone"),
    ("Receiver", "What comes from it, counted"),
];

/// Which of them: the screen under the options.
#[inline(always)]
fn of_wps(app: &App) -> bool {
    matches!(app.nav[app.depth.max(2) - 2].s, Screen::Waypoints | Screen::GoTo)
}

#[inline(never)]
pub(crate) fn opts(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let (wps, sel) = (of_wps(app), app.cur().sel as usize);
    let rows: &[(&str, &str)] = if wps { &WP_OPTS } else { &GPS_OPTS };
    for (i, (name, _)) in rows.iter().enumerate() {
        let mut v = Buf::<12>::new();
        if wps && i == 2 {
            match ARRIVAL_M[app.set.arrival as usize % ARRIVAL_M.len()] {
                0 => v.set(b"Off"),
                m => v = dist_text(m as u32, 0),
            }
        }
        w::list_row(lcd, 23 + 25 * i as i32, 25, &w::Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: i == sel, grey: wps && i == 1 }, w::Cue::default(), true);
    }
    w::help_box(lcd, 179, 46, rows[sel % rows.len()].1.as_bytes(), if wps { b"Waypoints MENU" } else { b"GPS position MENU" });
}

// ---- The receiver's page ----

#[inline(never)]
pub(crate) fn receiver(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if skip(app, d) {
        return;
    }
    let (g, now) = (&app.gps, app.now);
    let (l, n) = (&g.line, &g.nmea);
    let quiet = now.wrapping_sub(g.ok_at) / 1000;
    let (head, c): (&[u8], u16) = match () {
        _ if n.sentences != 0 && quiet < 5 => (b"The receiver talks", GREEN),
        _ if n.sentences != 0 => (b"It talked, now it doesn't", AMBER),
        _ if l.bytes == 0 => (b"Nothing on the line", AMBER),
        _ if l.framing as u32 > l.bytes / 4 || l.framing == u16::MAX => (b"No bytes: noise, or another rate", AMBER),
        _ => (b"Bytes, but no sentence", AMBER),
    };
    if dirty(app, 0, hash(&[head])) {
        w::field(lcd, 8, 224, 22, 44, 38, head, &w::st(&TITLE, c, BG, Align::Left));
    }
    for k in 0..11usize {
        let mut v = Buf::<32>::new();
        let label = match k {
            0 => {
                let _ = uwrite!(v, "{} baud{}", g.baud(), if g.on { "" } else { ", off" });
                "Line PA3"
            }
            1 => {
                v.push(if !g.on { b"low" } else if g.low { b"held low (*)" } else { b"high" });
                "Power PB9"
            }
            2 => {
                let _ = uwrite!(v, "{}", l.bytes);
                "Bytes"
            }
            3 => {
                let _ = uwrite!(v, "{}", n.sentences);
                "Sentences"
            }
            4 => {
                let _ = uwrite!(v, "{} \u{b7} {}", n.checksum_errors, n.overlong);
                "Bad sum \u{b7} too long"
            }
            5 => {
                let _ = uwrite!(v, "{} \u{b7} {}", l.framing, l.noise);
                "Framing \u{b7} noise"
            }
            6 => {
                let _ = uwrite!(v, "{} \u{b7} {}", l.overrun, l.lost);
                "Overrun \u{b7} lost"
            }
            7 => {
                let _ = uwrite!(v, "{}", g.dropped);
                "Dropped on TX"
            }
            8 => {
                // its name alone: what follows says where the radio is, and this page is for a photo
                v.push(n.last().get(..5).filter(|_| n.sentences != 0).unwrap_or(b"none"));
                if n.sentences != 0 {
                    let _ = uwrite!(v, " \u{b7} {} s ago", quiet);
                }
                "Last"
            }
            9 => {
                let _ = uwrite!(v, "{} \u{b7} {}", n.sats_used, n.sats_view);
                "Sats used \u{b7} in view"
            }
            _ => {
                match app.fix() {
                    None => v.push(b"none"),
                    Some(f) => {
                        let _ = uwrite!(v, "{}D \u{b7} {} s ago", f.fix, now.wrapping_sub(f.at_ms) / 1000);
                    }
                }
                "Fix"
            }
        };
        if dirty(app, 1 + k, hash(&[v.as_bytes()])) {
            w::kv(lcd, 48 + 20 * k as i32, 20, &w::KV_STATUS, label.as_bytes(), v.as_bytes(), TEXT, false, w::Cue::default());
        }
    }
    if dirty(app, 12, 1) {
        lcd.fill(0, 268, W, 30, BG);
        w::field(lcd, 8, 224, 272, 290, 285, concat!("RT-880 v", crate::build!(), " \u{b7} * power \u{b7} # rate").as_bytes(), &w::st(&BODY, DIM, BG, Align::Left));
    }
}

// ---- The keys ----

fn swap(app: &mut App, s: Screen) {
    let k = app.depth - 1;
    app.nav[k].s = s;
    app.full = true;
}

/// Down the list, round its ends; on a waypoint's own page the list under it goes along, and it is the one gone to.
fn step(app: &mut App, d: i32) {
    let mut l = [0; MANY];
    let n = app.store.waypoints(&mut l);
    if n == 0 {
        return;
    }
    let mut i = 0;
    if let Some(k) = app.nav[..app.depth].iter_mut().rev().find(|k| k.s == Screen::Waypoints) {
        k.sel = ((k.sel as usize).min(n - 1) as i32 + d).rem_euclid(n as i32) as u16;
        k.top = k.top.clamp((k.sel + 1).saturating_sub(ROWS2 as u16), k.sel);
        i = l[k.sel as usize];
    }
    if app.cur().s == Screen::GoTo {
        // GPS-12: the arrival alarm keeps it after the page is left
        let to = app.store.waypoint(i).map(|p| (i, p.pos));
        if to != app.gps.to {
            (app.gps.to, app.gps.arrived) = (to, false);
        }
    }
    app.part = true;
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    use Key::*;
    let (s, nav) = (app.cur().s, app.depth - 1);
    let k = match ev {
        Ev::Long(Exit) => return app.home(),
        Ev::Long(Menu) if !matches!(s, Screen::WpOpts | Screen::GpsRx) => return app.go(Screen::WpOpts),
        Ev::Short(k) | Ev::Repeat(k @ (Up | Down)) => k,
        _ => return,
    };
    let d = if k == Up { -1 } else { 1 };
    match (s, k) {
        (Screen::GpsPos, Up | Down | Menu) => swap(app, Screen::GpsSky),
        (Screen::GpsSky, Up | Down | Menu) => swap(app, Screen::GpsPos),
        (Screen::Waypoints | Screen::GoTo, Up | Down) => step(app, d),
        (Screen::Waypoints, Menu) if app.store.waypoints(&mut [0; MANY]) != 0 => {
            app.go(Screen::GoTo);
            step(app, 0);
        }
        // the power line let go low, and high again: does the receiver mind?
        (Screen::GpsRx, Star) => app.gps.low = !app.gps.low,
        (Screen::GpsRx, Hash) => app.gps.next_rate(app.now),
        (Screen::WpOpts, Exit) => app.back(),
        (Screen::WpOpts, _) => {
            let wps = of_wps(app);
            let n = if wps { WP_OPTS.len() } else { GPS_OPTS.len() } as u16;
            let sel = app.nav[nav].sel;
            match k {
                Up | Down => app.nav[nav].sel = (sel as i32 + d).rem_euclid(n as i32) as u16,
                Digit(i @ 1..) if i as u16 <= n => app.nav[nav].sel = i as u16 - 1,
                Menu => return choose(app, if wps { sel } else { [0, 10, 11, 12][sel as usize % 4] }),
                _ => {}
            }
            (app.part, app.gps.sure) = (true, false);
        }
        (_, Hash) => app.gps.ask = Some(Ask::Mark),
        (_, Exit) => app.back(),
        _ => {}
    }
}

/// An option taken.
fn choose(app: &mut App, what: u16) {
    match what {
        0 => app.gps.ask = Some(Ask::Mark),
        1 => return app.note("Not here", "Console adds one"),
        2 => {
            app.set.arrival = (app.set.arrival + 1) % ARRIVAL_M.len() as u8;
            (app.dirty, app.part) = (true, true);
            return;
        }
        3 => {
            let Some(p) = at(app) else { return };
            (app.set.fixed, app.set.fixed_on, app.dirty) = (p.pos, true, true);
            app.note("Fixed position", "this waypoint");
        }
        4 => return swap(app, Screen::GpsPos),
        10 => return swap(app, Screen::Waypoints),
        11 => return swap(app, Screen::Group(6)),
        12 => return swap(app, Screen::GpsRx),
        _ if !app.gps.sure => {
            app.gps.sure = true;
            return app.note("Delete", "MENU again: it goes");
        }
        _ => {
            let mut l = [0; MANY];
            let n = app.store.waypoints(&mut l);
            let sel = app.nav[..app.depth].iter().rev().find(|k| k.s == Screen::Waypoints).map_or(0, |k| k.sel as usize);
            if let Some(&i) = l[..n].get(sel) {
                app.gps.ask = Some(Ask::Gone(i));
                if app.gps.to.is_some_and(|t| t.0 == i) {
                    app.gps.to = None;
                }
            }
            // (from its own page: to the list)
            app.back();
            if app.cur().s != Screen::GoTo {
                return;
            }
        }
    }
    app.back();
}
