//! The channel editor (Ferrite's, EDIT-1 to EDIT-7, CHAN-5; MENU 8 on a channel, or Console's hold SLOT): zone,
//! name and frequency at the top, fifteen settings in a grid of three. The slot follows each change at once; it is saved
//! (EDIT-4) as the cell is left, or a moment after the last step (a save rewrites 4 KB of the flash: stepping through
//! forty tones is one save, not forty); a new number moves the channel (EDIT-5). The RT-880 has no knob or ◀▶: ▲▼ move through the
//! cells, SIDE2 + ▲▼ change a value (the knob); MENU types the name or frequency, opens the tone picker on a
//! tone, elsewhere takes the next value; # sets the default (MENU-18); * undoes the last change; EXIT is done.
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::forms::{field_box, grid_cell};
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::store::CH_CAP;
use crate::{labels, App, Screen};
use ferrite_app::chan::{Channel, END_TONES, FLAG_APRS, FLAG_RX_ONLY, NO_ZONE, TAILS};
use ferrite_app::slot::{tone_at, tone_index, DEFAULT_CFG, SQ_GLOBAL};
use ferrite_ui::assets::UI_12;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cell {
    Mode,
    RxTone,
    TxTone,
    Offset,
    Power,
    Squelch,
    Busy,
    Scan,
    Aprs,
    RxOnly,
    EndTone,
    Tail,
    Number,
    Reverse,
    Home,
}

/// The settings (EDIT-2, the RT-880's: Ferrite's twelve, the end tone and tail, and Reverse, which Ferrite's editor doesn't
/// show).
const CELLS: [Cell; 15] = [
    Cell::Mode,
    Cell::RxTone,
    Cell::TxTone,
    Cell::Offset,
    Cell::Power,
    Cell::Squelch,
    Cell::Busy,
    Cell::Scan,
    Cell::Aprs,
    Cell::RxOnly,
    Cell::EndTone,
    Cell::Tail,
    Cell::Number,
    Cell::Reverse,
    Cell::Home,
];
const ZONE: u8 = 0;
const NAME: u8 = 1;
const FREQ: u8 = 2;
const GRID0: u8 = 3;
/// The Offset cell, where MENU types a split's transmit frequency.
pub(crate) const OFFSET: u8 = GRID0 + Cell::Offset as u8;
const LAST: u8 = GRID0 + CELLS.len() as u8 - 1;
const GX: i32 = 7;
const GY: i32 = 108;

#[derive(Clone, Copy)]
pub(crate) struct ChEdit {
    pub cell: u8,
    /// The channel before the last change (* undoes it).
    pub undo: Option<Channel>,
    /// The channel as changed and not saved yet, and when it last changed.
    pub work: Option<Channel>,
    pub at: u32,
    /// The same of a zone's settings (zones.rs).
    pub zone: Option<(u8, ferrite_app::data::ZoneCfg)>,
    /// And of a range preset (ranges.rs).
    pub preset: Option<(u8, ferrite_app::data::RangePreset)>,
}

/// An unsaved change is saved this long after the last step.
const SAVE_MS: u32 = 1500;

impl ChEdit {
    pub(crate) const fn new() -> Self {
        ChEdit { cell: 0, undo: None, work: None, at: 0, zone: None, preset: None }
    }
}

fn label(c: Cell) -> &'static str {
    match c {
        Cell::Mode => "Mode",
        Cell::RxTone => "RX tone",
        Cell::TxTone => "TX tone",
        Cell::Offset => "Offset",
        Cell::Power => "Power",
        Cell::Squelch => "Squelch",
        Cell::Busy => "Busy lock",
        Cell::Scan => "Scan",
        Cell::Aprs => "APRS",
        Cell::RxOnly => "RX only",
        Cell::EndTone => "End tone",
        Cell::Tail => "Tail",
        Cell::Number => "Number",
        Cell::Reverse => "Reverse",
        Cell::Home => "Home",
    }
}

