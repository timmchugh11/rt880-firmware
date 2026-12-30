//! Satellite mode's screens (Ferrite's B22 to B24, its RT-950's drawing): the passes ([`list`]), a pass ([`pass`]), where to point
//! ([`point`]), the alarm's box and the satellite's options ([`opts`]), and the keys of all of them ([`key`]). Five pages that run
//! from RAM; they show what [`crate::satcalc`] left in [`crate::sats::Sats`] and work nothing out.
//!
//! Keys on the RT-880, which has no ◀▶ and no knob: the list ▲▼ a pass, MENU its page, # the alarm, * one satellite or all
//! (Ferrite's ▶); a pass ▲▼ the trim (its ◀▶), 1-5 the transponder, 0 the pointing page, # the alarm, hold 2 the uplink's
//! power; hold MENU the options.
use crate::digits::{DIG_26, DIG_46};
use crate::draw::{AnyPanel, Draw};
use crate::keys::{Ev, Key};
use crate::place::From;
use crate::sats::{same, tp, AGAIN, LEADS, LEFT};
use crate::scope::{all_dirty, dirty, hash};
use crate::{App, Screen};
use ferrite_app::settings::SAT_MIN_EL;
use ferrite_core::freq::Freq10;
use ferrite_core::sat::data::Prefs;
use ferrite_core::sat::fmath::{rad, sin_cos};
use ferrite_core::sat::look;
use ferrite_core::sat::pass::Pass;
use ferrite_core::sat::wire::{NO_DECL, REC_LEN};
use ferrite_ui::assets::{DIG_17, NAME_22};
use ferrite_ui::canvas::banded;
use ferrite_ui::font4::Font4;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::{Buf, Clock};
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const ROWS: usize = 11;
const ROW_Y: i32 = 58;
const ROW_H: i32 = 22;
const DEG: &str = "\u{b0}";
const DOT: &[u8] = " \u{b7} ".as_bytes();
const FAINT: u16 = rgb565(0x1F, 0x24, 0x2B);
/// The uplink's power as the options and the pass's page name it.
const POWER: [&str; 3] = ["Low", "Mid", "High"];

/// Local time of UTC seconds: "14:32", "2:32p" on the 12 h clock.
fn hhmm(app: &App, utc: u32, b: &mut Buf<48>) {
    let (m, z) = ferrite_app::gpsdata::local_clock(utc, app.set.tz);
    let _ = uwrite!(b, "{}", Clock(m, app.set.clock == 1 && !z));
}

/// Seconds as m:ss, an hour and more as 1h03.
fn left(b: &mut Buf<48>, s: u32) {
    if s >= 3600 {
        let m = s / 60;
        let _ = uwrite!(b, "{}h{}{}", m / 60, m % 60 / 10, m % 10);
    } else {
        crate::draw::mmss(b, s);
    }
}

/// "437.8042".
fn mhz(b: &mut Buf<48>, f: Freq10) {
    let (m, mut r) = (f / 100_000, f % 100_000 / 10);
    let mut d = [b'.'; 5];
    for c in d[1..].iter_mut().rev() {
        (*c, r) = (b'0' + (r % 10) as u8, r / 10);
    }
    let _ = uwrite!(b, "{}", m);
    b.push(&d);
}

/// A shift in 10 Hz as "+4.2k".
fn khz(b: &mut Buf<48>, d: i32) {
    let t = (d.abs() + 5) / 10;
    let _ = uwrite!(b, "{}{}.{}k", if d < 0 { "-" } else { "+" }, t / 10, t % 10);
}

fn tone(b: &mut Buf<48>, t: u16) {
    let _ = uwrite!(b, "{}.{}", t / 10, t % 10);
}

fn alarmed(app: &App, p: &Pass) -> bool {
    same(p, &app.sat.alarm)
}

/// Down or up, 12 px tall: a triangle and a stem.
fn arrow(lcd: &mut impl Panel, x: i32, y: i32, up: bool, c: u16) {
    lcd.tri(x, if up { y } else { y + 3 }, 11, !up as u8 as _, c);
    lcd.fill(x + 4, if up { y + 6 } else { y }, 3, 7, c);
}

// ---- The passes (B22) ----

/// Those listed: one satellite's, or all.
fn shown(app: &App) -> impl Iterator<Item = &Pass> + Clone {
    let one = app.sat.only_list;
    app.sat.list().iter().filter(move |p| one == 0 || p.sat + 1 == one)
}

