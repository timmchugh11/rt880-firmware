//! Home: the three slots as Ferrite's stacked cards (HOME-11), the active one large.
use crate::digits::{DIG_26, DIG_28, DIG_46};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::local::LOCAL;
use crate::model::*;
use crate::scope::{all_dirty, dirty, hash};
use crate::{chans, entry, fm, labels, scan, App, Screen};
use ferrite_ui::assets::{DIG_17, NAME_22, NAME_26};
use ferrite_ui::canvas;
use ferrite_ui::font4::Font4;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const CARD_TOP: i32 = 25;
const CARD_BIG: i32 = 124;
const CARD_SMALL: i32 = 67;
const CARD_GAP: i32 = 6;
/// The room for a broadcast's name with the frequency beside it.
const BESIDE_W: i32 = 140;

/// Home's keys: Ferrite's RT-950 layout where the RT-880 has the key (v0.31). The RT-880 has no SLOT or V/M key:
/// EXIT is the slot key once home has settled (Ferrite's own RM-08 rule) and hold EXIT the zone list (hold V/M);
/// hold \* is V/M, in the place of Ferrite's quick menu, whose other rows (GPS, Bluetooth, the knob) the RT-880 has none
/// of. ALARM, a key the RT-950 doesn't have, is the antenna connector, and held that menu's reverse. The digits held are
/// Ferrite's ten shortcuts (KEY-11).
#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let scanning = app.scan.on;
    match ev {
        // SQL-10: SIDE1 + ▲▼ the squelch; KEY-22: SIDE2 + ▲▼ big steps
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) if app.side_down[0] => squelch(app, 1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if app.side_down[0] => squelch(app, -1),
        // BCR-25: SIDE2 seeks on a broadcast's VFO (Ferrite's ◀▶, keys the RT-880 lacks); running, and just after a landing,
        // ▲▼ are its direction, as a scan's; SIDE2 or EXIT stops it
        Ev::Down(Key::Up) if !app.side_down[1] && fm::arrows(app) => fm::start(app, true),
        Ev::Down(Key::Down) if !app.side_down[1] && fm::arrows(app) => fm::start(app, false),
        Ev::Repeat(Key::Up | Key::Down) if !app.side_down[1] && fm::arrows(app) => {}
        Ev::Short(Key::Side2 | Key::Exit) if app.seek.on && !app.side_used[1] => fm::stop(app),
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) if scanning => scan::direction(app, true),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if scanning => scan::direction(app, false),
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => {
            let big = big(app);
            step(app, 1, big)
        }
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => {
            let big = big(app);
            step(app, -1, big)
        }
        // CHAN-11: SIDE2 + EXIT the next zone, SIDE1 + EXIT the one before (Ferrite's ◀▶ on a channel); EXIT let go does nothing then
        Ev::Down(Key::Exit) if app.side_down != [false; 2] && !scanning && app.slots[app.active as usize].chan.is_some() => {
            let d = if app.side_down[1] { 1 } else { -1 };
            (app.side_used, app.down_on[Key::Exit.index()]) = ([true; 2], Some(Screen::Zones));
            let _ = app.serve(Screen::Zones, crate::ranges::Job::Zone(d));
        }
        // SCAN-1.1 (Ferrite 0.9.18): a running scan's screen again; the next slot would stop it
        Ev::Short(Key::Exit) if scanning => app.go(Screen::Scan),
        // NAV-5 (the RM-08's EXIT): the next slot, once home has shown a second
        Ev::Short(Key::Exit) if app.not_home_at.is_none_or(|t| app.now.wrapping_sub(t) >= 1000) => next_slot(app),
        // KEY-26 (hold V/M): the zone list
        Ev::Long(Key::Exit) | Ev::Long(Key::VfoMem) => app.go(Screen::Zones),
        // Console's SLOT and V/M (Ferrite's own keys)
        Ev::Short(Key::Slot) => next_slot(app),
        // EDIT-2: Console's hold SLOT, the channel editor
        Ev::Long(Key::Slot) => crate::chedit::open(app),
        Ev::Short(Key::VfoMem) if !scanning => toggle_vfo(app),
        // KEY-18, SCAN-11: on a scanning slot \* skips the hit; HOME-15: else quick mute
        Ev::Short(Key::Star) if scanning => scan::skip(app),
        Ev::Short(Key::Star) => quick_mute(app),
        // V/M
        Ev::Long(Key::Star) if scanning => {}
        Ev::Long(Key::Star) => toggle_vfo(app),
        // HOME-10, WATCH-6: # pauses the watch while a watched slot receives (# again: back on); else the keys
        Ev::Short(Key::Hash) if app.paused_until.is_some() => {
            (app.paused_until, app.part) = (None, true);
            app.note("Watch on", "");
        }
        Ev::Short(Key::Hash) if app.watched_rx() => {
            // WATCH-6: as long as 0 1 7 1 says
            (app.paused_until, app.tx_pause, app.part) = (Some(app.now.wrapping_add(app.set.pause_s() as u32 * 1000)), false, true);
            let mut b = Buf::<16>::from(b"for ");
            b.push(app.set.pause_name().as_bytes());
            app.note_buf("Watch paused", b.as_bytes());
        }
        Ev::Short(Key::Hash) => app.go(Screen::Help),
        // SCOPE-1: hold 1, the band scope
        Ev::Long(Key::Digit(1)) => crate::scope::open(app),
        Ev::Long(Key::Digit(d)) => hold(app, d),
        Ev::Short(Key::Digit(d)) => {
            let on_channel = app.slots[app.active as usize].chan.is_some();
            entry::open(app, if on_channel { entry::For::Number } else { entry::For::Vfo }, Some(d));
        }
        Ev::Short(Key::Menu) => app.go(Screen::Quick),
        Ev::Long(Key::Menu) => app.go(Screen::More),
        // SCAN-1: SIDE2 starts a scan on the active slot, or stops it (not after use as a modifier)
        Ev::Short(Key::Side2) if !app.side_used[1] => {
            if scanning {
                scan::stop(app);
            } else {
                scan::start(app);
            }
        }
        Ev::Short(Key::Alarm) => app.antenna_toggle(),
        Ev::Long(Key::Alarm) if !scanning => reverse(app),
        // KEY-22: SIDE2 held alone opens the frequency counter when it comes up (not after SIDE2 + ▲▼)
        Ev::Up(Key::Side2) if app.side_long && !app.side_used[1] && !scanning => crate::counter::open(app),
        _ => {}
    }
}

