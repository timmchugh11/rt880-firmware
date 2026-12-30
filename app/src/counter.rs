//! The frequency counter (Ferrite's, MENU 0 3 2, TSRCH-6 to TSRCH-11; KEY-22: SIDE2 held alone on home): the
//! strongest carrier nearby, from BK-A's frequency-scan mode on the radio side. # holds the reading shown (the
//! list keeps filling); MENU puts the active slot's VFO on it; EXIT back. Receive only. The RT-880's BK-A counts
//! through the band filter it is set to, so ▲▼ pick the band (VHF, UHF, 800 MHz); Ferrite's RT-950 has no such
//! choice. SIDE1 does nothing here (SQL-9.3: no audio to monitor).
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Screen};
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

pub const BANDS: [&str; 3] = ["VHF", "UHF", "800 MHz"];
/// A reading this close to the newest hit (10 Hz) is the same signal: the hit is renewed, not added.
const SAME: u32 = 300;
/// The newest hit counts as live (white) this long.
const LIVE_MS: u32 = 1500;
const HITS: usize = 5;

#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub f: Freq10,
    pub at: u32,
    pub rssi: i16,
}

#[derive(Clone, Copy)]
pub(crate) struct Counter {
    pub hold: bool,
    pub held: Freq10,
    pub held_rssi: i16,
    pub band: u8,
    pub hits: [Hit; HITS],
    /// The second the list's ages were last drawn at.
    pub drawn_s: u32,
}

impl Counter {
    pub(crate) const fn new() -> Self {
        Counter { hold: false, held: 0, held_rssi: 0, band: 0, hits: [Hit { f: 0, at: 0, rssi: 0 }; HITS], drawn_s: 0 }
    }

    /// What the screen shows: frequency (0: listening), level, and whether it is live (else the last hit's).
    fn shown(&self, now: u32) -> (Freq10, i16, bool) {
        if self.hold {
            return (self.held, self.held_rssi, true);
        }
        let h = self.hits[0];
        (h.f, h.rssi, h.f != 0 && now.wrapping_sub(h.at) < LIVE_MS)
    }
}

/// The band to count first: the active slot's.
pub(crate) fn open(app: &mut App) {
    if app.scan.on {
        crate::scan::stop(app);
    }
    let f = app.slots[app.active as usize].f;
    app.counter.band = if f < 24_000_000 { 0 } else if f < 80_000_000 { 1 } else { 2 };
    app.counter.hold = false;
    app.go(Screen::Counter);
}

/// TSRCH-17 (Ferrite 0.9.19's `counttone::channel`): the channel a reading is of: the airband's 25/3 kHz raster, else 2.5 kHz
/// below 300 MHz; from there the nearer of the 5 and 6.25 kHz ones (446.00625 beside 446.005), 5 kHz when it is as near.
fn channel(f: Freq10) -> Freq10 {
    let near = |step: u32| (f + step / 2) / step * step;
    match f / 100_000 {
        108..=136 => ((f * 3 + 1_250) / 2_500 * 5_000 + 3) / 6,
        0..=299 => near(250),
        _ => {
            let (a, b) = (near(500), near(625));
            if b.abs_diff(f) < a.abs_diff(f) { b } else { a }
        }
    }
}

/// A reading from the radio side (`Live::counted`) into the list; the ages redrawn each second.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    let now = app.now;
    if let Some((f, rssi)) = app.live.counted {
        let (f, c) = (channel(f), &mut app.counter);
        if c.hits[0].f != 0 && c.hits[0].f.abs_diff(f) < SAME {
            c.hits[0] = Hit { f, at: now, rssi };
        } else {
            c.hits.copy_within(0..HITS - 1, 1);
            c.hits[0] = Hit { f, at: now, rssi };
        }
        app.live_dirty = true;
    }
    if now / 1000 != app.counter.drawn_s {
        app.counter.drawn_s = now / 1000;
        app.live_dirty = true;
    }
}

/// 20 kHz (in 10 Hz), a hop of [`Seek`]: the wide filter's width, so nothing falls between two. How many: two up for one
/// down, 12 MHz above and 6 below.
const HOP: u32 = 2_000;
const HOPS: u16 = 900;
/// A signal to stop at, as REG_67 has it (half a dB each, 0 at -160 dBm): -52 dBm. A radio keyed close by reads -47, as
/// high as it goes; with none, up to -56 round 144 MHz, and a steady -57 at 450.025 MHz.
pub const STRONG: u16 = 216;
/// Its middle found from this many readings, 2.5 kHz apart: what is within 6 dB of the most.
const FINE: usize = 21;
const FINE_HOP: u32 = 250;
const TOP: u16 = 12;