#[inline(never)]
pub(crate) fn list(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    let (s, st) = (&app.sat, &app.store.sats);
    if d == Draw::Live && !app.live_dirty && s.more.get() == 0 || !st.found() {
        return;
    }
    s.more.set(0);
    // (by itself it is drawn a piece at a time, one with each pass of the main loop)
    let enough = || {
        s.more.set(LEFT);
        d == Draw::Live
    };
    let (now, busy, n) = (app.utc().unwrap_or(0), s.busy(), shown(app).count());
    let msg: Option<(&[u8], &[u8])> = match () {
        _ if st.held == 0 => Some((b"No satellites", b"Load them from Console")),
        _ if now == 0 => Some((b"No clock yet", b"Console sets it")),
        _ if app.place().is_none() => Some((b"No position", if app.gps.seen { b"Wait for a fix, or set 0 6 9" } else { b"Set the fixed one (0 6 9)" })),
        _ if n == 0 && busy => Some((b"Predicting...", b"")),
        _ if n == 0 => Some((b"No passes in 24 h", b"")),
        _ => None,
    };
    // the head: how far it is (SAT-6), and the oldest elements' age (SAT-9); with a receiver, where the passes are for
    let why = match app.place() {
        Some((_, From::Gps(_))) => " (GPS)",
        Some(_) if app.gps.seen => " (fixed)",
        _ => " in 24 h",
    };
    let mut b = [0u8; REC_LEN];
    let mut l = Buf::<48>::new();
    let one = s.only_list != 0 && app.store.sat_rec(s.only_list - 1, &mut b);
    if busy && now != 0 {
        let _ = uwrite!(l, "Predicting {} of {}...", s.done.max(1), st.held.count_ones());
    } else {
        if one {
            l.set(crate::sats::name(&b));
            l.push(DOT);
        }
        let _ = uwrite!(l, "{} passes{}", n, if one { "" } else { why });
    }
    let aged = now != 0 && st.held != 0 && !busy;
    if dirty(app, 1, hash(&[l.as_bytes(), &st.ver.to_le_bytes(), &(aged as u32 * now / 3600).to_le_bytes()])) {
        let mut r = Buf::<16>::new();
        let mut c = GREEN;
        if aged {
            let (mut at, mut age) = (0, 0);
            while app.store.sat_step(&mut at, &mut b) {
                let (lvl, days) = age_of(&b, now);
                age = age.max(days);
                c = if lvl == 2 || c == RED { RED } else if lvl == 1 { AMBER } else { c };
            }
            let _ = uwrite!(r, "Elements {} d", age);
        }
        let rw = w::field(lcd, 120, 112, 22, 40, 34, r.as_bytes(), &w::st(&BODY, c, BG, Align::Right));
        // a name beside the age that doesn't fit: the count alone, as each row names it
        if one && text4_width(l.as_bytes(), &BODY) > 218 - rw {
            l.clear();
            let _ = uwrite!(l, "{} passes", n);
        }
        w::field(lcd, 8, 218 - rw, 22, 40, 34, l.as_bytes(), &w::st(&BODY, SUB, BG, Align::Left));
        if enough() {
            return;
        }
    }
    if let Some((a, b)) = msg {
        if dirty(app, 15, hash(&[a, b])) {
            (2..15).for_each(|r| app.scope_hash[r].set(0));
            if d != Draw::Full {
                lcd.fill(0, 40, 240, 260, BG);
            }
            w::field(lcd, 8, 224, 130, 147, 143, a, &w::st(&BODY_B, SUB, BG, Align::Center));
            w::field(lcd, 8, 224, 152, 169, 165, b, &w::st(&BODY, DIM, BG, Align::Center));
        }
        return;
    }
    if dirty(app, 2, 1) {
        // (what is there goes as the rows come)
        lcd.fill(0, 40, 240, 17, BG);
        lcd.fill(w::CUE_X - 2, 57, 242 - w::CUE_X, 243, BG);
        for (t, x) in [("Satellite", 8), ("Rises", 124), ("Max", 172), ("Min", 208)] {
            lcd.text4_rows(x, 51, t.as_bytes(), &BODY, DIM, BG, 40, 56);
        }
        lcd.fill(0, 56, 240, 1, LINE);
        app.scope_hash[15].set(0);
        if enough() {
            return;
        }
    }
    let sel = shown(app).position(|p| same(p, &s.cur)).unwrap_or(0);
    let top = sel.saturating_sub(ROWS - 1);
    let mut it = shown(app).skip(top);
    for k in 0..ROWS {
        let (y, p) = (ROW_Y + k as i32 * ROW_H, it.next());
        let (sel, up) = (top + k == sel, p.is_some_and(|p| p.up(now)));
        let bell = p.is_some_and(|p| alarmed(app, p));
        // the rise, or UP; its length in minutes, or the time to its set
        let (mut t, mut m, mut el) = (Buf::<48>::new(), Buf::<48>::new(), Buf::<8>::new());
        let (mut who, mut low) = (0, false);
        if let Some(p) = p {
            if up {
                t.set(b"UP");
                left(&mut m, p.los() - now);
            } else {
                hhmm(app, p.aos, &mut t);
                let _ = uwrite!(m, "{}", (p.dur as u32 + 30) / 60);
            }
            let _ = uwrite!(el, "{}{}", p.max_el, DEG);
            (who, low) = (p.sat + 1, p.max_el < 10);
        }
        if !dirty(app, 3 + k, hash(&[t.as_bytes(), m.as_bytes(), el.as_bytes(), &[who, sel as u8, bell as u8, app.sat.alarm_lead]])) {
            continue;
        }
        let bg = if sel { FOCUS } else if up { rgb565(0x12, 0x32, 0x1D) } else { BG };
        let fg = if low { DIM } else { TEXT };
        let rw = w::CUE_X - 2;
        let there = who != 0 && app.store.sat_rec(who - 1, &mut b);
        banded(lcd, 0, y, rw, ROW_H, BG, |lcd| {
            lcd.fill(0, y, rw, ROW_H - 1, bg);
            lcd.fill(0, y + ROW_H - 1, rw, 1, rgb565(0x1B, 0x1F, 0x25));
            if !there {
                return;
            }
            if sel || up {
                lcd.fill(0, y, 3, ROW_H - 1, if up { GREEN } else { BLUE });
            }
            let b0 = y + 15;
            let bold = |c| w::st(&BODY_B, c, bg, Align::Left);
            w::field(lcd, 8, 88, y, y + ROW_H - 1, b0, crate::sats::name(&b), &bold(fg));
            if bell {
                lcd.fill_r(101, y + 5, 7, 7, 3, AMBER);
                lcd.fill(101, y + 9, 7, 3, AMBER);
                lcd.fill(100, y + 12, 9, 1, AMBER);
                lcd.fill(103, y + 13, 3, 2, AMBER);
                let mut lt = Buf::<8>::new();
                let _ = uwrite!(lt, "{}", app.sat.alarm_lead);
                lcd.text4(110, b0, lt.as_bytes(), &BODY, AMBER, bg);
            }
            lcd.text4(124, b0, t.as_bytes(), &BODY_B, if up { GREEN } else { fg }, bg);
            lcd.text4(172, b0, el.as_bytes(), &BODY_B, fg, bg);
            // (up, the time to its set is wider than the length's column)
            let (mx, al) = if up { (196, Align::Right) } else { (208, Align::Left) };
            w::field(lcd, mx, rw - mx, y, y + ROW_H - 1, b0, m.as_bytes(), &w::Style { align: al, ..bold(fg) });
        });
        app.scope_hash[14].set(0);
        if enough() {
            return;
        }
    }
    s.more.set(0);
    if dirty(app, 14, hash(&[&[top as u8, n as u8]])) {
        // (not scroll_cue: it takes 4 KB of stack more than a band)
        let h = ROWS as i32 * ROW_H;
        let cue = if n > ROWS { w::Cue::new(ROW_Y, h, top as u32, ROWS as u32, n as u32) } else { w::Cue::default() };
        banded(lcd, w::CUE_X, ROW_Y, 3, h, BG, |b| cue.draw(b));
    }
}

