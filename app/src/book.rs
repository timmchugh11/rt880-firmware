//! APRS's address book and the beacons sent: the contacts kept (Ferrite's C5a, APRS-37, APRS-40; [`crate::keep`] has them), by
//! callsign, MENU writes to one, # adds one; and Sent (C3a, APRS-53): our beacons since the start, the newest first, each with
//! who was heard repeating it.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::msgs::{compose, say};
use crate::text::{self, TextFor};
use crate::{geo, heard, keep, menu, App, Screen};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;

fn count(app: &App) -> usize {
    if app.cur().s == Screen::Contacts { app.keep.contacts as usize } else { app.aprs.beacon.held() }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let (book, n) = (app.cur().s == Screen::Contacts, count(app) as i32);
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) if n > 0 => {
            let l = &mut app.nav[app.depth - 1];
            l.sel = (l.sel as i32 + if k == Key::Up { -1 } else { 1 }).rem_euclid(n) as u16;
            l.top = l.top.clamp((l.sel + 1).saturating_sub(ROWS2 as u16), l.sel);
            app.part = true;
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        Ev::Short(Key::Menu) if book => {
            if let Some(c) = keep::contact(app, app.cur().sel as usize) {
                compose(app, c.0.as_bytes());
            }
        }
        Ev::Short(Key::Hash) if book => text::open(app, TextFor::ContactCall, b""),
        Ev::Long(Key::Menu) if book => app.go(Screen::Group(menu::OPT_BOOK)),
        _ => {}
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let (nav, n, book) = (app.cur(), count(app), app.cur().s == Screen::Contacts);
    let top = nav.top as usize;
    let mut l = Buf::<32>::new();
    if book {
        let _ = ufmt::uwrite!(l, "{} saved \u{b7} {} max", n, keep::CONTACTS);
        header(lcd, l.as_bytes(), b"");
    } else {
        let _ = ufmt::uwrite!(l, "{} sent", n);
        header(lcd, l.as_bytes(), b"newest first");
    }
    let mut y = LIST_Y;
    for i in top..n.min(top + ROWS2) {
        let (selected, cue) = (i == nav.sel as usize, cue2(top, n));
        if book {
            let Some((call, name)) = keep::contact(app, i) else { break };
            let s = heard::find(app, call.as_bytes()).and_then(|i| heard::get(app, i));
            let off = s.as_ref().and_then(|s| heard::off(app, s)).map_or(Buf::from(b"-"), |o| geo::dist_text(o.0, app.set.units));
            row2(lcd, y, &Row2 { tag: s.as_ref().map_or(b"-", |s| s.kind()), title: call.as_bytes(), big: true, right: off.as_bytes(), sub: name.as_bytes(), selected, ..Row2::default() }, cue);
        } else if let Some(s) = app.aprs.beacon.get(i) {
            let mut b = Buf::<32>::new();
            for c in s.by.iter().filter(|c| !c.is_empty()) {
                b.push(if b.is_empty() { b"by " } else { b", " });
                b.push(c.as_bytes());
            }
            let none = b.is_empty();
            if none {
                b.push(b"not heard back");
            }
            let t = ago_text(app.msgs.s.wrapping_sub(s.at));
            row2(lcd, y, &Row2 { title: t.as_bytes(), sub: b.as_bytes(), sub_c: if none { AMBER } else { 0 }, selected, ..Row2::default() }, cue);
        }
        y += ROW2_H;
    }
    end2(lcd, y, if book { b"No contacts: # adds one" } else { b"No beacons sent since power-on" });
}

/// A contact's callsign typed: its name next (APRS-37).
#[inline(never)]
pub(crate) fn named(app: &mut App, call: &[u8]) {
    if call.len() < 3 {
        return say(app, b"Callsign", b"like Q0ABC-9");
    }
    app.msgs.to = Buf::from(call);
    let name = keep::name_of(app, call).unwrap_or(Buf::new());
    text::open(app, TextFor::ContactName, name.as_bytes());
}
