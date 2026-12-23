//! Direct entry: digits on home. On a VFO a frequency (Ferrite's A1), after three digits the point by itself; on a
//! channel a channel's number (A2, CHAN-21); a fifth digit (145500) or \* (145\*5) makes it a frequency after all.
use crate::digits::DIG_46;
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::App;
use ferrite_ui::canvas;
use ferrite_ui::fonts::BODY;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// What a typed frequency is for. Set each time the screen opens, so one left unfinished changes nothing later.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum For {
    /// The active slot, its VFO.
    Vfo,
    /// The active slot, on a channel: another channel's number.
    Number,
    /// The channel in the editor (v0.43).
    Channel,
    /// Add repeater's output (A10).
    Repeater,
    /// A split's transmit frequency (VFO-16), the active slot's or the channel's in the editor.
    Split,
    /// The band scope's centre (SCOPE-3).
    Scope,
    /// The active slot's offset (hold 8, VFO-26): an amount, below its receive frequency (true) or above.
    Offset(bool),
}

/// The offsets that can be typed (Ferrite's): 10 kHz to 100 MHz.
const OFFSETS: core::ops::RangeInclusive<Freq10> = 1_000..=10_000_000;

/// Hold 8: the way the slot's shift goes now, or without one the band's usual way.
pub(crate) fn open_offset(app: &mut App) {
    if app.refused(Item::Offset) {
        return;
    }
    let sl = &app.slots[app.active as usize];
    let now = if sl.offset != 0 && !sl.split { sl.offset } else { crate::save::usual_shift(app, sl.f) };
    open(app, For::Offset(now < 0), None);
}

/// The screen opened on its first digit (or empty).
pub(crate) fn open(app: &mut App, what: For, first: Option<u8>) {
    app.entry_for = what;
    app.entry.clear();
    if let Some(d) = first {
        type_digit(app, d);
    }
    app.go(crate::Screen::Entry);
}

/// \*: the point; after three digits it came by itself, and with one digit more \* moves it there: 1296 MHz is
/// 1 2 9 6 \*.
fn star(app: &mut App) {
    if app.entry_for == For::Number {
        app.entry_for = For::Vfo;
        app.full = true;
    }
    let s = app.entry.as_bytes();
    if !s.is_empty() && !s.contains(&b'.') {
        app.entry.push(b".");
    } else if s.len() == 5 && s[3] == b'.' && s[0] == b'1' {
        let t = [s[0], s[1], s[2], s[4], b'.'];
        app.entry.set(&t);
    }
}

pub(crate) fn type_digit(app: &mut App, d: u8) {
    if app.entry_for == For::Number {
        let mut t = [0u8; 4];
        if app.entry.len() < t.len() {
            app.entry.push(&[b'0' + d]);
            return;
        }
        // more digits than any channel's number has: a frequency, its point after the third
        t.copy_from_slice(app.entry.as_bytes());
        app.entry_for = For::Vfo;
        app.entry.set(&[t[0], t[1], t[2], b'.', t[3]]);
        app.full = true;
    }
    if app.entry.len() >= 10 {
        return;
    }
    app.entry.push(&[b'0' + d]);
    let s = app.entry.as_bytes();
    let point = !s.contains(&b'.') && s.len() == 3;
    if point {
        app.entry.push(b".");
    }
}

