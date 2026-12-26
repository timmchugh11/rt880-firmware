//! HF mode (Ferrite's, HF-1; MENU 0 3 3): 0.15 to 64 MHz on the active slot's receiver, everything else paused. AM, USB, LSB and
//! CW below 30 MHz are the SI4732's; FM from 18 MHz and AM from 30 MHz the BK4819's, as on a VFO on home.
//!
//! It has the active slot while it is on: the slot is on HF mode's own VFO, and goes back to where it was when it is left
//! (it is kept, and stored, as a scan's start is). So a scan and HF mode never run together. Its memory (each band's
//! frequency, mode, step and filter as they were left, the filter and AGC in use, the last ten frequencies) is Ferrite's
//! `HfMem`, in the range presets' part of the flash, written when HF mode is left.
//!
//! Keys, Ferrite's where the RT-880 has them: ▲▼ tune, SIDE1 the next band (held: the one before), SIDE2 the next mode, \* #
//! a narrower or wider filter, the digits a frequency, held 1 3 seek, 4 AGC, 7 the recent ones, 9 saves; for its ◀▶, SIDE1
//! with ▲▼, for its V/M, MENU, for the knob with SIDE2, SIDE2 with ▲▼ (1 MHz). Hold MENU opens the full menu: Ferrite's
//! page of options has only what a key does here. PTT doesn't transmit.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::hf::{band, band_edges, band_named, is_ssb, next, BANDS_N};
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::ranges::Job;
use crate::scope::{all_dirty, dirty, hash};
use crate::{chans, App, Screen};
use ferrite_core::txplan::Region;
use ferrite_app::screens::hf::{mode_name, RECENT};
use ferrite_core::strtab::nth;
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const BOTTOM: Freq10 = 15_000; // 150 kHz
const TOP: Freq10 = 6_400_000;
const FM_FROM: Freq10 = 1_800_000;
const AM: u8 = 2;
/// SIDE2's order: AM, USB, LSB, CW, FM.
const MODES: [u8; 5] = [AM, 3, 4, 5, 0];
/// How long SIDE2's row of modes shows (HF-12), and a frequency counts as used after (HF-28).
const PICK_MS: u32 = 1_500;
const USED_MS: u32 = 10_000;

/// HF mode's state; its memory is the settings' `hf`.
#[derive(Clone, Copy)]
pub(crate) struct Hf {
    pub on: bool,
    /// The slot it has. (Muted, it is heard while the mode lasts: `App::quiet`.)
    pub slot: u8,
    /// A frequency being typed: how many digits, the digits after the point + 1 (0: no point), and them all.
    n: u8,
    point: u8,
    entry: u32,
    /// Where it was tuned last, when, and whether that is among the recent ones already.
    f: Freq10,
    at: u32,
    counted: bool,
    /// SIDE2's row of modes shows since.
    pick: u32,
    /// How much of the SSB patch the screen shows in.
    pct: u8,
}

impl Hf {
    pub(crate) const NEW: Hf = Hf { on: false, slot: 0, n: 0, point: 0, entry: 0, f: 0, at: 0, counted: false, pick: 0, pct: 0 };

    pub(crate) fn typing(&self) -> bool {
        self.n > 0
    }
}

/// The memory's bytes on the flash: frequency, mode, step, filter, AGC, the recent ones, the bands.
const REC: usize = 8 + 4 * RECENT + 4 * BANDS_N;

/// What the rest of the app has done here ([`App::serve`]): HF mode begun, or over.
#[inline(never)]
pub(crate) fn serve(app: &mut App, j: Job) -> Result<(), crate::lists::Refused> {
    if matches!(j, Job::Start) { start(app) } else { end(app) }
    Ok(())
}

