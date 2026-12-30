//! Save the VFO as a channel (Ferrite's Save, A9, VFO-9, CHAN-22; MENU 8 on a VFO): the number (the first free
//! one), the zone, the name. MENU on the name types it, elsewhere saves; SIDE2 + ▲▼ change the number or zone
//! (Ferrite's knob); # the zone none; EXIT cancels. The slot stays on its VFO, the new channel the one V/M goes
//! back to; its squelch follows the slot's (CHAN-14).
//! And Add repeater (A10, MENU-10; MENU 0 2 2), the same form with the frequency, shift and tone first, which ends on the new
//! channel and in its editor.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::forms::field_box;
use crate::keys::{Ev, Key};
use crate::model::{FERRITE_STEP, in_range, next_offset, offset_text, stepped, tone_text, Freq10, STEP_F};
use crate::store::CH_CAP;
use crate::{App, Item, Screen};
use ferrite_app::chan::{Channel, NO_ZONE};
use ferrite_app::slot::{band_mode, band_near, tone_at, tone_index, SlotCfg, DEFAULT_CFG, SQ_GLOBAL};
use ferrite_core::txplan::Region;
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Freq,
    Shift,
    Tone,
    Name,
    Number,
    Zone,
    Save,
}

const VFO: [Row; 4] = [Row::Number, Row::Zone, Row::Name, Row::Save];
const REPEATER: [Row; 7] = [Row::Freq, Row::Shift, Row::Tone, Row::Name, Row::Number, Row::Zone, Row::Save];

#[derive(Clone, Copy)]
pub(crate) struct Save {
    row: u8,
    num: u16,
    zone: u16,
    /// Add repeater: its output, its shift, the tone it wants.
    pub repeater: bool,
    f: Freq10,
    shift: i32,
    tone: u16,
}

impl Save {
    pub(crate) const fn new() -> Self {
        Save { row: 2, num: 0, zone: NO_ZONE, repeater: false, f: 0, shift: 0, tone: 0 }
    }

    fn rows(&self) -> &'static [Row] {
        if self.repeater { &REPEATER } else { &VFO }
    }

    fn at(&self) -> Row {
        self.rows()[self.row as usize]
    }

    /// MENU types this row.
    pub(crate) fn types(&self) -> bool {
        matches!(self.at(), Row::Freq | Row::Name)
    }
}

/// The usual repeater shift from an output's frequency (VFO-26), only a proposal: the form shows it, and it can be changed
/// before anything is saved. Ferrite's for the region; in the UK that is right on 10 m (-100 kHz, outputs 29.620-29.700) and
/// 2 m (-600 kHz, outputs 145.600-145.7875), as the RSGB's plan has them ("28 MHz" of January 2024, "144 MHz" of January
/// 2025), and the other bands go by its plan below. 0 where there is none.
pub(crate) fn usual_shift(app: &App, f: Freq10) -> i32 {
    let r = app.set.region();
    if r == Some(Region::Uk) && !matches!(f / 100_000, 28 | 29 | 144..=146) {
        return UK.iter().find(|u| (u.0 as u32..=u.1 as u32).contains(&(f / 1000))).map_or(0, |u| u.2 as i32 * 1000);
    }
    ferrite_app::slot::usual_shift(f, r)
}

/// The UK's repeater outputs in the RSGB Band Plan 2026 (rsgb.org/bandplans), from, to and shift in 10 kHz: 6 m from its
/// "50 MHz (6m)" page, 70 cm from its "430 MHz (70cm)" page, both in force from 1 January 2026.
const UK: [(u16, u16, i16); 7] = [
    (5072, 5087, 50),     // 50.720-50.870 FM/DV outputs, inputs 51.220-51.370
    (43025, 43030, 900),  // 430.250-430.300 DV 9 MHz reverse split, inputs 439.250-439.300
    (43081, 43097, 760),  // 430.8125-430.9750 RU65-RU78, inputs 438.4125-438.5750
    (43300, 43337, 160),  // 433.000-433.375 RB0-RB15, inputs 434.600-434.975
    (43838, 43838, -760), // 438.3875 UR63, input 430.7875
    (43911, 43913, -900), // 439.1125-439.1375 low power and DV 9 MHz split, inputs 430.1125-430.1375
    (43940, 43977, -900), // 439.400-439.775 DV 9 MHz split, inputs 430.400-430.775
];

