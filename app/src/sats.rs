//! Satellite mode (MENU 0 3 6; Ferrite's manual chapter 28a, SAT-1 to SAT-24): what it keeps, and what is done outside its
//! pages: when to predict, the alarm, the active slot while a pass is open. The orbits are [`crate::satcalc`]'s, the screens
//! [`crate::satui`]'s, the flash [`crate::satstore`]'s: all of them run from RAM (overlay.rs).
//!
//! **One receiver, half duplex** (Ferrite's RT-950 has two chips and hears its own downlink): while a pass is open the active
//! slot is the satellite's downlink, moved with Doppler, its uplink worked out as a split; closed, the slot is as it was. The
//! list leaves the receiver alone. PTT keys the slot by the same checks as any other ([`crate::tx::refusal_for`]), and the
//! uplink is off until it has been tried ([SAT_TX_ENABLED]). Nothing is retuned while keyed: a key-up goes out on the
//! frequency worked out before it.
//!
//! **Which satellite it is** goes by its catalogue number ([`follow`]): passes name one by its place in the list, and Console's
//! Write is a new list, where another may have that place.
//!
//! **The time** is the radio's clock, which Console sets: with none there are no passes. The position is App::place's.
use crate::model::*;
use crate::overlay::Work;
use crate::store::le32;
use crate::{App, Cmd, Note, Screen};
use ferrite_app::data::Pos;
use ferrite_app::settings::SAT_MIN_EL;
use ferrite_core::sat::data::Prefs;
use ferrite_core::sat::look::{Look, Tracker};
use ferrite_core::sat::pass::{Pass, BACK_S, MAX, SPAN_S};
use ferrite_core::sat::wire::REC_LEN;
use ferrite_core::sat::{Kind, Sat, Transponder};
use ferrite_ui::text::Buf;

/// SAT-12: the alarm's lead times in minutes, and Off; 5 minutes to start.
pub(crate) const LEADS: [u8; 5] = [1, 2, 5, 10, 0];
/// How long the alarm's toast stays: MENU on it opens the pass.
pub(crate) const TOAST_MS: u32 = 8_000;
/// SAT-24: the screen stays lit this long before a rise and after a set (s).
const AWAKE_S: u32 = 300;
/// SAT-6: a move that counts as a new position (10 km, here in 1e-7 degree), and a clock change (s).
const MOVED: u32 = 899_544;
const JUMP_S: u32 = 60;
/// SAT-10: how long a key-up has to be for its arming tone to count.
const ARM_MS: u32 = 2_000;
/// A satellite's choices are written this long after the last change.
const KEEP_MS: u32 = 2_000;

/// How far the prediction is: none asked for, each satellite's first rise, their passes, all of them there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    First,
    Full,
    Done,
}

/// The scan of one satellite, as Ferrite's (pass.rs).
pub(crate) struct Scan {
    pub on: bool,
    pub sat: u8,
    /// Its first look ahead only, to its first rise.
    pub probe: bool,
    pub t: u32,
    pub prev: f32,
    pub prev_t: u32,
    /// A pass under way: its rise (0: none) and azimuth, the best coarse sample.
    pub aos: u32,
    pub aos_az: f32,
    pub best_t: u32,
    pub best: f32,
}

/// Where the open pass's satellite is, once a second ([`crate::satcalc`]); before the rise, where and when it rises.
pub(crate) struct Seen {
    /// Azimuth and elevation in degrees, the bearing on a compass, the azimuth's movement in 0.1 degree a second.
    pub az: u16,
    pub el: u8,
    pub mag: u16,
    pub rate: u16,
    pub right: bool,
    /// The azimuth's compass point, of 16.
    pub point: u8,
    /// The transponder's frequencies as corrected then, the uplink 0 with none.
    pub down: Freq10,
    pub up: Freq10,
    /// From the sun: across (right of it positive) and up; and whether it is high enough to point by.
    pub sun: bool,
    pub across: i16,
    pub above: i16,
}

