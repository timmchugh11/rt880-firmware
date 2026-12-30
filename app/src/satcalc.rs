//! The orbits (SAT-6 to SAT-8, SAT-17 to SAT-19), with Ferrite's own SGP4 and look angles (ferrite_core::sat): three pages that
//! run from RAM. What they work out is in [`crate::sats::Sats`]; the screens' pages only show it.
//!
//! - [`set`]: a prediction started, its next satellite chosen, one satellite's constants made (Sgp4::new is the biggest piece).
//! - [`run`]: with those constants, up to [`BUDGET`] places of the scan, or the open pass's place this second.
//! - [`tune`]: from that place the frequencies, and the slot on them; the alarm's words; what is followed, in a list written again.
//!
//! The scan finds what Ferrite's Plan does (pass.rs: the same steps, the same bisections, soonest first), kept in fewer bytes:
//! the order of the full scans is looked up in the first rises instead of sorted, and a pass goes into the list as it is found.
use crate::sats::{Phase, Scan, Sats, NO_PASS, SOON, WAITS};
use crate::App;
use ferrite_core::freq::Freq10;
use ferrite_core::sat::data::Prefs;
use ferrite_core::sat::fmath::{floor, rad, sin_cos};
use ferrite_core::sat::look::{self, Observer, Tracker};
use ferrite_core::sat::pass::{Pass, BACK_S, MAX, STEP_S};
use ferrite_core::sat::sgp4::State;
use ferrite_core::sat::wire::{NO_DECL, REC_LEN};
use ferrite_core::sat::{Elements, Transponder, F32};
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// Places worked out in one go: some 4 ms (measured in the emulator; the page's loading takes 9 more).
pub const BUDGET: u32 = 100;
/// SAT-8.2: the downlink is retuned once Doppler has moved it this far (10 Hz): 1 kHz.
const DOWN_STEP: Freq10 = 100;
/// No rise in the span.
const NONE: u32 = u32::MAX;
/// The sun, far enough to be in the same place from anywhere on the earth (km).
const SUN_KM: f32 = 1.496e8;

// ---- The first page ----

#[inline(never)]
pub(crate) fn set(app: &mut App) {
    if core::mem::take(&mut app.sat.redo) {
        let decl = app.store.sat_info().map_or(NO_DECL, |b| i16::from_le_bytes([b[0], b[1]]));
        let s = &mut app.sat;
        (s.n, s.phase, s.probed, s.done, s.last, s.scan.on, s.decl) = (0, Phase::First, 0, 0, (0, 0), false, decl);
        s.start = [NONE; 32];
        app.part = true;
    }
    if app.sat.wants().is_none() && !next(app) {
        return;
    }
    let Some(k) = app.sat.wants() else { return };
    let mut b = [0u8; REC_LEN];
    let there = app.store.sat_rec(k, &mut b);
    let alt = app.set.fixed_alt as i32;
    let s = &mut app.sat;
    s.who = k + 1;
    s.trk = s.pos.filter(|_| there).and_then(|p| Tracker::new(&elements(&b), Observer::new(p.lat, p.lon, alt)).ok());
    s.sun = sun(s.sec.max(s.cur.aos));
}

/// The next satellite to scan: each one's first rise, then their passes, up now or rising soonest first (SAT-6). False: done.
fn next(app: &mut App) -> bool {
    let held = app.store.sats.held;
    let s = &mut app.sat;
    while s.phase == Phase::First {
        let i = s.probed;
        if i >= 32 {
            (s.phase, s.done) = (Phase::Full, 0);
            break;
        }
        s.probed += 1;
        if held & 1 << i != 0 && (s.only == 0 || s.only == i + 1) {
            s.scan = scan(i, true, s.from.saturating_sub(BACK_S));
            return true;
        }
    }
    let first = s.done == 0;
    let one = (0..32u8).map(|i| (s.start[i as usize], i)).filter(|x| x.0 != NONE && (first || *x > s.last)).min();
    if let Some(x) = one {
        s.last = x;
        s.done += 1;
        s.scan = scan(x.1, false, x.0);
        return true;
    }
    s.phase = Phase::Done;
    // SAT-12: the alarm on its pass as found now, the same satellite's nearest rise within half an hour
    let a = s.alarm;
    if a.dur != 0 {
        if let Some(p) = s.list().iter().filter(|p| p.sat == a.sat && p.aos.abs_diff(a.aos) < 1_800).min_by_key(|p| p.aos.abs_diff(a.aos)) {
            s.alarm = *p;
        }
    }
    if s.only != 0 {
        (s.n, s.phase) = (0, Phase::Idle);
    }
    s.more.set(SOON);
    false
}