/// The active slot is a VFO on the SI4732 below 30 MHz: SIDE1 and SIDE2 are Ferrite's HF mode's there.
pub(crate) fn hf_vfo(app: &App) -> bool {
    let sl = &app.slots[app.active as usize];
    sl.hf() && sl.chan.is_none()
}

/// HOME-15.1: how quickly a second \* must follow the first to turn the slot off.
const STAR_OFF_MS: u32 = 1000;

/// The hint bar's middle pair: 0 MENU Quick, 1 # Pause (a watched slot receiving), 2 # Watch on (paused); or the seek's: 3 one
/// runs, 4 one has just landed, 5 SIDE2 starts one; 6 a scan runs.
pub(crate) fn hint_mid(app: &App) -> u8 {
    if app.cur().s != Screen::Home {
        0
    } else if app.seek.on {
        3
    } else if app.scan.on {
        6
    } else if fm::arrows(app) {
        4
    } else if app.paused_until.is_some() {
        2
    } else if app.watched_rx() {
        1
    } else if fm::vfo(app) {
        5
    } else {
        0
    }
}

/// KEY-22: SIDE2 held makes the arrows big steps (and SIDE2's own release then does nothing).
fn big(app: &mut App) -> bool {
    if app.side_down[1] {
        app.side_used[1] = true;
    }
    app.side_down[1]
}

/// SQL-3, SQL-10: SIDE1 + ▲▼ the active slot's squelch a level up or down, 0 to 9.
fn squelch(app: &mut App, d: i32) {
    app.side_used[0] = true;
    if app.refused(Item::Squelch) {
        return;
    }
    let a = app.active as usize;
    let l = (app.slots[a].sq as i32 + d).clamp(0, 9) as u8;
    app.put(Item::Squelch, l);
    crate::chedit::squelch(app, l);
    let mut b = Buf::<8>::new();
    let _ = ufmt::uwrite!(b, "level {}", l);
    app.note_buf("Squelch", b.as_bytes());
    app.part = true;
}

/// KEY-11: a digit held runs its shortcut at once. What it changed is said in the middle (HOME-8); a screen it opens
/// names itself, as hold 1's does.
fn hold(app: &mut App, d: u8) {
    let a = app.active;
    let on_channel = app.slots[a as usize].chan.is_some();
    app.toast = None;
    if app.chan_only() {
        return;
    }
    match d {
        0 => home_channel(app),
        // HOME-4.2: where PTT can't transmit, why, instead of changing a power that isn't used
        2 => match crate::tx::refusal_with(app, true) {
            // (a hot transmitter passes with time: the power is still chosen)
            Some((why, _)) if why != crate::tx::COOLING => app.note("No TX", why),
            _ => cycle(app, Item::Power),
        },
        3 => crate::edit::open(app, Item::Squelch),
        // WATCH-7: off, or back on as it was
        4 => {
            if app.low_refuse() {
                return;
            }
            let v = if app.vals[Item::Watch as usize] == 0 { app.watch_on } else { 0 };
            app.put(Item::Watch, v);
            app.note("Watch", if v == 0 { "off" } else { labels::choice(Item::Watch, v) });
        }
        5 => crate::tones::open(app),
        6 if on_channel => app.note("Step", "VFO only"),
        6 => cycle(app, crate::menu::here(app, Item::Step)),
        7 => crate::edit::open(app, Item::Offset),
        // 8 and 9 are for the frequency shown: a scan has none until it stops on one, and 9 keeps that one
        _ if app.scan.on && (d == 8 || !app.scan.hit) => {}
        8 => entry::open_offset(app),
        // KEY-23: a channel to the VFO (which has nothing of its own here to lose, so nothing is asked), or the VFO saved
        _ => {
            scan::leave(app, a);
            if on_channel {
                toggle_vfo(app);
                app.slots[a as usize].take_step();
            } else {
                crate::save::open(app, false)
            }
        }
    }
    if let Some(t) = app.toast.take() {
        app.popup = Some(crate::Note { until: app.now.wrapping_add(crate::POPUP_MS), ..t });
        app.full = true;
    }
}

