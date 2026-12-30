//! Scan (Ferrite's B9): the active slot steps through the band, a range preset, or its zone (and the zones added with
//! digits), stops on a hit, and goes on by the resume rule.
//!
//! **Resume (SCAN-5):** the zone's or the preset's own rule, else the radio's (MENU 0 1 2): so many seconds after the signal
//! goes (a signal back in that time starts them again), Carrier drop (2 s), or Stop on hit. A zone's Dwell, which Ferrite
//! 0.9.17 stores and never reads, is here what its editor calls it, the wait before resuming: it takes the place of the
//! rule's time.
//!
//! **Priority (SCAN-12):** a channel scan looks at its priority channels every so many seconds (MENU 0 1 3): the zone's
//! two, then the channels flagged Priority. As Ferrite does it, during a call too, and this radio has one receiver: the
//! sound has a gap each time, by the scan's times about 0.15 s for one channel, 0.08 s more for each other, and as long
//! as the call's own tone takes to be heard again (Off in the menu, or no priority channels: none). Only the receiver
//! goes there ([`crate::App::scan_look`]); the slot stays where it is unless something is heard. The scan goes on from where it
//! was then, first back to a call it left (Ferrite's `back`): a busy priority channel doesn't keep it from the rest of a long
//! list. One skipped with \* or # isn't looked at.
//!
//! **Scan inputs (SCAN-22, 0 1 7 3):** a channel whose transmit frequency isn't its receive one is listened to there too,
//! right after, by the same look with the slot reversed. Heard there, the slot stays on the channel and its receiver on the
//! input.
//!
//! **Skips:** \* leaves a hit out of this scan (SCAN-11, up to 8 of them, as Ferrite's `NUISANCE`; MENU 0 1 5 lists them),
//! # for good: the channel's Skip flag, or the preset's own list (SCAN-17). With nothing left the scan ends where it began.
//!
//! **Hits (SCAN-23):** the last 16, how often each stopped the scan, how long the last time lasted; MENU lists them.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::helptext::words;
use crate::keys::{Ev, Key};
use crate::local::LOCAL;
use crate::model::*;
use crate::ranges::Job;
use crate::scope::{all_dirty, dirty, hash};
use crate::{App, Screen};
use ferrite_app::chan::{FLAG_PRIORITY, FLAG_SKIP};
use ferrite_core::scan::{Resume, PRIO_MAX, RESUME_WAIT_MS, TONE_WAIT_DCS_MS};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// `Scan::preset` without one.
pub(crate) const NO_PRESET: u8 = 0xFF;
/// The place a look has among the priority channels when it is at the channel's own input (SCAN-22).
const INPUT: u8 = 0xFF;
/// The hits kept (SCAN-23), and shown under the scan.
pub(crate) const HITS: usize = 16;
const SHOWN: usize = 3;
/// The skips of one scan (Ferrite's NUISANCE); more are left once and counted.
pub(crate) const SKIPS: usize = 8;
/// A skip that is a channel's number, not a frequency.
pub(crate) const SKIP_CHAN: u32 = 1 << 31;

#[derive(Clone, Copy)]
pub(crate) struct Scan {
    pub on: bool,
    /// Where it is.
    pub f: u32,
    /// A VFO scan's range and step, and the preset they are from.
    pub lo: u32,
    pub hi: u32,
    pub step: u32,
    pub preset: u8,
    pub up: bool,
    /// Hold MENU: held where it is.
    pub held: bool,
    /// Stopped on a hit, and when it was last heard.
    pub hit: bool,
    heard: u32,
    /// When it moved here (a step the radio gives no verdict on moves on after VERDICT_MS).
    pub since: u32,
    pub hits: u16,
    /// A channel scan: the slot's zone, those added (bits, zones 1-10), which of them it is in, and where in that.
    pub chans: bool,
    pub zone: u16,
    pub zones: u16,
    at: u8,
    pub pos: u16,
    /// The zone's own resume rule and Dwell (0 and 255: the radio's).
    resume: u8,
    pub dwell: u8,
    /// This scan's skips: how many times one was asked for, and the first eight.
    pub skipped: u16,
    pub skips: [u32; SKIPS],
    /// A step not shown yet, when one last was, and the next live drawing to show it; the second last shown.
    pub moved: bool,
    pub shown: u32,
    pub paint: bool,
    second: u8,
    /// The priority channels' numbers (0xFFFF none), and when they were last looked at.
    pub prio: [u16; PRIO_MAX],
    prio_at: u32,
    /// A priority channel's call took the scan from another: `at` and `pos` are still that one's, and it is next.
    again: bool,
    /// The look going on: at which of them, since when, and the slot as it would be there.
    pub look: Option<(u8, u32, Slot)>,
    /// Where the slot was when the scan started (SCAN-6: stopped between hits, it goes back).
    pub from: Slot,
}

impl Scan {
    pub(crate) fn look(&self) -> Option<Slot> {
        self.look.filter(|_| self.on).map(|l| l.2)
    }

    pub(crate) const fn new() -> Self {
        Scan {
            on: false,
            f: 0,
            lo: 0,
            hi: 0,
            step: 1250,
            preset: NO_PRESET,
            up: true,
            held: false,
            hit: false,
            heard: 0,
            since: 0,
            hits: 0,
            chans: false,
            zone: 0,
            zones: 0,
            at: 0,
            pos: 0,
            resume: 0,
            dwell: 255,
            skipped: 0,
            skips: [0; SKIPS],
            moved: false,
            shown: 0,
            paint: false,
            second: 0,
            prio: [u16::MAX; PRIO_MAX],
            prio_at: 0,
            again: false,
            look: None,
            from: Slot { f: 0, mode: 0, sq: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 0, chan: None, local: false, marks: 0 },
        }
    }