pub(crate) struct Sats {
    // ---- the prediction ----
    /// The passes found, soonest first.
    pub passes: [Pass; MAX],
    pub n: u8,
    pub phase: Phase,
    /// Per satellite, the coarse sample before its first rise.
    pub start: [u32; 32],
    /// The next place to look at first; the satellites whose passes were begun, in the order of `last`: the start and place of
    /// the latest.
    pub probed: u8,
    pub done: u8,
    pub last: (u32, u8),
    pub scan: Scan,
    /// From when, how far, and the one satellite, plus 1, looked at for an alarm (0: all).
    pub from: u32,
    pub span: u32,
    pub only: u8,
    /// The least highest point listed, in degrees.
    pub min_el: u8,
    /// Start again; the alarm's words are due.
    pub redo: bool,
    pub say: bool,
    /// The page isn't there: nothing more until the screen is opened again.
    stop: bool,
    /// One satellite's constants, and whose (plus 1; 0 nobody's).
    pub who: u8,
    pub trk: Option<Tracker>,
    /// Where the sun was when they were made.
    pub sun: [f32; 3],
    // ---- what it was made for ----
    pub pos: Option<Pos>,
    ver: u16,
    /// The second it is.
    pub sec: u32,
    open: bool,
    // ---- the screens ----
    /// The one satellite listed, plus 1 (0: all), and the selected or open pass.
    pub only_list: u8,
    pub cur: Pass,
    /// Its satellite's name, for the status bar.
    pub name: Buf<8>,
    /// The catalogue number at each place of the list, as of its version `ids_of`; then those of the open pass and of the alarm
    /// while the list is without them ([`WAITS`]).
    pub ids: [u32; 34],
    pub ids_of: u16,
    // ---- the pass open ----
    pub on_pass: bool,
    /// The second [`Sats::seen`] is for; 0: to be worked out now.
    pub looked: u32,
    /// The downlink is tuned whatever it moved; and the place is known, the frequencies not yet.
    pub force: bool,
    pub near: bool,
    /// What is to be drawn: [`SOON`] with the main loop's next pass, [`LEFT`] and [`AGAIN`] the rest of what was begun; and for how many
    /// passes the calculation has waited for it.
    pub more: core::cell::Cell<u8>,
    waits: u8,
    pub seen: Seen,
    /// Where it is then and a second later, and the sun.
    pub look: [Look; 3],
    /// Its track over the sky, a point each 24th of it (azimuth, 9 bits, and elevation), and the pass it is of.
    pub track: [u16; 25],
    pub track_of: (u8, u32),
    /// The active slot as it was: which, its mute and off, itself.
    pub own: Option<(u8, u8, Slot)>,
    /// The rise of the pass whose arming tone has gone out.
    pub armed: u32,
    /// Choices not written yet: the satellite's number, them, when.
    pub choice: Option<(u32, Prefs, u32)>,
    pub decl: i16,
    // ---- the alarm ----
    /// Its pass (`dur` 0: none), its lead in minutes, said already; the lead chosen last; when its toast came.
    pub alarm: Pass,
    pub alarm_lead: u8,
    pub fired: bool,
    pub lead: u8,
    pub toast_at: Option<u32>,
    /// SAT-24: the screen stays lit until this second.
    awake: u32,
    /// The tests' and the simulator's: as if the uplink had been tried.
    #[cfg(not(target_os = "none"))]
    pub tx_test: bool,
}

pub(crate) const SOON: u8 = 1;
pub(crate) const LEFT: u8 = 2;
pub(crate) const AGAIN: u8 = 3;
/// From this place on a pass is of a satellite that isn't in the list just now: [`follow`].
pub(crate) const WAITS: u8 = 32;
pub(crate) const NO_PASS: Pass = Pass { aos: 0, dur: 0, tmax: 0, sat: u8::MAX, max_el: 0, aos_az: 0, los_az: 0 };