/// SAT-9: a record's elements: 1 amber (past 7 days, 3 for the ISS), 2 red (past 30); and their age in days.
fn age_of(b: &[u8; REC_LEN], now: u32) -> (u8, u32) {
    let d = now.saturating_sub(ferrite_core::sat::Y2000.wrapping_add(crate::store::le32(b, 24))) / 86_400;
    let iss = matches!(crate::store::le32(b, 4), 25_544 | ferrite_core::sat::Sat::ISS_SSTV);
    ((d > 30) as u8 + (d > if iss { 3 } else { 7 }) as u8, d)
}

// ---- A pass (B23) ----

/// The plot's middle, and the horizon's radius.
const PLOT: (i32, i32, i32) = (67, 86, 54);

/// A place in the sky on the plot.
#[inline(never)]
fn plot(az: u16, el: u16) -> (i32, i32) {
    let d = PLOT.2 as f32 * (90 - el.min(90)) as f32 / 90.0;
    let (s, c) = sin_cos(rad(az as f32));
    (PLOT.0 + (d * s) as i32, PLOT.1 - (d * c) as i32)
}

/// A circle's line.
fn ring(lcd: &mut impl Panel, (cx, cy): (i32, i32), r: i32, c: u16) {
    let half = |r: i32, y: i32| (0..r).rev().find(|x| x * x + y * y <= r * r).unwrap_or(0);
    for dy in -r..=r {
        let (xo, xi) = (half(r, dy), if dy.abs() < r - 1 { half(r - 1, dy) } else { -1 });
        lcd.fill(cx - xo, cy + dy, xo - xi, 1, c);
        lcd.fill(cx + xi + 1, cy + dy, xo - xi, 1, c);
    }
}

/// "m:ss" or "h:mm:ss" in digits, the colons two squares.
fn big_time(lcd: &mut impl Panel, x: i32, base: i32, s: u32, f: &'static Font4, c: u16) {
    let mut t = Buf::<16>::new();
    let two = |t: &mut Buf<16>, v: u32| t.push(&[b'0' + (v / 10) as u8, b'0' + (v % 10) as u8]);
    if s >= 3600 {
        let _ = uwrite!(t, "{}:", s / 3600);
        two(&mut t, s / 60 % 60);
    } else {
        let _ = uwrite!(t, "{}", s / 60);
    }
    t.push(b":");
    two(&mut t, s % 60);
    let (dot, a) = ((f.line_h as i32 / 11).max(2), f.ascent as i32);
    let mut cx = x;
    for (i, part) in t.as_bytes().split(|&b| b == b':').enumerate() {
        if i > 0 {
            lcd.fill(cx + dot / 2, base - a * 2 / 3, dot, dot, c);
            lcd.fill(cx + dot / 2, base - a / 5 - dot, dot, dot, c);
            cx += dot * 2;
        }
        cx += lcd.text4(cx, base, part, f, c, BG);
    }
}