fn start(app: &mut App) {
    if app.hf.on {
        // from its own full menu
        while app.cur().s != Screen::Hf {
            app.back();
        }
        return;
    }
    let a = app.active;
    let k = a as usize;
    if app.low_refuse() {
        return;
    }
    if app.off & 1 << a != 0 {
        return app.off_refuse(a);
    }
    if app.scan.on {
        crate::scan::stop(app);
    }
    crate::fm::stop(app);
    // the zone watch has it on a channel for now: it is given back first
    if let Some(b) = app.zw.back[k].take() {
        app.slots[k] = b;
    }
    let mut b = [0u8; REC];
    if app.store.hf(&mut b) {
        let h = &mut app.set.hf;
        let mut words = b.as_chunks::<4>().0.iter().map(|&w| u32::from_le_bytes(w));
        h.freq = words.next().unwrap_or(0);
        [h.mode, h.step, h.bw, h.agc] = words.next().unwrap_or(0).to_le_bytes();
        h.recent.iter_mut().chain(&mut h.bands).zip(words).for_each(|(to, w)| *to = w);
    }
    let h = app.set.hf;
    let was = app.slots[k];
    app.scan.from = was;
    app.slots[k] = Slot { tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, chan: None, local: false, ..was };
    app.hf = Hf { on: true, slot: a, ..Hf::NEW };
    app.set.hf.agc = h.agc.min(ferrite_app::settings::AGC_MAX);
    app.monitor &= !(1 << a);
    app.go(Screen::Hf);
    tune(app, h.freq, h.mode, Some((h.step, h.bw)));
}

/// HF mode left (by EXIT, or by whatever went home): the slot is back where it was, unless a channel or a station was picked
/// meanwhile.
fn end(app: &mut App) {
    let k = app.hf.slot as usize;
    let sl = app.slots[k];
    app.hf.on = false;
    crate::fm::stop(app);
    if sl.chan.is_none() && sl.mode != 6 {
        keep(app, &sl);
        let h = &mut app.set.hf;
        (h.freq, h.mode, h.step) = (sl.f, sl.mode, sl.step_place());
        app.slots[k] = app.scan.from;
    }
    let sl = app.slots[k];
    app.push(Cmd::Tune { slot: k as u8, f: sl.f, mode: sl.mode });
    app.full = true;
}

/// Its memory stored: with what else writes that part of the flash, on another page.
pub(crate) fn store(app: &mut App) {
    let h = &app.set.hf;
    let mut b = [0u8; REC];
    let words = [h.freq, u32::from_le_bytes([h.mode, h.step, h.bw, h.agc])];
    for (to, w) in b.as_chunks_mut::<4>().0.iter_mut().zip(words.iter().chain(&h.recent).chain(&h.bands)) {
        *to = w.to_le_bytes();
    }
    let r = app.store.put_hf(&b);
    app.unsaved(r);
}

/// The next step up or down, to its receiver's last.
fn by_step(sl: &Slot, k: Key) -> u8 {
    let (l, at) = (sl.steps(), sl.step_place() as usize);
    l[if k == Key::Up { (at + 1).min(l.len() - 1) } else { at.saturating_sub(1) }]
}

/// HF-10: FM from 18 MHz, USB, LSB and CW below 30 MHz with the patch.
fn allowed(app: &App, f: Freq10, m: u8) -> bool {
    match m {
        0 | 1 => f >= FM_FROM,
        AM => true,
        _ => f < crate::ssb::TOP && app.ssb_patch() == crate::ssb::State::Verified,
    }
}

/// HF-27: the band it is in keeps this VFO: frequency | mode << 23 | step << 26 | filter << 29.
fn keep(app: &mut App, sl: &Slot) {
    if let Some(b) = band(sl.f) {
        app.set.hf.bands[b] = sl.f | (sl.mode as u32 & 7) << 23 | (sl.step_place() as u32 & 7) << 26 | (app.set.hf.bw as u32 & 3) << 29;
    }
}

/// Tuned: in `mode` where that is allowed (else FM above 18 MHz, AM below), with a band's step and filter where it has them.
fn tune(app: &mut App, f: Freq10, mode: u8, rest: Option<(u8, u8)>) {
    let k = app.hf.slot as usize;
    let mut sl = app.slots[k];
    let was = sl.mode;
    sl.f = f.clamp(BOTTOM, TOP - 1);
    sl.mode = if allowed(app, sl.f, mode) { mode } else if sl.f >= FM_FROM { 0 } else { AM };
    match rest {
        Some((step, bw)) => {
            sl.step = sl.steps()[step as usize % sl.steps().len()];
            app.set.hf.bw = bw & 3;
        }
        // into a sideband from AM or FM: its 100 Hz step, its widest filter
        None if is_ssb(sl.mode) != is_ssb(was) => (sl.step, app.set.hf.bw) = (sl.first_step(), 0),
        None => {}
    }
    app.slots[k] = sl;
    if app.hf.f != sl.f {
        (app.hf.f, app.hf.at, app.hf.counted) = (sl.f, app.now, false);
    }
    keep(app, &sl);
    app.part = true;
}