/// Hold 0 (CHAN-19, CHAN-20): the active slot on the home channel, from a VFO, a scan or any zone.
fn home_channel(app: &mut App) {
    let a = app.active;
    match app.set.home_ch.and_then(|n| app.store.get(n)) {
        None => app.note("No home channel", "channel editor"),
        Some(c) if !in_range(a, c.rx) => app.note("Not on this slot", range_text(a)),
        Some(c) => {
            scan::leave(app, a);
            chans::tune(app, a, c.num);
            let mut l = Buf::new();
            ferrite_app::slot::chan_label(c.num, &mut l);
            app.note_buf("Home channel", l.as_bytes());
        }
    }
}

/// Hold 2 and 6: the setting's next value, said; on a channel, into the channel too.
fn cycle(app: &mut App, it: Item) {
    let labels::Pick::List(n) = labels::opts(it) else { return };
    let v = crate::edit::choices(app, it).map_or((app.get(it) + 1) % n, |c| crate::edit::next_of(c, app.get(it), 1));
    app.put(it, v);
    if chans::keep(app, it) {
        app.note(labels::name(it), labels::choice(it, v));
    }
}

/// NAV-5: the next slot active (a scan stops: it runs on the active slot; SQL-14.1: a monitor there goes off).
fn next_slot(app: &mut App) {
    to_slot(app, (app.active + 1) % SLOTS as u8);
}

/// The same to slot `s` (Console's letters).
pub(crate) fn to_slot(app: &mut App, s: u8) {
    if app.scan.on {
        scan::stop(app);
    }
    let old = app.active;
    app.active = s;
    app.monitor_off_leaving(old);
    app.full = true;
    app.hints_dirty = true;
}

/// HOME-15, HOME-15.1: \* cycles the active slot Normal, Muted, Off: muted it still receives (state, meter) but is
/// never heard and never holds the watch; off it isn't received at all; \* \* within a second turns a muted slot
/// off, a later \* only unmutes; \* on an off slot turns it on. RAM only, but for the APRS slot (HOME-15.3): \* there is
/// MENU 0 5 9 6, Mute speaker (APRS-2), kept over a power-off (ferrite#832), and \* \* from muted or not turns it off, its
/// mute as it was before the first.
fn quick_mute(app: &mut App) {
    let a = app.active;
    let bit = 1 << a;
    let quick = app.star_at.is_some_and(|t| app.now.wrapping_sub(t) < STAR_OFF_MS);
    app.star_at = None;
    let aprs = a as usize == crate::msgs::C && app.holder().is_some();
    let mut head = Buf::<20>::from(b"Slot ");
    head.push(&[b'A' + a]);
    let body: &str = if app.off & bit != 0 {
        app.off &= !bit;
        head.push(b" on");
        ""
    } else if quick && (app.mute & bit != 0 || aprs) {
        app.mute ^= bit;
        app.off |= bit;
        app.monitor &= !bit;
        if app.mon_held == a + 1 {
            app.mon_held = 0;
        }
        head.push(b" off");
        "* turns it back on"
    } else {
        app.mute ^= bit;
        let muted = app.mute & bit != 0;
        app.star_at = (muted || aprs).then_some(app.now);
        head.push(if muted { b" muted" } else { b" unmuted" });
        if muted || aprs { "* * turns it off" } else { "" }
    };
    if aprs {
        (app.set.aprs_mute, app.dirty) = (app.mute & bit != 0, true);
    }
    app.toast = Some(crate::Note { head, body: Buf::from(body.as_bytes()), until: app.now.wrapping_add(crate::TOAST_MS) });
    app.toast_drawn = false;
    app.part = true;
}

/// V/M (Ferrite's toggle_vfo): a channel slot to its VFO, on the channel's frequency; a VFO back to the channel it
/// was last on, else the first channel there is.
fn toggle_vfo(app: &mut App) {
    if app.chan_only() {
        return;
    }
    let a = app.active as usize;
    match app.slots[a].chan {
        Some(_) => {
            chans::leaving(app, a);
            chans::off(&mut app.slots[a], app.own_sq[a]);
            app.note("VFO", "on the channel's frequency");
        }
        None => {
            let back = app.last_chan[a].filter(|&n| app.store.get(n).is_some());
            let first = || (0..app.store.zones()).find_map(|z| app.store.zone_nums(z).next());
            match back.or_else(first) {
                Some(n) => chans::tune(app, a as u8, n),
                None => return app.note("No channels yet", ""),
            }
        }
    }
    app.full = true;
    app.hints_dirty = true;
}

/// VFO-7 (PTT A in Ferrite's quick menu): the active slot's Reverse on or off: the channel's own, saved into it, or the
/// VFO's. Not while it transmits, nor to a side this radio can't tune.
fn reverse(app: &mut App) {
    let a = app.active;
    // (PIN-5: it is kept in the channel, and is in the quick menu on Ferrite's radios)
    if app.tx_since.is_some() || app.live.tx_state == 1 || app.chan_only() {
        return;
    }
    let mut sl = app.slots[a as usize];
    if sl.hf() {
        return app.note("No reverse", "receive only here");
    }
    sl.reverse ^= true;
    if !in_range(a, sl.air().f) {
        return app.note("Reverse", range_text(a));
    }
    app.slots[a as usize].reverse = sl.reverse;
    crate::chedit::reverse(app, sl.reverse);
    app.note("Reverse", if sl.reverse { "on" } else { "off" });
    app.part = true;
}