/// What a [`Seek::step`] came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Go,
    /// A signal, its middle (10 Hz).
    Found(Freq10),
    End,
}

/// v0.78: from the chip's rough reading to the signal itself. BK-A's frequency scan reads low unless a radio is keyed
/// right beside it (measured with one on 446.006: 443.6 close by, 438.3 a few metres off, however long it counts and
/// wherever it is tuned), so the signal strength is looked at outwards from there, upwards first, until it stands out,
/// then round that for its middle.
#[derive(Clone, Copy, Debug)]
pub struct Seek {
    mid: Freq10,
    window: (Freq10, Freq10),
    k: u16,
    /// The last two that proved to be none, not to stop at again.
    skip: [Freq10; 2],
    /// Finding the middle: about where, which reading is next, how often it has moved.
    fine: Option<(Freq10, u8, u8)>,
    v: [u16; FINE],
}

impl Seek {
    pub fn new(rough: Freq10, window: (Freq10, Freq10)) -> Self {
        Seek { mid: rough / HOP * HOP, window, k: 0, skip: [0; 2], fine: None, v: [0; FINE] }
    }

    /// The one just found was none (nothing narrow there): on from it.
    pub fn none_there(&mut self, f: Freq10) {
        self.skip = [f, self.skip[0]];
    }

    /// Hops done.
    pub fn hops(&self) -> u16 {
        self.k
    }

    /// Hop `k`: the rough reading itself, then up, up, down.
    fn hop(&self, k: u16) -> Option<Freq10> {
        let j = k.checked_sub(1);
        let f = match j.map(|j| (j as u32 / 3, j % 3)) {
            None => self.mid,
            Some((n, 2)) => self.mid.checked_sub((n + 1) * HOP)?,
            Some((n, r)) => self.mid + (2 * n + 1 + r as u32) * HOP,
        };
        let near = |s: Freq10| s != 0 && s.abs_diff(f) < 10_000;
        ((self.window.0..self.window.1).contains(&f) && !(8_800_000..=10_800_000).contains(&f) && !self.skip.iter().any(|&s| near(s))).then_some(f)
    }