/// HF-32: SIDE1's next band: the amateur ones from USB, LSB, CW and FM, and from AM inside one; else the broadcast ones. It
/// comes up as it was left, the first time on its start in its own mode; in a sideband it stays in one, so the patch stays
/// in: CW stays CW, else LSB below 10 MHz and USB above.
fn to_band(app: &mut App, up: bool) {
    let sl = app.slots[app.hf.slot as usize];
    let ssb = is_ssb(sl.mode);
    let ham = sl.mode != AM || band(sl.f).is_some_and(|b| band_edges(b).3);
    let b = next(sl.f, ham, if ssb { BANDS_N - 1 } else { BANDS_N }, up);
    let v = app.set.hf.bands[b];
    let (lo, _, start, ham) = band_edges(b);
    let (f, m, rest) = if v != 0 {
        (v & 0x7F_FFFF, (v >> 23 & 7) as u8, ((v >> 26 & 7) as u8, (v >> 29 & 3) as u8))
    } else {
        // Ferrite's own modes: AM on the broadcast bands and CB, CW on 30 m, LSB below, USB on 20 m, FM from 17 m
        let m = match b {
            _ if !ham => AM,
            16 => AM,
            8 => 5,
            10 => 3,
            _ if lo < 1_000_000 => 4,
            _ => 0,
        };
        // HF-34: 9 kHz on long and medium wave (10 in the Americas), 5 on shortwave; a sideband 100 Hz; FM 12.5 kHz
        let americas = app.set.region().is_none_or(Region::americas);
        let step = match b {
            1 if americas => 3,
            0 | 1 => 2,
            _ if m == 0 => 4,
            _ => 1,
        };
        (start, m, (step, 0))
    };
    let (m, rest) = match m {
        _ if !ssb || f >= crate::ssb::TOP => (m, rest),
        _ => {
            let want = if sl.mode == 5 { 5 } else if f < 1_000_000 { 4 } else { 3 };
            (want, if v != 0 && is_ssb(m) { rest } else { (1, if want == 5 { 3 } else { 0 }) })
        }
    };
    tune(app, f, m, Some(rest));
}

/// The filter's places: the SI4732's four, wide and narrow FM (as the mode).
fn filter(app: &mut App, sl: &Slot, d: i32) {
    let mut mode = sl.mode;
    if mode < AM {
        mode = (d > 0) as u8;
    } else if sl.f < crate::ssb::TOP {
        app.set.hf.bw = (app.set.hf.bw as i32 + d).clamp(0, 3) as u8;
    }
    tune(app, sl.f, mode, None);
}

/// The frequency typed: kHz without a point, MHz with one.
fn typed(h: &Hf) -> Option<Freq10> {
    let v = h.entry as u64;
    let f = if h.point == 0 { v * 100 } else { v * 100_000 / 10u64.pow(h.point as u32 - 1) };
    (BOTTOM as u64..TOP as u64).contains(&f).then_some(f as Freq10)
}

fn typing(app: &mut App, ev: Ev) {
    let h = &mut app.hf;
    match ev {
        Ev::Short(Key::Digit(d)) if h.n < 8 => {
            h.entry = h.entry * 10 + d as u32;
            h.n += 1;
            h.point += (h.point > 0) as u8;
        }
        Ev::Short(Key::Star) if h.point == 0 => h.point = 1,
        // VFO-24: \* after a digit past the point enters, as MENU
        Ev::Short(k @ (Key::Menu | Key::Star)) if k == Key::Menu || h.point > 1 => {
            let to = typed(h);
            h.n = 0;
            match to {
                Some(f) => {
                    let m = app.slots[app.hf.slot as usize].mode;
                    tune(app, f, m, None);
                }
                None => app.note("HF mode", "0.15 to 64 MHz"),
            }
        }
        Ev::Short(Key::Exit) => h.n = 0,
        _ => {}
    }
    app.part = true;
    app.hints_dirty = true;
}