/// MENU 8 on a channel slot (EDIT-2).
pub(crate) fn open(app: &mut App) {
    if app.scan.on {
        // it would go on under the editor, and the next change into whichever channel it had come to
        crate::scan::stop_ptt(app); // (on the hit it is stopped on, else where it started)
    }
    if channel(app).is_none() {
        return app.note("Not on a channel", "MENU 8 saves a VFO");
    }
    flush(app);
    app.ched = ChEdit::new();
    app.go(Screen::ChEdit);
}

/// CHAN-4: the active slot is on a channel that never transmits.
pub(crate) fn rx_only(app: &App) -> bool {
    channel(app).is_some_and(|c| c.flags & FLAG_RX_ONLY != 0)
}

/// EDIT-7: why a setting of the channel does nothing where it is. What the SI4732 has no use for goes with the squelch.
fn greyed(app: &App, cl: Cell) -> Option<&'static str> {
    app.greyed(match cl {
        Cell::Power => Item::Power,
        Cell::Mode | Cell::Scan | Cell::RxOnly | Cell::Number | Cell::Home => return None,
        _ => Item::Squelch,
    })
}

/// The cell the cursor is on, when it is greyed, and why.
fn on(app: &App) -> Option<(Cell, &'static str)> {
    let c = *CELLS.get(app.ched.cell.wrapping_sub(GRID0) as usize)?;
    Some((c, greyed(app, c)?))
}

fn channel(app: &App) -> Option<Channel> {
    let n = app.slots[app.active as usize].chan?;
    app.ched.work.filter(|c| c.num == n).or_else(|| app.store.get(n))
}

/// What the editor holds unsaved, saved now, and the other slots on that channel following it. False when it can't
/// be (said; the slot back on the channel as it is stored).
pub(crate) fn flush(app: &mut App) -> bool {
    crate::zones::flush(app);
    let Some(c) = app.ched.work.take() else { return true };
    let r = app.store.put(c);
    crate::chans::follow(app, c.num);
    if let Err(e) = r {
        app.ched.undo = None;
        app.note("Not saved", e);
    }
    r.is_ok()
}

/// SIDE1 + ▲▼ on a channel with a squelch of its own: the channel's (EDIT-4), saved once it has settled.
pub(crate) fn squelch(app: &mut App, l: u8) {
    let a = app.active as usize;
    if app.scan.on || !crate::chans::has_sq(app, a) {
        return;
    }
    hold(app, |c| c.cfg.squelch = l);
}

/// Hold ALARM on a channel: the channel's Reverse (VFO-7), saved the same way.
pub(crate) fn reverse(app: &mut App, on: bool) {
    hold(app, |c| c.cfg.reverse = on);
}

/// A change made on home to the active slot's channel, if it is on one: saved once it has settled.
fn hold(app: &mut App, f: impl FnOnce(&mut Channel)) {
    if let Some(mut c) = channel(app) {
        hold_for(app, c.num);
        f(&mut c);
        (app.ched.work, app.ched.at) = (Some(c), app.now);
    }
}

/// Another channel's unsaved change is saved before this one's takes its place.
fn hold_for(app: &mut App, num: u16) {
    if app.ched.work.is_some_and(|w| w.num != num) {
        flush(app);
    }
}

/// Saves once the value has settled.
pub(crate) fn tick(app: &mut App) {
    if app.now.wrapping_sub(app.ched.at) >= SAVE_MS {
        if app.ched.work.is_some() || app.ched.zone.is_some() {
            flush(app);
        }
        if app.ched.preset.is_some() {
            let _ = app.serve(crate::Screen::Lists, crate::ranges::Job::Save);
        }
    }
}

/// The change taken, the old kept for undo, the slot following the channel. (Not its number: [`renumber`].)
fn commit(app: &mut App, old: Channel, c: Channel, undo: bool) {
    let a = app.active;
    if !in_range(a, c.cfg.rx_of(c.rx)) {
        return app.note("Not saved", range_text(a)); // reversed, the side it listens on
    }
    hold_for(app, c.num);
    (app.ched.work, app.ched.at) = (Some(c), app.now);
    crate::chans::apply(app, a, &c);
    app.ched.undo = if undo { Some(old) } else { None };
    app.part = true;
    app.hints_dirty = true;
}

