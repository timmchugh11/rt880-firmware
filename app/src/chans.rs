//! Zones and their channels (Ferrite's channel browser), from the store; MENU tunes the active slot to one. After the
//! zones come its views, worked out and never stored (CHAN-14): Local, All (every channel, those in no zone too), the bands,
//! and Broadcast, the saved FM stations (BCR-31). Hold MENU edits the zone (zones.rs) or the channel (Ferrite's SLOT, and
//! Edit among a channel's actions), # makes a new zone or skips the channel, 0 hides it from the lists (held: they show the
//! hidden ones), * deletes after asking.
use crate::draw::*;
use crate::helptext::words;
use crate::keys::{Ev, Key};
use crate::local::LOCAL;
use crate::model::*;
use crate::readback::Said;
use crate::store::trim;
use crate::zones::{self, Ask};
use crate::{App, Screen};
use ferrite_app::chan::{FLAG_APRS, FLAG_HIDDEN, FLAG_SKIP, RECENT_MAX};
use ferrite_app::slot::SQ_GLOBAL;
use ferrite_ui::fonts::{BODY, BODY_B, MENU};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Slot `s` onto a frequency of its own (typed, or from the scope or the counter). Off a channel, the channel's
/// shift and tones stay behind (Ferrite's VFO has its own settings, never the channel's), so PTT transmits on the
/// frequency shown; V/M goes back to the channel. False, and said, in channel-only mode (PIN-5): every way to a frequency
/// comes through here.
#[must_use]
pub(crate) fn to_vfo(app: &mut App, s: u8, f: Freq10) -> bool {
    if app.chan_only() {
        return false;
    }
    leaving(app, s as usize);
    crate::scan::leave(app, s);
    let sl = &mut app.slots[s as usize];
    sl.local = false;
    if sl.chan.take().is_some() {
        (sl.tone, sl.rx_tone, sl.offset, sl.split, sl.reverse) = (0, 0, 0, false, false);
        sl.sq = app.own_sq[s as usize];
    }
    sl.to(f);
    true
}

/// PIN-5: in channel-only mode a slot on its VFO is back on the channel it left, however the mode came on (0 9 3 2, Console), and as
/// soon as what has the slot for a while has given it back: a scan of a band ends for it; APRS mode or the pager on slot C, a
/// satellite, HF mode, the crossband repeater. (One that has had none stays, as Ferrite's.)
pub(crate) fn only(app: &mut App) {
    if !app.set.chan_only || app.on_air() || app.hf.on || app.sat_on() || app.xb_on() {
        return;
    }
    for s in 0..SLOTS {
        let last = app.last_chan[s].filter(|&n| app.slots[s].chan.is_none() && app.store.has(n));
        if let Some(n) = last.filter(|_| s != crate::msgs::C || app.msgs.own.is_none()) {
            if app.scan.on && s == app.active as usize {
                crate::scan::stop(app);
            }
            tune(app, s as u8, n);
            app.full |= app.slots[s].chan.is_some(); // (a record that can't be read: not drawn again each pass)
        }
    }
}

/// Slot `k` is about to go to its VFO: V/M's way back is its own channel, not one a call or a scan has it on.
pub(crate) fn leaving(app: &mut App, k: usize) {
    if let Some(n) = app.slots[k].chan {
        app.last_chan[k] = app.own_slot(k).chan.or(Some(n));
    }
    app.zw.back[k] = None;
}

/// Slot `a` is on a channel with a squelch of its own (CHAN-14).
pub(crate) fn has_sq(app: &App, a: usize) -> bool {
    app.slots[a].chan.and_then(|n| app.store.get(n)).is_some_and(|c| c.cfg.squelch < SQ_GLOBAL)
}

/// Slot `sl` (its own squelch `own`) off its channel, a copy of it on the VFO, reversed if it was: it hears and sends
/// as it did.
pub(crate) fn off(sl: &mut Slot, own: u8) {
    (sl.chan, sl.sq, sl.local) = (None, own, false);
}