/// Home on a VFO below 30 MHz: Ferrite's HF keys, where there is no squelch to monitor or scan by: SIDE1 the next band (held: the one before),
/// SIDE2 the SI4732's next mode, and SIDE1 + ▲▼ the step (its ◀▶), to its ends. Whether `ev` was one of them.
#[inline(never)]
pub(crate) fn home_key(app: &mut App, ev: Ev) -> bool {
    let a = app.active as usize;
    let sl = app.slots[a];
    let patch = app.ssb_patch() == crate::ssb::State::Verified;
    let set = |app: &mut App, f, mode| {
        app.slots[a].f = f;
        app.put(Item::Mode, MODE_IDS.iter().position(|&m| m == mode).unwrap_or(2) as u8);
    };
    match ev {
        Ev::Short(Key::Side1) | Ev::Long(Key::Side1) if !app.side_used[0] => {
            let (f, mode) = crate::hf::next_band(sl.f, sl.mode, matches!(ev, Ev::Short(_)), patch);
            set(app, f, mode);
        }
        Ev::Short(Key::Side2) if !app.side_used[1] => {
            let mut v = app.get(Item::Mode);
            loop {
                v = crate::edit::next_of(sl.modes(patch), v, 1);
                if si_receives(sl.f, MODE_IDS[v as usize]) {
                    break;
                }
            }
            set(app, sl.f, MODE_IDS[v as usize]);
        }
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) if app.side_down[0] => {
            app.side_used[0] = true;
            let v = by_step(&sl, k);
            app.put(Item::Step, v);
            app.note("Step", crate::labels::choice(Item::Step, v));
        }
        _ => return false,
    }
    app.part = true;
    true
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    if app.cur().s == Screen::HfRecent {
        return recent_key(app, ev);
    }
    if app.seek.on {
        // any key ends the seek, and does nothing else
        if matches!(ev, Ev::Short(_) | Ev::Long(_)) {
            crate::fm::stop(app);
        }
        return;
    }
    if app.hf.n > 0 {
        return typing(app, ev);
    }
    let sl = app.slots[app.hf.slot as usize];
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let d = if k == Key::Up { 1 } else { -1 };
            if app.side_down[0] {
                // HF-12: a bigger step, a smaller one, to either end
                app.side_used[0] = true;
                app.slots[app.hf.slot as usize].step = by_step(&sl, k);
                app.part = true;
                return;
            }
            let big = app.side_down[1];
            app.side_used[1] |= big;
            let step = if big { 100_000 } else { STEP_F[sl.step_now() as usize] as i32 };
            tune(app, (sl.f as i32 + d * step).max(0) as Freq10, sl.mode, None);
        }
        Ev::Short(Key::Side1) | Ev::Long(Key::Side1) if !app.side_used[0] => to_band(app, matches!(ev, Ev::Short(_))),
        Ev::Short(Key::Side2) if !app.side_used[1] => {
            let i = MODES.iter().position(|&m| m == if sl.mode == 1 { 0 } else { sl.mode }).unwrap_or(0);
            let to = (1..=MODES.len()).map(|k| MODES[(i + k) % MODES.len()]).find(|&m| allowed(app, sl.f, m));
            tune(app, sl.f, to.unwrap_or(AM), None);
            app.hf.pick = app.now.max(1);
        }
        Ev::Short(k @ (Key::Star | Key::Hash)) => filter(app, &sl, if k == Key::Star { 1 } else { -1 }),
        Ev::Short(Key::Digit(d)) => {
            (app.hf.n, app.hf.point, app.hf.entry) = (1, 0, d as u32);
            (app.part, app.hints_dirty) = (true, true);
        }
        // HF-31: the SI4732's own seek
        Ev::Long(Key::Digit(d @ (1 | 3))) => {
            if sl.mode != AM || sl.f >= FM_FROM {
                return app.note("Seek", "AM below 18 MHz only");
            }
            crate::fm::seek(app, d == 3);
        }
        Ev::Long(Key::Digit(4)) => {
            app.set.hf.agc = (app.set.hf.agc + 1) % (ferrite_app::settings::AGC_MAX + 1);
            app.part = true;
        }
        Ev::Long(Key::Digit(7)) => app.go(Screen::HfRecent),
        Ev::Long(Key::Digit(9)) => crate::save::open(app, false),
        Ev::Short(Key::Menu) => app.go(Screen::Channels(chans::HF_MEMS)),
        Ev::Long(Key::Menu) => app.go(Screen::More),
        Ev::Short(Key::Alarm) => app.antenna_toggle(),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// The recent ones, the newest first.