#[inline(never)]
pub(crate) fn pass(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
        lcd.fill(0, 146, 240, 2, LINE);
    }
    let (s, p, v) = (&app.sat, &app.sat.cur, &app.sat.seen);
    s.more.set(0);
    let now = app.utc().unwrap_or(0);
    let mut b = [0u8; REC_LEN];
    if p.dur == 0 || now == 0 || !app.store.sat_rec(p.sat, &mut b) {
        if dirty(app, 15, 1) {
            lcd.fill(0, 24, 240, 276, BG);
            w::field(lcd, 8, 224, 130, 147, 143, b"Pass gone", &w::st(&BODY_B, SUB, BG, Align::Center));
            w::field(lcd, 8, 224, 152, 169, 165, b"EXIT for the list", &w::st(&BODY, DIM, BG, Align::Center));
        }
        return;
    }
    if s.looked == 0 || s.track_of != (p.sat + 1, p.aos) {
        return; // (worked out in a moment)
    }
    let (up, to) = (p.up(now), now.to_le_bytes());
    // SAT-7: the sky: rings at 0, 30 and 60 degrees, north up, the track dashed, what is flown solid
    if dirty(app, 1, hash(&[&p.aos.to_le_bytes(), &[p.sat], if up { &to } else { &[] }])) {
        let (cx, cy, r) = PLOT;
        banded(lcd, cx - r - 2, cy - r - 2, 2 * r + 5, 2 * r + 5, BG, |lcd| {
            ring(lcd, (cx, cy), r, LINE);
            ring(lcd, (cx, cy), r * 2 / 3, FAINT);
            ring(lcd, (cx, cy), r / 3, FAINT);
            lcd.fill(cx - r, cy, 2 * r + 1, 1, FAINT);
            lcd.fill(cx, cy - r, 1, 2 * r + 1, FAINT);
            lcd.text4(cx - 3, cy - r + 13, b"N", &BODY, SUB, BG);
            let at = |q: u16| plot(q & 511, q >> 9);
            for k in 1..s.track.len() {
                let ((ax, ay), (bx, by)) = (at(s.track[k - 1]), at(s.track[k]));
                if up && p.aos + p.dur as u32 * (k as u32 - 1) / 24 < now {
                    lcd.line(ax, ay, bx, by, GREEN);
                    lcd.line(ax + 1, ay, bx + 1, by, GREEN);
                } else if k % 2 == 1 {
                    lcd.line(ax, ay, bx, by, SUB);
                }
            }
            let ((x, y), c) = if up { (plot(v.az, v.el as u16), GREEN) } else { (at(s.track[0]), AMBER) };
            lcd.fill_r(x - 5, y - 5, 11, 11, 5, c);
        });
        if d == Draw::Live {
            return s.more.set(AGAIN);
        }
    }
    // the countdown, and where it is
    let mut li = [Buf::<48>::new(); 4];
    let top = p.aos + p.tmax as u32;
    let (head, secs, c): (&[u8], u32, u16) = if up {
        let _ = uwrite!(li[0], "Az {}{}", v.az, DEG);
        let _ = uwrite!(li[1], "El {}{}", v.el, DEG);
        let _ = uwrite!(li[2], "Max {}{} ", p.max_el, DEG);
        if now < top {
            li[2].push(b"in ");
            left(&mut li[2], top - now);
        } else {
            li[2].push(b"passed");
        }
        (b"Sets in", p.los() - now, GREEN)
    } else if now < p.aos {
        let _ = uwrite!(li[0], "Max {}{} ", p.max_el, DEG);
        hhmm(app, top, &mut li[0]);
        let _ = uwrite!(li[1], "{} min pass", (p.dur as u32 + 30) / 60);
        let _ = uwrite!(li[2], "rises {}", look::point8(p.aos_az as f32 * 2.0));
        (b"Rises in", p.aos - now, AMBER)
    } else {
        li[0].set(b"Pass over");
        (b"Set", 0, SUB)
    };
    // SAT-5: this clock gains a minute in four hours from where Console set it
    if s.own.is_none() {
        li[3].set(if app.aprs_on() { b"C is APRS mode's" } else { b"C is the pager's" });
    } else {
        let _ = uwrite!(li[3], "time \u{b1}{} min", 1 + app.clock_age() / 14_400);
    }
    if dirty(app, 2, hash(&[head, &secs.to_le_bytes()])) {
        banded(lcd, 128, 24, 112, 52, BG, |lcd| {
            lcd.text4(128, 38, head, &BODY, SUB, BG);
            if secs > 0 {
                big_time(lcd, 128, 70, secs, &DIG_26, c);
            }
        });
        if d == Draw::Live {
            return s.more.set(AGAIN);
        }
    }
    if dirty(app, 8, hash(&[li[0].as_bytes(), li[1].as_bytes(), li[2].as_bytes(), li[3].as_bytes()])) {
        banded(lcd, 128, 76, 112, 70, BG, |lcd| {
            for (i, l) in li.iter().enumerate() {
                let c = if i == 3 { AMBER } else if up && i < 2 { TEXT } else { SUB };
                lcd.text4(128, 92 + i as i32 * 17, l.as_bytes(), &BODY, c, BG);
            }
        });
    }
}