fn scan(sat: u8, probe: bool, t: u32) -> Scan {
    Scan { on: true, sat, probe, t, prev: -90.0, prev_t: t, aos: 0, aos_az: 0.0, best_t: 0, best: -90.0 }
}

/// A record's elements (checked when it was written).
fn elements(b: &[u8; REC_LEN]) -> Elements {
    let w = |i: usize| crate::store::le32(b, i);
    Elements { epoch: w(24), epoch_ms: u16::from_le_bytes([b[28], b[29]]), incl: w(32), raan: w(36), argp: w(40), ma: w(44), ecc: w(48), n: w(52), bstar: F32(w(56)) }
}

/// SAT-19: where the sun is at `unix`, in the axes SGP4 answers in: Ferrite's formula (Observer::sun), its last step left to
/// the look angles' own. It moves a degree a day there.
fn sun(unix: u32) -> [f32; 3] {
    let s = unix.saturating_sub(946_728_000);
    let (d, f) = ((s / 86_400) as f32, (s % 86_400) as f32 / 86_400.0);
    let w360 = |x: f32| x - floor(x * (1.0 / 360.0)) * 360.0;
    let turn = |a: f32, r: f32| w360(w360(r * d) + r * f + a);
    let (sg, cg) = sin_cos(rad(turn(357.528, 0.985_600_3)));
    let (sl, cl) = sin_cos(rad(turn(280.460, 0.985_647_4) + 1.915 * sg + 0.040 * sg * cg));
    let (se, ce) = sin_cos(rad(23.439 - 4e-7 * d));
    [cl * SUN_KM, ce * sl * SUN_KM, se * sl * SUN_KM]
}

// ---- The second page ----

