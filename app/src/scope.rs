//! The band scope: Ferrite's (manual chapter 21, SCOPE-1 to SCOPE-15; after nicFW's): a muted sweep of BK-A around a
//! centre, bars above the noise floor, the waterfall under them, a marker, listening to the marker or the strongest,
//! and a trigger line that listens or logs. Ferrite's logic and drawing (screens/scope.rs, ui/rt950/scope.rs) on the
//! RT-880's keys, which have no ◀▶ and no tuning knob:
//!
//! - ▲▼ move the marker (Ferrite's ◀▶); SIDE2 + ▲▼ move the centre a bar (its knob).
//! - 4 and 6 move the scale (its ▲▼: 6 the signals rise); 2 zooms in, 5 out, 9 autogain again (as Ferrite).
//! - SIDE1 listens at the marker, SIDE2 to the strongest (again: stop); * the listening mode; # centres on the
//!   strongest; 1 Bars, 3 Step; hold a digit for the trigger line (1-9, 0 off); 0, 7, 8 type a centre.
//! - MENU tunes the active slot's VFO to the marker; hold MENU, the scope's options; EXIT stops listening, then back.
//! - PTT transmits only while listening, on that frequency (SCOPE-12).
//!
//! Hold 1 on home opens it (SCOPE-1), or MENU 0 3 1 6.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Screen};
use ferrite_ui::assets::{DIG_17, UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// 0 3 1 1's bar counts (Ferrite's SCOPE_BAR_COUNTS).
pub const SCOPE_BAR_COUNTS: [u8; 4] = [30, 60, 120, 240];
/// SCOPE-3.1: the modes * steps through while listening: FM, NFM, AM, NAM.
pub const LISTEN_MODES: [u8; 4] = [0, 1, 2, 7];
/// SCOPE-8: autogain's span over the floor, manual gain's limits and steps (levels are dBm + 160, 0 blank).
const AUTO_SPAN: u8 = 56;
const LV_MIN: u8 = 10;
const LV_MAX: u8 = 200;
const GAIN_STEP: u8 = 5;
const MIN_SPAN: u8 = 10;
const START_FLOOR: u8 = 40;
/// SCOPE-10: a trigger listen that hears nothing within this sweeps again.
const TRIGGER_WAIT_MS: u32 = 2000;

// Ferrite's RT-950 layout (ui/rt950/scope.rs), the same 240 x 320 panel.
const TOP: i32 = 50;
const BASE_WF: i32 = 122;
const BOX_Y: i32 = 224;
const BOX_LV: i32 = 160;
const INFO_Y: i32 = 272;
const WF_ROW: i32 = 3;
const BASE: i32 = w::HINT_Y - 138;
/// The full graph's height: heights are counted on it (SCOPE-6.1).
const H: i32 = BASE - TOP;
const WF_Y: i32 = BASE_WF + 22;
const WF_ROWS: i32 = (BOX_Y - 2 - WF_Y) / WF_ROW;
static ZERO: [u8; SCOPE_BARS] = [0; SCOPE_BARS];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Scope {
    /// The marker's bar (the centre is n / 2).
    pub marker: u8,
    /// 0 sweeping; 1 the marker (SIDE1), 2 the strongest (SIDE2), 3 the trigger (SCOPE-10).
    pub listen: u8,
    /// The bar being listened to.
    pub at: u8,
    /// The last sweep's strongest bar (255 none), sweeps in a row over the trigger line, the last sweep counted, and
    /// a trigger listen's: heard its squelch open, since when.
    pub peak: u8,
    pub run: u8,
    pub seen: u8,
    pub heard: bool,
    pub since: u32,
    /// Manual gain's scale (lo 0: autogain) and the last sweep's floor (SCOPE-8); never saved.
    pub lo: u8,
    pub hi: u8,
    pub floor: u8,
    /// What listening receives (SCOPE-3.1).
    pub mode: u8,
}

impl Scope {
    pub(crate) const fn new() -> Self {
        Scope { marker: 0, listen: 0, at: 0, peak: 255, run: 0, seen: 0, heard: false, since: 0, lo: 0, hi: 0, floor: 0, mode: 0 }
    }

    fn sweeping(self) -> Self {
        Scope { listen: 0, at: 0, run: 0, heard: false, ..self }
    }

    /// The scale (SCOPE-8): manual gain's, or autogain's 56 dB over the floor.
    fn scale(self, floor: u8) -> (u8, u8) {
        if self.lo != 0 { (self.lo, self.hi) } else { (floor, floor.saturating_add(AUTO_SPAN)) }
    }

    /// Manual gain (SCOPE-8): `shift` moves both ends 5 dB, `zoom` 5 dB apart (+1) or together (-1).
    fn gain(self, shift: i32, zoom: i32) -> Self {
        let (lo, hi) = if self.lo != 0 {
            (self.lo, self.hi)
        } else {
            let f = if self.floor == 0 { START_FLOOR } else { self.floor };
            (f, f.saturating_add(AUTO_SPAN))
        };
        let (mut lo, mut hi, st) = (lo as i32, hi as i32, GAIN_STEP as i32);
        let span = (hi - lo).clamp(MIN_SPAN as i32, (LV_MAX - LV_MIN) as i32);
        lo = (lo + shift * st).clamp(LV_MIN as i32, LV_MAX as i32 - span);
        hi = lo + span;
        if zoom > 0 {
            (lo, hi) = ((lo - st).max(LV_MIN as i32), (hi + st).min(LV_MAX as i32));
        } else if zoom < 0 && hi - lo - 2 * st >= MIN_SPAN as i32 {
            (lo, hi) = (lo + st, hi - st);
        }
        Scope { lo: lo as u8, hi: hi as u8, ..self }
    }
}

/// Bars in a sweep (0 3 1 1).
pub(crate) fn bars_n(app: &App) -> usize {
    SCOPE_BAR_COUNTS[app.vals[Item::ScopeBars as usize] as usize % SCOPE_BAR_COUNTS.len()] as usize
}

/// The step between bars (0 3 1 2), 10 Hz.
pub(crate) fn step_of(app: &App) -> u32 {
    SCOPE_STEPS[app.vals[Item::ScopeStep as usize] as usize % SCOPE_STEPS.len()]
}

/// The frequency of bar i of n.
pub fn bar_freq(centre: Freq10, step: u32, n: usize, i: i32) -> Freq10 {
    (centre as i64 + (i - n as i32 / 2) as i64 * step as i64).max(0) as Freq10
}

/// The noise floor (the lowest level swept) and the strongest bar (SCOPE-4, SCOPE-8).
pub fn floor_peak(bars: &[u8]) -> (u8, Option<u8>) {
    let mut floor = 255;
    let mut pk: Option<u8> = None;
    for (i, &v) in bars.iter().enumerate() {
        if v == 0 {
            continue;
        }
        floor = floor.min(v);
        if pk.is_none_or(|p| bars[p as usize] < v) {
            pk = Some(i as u8);
        }
    }
    (if pk.is_some() { floor } else { 0 }, pk)
}

fn bar_h(v: u8, lo: u8, hi: u8) -> i32 {
    if v == 0 { 0 } else { (v.saturating_sub(lo) as i32 * H / (hi.saturating_sub(lo).max(1) as i32)).clamp(1, H) }
}

fn line_h(line: u8) -> i32 {
    line.min(9) as i32 * H / 10
}

fn graph_base(wf: bool) -> i32 {
    if wf { BASE_WF } else { BASE }
}

fn drawn_h(h: i32, gh: i32) -> i32 {
    if h <= 0 { 0 } else { (h * gh / H).max(1) }
}

/// The waterfall's colour for a level on the scale (SCOPE-6).
fn heat(v: u8, lo: u8, hi: u8) -> u16 {
    let k = if v == 0 { 0 } else { v.saturating_sub(lo) as i32 * 8 / hi.saturating_sub(lo).max(1) as i32 };
    match k {
        0 | 1 => rgb565(0x0F, 0x2A, 0x45),
        2 => rgb565(0x1A, 0x55, 0x80),
        3 | 4 => rgb565(0x2A, 0x9D, 0xA8),
        5 | 6 => rgb565(0x5C, 0xD0, 0x9A),
        _ => AMBER,
    }
}

/// "800k", "12.5k", "1.4M".
fn khz(f: u32, b: &mut Buf<40>) {
    if f >= 100_000 {
        let _ = uwrite!(b, "{}", f / 100_000);
        if f % 100_000 >= 10_000 {
            let _ = uwrite!(b, ".{}", f % 100_000 / 10_000);
        }
        b.push(b"M");
    } else {
        let _ = uwrite!(b, "{}", f / 100);
        let r = f % 100;
        if r != 0 {
            let _ = uwrite!(b, ".{}", if r % 10 == 0 { r / 10 } else { r });
        }
        b.push(b"k");
    }
}

/// SCOPE-15: "-120/-64 dBm", or "auto" before autogain has a sweep.
fn scale_text(lo: u8, hi: u8, manual: bool) -> Buf<16> {
    let mut b = Buf::new();
    if !manual && lo == 0 {
        b.push(b"auto");
    } else {
        let _ = uwrite!(b, "{}/{} dBm", lo as i16 - 160, hi as i16 - 160);
    }
    b
}

fn listen_mode(m: u8) -> u8 {
    if LISTEN_MODES.contains(&m) { m } else { 0 }
}

/// Hold 1 on home (SCOPE-1), MENU 0 3 1 6: the scope around the active slot's frequency.
pub(crate) fn open(app: &mut App) {
    let sl = app.slots[app.active as usize];
    app.scope_centre = sl.f;
    app.scope = Scope { marker: (bars_n(app) / 2) as u8, mode: listen_mode(sl.mode), ..Scope::new() };
    if app.scan.on {
        crate::scan::stop(app);
    }
    app.go(Screen::Scope);
}

/// What the radio side sweeps or listens to while the scope is up.
pub(crate) fn request(app: &App) -> Option<ScopeReq> {
    if app.cur().s != Screen::Scope && !(app.cur().s == Screen::Entry && app.entry_for == crate::entry::For::Scope) {
        return None;
    }
    let s = app.scope;
    let (n, step) = (bars_n(app), step_of(app));
    let listen = (s.listen != 0).then(|| (bar_freq(app.scope_centre, step, n, s.at as i32), s.mode));
    Some(ScopeReq { centre: app.scope_centre, step, n: n as u8, dwell: SCOPE_DWELL[app.vals[Item::ScopeDwell as usize] as usize % SCOPE_DWELL.len()], mode: s.mode, listen })
}

fn set(app: &mut App, s: Scope) {
    if s.listen != app.scope.listen {
        app.hints_dirty = true;
    }
    app.scope = s;
    app.part = true;
}

/// A new centre: listening stops, the marker back to the middle.
pub(crate) fn recentre(app: &mut App, f: Freq10) {
    app.scope_centre = f;
    let s = Scope { marker: (bars_n(app) / 2) as u8, peak: 255, ..app.scope.sweeping() };
    set(app, s);
    app.full = true;
}

/// 1 and 3 (SCOPE-3): the next Bars or Step, a popup naming it.
fn next_setting(app: &mut App, bars: bool) {
    let it = if bars { Item::ScopeBars } else { Item::ScopeStep };
    let v = app.vals[it as usize];
    app.put(it, if bars { (v + 1) % SCOPE_BAR_COUNTS.len() as u8 } else { crate::edit::next_of(&SCOPE_STEP_ORDER, v, 1) });
    let c = app.scope_centre;
    recentre(app, c);
    let mut b = Buf::<40>::new();
    if bars {
        let _ = uwrite!(b, "{}", bars_n(app));
    } else {
        khz(step_of(app), &mut b);
    }
    app.note_buf(if bars { "Bars" } else { "Step" }, b.as_bytes());
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let s = app.scope;
    let (n, step, centre) = (bars_n(app), step_of(app), app.scope_centre);
    let m = (s.marker as usize).min(n - 1);
    match ev {
        // SIDE2 + ▲▼: the centre a bar (Ferrite's knob)
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if app.side_down[1] => {
            app.side_used[1] = true;
            let d = if ev.key() == Key::Up { 1 } else { -1 };
            let c = bar_freq(centre, step, n, n as i32 / 2 + d);
            app.scope_centre = c;
            set(app, s.sweeping());
            app.full = true;
        }
        // ▲▼: the marker (Ferrite's ◀▶)
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => {
            let d = if ev.key() == Key::Up { 1 } else { -1 };
            set(app, Scope { marker: (m as i32 + d).clamp(0, n as i32 - 1) as u8, ..s });
        }
        // SCOPE-3: MENU (OK) tunes the active slot's VFO to the marker
        Ev::Short(Key::Menu) => {
            let f = bar_freq(centre, step, n, m as i32);
            if !in_range(app.active, f) {
                return app.note("Out of range", range_text(app.active));
            }
            if crate::chans::to_vfo(app, app.active, f) {
                app.home();
                app.note_buf("Tuned", w::freq3(f).as_bytes());
            }
        }
        Ev::Long(Key::Menu) => app.go(Screen::Group(31)),
        // the strongest to the centre
        Ev::Short(Key::Hash) if s.peak != 255 => {
            let c = bar_freq(centre, step, n, s.peak as i32);
            recentre(app, c);
        }
        // SIDE1: listen at the marker; SIDE2: to the strongest; again, stop
        Ev::Short(Key::Side1) | Ev::Short(Key::Side2) => {
            let which = if ev.key() == Key::Side1 { 1 } else { 2 };
            if which == 2 && app.side_used[1] {
                return;
            }
            if s.listen == which {
                set(app, s.sweeping());
            } else {
                let i = if which == 1 { Some(m as u8) } else { (s.peak != 255).then_some(s.peak) };
                if let Some(i) = i {
                    set(app, Scope { listen: which, at: i, run: 0, ..s });
                }
            }
        }
        // SCOPE-3.1: the listening mode
        Ev::Short(Key::Star) => {
            let k = LISTEN_MODES.iter().position(|&x| x == s.mode).map_or(0, |k| k + 1);
            let mode = LISTEN_MODES[k % LISTEN_MODES.len()];
            set(app, Scope { mode, ..s });
            app.note("Mode", mode_name(mode));
        }
        // the trigger line: 1 low to 9 high, 0 off
        Ev::Long(Key::Digit(d)) => {
            app.put(Item::ScopeLine, d);
            set(app, Scope { run: 0, ..s });
        }
        Ev::Short(Key::Digit(d @ (1 | 3))) => next_setting(app, d == 1),
        Ev::Short(Key::Digit(4)) => set(app, s.gain(1, 0)),
        Ev::Short(Key::Digit(6)) => set(app, s.gain(-1, 0)),
        Ev::Short(Key::Digit(d @ (2 | 5))) => set(app, s.gain(0, if d == 2 { -1 } else { 1 })),
        Ev::Short(Key::Digit(9)) => set(app, Scope { lo: 0, hi: 0, ..s }),
        // a centre typed
        Ev::Short(Key::Digit(d)) => {
            crate::entry::open(app, crate::entry::For::Scope, Some(d));
        }
        Ev::Short(Key::Exit) if s.listen != 0 => set(app, s.sweeping()),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// SCOPE-12: PTT transmits only while listening, on that frequency: the active slot's VFO there, then home and the
/// usual key-up (true). Not listening: a note (false).
pub(crate) fn ptt(app: &mut App) -> bool {
    let s = app.scope;
    if s.listen == 0 {
        app.note("Listen first", "SIDE1 at the marker");
        return false;
    }
    let f = bar_freq(app.scope_centre, step_of(app), bars_n(app), s.at as i32);
    if !in_range(app.active, f) {
        app.note("Out of range", range_text(app.active));
        return false;
    }
    let to = crate::chans::to_vfo(app, app.active, f);
    if to {
        app.slots[app.active as usize].mode = s.mode;
        app.home();
    }
    to
}

/// The trigger (SCOPE-10): three sweeps in a row with the strongest over the line listen to it (until its
/// squelch closes) or log it.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    let l = app.live.scope;
    let n = bars_n(app);
    if l.n as usize != n || l.centre != app.scope_centre {
        return;
    }
    let (floor, pk) = floor_peak(&l.bars[..n]);
    let mut s = Scope { peak: pk.unwrap_or(255), floor, ..app.scope };
    let (lo, hi) = s.scale(floor);
    if s.listen == 3 {
        if l.open {
            s.heard = true;
        } else if s.heard || app.now.wrapping_sub(s.since) > TRIGGER_WAIT_MS {
            s = s.sweeping();
        }
    } else if s.listen == 0 && l.sweeps != s.seen {
        s.seen = l.sweeps;
        let (trig, line) = (app.vals[Item::ScopeTrig as usize], app.vals[Item::ScopeLine as usize]);
        let over = pk.filter(|&p| line != 0 && bar_h(l.bars[p as usize], lo, hi) >= line_h(line));
        s.run = if over.is_some() { s.run.saturating_add(1) } else { 0 };
        if let (Some(p), 3) = (over.filter(|_| trig != 0), s.run) {
            let f = bar_freq(app.scope_centre, step_of(app), n, p as i32);
            if trig == 1 {
                s = Scope { listen: 3, at: p, heard: false, since: app.now, ..s };
            } else {
                app.note_buf("Over the line", w::freq3(f).as_bytes());
            }
        }
    }
    if s != app.scope {
        set(app, s);
    }
}

/// A region's content changed since drawn (Ferrite's dirty regions, by a hash of what it shows).
#[inline(never)]
pub(crate) fn dirty(app: &App, r: usize, h: u32) -> bool {
    let c = &app.scope_hash[r];
    if c.get() == h {
        false
    } else {
        c.set(h);
        true
    }
}

pub(crate) fn hash(parts: &[&[u8]]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for p in parts {
        for &b in p.iter() {
            h = (h ^ b as u32).wrapping_mul(0x0100_0193);
        }
        h = (h ^ 0xFF).wrapping_mul(0x0100_0193);
    }
    h | 1
}

/// Every region to be drawn again.
pub(crate) fn all_dirty(app: &App) {
    app.scope_hash.iter().for_each(|c| c.set(0));
}

/// A sweep's bars as drawn: here, and under home's Single + scope.
pub(crate) struct Graph<'a> {
    /// Its first region.
    pub r: usize,
    pub x: i32,
    pub top: i32,
    /// The rows over its top that are its own (the marker's place).
    pub over: i32,
    pub base: i32,
    pub bars: &'a [u8],
    pub bw: i32,
    pub lo: u8,
    pub hi: u8,
    /// The trigger line (0 none), the marker's bar (past the last: none), the one listened to.
    pub line: u8,
    pub marker: usize,
    pub heard: Option<i32>,
}

/// The bars, 40 px at a time (SCOPE-7): blank grey, the centre line blue, the marker amber, listened to green, over the
/// trigger line red, the line dashed red.
pub(crate) fn graph(app: &App, lcd: &mut AnyPanel<'_>, g: &Graph) {
    let (m, bw, gh, n) = (g.marker, g.bw, g.base - g.top, g.bars.len());
    let per = (40 / bw) as usize;
    let lh = line_h(g.line);
    let lh_px = drawn_h(lh, gh);
    for (k, r) in g.bars.chunks(per).enumerate() {
        let (a, b) = (k * per, k * per + r.len());
        let has_m = (a..b).contains(&m).then_some(m);
        let has_l = g.heard.filter(|&i| (a as i32..b as i32).contains(&i));
        let key = [g.lo, g.hi, g.line, has_m.map_or(255, |x| (x - a) as u8), has_l.map_or(255, |x| (x - a as i32) as u8), n as u8, gh as u8];
        if !dirty(app, g.r + k, hash(&[r, &key])) {
            continue;
        }
        let x0 = g.x + k as i32 * 40;
        canvas::banded(lcd, x0, g.top - g.over, r.len() as i32 * bw, gh + g.over, BG, |lcd| {
            for (k, &v) in r.iter().enumerate() {
                let i = a + k;
                let bx = x0 + k as i32 * bw;
                if v == 0 {
                    lcd.fill(bx, g.top, bw, gh, SURFACE); // SCOPE-5: where BK-A can't receive
                    continue;
                }
                if i == n / 2 {
                    lcd.fill(bx + bw / 2, g.top, 1, gh, BLUE);
                }
                let h = bar_h(v, g.lo, g.hi);
                let c = if i == m {
                    AMBER
                } else if has_l == Some(i as i32) {
                    GREEN
                } else if lh > 0 && h >= lh {
                    RED
                } else {
                    rgb565(0x4D, 0x80, 0xC0)
                };
                let dh = drawn_h(h, gh);
                lcd.fill(bx, g.base - dh, if bw >= 4 { bw - 1 } else { bw }, dh, c);
            }
            if let Some(i) = has_m {
                let cx = x0 + (i - a) as i32 * bw + bw / 2;
                lcd.tri((cx - 3).clamp(x0, x0 + 33), g.top - 8, 7, 1, AMBER);
            }
            if lh > 0 {
                let mut x = x0;
                while x < x0 + 40 {
                    lcd.fill(x, g.base - lh_px, 3, 1, RED);
                    x += 5;
                }
            }
        });
    }
}

/// Ferrite's drawing (ui/rt950/scope.rs render).
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    let s = app.scope;
    let step = step_of(app);
    let n = bars_n(app);
    let l = &app.live.scope;
    let fresh = l.n as usize == n && l.centre == app.scope_centre;
    let (centre, bars, sweeps, open) = if fresh { (l.centre, &l.bars, l.sweeps, l.open) } else { (app.scope_centre, &ZERO, 0, false) };
    let bw = (240 / n as i32).max(1);
    let (floor, pk) = floor_peak(&bars[..n]);
    let (lo, hi) = s.scale(floor);
    let line = app.vals[Item::ScopeLine as usize];
    let wf = app.vals[Item::ScopeWf as usize] == 1;
    let base = graph_base(wf);
    let manual = s.lo != 0;
    let sc = scale_text(lo, hi, manual);
    if dirty(app, 9, hash(&[sc.as_bytes(), &[manual as u8]])) {
        let st = w::st(&UI_12, if manual { AMBER } else { SUB }, BG, Align::Left);
        w::field(lcd, 8, 100, 21, 39, 34, sc.as_bytes(), &st);
    }
    if dirty(app, 1, hash(&[&centre.to_le_bytes(), &[n as u8, wf as u8], &step.to_le_bytes()])) {
        let fq = w::freq3(centre);
        let fw = text4_width(fq.as_bytes(), &UI_12B);
        w::field(lcd, 108, 120 - fw, 21, 39, 34, band(centre).as_bytes(), &w::st(&UI_12, SUB, BG, Align::Right));
        w::field(lcd, 232 - fw, fw, 21, 39, 34, fq.as_bytes(), &w::st(&UI_12B, TEXT, BG, Align::Left));
        lcd.fill(0, 40, 240, 1, LINE);
        let lo_f = w::freq3(bar_freq(centre, step, n, 0));
        let hi_f = w::freq3(bar_freq(centre, step, n, n as i32 - 1));
        lcd.fill(0, base, 240, 1, LINE);
        w::field(lcd, 8, 74, base + 2, base + 18, base + 14, lo_f.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
        w::field(lcd, 82, 76, base + 2, base + 18, base + 14, fq.as_bytes(), &w::st(&UI_12, BLUE, BG, Align::Center));
        w::field(lcd, 158, 74, base + 2, base + 18, base + 14, hi_f.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Right));
    }
    let m = (s.marker as usize).min(n - 1);
    let heard = (s.listen != 0).then_some(s.at as i32);
    graph(app, lcd, &Graph { r: 2, x: 0, top: TOP, over: 8, base, bars: &bars[..n], bw, lo, hi, line, marker: m, heard });
    // the waterfall (0 3 1 5): one row a sweep, wrapping, the next row's place dark (SCOPE-6)
    if wf && fresh && dirty(app, 10, hash(&[&[sweeps]])) {
        let row = (sweeps as i32) % WF_ROWS;
        let y = WF_Y + row * WF_ROW;
        for (i, &v) in bars[..n].iter().enumerate() {
            lcd.fill(i as i32 * bw, y, bw, WF_ROW, heat(v, lo, hi));
        }
        let next = WF_Y + ((row + 1) % WF_ROWS) * WF_ROW;
        lcd.fill(0, next, 240, WF_ROW, BG);
    }
    // the marker box: the marker (or what is being listened to) and its level; the strongest under it
    let (label, lab_c, f, lv): (&[u8], u16, Freq10, u8) = match s.listen {
        0 => (b"Marker", AMBER, bar_freq(centre, step, n, m as i32), bars[m]),
        _ => (b"Listen", GREEN, bar_freq(centre, step, n, s.at as i32), heard.filter(|&i| (0..n as i32).contains(&i)).map_or(0, |i| bars[i as usize])),
    };
    let mut st = Buf::<12>::new();
    if lv == 0 {
        st.push(b"-");
    } else {
        let _ = uwrite!(st, "{}", lv as i16 - 160);
    }
    st.push(b" dBm");
    let mut p = Buf::<40>::new();
    if s.listen != 0 {
        p.push(if open { b"Signal" as &[u8] } else { b"Quiet " });
        p.push(" \u{b7} PTT talks here".as_bytes());
    } else {
        p.push(b"Strongest ");
        match pk {
            Some(i) => p.push(w::freq3(bar_freq(centre, step, n, i as i32)).as_bytes()),
            None => p.push(b"none"),
        }
    }
    let line_changed = dirty(app, 12, hash(&[p.as_bytes()]));
    if dirty(app, 11, hash(&[label, &f.to_le_bytes(), st.as_bytes()])) {
        let y = BOX_Y;
        canvas::banded(lcd, 6, y, 228, 44, BG, |lcd| {
            lcd.fill_r(6, y, 228, 44, 3, SURFACE);
            lcd.frame_r(6, y, 228, 44, 3, lab_c);
            lcd.text4(15, y + 20, label, &UI_12, lab_c, SURFACE);
            w::freq(lcd, 66, BOX_LV, y + 21, f, &DIG_17, &DIG_17, TEXT, SUB, SURFACE);
            w::field(lcd, BOX_LV, 226 - BOX_LV, y + 4, y + 24, y + 20, st.as_bytes(), &w::st(&UI_12B, TEXT, SURFACE, Align::Right));
            w::field(lcd, 15, 211, y + 22, y + 39, y + 35, p.as_bytes(), &w::st(&UI_12, SUB, SURFACE, Align::Left));
        });
    } else if line_changed {
        w::field(lcd, 15, 211, BOX_Y + 22, BOX_Y + 39, BOX_Y + 35, p.as_bytes(), &w::st(&UI_12, SUB, SURFACE, Align::Left));
    }
    // bars, step, speed, trigger (SCOPE-2)
    let mut t = Buf::<40>::new();
    let dw = SCOPE_DWELL[app.vals[Item::ScopeDwell as usize] as usize % SCOPE_DWELL.len()];
    let _ = uwrite!(t, "{} bars \u{b7} ", n);
    khz(step, &mut t);
    let _ = uwrite!(t, " \u{b7} {}.{} ms", dw / 10, dw % 10);
    match app.vals[Item::ScopeTrig as usize] {
        1 => t.push(" \u{b7} Mon".as_bytes()),
        2 => t.push(" \u{b7} Log".as_bytes()),
        _ => {}
    }
    if dirty(app, 13, hash(&[t.as_bytes()])) {
        w::field(lcd, 8, 224, INFO_Y, INFO_Y + 17, INFO_Y + 13, t.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
    }
}