    /// One reading. `level`: REG_67 at a frequency, through the narrow filter or the wide one.
    pub fn step(&mut self, level: &mut dyn FnMut(Freq10, bool) -> u16) -> Step {
        if let Some((at, i, moved)) = self.fine {
            let from = at - FINE as u32 / 2 * FINE_HOP;
            self.v[i as usize] = level(from + i as u32 * FINE_HOP, true);
            self.fine = Some((at, i + 1, moved));
            if i as usize + 1 < FINE {
                return Step::Go;
            }
            self.fine = None;
            let most = self.v.iter().copied().max().unwrap_or(0);
            if most < STRONG {
                return Step::Go;
            }
            let edge = most - TOP;
            let a = self.v.iter().take_while(|&&v| v < edge).count();
            let b = FINE - 1 - self.v.iter().rev().take_while(|&&v| v < edge).count();
            // up against one side: it is further that way
            let on = match (a, b == FINE - 1) {
                (0, false) => at.wrapping_sub(HOP),
                (1.., true) => at + HOP,
                // the middle of where it crosses the edge on each side, in between two readings
                _ => {
                    let part = |out: usize, inn: usize| (self.v[inn] - edge) as u32 * FINE_HOP / (self.v[inn] - self.v[out]) as u32;
                    let lo = a as u32 * FINE_HOP - if a > 0 { part(a - 1, a) } else { 0 };
                    let hi = b as u32 * FINE_HOP + if b < FINE - 1 { part(b + 1, b) } else { 0 };
                    return Step::Found(from + (lo + hi) / 2);
                }
            };
            if moved < 8 {
                self.fine = Some((on, 0, moved + 1));
            }
            return Step::Go;
        }
        while self.k < HOPS {
            let f = self.hop(self.k);
            self.k += 1;
            if let Some(f) = f {
                if level(f, false) >= STRONG {
                    self.fine = Some((f, 0, 0));
                }
                return Step::Go;
            }
        }
        Step::End
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let c = &mut app.counter;
    match ev {
        // TSRCH-11: freeze the reading shown now (the newest hit), or release it
        Ev::Short(Key::Hash) => {
            (c.hold, c.held, c.held_rssi) = if c.hold { (false, 0, 0) } else { (true, c.hits[0].f, c.hits[0].rssi) };
            app.part = true;
            app.hints_dirty = true;
        }
        // TSRCH-7: the active slot's VFO to it (the held reading while held)
        Ev::Short(Key::Menu) => {
            let f = if c.hold { c.held } else { c.hits[0].f };
            if f == 0 {
                return app.note("Nothing heard yet", "");
            }
            if crate::chans::to_vfo(app, app.active, f) {
                app.home();
                let fq = w::freq3(f);
                app.note_buf("VFO set", fq.as_bytes());
            }
        }
        // the RT-880's band filter
        Ev::Down(Key::Up) | Ev::Down(Key::Down) => {
            let d = if ev == Ev::Down(Key::Up) { 1 } else { 2 };
            c.band = (c.band + d) % 3;
            app.part = true;
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// "now", "12 s", "3 min", "2 h".
pub(crate) fn ago(ms: u32, b: &mut Buf<16>) {
    let s = ms / 1000;
    let _ = if s < 2 {
        ufmt::uwrite!(b, "now")
    } else if s < 60 {
        ufmt::uwrite!(b, "{} s", s)
    } else if s < 3600 {
        ufmt::uwrite!(b, "{} min", s / 60)
    } else {
        ufmt::uwrite!(b, "{} h", s / 3600)
    };
}

/// Ferrite's drawing (ui/rt950/probe.rs render_counter), the band line the RT-880's own.
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let c = app.counter;
    let (f, rssi, live) = c.shown(app.now);
    if d != Draw::Live {
        w::field(lcd, 8, 170, 22, 40, 35, b"Strongest nearby signal", &w::st(&UI_12, SUB, BG, Align::Left));
        canvas::banded(lcd, 178, 22, 62, 18, BG, |lcd| {
            if c.hold {
                w::tag(lcd, 232, 23, b"HOLD", AMBER, BG);
            }
        });
        let mut band = Buf::<32>::from(b"Band ");
        band.push(BANDS[c.band as usize].as_bytes());
        band.push(" · UP/DOWN to change".as_bytes());
        w::field(lcd, 8, 224, 122, 140, 135, b"Key the other radio close by.", &w::st(&UI_12, SUB, BG, Align::Left));
        w::field(lcd, 8, 224, 140, 158, 153, band.as_bytes(), &w::st(&UI_12, TEXT, BG, Align::Left));
        lcd.fill(0, 164, 240, 1, LINE);
        w::field(lcd, 8, 224, 170, 186, 182, b"Last hits", &w::st(&UI_12B, SUB, BG, Align::Left));
    }
    canvas::banded(lcd, 0, 42, 240, 52, BG, |lcd| {
        if f == 0 {
            w::field(lcd, 8, 224, 56, 76, 70, b"Listening...", &w::st(&UI_12B, AMBER, BG, Align::Left));
        } else {
            w::freq(lcd, 8, 232, 88, f, &DIG_46, &DIG_28, if live { TEXT } else { SUB }, SUB, BG);
        }
    });
    let lit = if f == 0 { 0 } else { w::meter_level(rssi) };
    let st = if f == 0 { Buf::new() } else { w::s_text(rssi) };
    meter(lcd, 8, 106, lit, true, BG);
    w::field(lcd, 196, 36, 98, 116, 112, st.as_bytes(), &w::st(&UI_12B, TEXT, BG, Align::Right));
    for (i, h) in c.hits.iter().enumerate() {
        let ry = 188 + 18 * i as i32;
        let (mut a, mut t, mut sig) = (Buf::<16>::new(), Buf::<16>::new(), Buf::<4>::new());
        if h.f != 0 {
            ago(app.now.wrapping_sub(h.at), &mut a);
            t.push(w::freq3(h.f).as_bytes());
            sig = w::s_text(h.rssi);
        } else if i == 0 {
            t.push(b"None yet");
        }
        canvas::banded(lcd, 0, ry, 240, 18, BG, |lcd| {
            w::field(lcd, 8, 56, ry, ry + 18, ry + 13, a.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
            w::field(lcd, 64, 120, ry, ry + 18, ry + 13, t.as_bytes(), &w::st(&UI_12, TEXT, BG, Align::Left));
            w::field(lcd, 190, 42, ry, ry + 18, ry + 13, sig.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Right));
        });
    }
}