#[inline(never)]
pub(crate) fn run(app: &mut App) {
    let s = &mut app.sat;
    if s.due() {
        see(s);
    } else if !step(s) {
        s.scan.on = false;
        if !s.scan.probe {
            s.more.set(SOON);
        }
    }
}
/// Up to [`BUDGET`] places of the scan; false when it is done.
fn step(s: &mut Sats) -> bool {
    let Some(tr) = s.trk else { return false };
    let el_at = |t: u32| tr.look(t).map_or(-90.0, |l| l.el);
    let az_at = |t: u32| tr.look(t).map_or(0.0, |l| l.az);
    // the second the elevation passes 0 between two times: the first above for a rise, the first below for a set
    let edge = |mut lo: u32, mut hi: u32, rising: bool| {
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if (el_at(mid) >= 0.0) == rising {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hi
    };
    let (from, end) = (s.from, s.from + s.span);
    let back = from.saturating_sub(BACK_S);
    for _ in 0..BUDGET {
        let c = &mut s.scan;
        if c.t > end || !c.probe && c.aos == 0 && s.n as usize == MAX && c.prev_t >= s.passes[MAX - 1].aos {
            return false;
        }
        let el = el_at(c.t);
        let rose = c.aos == 0 && el >= 0.0 && c.prev < 0.0 && c.t > back;
        if c.probe {
            // the first pass not over by now: one under way counts from its rise
            if rose && c.t > from || c.aos != 0 && el < 0.0 && c.t > from {
                s.start[c.sat as usize] = if c.aos != 0 { c.aos } else { c.prev_t };
                return false;
            }
            if rose {
                c.aos = c.prev_t;
            } else if el < 0.0 {
                c.aos = 0;
            }
        } else if rose {
            c.aos = edge(c.prev_t, c.t, true);
            c.aos_az = az_at(c.aos);
            (c.best_t, c.best) = (c.t, el);
        } else if c.aos != 0 {
            if el > c.best {
                (c.best_t, c.best) = (c.t, el);
            }
            if el < 0.0 {
                let (aos, los) = (c.aos, edge(c.prev_t, c.t, false));
                // the highest point, by the slope
                let (mut lo, mut hi) = (c.best_t.saturating_sub(STEP_S).max(aos), (c.best_t + STEP_S).min(los));
                while hi - lo > 1 {
                    let mid = lo + (hi - lo) / 2;
                    if el_at(mid + 1) > el_at(mid) {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                let max_el = (el_at(lo) + 0.5).clamp(0.0, 90.0) as u8;
                let az = |a: f32| (a * 0.5 + 0.5) as u8 % 180;
                let p = Pass { aos, dur: (los - aos).min(u16::MAX as u32) as u16, tmax: (lo.clamp(aos, los) - aos) as u16, sat: c.sat, max_el, aos_az: az(c.aos_az), los_az: az(az_at(los)) };
                c.aos = 0;
                if los > from && (max_el >= s.min_el || s.only != 0) {
                    insert(s, p);
                }
            }
        }
        let c = &mut s.scan;
        (c.prev, c.prev_t) = (el, c.t);
        // SAT-6's step: longer while it is well below the horizon
        c.t += if el >= -15.0 { STEP_S } else { (STEP_S + ((-15.0 - el) * 10.0) as u32).min(180) };
    }
    true
}

/// Into the list by its rise; when full, the latest goes.
fn insert(s: &mut Sats, p: Pass) {
    let n = s.n as usize;
    let at = s.list().iter().position(|q| q.aos > p.aos).unwrap_or(n);
    if at < MAX {
        s.passes.copy_within(at..n.min(MAX - 1), at + 1);
        s.passes[at] = p;
        s.n = (n + 1).min(MAX) as u8;
    }
}

/// The open pass, once a second: where it is; [`tune`] does the rest.
fn see(s: &mut Sats) {
    let (now, p) = (s.sec, s.cur);
    // (its first time, or a choice changed: whatever Doppler has moved)
    (s.force, s.looked, s.near) = (s.looked == 0, now, true);
    let Some(tr) = s.trk else {
        s.cur = NO_PASS;
        return;
    };
    let at = now.max(p.aos);
    let place = |t: u32| tr.look(t).unwrap_or_default();
    s.look = [place(at), place(at + 1), tr.obs.look(&State { r: s.sun, v: [0.0; 3] }, at)];
    if s.track_of != (p.sat + 1, p.aos) {
        s.track_of = (p.sat + 1, p.aos);
        for (k, x) in s.track.iter_mut().enumerate() {
            let l = place(p.aos + p.dur as u32 * k as u32 / 24);
            *x = l.az as u16 | (l.el.max(0.0) as u16) << 9;
        }
    }
}

// ---- The third page ----

/// The alarm's words, or what is left to do for the open pass this second: its frequencies, the slot on them.
#[inline(never)]
pub(crate) fn tune(app: &mut App) {
    if app.sat.ids_of != app.store.sats.ver {
        return find(app);
    }
    if core::mem::take(&mut app.sat.say) {
        return say(app);
    }
    let s = &mut app.sat;
    s.more.set(SOON);
    s.near = false;
    // the pass as it is in the list; its satellite's next one once it has set (none in the list yet: it stays as it is)
    let (cur, now) = (s.cur, s.sec);
    let here = |p: &&Pass| crate::sats::same(p, &cur) && p.los() + 30 >= now;
    if let Some(p) = s.list().iter().find(here).or_else(|| s.list().iter().find(|p| p.sat == cur.sat && p.los() > now && p.aos > cur.aos)).copied() {
        if !crate::sats::same(&p, &cur) {
            s.looked = 0;
        }
        s.cur = p;
    }
    let mut b = [0u8; REC_LEN];
    if app.sat.cur.dur == 0 || !app.store.sat_rec(app.sat.cur.sat, &mut b) {
        return;
    }
    let pr = app.sat_prefs(&b);
    let t = crate::sats::tp(&b, &pr);
    let s = &mut app.sat;
    let ([l, then, sun], v) = (&s.look, &mut s.seen);
    let (down, up) = ferrite_app::sat::corrected(&t, l, &pr);
    (v.down, v.up) = (down, if t.tx() { up } else { 0 });
    v.az = ((l.az + 0.5) as u32 % 360) as u16;
    v.el = l.el.max(0.0) as u8;
    v.mag = if s.decl == NO_DECL { v.az } else { look::magnetic(l.az, s.decl) };
    v.point = (l.az * (16.0 / 360.0) + 0.5) as u8 & 15;
    let mut d = then.az - l.az;
    d = if d > 180.0 { d - 360.0 } else if d < -180.0 { d + 360.0 } else { d };
    (v.rate, v.right) = ((d.abs() * 10.0 + 0.5) as u16, d > 0.0);
    v.sun = sun.el > 10.0;
    (v.across, v.above) = look::from_sun((l.az, l.el), (sun.az, sun.el));
    let n = crate::sats::name(&b);
    s.name = Buf::from(&n[..n.len().min(8)]);
    take(app, &t, &pr);
}

/// The list was written: the open pass, the alarm and the one satellite listed are where their numbers are now. (Ferrite's
/// sat_rebind, and its alarm's.)
///
/// - A number the list doesn't have, or two of it have (or 0): there is no pass, or no alarm, and that is said.
/// - But for a Write broken off, without the info at its end: the pass and the alarm wait for the next list, until the pass is over.
fn find(app: &mut App) {
    let (st, s) = (&app.store, &mut app.sat);
    let [cur, alarm, only] = [s.cur.sat, s.alarm.sat, s.only_list.wrapping_sub(1)].map(|k| s.ids.get(k as usize).map_or(0, |&n| n));
    (s.ids, s.ids_of) = ([0; 34], st.sats.ver);
    let (mut at, mut b) = (0, [0u8; REC_LEN]);
    while st.sat_step(&mut at, &mut b) {
        s.ids[(b[3] & 31) as usize] = crate::store::le32(&b, 4);
    }
    let ids = &mut s.ids;
    let mut place = |id: u32, wait: u8| {
        let mut at = (0..WAITS).filter(|&k| id != 0 && ids[k as usize] == id);
        match (at.next(), at.next()) {
            (Some(k), None) => k,
            _ if st.sats.short && wait != 0 => {
                ids[wait as usize] = id;
                wait
            }
            _ => u8::MAX,
        }
    };
    s.only_list = place(only, 0).wrapping_add(1);
    let mut gone = "";
    for (p, id, wait) in [(&mut s.cur, cur, WAITS), (&mut s.alarm, alarm, WAITS + 1)] {
        if p.dur == 0 {
            continue;
        }
        p.sat = place(id, wait);
        if p.sat == u8::MAX {
            *p = NO_PASS;
            gone = if wait > WAITS { "Alarm off" } else if s.on_pass { "Satellite gone" } else { gone };
        }
    }
    // what was found, or was being looked for, is of the places as they were
    (s.n, s.phase, s.scan.on, s.who, s.looked, s.track_of) = (0, Phase::Idle, false, 0, 0, (0, 0));
    app.full |= s.on_pass;
    if !gone.is_empty() {
        s.say = false;
        app.note(gone, if gone.len() < 10 { "its satellite is gone" } else { "not in the list now" });
    }
}

/// SAT-12: "SO-50 5 min", "62°, rises SW".
fn say(app: &mut App) {
    let p = app.sat.alarm;
    let mut b = [0u8; REC_LEN];
    app.store.sat_rec(p.sat, &mut b);
    let mut head = Buf::<20>::new();
    head.set(crate::sats::name(&b));
    let _ = uwrite!(head, " {} min", p.aos.saturating_sub(app.utc().unwrap_or(0)).div_ceil(60));
    let mut body = Buf::<28>::new();
    let _ = uwrite!(body, "{}\u{b0}, rises {}", p.max_el, look::point8(p.aos_az as f32 * 2.0));
    app.sat_say(head.as_bytes(), body.as_bytes());
}

/// SAT-8: the active slot on the downlink, its uplink as the split (0: none, which nothing transmits on), with the tone the next
/// key-up needs: the arming tone on a pass's first (SAT-10).
fn take(app: &mut App, t: &Transponder, pr: &Prefs) {
    let a = app.active as usize;
    if app.sat.own.is_none() {
        // slot C is APRS mode's while it is on
        if a == crate::msgs::C && app.msgs.own.is_some() {
            return;
        }
        crate::fm::stop(app);
        let own = *app.own_slot(a);
        app.zw.back[a] = None;
        crate::scan::leave(app, app.active);
        app.sat.own = Some((a as u8, app.mute >> a & 1 | (app.off >> a & 1) << 1, own));
        app.mute &= !(1 << a);
        app.off &= !(1 << a);
    }
    let s = &app.sat;
    let arm = t.arm != 0 && s.armed != s.cur.aos;
    let sl = &mut app.slots[a];
    if s.force || s.seen.down.abs_diff(sl.f) >= DOWN_STEP {
        sl.f = s.seen.down;
    }
    (sl.mode, sl.power, sl.tone, sl.rx_tone) = (0, pr.power, if arm { t.arm } else { t.tone }, 0);
    (sl.offset, sl.split, sl.reverse, sl.chan) = (s.seen.up as i32, true, false, None);
}