/// MHz as typed ("145.5", "98.") in 10 Hz units.
pub(crate) fn parse(s: &[u8]) -> Option<Freq10> {
    if s.is_empty() {
        return None;
    }
    let (mut int, mut frac, mut fd, mut point) = (0u32, 0u32, 0, false);
    for &c in s {
        match c {
            b'.' => point = true,
            b'0'..=b'9' if point => {
                if fd < 5 {
                    frac = frac * 10 + (c - b'0') as u32;
                    fd += 1;
                }
            }
            // (more digits than any frequency has, with the point deleted: too high, and never wrapped round to one)
            b'0'..=b'9' => int = int.saturating_mul(10).saturating_add((c - b'0') as u32),
            _ => {}
        }
    }
    while fd < 5 {
        frac *= 10;
        fd += 1;
    }
    Some(int.saturating_mul(100_000).saturating_add(frac))
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Short(Key::Digit(d)) => {
            type_digit(app, d);
            app.part = true;
        }
        Ev::Short(Key::Star) => {
            star(app);
            app.part = true;
        }
        // VFO-26.5: ▲ the offset up, ▼ down
        Ev::Down(Key::Up) | Ev::Down(Key::Down) if matches!(app.entry_for, For::Offset(_)) => {
            app.entry_for = For::Offset(ev.key() == Key::Down);
            app.part = true;
        }
        Ev::Short(Key::Menu) => go(app),
        Ev::Short(Key::Exit) => {
            if app.entry.is_empty() {
                app.back();
            } else {
                let mut t = [0u8; 12];
                let n = app.entry.len();
                t[..n].copy_from_slice(app.entry.as_bytes());
                app.entry.set(&t[..n - 1]);
                app.part = true;
            }
        }
        Ev::Long(Key::Exit) => app.back(),
        _ => {}
    }
}

/// The channel the typed number names (1 is the first), as a stored one.
fn typed_channel(app: &App) -> Option<ferrite_app::chan::Channel> {
    let n = app.entry.as_bytes().iter().fold(0u16, |n, c| n * 10 + (c - b'0') as u16);
    app.store.get(n.checked_sub(1)?)
}

fn go_number(app: &mut App) {
    let a = app.active;
    if app.entry.is_empty() {
        return app.back();
    }
    match typed_channel(app) {
        None => app.note("No such channel", "that number is empty"),
        Some(c) if !in_range(a, c.rx) => app.note("Out of range", range_text(a)),
        Some(c) => {
            crate::scan::leave(app, a);
            crate::chans::tune(app, a, c.num);
            app.home();
        }
    }
}

/// The frequency typed. VFO-18.2: three decimals are an airband channel's name where the slot shows those.
#[inline(never)]
fn typed(app: &App) -> Option<Freq10> {
    let t = app.entry.as_bytes();
    let f = parse(t);
    if app.entry_for == For::Vfo && t.len() > 3 && t[t.len() - 4] == b'.' && app.names(&app.slots[app.active as usize]) {
        return f.map(|f| ferrite_core::freq::channel_freq(f).unwrap_or(f));
    }
    f
}