/// The lower half: the frequencies, the transponder, the pass as a line.
#[inline(never)]
pub(crate) fn foot(app: &App, lcd: &mut AnyPanel<'_>, _: Draw) {
    let (s, p, v) = (&app.sat, &app.sat.cur, &app.sat.seen);
    let now = app.utc().unwrap_or(0);
    let mut b = [0u8; REC_LEN];
    if p.dur == 0 || now == 0 || s.looked == 0 || s.track_of != (p.sat + 1, p.aos) || !app.store.sat_rec(p.sat, &mut b) {
        return;
    }
    let (up, pr) = (p.up(now), app.sat_prefs(&b));
    let t = tp(&b, &pr);
    let top = p.aos + p.tmax as u32;
    // the downlink, its shift, its meter; the uplink, its shift and tone
    let (mut f, mut sh) = (Buf::<48>::new(), Buf::<48>::new());
    mhz(&mut f, v.down);
    khz(&mut sh, v.down as i32 - t.down as i32 - pr.trim as i32);
    if dirty(app, 3, hash(&[f.as_bytes(), sh.as_bytes()])) {
        banded(lcd, 0, 149, 240, 34, BG, |lcd| {
            arrow(lcd, 8, 162, false, GREEN);
            let wd = lcd.text4(26, 178, f.as_bytes(), &DIG_26, FREQ, BG);
            lcd.text4(32 + wd, 176, sh.as_bytes(), &BODY, SUB, BG);
        });
    }
    let a = app.active as usize;
    let (su, open) = (((app.live.rssi[a] + 127) / 6).clamp(0, 9), app.live.rx[a]);
    if dirty(app, 4, hash(&[&[up as u8, open as u8, su as u8]])) {
        banded(lcd, 0, 183, 240, 10, BG, |lcd| {
            if up {
                for i in 0..7 {
                    lcd.fill_r(26 + i * 24, 184, 21, 7, 1, if i >= (su as i32 * 7 + 8) / 9 { LINE } else if open { GREEN } else { DIM });
                }
                lcd.text4_rows(200, 193, &[b'S', b'0' + su as u8], &BODY_B, TEXT, BG, 183, 193);
            }
        });
    }
    let (mut uf, mut us) = (Buf::<48>::new(), Buf::<48>::new());
    if v.up != 0 {
        mhz(&mut uf, v.up);
        khz(&mut us, v.up as i32 - t.up as i32);
        if t.tone != 0 {
            us.push(DOT);
            tone(&mut us, t.tone);
        }
    }
    if dirty(app, 5, hash(&[uf.as_bytes(), us.as_bytes()])) {
        banded(lcd, 0, 194, 240, 24, BG, |lcd| {
            if v.up == 0 {
                lcd.text4(26, 211, b"Receive only", &BODY, SUB, BG);
                return;
            }
            arrow(lcd, 8, 198, true, BLUE);
            let wd = lcd.text4(26, 213, uf.as_bytes(), &DIG_17, TEXT, BG);
            lcd.text4(32 + wd, 212, us.as_bytes(), &BODY, SUB, BG);
        });
    }
    // the transponder, its arming tone or the trim, half duplex, the power, the elements' age (SAT-9 to SAT-11)
    let mut i = Buf::<48>::from(t.kind.name().as_bytes());
    if t.arm != 0 && !up {
        i.push(DOT);
        i.push(b"arms with ");
        tone(&mut i, t.arm);
        i.push(b" first");
    } else if pr.trim != 0 {
        i.push(DOT);
        i.push(b"trim ");
        khz(&mut i, pr.trim as i32);
    }
    let (lvl, days) = age_of(&b, now);
    if dirty(app, 6, hash(&[i.as_bytes(), &[lvl, pr.power], &days.to_le_bytes()])) {
        banded(lcd, 0, 219, 240, 18, BG, |lcd| {
            let mut a = Buf::<8>::new();
            let _ = uwrite!(a, "{} d", days);
            let aw = w::field(lcd, 180, 52, 219, 237, 232, a.as_bytes(), &w::st(&BODY, [DIM, AMBER, RED][lvl as usize], BG, Align::Right));
            let mut x = 14 + lcd.text4(8, 232, i.as_bytes(), &BODY, SUB, BG);
            // (half duplex is all there is here: the first to go when the line is full)
            if x + 24 + aw <= 232 {
                x += 10 + lcd.text4(x, 232, b"HD", &BODY_B, TEXT, BG);
            }
            let pw = POWER[pr.power as usize % 3].as_bytes();
            if x + 12 + text4_width(pw, &BODY) + 8 + aw <= 232 {
                x += 4 + lcd.text4(x, 232, b"2", &BODY_B, TEXT, BG);
                lcd.text4(x, 232, pw, &BODY, SUB, BG);
            }
        });
    }
    // SAT-16: the pass as a line, now on it; the satellite's next one under it
    let gone = (now.saturating_sub(p.aos) * 216 / p.dur as u32).min(216) as i32;
    let mut tx = [Buf::<48>::new(); 4];
    hhmm(app, p.aos, &mut tx[0]);
    hhmm(app, top, &mut tx[1]);
    let _ = uwrite!(tx[1], " {}{}", p.max_el, DEG);
    hhmm(app, p.los(), &mut tx[2]);
    if let Some(q) = s.list().iter().find(|q| q.sat == p.sat && q.aos > p.los()) {
        tx[3].push(b"Next pass ");
        hhmm(app, q.aos, &mut tx[3]);
        let _ = uwrite!(tx[3], ", {}{} high", q.max_el, DEG);
    }
    if dirty(app, 7, hash(&[&[gone as u8, up as u8], tx[0].as_bytes(), tx[1].as_bytes(), tx[2].as_bytes(), tx[3].as_bytes()])) {
        let c = if up { GREEN } else { AMBER };
        banded(lcd, 0, 244, 240, 54, BG, |lcd| {
            lcd.fill_r(12, 251, 216, 3, 1, LINE);
            lcd.fill_r(12, 251, gone, 3, 1, c);
            lcd.fill(12 + 216 * p.tmax as i32 / p.dur as i32, 246, 2, 13, SUB);
            lcd.fill_r(6 + gone, 246, 13, 13, 6, c);
            for (t, x, w, al) in [(&tx[0], 8, 60, Align::Left), (&tx[1], 70, 100, Align::Center), (&tx[2], 170, 62, Align::Right)] {
                w::field(lcd, x, w, 262, 278, 274, t.as_bytes(), &w::st(&BODY, SUB, BG, al));
            }
            lcd.text4(8, 292, tx[3].as_bytes(), &BODY, c, BG);
        });
    }
}