fn free_from(app: &App, from: u16, d: i32) -> Option<u16> {
    (0..CH_CAP as i32).map(|k| (from as i32 + d * k).rem_euclid(CH_CAP as i32) as u16).find(|&n| app.store.get(n).is_none())
}

/// MENU 8 on a VFO, or MENU 0 2 2: the first free number after the slot's last channel, its zone; the name empty.
pub(crate) fn open(app: &mut App, repeater: bool) {
    let a = app.active as usize;
    let last = app.slots[a].chan.or(app.last_chan[a]).and_then(|n| app.store.get(n));
    let Some(num) = free_from(app, last.map_or(0, |c| c.num + 1), 1) else {
        return app.note("Not saved", "no free number");
    };
    app.save = Save { row: if repeater { 0 } else { 2 }, num, zone: last.map_or(NO_ZONE, |c| c.zone), repeater, ..Save::new() };
    app.text = Buf::new();
    set_freq(app, app.slots[a].f);
    app.go(Screen::Save);
}

/// The repeater's output, typed or stepped: the shift follows it.
pub(crate) fn set_freq(app: &mut App, f: Freq10) {
    (app.save.f, app.save.shift) = (f, usual_shift(app, f));
    app.part = true;
}

fn change(app: &mut App, d: i32) {
    let s = app.save;
    match s.at() {
        // as the channel editor's
        Row::Freq => {
            let f = stepped(s.f, STEP_F[app.slots[app.active as usize].step_now() as usize], d);
            if in_range(app.active, f) {
                set_freq(app, f);
            }
        }
        Row::Shift => app.save.shift = next_offset(s.shift, d),
        // off and the CTCSS tones: what repeaters use
        Row::Tone => app.save.tone = tone_at((tone_index(s.tone) + d).rem_euclid(51)),
        Row::Number => {
            if let Some(n) = free_from(app, (s.num as i32 + d).rem_euclid(CH_CAP as i32) as u16, d.signum()) {
                app.save.num = n;
            }
        }
        Row::Zone => {
            let z = app.store.zones() as i32;
            let i = if s.zone == NO_ZONE { z } else { s.zone as i32 };
            let n = (i + d).rem_euclid(z + 1);
            app.save.zone = if n == z { NO_ZONE } else { n as u16 };
        }
        _ => {}
    }
    app.part = true;
}