/// UP and DOWN: the next step, or the next channel in the zone; `big` (SIDE2 held): 1 MHz, or 10 channels.
pub(crate) fn step(app: &mut App, dir: i32, big: bool) {
    let a = app.active;
    let sl = app.slots[a as usize];
    match sl.chan {
        Some(num) => {
            // the next channel in its zone (or among all, for one with no zone)
            let z = if sl.local { LOCAL } else { app.store.get(num).map(|c| c.zone).unwrap_or(u16::MAX) };
            let n = app.zlen(z) as i32;
            let d = if big { dir * 10 } else { dir };
            // (one that Local has lost since: from its nearest)
            let t = (app.zpos(z, num).unwrap_or(0) as i32 + d).rem_euclid(n.max(1)) as usize;
            if let Some(next) = app.znum(z, t) {
                chans::tune(app, a, next);
                app.slots[a as usize].local = sl.local;
            } else if sl.local {
                crate::local::refuse(app);
            }
        }
        None => {
            let f = over_gap(stepped(sl.f, if big { 100_000 } else if fm::vfo(app) { fm::step(app) } else { STEP_F[sl.step_now() as usize] }, dir), dir > 0);
            if in_range(a, f) {
                app.slots[a as usize].to(f);
                app.push(Cmd::Tune { slot: a, f, mode: app.slots[a as usize].mode });
            }
        }
    }
    app.part = true;
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    match app.vals[Item::Layout as usize] {
        1 => return crate::layouts::single(app, lcd, d),
        2 => return crate::layouts::activity(app, lcd, d),
        _ => {}
    }
    let mut y = CARD_TOP;
    for s in 0..SLOTS as u8 {
        y += card(app, lcd, s, y, d) + CARD_GAP;
    }
}

/// The SSB patch on its way into the SI4732 (a second or two).
const LOADING: &str = "loading";

/// HOME-15.3: a muted slot that receives, drawn as "Muted" beside the RX.
const RX_MUTED: &str = "RX muted";

/// The card's state word at the top right, and its colour.
pub(crate) fn state(app: &App, s: u8) -> (&'static str, u16) {
    if app.scan.on && s == app.active {
        return if app.live.rx[s as usize] { ("RX", GREEN) } else if app.scan.hit { ("hit", GREEN) } else if app.scan.held { ("held", AMBER) } else { ("scanning", AMBER) };
    }
    let bit = 1 << s;
    // HOME-15: off and muted; SQL-9: MON; WATCH-6: the watch paused
    if app.off & bit != 0 {
        return ("Off", SUB);
    }
    let aprs = s as usize == crate::msgs::C && app.aprs_home();
    if !aprs && s != app.active && !app.watches(s) {
        return ("off", DIM); // not watched
    }
    if !aprs && s != app.active && app.paused_until.is_some() {
        return ("paused", SUB);
    }
    if app.monitor() & bit != 0 && s == app.active && !app.slots[s as usize].hf() {
        return ("MON", AMBER);
    }
    if app.seek.on && s == app.active {
        return ("seeking", AMBER);
    }
    if app.mute & bit != 0 {
        return (if app.live.rx[s as usize] { RX_MUTED } else { "Muted" }, AMBER);
    }
    match app.slots[s as usize].mode {
        // FM broadcast (the SI4732's): it has no squelch
        6 => return ("broadcast", SUB),
        // USB, LSB and CW: a channel can hold them where this radio doesn't receive them, or without the patch
        3..=5 if !app.slots[s as usize].hf() || app.ssb_patch() == crate::ssb::State::Missing => return ("no SSB", AMBER),
        3..=5 if s == app.active && app.live.loading > 0 => return (LOADING, AMBER),
        // the SI4732 below 30 MHz: no squelch either
        _ if app.slots[s as usize].hf() => return ("HF", SUB),
        _ => {}
    }
    if app.live.rx[s as usize] {
        ("RX", GREEN)
    } else if app.zones_on() {
        ("zone", SUB) // v0.60: its zone's channels looked at in turn
    } else {
        ("idle", SUB)
    }
}

/// The state as home shows it: how far the SSB patch is, and (DEC-6.1) DTMF heard in the state word's place, in green
/// ("DTMF 101#").
pub(crate) fn state_words(app: &App, s: u8) -> (Buf<20>, u16) {
    let (st, sc) = state(app, s);
    let heard = app.live.dtmf[s as usize];
    if !heard.is_empty() {
        let mut b = Buf::from(b"DTMF ");
        for i in 0..heard.len() {
            b.push(&[heard.char(i)]);
        }
        return (b, GREEN);
    }
    // DEC-25.1: CW heard, "CW QB3ABC"
    let cw = &app.cw.of[s as usize].text;
    if !cw.is_empty() {
        let mut b = Buf::from(b"CW ");
        b.push(cw.as_bytes());
        return (b, GREEN);
    }
    let mut b = Buf::from(st.as_bytes());
    if st == LOADING {
        let _ = ufmt::uwrite!(b, " {}%", app.live.loading);
    }
    (b, sc)
}