// ---- Where to point (B24, SAT-17 to SAT-19) ----

#[inline(never)]
pub(crate) fn point(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    let (p, v) = (&app.sat.cur, &app.sat.seen);
    let now = app.utc().unwrap_or(0);
    if app.sat.looked == 0 || p.dur == 0 {
        return;
    }
    let block = |lcd: &mut AnyPanel<'_>, r: usize, y: i32, label: &[u8], deg: u16, side: &[u8], under: &[u8]| {
        if !dirty(app, r, hash(&[&deg.to_le_bytes(), under])) {
            return;
        }
        banded(lcd, 0, y, 240, 84, BG, |lcd| {
            lcd.text4(16, y + 16, label, &BODY, SUB, BG);
            let mut b = Buf::<8>::new();
            let _ = uwrite!(b, "{}", deg);
            let wd = lcd.text4(14, y + 66, b.as_bytes(), &DIG_46, TEXT, BG);
            // the degree sign: a small ring
            lcd.fill_r(15 + wd, y + 23, 11, 11, 5, TEXT);
            lcd.fill_r(17 + wd, y + 25, 7, 7, 3, BG);
            lcd.text4(34 + wd, y + 64, side, &NAME_22, SUB, BG);
            lcd.text4(16, y + 82, under, &BODY, GREEN, BG);
        });
    };
    let mut mv = Buf::<48>::new();
    if now < p.aos {
        mv.set(b"where it rises");
    } else {
        mv.push(b"moving ");
        mv.push(if v.right { b"right" } else { b"left" });
        if v.rate >= 5 {
            let _ = uwrite!(mv, ", {}.{}{} a second", v.rate / 10, v.rate % 10, DEG);
        }
    }
    block(lcd, 1, 24, "Azimuth \u{b7} point to".as_bytes(), v.az, look::point16(v.point as f32 * 22.5).as_bytes(), mv.as_bytes());
    mv.clear();
    let top = p.aos + p.tmax as u32;
    if now < top {
        let _ = uwrite!(mv, "rising \u{b7} max {}{} in ", p.max_el, DEG);
        left(&mut mv, top - now.max(p.aos));
    } else {
        mv.set(b"falling");
    }
    block(lcd, 2, 112, "Elevation \u{b7} tilt up".as_bytes(), v.el as u16, b"", mv.as_bytes());
    // the bearing on a compass; from the sun, while it is over 10 degrees
    let mut c = [Buf::<48>::new(); 4];
    let _ = uwrite!(c[0], "{}{}", v.mag, DEG);
    let dc = app.sat.decl;
    if dc == NO_DECL {
        c[1].set(b"true bearing");
    } else {
        let _ = uwrite!(c[1], "magnetic {}{}{}", (dc.unsigned_abs() + 5) / 10, DEG, if dc < 0 { "W" } else { "E" });
    }
    if v.sun {
        let _ = uwrite!(c[2], "{}{} {}", v.across.unsigned_abs(), DEG, if v.across < 0 { "left" } else { "right" });
        let _ = uwrite!(c[3], "{}{} {} it", v.above.unsigned_abs(), DEG, if v.above < 0 { "below" } else { "above" });
    } else {
        c[2].set(b"-");
        c[3].set(b"sun too low");
    }
    if dirty(app, 3, hash(&[c[0].as_bytes(), c[1].as_bytes(), c[2].as_bytes(), c[3].as_bytes()])) {
        banded(lcd, 0, 200, 240, 62, BG, |lcd| {
            for (i, h) in ["On a compass", "From the sun"].iter().enumerate() {
                let x = 8 + i as i32 * 114;
                lcd.frame_r(x, 202, 110, 56, 4, LINE);
                lcd.text4(x + 6, 217, h.as_bytes(), &BODY, SUB, BG);
                lcd.text4(x + 6, 237, c[2 * i].as_bytes(), &TITLE, if i == 0 { TEXT } else { AMBER }, BG);
                w::field(lcd, x + 6, 100, 241, 255, 252, c[2 * i + 1].as_bytes(), &w::st(&BODY, SUB, BG, Align::Left));
            }
        });
    }
    let (mut f, mut r) = (Buf::<48>::new(), Buf::<48>::new());
    mhz(&mut f, v.down);
    let up = p.up(now);
    if now < p.los() {
        r.set(if up { b"sets " } else { b"rises " });
        left(&mut r, if up { p.los() - now } else { p.aos - now });
    }
    if dirty(app, 4, hash(&[f.as_bytes(), r.as_bytes()])) {
        banded(lcd, 0, 266, 240, 32, BG, |lcd| {
            lcd.fill(0, 266, 240, 2, LINE);
            arrow(lcd, 14, 276, false, GREEN);
            lcd.text4(30, 289, f.as_bytes(), &TITLE, TEXT, BG);
            w::field(lcd, 128, 100, 272, 296, 289, r.as_bytes(), &w::st(&TITLE, if up { GREEN } else { AMBER }, BG, Align::Right));
        });
    }
}