/// The channel as `c`, which has another number (EDIT-5), saved at once: its position, its places among the zones' priority channels and
/// everything here that goes by the number (CHAN-18: the home channel) with it. The old one goes last: a power cut leaves both, and what
/// goes by a number names one that is there.
fn renumber(app: &mut App, c: Channel) {
    let Some(old) = channel(app) else { return };
    if app.store.has(c.num) {
        return app.note("Not saved", "that number is in use");
    }
    app.ched.work = None; // what it held is in `c`
    let mut r = app.store.put(c);
    if r.is_ok() {
        r = app.store.set_position::<1>(c.num, app.store.position(old.num));
        if r.is_err() {
            let _ = app.store.delete(c.num);
        }
    }
    if let Err(e) = r {
        return app.note("Not saved", e);
    }
    for z in 0..app.store.zones() {
        let mut g = app.store.zone_cfg(z);
        if g.pri.contains(&Some(old.num)) {
            g.pri = g.pri.map(|n| if n == Some(old.num) { Some(c.num) } else { n });
            r = r.and(app.store.put_zone(z, crate::store::trim(&app.store.zone_name(z)), g));
        }
    }
    if crate::chans::renumbered::<1>(app, old.num, c.num) {
        r = r.and(app.save_settings());
    }
    if let Err(e) = r.and_then(|_| app.store.delete(old.num)) {
        app.note("Old number kept", e);
    }
    app.ched.undo = Some(old);
    app.part = true;
    app.hints_dirty = true;
}

fn edit(app: &mut App, f: impl Fn(&mut Channel)) {
    change(app, &f);
}

/// (One copy of it, not one for each value it changes: 1 KB.)
fn change(app: &mut App, f: &dyn Fn(&mut Channel)) {
    let Some(old) = channel(app) else { return };
    let mut c = old;
    f(&mut c);
    if let Some((c, why)) = on(app) {
        return app.note(label(c), why);
    }
    if c != old {
        commit(app, old, c, true);
    }
}

/// CHAN-18: the one home channel, where hold 0 goes. (\* undoes the channel's changes; this isn't in its record.)
fn set_home(app: &mut App, num: Option<u16>) {
    (app.set.home_ch, app.dirty, app.ched.undo, app.part) = (num, true, None, true);
    app.hints_dirty = true;
}

/// The name typed (text entry's MENU).
pub(crate) fn set_name(app: &mut App, name: &[u8]) {
    edit(app, |c| {
        c.name = [0; 16];
        let n = name.len().min(16);
        c.name[..n].copy_from_slice(&name[..n]);
    });
    flush(app); // typed and kept: no more steps to wait for
}

/// The frequency typed (frequency entry's MENU).
pub(crate) fn set_freq(app: &mut App, f: Freq10) {
    edit(app, |c| c.rx = f);
    flush(app);
}

/// The offset or the split typed (its entry's MENU).
pub(crate) fn set_shift(app: &mut App, o: i32, split: bool) {
    edit(app, |c| (c.cfg.offset, c.cfg.split) = (o, split));
    flush(app);
}

fn wrap(i: i32, n: i32) -> i32 {
    i.rem_euclid(n.max(1))
}