/// Everything that is on a channel or goes back to one: the three slots; what each goes back to after a call in the zones, a scan or HF
/// mode, APRS mode or the pager, a satellite. Place `i` of them, and its slot.
fn place(app: &mut App, i: usize) -> Option<(usize, &mut Slot)> {
    match i {
        0..SLOTS => Some((i, &mut app.slots[i])),
        3..6 => app.zw.back[i - 3].as_mut().map(|s| (i - 3, s)),
        6 if app.scan.on || app.hf.on => Some((if app.hf.on { app.hf.slot } else { app.active } as usize, &mut app.scan.from)),
        7 => app.msgs.own.as_mut().map(|s| (crate::msgs::C, s)),
        8 => app.sat.own.as_mut().map(|o| (o.0 as usize, &mut o.2)),
        _ => None,
    }
}
const PLACES: usize = 9;

/// The channel a slot was on or goes back to when it was deleted: its number and one (0: none; [`WAY`]: only V/M goes back to it), and what
/// its record was. Console gives a channel another number by deleting it and writing it there: [`found`].
pub(crate) type Gone = (u16, u32);
const WAY: u16 = 0x8000;

/// Channel `num` was changed or deleted: the slots on it follow, retuned to what it now is, or back to VFO; so do those that are to go
/// back to it.
pub(crate) fn follow(app: &mut App, num: u16) {
    let (c, own) = (app.store.get(num), app.own_sq);
    let gone = (num + 1, app.store.sum(num));
    for k in 0..SLOTS {
        if c.is_none() && app.last_chan[k] == Some(num) {
            app.gone[k] = (gone.0 | WAY, gone.1);
        }
    }
    for i in 0..PLACES {
        let Some((k, s)) = place(app, i).filter(|p| p.1.chan == Some(num)) else { continue };
        match &c {
            Some(c) if i < SLOTS => apply(app, k as u8, c),
            Some(c) => *s = slot_on(s, own[k], c),
            None => {
                off(s, own[k]);
                app.gone[k] = gone;
            }
        }
    }
    // CHAN-18: the home channel deleted, there is none
    if app.set.home_ch == Some(num) && !app.store.has(num) {
        (app.set.home_ch, app.dirty) = (None, true);
    }
    app.full = true;
}

/// Channel `old` has the number `new` now (EDIT-5): whatever goes by it here, the slots on it with it. Whether it is the home channel
/// (CHAN-18): that is to be saved. (A copy for each page that has it: Console's 0, the channel editor's 1.)
pub(crate) fn renumbered<const P: u8>(app: &mut App, old: u16, new: u16) -> bool {
    core::hint::black_box(P);
    for i in 0..PLACES {
        if let Some((_, s)) = place(app, i).filter(|p| p.1.chan == Some(old)) {
            s.chan = Some(new);
        }
    }
    let home = app.set.home_ch == Some(old);
    if home {
        app.set.home_ch = Some(new);
    }
    app.last_chan.iter_mut().flatten().chain(&mut app.zone_last).chain(&mut app.local.nums).filter(|n| **n == old).for_each(|n| *n = new);
    follow(app, new);
    home
}