/// BCR-26: the RDS text of the station the active slot plays: the radio text, else the station name, else nothing.
pub(crate) fn rds_text(app: &App) -> &[u8] {
    ferrite_app::bcast::rds_text(&app.live.ps[app.active as usize], &app.live.rt)
}

/// A broadcast slot's RDS station name as a channel name (16 bytes, 0-padded), when one is in.
fn rds_name(app: &App, s: u8) -> Option<[u8; 16]> {
    let ps = app.live.ps[s as usize];
    if app.slots[s as usize].mode != 6 || ps.iter().all(|&c| c == 0 || c == b' ') {
        return None;
    }
    let mut n = [0u8; 16];
    n[..8].copy_from_slice(&ps);
    Some(n)
}

/// What a slot's channel shows (0 2 4, CHAN-33): its name, its number, or nothing (its frequency, as a VFO's).
pub(crate) fn chan_name(app: &App, s: u8) -> Option<[u8; 16]> {
    let num = app.slots[s as usize].chan?;
    let mut n = app.store.get(num)?.name;
    match app.set.ch_display {
        0 => {}
        1 => {
            n = *b"CH 000\0\0\0\0\0\0\0\0\0\0";
            let mut k = num + 1;
            for c in n[3..6].iter_mut().rev() {
                *c += (k % 10) as u8;
                k /= 10;
            }
        }
        _ => return None,
    }
    Some(n)
}

/// A slot's name: its channel's, or on a broadcast its RDS station name (v0.29).
pub(crate) fn slot_name(app: &App, s: u8) -> Option<[u8; 16]> {
    chan_name(app, s).or_else(|| rds_name(app, s))
}

/// The radio text to show under `name`: not the station's name again when that is there already, large; and its colour.
pub(crate) fn rds_under<'a>(app: &'a App, name: &Option<[u8; 16]>) -> (&'a [u8], u16) {
    let text = rds_text(app);
    if name.is_some() && app.slots[app.active as usize].chan.is_none() && ferrite_app::bcast::trim(&app.live.rt).is_empty() {
        (b"", TEXT)
    } else if text.is_empty() {
        (b"No RDS", DIM)
    } else {
        (text, TEXT)
    }
}

/// The shift, or on the SI4732 below 30 MHz the step in its place.
pub(crate) fn shift_or_step(sl: &Slot) -> Buf<12> {
    if sl.hf() { Buf::from(labels::choice(Item::Step, sl.step_now()).as_bytes()) } else { sl.shift_chip() }
}

/// A small card's middle, in the band `y` to `y + h`: the name (HOME-4: in 22 px when it fits 150 px, else the title font;
/// its baseline `nb`), or the frequency (`fb`); `right` at the right.
#[allow(clippy::too_many_arguments)]
pub(crate) fn middle(lcd: &mut AnyPanel<'_>, f: Freq10, name: &Option<[u8; 16]>, right: &[u8], y: i32, h: i32, nb: i32, fb: i32) {
    canvas::banded(lcd, 8, y, 224, h, SURFACE, |b| {
        match name {
            Some(name) => {
                let s = crate::store::trim(name);
                let font = if text4_width(s, &NAME_22) <= 150 { &NAME_22 } else { &TITLE };
                w::field(b, 14, 150, y, y + h, nb, w::fit(s, font, 150), &w::st(font, TEXT, SURFACE, Align::Left));
            }
            None => {
                w::freq(b, 14, 226, fb, f, &DIG_26, &DIG_17, FREQ, SUB, SURFACE);
            }
        }
        b.text4_aligned(226, nb, Align::Right, right, &BODY, SUB, SURFACE);
    });
}

/// A line of text on its baseline `y`, drawn when it changed (region `r`): on a card, or straight on the screen. A slot's
/// badge first, then `left`, cut to the room `right` leaves it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn line(app: &App, lcd: &mut AnyPanel<'_>, r: usize, y: i32, card: bool, slot: Option<u8>, (left, lc): (&[u8], u16), right: &[u8], (font, c): (&'static Font4, u16)) {
    if !dirty(app, r, hash(&[left, right, &c.to_le_bytes()])) {
        return;
    }
    let (x, end, bg) = if card { (14, 226, SURFACE) } else { (8, 232, BG) };
    let lf = if lc == VIOLET { &BODY_B } else { &BODY }; // (who has the APRS slot)
    canvas::banded(lcd, 8, y - 12, 224, 16, bg, |b| {
        // HOME-4, SQL-9: receiving (or the monitor) in a frame on the active card, bold on the others (HOME-15.3: "Muted"
        // left of it)
        let muted = right == RX_MUTED.as_bytes();
        let (mut end, mut right, mut c) = (end, right, c);
        if muted {
            (right, c) = (b"RX", GREEN);
        }
        if slot == Some(app.active) && core::ptr::eq(font, &BODY_B) && matches!(right, b"RX" | b"MON") {
            end -= w::tag(b, end, y - 12, right, c, bg) + 8;
            right = b"";
        }
        if muted {
            if !right.is_empty() {
                b.text4_aligned(end, y, Align::Right, right, font, c, bg);
                end -= text4_width(right, font) + 8;
            }
            (right, c) = (b"Muted", AMBER);
        }
        let font = if muted { &BODY } else { font };
        let mut x = x;
        if let Some(s) = slot {
            w::badge(b, x, y - 11, s, s == app.active, bg);
            x += 20;
        }
        b.text4(x, y, w::fit_name(left, lf, end - 6 - x - text4_width(right, font)), lf, lc, bg);
        b.text4_aligned(end, y, Align::Right, right, font, c, bg);
    });
}

