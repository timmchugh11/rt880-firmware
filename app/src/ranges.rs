//! The scan's lists (Ferrite's scanlists.rs): the range presets (MENU 0 1 4), one of them in its editor, and the hits this
//! scan skips (0 1 5). In the editor ▲▼ move, SIDE2 + ▲▼ (the knob) or MENU change a value at once, MENU types an edge or
//! the name; saved as the channel editor saves.
use crate::draw::*;
use crate::helptext::{at, At};
use crate::keys::{Ev, Key};
use crate::labels::{word, Label};
use crate::lists::Refused;
use crate::scan::{NO_PRESET, SKIP_CHAN};
use crate::store::{trim, PRESET_CAP};
use crate::zones::{ask, Ask};
use crate::{entry, App, Screen};
use ferrite_app::data::RangePreset;
use ferrite_core::link::Status;
use ferrite_app::slot::{band_name, band_of, chan_label, mode_narrow, MODES, PRESET_MODES, STEPS};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

pub(crate) const ROWS_N: usize = 7;
/// The editor's rows and what each is for; only where the words are is in the image (helptext.rs).
pub(crate) const ROW: [(&str, &str); ROWS_N] = [
    ("Name", "Up to 12 characters"),
    ("Start", "MENU types it; SIDE2 + UP or DOWN: 100 kHz"),
    ("End", "MENU types it; SIDE2 + UP or DOWN: 100 kHz"),
    ("Step", "The scan's step through the range"),
    ("Mode", "FM wide, NFM narrow or AM"),
    ("Resume", "Global follows MENU 0 1 2; or this range's own"),
    ("Skips", "Never stopped on (up to 48); # on a hit adds"),
];

static ROWS: [(Label, At); ROWS_N] = {
    let (mut r, mut i) = ([(word(""), at(false, "")); ROWS_N], 0);
    while i < ROWS_N {
        r[i] = (word(ROW[i].0), at(false, ROW[i].1));
        i += 1;
    }
    r
};

/// What BK-A receives (Ferrite's from 18 MHz): below 30 MHz it is the SI4732's here, which has no squelch.
const LO: u32 = 3_000_000;
const HI: u32 = 130_000_000;
const KHZ100: u32 = 10_000;

/// Preset `i`, changed here and not saved yet or as stored.
pub(crate) fn preset(app: &App, i: u8) -> Option<RangePreset> {
    app.ched.preset.filter(|p| p.0 == i).map(|p| p.1).or_else(|| app.store.preset(i))
}

/// A frequency in MHz without the zeros a list has no room for: 144, 162.025.
fn mhz(f: u32) -> Buf<10> {
    let t = w::freq3(f);
    let (int, frac) = t.as_bytes().split_at(t.as_bytes().iter().position(|&c| c == b'.').unwrap_or(0));
    Buf::from(if frac.iter().all(|&c| c == b'.' || c == b'0') { int } else { t.as_bytes() })
}

/// "144-148 MHz".
pub(crate) fn span(p: &RangePreset) -> Buf<24> {
    let mut b = Buf::new();
    b.push(mhz(p.start).as_bytes());
    b.push(b"-");
    b.push(mhz(p.end).as_bytes());
    b.push(b" MHz");
    b
}

/// The editor's row `i`: its label and value.
pub(crate) fn row_text(p: &RangePreset, i: usize) -> (&'static str, Buf<16>) {
    let mut b = Buf::new();
    match i {
        0 => b.push(p.name.as_bytes()),
        1 | 2 => {
            b.push(w::freq3(if i == 1 { p.start } else { p.end }).as_bytes());
            b.push(b" MHz");
        }
        3 => b.push(STEPS[p.step as usize % STEPS.len()].1.as_bytes()),
        4 => b.push(MODES[p.mode as usize % MODES.len()].as_bytes()),
        5 => crate::zones::resume_text(p.resume, "Global", &mut b),
        _ => {
            let _ = uwrite!(b, "{} of 48", p.skips);
        }
    }
    (ROWS[i % ROWS_N].0.get(), b)
}

/// What the range presets' page does for others (`App::serve`).
pub(crate) enum Job<'a> {
    /// A record of Console's: what, which, its bytes; None: a preset deleted.
    Record(u8, u16, Option<&'a [u8]>),
    /// What the editor holds, saved; a preset deleted here (asked, MENU-23); a new one.
    Save,
    Drop(u8),
    New,
    /// HF mode's memory stored.
    Hf,
    /// The scan's page: a scan of the slot (SCAN-1), or of a preset (SCAN-27).
    Start,
    Preset(u8),
    /// After a start: the positions, presets and skips there are (`Store::more_find`).
    Find,
    /// The zones' page: the active slot to the next zone, or the one before (CHAN-11).
    Zone(i32),
}