/// A cell's value a step that way (the knob, EDIT-3).
fn step(app: &mut App, cell: u8, d: i32) {
    let Some(c0) = channel(app) else { return };
    let zones = app.store.zones() as i32;
    let fstep = STEP_F[app.slots[app.active as usize].step_now() as usize];
    let a = app.active;
    if cell == ZONE {
        let i = if c0.zone == NO_ZONE { zones } else { c0.zone as i32 };
        let n = wrap(i + d, zones + 1);
        return edit(app, |c| c.zone = if n == zones { NO_ZONE } else { n as u16 });
    }
    if cell == FREQ {
        let f = stepped(c0.rx, fstep, d);
        if in_range(a, f) {
            edit(app, |c| c.rx = f);
        }
        return;
    }
    let Some(&cl) = CELLS.get(cell.wrapping_sub(GRID0) as usize) else { return };
    match cl {
        Cell::Mode => {
            let i = MODE_IDS.iter().position(|&m| m == c0.cfg.mode).map_or(255, |i| i as u8);
            let l = crate::edit::choices(app, Item::Mode).unwrap_or(&[0]);
            let m = MODE_IDS[crate::edit::next_of(l, i, d) as usize];
            edit(app, |c| (c.cfg.mode, c.cfg.narrow) = (m, matches!(m, 1 | 7)));
        }
        Cell::RxTone => edit(app, |c| c.cfg.rx_tone = tone_at(tone_index(c.cfg.rx_tone) + d)),
        Cell::TxTone => edit(app, |c| c.cfg.tx_tone = tone_at(tone_index(c.cfg.tx_tone) + d)),
        Cell::Offset => {
            let o = next_offset(c0.cfg.offset, d);
            edit(app, |c| (c.cfg.offset, c.cfg.split) = (o, false));
        }
        Cell::Power => edit(app, |c| c.cfg.power = wrap(c.cfg.power as i32 + d, 3) as u8),
        Cell::Squelch => edit(app, |c| c.cfg.squelch = wrap(c.cfg.squelch.min(SQ_GLOBAL) as i32 + d, SQ_GLOBAL as i32 + 1) as u8),
        Cell::Busy => edit(app, |c| c.cfg.busy ^= 1),
        Cell::Scan => edit(app, |c| c.set_scan(wrap(c.scan() as i32 + d, 3) as u8)),
        Cell::Aprs => edit(app, |c| c.flags ^= FLAG_APRS),
        Cell::RxOnly => edit(app, |c| c.flags ^= FLAG_RX_ONLY),
        Cell::Reverse => edit(app, |c| c.cfg.reverse ^= true),
        Cell::EndTone => edit(app, |c| c.tones = c.tones & !7 | wrap((c.tones & 7) as i32 + d, END_TONES.len() as i32) as u8),
        Cell::Tail => edit(app, |c| c.tones = c.tones & !0x18 | (wrap((c.tones >> 3 & 3) as i32 + d, TAILS.len() as i32) as u8) << 3),
        Cell::Number => {
            // the next free number that way (EDIT-5)
            let free = (1..CH_CAP as i32).map(|k| wrap(c0.num as i32 + d.signum() * k, CH_CAP as i32) as u16).find(|&n| app.store.get(n).is_none());
            if let Some(n) = free {
                renumber(app, Channel { num: n, ..c0 });
            }
        }
        Cell::Home => set_home(app, if app.set.home_ch == Some(c0.num) { None } else { Some(c0.num) }),
    }
}