/// A signal as the cards say it: S-units, or its dBm (0 7 3 1, SQL-12.3).
pub(crate) fn level(app: &App, rssi: i16) -> Buf<12> {
    if app.set.smeter_dbm { w::dbm_text(rssi) } else { Buf::from(w::s_text(rssi).as_bytes()) }
}

/// A slot's first line: its letter, where it is, and its state at the right, with `level` the signal while it receives
/// ("RX S9").
pub(crate) fn head(app: &App, lcd: &mut AnyPanel<'_>, r: usize, y: i32, card: bool, s: u8, level: bool) {
    let mut head = Buf::<28>::new();
    head_text(&app.store, &app.slots[s as usize], &mut head);
    let (mut st, sc) = state_words(app, s);
    let rx = st.as_bytes() == b"RX";
    let font = if rx || !level && matches!(st.as_bytes(), b"MON" | b"RX muted") { &BODY_B } else { &BODY };
    if level && rx {
        st.push(b" ");
        st.push(self::level(app, app.live.rssi[s as usize]).as_bytes());
    }
    // APRS-17: who has slot C, in its colour
    let aprs = aprs_slot(app, s);
    let whose: &[u8] = if app.kiss_set() { b"APRS KISS" } else if app.aprs_on() { b"APRS Mode" } else { b"Pager" };
    let left: (&[u8], u16) = if aprs { (whose, VIOLET) } else { (head.as_bytes(), if s == app.active { TEXT } else { SUB }) };
    line(app, lcd, r, y, card, Some(s), left, st.as_bytes(), (font, sc));
}

/// Slot `s` is C, and APRS mode or Pager mode has it.
fn aprs_slot(app: &App, s: u8) -> bool {
    s as usize == crate::msgs::C && app.holder().is_some()
}

/// Slot C in Pager mode: Ferrite's pager card (DEC-20.1), the pages shown since the start, the newest one, and whose are let
/// through. (No power: nothing is ever sent there.)
fn pager_card(app: &App, lcd: &mut AnyPanel<'_>, r: usize, y: i32, big: bool) {
    let (p, f, cap) = (&app.pager, app.set.pocsag_freq, app.set.pocsag_cap);
    // how many, the newest, how many weren't shown, whose: each under the other, but the count, and the small card's hidden
    let mut t = [Buf::<32>::new(); 4];
    if p.boot == 0 {
        (t[0], t[1]) = (Buf::from(b"No pages yet"), Buf::from(b"Listening for pages"));
    } else {
        let _ = ufmt::uwrite!(t[0], "{} page{}", p.boot, if p.boot == 1 { "" } else { "s" });
        // DEC-24.1: a named capcode's name in its place
        t[1].push(p.name.as_bytes());
        if p.name.is_empty() {
            let _ = ufmt::uwrite!(t[1], "{}", p.last.0);
        }
        t[1].push(" \u{b7} ".as_bytes());
        let s = app.now.wrapping_sub(p.last.1) / 1000;
        age(&mut t[1], if s < 60 { s / 10 * 10 } else { s });
    }
    if p.hidden > 0 {
        let _ = ufmt::uwrite!(t[2], "{} hidden{}", p.hidden, if big { ": empty or repeats" } else { "" });
    }
    if cap == 0 {
        t[3] = Buf::from(if app.set.pocsag_named { b"Named capcodes" as &[u8] } else { b"Every capcode" });
    } else {
        let _ = ufmt::uwrite!(t[3], "Capcode {}", cap);
    }
    if !dirty(app, r, t.iter().fold(f, |h, t| h.rotate_left(5) ^ hash(&[t.as_bytes()]))) {
        return;
    }
    let (top, h, l, at) = if big { (24, 96, 47, [65, 82, 116]) } else { (20, 46, 45, [60, 60, 0]) };
    canvas::banded(lcd, 8, y + top, 224, h, SURFACE, |b| {
        w::freq(b, 14, 130, y + l, f, &DIG_26, &DIG_17, FREQ, SUB, SURFACE);
        b.text4_aligned(226, y + l, Align::Right, t[0].as_bytes(), &BODY_B, TEXT, SURFACE);
        for (k, dy) in at.into_iter().enumerate().filter(|x| x.1 > 0) {
            let (x, to) = if !big && k == 1 { (226, Align::Right) } else { (15, Align::Left) };
            b.text4_aligned(x, y + dy, to, t[k + 1].as_bytes(), &BODY, SUB, SURFACE);
        }
    });
}