#[inline(never)]
pub(crate) fn serve(app: &mut App, j: Job) -> Result<(), Refused> {
    if matches!(j, Job::Record(..)) {
        flush(app); // (after it another preset may be in that place)
    }
    match j {
        Job::Record(w, i, Some(rec)) => return crate::lists::apply(app, w, i, rec),
        Job::Record(_, i, None) => {
            if i >= app.store.presets() as u16 {
                return Err((Status::NotFound, ""));
            }
            // (a scan of one stops first: they move down)
            if app.scan.on && app.scan.preset != NO_PRESET {
                crate::scan::stop(app);
            }
            app.full = true;
            return app.store.delete_preset(i as u8).map_err(|e| (Status::Refused, e));
        }
        Job::Drop(i) => {
            let was = app.store.preset_raw(i);
            match serve(app, Job::Record(0, i as u16, None)) {
                Ok(()) => app.note_buf("Deleted", was.as_ref().map_or(b"", |b| crate::store::trim(&b[..12]))),
                Err((_, e)) => app.note("Not deleted", e),
            }
            app.set_sel(0);
        }
        Job::New => new(app),
        Job::Hf => crate::hfmode::store(app),
        _ => flush(app),
    }
    Ok(())
}

/// The preset changed: held, and saved once it is left alone.
fn hold(app: &mut App, i: u8, p: RangePreset) {
    (app.ched.preset, app.ched.at) = (Some((i, p)), app.now);
    app.part = true;
}

/// What the editor holds unsaved, saved.
fn flush(app: &mut App) {
    if let Some((i, p)) = app.ched.preset.take() {
        // one deleted meanwhile (Console's) stays so
        if i < app.store.presets() {
            if let Err(e) = app.store.put_preset(i, &p) {
                app.note("Not saved", e);
            }
        }
        app.part = true;
    }
}

/// The name typed.
pub(crate) fn rename(app: &mut App, i: u8, name: &[u8]) {
    if let Some(mut p) = preset(app, i).filter(|_| !name.is_empty()) {
        p.name.set(name);
        hold(app, i, p);
    }
}

/// An edge typed (MENU-31): true when the range can have it.
pub(crate) fn set_edge(app: &mut App, i: u8, end: bool, f: u32) -> bool {
    let Some(mut p) = preset(app, i) else { return true };
    *(if end { &mut p.end } else { &mut p.start }) = f;
    let ok = f >= LO && f <= HI && p.end >= p.start + KHZ100;
    if ok {
        hold(app, i, p);
    }
    ok
}

/// A row's value a step that way.
fn step(app: &mut App, i: u8, row: usize, d: i32) {
    let Some(mut p) = preset(app, i) else { return };
    let by = |v: usize, n: usize| (v as i32 + d).rem_euclid(n as i32) as u8;
    match row {
        1 => p.start = p.start.saturating_add_signed(d * KHZ100 as i32).clamp(LO, p.end.saturating_sub(KHZ100).max(LO)),
        2 => p.end = p.end.saturating_add_signed(d * KHZ100 as i32).clamp(p.start + KHZ100, HI),
        3 => p.step = by(p.step as usize, STEPS.len()),
        4 => {
            p.mode = PRESET_MODES[by(PRESET_MODES.iter().position(|&m| m == p.mode).unwrap_or(0), PRESET_MODES.len()) as usize];
            p.narrow = mode_narrow(p.mode);
        }
        5 => p.resume = by(p.resume as usize, 13),
        _ => return,
    }
    hold(app, i, p);
}

/// One of this scan's skips: where it is, and the channel's number when it is one.
pub(crate) fn skip_at(app: &App, i: usize) -> Option<(u32, Option<u16>)> {
    let s = *app.scan.skips.get(i).filter(|&&s| s != 0)?;
    if s & SKIP_CHAN == 0 {
        return Some((s, None));
    }
    let n = s as u16;
    Some((app.store.get(n).map_or(0, |c| c.rx), Some(n)))
}

/// Room in a list's rows kept for the selected one.
fn moved(app: &mut App, n: usize, up: bool) {
    app.move_sel(n, if up { -1 } else { 1 });
    list_top(app);
}

fn list_top(app: &mut App) {
    let l = &mut app.nav[app.depth - 1];
    l.top = l.top.clamp((l.sel + 1).saturating_sub(ROWS2 as u16), l.sel);
}