    /// How many zones it walks, and the `k`th: its own first, then those added in their order.
    fn sets(&self) -> u8 {
        1 + self.added().count_ones() as u8
    }

    fn set(&self, k: u8) -> u16 {
        let mut left = self.added();
        for _ in 1..k.max(1) {
            left &= left.wrapping_sub(1);
        }
        if k == 0 { self.zone } else { left.trailing_zeros() as u16 }
    }

    fn added(&self) -> u16 {
        self.zones & 0x3FF & !if self.zone < 10 { 1 << self.zone } else { 0 }
    }

    /// The skips kept.
    pub(crate) fn kept(&self) -> usize {
        self.skips.iter().take_while(|&&s| s != 0).count()
    }
}

/// A stop of the scan (SCAN-23): where, the channel (0xFFFF: a VFO scan's), how often it stopped there, when it was last
/// heard and when that stop began (the radio's seconds), and how strong it was.
#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub f: u32,
    pub chan: u16,
    pub n: u8,
    pub dbm: i8,
    pub at: u16,
    pub from: u16,
}

impl Hit {
    fn words(&self) -> [u32; 3] {
        [self.f, self.chan as u32 | (self.n as u32) << 16 | (self.dbm as u8 as u32) << 24, self.at as u32 | (self.from as u32) << 16]
    }
}

/// Hit `i`, the newest first.
pub(crate) fn hit_at(app: &App, i: usize) -> Option<Hit> {
    let [f, b, t] = *app.trail.get(3 * i..3 * i + 3)? else { return None };
    (i < HITS && f != 0).then_some(Hit { f, chan: b as u16, n: (b >> 16) as u8, dbm: (b >> 24) as i8, at: t as u16, from: (t >> 16) as u16 })
}

pub(crate) fn hits(app: &App) -> usize {
    (0..HITS).take_while(|&i| hit_at(app, i).is_some()).count()
}

fn seconds(app: &App) -> u16 {
    (app.now / 1000) as u16
}

/// A stop there: at the front, counted when it is one of those listed, the oldest going when the list is full.
fn push_hit(app: &mut App, f: u32, chan: u16) {
    let now = seconds(app);
    let old = (0..HITS).find(|&i| hit_at(app, i).is_some_and(|h| (h.f, h.chan) == (f, chan)));
    let n = old.and_then(|i| hit_at(app, i)).map_or(1, |h| h.n.saturating_add(1));
    app.trail.copy_within(0..3 * old.unwrap_or(HITS - 1), 3);
    let dbm = app.live.rssi[app.active as usize].clamp(-128, 127) as i8;
    app.trail[..3].copy_from_slice(&Hit { f, chan, n, dbm, at: now, from: now }.words());
}

/// The stop going on, heard again.
fn heard_again(app: &mut App) {
    if let Some(h) = hit_at(app, 0) {
        let dbm = app.live.rssi[app.active as usize].clamp(-128, 127) as i8;
        let w = Hit { at: seconds(app), dbm, ..h }.words();
        app.trail[..3].copy_from_slice(&w);
    }
}

/// A step the radio says nothing about this long (it can't receive there) is passed.
const VERDICT_MS: u32 = 2500;
/// A priority look that interrupts a call waits this long at the most: a carrier there without its tone (a scan's step
/// gives it a second) would leave the call unheard. Ferrite's longest wait for a tone, after the retune's settle.
const LOOK_MS: u32 = TONE_WAIT_DCS_MS + 50;

/// A VFO scan's range: the band plan's piece the slot is in (PMR446 from its first channel, 2 m, 70 cm, airband,
/// marine), else 1 MHz either side, inside what BK-A receives.
fn range(f: u32) -> (u32, u32) {
    const PLAN: [(u32, u32); 6] = [
        (44_600_625, 44_620_000),
        (14_400_000, 14_600_000),
        (43_000_000, 44_000_000),
        (11_800_000, 13_700_000),
        (15_600_000, 16_202_500),
        (8_800_000, 10_800_000),
    ];
    for (lo, hi) in PLAN {
        if (lo..hi).contains(&f) {
            return (lo, hi);
        }
    }
    (f.saturating_sub(100_000).max(1_800_000), (f + 100_000).min(130_000_000))
}

/// SCAN-1 (SIDE2 on home): a scan on the active slot. On a channel it scans the channel's zone (SCAN, a channel
/// scan), on a VFO its piece of the band plan; not the broadcast receiver's (the SI4732 has no squelch): FM seeks.
pub(crate) fn start(app: &mut App) {
    if app.scan.on {
        // MENU 8 while it runs: its screen, not a second start from the step it is on
        return if app.cur().s != Screen::Scan { app.go(Screen::Scan) };
    }
    if app.serve(Screen::Skips, Job::Start).is_err() {
        app.note("Can't scan", "Page missing: install again");
    }
}