/// MENU-18: back to the default.
fn reset(app: &mut App, cell: u8) {
    if cell == ZONE {
        return edit(app, |c| c.zone = NO_ZONE);
    }
    let Some(&cl) = CELLS.get(cell.wrapping_sub(GRID0) as usize) else { return };
    if cl == Cell::Home && app.set.home_ch == channel(app).map(|c| c.num) {
        return set_home(app, None);
    }
    edit(app, |c| match cl {
        Cell::Mode => (c.cfg.mode, c.cfg.narrow) = (DEFAULT_CFG.mode, DEFAULT_CFG.narrow),
        Cell::RxTone => c.cfg.rx_tone = 0,
        Cell::TxTone => c.cfg.tx_tone = 0,
        Cell::Offset => (c.cfg.offset, c.cfg.split) = (0, false),
        Cell::Power => c.cfg.power = DEFAULT_CFG.power,
        Cell::Squelch => c.cfg.squelch = SQ_GLOBAL,
        Cell::Busy => c.cfg.busy = 0,
        Cell::Scan => c.set_scan(0),
        Cell::Aprs => c.flags &= !FLAG_APRS,
        Cell::RxOnly => c.flags &= !FLAG_RX_ONLY,
        Cell::Reverse => c.cfg.reverse = false,
        Cell::EndTone => c.tones &= !7,
        Cell::Tail => c.tones &= !0x18,
        Cell::Number | Cell::Home => {}
    });
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    if channel(app).is_none() {
        return app.home();
    }
    let cell = app.ched.cell;
    match ev {
        // the knob: SIDE2 + ▲▼
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if app.side_down[1] => {
            app.side_used[1] = true;
            step(app, cell, if ev.key() == Key::Up { 1 } else { -1 });
        }
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => {
            flush(app);
            app.ched.cell = cell.saturating_sub(1);
            app.part = true;
            app.hints_dirty = true;
        }
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => {
            flush(app);
            app.ched.cell = (cell + 1).min(LAST);
            app.part = true;
            app.hints_dirty = true;
        }
        Ev::Short(Key::Menu) => match cell {
            NAME => {
                let c = channel(app).map(|c| c.name).unwrap_or([0; 16]);
                crate::text::open(app, crate::text::TextFor::ChannelName, crate::store::trim(&c));
            }
            FREQ => {
                crate::entry::open(app, crate::entry::For::Channel, None);
            }
            c if matches!(CELLS.get(c.wrapping_sub(GRID0) as usize), Some(Cell::RxTone | Cell::TxTone)) => {
                if flush(app) {
                    crate::tones::open(app);
                }
            }
            OFFSET if on(app).is_none() => crate::entry::open(app, crate::entry::For::Split, None),
            _ => step(app, cell, 1),
        },
        Ev::Short(Key::Hash) => reset(app, cell),
        Ev::Short(Key::Star) => {
            if let (Some(u), Some(cur)) = (app.ched.undo, channel(app)) {
                if u.num != cur.num {
                    renumber(app, u);
                    app.ched.undo = None;
                } else {
                    commit(app, cur, u, false);
                }
            }
        }
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => {
            flush(app);
            if matches!(ev, Ev::Short(_)) { app.back() } else { app.home() }
        }
        _ => {}
    }
}

/// A channel's own of a setting's choices: Global, or the choice before `v` (Ferrite's `END_TONES`, and `TAILS`: off and on).
fn or_global(it: Item, v: u8) -> &'static str {
    const _: () = {
        assert!(END_TONES.len() == END_TONE_LIST.len() + 1 && TAILS.len() == OFF_ON.len() + 1);
        assert!(labels::same(END_TONES[0], "Global") && labels::same(TAILS[0], "Global"));
        let mut i = 1;
        while i < END_TONES.len() {
            assert!(labels::same(END_TONES[i], END_TONE_LIST[i - 1]) && (i > OFF_ON.len() || labels::same(TAILS[i], OFF_ON[i - 1])));
            i += 1;
        }
    };
    if v == 0 { "Global" } else { labels::choice(it, v - 1) }
}

fn value(app: &App, c: &Channel, cl: Cell, b: &mut Buf<16>) {
    b.clear();
    match cl {
        Cell::Mode => b.push(mode_name(c.cfg.mode).as_bytes()),
        Cell::RxTone | Cell::TxTone => {
            let t = tone_text(if cl == Cell::RxTone { c.cfg.rx_tone } else { c.cfg.tx_tone });
            b.push(if t.is_empty() { b"Off" as &[u8] } else { t.as_bytes() });
        }
        Cell::Offset => {
            let o = if c.cfg.reverse { shift_chip(c.cfg.offset, c.cfg.split, true) } else { shift_text(c.cfg.offset, c.cfg.split) };
            match o.as_bytes() {
                b"" => b.push(b"Simplex"),
                // no room for the space: "TX433.475"
                [b'T', b'X', _, f @ ..] => {
                    b.push(b"TX");
                    b.push(f);
                }
                o => b.push(o),
            }
        }
        Cell::Power => b.push(crate::labels::choice(Item::Power, c.cfg.power.min(2)).as_bytes()),
        Cell::Squelch if c.cfg.squelch >= SQ_GLOBAL => b.push(b"Slot"),
        Cell::Squelch => b.push(&[b'0' + c.cfg.squelch]),
        Cell::Busy => b.push(if c.cfg.busy != 0 { b"On" as &[u8] } else { b"Off" }),
        Cell::Scan => b.push([b"On" as &[u8], b"Skip", b"Priority"][c.scan() as usize]),
        Cell::Aprs => b.push(if c.flags & FLAG_APRS != 0 { b"On" as &[u8] } else { b"Off" }),
        Cell::RxOnly => b.push(if c.flags & FLAG_RX_ONLY != 0 { b"On" as &[u8] } else { b"Off" }),
        Cell::Reverse => b.push(if c.cfg.reverse { b"On" as &[u8] } else { b"Off" }),
        Cell::EndTone => b.push(or_global(Item::EndTone, (c.tones & 7) % END_TONES.len() as u8).as_bytes()),
        Cell::Tail => b.push(or_global(Item::Beep, (c.tones >> 3 & 3) % TAILS.len() as u8).as_bytes()),
        Cell::Number => {
            let _ = uwrite!(b, "{}", c.num as u32 + 1);
        }
        Cell::Home => b.push(if app.set.home_ch == Some(c.num) { b"Yes" as &[u8] } else { b"No" }),
    }
}

