//! Tone search (Ferrite's, manual chapter 22, TSRCH-1 to TSRCH-9; MENU 0 3 5): the active slot heard with its
//! sub-tone detectors in scan, the tone found or "Searching" with the time, the last hits. MENU (OK) sets the RX
//! tone, then asks before setting TX too (TSRCH-4); on a channel the tone is loaded into the slot, not saved, and #
//! saves it into the channel's record (TSRCH-9). EXIT leaves the tones as they were (TSRCH-5). Ferrite's own search
//! (`ferrite_core::tonesearch`) decides what is found, on the radio side.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Screen};
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const HITS: usize = 4;

/// The sub-tone detectors' set-up for the search, on the radio side.
///
/// Ferrite's since 0.9.19 (TSRCH-3, its issue 812) is used first: CTCSS mode and a wide lock threshold, measured there on a
/// BK4829 from 67 to 250 Hz. The one before it, of the BK4819's drivers, was proven on this radio, but from 203.5 Hz up it
/// finds nothing or half the tone: it has its turn when a carrier has been there [`TURN_MS`] and the first found nothing.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Detect {
    old: bool,
    /// Since when a carrier has been there.
    from: u32,
}

const TURN_MS: u32 = 2_000;

impl Detect {
    pub const NEW: Detect = Detect { old: false, from: 0 };

    /// A reading's time; whether the detectors are to be set up anew.
    pub fn step(&mut self, now: u32, carrier: bool, found: bool) -> bool {
        if !carrier {
            self.from = now;
        }
        let was = self.old;
        self.old = carrier && (was || !found && now.wrapping_sub(self.from) >= TURN_MS);
        self.old != was
    }

