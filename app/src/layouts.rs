//! Home's other layouts (Ferrite's layouts.rs, HOME-3), chosen with MENU 0 7 2. Only the drawing differs: the keys, the
//! hints and the notes are home's in every layout. Each region is drawn when what it shows changed, as the band scope's
//! are (the two are never up together).
//!
//! **Single + scope:** the active slot large, with its settings and its signal; a small band scope around it; the other
//! slots a line each. The strip has the one receiver only while Battery Save rests it anyway ([`strip`]).
//!
//! **Watch + activity:** three equal cards, each with its last minute: a mark for every 1.9 s in which the slot heard a
//! signal or was keyed, the newest at the right.
use crate::draw::*;
use crate::home::{card, head, line, middle, rds_under, shift_or_step, slot_name, state_words};
use crate::model::*;
use crate::scope::{dirty, graph, hash, Graph};
use crate::{labels, App, Screen};
use ferrite_ui::canvas;
use ferrite_ui::fonts::BODY;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Ferrite's ACT_BUCKETS and ACT_MS: the last minute in 32 parts.
const BUCKETS: i32 = 32;
const ACT_MS: u32 = 1875;

/// Each slot's last minute, a bit a part, bit 0 the one now; and which part that is.
#[derive(Clone, Copy)]
pub(crate) struct Act {
    heard: [u32; SLOTS],
    at: u16,
}

impl Act {
    pub(crate) const NEW: Act = Act { heard: [0; SLOTS], at: 0 };
}

/// Each slot's last minute kept, whatever is on the screen. Heard is a signal (SQL-13.1): not a squelch held open by the
/// monitor or by level 0.
pub(crate) fn tick(app: &mut App) {
    let at = (app.now / ACT_MS) as u16;
    let gone = at.wrapping_sub(app.act.at) as u32;
    app.act.at = at;
    let on = app.cur().s == Screen::Home && app.vals[Item::Layout as usize] == 2;
    for k in 0..SLOTS {
        let signal = app.live.rx[k] && app.slots[k].sq > 0 && app.monitor() & 1 << k == 0;
        let keyed = app.live.tx_state == 1 && k == app.active as usize;
        let a = &mut app.act.heard[k];
        let now = a.checked_shl(gone).unwrap_or(0) | (signal || keyed) as u32;
        app.live_dirty |= on && now != *a;
        *a = now;
    }
}

/// The strip: Ferrite's 56 bars of 4 px, 4 kHz and 10 ms a point.
const BARS: usize = 56;
const STEP: u32 = 400;
/// Where its bars stand.
const TOP: i32 = 174;
const BASE: i32 = 234;

/// What the strip has the receiver sweep, or why it can't (said in its place, as Ferrite does). There is one receiver, so
/// the radio side sweeps only while Battery Save has it asleep: a call is then heard as it is without the strip, 15 ms later
/// at the most (the bar in hand, the retune home). Whatever keeps the receiver on keeps the strip off.
fn sweep(app: &App) -> Result<ScopeReq, &'static str> {
    let sl = app.slots[app.active as usize].air();
    Err(if !bk_receives(sl.f, sl.mode) {
        ""
    } else if app.off & 1 << app.active != 0 {
        "Scope off: the slot is off"
    } else if app.scan.on {
        "Scope off: scanning"
    } else if app.zones_on() {
        "Scope off: Watch on Zones"
    } else if app.live.listening {
        "Scope off: Console listens"
    } else if app.vals[Item::BattSave as usize] == 0 {
        "Scope off: needs Battery Save"
    } else {
        return Ok(ScopeReq { centre: sl.f, step: STEP, n: BARS as u8, dwell: 100, mode: sl.mode, listen: None });
    })
}

/// The strip's sweep, for the radio side to do while the receiver rests; None while the strip isn't to be seen.
pub(crate) fn strip(app: &App) -> Option<ScopeReq> {
    if app.cur().s == Screen::Home && app.vals[Item::Layout as usize] == 1 && !app.dark() && !app.low_power() { sweep(app).ok() } else { None }
}