// ---- The options (SAT-22) and the alarm's box (SAT-12) ----

/// The rows, and what the help box says: a satellite's choices, the last for all of them.
const OPTS: [(&str, &str); 6] = [
    ("Doppler", "Both sides, or the 70 cm side only"),
    ("Uplink power", "Low to start: a Yagi needs little"),
    ("Duplex", "Half only: one receiver, off while you talk"),
    ("Transponder", "Which mode PTT and the page use"),
    ("Trim", "Downlink fine tune; MENU sets it to 0"),
    ("Lowest pass", "Every satellite: passes peaking lower aren't listed"),
];

#[inline(never)]
pub(crate) fn opts(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let sel = app.cur().sel as usize;
    if app.cur().s == Screen::SatAlarm {
        let (x, y, wd) = (40, 84, 160);
        return banded(lcd, x, y, wd, 150, BG, |lcd| {
            lcd.fill_r(x, y, wd, 150, 6, SURFACE);
            lcd.frame_r(x, y, wd, 150, 6, LINE);
            lcd.text4_rows(x + 7, y + 20, b"Alarm before it rises", &BODY_B, TEXT, SURFACE, y + 4, y + 24);
            for (i, &m) in LEADS.iter().enumerate() {
                let (ry, on) = (y + 28 + i as i32 * 23, i == sel);
                let bg = if on { FOCUS } else { SURFACE };
                lcd.fill(x + 6, ry, wd - 12, 21, bg);
                if on {
                    lcd.fill(x + 6, ry, 3, 21, BLUE);
                }
                let mut t = Buf::<16>::from(b"Off");
                if m != 0 {
                    t.clear();
                    let _ = uwrite!(t, "{} min", m);
                }
                lcd.text4(x + 16, ry + 15, t.as_bytes(), &BODY_B, if on { TEXT } else { SUB }, bg);
            }
        });
    }
    let mut b = [0u8; REC_LEN];
    if !app.store.sat_rec(app.sat.cur.sat, &mut b) {
        return;
    }
    let pr = app.sat_prefs(&b);
    for (i, (name, _)) in OPTS.iter().enumerate() {
        let mut v = Buf::<48>::new();
        match i {
            0 => v.set(if pr.uhf_only { b"70 cm only" } else { b"Both sides" }),
            1 => v.set(POWER[pr.power as usize % 3].as_bytes()),
            2 => v.set(b"Half"),
            3 => {
                let _ = uwrite!(v, "{} {}", pr.tp + 1, tp(&b, &pr).kind.name());
            }
            4 => {
                khz(&mut v, pr.trim as i32);
                v.push(b"Hz");
            }
            _ => {
                let _ = uwrite!(v, "{}{}", SAT_MIN_EL[app.set.sat_min_el as usize % SAT_MIN_EL.len()], DEG);
            }
        }
        w::list_row(lcd, 23 + 25 * i as i32, 25, &w::Row { num: Some(i as u8 + 1), name: name.as_bytes(), value: v.as_bytes(), dot: false, selected: i == sel, grey: i == 2 }, w::Cue::default(), true);
    }
    let mut path = Buf::<24>::from(crate::sats::name(&b));
    path.push(b" MENU");
    w::help_box(lcd, 179, 46, OPTS[sel % OPTS.len()].1.as_bytes(), path.as_bytes());
}

// ---- The keys ----

/// A choice of the open satellite's: used at once, written in a moment.
fn choose(app: &mut App, b: &[u8; REC_LEN], pr: Prefs) {
    if pr != app.sat_prefs(b) {
        app.sat.choice = Some((crate::store::le32(b, 4), pr, app.now));
        app.sat.looked = 0;
        app.part = true;
    }
}

