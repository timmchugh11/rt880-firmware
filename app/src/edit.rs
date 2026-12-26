//! A setting's value editor: Ferrite's card with the value large, its choices, the help, and the list going on
//! under it (as Ferrite's 0 1 Squelch screen). UP and DOWN change it live, MENU keeps it, EXIT puts it back.
use crate::digits::DIG_46;
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::labels::Pick;
use crate::menu;
use crate::model::*;
use crate::{helptext, labels, App, Screen, SLOTS};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const CARD_Y: i32 = 46;
const CARD_H: i32 = 160;

pub(crate) fn open(app: &mut App, it: Item) {
    if app.refused(it) {
        return;
    }
    app.edit_val = app.get(it);
    app.edit_orig = app.edit_val;
    app.edit_slot = app.slots[app.active as usize];
    app.go(Screen::Edit(it));
}

fn bounds(it: Item) -> (u8, u8) {
    match labels::opts(it) {
        Pick::List(n) => (0, n - 1),
        Pick::Range(lo, hi) => (lo, hi),
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, it: Item, ev: Ev) {
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => change(app, it, 1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => change(app, it, -1),
        Ev::Short(Key::Digit(d)) => {
            let (lo, hi) = bounds(it);
            if matches!(labels::opts(it), Pick::Range(..)) && d >= lo && d <= hi {
                set(app, it, d);
            }
        }
        // GPS-23: the date and time by hand
        Ev::Short(Key::Hash) if it == Item::Clock => crate::text::open(app, crate::text::TextFor::Clock, b""),
        Ev::Short(Key::Menu) => {
            app.back();
            if it == Item::Offset && app.edit_val == SPLIT {
                return crate::entry::open(app, crate::entry::For::Split, None);
            }
            crate::chans::keep(app, it);
            let (v, new) = (app.edit_val, app.edit_val != app.edit_orig);
            match it {
                Item::PinMode if new && v == 0 => crate::pin::open(app, crate::pin::OFF),
                Item::PinMode if app.set.pin_len == 0 && v != 0 => crate::pin::open(app, crate::pin::SET + v),
                Item::ChanOnly if new && v != 0 => {
                    app.put(it, v);
                    for s in 0..SLOTS {
                        // (a VFO back to the channel it left)
                        if let (None, Some(n)) = (app.slots[s].chan, app.last_chan[s].filter(|&n| app.store.has(n))) {
                            crate::chans::tune(app, s as u8, n);
                        }
                    }
                    app.home();
                    app.note("Channel-only", "hold # to leave");
                }
                Item::PinMode => app.put(it, v),
                _ => {}
            }
            if it == Item::PowerOn && app.edit_val == 2 {
                let t = app.set.pon_text;
                crate::text::open(app, crate::text::TextFor::PowerOn, t.as_bytes());
            }
        }
        Ev::Short(Key::Exit) => {
            let o = app.edit_slot;
            app.back();
            if app.edit_val == app.edit_orig && !it.per_slot() {
                return;
            }
            app.put(it, app.edit_orig);
            // a slot's value the list doesn't have (a channel's -4.6 MHz shift, its tones, DMR): as it was, not the
            // nearest in the list
            app.unput(it, o);
        }
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// The slot's value when the editor opened isn't one of the list's.
fn raw(app: &App, it: Item) -> bool {
    let s = app.edit_slot;
    match it {
        Item::Mode => !MODE_IDS.contains(&s.mode),
        Item::Tones => !TONE_IDS.contains(&s.tone) || s.tone != s.rx_tone,
        Item::Offset => s.split || !OFFSET_IDS.contains(&s.offset),
        _ => false,
    }
}

/// The choices the slot's frequency leaves of its Mode or Step list, None for a setting with all of its own.
pub(crate) fn choices(app: &App, it: Item) -> Option<&'static [u8]> {
    let sl = &app.slots[app.active as usize];
    match it {
        Item::Mode => Some(sl.modes(app.ssb_patch() == crate::ssb::State::Verified)),
        Item::Step => Some(sl.steps()),
        // Ferrite's order with GPS; 24 h and 12 h alone without a receiver
        Item::Clock => Some(if app.gps.seen { &[2, 0, 3, 1] } else { &[0, 1] }),
        // (0 5 9 1 has Custom once there is one, 0 5 6 1 Smart with a receiver)
        Item::AprsPath if app.acfg.custom_text().is_empty() => Some(&[0, 1, 2, 4, 5]),
        Item::Beacon if !app.gps.seen => Some(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
        _ => None,
    }
}

/// The one `d` on from `v` in `l`, round its ends (from its start or end when `v` isn't there).
pub(crate) fn next_of(l: &[u8], v: u8, d: i32) -> u8 {
    let i = l.iter().position(|&x| x == v).map_or(if d > 0 { d - 1 } else { d }, |i| i as i32 + d);
    l[i.rem_euclid(l.len() as i32) as usize]
}

fn change(app: &mut App, it: Item, d: i32) {
    if let Some(l) = choices(app, it) {
        return set(app, it, next_of(l, app.edit_val, d));
    }
    let (lo, hi) = bounds(it);
    let span = (hi - lo + 1) as i32;
    let v = lo as i32 + (app.edit_val as i32 - lo as i32 + d).rem_euclid(span);
    set(app, it, v as u8);
}

fn set(app: &mut App, it: Item, v: u8) {
    app.edit_val = v;
    app.part = true;
    // these two only at MENU: nothing here is off without its PIN
    if matches!(it, Item::PinMode | Item::ChanOnly) {
        return;
    }
    app.put(it, v);
    // a sound's own settings play it (as Ferrite's)
    let s = match it {
        Item::BeepVol => crate::sounds::KEY,
        Item::MsgSound | Item::MsgVol => crate::sounds::MESSAGE,
        Item::PermitVol => crate::sounds::PERMIT,
        _ => return,
    };
    app.push(Cmd::Sound(s));
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, it: Item, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let mut parent = app.nav[app.depth - 2];
    // opened by a held digit on home: its place in Quick
    if parent.s == Screen::Home {
        (parent.s, parent.sel) = (Screen::Quick, menu::QUICK.get().iter().position(|e| matches!(e.act, menu::Act::Set(i) if i == it)).unwrap_or(0) as u16);
    }
    let n = menu::num(parent.s, parent.sel as usize, menu::list(app, parent.s).len());
    if d == Draw::Full {
        if it.per_slot() {
            slot_line(app, lcd);
        } else {
            let mut p = Buf::<16>::new();
            menu::path(parent.s, n, &mut p);
            header(lcd, b"Setting", p.as_bytes());
        }
    }
    if d == Draw::Full || it == Item::Mode {
        rows_below(app, lcd, parent.s, parent.sel as usize); // the step goes with the mode
    }
    card(app, lcd, it, n);
}

fn card(app: &App, lcd: &mut AnyPanel<'_>, it: Item, n: u8) {
    let v = app.edit_val;
    let mut title = Buf::<24>::new();
    title.push(&[b'0' + n]);
    title.push(b" ");
    title.push(labels::name(it).as_bytes());
    let mut right = Buf::<24>::new();
    right.push(b"default ");
    let first = match (it, choices(app, it)) {
        (Item::Mode, Some(l)) => l[0], // FM, and AM where it isn't
        (Item::Step, _) => app.slots[app.active as usize].first_step(),
        _ => it.default(),
    };
    right.push(value_text(it, first).as_bytes());
    if it.per_slot() {
        right.push(" · VFO".as_bytes());
    }
    // not in the list, and not changed yet: what it is
    let val = match (it, v == app.edit_orig && raw(app, it)) {
        (Item::Offset, true) => Buf::from(shift_text(app.edit_slot.offset, app.edit_slot.split).as_bytes()),
        (Item::Tones, true) => Buf::from(tone_text(app.edit_slot.tone).as_bytes()),
        (Item::Mode, true) => Buf::from(mode_name(app.edit_slot.mode).as_bytes()),
        _ => value_text(it, v),
    };
    let opts = labels::opts(it);
    let (y, h) = (CARD_Y, CARD_H);
    // below 30 MHz without the patch: why three modes are missing
    let no_ssb = it == Item::Mode && app.slots[app.active as usize].f < crate::ssb::TOP && app.ssb_patch() == crate::ssb::State::Missing;
    let mut text = [0; helptext::MAX];
    let help: &[u8] = if no_ssb { b"USB, LSB and CW need the SSB patch: not installed." } else { helptext::read(helptext::of(it), &mut text) };
    canvas::banded(lcd, 0, y, W, h, BG, |b| {
        card_frame(b, y, h, BLUE, true);
        b.text4(16, y + 18, title.as_bytes(), &BODY_B, TEXT, SURFACE);
        b.text4_aligned(224, y + 18, Align::Right, right.as_bytes(), &BODY, SUB, SURFACE);
        match opts {
            Pick::Range(lo, hi) if it != Item::Tz => {
                b.text4_aligned(W / 2, y + 74, Align::Center, val.as_bytes(), &DIG_46, FREQ, SURFACE);
                let vw = text4_width(val.as_bytes(), &DIG_46);
                b.tri(W / 2 - vw / 2 - 22, y + 44, 9, 2, SUB);
                b.tri(W / 2 + vw / 2 + 13, y + 44, 9, 3, SUB);
                let k = (hi - lo + 1) as i32;
                let pitch = 208 / k;
                for i in 0..k {
                    let x = 16 + i * pitch;
                    let on = lo as i32 + i <= v as i32;
                    b.fill_r(x, y + 84, pitch - 5, 5, 2, if on { BLUE } else { LINE });
                    let lab = value_text(it, lo + i as u8);
                    let c = if lo as i32 + i == v as i32 { TEXT } else { SUB };
                    b.text4_aligned(x + (pitch - 5) / 2, y + 104, Align::Center, lab.as_bytes(), &BODY, c, SURFACE);
                }
            }
            Pick::List(n) | Pick::Range(_, n) => {
                b.text4_aligned(W / 2, y + 62, Align::Center, val.as_bytes(), &TITLE, FREQ, SURFACE);
                let vw = text4_width(val.as_bytes(), &TITLE);
                b.tri(W / 2 - vw / 2 - 20, y + 50, 9, 2, SUB);
                b.tri(W / 2 + vw / 2 + 11, y + 50, 9, 3, SUB);
                let own = choices(app, it);
                // (a time zone's, one line of them)
                let len = own.map_or(n as usize, |c| c.len());
                let k = len.min(if it == Item::Tz { 3 } else { 8 });
                let on = own.map_or(Some(v as usize), |c| c.iter().position(|&x| x == v));
                let word = |i: usize| if i < len { value_text(it, own.map_or(i as u8, |c| c[i])) } else { Buf::new() };
                // a longer list's: as many before the one chosen as there is room for
                let at = on.unwrap_or(0);
                let (mut from, mut room) = (at + 1, 212);
                while from > 0 && at + 1 - from < k {
                    room -= text4_width(word(from - 1).as_bytes(), &BODY) + 14;
                    if room < 0 {
                        break;
                    }
                    from -= 1;
                }
                let mut x = 16;
                for i in from..(from + k).min(len) {
                    let t = word(i);
                    w::chips_sel(b, x, y + 80, 224 - x, &[t.as_bytes()], (on == Some(i)).then_some(0), SURFACE);
                    x += text4_width(t.as_bytes(), &BODY) + 14;
                    if x >= 224 {
                        break;
                    }
                }
            }
        }
        // Under the scale (a range) or the chips (a list), to the card's foot: three lines after chips, two after a scale.
        let base = if matches!(opts, Pick::Range(..)) && it != Item::Tz { y + 127 } else { y + 119 };
        w::wrap(b, 16, 208, base - 13, y + h - 3, base, 15, help, &BODY, TEXT, SURFACE);
    });
}

/// The parent list's next rows under the card, as Ferrite's editor keeps them in view.
fn rows_below(app: &App, lcd: &mut AnyPanel<'_>, ps: Screen, psel: usize) {
    let ents = menu::list(app, ps);
    for k in 0..4usize {
        let i = psel + 1 + k;
        let y = CARD_Y + CARD_H + 4 + k as i32 * 22;
        if i < ents.len() {
            let e = &ents[i];
            let v = menu::row_value(app, e);
            let grey = menu::greyed(app, e).is_some();
            w::list_row(lcd, y, 22, &w::Row { num: Some(menu::num(ps, i, ents.len())), name: e.name().as_bytes(), value: v.as_bytes(), dot: false, selected: false, grey }, w::Cue::default(), false);
        } else {
            lcd.fill(0, y, W, 22, BG);
        }
    }
}