/// Single + scope: home's own large card for the active slot, its step and squelch under it (Ferrite's layout has them
/// among the settings), the strip, the other slots.
pub(crate) fn single(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let a = app.active;
    let sl = &app.slots[a as usize];
    // (its regions: two of 0 to 5)
    card(app, lcd, a, 25, d);
    let mut left = Buf::<32>::new();
    let mut right = Buf::<12>::new();
    if sl.mode == 6 {
        if app.live.snr > 0 {
            let _ = ufmt::uwrite!(left, "{} dBuV \u{b7} SNR {} dB", app.live.rssi[a as usize] + 107, app.live.snr);
        }
        right.push(if app.live.stereo { b"STEREO" } else { b"" });
    } else {
        left.push(b"Step ");
        left.push(labels::choice(Item::Step, sl.step_now()).as_bytes());
        if !sl.hf() {
            let _ = ufmt::uwrite!(right, "Squelch {}", sl.sq);
        }
    }
    line(app, lcd, 13, 165, false, None, (left.as_bytes(), SUB), right.as_bytes(), (&BODY, SUB));
    // the strip and its frequencies under it; or its frame, and why there is none
    let l = &app.live.scope;
    let (f, note) = match sweep(app) {
        Ok(q) if l.n == q.n && l.centre == q.centre => (q.centre, ""),
        Ok(_) => (0, "Scope: after 10 s of quiet"),
        Err(why) => (0, why),
    };
    if dirty(app, 12, hash(&[&f.to_le_bytes(), note.as_bytes()])) {
        canvas::banded(lcd, 8, TOP, 224, 252 - TOP, BG, |b| {
            if f == 0 {
                b.frame_r(8, TOP, 224, BASE + 1 - TOP, 1, LINE);
                b.text4_aligned(W / 2, 208, Align::Center, note.as_bytes(), &BODY, SUB, BG);
            } else {
                b.fill(8, BASE, 224, 1, LINE);
                b.text4(8, 248, b"-112k", &BODY, SUB, BG);
                b.text4_aligned(W / 2, 248, Align::Center, w::freq3(f).as_bytes(), &BODY, SUB, BG);
                b.text4_aligned(232, 248, Align::Right, b"+112k", &BODY, SUB, BG);
            }
        });
        app.scope_hash[6..12].iter().for_each(|c| c.set(0));
    }
    if f != 0 {
        // on Ferrite's scale, -130 to -40 dBm
        graph(app, lcd, &Graph { r: 6, x: 8, top: TOP, over: 0, base: BASE, bars: &l.bars[..BARS], bw: 4, lo: 30, hi: 120, line: 0, marker: BARS, heard: None });
    }
    for (i, s) in (0..SLOTS as u8).filter(|&s| s != a).enumerate() {
        let sl = &app.slots[s as usize];
        let mut t = Buf::<32>::from(w::freq3(app.shown(sl)).as_bytes());
        t.push(" \u{b7} ".as_bytes());
        match slot_name(app, s) {
            Some(n) => t.push(crate::store::trim(&n)),
            None => t.push(band(sl.f).as_bytes()),
        }
        let (st, sc) = state_words(app, s);
        line(app, lcd, 14 + i, 270 + 21 * i as i32, false, Some(s), (t.as_bytes(), SUB), st.as_bytes(), (&BODY, sc));
    }
}

/// Watch + activity.
pub(crate) fn activity(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    for s in 0..SLOTS as u8 {
        let (k, y, r) = (s as usize, 25 + 82 * s as i32, 5 * s as usize);
        let sl = &app.slots[k];
        let active = s == app.active;
        let border = if active { BLUE } else if app.live.rx[k] { GREEN } else { LINE };
        if d == Draw::Full {
            card_frame(lcd, y, 76, border, active);
        }
        if dirty(app, r, border as u32 | 1 << 16) {
            w::card_border(lcd, 6, y, 228, 76, border, active, BG);
        }
        head(app, lcd, r + 1, y + 17, true, s, true);
        if d != Draw::Live {
            let (name, f) = (slot_name(app, s), app.shown(sl));
            let mut right = Buf::<12>::new();
            // the mode, then in Ferrite's column (HOME-4) the tone, the shift after it; a scan's last hit; a broadcast's text
            let mut sub = Buf::<80>::new();
            let mut end = if sl.hf() { "RX" } else { labels::choice(Item::Power, sl.power) };
            sub.push(mode_name(sl.mode).as_bytes());
            while sub.len() < 5 {
                sub.push(b" ");
            }
            if active && app.scan.on {
                let _ = ufmt::uwrite!(right, "{} hits", app.scan.hits);
                end = "";
                if let Some(h) = crate::scan::hit_at(app, 0).filter(|h| h.f != sl.f) {
                    sub.push(b"last ");
                    sub.push(w::freq3(h.f).as_bytes());
                }
            } else {
                if name.is_some() {
                    right = w::freq3(f);
                }
                if sl.mode == 6 {
                    end = "";
                    if active {
                        sub.push(rds_under(app, &name).0);
                        end = if app.live.stereo { "STEREO" } else { "" };
                    }
                } else {
                    let tone = card_tone(sl.sent_tone(), sl.heard_tone());
                    sub.push(tone.as_bytes());
                    sub.push(if tone.is_empty() { b"" } else { b"  " });
                    sub.push(shift_or_step(sl).as_bytes());
                }
            }
            middle(lcd, f, &name, right.as_bytes(), y + 22, 24, y + 42, y + 44);
            line(app, lcd, r + 3, y + 58, true, None, (sub.as_bytes(), SUB), end.as_bytes(), (&BODY, SUB));
        }
        let act = app.act.heard[k];
        if dirty(app, r + 4, hash(&[&act.to_le_bytes()])) {
            let by = y + 62;
            canvas::banded(lcd, 14, by, W - 28, 11, SURFACE, |b| {
                for i in 0..BUCKETS {
                    let x = 28 + (BUCKETS - 1 - i) * 6;
                    if act & 1 << i != 0 {
                        b.fill(x, by, 4, 10, w::slot_colour(s));
                    } else {
                        b.fill(x, by + 9, 2, 1, DIM);
                    }
                }
            });
        }
    }
}