/// Its start on the keys' page, for the rest of the app ([`App::serve`]).
#[inline(never)]
pub(crate) fn serve(app: &mut App, j: Job) -> Result<(), crate::lists::Refused> {
    if let Job::Find = j {
        app.store.more_find();
    } else if app.hf.on {
        app.note("Not in HF mode", "EXIT leaves"); // HF-13; the slot's place is kept where a scan's start is
    } else if let Job::Preset(i) = j {
        preset(app, i)
    } else {
        begin(app)
    }
    Ok(())
}

fn begin(app: &mut App) {
    let a = app.active;
    if app.low_refuse() {
        return;
    }
    let sl = app.slots[a as usize];
    if app.off & 1 << a != 0 {
        return app.off_refuse(a); // HOME-15.4
    }
    if si_receives(sl.f, 6) && sl.mode == 6 {
        // BCR-25: a broadcast seeks instead, the way it last did; seen on home
        if app.cur().s != Screen::Home {
            app.home();
        }
        return crate::fm::start(app, app.seek.up);
    }
    if sl.mode == 6 || sl.f < 3_000_000 {
        return app.note("No scan here", "the broadcast receiver");
    }
    if sl.chan.is_none() && !bk_receives(sl.f, sl.mode) {
        return app.note("No scan here", "660-840 is not received");
    }
    let mut s = Scan::new();
    match sl.chan.and_then(|n| app.store.get(n)) {
        Some(c) => {
            s.zone = if sl.local { LOCAL } else { c.zone };
            if s.zone == LOCAL && app.local.n == 0 {
                return crate::local::refuse(app); // CHAN-34
            }
            if app.zlen(s.zone) < 2 {
                return app.note("Nothing to scan", "one channel in the zone");
            }
            s.chans = true;
            s.pos = app.zpos(s.zone, c.num).unwrap_or(0) as u16;
            let own = app.store.zone_cfg(s.zone);
            (s.resume, s.dwell) = (own.resume, own.dwell);
        }
        None => (s.lo, s.hi, s.step) = {
            let (lo, hi) = range(sl.f);
            (lo, hi, STEP_F[sl.step_now() as usize])
        },
    }
    run(app, s);
}

/// SCAN-27: SIDE2 on range preset `i` (0 1 4): the active slot's VFO on it (where it is, when that is inside; else its
/// start) in its mode, and a scan of its range by its step, its own skips and resume rule. One running stops first.
fn preset(app: &mut App, i: u8) {
    let a = app.active;
    let k = a as usize;
    let Some(p) = app.store.preset(i) else { return };
    if app.low_refuse() {
        return;
    }
    if app.off & 1 << a != 0 {
        return app.off_refuse(a);
    }
    if app.scan.on {
        stop(app);
    }
    let cur = app.slots[k];
    let f = if cur.chan.is_none() && (p.start..=p.end).contains(&cur.f) { cur.f } else { p.start };
    if !bk_receives(f, p.mode) || si_receives(f, p.mode) {
        return app.note("No scan here", "the broadcast receiver");
    }
    if !crate::chans::to_vfo(app, a, f) {
        return;
    }
    let step = ferrite_app::slot::STEPS[p.step as usize % ferrite_app::slot::STEPS.len()].0;
    app.slots[k].mode = p.mode;
    if let Some(n) = app.slots[k].steps().iter().find(|&&n| STEP_F[n as usize] == step) {
        app.slots[k].step = *n;
    }
    let s = Scan { lo: p.start, hi: p.end + 1, step, preset: i, resume: p.resume, ..Scan::new() };
    run(app, s);
}

fn run(app: &mut App, s: Scan) {
    let a = app.active;
    let sl = app.slots[a as usize];
    // (from where a call has the slot, but back to its own)
    let from = *app.own_slot(a as usize);
    app.zw.back[a as usize] = None;
    app.scan = Scan { on: true, from, f: sl.f, since: app.now, prio_at: app.now, up: !app.set.scan_down, ..s };
    app.trail.fill(0);
    priorities(app);
    // a latched monitor would hold the receiver open on every step
    app.monitor &= !(1 << a);
    app.push(Cmd::Scan(true));
    app.go(Screen::Scan);
    next(app);
}

/// SCAN-6: SIDE2 stops: the slot goes to the last hit, or with Return to Start (0 1 7 4) back where it was.
pub(crate) fn stop(app: &mut App) {
    let to = hit_at(app, 0).filter(|_| app.set.scan_return_hit);
    end(app, to);
}

/// SCAN-19: PTT ends it: on the hit it is stopped on, else where it started.
pub(crate) fn stop_ptt(app: &mut App) {
    let to = hit_at(app, 0).filter(|_| app.scan.hit);
    end(app, to);
}

/// The scan over, and its slot on `to`, or where it started.
pub(crate) fn end(app: &mut App, to: Option<Hit>) {
    let a = app.active;
    let from = app.scan.from;
    let sl = &mut app.slots[a as usize];
    match to {
        Some(h) if h.chan != u16::MAX && app.store.has(h.chan) => {
            if sl.chan != Some(h.chan) {
                crate::chans::tune(app, a, h.chan);
                app.slots[a as usize].local = from.local;
            }
        }
        Some(h) if h.chan == u16::MAX => to_f(app, h.f),
        _ => {
            *sl = from;
            app.push(Cmd::Tune { slot: a, f: from.f, mode: from.mode });
        }
    }
    (app.scan.on, app.scan.hit, app.scan.look) = (false, false, None);
    app.push(Cmd::Scan(false));
    if app.cur().s == Screen::Scan {
        app.back();
    } else {
        app.full = true;
    }
}