fn recent(app: &App) -> impl Iterator<Item = (Freq10, u8)> + '_ {
    app.set.hf.recent.iter().take_while(|&&r| r != 0).map(|&r| (r & 0x0FFF_FFFF, (r >> 28) as u8))
}

fn recent_key(app: &mut App, ev: Ev) {
    let n = recent(app).count();
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(n, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(n, 1),
        Ev::Short(Key::Menu) => {
            let sel = app.cur().sel as usize;
            let to = recent(app).nth(sel);
            if let Some((f, m)) = to {
                app.back();
                tune(app, f, m, None);
            }
        }
        Ev::Short(Key::Hash) if n > 0 => crate::zones::ask(app, crate::zones::Ask::Recent),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// HF-28: ten seconds on a frequency put it at the front of the recent ones; what moved it by itself (a seek, Console) kept as
/// its band's; SIDE2's row ends.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    let k = app.hf.slot as usize;
    let mut sl = app.slots[k];
    if sl.chan.is_some() {
        // EDIT-8: back from a memory's editor, which had the slot on it (chans.rs kept where HF mode was)
        let h = &app.set.hf;
        (sl.f, sl.mode, sl.tone, sl.rx_tone, sl.offset, sl.split, sl.reverse, sl.chan) = (h.freq, h.mode, 0, 0, 0, false, false, None);
        sl.step = sl.steps()[h.step as usize % sl.steps().len()];
        app.slots[k] = sl;
        app.part = true;
    }
    let h = &mut app.hf;
    if h.f != sl.f {
        (h.f, h.at, h.counted) = (sl.f, app.now, false);
        app.part = true;
        keep(app, &sl);
    } else if !h.counted && !app.seek.on && app.now.wrapping_sub(h.at) >= USED_MS {
        h.counted = true;
        app.part = true;
        let r = &mut app.set.hf.recent;
        let at = r.iter().position(|&x| x & 0x0FFF_FFFF == sl.f).unwrap_or(RECENT - 1);
        r.copy_within(0..at, 1);
        r[0] = sl.f | (if sl.mode == 1 { 0 } else { sl.mode } as u32) << 28;
    }
    if app.hf.pick != 0 && app.now.wrapping_sub(app.hf.pick) >= PICK_MS {
        app.hf.pick = 0;
        app.part = true;
    }
    if app.hf.pct != app.live.loading {
        app.hf.pct = app.live.loading;
        app.part = true;
    }
}

/// The filters' names: AM's, the sidebands', the BK4819's.
const FILTERS: &str = "6 kHz\x004 kHz\x003 kHz\x002 kHz\x003 kHz\x002.2 kHz\x001.2 kHz\x000.5 kHz\0Wide\0Narrow\0";
const KEYS: &str = "SIDE2\0Mode\0SIDE1\0Band\0* #\0Filter\x000-9\0Freq\0hold 3\0Seek\0hold 4\0AGC\0hold 7\0Recent\0hold 9\0Save\0";

fn colour(m: u8) -> u16 {
    match m {
        3 | 4 => AMBER,
        5 => VIOLET,
        AM => GREEN,
        _ => BLUE,
    }
}

/// HF-12: the digit a step tunes, its place and width on the screen (the 5 and 9 kHz steps: the kHz digit).
fn digit(f: Freq10, step: u32) -> (i32, i32) {
    let mut b = [0u8; 16];
    let n = ferrite_core::freq::format(f, &mut b);
    let split = n.saturating_sub(3);
    let (big, tail) = (&b[..split], &b[split + 1..n]);
    let (font, text, x0, i) = match step {
        0..=99 => (&DIG_28, tail, 12 + text4_width(big, &DIG_46) + 4, (step < 10) as usize),
        _ => (&DIG_46, big, 12, split - 1 - (step >= 1_000) as usize - (step >= 10_000) as usize),
    };
    (x0 + text4_width(&text[..i], font), text4_width(&text[i..i + 1], font))
}

/// HF-15: an amateur band's CW and data parts, the tops of them, in kHz (phone is above), by `hf::BANDS`' order; IARU
/// Region 2's plan, rounded: a guide.
const PLAN: [(u8, u16, u16); 10] = [(2, 1840, 1843), (3, 3570, 3600), (5, 7040, 7050), (8, 10130, 10150), (10, 14070, 14150), (12, 18095, 18110), (13, 21070, 21150), (15, 24915, 24930), (17, 28070, 28300), (18, 50100, 50300)];

/// HF-15: where the frequency is in its band: an amateur one's CW, data and phone parts, a broadcast one whole; its edges
/// under it.
fn strip(lcd: &mut AnyPanel<'_>, f: Freq10) {
    canvas::banded(lcd, 0, 118, W, 40, BG, |lcd| {
        let Some(b) = band(f) else {
            lcd.text4(12, 136, b"Between bands", &BODY, DIM, BG);
            return;
        };
        let (lo, hi, _, ham) = band_edges(b);
        let x = |f: Freq10| 12 + ((f.clamp(lo, hi) - lo) as u64 * (W - 24) as u64 / (hi - lo) as u64) as i32;
        let bc = rgb565(0x24, 0x50, 0x3D);
        let mut mid: &[u8] = if ham { b"" } else { b"broadcast" };
        lcd.fill(12, 122, W - 24, 10, bc);
        if let Some(&(_, cw, data)) = PLAN.iter().find(|p| p.0 as usize == b) {
            let (cw, data) = (x(cw as Freq10 * 100), x(data as Freq10 * 100));
            lcd.fill(12, 122, cw - 12, 10, rgb565(0x3B, 0x2F, 0x5E));
            lcd.fill(data, 122, W - 12 - data, 10, rgb565(0x1F, 0x3B, 0x5C));
            mid = b"CW  data  phone";
        }
        lcd.fill(x(f) - 1, 119, 3, 16, TEXT);
        let ends = [w::freq3(lo), w::freq3(hi)];
        for (x, at, t) in [(12, Align::Left, ends[0].as_bytes()), (W / 2, Align::Center, mid), (W - 12, Align::Right, ends[1].as_bytes())] {
            lcd.text4_aligned(x, 148, at, t, &BODY, DIM, BG);
        }
    });
}

/// The box over the strip and the meter: SIDE2's row of the modes allowed here, the one picked lit (HF-12), or the SSB
/// patch going in (HF-19).
fn over(app: &App, lcd: &mut AnyPanel<'_>, sl: &Slot, pct: u8) {
    canvas::banded(lcd, 0, 119, W, 63, BG, |lcd| {
        lcd.fill_r(8, 121, W - 16, 59, 4, BLUE);
        lcd.fill_r(9, 122, W - 18, 57, 4, SURFACE);
        if pct > 0 {
            lcd.text4(16, 140, b"Loading SSB patch", &TITLE, TEXT, SURFACE);
            lcd.fill_r(16, 154, W - 32, 8, 3, LINE);
            lcd.fill_r(16, 154, ((W - 32) * pct.min(100) as i32 / 100).max(6), 8, 3, BLUE);
            lcd.text4(16, 174, b"For USB, LSB and CW", &BODY, SUB, SURFACE);
            return;
        }
        lcd.text4(16, 136, b"MODE   SIDE2 next", &BODY, SUB, SURFACE);
        let n = MODES.iter().filter(|&&m| allowed(app, sl.f, m)).count().max(1) as i32;
        let bw = (W - 32 - 4 * (n - 1)) / n;
        for (i, &m) in MODES.iter().filter(|&&m| allowed(app, sl.f, m)).enumerate() {
            let x = 16 + i as i32 * (bw + 4);
            let on = m == sl.mode;
            let (c, ground, fg) = if on { (colour(m), colour(m), BG) } else { (LINE, SURFACE, SUB) };
            lcd.fill_r(x, 144, bw, 30, 3, c);
            lcd.fill_r(x + 1, 145, bw - 2, 28, 3, ground);
            lcd.text4_aligned(x + bw / 2, 165, Align::Center, mode_name(m).as_bytes(), &TITLE, fg, ground);
        }
    });
}

/// HF-15: S units (S9 is -73 dBm, 6 dB each), then the dB over S9.
fn s_units(dbm: i16) -> Buf<24> {
    let (mut t, d) = (Buf::new(), dbm as i32);
    let _ = if d <= -73 { uwrite!(t, "S{}", (d + 127).max(0) / 6) } else { uwrite!(t, "S9+{}", (d + 73) / 10 * 10) };
    t
}

/// Ferrite's drawing (its HF-15 "rig" layout), region by region.
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    let (h, sl) = (&app.set.hf, app.slots[app.hf.slot as usize]);
    let si = si_receives(sl.f, sl.mode);
    // the mode as a badge, the filter and AGC as chips, the band at the right
    let bw = nth(FILTERS, match sl.mode {
        _ if !si => 8 + (sl.mode == 1) as usize,
        AM => h.bw as usize % 4,
        _ => 4 + h.bw as usize % 4,
    });
    let bw = bw.unwrap_or("").as_bytes();
    let name = band(sl.f).map_or("", band_named).as_bytes();
    if dirty(app, 1, hash(&[&[sl.mode, h.agc], bw, name])) {
        let mut agc = Buf::<8>::new();
        let _ = if h.agc == 0 { uwrite!(agc, "Auto") } else { uwrite!(agc, "Fixed {}", h.agc) };
        canvas::banded(lcd, 0, 22, 240, 20, BG, |lcd| {
            let (m, c) = (mode_name(sl.mode).as_bytes(), colour(sl.mode));
            let mw = text4_width(m, &TITLE) + 12;
            lcd.fill_r(10, 23, mw, 18, 3, c);
            lcd.text4(16, 37, m, &TITLE, BG, c);
            let left = if name.is_empty() { 230 } else { 230 - w::tag(lcd, 230, 25, name, TEXT, BG) };
            w::chips(lcd, 16 + mw, 24, left - 22 - mw, &[bw, if si { agc.as_bytes() } else { b"" }], BG);
        });
    }
    // the frequency, the digit a step tunes underlined
    let step = sl.step_now();
    let f4 = sl.f.to_le_bytes();
    if dirty(app, 2, hash(&[&f4])) {
        w::freq(lcd, 12, 232, 92, sl.f, &DIG_46, &DIG_28, TEXT, SUB, BG);
    }
    if dirty(app, 3, hash(&[&f4, &[step]])) {
        let (x, dw) = digit(sl.f, STEP_F[step as usize]);
        canvas::banded(lcd, 12, 96, 220, 3, BG, |lcd| lcd.fill(x, 96, dw, 3, BLUE));
    }
    // the step and the receiver, the signal
    let rssi = app.live.rssi[app.hf.slot as usize];
    let mut su = s_units(rssi);
    if si {
        let _ = uwrite!(su, "  SNR {}", app.live.snr);
    }
    if dirty(app, 4, hash(&[su.as_bytes(), &[step, si as u8, app.seek.on as u8]])) {
        let mut t = Buf::<32>::new();
        t.push(crate::labels::choice(Item::Step, step).as_bytes());
        t.push(if app.seek.on { " · seeking" } else if si { " · SI4732" } else { " · BK4819" }.as_bytes());
        let sw = text4_width(su.as_bytes(), &BODY_B).max(80);
        w::field(lcd, 12, 220 - sw, 104, 118, 115, t.as_bytes(), &w::st(&BODY, SUB, BG, Align::Left));
        w::field(lcd, 232 - sw, sw, 104, 118, 115, su.as_bytes(), &w::st(&BODY_B, TEXT, BG, Align::Right));
    }
    let lit = w::meter_level(rssi);
    if !boxed(app) {
        // S1, S3, S5, S7, S9 and +20 under their segments
        if dirty(app, 7, 1) {
            lcd.fill(0, 158, W, 8, BG);
            canvas::banded(lcd, 0, 166, 240, 16, BG, |lcd| {
                for (seg, t) in [(1, "1"), (5, "3"), (9, "5"), (13, "7"), (17, "9"), (18, "+20")] {
                    lcd.text4(12 + seg * 10, 178, t.as_bytes(), &BODY, DIM, BG);
                }
            });
            dirty(app, 6, 0);
        }
        if dirty(app, 6, lit as u32 + 1) {
            w::meter(lcd, 12, 158, None, lit, GREEN, BG);
        }
    }
}