/// Slot C while APRS mode has it: Ferrite's APRS card (APRS-17) under its first line, without the beacon's lines (this radio
/// sends none). Large: the stations heard and the last hour's, the newest ones, the messages not opened yet.
fn aprs_card(app: &App, lcd: &mut AnyPanel<'_>, r: usize, y: i32, big: bool) {
    let (m, f) = (&app.msgs, app.slots[crate::msgs::C].f);
    let now = m.s;
    // the newest three and their ages (under a minute in steps: a card isn't drawn every second), as text: what is drawn
    let mut rows = [Buf::<32>::new(); 3];
    for (b, s) in rows.iter_mut().zip(m.heard.list()) {
        b.push(s.call.as_bytes());
        let s = now.wrapping_sub(s.at);
        b.push(b"\0");
        age(b, if s < 60 { s / 10 * 10 } else { s });
    }
    let mut heard = Buf::<16>::new();
    let _ = ufmt::uwrite!(heard, "{} heard", crate::heard::count(app));
    let mut hour = Buf::<16>::new();
    let _ = ufmt::uwrite!(hour, " \u{b7} {} /hr", m.heard.list().iter().filter(|s| now.wrapping_sub(s.at) < 3600).count() + crate::keep::hour(app));
    // the last line: why nothing is sent; KISS's frames
    let mut last = Buf::<32>::new();
    if app.call().is_empty() || app.me().is_empty() && !app.kiss_set() {
        last.push(b"No callsign: not answering");
    } else if app.kiss_set() {
        let _ = ufmt::uwrite!(last, "Sent {} \u{b7} Heard {}", m.kiss[0], m.kiss[1]);
    }
    if !dirty(app, r, hash(&[&f.to_le_bytes(), heard.as_bytes(), hour.as_bytes(), rows[0].as_bytes(), rows[1].as_bytes(), rows[2].as_bytes(), &[m.unread], last.as_bytes()])) {
        return;
    }
    let parts = |k: usize| {
        let b = rows[k].as_bytes();
        b.split_at(b.iter().position(|&c| c == 0).unwrap_or(0))
    };
    if !big {
        return canvas::banded(lcd, 8, y + 20, 224, 46, SURFACE, |b| {
            w::freq(b, 14, 130, y + 45, f, &DIG_26, &DIG_17, FREQ, SUB, SURFACE);
            b.text4_aligned(226, y + 45, Align::Right, heard.as_bytes(), &BODY_B, TEXT, SURFACE);
            let (call, age) = parts(0);
            let mut l = Buf::<32>::from(b"Nothing heard yet");
            if !call.is_empty() {
                l = Buf::from(b"Last ");
                l.push(call);
                l.push(" \u{b7} ".as_bytes());
                l.push(&age[1..]);
            }
            b.text4(14, y + 60, l.as_bytes(), &BODY, SUB, SURFACE);
            b.text4_aligned(226, y + 60, Align::Right, b"LOW", &BODY, SUB, SURFACE);
        });
    }
    let mut new = Buf::<32>::new();
    if m.unread > 0 {
        let _ = ufmt::uwrite!(new, "{} new from ", m.unread);
        new.push(crate::msgs::new_from(app).as_bytes());
    }
    canvas::banded(lcd, 8, y + 24, 224, 96, SURFACE, |b| {
        b.text4(15, y + 47, w::freq3(f).as_bytes(), &DIG_26, TEXT, SURFACE);
        let x = 226 - text4_width(hour.as_bytes(), &BODY);
        b.text4(x, y + 47, hour.as_bytes(), &BODY, SUB, SURFACE);
        b.text4_aligned(x, y + 47, Align::Right, heard.as_bytes(), &BODY_B, TEXT, SURFACE);
        let mut k = 0;
        for i in 0..3 {
            let y = y + 65 + 17 * i;
            if i == 1 && m.unread > 0 {
                w::envelope(b, 15, y - 9, VIOLET);
                b.text4(33, y, new.as_bytes(), &BODY, VIOLET, SURFACE);
                continue;
            }
            let (call, age) = parts(k);
            if !call.is_empty() {
                let (font, c) = if k == 0 { (&BODY_B, TEXT) } else { (&BODY, SUB) };
                b.text4(15, y, call, font, c, SURFACE);
                b.text4(100, y, &age[1..], &BODY, SUB, SURFACE);
            } else if k == 0 {
                b.text4(15, y, b"Nothing heard yet", &BODY, SUB, SURFACE);
            }
            k += 1;
        }
        b.text4(15, y + 116, last.as_bytes(), &BODY, if last.as_bytes().starts_with(b"No") { AMBER } else { SUB }, SURFACE);
        b.text4_aligned(226, y + 116, Align::Right, b"LOW", &BODY, SUB, SURFACE);
    });
}