/// A VFO scan's slot to `f`.
fn to_f(app: &mut App, f: u32) {
    let slot = app.active;
    let sl = &mut app.slots[slot as usize];
    if sl.f != f {
        sl.f = f;
        let mode = sl.mode;
        app.push(Cmd::Tune { slot, f, mode });
    }
}

/// Slot `s` is being put somewhere else (typed, a channel chosen, Console): a scan on it ends, and nothing goes back.
pub(crate) fn leave(app: &mut App, s: u8) {
    if app.scan.on && app.active == s {
        (app.scan.on, app.scan.hit) = (false, false);
        app.push(Cmd::Scan(false));
        app.full = true;
    }
}

/// SCAN-16: ▲▼ set the direction and leave a hit.
pub(crate) fn direction(app: &mut App, up: bool) {
    app.scan.up = up;
    app.scan.held = false;
    app.note(if app.scan.hit { "Skipped" } else { "Scanning" }, if up { "up" } else { "down" });
    if app.scan.hit {
        next(app);
    }
    app.part = true;
}

/// The hit it is on, or that it left within 6 s.
fn last(app: &App) -> Option<Hit> {
    hit_at(app, 0).filter(|h| app.scan.hit || seconds(app).wrapping_sub(h.at) < 6)
}

/// SCAN-11: \* leaves the hit, and this scan doesn't stop there again.
pub(crate) fn skip(app: &mut App) {
    let Some(h) = last(app) else { return app.note("Nothing to skip", "") };
    app.scan.skipped = app.scan.skipped.saturating_add(1);
    leave_out(app, &h);
    app.note("Skipped", "for this scan");
    go_on(app);
}

/// `h` among this scan's skips.
fn leave_out(app: &mut App, h: &Hit) {
    let it = if h.chan != u16::MAX { SKIP_CHAN | h.chan as u32 } else { h.f };
    let s = &mut app.scan;
    let n = s.kept();
    if n < SKIPS && !s.skips.contains(&it) {
        s.skips[n] = it;
    }
}

fn go_on(app: &mut App) {
    if app.scan.hit {
        app.part = true;
        next(app);
    }
}

/// SCAN-17: # on a hit: the channel marked Skip (CHAN-4), or its frequency into the preset's list: no scan stops there again,
/// and this one goes on.
fn skip_always(app: &mut App) {
    let Some(h) = hit_at(app, 0).filter(|_| app.scan.hit) else { return app.note("Nothing to skip", "") };
    let mut l = Buf::<32>::new();
    let mut body = "for every scan";
    if let Some(mut c) = app.store.get(h.chan) {
        c.set_scan(1); // Skip alone: a record with Priority too reads as Priority
        if !crate::chans::put(app, c) {
            return;
        }
        if app.scan.prio.contains(&h.chan) {
            leave_out(app, &h); // the flag alone doesn't keep its looks away
        }
        ferrite_app::slot::chan_label(c.num, &mut l);
        l.push(b" skipped");
    } else if app.scan.preset != NO_PRESET {
        if let Err(e) = app.store.add_preset_skip(app.scan.preset, h.f) {
            return app.note("Skip list full", e);
        }
        l.push(w::freq3(h.f).as_bytes());
        l.push(b" skipped");
        body = "by this preset";
    } else {
        return app.note("No skip list", "* skips it once");
    }
    app.note_buf(core::str::from_utf8(l.as_bytes()).unwrap_or(""), body.as_bytes());
    go_on(app);
}

/// SCAN-3: digits add zones 1-9, and 0 zone 10, to a channel scan or take them out; it goes on from where it is.
fn zone_key(app: &mut App, d: u8) {
    let z = (d as u16 + 9) % 10;
    let mut b = Buf::<16>::new();
    let _ = uwrite!(b, "Zone {} ", z + 1);
    if z >= app.store.zones() {
        return app.note("No such zone", "");
    }
    let (at, s) = (app.scan.set(app.scan.at), &mut app.scan);
    s.zones ^= 1 << z;
    b.push(if s.zones & 1 << z != 0 { b"added" } else { b"removed" });
    // in the zone it was in, if that is still one of them
    s.at = (0..s.sets()).find(|&k| s.set(k) == at).unwrap_or(0);
    priorities(app);
    app.note_buf(core::str::from_utf8(b.as_bytes()).unwrap_or(""), b"");
    app.part = true;
}

/// Nothing left to stop on: every channel skipped, or every frequency of its range. The scan ends, back where it started
/// (a hit just skipped isn't gone to).
fn none_left(app: &mut App) {
    end(app, None);
    app.note("Nothing to scan", "all skipped");
}

/// The next channel of its zones: past those marked Skip (CHAN-4) and this scan's skips. None: there is none.
fn next_chan(app: &mut App) -> Option<u16> {
    let sets = app.scan.sets();
    let total: usize = (0..sets).map(|k| app.zlen(app.scan.set(k))).sum();
    for _ in 0..=total {
        let s = app.scan;
        let by = if core::mem::take(&mut app.scan.again) { 0 } else if s.up { 1 } else { -1 };
        let (mut at, mut pos) = (s.at.min(sets - 1), s.pos as i32 + by);
        if !(0..app.zlen(s.set(at)) as i32).contains(&pos) {
            for _ in 0..sets {
                at = if s.up { (at + 1) % sets } else { (at + sets - 1) % sets };
                if app.zlen(s.set(at)) != 0 {
                    break;
                }
            }
            pos = if s.up { 0 } else { app.zlen(s.set(at)) as i32 - 1 };
        }
        (app.scan.at, app.scan.pos) = (at, pos as u16);
        let n = app.znum(s.set(at), pos as usize)?;
        if !s.skips.contains(&(SKIP_CHAN | n as u32)) && app.store.get(n).is_some_and(|c| c.flags & FLAG_SKIP == 0) {
            return Some(n);
        }
    }
    None
}