/// Console's session is over: a channel deleted in it that a slot was on, and that is there at another number, was only given that number.
/// The slot is on it again, unless it has been moved since.
#[inline(never)]
pub(crate) fn found(app: &mut App) {
    for k in 0..SLOTS {
        let (old, sum) = app.gone[k];
        let new = app.store.nums().find(|&n| old != 0 && app.store.sum(n) == sum);
        let Some(c) = new.and_then(|n| app.store.get(n)) else { continue };
        let num = (old & !WAY) - 1;
        for i in 0..PLACES {
            if let Some((_, s)) = place(app, i).filter(|p| old & WAY == 0 && p.0 == k && p.1.chan.is_none() && p.1.f == c.rx) {
                s.chan = Some(num);
            }
        }
        renumbered::<0>(app, num, c.num);
    }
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

/// Slot `s` to channel `num`, chosen: its frequency, mode, tone and shift or split. It is the slot's own now, the one the
/// zone watch has it on for a call too.
pub(crate) fn tune(app: &mut App, s: u8, num: u16) {
    if let Some(c) = app.store.get(num) {
        app.zw.back[s as usize] = None;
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
        local: false,
        marks: c.cfg.step.min(15) | if c.flags & FLAG_APRS != 0 { APRS_MARK } else { 0 },
    }
}

/// The lists past the zones, as `Screen::Channels` has them: Local (0 2 5), every channel, and the bands and Recent from `VIEW0`.
pub(crate) const LOCAL_Z: u8 = 0xFE;
const ALL_Z: u8 = 0xFF;
const VIEW0: u8 = 0xF0;
/// The bands' edges (CHAN-14; BCR-31: broadcast FM in every region, 108.0 with it), and their names.
const VIEWS: [(Freq10, Freq10); 6] = [(14_400_000, 14_800_000), (42_000_000, 45_000_000), (10_800_000, 13_700_000), (15_600_000, 16_300_000), (7_600_000, 10_800_001), (0, 6_400_000)];
const VIEW_NAMES: &str = "2 m\x0070 cm\0Air\0Marine\0Broadcast\0HF memories\0Recent\0";
/// Quick settings' Saved stations.
pub(crate) const STATIONS: u8 = VIEW0 + 4;
/// HF mode's MENU (HF-37): every channel below 64 MHz. Not among the zones.
pub(crate) const HF_MEMS: u8 = VIEW0 + 5;
/// The channels used most recently (CHAN-25): `App::recent`.
pub(crate) const RECENT: u8 = VIEW0 + 6;
/// The bands, and Recent.
const BANDS: usize = 6;

/// The zone a list shows.
pub(crate) fn zid(z: u8) -> u16 {
    if (VIEW0..ALL_Z).contains(&z) { 0xFF00 | z as u16 } else { z as u16 }
}

fn view(z: u16) -> usize {
    z.wrapping_sub(zid(VIEW0)) as usize
}

/// Row `k` of the zones: the stored ones, Local while it is on, All, the bands, Recent.
pub(crate) fn zone_row(app: &App, k: usize) -> u8 {
    match (k + !crate::local::on(app) as usize).checked_sub(app.store.zones() as usize) {
        _ if k < app.store.zones() as usize => k as u8,
        Some(0) => LOCAL_Z,
        Some(7) => RECENT,
        Some(n) if n > 1 => VIEW0 + n as u8 - 2,
        _ => ALL_Z,
    }
}

/// The channels list `z` shows, in order, from the `from`th until `f` has had enough: without the hidden ones (0 there),
/// unless they are shown. Only a band's list, and one with something hidden, reads every record to know them.
#[inline(never)]
pub(crate) fn each<const P: u8>(app: &App, z: u16, from: usize, f: &mut dyn FnMut(&ferrite_app::chan::Channel) -> bool) {
    // (0 the channels' drawing, 1 the keys, 2 and 3 the zones' (zonelist.rs): each page has its own; without this the compiler
    // makes one of them, in the image)
    core::hint::black_box(P);
    let band = (view(z) < VIEWS.len()).then(|| view(z));
    let whole = plain(app, z);
    let mut skip = from;
    let mut one = |n: u16| {
        core::hint::black_box(P);
        if whole && skip > 0 {
            skip -= 1;
            return false;
        }
        let shown = |c: &ferrite_app::chan::Channel| whole || (app.set.show_hidden || c.flags & FLAG_HIDDEN == 0) && band.is_none_or(|k| in_band(k, c.rx));
        let Some(c) = app.store.get(n).filter(shown) else { return false };
        if skip > 0 {
            skip -= 1;
            return false;
        }
        f(&c)
    };
    if z == LOCAL {
        app.local.nums().iter().any(|&n| one(n));
    } else if z == zid(RECENT) {
        (0..RECENT_MAX as u16).filter_map(|r| app.recent.get(r)).any(one);
    } else {
        app.store.zone_nums(z).any(one);
    }
}

/// Every channel of it is shown.
fn plain(app: &App, z: u16) -> bool {
    view(z) > VIEWS.len() && (app.set.show_hidden || !app.store.hides)
}

/// Whether `f` is in band `k` of the views.
#[inline(always)]
fn in_band(k: usize, f: Freq10) -> bool {
    (VIEWS[k].0..VIEWS[k].1).contains(&f)
}

/// The bands' numbers of channels, and for which channels they were counted (their version, the hidden ones shown or not):
/// in one pass, some 60 ms for 1,000 records, not one for each band at every key.
pub(crate) type Bands = (u32, [u16; VIEWS.len()]);
pub(crate) const NO_BANDS: Bands = (0, [0; VIEWS.len()]);

/// How many of them, and the `k`th.
pub(crate) fn len<const P: u8>(app: &App, z: u16) -> usize {
    if plain(app, z) {
        return app.zlen(z);
    }
    if view(z) < VIEWS.len() {
        let of = (app.store.versions()[0] << 1 | app.set.show_hidden as u32).wrapping_add(1);
        let mut b = app.bands.get();
        if b.0 != of {
            b = (of, [0; VIEWS.len()]);
            each::<P>(app, zid(ALL_Z), 0, &mut |c| {
                core::hint::black_box(P);
                b.1.iter_mut().enumerate().for_each(|(k, n)| *n += in_band(k, c.rx) as u16);
                false
            });
            app.bands.set(b);
        }
        return b.1[view(z)] as usize;
    }
    let mut n = 0;
    each::<P>(app, z, 0, &mut |_| {
        n += 1;
        false
    });
    n
}

fn nth<const P: u8>(app: &App, z: u8, k: usize) -> Option<ferrite_app::chan::Channel> {
    let mut o = None;
    each::<P>(app, zid(z), k, &mut |c| {
        o = Some(*c);
        true
    });
    o
}

fn count<const P: u8>(app: &App, s: Screen) -> usize {
    match s {
        Screen::Channels(z) => len::<P>(app, zid(z)),
        _ => zones_n(app),
    }
}

/// How many lines the zones' list has.
pub(crate) fn zones_n(app: &App) -> usize {
    app.store.zones() as usize + 1 + crate::local::on(app) as usize + BANDS
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let n = count::<1>(app, app.cur().s);
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(n, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(n, 1),
        Ev::Short(Key::Menu) => open(app),
        Ev::Short(Key::Digit(d)) if d >= 1 && (d as usize) <= n => {
            app.set_sel(d as usize - 1);
            open(app);
        }
        Ev::Long(Key::Menu) | Ev::Short(Key::Slot | Key::Hash | Key::Star | Key::Digit(0)) => act(app, ev.key()),
        // Ferrite's option of these lists
        Ev::Long(Key::Digit(0)) => {
            app.set.show_hidden = !app.set.show_hidden;
            (app.dirty, app.full) = (true, true);
            app.note("Hidden channels", if app.set.show_hidden { "shown" } else { "left out" });
            settle(app);
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// What a key does to the zone or channel picked (not to All).
fn act(app: &mut App, k: Key) {
    if app.chan_only() {
        return;
    }
    let nav = app.cur();
    let Screen::Channels(z) = nav.s else {
        return match k {
            Key::Hash => zones::new(app),
            _ if nav.sel >= app.store.zones() || k == Key::Digit(0) => {}
            Key::Star => zones::ask(app, Ask::Zone(nav.sel as u8)),
            _ => app.go(Screen::Zone(nav.sel as u8)),
        };
    };
    let Some(mut c) = nth::<1>(app, z, nav.sel as usize) else { return };
    match k {
        Key::Hash | Key::Digit(0) => {
            c.flags ^= if k == Key::Hash { FLAG_SKIP } else { FLAG_HIDDEN };
            let r = app.store.put(c);
            follow(app, c.num);
            let said = match k {
                Key::Hash if c.skip() => "Skipped in scans",
                Key::Hash => "Back in scans",
                _ if c.flags & FLAG_HIDDEN != 0 => "Hidden in lists",
                _ => "Shown in lists",
            };
            settle(app);
            match r {
                Ok(()) => app.note_buf(said, trim(&c.name)),
                Err(e) => app.note("Not saved", e),
            }
        }
        Key::Star => zones::ask(app, Ask::Channel(c.num)),
        // Ferrite's Edit: in place, on the active slot
        _ => {
            let was = app.slots[app.active as usize];
            if take(app, &c) {
                if app.hf.on && was.chan.is_none() {
                    // EDIT-8: HF mode goes on where it was after it
                    let h = &mut app.set.hf;
                    (h.freq, h.mode, h.step) = (was.f, was.mode, was.step_place());
                }
                crate::chedit::open(app);
            }
        }
    }
}

/// For others ([`App::serve`]): the next zone (home's keys), or the list's cursor on something that is still there.
#[inline(never)]
pub(crate) fn serve(app: &mut App, j: crate::ranges::Job) -> Result<(), crate::lists::Refused> {
    match j {
        crate::ranges::Job::Zone(d) => group::<1>(app, app.active, d),
        _ => settle(app),
    }
    Ok(())
}

/// CHAN-11: slot `s`, on a channel, to the zone after its own (`d` 1) or before it (-1): the next that is "Shown on home" and
/// has a channel for it; Local, when on, is after the last one. A zone left keeps its channel, and it is the one to come back
/// on (CHAN-11.1), or else the zone's first. The keys' page has a copy of this, and the link's.
#[inline(never)]
pub(crate) fn group<const P: u8>(app: &mut App, s: u8, d: i32) {
    core::hint::black_box(P);
    let k = s as usize;
    let Some(c) = app.slots[k].chan.and_then(|n| app.store.get(n)) else { return };
    let n = app.store.zones() as i32;
    let ring = n + crate::local::on(app) as i32;
    let from = if app.slots[k].local { n } else { c.zone as i32 };
    // (off the list's end for a channel in no zone: the first, or the last)
    let mut r = if from < ring { from } else if d > 0 { -1 } else { ring };
    for _ in 0..ring {
        r = (r + d).rem_euclid(ring);
        if r == from {
            return;
        }
        let z = r as u16;
        let fits = |&num: &u16| core::hint::black_box(P) == P && app.store.get(num).is_some_and(|c| in_range(s, c.rx) && (r == n || c.zone == z));
        let to = if r == n {
            app.local.nums().iter().copied().find(fits)
        } else if app.store.zone_cfg(z).shown {
            Some(app.zone_last[r as usize]).filter(fits).or_else(|| app.store.zone_nums(z).find(fits))
        } else {
            None
        };
        if let Some(num) = to {
            if from < n {
                // (its own, not the one a call has it on)
                app.zone_last[from as usize] = app.own_slot(k).chan.unwrap_or(c.num);
            }
            tune(app, s, num);
            app.slots[k].local = r == n;
            app.full = true;
            return;
        }
    }
}

fn settle(app: &mut App) {
    let nav = app.cur();
    let n = count::<1>(app, nav.s);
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
        Screen::Zones => {
            let z = zone_row(app, nav.sel as usize);
            if z == LOCAL_Z && app.local.n == 0 {
                return crate::local::refuse(app);
            }
            app.go(Screen::Channels(z))
        }
        Screen::Channels(z) => {
            let a = app.active;
            let Some(c) = nth::<1>(app, z, nav.sel as usize) else { return };
            if z == STATIONS {
                // BCR-31: a saved station plays on the slot's VFO, as a preset did
                if !in_range(a, c.rx) {
                    return app.note("Not on this slot", range_text(a));
                }
                if to_vfo(app, a, c.rx) {
                    app.slots[a as usize].mode = 6;
                    app.home();
                    app.note_buf("Station", trim(&c.name));
                }
                return;
            }
            if z == HF_MEMS {
                // CHAN-26: its frequency and mode, back in HF mode
                app.back();
                crate::hf::recall(&mut app.slots[a as usize], &c);
                return app.note_buf("HF mode", trim(&c.name));
            }
            if !take(app, &c) {
                return;
            }
            app.slots[a as usize].local = z == LOCAL_Z;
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

/// Zone `z`'s name, a view's, or All past the last.
pub(crate) fn zone_name(app: &App, z: u16) -> Buf<16> {
    if z < app.store.zones() {
        Buf::from(trim(&app.store.zone_name(z)))
    } else if z == LOCAL {
        Buf::from(b"Local")
    } else {
        Buf::from(ferrite_core::strtab::nth(VIEW_NAMES, view(z)).unwrap_or("All").as_bytes())
    }
}

/// Row `k` of a zone's channels for the readback ([`App::said`]).
#[inline(never)]
pub(crate) fn said(app: &App, k: usize) -> Said {
    let s = app.cur().s;
    let mut t = Said { n: count::<0>(app, s) as u16, ..Said::default() };
    if let Screen::Channels(z) = s {
        if let Some(c) = nth::<0>(app, z, k) {
            t.name.set(trim(&c.name));
            t.value.set(w::freq3(c.rx).as_bytes());
        }
    }
    t
}

/// A zone's channels (the zones' own list: zonelist.rs).
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let nav = app.cur();
    let Screen::Channels(z) = nav.s else { return };
    if d == Draw::Live {
        return;
    }
    let (n, z) = (count::<0>(app, nav.s), zid(z));
    if d == Draw::Full {
        let mut r = Buf::<16>::new();
        if z == zid(RECENT) {
            r.push(b"newest first");
        } else {
            let _ = ufmt::uwrite!(r, "{} channels", n);
        }
        header(lcd, zone_name(app, z).as_bytes(), r.as_bytes());
    }
    let (top, sel) = (nav.top as usize, nav.sel as usize);
    // (one pass over the records for all the rows)
    let mut i = top;
    each::<0>(app, z, top, &mut |c| {
        let mut v = Buf::<32>::new();
        v.push(if c.skip() { b"skip " } else { b"" });
        v.push(if c.flags & FLAG_HIDDEN != 0 { b"hidden " } else { b"" });
        let place = crate::local::place_text::<0>(app, c.num);
        if !place.is_empty() {
            v.push(place.as_bytes());
            v.push(b" ");
        }
        v.push(w::freq3(c.rx).as_bytes());
        // (a distance: Ferrite's smaller letters; a long name gives way to the values)
        let big = place.is_empty();
        let f = if big { &MENU } else { &BODY };
        let name = w::fit(trim(&c.name), f, ferrite_ui::panel::W - 24 - text4_width(v.as_bytes(), f));
        let r = w::Row { num: None, name, value: v.as_bytes(), dot: false, selected: i == sel, grey: false };
        w::list_row(lcd, LIST_Y + (i - top) as i32 * ROW_H, ROW_H, &r, cue(top, n), big);
        i += 1;
        i == top + ROWS
    });
    clear_rows(lcd, n - top.min(n));
    if n == 0 {
        let (a, b): (&[u8], &[u8]) = if z == zid(STATIONS) { (b"No stations saved", b"Hold 9 on broadcast saves one") } else if z == zid(HF_MEMS) { (b"No HF memories", b"Hold 9 in HF mode saves one") } else if z == zid(RECENT) { (b"Nothing recent", b"Channels you tune to, or hear") } else { (b"No channels here", b"Hold 9 on a VFO to save one") };
        w::field(lcd, 8, 224, 120, 136, 132, a, &w::st(&BODY_B, SUB, BG, Align::Center));
        w::field(lcd, 8, 224, 138, 154, 150, b, &w::st(&BODY, DIM, BG, Align::Center));
    }
    help_at(lcd, words::CHANNELS, b"");
}
