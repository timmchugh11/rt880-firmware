//! Scan (Ferrite's B9): the active slot steps through the band or its zone, stops on a hit, and goes on by the resume rule.
//!
//! **Resume (SCAN-5):** the zone's own rule, else the radio's (MENU 0 1 2): so many seconds after the signal goes (a
//! signal back in that time starts them again), Carrier drop (2 s), or Stop on hit. A zone's Dwell, which Ferrite 0.9.17
//! stores and never reads, is here what its editor calls it, the wait before resuming: it takes the place of the rule's
//! time.
//!
//! **Priority (SCAN-12):** a channel scan looks at its priority channels every so many seconds (MENU 0 1 3): the zone's
//! two, then the channels flagged Priority. As Ferrite does it, during a call too, and this radio has one receiver: the
//! sound has a gap each time, by the scan's times about 0.15 s for one channel, 0.08 s more for each other, and as long
//! as the call's own tone takes to be heard again (Off in the menu, or no priority channels: none). Only the receiver
//! goes there ([`crate::App::scan_look`]); the slot stays where it is unless something is heard.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Screen};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ferrite_app::chan::{FLAG_PRIORITY, FLAG_SKIP};
use ferrite_core::scan::{Resume, PRIO_MAX, RESUME_WAIT_MS, TONE_WAIT_DCS_MS};

#[derive(Clone, Copy)]
pub(crate) struct Scan {
    pub on: bool,
    /// Where it is.
    pub f: u32,
    /// A VFO scan's range and step.
    pub lo: u32,
    pub hi: u32,
    pub step: u32,
    pub up: bool,
    /// MENU: held where it is.
    pub held: bool,
    /// Stopped on a hit, and when it was last heard.
    pub hit: bool,
    heard: u32,
    /// When it moved here (a step the radio gives no verdict on moves on after VERDICT_MS).
    pub since: u32,
    pub hits: u16,
    pub last: [u32; 3],
    /// A channel scan: the zone, and where in it.
    pub chans: bool,
    pub zone: u16,
    pub pos: u16,
    /// The zone's own resume rule and Dwell (0 and 255: the radio's).
    resume: u8,
    pub dwell: u8,
    /// A step not shown yet, when one last was, and the next live drawing to show it.
    pub moved: bool,
    pub shown: u32,
    pub paint: bool,
    /// The priority channels' numbers (0xFFFF none), and when they were last looked at.
    pub prio: [u16; PRIO_MAX],
    prio_at: u32,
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
            up: true,
            held: false,
            hit: false,
            heard: 0,
            since: 0,
            hits: 0,
            last: [0; 3],
            chans: false,
            zone: 0,
            pos: 0,
            resume: 0,
            dwell: 255,
            moved: false,
            shown: 0,
            paint: false,
            prio: [u16::MAX; PRIO_MAX],
            prio_at: 0,
            look: None,
            from: Slot { f: 0, mode: 0, sq: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 0, chan: None },
        }
    }
}

/// A step the radio says nothing about this long (it can't receive there) is passed.
const VERDICT_MS: u32 = 2500;
/// A priority look that interrupts a call waits this long at the most: a carrier there without its tone (a scan's step
/// gives it a second) would leave the call unheard. Ferrite's longest wait for a tone, after the retune's settle.
const LOOK_MS: u32 = TONE_WAIT_DCS_MS + 50;