/// The next frequency of its range by its step, counted from the range's start as Ferrite counts them (its `range_pos`): from a
/// frequency between two steps, on to the range's own, not all of the way beside them. Past what no receiver here takes, the preset's skips and this scan's.
fn next_f(app: &App) -> Option<u32> {
    let s = &app.scan;
    let mode = app.slots[app.active as usize].mode;
    let mut f = s.f;
    // once round, all of it (at the most the longest gap in what BK-A tunes, 180 MHz, by the smallest step a range is
    // worth: more is no scan)
    for _ in 0..=((s.hi - s.lo) / s.step).min(100_000) {
        f = if s.step == STEP_833 {
            // the airband's channels, round the range
            match stepped(f, s.step, if s.up { 1 } else { -1 }) {
                f if f >= s.hi => stepped(s.lo, s.step, 0),
                f if f < s.lo => match stepped(s.hi, s.step, 0) {
                    last if last < s.hi => last,
                    past => stepped(past, s.step, -1),
                },
                f => f,
            }
        } else {
            let n = (s.hi - s.lo).div_ceil(s.step).max(1);
            let at = f.saturating_sub(s.lo) / s.step % n;
            s.lo + (at + if s.up { 1 } else { n - 1 }) % n * s.step
        };
        if bk_receives(f, mode) && !s.skips.contains(&f) && !(s.preset != NO_PRESET && app.store.preset_skipped(s.preset, f)) {
            return Some(f);
        }
    }
    None
}

/// The next step: the zones' next channel, or the next frequency in the range.
fn next(app: &mut App) {
    let a = app.active;
    (app.scan.look, app.scan.hit) = (None, false);
    if app.scan.chans {
        let Some(num) = next_chan(app) else { return none_left(app) };
        crate::chans::tune(app, a, num);
        app.scan.f = app.slots[a as usize].f;
    } else {
        let Some(f) = next_f(app) else { return none_left(app) };
        app.scan.f = f;
        app.slots[a as usize].f = f;
        let mode = app.slots[a as usize].mode;
        app.push(Cmd::Tune { slot: a, f, mode });
    }
    app.scan.since = app.now;
    app.scan.moved = true;
}

/// SCAN-5: the resume rule here, as Ferrite's code, and how long after the signal goes the scan moves on (None: it
/// doesn't).
fn rule(app: &App) -> (u8, Option<u32>) {
    let code = Resume::code_over(app.scan.resume, app.vals[Item::Resume as usize] + 1);
    let ms = match Resume::from_code(code) {
        Resume::Never => return (code, None),
        Resume::Time(s) => s as u32 * 1000,
        Resume::Drop => RESUME_WAIT_MS,
    };
    (code, Some(if matches!(app.scan.dwell, 1..=254) { app.scan.dwell as u32 * 1000 } else { ms }))
}

/// SCAN-12: a channel scan's priority channels: its zone's own two, wherever they are, then those flagged Priority in its
/// zones, in order.
#[inline(always)] // (on two pages: once on each, not in the program flash)
fn priorities(app: &mut App) {
    let s = app.scan;
    let mut out = [u16::MAX; PRIO_MAX];
    let mut n = 0;
    let mut add = |num: u16| {
        if n < PRIO_MAX && !out.contains(&num) {
            out[n] = num;
            n += 1;
        }
    };
    if s.chans {
        app.store.zone_cfg(s.zone).pri.into_iter().flatten().for_each(&mut add);
        let st = &app.store;
        let flagged = |n: &u16| st.get(*n).is_some_and(|c| c.flags & FLAG_PRIORITY != 0);
        for k in 0..s.sets() {
            if s.set(k) == LOCAL {
                app.local.nums().iter().copied().filter(flagged).for_each(&mut add);
            } else {
                st.zone_nums(s.set(k)).filter(flagged).for_each(&mut add);
            }
        }
    }
    app.scan.prio = out;
}

/// The interval gone by (MENU 0 1 3): a look at the first priority channel. False when there is none to look at.
fn look_due(app: &mut App) -> bool {
    let every = app.vals[Item::Priority as usize] as u32 * 1000;
    if every == 0 || app.now.wrapping_sub(app.scan.prio_at) < every {
        return false;
    }
    app.scan.prio_at = app.now;
    look(app, 0)
}

/// A look at the first priority channel from the `k`th on, if there is one: not one BK-A can't hear, nor one of the
/// zone's marked Skip, nor one that would sound the same as where the scan is; the one it is on ends the round, as
/// Ferrite's does.
fn look(app: &mut App, k: u8) -> bool {
    let a = app.active as usize;
    let here = app.slots[a];
    app.scan.look = None;
    for k in k..PRIO_MAX as u8 {
        let n = app.scan.prio[k as usize];
        if here.chan == Some(n) {
            break;
        }
        let Some(c) = app.store.get(n) else { continue };
        let sl = crate::chans::slot_on(&here, app.own_sq[a], &c).air();
        let skip = c.flags & FLAG_SKIP != 0 && c.zone == app.scan.zone || app.scan.skips.contains(&(SKIP_CHAN | n as u32));
        if skip || !bk_receives(sl.f, sl.mode) || (sl.f, sl.rx_tone) == (here.air().f, here.air().rx_tone) {
            continue;
        }
        app.scan.look = Some((k, app.now, sl));
        return true;
    }
    false
}