    /// REG_51, REG_52 (when to lock and let go) and REG_07 (the DCS bit rate, 134.4 Hz).
    pub const fn regs(self) -> [(u8, u16); 3] {
        let (mode, lock) = if self.old { (0x0300, 0x0292) } else { (1 << 12 | 51, 1 << 12 | 18 << 6 | 26) };
        [(0x51, mode), (0x52, lock), (0x07, 0x0AD7)]
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Hit {
    pub tone: u16,
    pub at: u32,
    pub rssi: i16,
}

#[derive(Clone, Copy)]
pub(crate) struct ToneSearch {
    /// The RX tone is set and the screen asks about TX (TSRCH-4).
    pub ask_tx: bool,
    pub t0: u32,
    /// The tones heard, newest first.
    pub hits: [Hit; HITS],
}

impl ToneSearch {
    pub(crate) const fn new() -> Self {
        ToneSearch { ask_tx: false, t0: 0, hits: [Hit { tone: 0, at: 0, rssi: 0 }; HITS] }
    }
}

/// MENU 0 3 5 (TSRCH-1): search on the active slot. Not on one the broadcast receiver plays: only BK-A has the
/// sub-tone detectors, and it would search for ever.
pub(crate) fn open(app: &mut App) {
    let s = app.slots[app.active as usize];
    if si_receives(s.f, s.mode) || !bk_receives(s.f, s.mode) {
        return app.note("No tone search", "on broadcast");
    }
    app.tsearch = ToneSearch { t0: app.now, ..ToneSearch::new() };
    if app.scan.on {
        crate::scan::stop(app);
    }
    app.go(Screen::ToneSearch);
}

/// While the screen searches (not while it asks about TX): the radio side's detectors in scan on the active slot.
pub(crate) fn searching(app: &App) -> bool {
    app.cur().s == Screen::ToneSearch && !app.tsearch.ask_tx
}

/// The radio side's newest finding into the hits (a new tone first; the same one renewed).
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    let t = app.live.tone_found;
    if t == 0 || app.tsearch.ask_tx {
        return;
    }
    let rssi = app.live.rssi[app.active as usize];
    let h = &mut app.tsearch.hits;
    if h[0].tone == t {
        (h[0].at, h[0].rssi) = (app.now, rssi);
    } else {
        h.copy_within(0..HITS - 1, 1);
        h[0] = Hit { tone: t, at: app.now, rssi };
        app.part = true;
        app.hints_dirty = true;
    }
    app.live_dirty = true;
}

fn found(app: &App) -> u16 {
    app.tsearch.hits[0].tone
}

/// The tone it sends, or listens for: reversed, the channel's other one.
fn set_tone(app: &mut App, t: u16, tx: bool) {
    let s = &mut app.slots[app.active as usize];
    if tx != s.reverse {
        s.tone = t;
    } else {
        s.rx_tone = t;
    }
}

/// One level back with what was set; on a channel, that it wasn't saved (TSRCH-9).
fn applied(app: &mut App, what: &str) {
    let ch = app.slots[app.active as usize].chan.is_some();
    app.back();
    app.note(what, if ch { "loaded, not saved" } else { "" });
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let t = found(app);
    let ask = app.tsearch.ask_tx;
    match ev {
        Ev::Short(Key::Menu) if !ask && t != 0 => {
            set_tone(app, t, false);
            app.tsearch.ask_tx = true;
            app.part = true;
            app.hints_dirty = true;
        }
        Ev::Short(Key::Menu) if ask => {
            set_tone(app, t, true);
            applied(app, "RX and TX tone set");
        }
        Ev::Short(Key::Exit) if ask => applied(app, "RX tone set"),
        // TSRCH-9: on a channel # saves the found tone into its record (TX too if just set)
        Ev::Short(Key::Hash) if t != 0 && app.slots[app.active as usize].chan.is_some() => {
            if !ask {
                set_tone(app, t, false);
            }
            let sl = app.slots[app.active as usize];
            if let Some(mut c) = sl.chan.and_then(|n| app.store.get(n)) {
                c.cfg.rx_tone = sl.rx_tone;
                c.cfg.tx_tone = sl.tone;
                let r = app.store.put(c);
                app.back();
                match r {
                    Ok(()) => app.note("Tone saved", "in the channel"),
                    Err(e) => app.note("Not saved", e),
                }
            }
        }
        // TSRCH-5: the tones unchanged
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => app.back(),
        _ => {}
    }
}

/// "100.0" or "023" for the digit font, and what it is.
fn tone_parts(t: u16, d: &mut Buf<16>, kind: &mut Buf<16>) {
    d.clear();
    kind.clear();
    if t & 0x8000 == 0 {
        let _ = uwrite!(d, "{}.{}", t / 10, t % 10);
        kind.push(b"CTCSS, Hz");
    } else {
        let c = t & 0x1FF;
        let _ = uwrite!(d, "{}{}{}", c >> 6, (c >> 3) & 7, c & 7);
        kind.push(if t & 0x4000 != 0 { b"DCS, inverted" as &[u8] } else { b"DCS, normal" });
    }
}

fn or_none(t: u16) -> Buf<8> {
    let b = tone_text(t);
    if b.is_empty() { Buf::from(b"none" as &[u8]) } else { b }
}

/// Ferrite's drawing (ui/rt950/probe.rs render_tone_search).
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let a = app.active;
    let sl = app.slots[a as usize];
    let rssi = app.live.rssi[a as usize];
    let open = app.live.rx[a as usize];
    // the slot card: letter, what it is, the signal; the frequency
    let (y, h) = (25, 70);
    if d == Draw::Full {
        lcd.fill(6, y, W - 12, h, BG);
        lcd.fill_r(6, y, W - 12, h, 3, SURFACE);
        lcd.frame_r(6, y, W - 12, h, 3, BLUE);
        w::freq(lcd, 15, W - 14, y + 60, sl.f, &DIG_46, &DIG_28, TEXT, SUB, SURFACE);
    }
    let mut head = Buf::<28>::new();
    head_text(&app.store, &sl, &mut head);
    let st = w::s_text(rssi);
    canvas::banded(lcd, 8, y + 4, W - 16, 22, SURFACE, |b| {
        w::badge(b, 14, y + 8, a, true, SURFACE);
        w::field(b, 34, W - 100, y + 7, y + 24, y + 20, w::fit_name(head.as_bytes(), &BODY, W - 100), &w::st(&BODY, SUB, SURFACE, Align::Left));
        w::field(b, W - 66, 52, y + 7, y + 24, y + 20, st.as_bytes(), &w::st(&BODY_B, if open { GREEN } else { DIM }, SURFACE, Align::Right));
    });
    // the result, or "Searching" and the time (TSRCH-2)
    let t = found(app);
    let (mut dg, mut kind) = (Buf::<16>::new(), Buf::<16>::new());
    if t != 0 {
        tone_parts(t, &mut dg, &mut kind);
    } else {
        kind.push(b"Searching ");
        let mut m = Buf::<16>::new();
        mmss(&mut m, app.now.wrapping_sub(app.tsearch.t0) / 1000);
        kind.push(m.as_bytes());
    }
    canvas::banded(lcd, 0, 100, 240, 60, BG, |lcd| {
        if t != 0 {
            w::field(lcd, 8, 224, 102, 118, 114, b"Found", &w::st(&UI_12, SUB, BG, Align::Left));
            lcd.text4(8, 152, dg.as_bytes(), &DIG_46, GREEN, BG);
            let x = 8 + text4_width(dg.as_bytes(), &DIG_46) + 8;
            w::field(lcd, x, 232 - x, 138, 155, 151, kind.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
        } else {
            w::field(lcd, 8, 224, 120, 140, 134, kind.as_bytes(), &w::st(&UI_12B, AMBER, BG, Align::Left));
            w::field(lcd, 8, 224, 140, 156, 152, b"Listening for CTCSS and DCS", &w::st(&UI_12, SUB, BG, Align::Left));
        }
    });
    // the slot's tones now; while asking, the question
    let mut now = Buf::<40>::new();
    if app.tsearch.ask_tx {
        now.push(b"RX set. Set the TX tone too?");
    } else {
        let _ = uwrite!(now, "Now: RX {} \u{b7} TX {}", core::str::from_utf8(or_none(sl.heard_tone()).as_bytes()).unwrap_or(""), core::str::from_utf8(or_none(sl.sent_tone()).as_bytes()).unwrap_or(""));
    }
    w::field(lcd, 8, 224, 162, 180, 175, now.as_bytes(), &w::st(&UI_12, if app.tsearch.ask_tx { AMBER } else { SUB }, BG, Align::Left));
    if d == Draw::Full {
        lcd.fill(0, 184, 240, 1, LINE);
    }
    // the last hits, once two different tones were heard (one would repeat the result)
    if app.tsearch.hits[1].tone != 0 {
        w::field(lcd, 8, 224, 190, 206, 202, b"Last hits", &w::st(&UI_12B, SUB, BG, Align::Left));
        for (i, h) in app.tsearch.hits.iter().enumerate() {
            let ry = 208 + 18 * i as i32;
            let (mut ag, mut sig) = (Buf::<16>::new(), Buf::<4>::new());
            let tt = if h.tone != 0 { tone_text(h.tone) } else { Buf::new() };
            if h.tone != 0 {
                crate::counter::ago(app.now.wrapping_sub(h.at), &mut ag);
                sig = w::s_text(h.rssi);
            }
            canvas::banded(lcd, 0, ry, 240, 18, BG, |b| {
                w::field(b, 8, 56, ry, ry + 18, ry + 13, ag.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
                w::field(b, 64, 120, ry, ry + 18, ry + 13, tt.as_bytes(), &w::st(&UI_12, TEXT, BG, Align::Left));
                w::field(b, 190, 42, ry, ry + 18, ry + 13, sig.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Right));
            });
        }
    }
    if sl.chan.is_some() && d == Draw::Full {
        w::field(lcd, 8, 224, 282, 296, 293, b"On a channel: MENU loads, # saves", &w::st(&UI_12, DIM, BG, Align::Left));
    }
}