/// A slot's card from `y`, large when it is the active one's; its height.
pub(crate) fn card(app: &App, lcd: &mut AnyPanel<'_>, s: u8, y: i32, d: Draw) -> i32 {
    let big = s == app.active;
    let h = if big { CARD_BIG } else { CARD_SMALL };
    let sl = app.slots[s as usize];
    let f = app.shown(&sl);
    let rssi = app.live.rssi[s as usize];
    // HOME-5: green round a slot that receives
    let border = if big { BLUE } else if app.live.rx[s as usize] { GREEN } else { LINE };
    if d == Draw::Full {
        card_frame(lcd, y, h, border, big);
    }
    if !big && dirty(app, 6 + s as usize, border as u32 | 1 << 16) {
        w::card_border(lcd, 6, y, 228, h, border, big, BG);
    }
    let r = 2 * s as usize;
    head(app, lcd, r, y + 15, true, s, false);
    if aprs_slot(app, s) {
        let card = if app.aprs_on() { aprs_card } else { pager_card };
        card(app, lcd, r + 1, y, big);
        return h;
    }
    let name = if d != Draw::Live { slot_name(app, s) } else { None };
    if big {
        let bcast = sl.mode == 6 && si_receives(sl.f, sl.mode);
        // a broadcast's name with the frequency beside it, where there is room (a station name always has it): three lines
        // for its text under them, as Ferrite's; two under a longer channel name
        let beside = bcast && name.as_ref().is_some_and(|n| text4_width(crate::store::trim(n), &NAME_26) <= BESIDE_W);
        if d != Draw::Live {
            // HOME-19: how far the channel is, and which way
            let near = sl.chan.filter(|_| !app.scan.on).map(|n| app.near(n)).unwrap_or_default();
            canvas::banded(lcd, 8, y + 20, 224, if beside { 38 } else { 58 }, SURFACE, |b| match &name {
                Some(name) if beside => {
                    w::field(b, 14, BESIDE_W, y + 20, y + 56, y + 48, crate::store::trim(name), &w::st(&NAME_26, TEXT, SURFACE, Align::Left));
                    b.text4_aligned(226, y + 48, Align::Right, w::freq3(f).as_bytes(), &DIG_17, SUB, SURFACE);
                }
                // HOME-4: on a channel the name large (26 px when it all fits, else 22: HOME-4.3), the frequency small
                // under it; the name fonts' pixels come from the SPI part
                Some(name) => {
                    let nb = crate::store::trim(name);
                    let (font, base) = if text4_width(nb, &NAME_26) <= 212 { (&NAME_26, y + 48) } else { (&NAME_22, y + 46) };
                    w::field(b, 14, 212, y + 20, y + 56, base, w::fit(nb, font, 212), &w::st(font, TEXT, SURFACE, Align::Left));
                    w::freq(b, 14, 226, y + if bcast { 72 } else { 74 }, f, &DIG_17, &DIG_17, SUB, SUB, SURFACE);
                    b.text4_aligned(226, y + 72, Align::Right, near.as_bytes(), &BODY, SUB, SURFACE);
                }
                None => {
                    w::freq(b, 14, 226, y + 72, f, &DIG_46, &DIG_28, FREQ, SUB, SURFACE);
                }
            });
        }
        if d != Draw::Live && bcast {
            let y0 = y + if beside { 58 } else { 73 };
            let (text, c) = rds_under(app, &name);
            canvas::banded(lcd, 8, y0, 224, y + 103 - y0, SURFACE, |b| {
                w::wrap(b, 15, 211, y0, y + 103, y0 + 12, 15, text, &BODY, c, SURFACE);
            });
        } else if d != Draw::Live {
            // on the SI4732 below 30 MHz: the step in the shift's place, and nothing to transmit with
            let hf = sl.hf();
            let tone = card_tone(sl.sent_tone(), sl.heard_tone());
            let shift = shift_or_step(&sl);
            let power = if hf { "RX" } else { POWER_CHIP[sl.power as usize] };
            w::chip_slot(lcd, w::SLOT_MODE, y + 82, mode_name(sl.mode).as_bytes(), TEXT, LINE, SURFACE);
            w::chip_slot(lcd, w::SLOT_TONE, y + 82, tone.as_bytes(), TEXT, LINE, SURFACE);
            w::chip_slot(lcd, w::SLOT_SHIFT, y + 82, shift.as_bytes(), TEXT, LINE, SURFACE);
            w::chip_slot(lcd, w::SLOT_POWER, y + 82, power.as_bytes(), TEXT, LINE, SURFACE);
        }
        // HOME-6, SQL-12.3: green while the squelch is open (what has none is always heard)
        let open = app.live.rx[s as usize] || bcast || sl.hf();
        if dirty(app, r + 1, hash(&[&rssi.to_le_bytes(), &[open as u8]])) {
            // the number in the bars' place
            let (x, al, c) = if app.set.smeter_dbm {
                (15, Align::Left, if open { GREEN } else { TEXT })
            } else {
                meter(lcd, 15, y + 108, w::meter_level(rssi), open, SURFACE);
                (198, Align::Right, TEXT)
            };
            w::field(lcd, x, 226 - x, y + 103, y + 119, y + 114, level(app, rssi).as_bytes(), &w::st(&BODY_B, c, SURFACE, al));
        }
    } else {
        if d != Draw::Live {
            let f3 = w::freq3(f);
            middle(lcd, f, &name, if name.is_some() { f3.as_bytes() } else { b"" }, y + 19, 29, y + 41, y + 46);
        }
        let mut sub = Buf::<32>::new();
        sub_text(&sl, &mut sub);
        line(app, lcd, r + 1, y + 60, true, None, (sub.as_bytes(), SUB), level(app, rssi).as_bytes(), (&BODY, SUB));
    }
    h
}