/// SCAN-22: a look at the channel's own transmit frequency, when it has another and BK-A hears it.
fn input(app: &mut App) -> bool {
    let sl = app.slots[app.active as usize];
    let other = Slot { reverse: !sl.reverse, ..sl }.air();
    let there = app.set.scan_tx && app.scan.chans && other.f != sl.air().f && bk_receives(other.f, other.mode);
    if there {
        app.scan.look = Some((INPUT, app.now, other));
    }
    there
}

/// The step shown, once the receiver is listening there (drawing it first would hold the retune up), and a few times a
/// second at the most: each step drawn whole, twice, made a step 250 ms with the screen lit and 75 with it dark.
const SHOW_MS: u32 = 250;

fn show(app: &mut App) {
    // (a zone of four would come round to the same one each time: the next step is shown then)
    let same = app.cur().s == Screen::Scan && app.scope_hash[2].get() == app.shown(&Slot { f: app.scan.f, ..app.slots[app.active as usize] });
    let s = &mut app.scan;
    if s.moved && app.now.wrapping_sub(s.shown) >= SHOW_MS << same as u32 {
        (s.moved, s.shown) = (false, app.now);
        match app.cur().s {
            Screen::Scan => (app.scan.paint, app.live_dirty) = (true, true),
            Screen::Home => app.part = true,
            _ => {}
        }
    }
}

/// The scan's pace is the radio's: each step waits for its verdict (`Live::heard`, the squelch once BK-A has
/// listened there), a hit stops it, and the resume rule leaves it.
pub(crate) fn tick(app: &mut App) {
    if matches!(app.cur().s, Screen::Scan | Screen::Hits) && app.scan.second != seconds(app) as u8 {
        (app.scan.second, app.live_dirty) = (seconds(app) as u8, true); // the hits' ages
    }
    if !app.scan.on || app.scan.held {
        return;
    }
    let now = app.now;
    let sl = app.scan.look.map_or_else(|| app.slots[app.active as usize].air(), |l| l.2);
    let verdict = match app.live.heard {
        Some((f, t, h)) if f == sl.f && t == sl.rx_tone => Some(h),
        _ => None,
    };
    // (stopped on a channel's input, the look stays)
    let on_input = app.scan.look.is_some_and(|l| l.0 == INPUT);
    if let Some((k, since, _)) = app.scan.look.filter(|_| !(on_input && app.scan.hit)) {
        match verdict {
            Some(true) if on_input => {
                app.scan.f = sl.f;
                hit(app);
            }
            // heard: a hit there; the scan's own place stays
            Some(true) => {
                let n = app.scan.prio[k as usize];
                app.scan.look = None;
                app.scan.again |= app.scan.hit;
                crate::chans::tune(app, app.active, n);
                app.scan.f = app.slots[app.active as usize].f;
                hit(app);
            }
            None if now.wrapping_sub(since) < if app.scan.hit { LOOK_MS } else { VERDICT_MS } => {}
            _ if on_input => {
                app.scan.look = None;
                if !look_due(app) {
                    next(app);
                }
            }
            // the next one, or back: to the call (the time away is no quiet), or on from the step (which had its verdict)
            _ => {
                if !look(app, k + 1) {
                    if app.scan.hit {
                        app.scan.heard = app.scan.heard.wrapping_add(now.wrapping_sub(app.scan.prio_at));
                    } else {
                        next(app);
                    }
                }
            }
        }
        return;
    }
    if app.scan.hit {
        if verdict == Some(true) {
            app.scan.heard = now;
            heard_again(app);
        }
        match rule(app).1 {
            // Stop on hit: the scan has ended here, and looks nowhere else
            None => {}
            Some(ms) if now.wrapping_sub(app.scan.heard) >= ms => {
                app.part = true;
                next(app);
            }
            Some(_) if on_input => {}
            Some(_) => {
                look_due(app);
            }
        }
        return;
    }
    match verdict {
        Some(true) => hit(app),
        None if now.wrapping_sub(app.scan.since) < VERDICT_MS => show(app),
        // nothing there: on, the channel's input and the priority channels first when their time has come
        _ => {
            if !input(app) && !look_due(app) {
                next(app);
            }
        }
    }
}