/// A VFO scan's range: the band plan's piece the slot is in (PMR446, 2 m, 70 cm, airband, marine), else 1 MHz
/// either side, inside what BK-A receives.
fn range(f: u32) -> (u32, u32) {
    const PLAN: [(u32, u32); 6] = [
        (44_600_000, 44_620_000),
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
    let a = app.active;
    if app.scan.on {
        // MENU 8 while it runs: its screen, not a second start from the step it is on
        return if app.cur().s != Screen::Scan { app.go(Screen::Scan) };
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
    let mut s = Scan::new();
    s.on = true;
    s.from = sl;
    s.since = app.now;
    s.f = sl.f;
    match sl.chan.and_then(|n| app.store.get(n)) {
        Some(c) => {
            let n = app.store.zone_len(c.zone);
            if n < 2 {
                return app.note("Nothing to scan", "one channel in the zone");
            }
            s.chans = true;
            s.zone = c.zone;
            s.pos = app.store.place_of(c.zone, c.num).unwrap_or(0) as u16;
            let own = app.store.zone_cfg(c.zone);
            (s.resume, s.dwell) = (own.resume, own.dwell);
            (s.prio, s.prio_at) = (priorities(app, c.zone, own.pri), app.now);
        }
        None => {
            let (lo, hi) = range(sl.f);
            (s.lo, s.hi, s.step) = (lo, hi, STEP_F[sl.step_now() as usize]);
        }
    }
    // a latched monitor would hold the receiver open on every step
    app.monitor &= !(1 << a);
    app.scan = s;
    app.push(Cmd::Scan(true));
    app.go(Screen::Scan);
    next(app);
}

/// SCAN-6: stop. Stopped on a hit the slot stays there; between hits it goes back where it was.
pub(crate) fn stop(app: &mut App) {
    let a = app.active as usize;
    if !app.scan.hit {
        app.slots[a] = app.scan.from;
        let sl = app.slots[a];
        app.push(Cmd::Tune { slot: a as u8, f: sl.f, mode: sl.mode });
    }
    app.scan.on = false;
    app.scan.hit = false;
    app.push(Cmd::Scan(false));
    if app.cur().s == Screen::Scan {
        app.back();
    } else {
        app.full = true;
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
    if app.scan.hit {
        app.scan.hit = false;
        next(app);
    }
    app.part = true;
}

/// SCAN-11: \* leaves the hit.
pub(crate) fn skip(app: &mut App) {
    if app.scan.hit {
        app.scan.hit = false;
        app.part = true;
        next(app);
    }
}

/// SCAN-17: # on a hit marks the channel Skip (CHAN-4): no scan stops there again, and this one goes on.
fn skip_always(app: &mut App) {
    let c = app.slots[app.active as usize].chan.and_then(|n| app.store.get(n)).filter(|_| app.scan.hit);
    let Some(mut c) = c else {
        return if app.scan.hit { app.note("No skip list", "* skips it once") } else { app.note("Nothing to skip", "") };
    };
    c.set_scan(1); // Skip alone: a record with Priority too reads as Priority
    if crate::chans::put(app, c) {
        let mut l = Buf::<32>::new();
        ferrite_app::slot::chan_label(c.num, &mut l);
        l.push(b" skipped");
        app.note_buf(core::str::from_utf8(l.as_bytes()).unwrap_or(""), b"for every scan");
        skip(app);
    }
}

/// The next step: the zone's next channel, or the next frequency in the range.
fn next(app: &mut App) {
    let a = app.active;
    app.scan.look = None;
    let s = app.scan;
    if s.chans {
        let n = app.store.zone_len(s.zone) as i32;
        if n == 0 {
            return stop(app);
        }
        // v0.43: past channels marked Skip (CHAN-4)
        let mut pos = s.pos;
        let mut num = None;
        for _ in 0..n {
            pos = (pos as i32 + if s.up { 1 } else { -1 }).rem_euclid(n) as u16;
            match app.store.nth(s.zone, pos as usize) {
                Some(c) if c.flags & FLAG_SKIP == 0 => {
                    num = Some(c.num);
                    break;
                }
                _ => {}
            }
        }
        app.scan.pos = pos;
        if let Some(num) = num {
            crate::chans::tune(app, a, num);
        }
        app.scan.f = app.slots[a as usize].f;
    } else {
        let f = if s.step == STEP_833 {
            // the airband's channels, round the range
            match stepped(s.f, s.step, if s.up { 1 } else { -1 }) {
                f if f >= s.hi => stepped(s.lo, s.step, 0),
                f if f < s.lo => stepped(s.hi, s.step, -1),
                f => f,
            }
        } else {
            let span = (s.hi - s.lo).max(s.step);
            let off = s.f.saturating_sub(s.lo) % span;
            s.lo + if s.up { (off + s.step) % span } else { (off + span - s.step % span) % span }
        };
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

/// SCAN-12: zone `z`'s priority channels: its `own` two, wherever they are, then its channels flagged Priority in order.
fn priorities(app: &App, z: u16, own: [Option<u16>; 2]) -> [u16; PRIO_MAX] {
    let mut out = [u16::MAX; PRIO_MAX];
    let flagged = app.store.in_zone(z).filter(|c| c.flags & FLAG_PRIORITY != 0 && !own.contains(&Some(c.num))).map(|c| c.num);
    for (o, n) in out.iter_mut().zip(own.into_iter().flatten().chain(flagged)) {
        *o = n;
    }
    out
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
        let skip = c.flags & FLAG_SKIP != 0 && c.zone == app.scan.zone;
        if skip || !bk_receives(sl.f, sl.mode) || (sl.f, sl.rx_tone) == (here.air().f, here.air().rx_tone) {
            continue;
        }
        app.scan.look = Some((k, app.now, sl));
        return true;
    }
    false
}

/// The step shown, once the receiver is listening there (drawing it first would hold the retune up), and a few times a
/// second at the most: each step drawn whole, twice, made a step 250 ms with the screen lit and 75 with it dark.
const SHOW_MS: u32 = 250;

fn show(app: &mut App) {
    let s = &mut app.scan;
    if s.moved && app.now.wrapping_sub(s.shown) >= SHOW_MS {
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
    if !app.scan.on || app.scan.held {
        return;
    }
    let now = app.now;
    let sl = app.scan.look.map_or_else(|| app.slots[app.active as usize].air(), |l| l.2);
    let verdict = match app.live.heard {
        Some((f, t, h)) if f == sl.f && t == sl.rx_tone => Some(h),
        _ => None,
    };
    if let Some((k, since, _)) = app.scan.look {
        match verdict {
            // heard: a hit there, and the scan goes on from there when it is one of the zone's
            Some(true) => {
                let n = app.scan.prio[k as usize];
                app.scan.look = None;
                if let Some(p) = app.store.place_of(app.scan.zone, n) {
                    app.scan.pos = p as u16;
                }
                crate::chans::tune(app, app.active, n);
                app.scan.f = app.slots[app.active as usize].f;
                hit(app);
            }
            None if now.wrapping_sub(since) < if app.scan.hit { LOOK_MS } else { VERDICT_MS } => {}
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
        }
        match rule(app).1 {
            // Stop on hit: the scan has ended here, and looks nowhere else
            None => {}
            Some(ms) if now.wrapping_sub(app.scan.heard) >= ms => {
                app.scan.hit = false;
                app.part = true;
                next(app);
            }
            Some(_) => {
                look_due(app);
            }
        }
        return;
    }
    match verdict {
        Some(true) => hit(app),
        None if now.wrapping_sub(app.scan.since) < VERDICT_MS => show(app),
        // nothing there: on, the priority channels first when their time has come
        _ => {
            if !look_due(app) {
                next(app);
            }
        }
    }
}

/// A signal where the slot is: the scan stops there.
fn hit(app: &mut App) {
    let s = &mut app.scan;
    (s.hit, s.moved) = (true, false);
    s.hits = s.hits.saturating_add(1);
    s.last = [s.f, s.last[0], s.last[1]];
    s.heard = app.now;
    app.part = true;
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Down(Key::Up) => direction(app, true),
        Ev::Down(Key::Down) => direction(app, false),
        Ev::Short(Key::Star) => skip(app),
        Ev::Short(Key::Hash) => skip_always(app),
        Ev::Short(Key::Menu) => {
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

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let a = app.active;
    let sc = app.scan;
    let y = 25;
    if d == Draw::Full {
        card_frame(lcd, y, 96, BLUE, true);
    }
    // running: the frequency and the position alone
    let row = |lcd: &mut _, y: i32, k: &[u8], v: &[u8]| w::kv(lcd, y, 18, &w::KV_STATUS, k, v, TEXT, false, w::Cue::default());
    let mut pos = Buf::<24>::new();
    if sc.chans {
        let _ = ufmt::uwrite!(pos, "{} of {}", sc.pos + 1, app.store.zone_len(sc.zone));
    } else {
        let _ = ufmt::uwrite!(pos, "{} to {} MHz", sc.lo / 100_000, sc.hi / 100_000);
    }
    if d != Draw::Live || sc.paint {
        let f = app.shown(&app.slots[a as usize]);
        canvas::banded(lcd, 8, y + 20, 224, 58, SURFACE, |b| {
            w::freq(b, 14, 226, y + 72, f, &DIG_46, &DIG_28, FREQ, SUB, SURFACE);
        });
        if sc.chans || d != Draw::Live {
            row(lcd, 162, b"Position", pos.as_bytes());
        }
    }
    if d == Draw::Live {
        return;
    }
    let (st, stc) = if sc.held {
        ("held", AMBER)
    } else if sc.hit {
        ("hit", GREEN)
    } else {
        ("scanning", SUB)
    };
    let mut head = Buf::<24>::new();
    head.push("SCAN · ".as_bytes());
    head.push(band(sc.f).as_bytes());
    canvas::banded(lcd, 8, y + 3, 224, 16, SURFACE, |b| {
        w::badge(b, 14, y + 4, a, true, SURFACE);
        b.text4(34, y + 15, head.as_bytes(), &BODY, TEXT, SURFACE);
        b.text4_aligned(226, y + 15, Align::Right, st.as_bytes(), &BODY, stc, SURFACE);
    });
    let mut target = Buf::<16>::new();
    if sc.chans {
        target.push(crate::store::trim(&app.store.zone_name(sc.zone)));
    } else {
        target.push(b"Band ");
        target.push(band(sc.lo).as_bytes());
    }
    let mut hits = Buf::<8>::new();
    let _ = ufmt::uwrite!(hits, "{}", sc.hits);
    row(lcd, 126, b"Target", target.as_bytes());
    // the zone's own, as Ferrite's screen has it
    let mut resume = Buf::<12>::new();
    match rule(app) {
        (_, Some(ms)) if matches!(sc.dwell, 1..=254) => {
            let _ = ufmt::uwrite!(resume, "{} s", ms / 1000);
        }
        (code, _) => resume.push(RESUME[(code as usize).clamp(1, RESUME.len()) - 1].as_bytes()),
    }
    row(lcd, 144, b"Resume", resume.as_bytes());
    row(lcd, 180, b"Hits", hits.as_bytes());
    row(lcd, 198, b"Direction", if sc.up { b"Up" } else { b"Down" });
    canvas::banded(lcd, 0, 220, W, 78, BG, |b| {
        b.text4(8, 234, b"Last hits", &BODY_B, TEXT, BG);
        if sc.last[0] == 0 {
            b.text4(8, 254, b"None yet", &BODY, SUB, BG);
        } else {
            for (k, f) in sc.last.iter().enumerate() {
                if *f != 0 {
                    let t = w::freq3(*f);
                    b.text4(8, 254 + k as i32 * 17, t.as_bytes(), &BODY, TEXT, BG);
                }
            }
        }
    });
}