fn go(app: &mut App) {
    let a = app.active;
    if app.entry_for == For::Number {
        return go_number(app);
    }
    let f = typed(app);
    let shift = match (app.entry_for, f) {
        (For::Offset(_), Some(f)) if !OFFSETS.contains(&f) => return app.note("Offset", "10 kHz to 100 MHz"),
        (For::Offset(down), Some(f)) => Some((if down { -(f as i32) } else { f as i32 }, false)),
        (For::Split, Some(f)) if in_range(a, f) => Some((f as i32, true)),
        _ => None,
    };
    if let Some((o, split)) = shift {
        app.back();
        if app.cur().s == crate::Screen::ChEdit {
            return crate::chedit::set_shift(app, o, split);
        }
        let sl = &mut app.slots[a as usize];
        (sl.offset, sl.split) = (o, split);
        crate::chans::keep(app, Item::Offset);
        return;
    }
    match f {
        Some(f) if in_range(a, f) => {
            app.back();
            match app.entry_for {
                For::Channel => crate::chedit::set_freq(app, f),
                For::Repeater => crate::save::set_freq(app, f),
                For::Scope => crate::scope::recentre(app, f),
                For::Vfo | For::Number | For::Offset(_) | For::Split => {
                    crate::chans::to_vfo(app, a, f);
                    let mode = app.slots[a as usize].mode;
                    app.push(Cmd::Tune { slot: a, f, mode });
                }
            }
        }
        Some(_) => app.note("Out of range", range_text(a)),
        None => app.back(),
    }
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let a = app.active;
    let number = app.entry_for == For::Number;
    let offset = matches!(app.entry_for, For::Offset(_));
    let split = app.entry_for == For::Split;
    if d == Draw::Full {
        canvas::banded(lcd, 0, HEAD_Y, W, 22, BG, |b| {
            w::badge(b, 8, HEAD_Y + 4, a, true, BG);
            b.text4(28, HEAD_Y + 15, if number { b"Channel number" } else if offset { b"Offset, MHz" } else if split { b"Split: TX frequency, MHz" } else { b"Frequency, MHz" }, &BODY, TEXT, BG);
        });
        let t: &[u8] = if number {
            b"MENU goes to it, EXIT deletes. For a frequency type all of it (145500), or * for the point (145*5)."
        } else if offset {
            b"The repeater offset: 7*6 is 7.6. UP makes it +, DOWN -; MENU keeps it."
        } else if split {
            b"Transmit here whatever RX is on. MENU keeps it, EXIT keeps the old shift."
        } else {
            b"After three digits the point comes by itself; * types it sooner (98*5 is 98.5) or later (1296*). MENU tunes, EXIT deletes."
        };
        w::wrap(lcd, 8, 224, 222, 296, 236, 15, t, &BODY, SUB, BG);
    }
    let e = app.entry;
    canvas::banded(lcd, 0, 44, W, 64, BG, |b| {
        let x = 14 + b.text4(14, 100, e.as_bytes(), &DIG_46, FREQ, BG);
        b.fill(x + 3, 97, 16, 4, BLUE);
    });
    if number {
        let c = typed_channel(app);
        let name = c.map(|c| c.name).unwrap_or([0; 16]);
        let name = match c {
            Some(_) => crate::store::trim(&name),
            None if e.is_empty() => b"-",
            None => b"empty",
        };
        let zone = c.map(|c| if c.zone < app.store.zones() { crate::chans::zone_name(app, c.zone) } else { Buf::from(b"None" as &[u8]) });
        let f = c.map(|c| w::freq3(c.rx));
        for (y, k, v) in [(112, "Name", name), (134, "Zone", zone.as_ref().map_or(b"-" as &[u8], |z| z.as_bytes())), (156, "Frequency", f.as_ref().map_or(b"-" as &[u8], |f| f.as_bytes()))] {
            w::kv(lcd, y, 22, &w::KV_STATUS, k.as_bytes(), v, TEXT, false, w::Cue::default());
        }
        return;
    }
    let f = parse(e.as_bytes());
    if let For::Offset(down) = app.entry_for {
        // the offset now, which way this one goes, and where it would transmit
        let sl = app.slots[a as usize];
        let now = sl.shift_text();
        let tx = f.filter(|f| OFFSETS.contains(f)).map(|f| w::freq3(if down { sl.f.saturating_sub(f) } else { sl.f + f }));
        let tx = tx.as_ref().map_or(b"-" as &[u8], |t| t.as_bytes());
        for (y, k, v) in [(112, "Now", if now.is_empty() { b"Off" } else { now.as_bytes() }), (134, "Shift", if down { b"-" } else { b"+" }), (156, "TX", tx)] {
            w::kv(lcd, y, 22, &w::KV_STATUS, k.as_bytes(), v, TEXT, false, w::Cue::default());
        }
        return;
    }
    let band_t = match f {
        Some(f) => band(f),
        None => "-",
    };
    w::kv(lcd, 112, 22, &w::KV_STATUS, b"Band", band_t.as_bytes(), TEXT, false, w::Cue::default());
    let (k, v): (&[u8], _) = if split {
        (b"Now", crate::menu::row_value(app, &crate::menu::QUICK[4])) // MENU 5's
    } else {
        let step = crate::menu::here(app, Item::Step);
        (b"Step", value_text(step, app.get(step)))
    };
    w::kv(lcd, 134, 22, &w::KV_STATUS, k, v.as_bytes(), TEXT, false, w::Cue::default());
    w::kv(lcd, 156, 22, &w::KV_STATUS, b"This slot", range_text(a).as_bytes(), TEXT, false, w::Cue::default());
    let bad = matches!(f, Some(x) if !in_range(a, x));
    canvas::banded(lcd, 0, 184, W, 22, BG, |b| {
        if bad {
            b.text4(8, 199, b"Out of range for this slot", &BODY, AMBER, BG);
        }
    });
}
