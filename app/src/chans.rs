//! Zones and their channels (Ferrite's channel browser), from the store; MENU tunes the active slot to one. The
//! last row of the zones is All: every channel, those in no zone too. Hold MENU edits the zone (zones.rs) or the
//! channel (Ferrite's SLOT, and Edit among a channel's actions), # makes a new zone or skips the channel, * deletes
//! after asking.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::store::trim;
use crate::zones::{self, Ask};
use crate::{App, Screen};
use ferrite_app::chan::FLAG_SKIP;
use ferrite_app::slot::SQ_GLOBAL;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Slot `s` onto a frequency of its own (typed, or from the scope or the counter). Off a channel, the channel's
/// shift and tones stay behind (Ferrite's VFO has its own settings, never the channel's), so PTT transmits on the
/// frequency shown; V/M goes back to the channel.
pub(crate) fn to_vfo(app: &mut App, s: u8, f: Freq10) {
    crate::scan::leave(app, s);
    let sl = &mut app.slots[s as usize];
    if let Some(n) = sl.chan.take() {
        (sl.tone, sl.rx_tone, sl.offset, sl.split, sl.reverse) = (0, 0, 0, false, false);
        sl.sq = app.own_sq[s as usize];
        app.last_chan[s as usize] = Some(n);
    }
    sl.to(f);
}

/// Slot `a` is on a channel with a squelch of its own (CHAN-14).
pub(crate) fn has_sq(app: &App, a: usize) -> bool {
    app.slots[a].chan.and_then(|n| app.store.get(n)).is_some_and(|c| c.cfg.squelch < SQ_GLOBAL)
}

/// Slot `sl` (its own squelch `own`) off its channel, a copy of it on the VFO, reversed if it was: it hears and sends
/// as it did.
pub(crate) fn off(sl: &mut Slot, own: u8) {
    (sl.chan, sl.sq) = (None, own);
}

/// Channel `num` was changed or deleted: the slots on it follow, retuned to what it now is, or back to VFO.
pub(crate) fn follow(app: &mut App, num: u16) {
    for s in 0..SLOTS as u8 {
        if app.slots[s as usize].chan == Some(num) {
            if app.store.has(num) {
                tune(app, s, num);
            } else {
                off(&mut app.slots[s as usize], app.own_sq[s as usize]);
            }
        }
    }
    // CHAN-18: the home channel deleted, there is none
    if app.set.home_ch == Some(num) && !app.store.has(num) {
        (app.set.home_ch, app.dirty) = (None, true);
    }
    app.full = true;
}

/// EDIT-4: a setting kept (MENU) with the slot on a channel goes into the channel too: its mode, shift or power, and
/// its squelch when it has one of its own. (The tones: the tone picker.) False when the channel couldn't be saved.
pub(crate) fn keep(app: &mut App, it: Item) -> bool {
    let sl = app.slots[app.active as usize];
    if app.scan.on {
        return true;
    }
    let Some(old) = sl.chan.and_then(|n| app.store.get(n)) else { return true };
    let mut c = old;
    match it {
        Item::Mode if c.cfg.mode != sl.mode => (c.cfg.mode, c.cfg.narrow) = (sl.mode, matches!(sl.mode, 1 | 7)),
        Item::Offset => (c.cfg.offset, c.cfg.split) = (sl.offset, sl.split),
        Item::Power if c.cfg.power.min(2) != sl.power => c.cfg.power = sl.power,
        Item::Squelch if c.cfg.squelch < SQ_GLOBAL => c.cfg.squelch = sl.sq,
        _ => return true,
    }
    c == old || put(app, c)
}

/// A channel saved, said (whether it was), and the slots on it following.
pub(crate) fn put(app: &mut App, c: ferrite_app::chan::Channel) -> bool {
    let r = app.store.put(c);
    match r {
        Ok(()) => {
            follow(app, c.num);
            app.note("Saved", "into the channel")
        }
        Err(e) => app.note("Not saved", e),
    }
    r.is_ok()
}

/// Slot `s` to channel `num`: its frequency, mode, tone and shift or split.
pub(crate) fn tune(app: &mut App, s: u8, num: u16) {
    if let Some(c) = app.store.get(num) {
        apply(app, s, &c);
    }
}

/// Slot `s` as channel `c` has it (in the editor, not saved yet).
pub(crate) fn apply(app: &mut App, s: u8, c: &ferrite_app::chan::Channel) {
    let k = s as usize;
    app.slots[k] = slot_on(&app.slots[k], app.own_sq[k], c);
    app.push(Cmd::Tune { slot: s, f: c.rx, mode: app.slots[k].mode });
}

/// The mode channel `c` is received in: its own, but for WFM outside 64-108 MHz (the broadcast receiver's, which stops
/// there): FM, which BK-A hears. Nothing was heard there until v0.86, and with the slot active Watch stopped too. The channel stays as stored, and receive only (`tx::refusal_for`), until its mode is set.
pub(crate) fn mode_on(c: &ferrite_app::chan::Channel) -> u8 {
    let f = c.cfg.rx_of(c.rx);
    if c.cfg.mode == 6 && !si_receives(f, 6) && bk_receives(f, 0) { 0 } else { c.cfg.mode }
}