impl Sats {
    pub const fn new() -> Self {
        Sats {
            passes: [Pass { sat: 0, ..NO_PASS }; MAX],
            n: 0,
            phase: Phase::Idle,
            start: [0; 32],
            probed: 0,
            done: 0,
            last: (0, 0),
            scan: Scan { on: false, sat: 0, probe: false, t: 0, prev: 0.0, prev_t: 0, aos: 0, aos_az: 0.0, best_t: 0, best: 0.0 },
            from: 0,
            span: 0,
            only: 0,
            min_el: 0,
            redo: false,
            say: false,
            stop: false,
            who: 0,
            trk: None,
            sun: [0.0; 3],
            pos: None,
            ver: 0,
            sec: 0,
            open: false,
            only_list: 0,
            cur: NO_PASS,
            name: Buf::new(),
            ids: [0; 34],
            ids_of: 0,
            on_pass: false,
            looked: 0,
            force: false,
            near: false,
            more: core::cell::Cell::new(0),
            waits: 0,
            seen: Seen { az: 0, el: 0, mag: 0, rate: 0, right: false, point: 0, down: 0, up: 0, sun: false, across: 0, above: 0 },
            look: [Look { az: 0.0, el: 0.0, range: 0.0, rate: 0.0 }; 3],
            track: [0; 25],
            track_of: (0, 0),
            own: None,
            armed: 0,
            choice: None,
            decl: 0,
            alarm: NO_PASS,
            alarm_lead: 0,
            fired: false,
            lead: 2,
            toast_at: None,
            awake: 0,
            #[cfg(not(target_os = "none"))]
            tx_test: false,
        }
    }

    pub fn list(&self) -> &[Pass] {
        &self.passes[..self.n as usize]
    }

    pub fn busy(&self) -> bool {
        self.redo || matches!(self.phase, Phase::First | Phase::Full)
    }

    /// There is a pass, and the list has its satellite.
    fn held(&self) -> bool {
        self.cur.sat < WAITS
    }

    /// The open pass's place is due, once a second.
    pub fn due(&self) -> bool {
        self.on_pass && self.held() && self.looked != self.sec
    }

    /// The satellite whose constants are needed next: the open pass's, else the scanned one's.
    pub fn wants(&self) -> Option<u8> {
        if self.due() {
            Some(self.cur.sat)
        } else {
            self.scan.on.then_some(self.scan.sat)
        }
    }
}

/// The same pass: a rise worked out again moves under two minutes.
#[inline(never)]
pub(crate) fn same(p: &Pass, q: &Pass) -> bool {
    p.sat == q.sat && p.aos.abs_diff(q.aos) < 120 && q.dur != 0
}

/// A record's name.
pub(crate) fn name(b: &[u8; REC_LEN]) -> &[u8] {
    let n = &b[8..24];
    &n[..n.iter().position(|&c| c == 0).unwrap_or(16)]
}

/// A record's transponder as chosen, the first when it has fewer now.
#[inline(never)]
pub(crate) fn tp(b: &[u8; REC_LEN], pr: &Prefs) -> Transponder {
    let o = 72 + 16 * if pr.tp < b[2] { pr.tp as usize } else { 0 };
    let h = |i: usize| u16::from_le_bytes([b[o + i], b[o + i + 1]]);
    let kind = [Kind::Voice, Kind::Aprs, Kind::Beacon][b[o + 12] as usize % 3];
    Transponder { up: le32(b, o), down: le32(b, o + 4), tone: h(8), arm: h(10), kind }
}

/// A pass is open, its page or one over it.
fn on_pass(app: &App) -> bool {
    app.nav[..app.depth].iter().any(|n| matches!(n.s, Screen::SatPass | Screen::SatPoint))
}