fn save(app: &mut App) {
    let a = app.active as usize;
    let mut sl = app.slots[a];
    let s = app.save;
    // Console may have written a channel there since the form opened
    if app.store.has(s.num) {
        if let Some(n) = free_from(app, s.num, 1) {
            app.save.num = n;
        }
        app.part = true;
        return app.note("Not saved", "that number is taken: see it");
    }
    if s.repeater {
        if s.f < 1_800_000 {
            return app.note("Not saved", "below 18 MHz: use MENU 8"); // CHAN-26
        }
        // the region's FM (SETUP-7: narrow in the UK), on 10 m too, not HF's AM (CHAN-26.4)
        let mode = if s.f < 5_000_000 { 0 } else { band_mode(band_near(s.f), app.set.region()) };
        (sl.f, sl.mode, sl.rx_tone, sl.tone, sl.offset, sl.split, sl.reverse, sl.power) = (s.f, mode, 0, s.tone, s.shift, false, false, DEFAULT_CFG.power);
    }
    let cfg = SlotCfg {
        mode: sl.mode,
        narrow: matches!(sl.mode, 1 | 7),
        rx_tone: sl.rx_tone,
        tx_tone: sl.tone,
        offset: sl.offset,
        split: sl.split,
        reverse: sl.reverse,
        power: sl.power,
        squelch: SQ_GLOBAL,
        busy: app.vals[Item::BusyLock as usize], // TX-21.1
        step: FERRITE_STEP[sl.step_now() as usize],
        ..DEFAULT_CFG
    };
    let mut ch = Channel { num: s.num, zone: s.zone, rx: sl.f, name: [0; 16], cfg, flags: 0, tones: 0 };
    let n = app.text.len().min(16);
    ch.name[..n].copy_from_slice(&app.text.as_bytes()[..n]);
    if let Err(e) = app.store.put(ch) {
        return app.note("Not saved", e);
    }
    app.last_chan[a] = Some(s.num);
    app.back();
    if s.repeater {
        crate::scan::leave(app, a as u8);
        crate::chans::tune(app, a as u8, s.num);
        crate::chedit::open(app);
    }
    let mut l = Buf::<20>::new();
    let _ = uwrite!(l, "Saved as CH {}", s.num as u32 + 1);
    let z = if s.zone == NO_ZONE { Buf::<16>::from(b"no zone" as &[u8]) } else { crate::chans::zone_name(app, s.zone) };
    app.note_buf(core::str::from_utf8(l.as_bytes()).unwrap_or("Saved"), z.as_bytes());
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let (row, rows) = (app.save.row, app.save.rows().len() as u8);
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if app.side_down[1] => {
            app.side_used[1] = true;
            change(app, if ev.key() == Key::Up { 1 } else { -1 });
        }
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => {
            app.save.row = (row + rows - 1) % rows;
            app.part = true;
            app.hints_dirty = true;
        }
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => {
            app.save.row = (row + 1) % rows;
            app.part = true;
            app.hints_dirty = true;
        }
        Ev::Short(Key::Hash) => {
            match app.save.at() {
                Row::Shift => set_freq(app, app.save.f),
                Row::Tone => app.save.tone = 0,
                Row::Zone => app.save.zone = NO_ZONE,
                _ => {}
            }
            app.part = true;
        }
        Ev::Short(Key::Menu) => match app.save.at() {
            Row::Name => {
                let t = app.text;
                crate::text::open(app, crate::text::TextFor::SaveName, t.as_bytes());
            }
            Row::Freq => crate::entry::open(app, crate::entry::For::Repeater, None),
            _ => save(app),
        },
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => app.back(),
        _ => {}
    }
}

fn off(s: &[u8]) -> &[u8] {
    if s.is_empty() { b"Off" } else { s }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let s = app.save;
    let (head, f): (&[u8], _) = if s.repeater { (b"Add a repeater", s.f) } else { (b"Save as channel", app.slots[app.active as usize].f) };
    w::field(lcd, 8, 224, 24, 41, 37, head, &w::st(&UI_12B, TEXT, BG, Align::Left));
    w::freq(lcd, 8, 232, 86, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
    let (mut y, pitch) = if s.repeater { (93, 24) } else { (96, 36) };
    for (i, &r) in s.rows().iter().enumerate() {
        let mut v = Buf::<16>::new();
        let name: &[u8] = match r {
            Row::Freq => {
                v.push(w::freq3(s.f).as_bytes());
                b"Frequency"
            }
            Row::Shift => {
                let t = offset_text(s.shift);
                v.push(if t.is_empty() { b"Simplex" } else { t.as_bytes() });
                b"Shift"
            }
            Row::Tone => {
                v.push(off(tone_text(s.tone).as_bytes()));
                b"Tone"
            }
            Row::Name => {
                v = Buf::from(app.text.as_bytes());
                b"Name"
            }
            Row::Number => {
                let _ = uwrite!(v, "CH {}", s.num as u32 + 1);
                b"Number"
            }
            Row::Zone => {
                v = if s.zone == NO_ZONE { Buf::from(b"None" as &[u8]) } else { crate::chans::zone_name(app, s.zone) };
                b"Zone"
            }
            Row::Save => {
                v.push(b"Save");
                b""
            }
        };
        field_box(lcd, 8, y, 224, pitch - if s.repeater { 2 } else { 6 }, name, v.as_bytes(), s.row as usize == i, false);
        y += pitch;
    }
    let note: &[u8] = match s.at() {
        Row::Freq => b"MENU: type it. The shift follows",
        Row::Number => b"SIDE2+UP/DN: next free number",
        Row::Shift | Row::Tone | Row::Zone => b"SIDE2+UP/DN: change. #: usual",
        Row::Name => b"MENU: type the name",
        Row::Save => b"MENU: save",
    };
    w::field(lcd, 8, 224, y + 5, y + 22, y + 18, note, &w::st(&UI_12, SUB, BG, Align::Left));
}