/// Slot `sl` (its own squelch `own`) as it is on channel `c`.
pub(crate) fn slot_on(sl: &Slot, own: u8, c: &ferrite_app::chan::Channel) -> Slot {
    Slot {
        f: c.rx,
        mode: mode_on(c),
        // v0.43: the channel's power, and its squelch unless it follows the slot's (SQ_GLOBAL, CHAN-14)
        sq: if c.cfg.squelch < SQ_GLOBAL { c.cfg.squelch } else { own },
        power: c.cfg.power.min(2),
        tone: c.cfg.tx_tone,
        rx_tone: c.cfg.rx_tone,
        offset: c.cfg.offset,
        split: c.cfg.split,
        reverse: c.cfg.reverse,
        step: sl.step,
        chan: Some(c.num),
    }
}

fn count(app: &App, s: Screen) -> usize {
    match s {
        Screen::Channels(z) => app.store.zone_len(z as u16),
        _ => app.store.zones() as usize + 1,
    }
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    let n = count(app, app.cur().s);
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(n, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(n, 1),
        Ev::Short(Key::Menu) => open(app),
        Ev::Short(Key::Digit(d)) if d >= 1 && (d as usize) <= n => {
            app.set_sel(d as usize - 1);
            open(app);
        }
        Ev::Long(Key::Menu) | Ev::Short(Key::Slot | Key::Hash | Key::Star) => act(app, ev.key()),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// What a key does to the zone or channel picked (not to All).
fn act(app: &mut App, k: Key) {
    let nav = app.cur();
    let Screen::Channels(z) = nav.s else {
        return match k {
            Key::Hash => zones::new(app),
            _ if nav.sel >= app.store.zones() => {}
            Key::Star => zones::ask(app, Ask::Zone(nav.sel as u8)),
            _ => app.go(Screen::Zone(nav.sel as u8)),
        };
    };
    let Some(mut c) = app.store.nth(z as u16, nav.sel as usize) else { return };
    match k {
        Key::Hash => {
            c.flags ^= FLAG_SKIP;
            let r = app.store.put(c);
            follow(app, c.num);
            match r {
                Ok(()) => app.note_buf(if c.skip() { "Skipped in scans" } else { "Back in scans" }, trim(&c.name)),
                Err(e) => app.note("Not saved", e),
            }
        }
        Key::Star => zones::ask(app, Ask::Channel(c.num)),
        // Ferrite's Edit: in place, on the active slot
        _ if take(app, &c) => crate::chedit::open(app),
        _ => {}
    }
}

/// The list's cursor on something that is still there.
pub(crate) fn settle(app: &mut App) {
    let nav = app.cur();
    let n = count(app, nav.s);
    if nav.sel as usize >= n {
        app.set_sel(n.saturating_sub(1));
    }
}

/// The active slot onto channel `c`, if it can tune it.
fn take(app: &mut App, c: &ferrite_app::chan::Channel) -> bool {
    let a = app.active;
    let ok = in_range(a, c.rx);
    if ok {
        crate::scan::leave(app, a);
        tune(app, a, c.num);
    } else {
        app.note("Not on this slot", range_text(a));
    }
    ok
}

fn open(app: &mut App) {
    let nav = app.cur();
    match nav.s {
        Screen::Zones => app.go(Screen::Channels(nav.sel as u8)),
        Screen::Channels(z) => {
            let a = app.active;
            let Some(c) = app.store.nth(z as u16, nav.sel as usize) else { return };
            if !take(app, &c) {
                return;
            }
            app.home();
            let mut b = Buf::<28>::new();
            b.push(&[b'A' + a]);
            b.push(b": ");
            b.push(trim(&c.name));
            app.note_buf("Tuned", b.as_bytes());
        }
        _ => {}
    }
}

/// Zone `z`'s name, or All past the last.
pub(crate) fn zone_name(app: &App, z: u16) -> Buf<16> {
    if z < app.store.zones() {
        Buf::from(trim(&app.store.zone_name(z)))
    } else {
        Buf::from(b"All")
    }
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let n = count(app, nav.s);
    let z = match nav.s {
        Screen::Channels(z) => Some(z as u16),
        _ => None,
    };
    if d == Draw::Full {
        let mut l = Buf::<24>::new();
        let mut r = Buf::<16>::new();
        match z {
            Some(z) => {
                l.push(zone_name(app, z).as_bytes());
                let _ = ufmt::uwrite!(r, "{} channels", n);
            }
            None => {
                let _ = ufmt::uwrite!(l, "{} channels", app.store.count());
                r.push(b"zones");
            }
        }
        header(lcd, l.as_bytes(), r.as_bytes());
    }
    let (top, sel) = (nav.top as usize, nav.sel as usize);
    for vi in 0..ROWS {
        let i = top + vi;
        if i >= n {
            clear_rows(lcd, vi);
            break;
        }
        let mut v = Buf::<16>::new();
        let mut name = Buf::<16>::new();
        match z {
            Some(z) => {
                if let Some(c) = app.store.nth(z, i) {
                    v.push(if c.skip() { b"skip " } else { b"" });
                    v.push(w::freq3(c.rx).as_bytes());
                    name.push(trim(&c.name));
                }
            }
            None => {
                let _ = ufmt::uwrite!(v, "{}", app.store.zone_len(i as u16));
                name.push(zone_name(app, i as u16).as_bytes());
            }
        }
        row(lcd, vi, None, name.as_bytes(), v.as_bytes(), i == sel, false, cue(top, n));
    }
    match z {
        Some(_) => help(lcd, b"MENU tunes the active slot to it; hold MENU edits it.", b""),
        None => help(lcd, b"Hold MENU: a zone's name and scan settings.", b""),
    }
}