fn new(app: &mut App) {
    let n = app.store.presets();
    if n >= PRESET_CAP {
        return app.note("16 presets", "delete one first");
    }
    let p = RangePreset { name: Buf::from(b"New range"), start: 14_400_000, end: 14_800_000, step: 10, mode: 1, narrow: true, skips: 0, resume: 0 };
    match app.store.put_preset(n, &p) {
        Ok(()) => {
            app.set_sel(n as usize);
            list_top(app);
            app.go(Screen::Range(n));
        }
        Err(e) => app.note("Not saved", e),
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let (s, sel) = (app.cur().s, app.cur().sel as usize);
    let n = match s {
        Screen::Range(_) => ROWS_N,
        Screen::Skips => app.scan.kept(),
        _ => app.store.presets() as usize,
    };
    match (ev, s) {
        (Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)), Screen::Range(i)) => {
            let up = k == Key::Up;
            if app.side_down[1] {
                app.side_used[1] = true;
                step(app, i, sel, if up { 1 } else { -1 });
            } else {
                app.move_sel(n, if up { -1 } else { 1 });
                app.hints_dirty = true;
            }
        }
        (Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)), _) => moved(app, n, k == Key::Up),
        (Ev::Short(Key::Menu), Screen::Range(i)) => match sel {
            0 => {
                if let Some(p) = preset(app, i) {
                    crate::text::open(app, crate::text::TextFor::PresetName(i), p.name.as_bytes());
                }
            }
            1 | 2 => entry::open(app, entry::For::Edge(i, sel == 2), None),
            r => step(app, i, r, 1),
        },
        (Ev::Short(Key::Exit | Key::Slot) | Ev::Long(Key::Exit), _) => {
            app.ask = Ask::Save;
            if matches!(ev, Ev::Short(_)) { app.back() } else { app.home() }
        }
        (Ev::Short(Key::Hash), Screen::Ranges) => app.ask = Ask::New,
        _ if n == 0 => {}
        (Ev::Short(Key::Menu), Screen::Ranges) => app.go(Screen::Range(sel as u8)),
        // SCAN-27
        (Ev::Short(Key::Side2), Screen::Ranges) => app.ask = Ask::Scan(sel as u8),
        (Ev::Short(Key::Star), Screen::Ranges) => ask(app, Ask::Preset(sel as u8)),
        // C13: MENU lets one back in, # all of them (asked first)
        (Ev::Short(Key::Menu), Screen::Skips) => {
            let k = &mut app.scan;
            k.skips.copy_within(sel + 1.., sel);
            k.skips[crate::scan::SKIPS - 1] = 0;
            k.skipped = k.skipped.saturating_sub(1);
            if sel + 1 == n && sel > 0 {
                moved(app, n, true);
            }
            app.part = true;
        }
        (Ev::Short(Key::Hash), Screen::Skips) => ask(app, Ask::Skips),
        _ => {}
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let (sel, top) = (nav.sel as usize, nav.top as usize);
    let mut l = Buf::<24>::new();
    match nav.s {
        Screen::Range(i) => {
            let Some(p) = preset(app, i) else {
                header(lcd, b"Range", b"MENU 0 1 4");
                return end2(lcd, LIST_Y, b"No such preset");
            };
            header(lcd, p.name.as_bytes(), span(&p).as_bytes());
            for r in 0..ROWS_N {
                let (l, v) = row_text(&p, r);
                row(lcd, r, None, l.as_bytes(), v.as_bytes(), r == sel, r == ROWS_N - 1, w::Cue::default());
            }
            clear_rows(lcd, ROWS_N);
            // the help, or what the range is
            if band_of(p.start) != band_of(p.end - 1) {
                help(lcd, b"Spans more than one band", b"MENU 0 1 4");
            } else {
                help_at(lcd, ROWS[sel % ROWS_N].1, b"MENU 0 1 4");
            }
        }
        Screen::Skips => {
            let n = app.scan.kept();
            let _ = uwrite!(l, "{} skipped", n);
            header(lcd, l.as_bytes(), b"this scan only");
            let mut y = LIST_Y;
            for i in top..top + ROWS2 {
                let Some((f, num)) = skip_at(app, i) else { break };
                let mut sub = Buf::<40>::new();
                if let Some(num) = num {
                    let mut c = Buf::<32>::new();
                    chan_label(num, &mut c);
                    sub.push(c.as_bytes());
                    if let Some(c) = app.store.get(num) {
                        sub.push(" · ".as_bytes());
                        sub.push(trim(&c.name));
                    }
                } else {
                    sub.push(band_name(f).as_bytes());
                }
                row2(lcd, y, &Row2 { title: w::freq3(f).as_bytes(), right: b"MHz", sub: sub.as_bytes(), selected: i == sel, ..Row2::default() }, cue2(top, n));
                y += ROW2_H;
            }
            end2(lcd, y, b"Nothing skipped");
        }
        _ => {
            let n = app.store.presets() as usize;
            let _ = uwrite!(l, "{} of {} presets", n, PRESET_CAP);
            header(lcd, l.as_bytes(), b"MENU 0 1 4");
            let mut y = LIST_Y;
            for i in top..top + ROWS2 {
                let Some(p) = preset(app, i as u8) else { break };
                let (mut sub, mut sk) = (Buf::<40>::new(), Buf::<12>::new());
                sub.push(STEPS[p.step as usize % STEPS.len()].1.as_bytes());
                sub.push(" · ".as_bytes());
                sub.push(MODES[p.mode as usize % MODES.len()].as_bytes());
                if !p.narrow {
                    sub.push(b" wide");
                }
                if p.skips > 0 {
                    let _ = uwrite!(sk, "{} skips", p.skips);
                }
                let mhz = span(&p);
                let r = Row2 { title: p.name.as_bytes(), right: mhz.as_bytes(), sub: sub.as_bytes(), sub_right: sk.as_bytes(), selected: i == sel, ..Row2::default() };
                row2(lcd, y, &r, cue2(top, n));
                y += ROW2_H;
            }
            end2(lcd, y, b"No range presets");
        }
    }
}