/// A signal where the receiver is: the scan stops there.
fn hit(app: &mut App) {
    let s = &mut app.scan;
    (s.hit, s.moved) = (true, false);
    s.hits = s.hits.saturating_add(1);
    s.heard = app.now;
    let (f, chan) = (s.f, app.slots[app.active as usize].chan.unwrap_or(u16::MAX));
    push_hit(app, f, chan);
    app.part = true;
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    if app.cur().s == Screen::Hits {
        return hits_key(app, ev);
    }
    match ev {
        Ev::Down(Key::Up) => direction(app, true),
        Ev::Down(Key::Down) => direction(app, false),
        Ev::Short(Key::Star) => skip(app),
        Ev::Short(Key::Hash) => skip_always(app),
        Ev::Short(Key::Digit(d)) if app.scan.chans => zone_key(app, d),
        Ev::Short(Key::Menu) if hits(app) == 0 => app.note("No hits yet", ""),
        Ev::Short(Key::Menu) => app.go(Screen::Hits),
        Ev::Long(Key::Menu) => {
            (app.scan.held, app.scan.look) = (!app.scan.held, None);
            app.part = true;
        }
        // SCAN-1: SIDE2 stops; BACK goes home with the scan still running (its card shows it)
        Ev::Short(Key::Side2) => stop(app),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// The hits' list (SCAN-23): MENU goes to one and ends the scan, hold 9 saves a VFO scan's as a channel (KEY-23).
fn hits_key(app: &mut App, ev: Ev) {
    let h = hit_at(app, app.cur().sel as usize);
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let n = hits(app).max(1);
            app.move_sel(n, if k == Key::Up { -1 } else { 1 });
        }
        Ev::Short(Key::Menu) | Ev::Long(Key::Digit(9)) => {
            let Some(h) = h else { return };
            let save = ev == Ev::Long(Key::Digit(9));
            if save && h.chan != u16::MAX {
                return;
            }
            app.home();
            if app.scan.on {
                end(app, Some(h));
            } else if h.chan != u16::MAX {
                crate::chans::tune(app, app.active, h.chan);
            } else if !crate::chans::to_vfo(app, app.active, h.f) {
                return;
            }
            if save {
                crate::save::open(app, false);
            } else {
                app.note_buf(if h.chan != u16::MAX { "Channel" } else { "VFO set" }, hit_name(app, &h).as_bytes());
            }
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// What it stopped on: the channel's name, or the frequency.
fn hit_name(app: &App, h: &Hit) -> Buf<16> {
    let name = app.store.get(h.chan).map_or(Buf::new(), |c| Buf::from(crate::store::trim(&c.name)));
    if name.is_empty() { Buf::from(w::freq3(h.f).as_bytes()) } else { name }
}

/// How long ago: "now", "12 s", "3 min", "2 h"; and how long it lasted: "<1 s", "14 s", "3 min".
fn times(app: &App, h: &Hit) -> [Buf<8>; 2] {
    let (mut a, mut l) = (Buf::new(), Buf::new());
    match seconds(app).wrapping_sub(h.at) {
        0 => a.push(b"now"),
        s => age(&mut a, s as u32),
    }
    match h.at.wrapping_sub(h.from) {
        0 => l.push(b"<1 s"),
        s @ 1..=59 => age(&mut l, s as u32),
        s => {
            let _ = uwrite!(l, "{} min", s / 60);
        }
    }
    [a, l]
}

fn draw_hits(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let nav = app.cur();
    let n = hits(app);
    if d == Draw::Full {
        let mut r = Buf::<16>::new();
        let _ = uwrite!(r, "{} of {}", n, HITS);
        header(lcd, b"Scan hits", r.as_bytes());
        let to = if app.scan.chans { words::HIT_CHAN } else { words::HIT_VFO };
        help_at(lcd, to, b"");
    }
    let top = nav.top as usize;
    for vi in 0..ROWS {
        let Some(h) = hit_at(app, top + vi) else {
            return clear_rows(lcd, vi);
        };
        let [ago, len] = times(app, &h);
        let mut v = Buf::<24>::new();
        let _ = uwrite!(v, "{}x  ", h.n);
        v.push(len.as_bytes());
        v.push(b"  ");
        v.push(ago.as_bytes());
        row(lcd, vi, None, hit_name(app, &h).as_bytes(), v.as_bytes(), top + vi == nav.sel as usize, false, cue(top, n));
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if app.cur().s == Screen::Hits {
        return draw_hits(app, lcd, d);
    }
    let a = app.active as usize;
    let sc = &app.scan;
    let y = 25;
    let rx = app.live.rx[a];
    if d == Draw::Part {
        // (its frame stays: drawn again it would blink at every hit)
        app.scope_hash[1..].iter().for_each(|r| r.set(0));
    }
    if d == Draw::Full {
        all_dirty(app);
        w::field(lcd, 8, 224, 214, 230, 226, b"Last hits", &w::st(&BODY_B, SUB, BG, Align::Left));
    }
    let (st, c) = match () {
        _ if sc.held => ("held", AMBER),
        _ if rx => ("RX", GREEN),
        _ if sc.hit => ("hit", GREEN),
        _ => ("scanning", SUB),
    };
    let mut l = Buf::<32>::new();
    // running, the frequency and the position a few times a second at the most (`show`)
    let frame = dirty(app, 0, hash(&[&[rx as u8]]));
    let moved = d != Draw::Live || sc.paint || frame;
    if frame {
        card_frame(lcd, y, 92, if rx { GREEN } else { BLUE }, true);
        (1..5).for_each(|r| app.scope_hash[r].set(0));
    }
    l.push("SCAN · ".as_bytes());
    l.push(band(sc.f).as_bytes());
    if dirty(app, 1, hash(&[st.as_bytes()])) {
        app.scope_hash[13].set(0);
        canvas::banded(lcd, 8, y + 5, 224, 19, SURFACE, |b| {
            w::badge(b, 14, y + 8, a as u8, true, SURFACE);
            if rx && !sc.held {
                w::tag(b, 226, y + 7, b"RX", GREEN, SURFACE);
            } else {
                b.text4_aligned(226, y + 20, Align::Right, st.as_bytes(), &BODY, c, SURFACE);
            }
        });
    }
    if (moved || st != "scanning") && dirty(app, 13, hash(&[l.as_bytes()])) {
        w::field(lcd, 34, 100, y + 6, y + 24, y + 20, l.as_bytes(), &w::st(&BODY, SUB, SURFACE, Align::Left));
    }
    let f = app.shown(&Slot { f: sc.f, ..app.slots[a] });
    if moved && (dirty(app, 2, f) || sc.paint) {
        canvas::banded(lcd, 8, y + 25, 224, 44, SURFACE, |b| {
            w::freq(b, 15, 226, y + 64, f, &DIG_46, &DIG_28, FREQ, SUB, SURFACE);
        });
    }
    // the channel, and how strong it is
    l.clear();
    if let Some(c) = app.slots[a].chan.filter(|_| moved).and_then(|n| app.store.get(n)) {
        ferrite_app::slot::chan_label(c.num, &mut l);
        l.push(" · ".as_bytes());
        l.push(crate::store::trim(&c.name));
    }
    let s = if rx { w::s_text(app.live.rssi[a]) } else { Buf::new() };
    if moved && dirty(app, 3, hash(&[l.as_bytes()])) {
        w::field(lcd, 15, 170, y + 70, y + 88, y + 84, l.as_bytes(), &w::st(&BODY, TEXT, SURFACE, Align::Left));
    }
    if dirty(app, 4, hash(&[s.as_bytes(), &[rx as u8]])) {
        w::field(lcd, 185, 41, y + 70, y + 88, y + 84, s.as_bytes(), &w::st(&BODY_B, GREEN, SURFACE, Align::Right));
    }
    // SCAN-7: target, resume, position, hits, skips
    if moved {
        let mut v = [(); 5].map(|_| Buf::<32>::new());
        target(app, &mut v[0]);
        match rule(app) {
            // the zone's own, as Ferrite's screen has it
            (_, Some(ms)) if matches!(sc.dwell, 1..=254) => {
                let _ = uwrite!(v[1], "{} s", ms / 1000);
            }
            (code, _) => v[1].push(crate::labels::choice(Item::Resume, code.max(1) - 1).as_bytes()),
        }
        if !sc.chans {
            let end = if sc.preset == NO_PRESET { sc.hi } else { sc.hi - 1 };
            let _ = uwrite!(v[2], "{} to {} MHz", sc.lo / 100_000, end / 100_000);
        } else if sc.at == 0 {
            let _ = uwrite!(v[2], "{} of {}", sc.pos + 1, app.zlen(sc.zone));
        } else {
            v[2].push(b"-");
        }
        let _ = uwrite!(v[3], "{}", sc.hits);
        let _ = uwrite!(v[4], "{}", sc.skipped);
        for (i, k) in ["Target", "Resume", "Position", "Hits", "Skips"].iter().enumerate() {
            if dirty(app, 5 + i, hash(&[v[i].as_bytes()])) {
                w::kv(lcd, 122 + 18 * i as i32, 18, &w::KV_STATUS, k.as_bytes(), v[i].as_bytes(), TEXT, false, w::Cue::default());
            }
        }
    }
    // the last hits: how long ago, what, how long it lasted (SCAN-23.1), how strong
    for i in 0..SHOWN {
        let (h, y) = (hit_at(app, i), 232 + 18 * i as i32);
        let [ago, len] = h.map_or([Buf::new(), Buf::new()], |h| times(app, &h));
        let what = h.map_or(Buf::from(if i == 0 { b"None yet" } else { b"" }), |h| hit_name(app, &h));
        let s = h.map_or(Buf::new(), |h| w::s_text(h.dbm as i16));
        if dirty(app, 10 + i, hash(&[ago.as_bytes(), what.as_bytes(), len.as_bytes(), s.as_bytes()])) {
            for (x, wd, t, f, c, al) in [
                (8, 46, ago.as_bytes(), &BODY, SUB, Align::Left),
                (54, 104, what.as_bytes(), &BODY, TEXT, Align::Left),
                (158, 40, len.as_bytes(), &BODY, SUB, Align::Right),
                (200, 32, s.as_bytes(), &BODY_B, GREEN, Align::Right),
            ] {
                w::field(lcd, x, wd, y, y + 18, y + 13, t, &w::st(f, c, BG, al));
            }
        }
    }
}

/// SCAN-7.1: "Zone NAME +25", the digits that added them (more than four: how many); a preset's name; "Band 2 m".
fn target(app: &App, out: &mut Buf<32>) {
    let s = &app.scan;
    if let Some(p) = app.store.preset(s.preset) {
        return out.push(p.name.as_bytes());
    }
    if !s.chans {
        out.push(b"Band ");
        return out.push(band(s.lo).as_bytes());
    }
    let mut more = Buf::<12>::new();
    match s.zones.count_ones() {
        0 => {}
        n @ 5.. => {
            let _ = uwrite!(more, " +{} zones", n);
        }
        _ => {
            more.push(b" +");
            for z in (0..10u8).filter(|z| s.zones & 1 << z != 0) {
                more.push(&[b'0' + (z + 1) % 10]);
            }
        }
    }
    let name = crate::chans::zone_name(app, s.zone);
    if s.zone < app.store.zones() {
        out.push(b"Zone ");
    }
    let room = w::kv_value_w(&w::KV_STATUS, b"Target") - text4_width(out.as_bytes(), &BODY) - text4_width(more.as_bytes(), &BODY);
    out.push(w::fit(name.as_bytes(), &BODY, room));
    out.push(more.as_bytes());
}