/// Every pass of the main loop, last but the flash's.
pub(crate) fn tick(app: &mut App) {
    let on_pass = on_pass(app);
    let open = on_pass || app.nav[..app.depth].iter().any(|n| n.s == Screen::Sats);
    if app.on_air() {
        // SAT-10: its arming tone was out long enough
        if app.sat.own.is_some() && app.tx_since.is_some_and(|t| app.now.wrapping_sub(t) >= ARM_MS) {
            (app.sat.armed, app.sat.looked) = (app.sat.cur.aos, 0);
        }
        return;
    }
    let held = app.sat.held();
    if app.sat.own.is_some_and(|(k, ..)| !on_pass || !held || k != app.active) {
        give_back(app);
    }
    if !held {
        // its page says it is gone, those over that have nothing to show
        match app.cur().s {
            Screen::SatPoint => {
                app.nav[app.depth - 1].s = Screen::SatPass;
                app.full = true;
            }
            Screen::SatOpts | Screen::SatAlarm => app.back(),
            _ => {}
        }
    }
    let was = core::mem::replace(&mut app.sat.open, open);
    let s = &mut app.sat;
    if core::mem::replace(&mut s.on_pass, on_pass) && !on_pass {
        // the list again: one of it selected, and no slot taken for what was worked out last
        s.more.set(SOON);
        s.near = false;
    }
    if open != was {
        (s.n, s.phase, s.scan.on, s.stop, s.near, s.only_list) = (0, Phase::Idle, false, false, false, 0);
    }
    if s.stop {
        return;
    }
    let st = &app.store.sats;
    let write = s.choice.is_some_and(|c| app.now.wrapping_sub(c.2) >= KEEP_MS);
    if write || st.due(app.now) && (open || st.found()) {
        work(app, Work::SatKeep(false));
        return follow(app);
    }
    if !open && s.alarm.dur == 0 && !s.busy() {
        return;
    }
    let Some(now) = app.utc() else { return };
    let opened = open && !was;
    if now != app.sat.sec || opened || app.sat.ver != app.store.sats.ver {
        second(app, now, open, opened);
    }
    let s = &mut app.sat;
    if app.store.sats.held == 0 || s.pos.is_none() {
        return;
    }
    // what is found is drawn before more is worked out, never both in one pass of the main loop (a dark screen draws nothing)
    if s.more.get() != 0 && s.waits < 20 {
        s.waits += 1;
        if s.more.get() == SOON {
            s.more.set(0);
            // SAT-6: the selection is a pass, not a row: rows arriving above it don't move it
            let of = |q: &&Pass| s.only_list == 0 || q.sat + 1 == s.only_list;
            if !s.on_pass && !s.list().iter().filter(of).any(|q| same(q, &s.cur)) {
                if let Some(q) = s.list().iter().find(of).copied() {
                    s.cur = q;
                }
            }
            app.live_dirty = true;
        }
        return;
    }
    s.waits = 0;
    let w = match s.wants() {
        _ if s.say || s.near => Work::SatTune,
        _ if s.redo => Work::SatSet,
        Some(k) if s.who == k + 1 => Work::SatRun,
        Some(_) => Work::SatSet,
        None if s.busy() => Work::SatSet,
        None => return,
    };
    work(app, w);
}

fn work(app: &mut App, w: Work) {
    if app.work(w).is_err() {
        app.sat.stop = true;
    }
}