/// The one selected, by where it is in the list.
fn pick(app: &mut App, k: usize) {
    let p = shown(app).nth(k).copied();
    if let Some(p) = p {
        app.sat.cur = p;
    }
}

fn swap(app: &mut App, s: Screen) {
    let k = app.depth - 1;
    app.nav[k].s = s;
    app.full = true;
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    use Key::*;
    let (s, sel) = (app.cur().s, app.cur().sel);
    let nav = app.depth - 1;
    let k = match ev {
        Ev::Short(k) | Ev::Long(k) => k,
        Ev::Repeat(k @ (Up | Down)) => k,
        _ => return,
    };
    let long = matches!(ev, Ev::Long(_));
    if long && k == Exit {
        return app.home();
    }
    let there = shown(app).any(|p| same(p, &app.sat.cur)) || matches!(s, Screen::SatPass | Screen::SatPoint) && app.sat.cur.dur != 0;
    let mut b = [0u8; REC_LEN];
    let rec = app.store.sat_rec(app.sat.cur.sat, &mut b);
    let mut pr = app.sat_prefs(&b);
    match s {
        Screen::SatAlarm => {
            match k {
                Up => app.nav[nav].sel = sel.saturating_sub(1),
                Down => app.nav[nav].sel = (sel + 1).min(LEADS.len() as u16 - 1),
                Digit(d @ 1..=5) => app.nav[nav].sel = d as u16 - 1,
                Menu => {
                    let l = &mut app.sat;
                    l.lead = sel as u8;
                    (l.alarm_lead, l.fired, l.alarm) = (LEADS[sel as usize % LEADS.len()], false, l.cur);
                    if l.alarm_lead == 0 {
                        l.alarm.dur = 0;
                    }
                    app.back();
                }
                Exit | Hash => app.back(),
                _ => {}
            }
            app.part = true;
        }
        Screen::SatOpts => {
            app.hints_dirty = true;
            let n = OPTS.len() as u16;
            match k {
                Up => app.nav[nav].sel = (sel + n - 1) % n,
                Down => app.nav[nav].sel = (sel + 1) % n,
                Digit(d @ 1..=6) => app.nav[nav].sel = d as u16 - 1,
                Exit => return app.back(),
                Menu => match sel {
                    0 => pr.uhf_only = !pr.uhf_only,
                    1 => pr.power = (pr.power + 1) % 3,
                    2 => app.note("Half duplex", "one receiver here"),
                    3 => pr.tp = if pr.tp + 1 < b[2] { pr.tp + 1 } else { 0 },
                    4 => pr.trim = 0,
                    _ => {
                        app.set.sat_min_el = (app.set.sat_min_el + 1) % SAT_MIN_EL.len() as u8;
                        app.dirty = true;
                    }
                },
                _ => {}
            }
            app.part = true;
            choose(app, &b, pr);
        }
        _ if k == Menu && long && there && rec => app.go(Screen::SatOpts),
        _ if k == Hash && there => {
            // on its own lead when it has the alarm, else the last one chosen; over the page as it is
            let own = LEADS.iter().position(|&m| m == app.sat.alarm_lead).filter(|_| alarmed(app, &app.sat.cur));
            let lead = own.map_or(app.sat.lead as u16, |i| i as u16);
            app.go(Screen::SatAlarm);
            app.nav[nav + 1].sel = lead;
            (app.full, app.part, app.hints_dirty) = (false, true, true);
        }
        Screen::Sats => {
            let row = shown(app).position(|p| same(p, &app.sat.cur)).unwrap_or(0);
            match k {
                Up if row > 0 => pick(app, row - 1),
                Down => pick(app, row + 1),
                Menu if there => {
                    app.sat.looked = 0;
                    return app.go(Screen::SatPass);
                }
                Star | Exit => {
                    // from all, the selected pass's satellite; then the next one, and past the last all again
                    let (one, held) = (app.sat.only_list, app.store.sats.held);
                    if k == Exit && one == 0 {
                        return app.back();
                    }
                    app.sat.only_list = match one {
                        _ if k == Exit => 0,
                        0 if there => app.sat.cur.sat + 1,
                        0 => 0,
                        _ => (one..32).find(|i| held & 1 << i != 0).map_or(0, |i| i + 1),
                    };
                    if !shown(app).any(|p| same(p, &app.sat.cur)) {
                        pick(app, 0);
                    }
                    app.hints_dirty = true;
                }
                _ => {}
            }
            app.part = true;
        }
        _ => {
            match k {
                Digit(2) if long => {
                    pr.power = (pr.power + 1) % 3;
                    app.pop("Uplink power", POWER[pr.power as usize % 3]);
                }
                Up | Down => pr.trim = (pr.trim + if k == Up { 10 } else { -10 }).clamp(-500, 500),
                Digit(d @ 1..=5) if d <= b[2] => pr.tp = d - 1,
                Digit(0) => swap(app, if s == Screen::SatPoint { Screen::SatPass } else { Screen::SatPoint }),
                Star => app.note("Half duplex", "one receiver here"),
                Exit => return app.back(),
                _ => {}
            }
            if rec {
                choose(app, &b, pr);
            }
        }
    }
}