/// Ferrite's drawing (ui/rt950/chedit.rs render).
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let Some(ch) = channel(app) else { return };
    let a = app.active;
    let cell = app.ched.cell;
    // the top line: letter, number, the zone box, EDIT
    let zone = if ch.zone == NO_ZONE { Buf::<16>::from(b"None" as &[u8]) } else { crate::chans::zone_name(app, ch.zone) };
    w::badge(lcd, 7, 26, a, true, BG);
    let mut l = Buf::<16>::new();
    let _ = uwrite!(l, "CH {}", ch.num as u32 + 1);
    let lw = text4_width(l.as_bytes(), &UI_12);
    let zx = 27 + lw + 5;
    w::field(lcd, 27, zx - 27, 24, 41, 38, l.as_bytes(), &w::st(&UI_12, TEXT, BG, Align::Left));
    field_box(lcd, zx, 23, 190 - zx, 20, b"Zone", zone.as_bytes(), cell == ZONE, false);
    lcd.fill(190, 23, 2, 20, BG);
    w::tag(lcd, 232, 25, b"EDIT", BLUE, BG);
    field_box(lcd, 7, 46, 226, 20, b"Name", crate::store::trim(&ch.name), cell == NAME, false);
    let f = app.shown(&Slot { f: ch.rx, marks: ch.cfg.step.min(15), ..app.slots[a as usize] });
    w::freq(lcd, 7, 232, 103, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
    lcd.fill(7, 105, 225, 2, if cell == FREQ { BLUE } else { BG });
    for (i, c) in CELLS.into_iter().enumerate() {
        let mut v = Buf::<16>::new();
        value(app, &ch, c, &mut v);
        let (x, y) = (GX + (i as i32 % 3) * 77, GY + (i as i32 / 3) * 34);
        grid_cell(lcd, x, y, 72, 29, label(c).as_bytes(), v.as_bytes(), cell == GRID0 + i as u8, greyed(app, c).is_some());
    }
    let mut why = Buf::<40>::new();
    if let Some((c, s)) = on(app) {
        for s in [label(c), ": ", s] {
            why.push(s.as_bytes());
        }
    }
    let note: &[u8] = match cell {
        _ if !why.is_empty() => why.as_bytes(),
        ZONE => b"SIDE2+UP/DN: another zone",
        NAME => b"MENU: type the name, 16 at most",
        FREQ => b"MENU: type it. SIDE2+UP/DN: step",
        c => match CELLS.get(c.wrapping_sub(GRID0) as usize) {
            Some(Cell::Number) => b"SIDE2+UP/DN: next free number",
            Some(Cell::Home) => b"Hold 0 on home tunes it",
            Some(Cell::RxTone | Cell::TxTone) => b"MENU: tone picker. #: off",
            Some(Cell::Offset) => b"MENU: type TX. SIDE2+UP/DN: next",
            _ => b"MENU: next value. #: default",
        },
    };
    w::field(lcd, 7, 226, 278, 295, 291, note, &w::st(&UI_12, if why.is_empty() { SUB } else { AMBER }, BG, Align::Left));
}