/// Once a second: whether what was predicted still holds (SAT-6), the alarm (SAT-12), the screen's light (SAT-24).
fn second(app: &mut App, now: u32, open: bool, opened: bool) {
    let pos = app.place().map(|p| p.0);
    let min = SAT_MIN_EL[app.set.sat_min_el as usize % SAT_MIN_EL.len()];
    let ver = app.store.sats.ver;
    let s = &mut app.sat;
    let moved = match (s.pos, pos) {
        (Some(a), Some(b)) => a.lat.abs_diff(b.lat).max(a.lon.abs_diff(b.lon)) > MOVED,
        (a, b) => a.is_some() != b.is_some(),
    };
    let new = moved || s.ver != ver || s.sec != 0 && now.abs_diff(s.sec) > JUMP_S;
    if moved {
        s.pos = pos;
    }
    if new {
        s.who = 0;
    }
    (s.sec, s.ver) = (now, ver);
    if s.alarm.dur != 0 && now >= s.alarm.los() {
        s.alarm = NO_PASS; // SAT-20: gone when the pass ends
    }
    if s.cur.sat >= WAITS && now >= s.cur.los() {
        s.cur = NO_PASS; // (not in the list again in time)
    }
    if opened || open && (new || s.min_el != min) {
        (s.redo, s.from, s.span, s.only, s.min_el, s.looked) = (true, now, SPAN_S, 0, min, 0);
    } else if !open && new && s.alarm.dur != 0 {
        // that pass again, where it is now
        (s.redo, s.from, s.span, s.only) = (true, s.alarm.aos.saturating_sub(BACK_S).max(now), 2 * BACK_S, s.alarm.sat + 1);
    }
    if s.redo && s.pos.is_none() {
        (s.redo, s.phase, s.n) = (false, Phase::Idle, 0);
    }
    // (risen already, there is nothing to say: the alarm stays as it is)
    if s.alarm.dur != 0 && s.alarm.sat < WAITS && !s.fired && now + s.alarm_lead as u32 * 60 >= s.alarm.aos && now < s.alarm.aos {
        (s.fired, s.say) = (true, true);
    }
    if !open {
        return;
    }
    let near = |p: &&Pass| now + AWAKE_S >= p.aos && now <= p.los() + AWAKE_S;
    let (one, all) = (s.cur.sat, !s.on_pass);
    if let Some(p) = s.list().iter().filter(|p| all || p.sat == one).find(near) {
        s.awake = p.los() + AWAKE_S;
    }
    let lit = now <= s.awake && s.awake - now <= 3600;
    if lit && app.lights.lit != crate::lights::Lit::Dark {
        app.lights.seen = app.now;
    }
    app.live_dirty |= matches!(app.cur().s, Screen::Sats);
    app.hints_dirty |= app.sat.on_pass && now.abs_diff(app.sat.cur.aos) < 2;
}

/// The list was written: what goes by a place in it is put right before anything else asks ([`crate::satcalc::find`], on
/// [`Work::SatTune`]'s page).
pub(crate) fn follow(app: &mut App) {
    if app.sat.ids_of != app.store.sats.ver && app.work(Work::SatTune).is_err() {
        (app.sat.cur, app.sat.alarm) = (NO_PASS, NO_PASS);
    }
}

/// The pass is closed: the slot as it was.
fn give_back(app: &mut App) {
    if let Some((k, quiet, own)) = app.sat.own.take() {
        app.slots[k as usize] = own;
        app.mute |= (quiet & 1) << k;
        app.off |= (quiet >> 1) << k;
        app.sat.looked = 0;
        app.full = true;
    }
}

/// SAT-12: MENU while the alarm's toast shows opens its pass.
pub(crate) fn toast_key(app: &mut App) -> bool {
    let up = app.sat.toast_at.take().is_some_and(|t| app.now.wrapping_sub(t) < TOAST_MS) && app.toast.is_some() && app.sat.alarm.dur != 0;
    if up {
        app.sat.cur = app.sat.alarm;
        app.home();
        app.go(Screen::Sats);
        app.go(Screen::SatPass);
    }
    up
}

/// The readback's line: the passes, or the open one's frequencies.
pub(crate) fn line(app: &App, l: &mut crate::readback::Line) {
    let s = &app.sat;
    if s.on_pass {
        let _ = ufmt::uwrite!(l, "pass \"{}\" down={} up={}", core::str::from_utf8(s.name.as_bytes()).unwrap_or(""), s.seen.down, s.seen.up);
    } else {
        let _ = ufmt::uwrite!(l, "value \"Passes\" text=\"{}\"", s.n);
    }
}