/// SIDE2's modes or the patch's progress are over the strip and the meter.
fn boxed(app: &App) -> bool {
    app.live.loading > 0 || app.hf.pick != 0
}

/// The rest of the screen, which only a key or the patch changes: on another page. And the recent frequencies.
#[inline(never)]
pub(crate) fn low(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if app.cur().s == Screen::HfRecent {
        return recent_draw(app, lcd, d);
    }
    let sl = app.slots[app.hf.slot as usize];
    let f4 = sl.f.to_le_bytes();
    let pct = app.live.loading;
    let box_ = boxed(app);
    if dirty(app, 5, if box_ { hash(&[&[sl.mode, pct]]) } else { hash(&[&f4, b"strip"]) }) {
        if box_ {
            over(app, lcd, &sl, pct);
            dirty(app, 7, 0);
        } else {
            strip(lcd, sl.f);
        }
    }
    // the last two others, or the frequency being typed
    let (n, point) = (app.hf.n as usize, app.hf.point as usize);
    let mut t = Buf::<40>::new();
    if n > 0 {
        let mut v = Buf::<12>::new();
        for k in (0..n).rev() {
            if point > 0 && k + 2 == point {
                v.push(b".");
            }
            v.push(&[b'0' + (app.hf.entry / 10u32.pow(k as u32) % 10) as u8]);
        }
        if point == 1 {
            v.push(b".");
        }
        t.push(b"Go to ");
        t.push(v.as_bytes());
        t.push(if point > 0 { b" MHz" } else { b" kHz" });
    } else {
        for (f, m) in recent(app).filter(|&(f, _)| f != sl.f).take(2) {
            t.push(if t.is_empty() { "" } else { " · " }.as_bytes());
            t.push(w::freq3(f).as_bytes());
            t.push(b" ");
            t.push(mode_name(m).as_bytes());
        }
    }
    if dirty(app, 8, hash(&[t.as_bytes()])) {
        canvas::banded(lcd, 0, 184, 240, 16, BG, |lcd| {
            if n > 0 {
                lcd.text4(12, 196, t.as_bytes(), &BODY_B, AMBER, BG);
            } else if !t.is_empty() {
                let x = lcd.text4(12, 196, b"Recent ", &BODY, DIM, BG);
                lcd.text4(12 + x, 196, t.as_bytes(), &BODY, TEXT, BG);
            }
        });
    }
    // every key, none hidden
    if dirty(app, 9, 1) {
        canvas::banded(lcd, 0, 204, 240, 92, BG, |lcd| {
            for i in 0..8 {
                let (x, y) = (5 + (i % 4) * 58, 206 + (i / 4) * 45);
                lcd.fill_r(x, y, 56, 42, 3, LINE);
                lcd.fill_r(x + 1, y + 1, 54, 40, 3, SURFACE);
                let t = |k| nth(KEYS, k).unwrap_or("").as_bytes();
                lcd.text4(x + 5, y + 15, t(2 * i as usize), &BODY, DIM, SURFACE);
                lcd.text4(x + 5, y + 33, t(2 * i as usize + 1), &BODY_B, TEXT, SURFACE);
            }
        });
    }
}

fn recent_draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let (nav, n) = (app.cur(), recent(app).count());
    let (top, sel) = (nav.top as usize, nav.sel as usize);
    let mut l = Buf::<24>::new();
    let _ = uwrite!(l, "{} of 10", n);
    header(lcd, l.as_bytes(), b"newest first");
    for (i, (f, m)) in recent(app).enumerate().skip(top).take(ROWS) {
        let mut t = Buf::<20>::from(w::freq3(f).as_bytes());
        t.push(b" MHz");
        row(lcd, i - top, None, t.as_bytes(), mode_name(m).as_bytes(), i == sel, false, cue(top, n));
    }
    clear_rows(lcd, n - top.min(n));
    if n == 0 {
        w::field(lcd, 8, 224, 120, 136, 132, b"Nothing yet", &w::st(&BODY_B, SUB, BG, Align::Center));
        w::field(lcd, 8, 224, 138, 154, 150, b"10 s on a frequency adds it", &w::st(&BODY, DIM, BG, Align::Center));
    }
    lcd.fill(0, HELP_Y, W, w::HINT_Y - HELP_Y, BG);
}