/// Why PTT doesn't key a satellite's uplink, before the checks every key-up has.
pub(crate) fn refusal(app: &App) -> Option<(&'static str, Buf<28>)> {
    if app.sat.own.is_none() {
        // a moment after the page opens, with no clock, or its satellite gone: nothing goes out on the slot's own frequency
        return on_pass(app).then(|| ("Disabled", Buf::from(b"the slot isn't on it yet")));
    }
    if app.sat.seen.up == 0 {
        return Some(("Receive only", Buf::from(b"this transponder")));
    }
    #[cfg(not(target_os = "none"))]
    if app.sat.tx_test {
        return None;
    }
    (!SAT_TX_ENABLED).then(|| ("Disabled", Buf::from(b"uplinks: not tried yet")))
}

impl App {
    /// A pass is open: the active slot is its satellite's.
    pub fn sat_on(&self) -> bool {
        self.sat.own.is_some()
    }

    /// SAT-20: the status bar's mark while an alarm is set.
    pub(crate) fn sat_mark(&self) -> u16 {
        use ferrite_ui::widgets::{SAT_TEXT, SAT_UP};
        let (p, Some(now)) = (&self.sat.alarm, self.utc()) else { return 0 };
        if p.dur == 0 || p.sat >= WAITS {
            return 0;
        }
        let m = if p.up(now) { SAT_UP } else { (p.aos.saturating_sub(now).div_ceil(60) as u16).clamp(1, SAT_UP - 1) };
        m | if self.now / 2000 % 2 == 1 { SAT_TEXT } else { 0 }
    }

    /// The slot satellite mode took, as it was: what the slots' record keeps.
    pub(crate) fn sat_own(&self, k: usize) -> Option<&Slot> {
        self.sat.own.as_ref().filter(|o| o.0 as usize == k).map(|o| &o.2)
    }

    /// SAT-12: the alarm's toast, the screen lit for it, and the tone where alert tones are on (0 7 5 3).
    pub(crate) fn sat_say(&mut self, head: &[u8], body: &[u8]) {
        self.toast = Some(Note { head: Buf::from(head), body: Buf::from(body), until: self.now.wrapping_add(TOAST_MS) });
        self.toast_drawn = false;
        self.sat.toast_at = Some(self.now);
        self.wake();
        if self.set.alert_tones {
            self.push(Cmd::Beep);
        }
    }

    /// A satellite's choices: the ones made just now, the ones kept, else what its record starts with (SAT-11).
    pub(crate) fn sat_prefs(&self, b: &[u8; REC_LEN]) -> Prefs {
        let id = le32(b, 4);
        match self.sat.choice.filter(|c| c.0 == id) {
            Some(c) => c.1,
            None => self.store.sat_choice(id).unwrap_or(Prefs { trim: 0, hd: b[1] & Sat::HD != 0, uhf_only: b[1] & Sat::UHF_ONLY != 0, tp: 0, power: 0 }),
        }
    }

    /// For the tests: the uplink as if it had been tried.
    #[cfg(not(target_os = "none"))]
    pub fn set_sat_tx(&mut self, on: bool) {
        self.sat.tx_test = on;
    }

    /// For the tests: the passes, whether that is all of them, and the open pass's values.
    #[cfg(not(target_os = "none"))]
    pub fn sat_passes(&self) -> &[Pass] {
        self.sat.list()
    }

    #[cfg(not(target_os = "none"))]
    pub fn sat_done(&self) -> bool {
        self.sat.phase == Phase::Done && !self.sat.redo
    }

    #[cfg(not(target_os = "none"))]
    pub fn sat_seen(&self) -> (u16, u8, Freq10, Freq10) {
        let s = &self.sat.seen;
        (s.az, s.el, s.down, s.up)
    }

    #[cfg(not(target_os = "none"))]
    pub fn sat_mark_up(&self) -> bool {
        self.sat_mark() != 0
    }

    #[cfg(not(target_os = "none"))]
    pub fn sat_alarm(&self) -> Option<Pass> {
        Some(self.sat.alarm).filter(|p| p.dur != 0)
    }
}
