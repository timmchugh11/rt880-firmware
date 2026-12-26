//! APRS messages on the screen (MENU 0 5 2; Ferrite's C5: APRS-6, APRS-61): a row for each station, the one with the newest
//! message first. MENU opens the conversation with it ([`crate::chat`]), # writes to another.
use crate::chat::{when, words};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::msgs::{self, at, compose, pass};
use crate::{keep, menu, App, Screen};
use ferrite_ui::fonts::{BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let i = app.depth - 1;
    match ev {
        Ev::Long(Key::Menu) => app.go(Screen::Group(menu::OPT_MSGS)),
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let (l, n) = (app.nav[i], pass(app, &mut |_, _, _| {}) as i32);
            if n > 0 {
                let sel = (l.sel as i32 + if k == Key::Up { -1 } else { 1 }).rem_euclid(n) as u16;
                (app.nav[i].sel, app.nav[i].top) = (sel, l.top.clamp((sel + 1).saturating_sub(ROWS2 as u16), sel));
            }
            app.part = true;
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        Ev::Short(Key::Menu) => {
            if let Some(m) = at(app) {
                app.msgs.peer = m.peer;
                app.go(Screen::Msg);
                msgs::read(app);
            }
        }
        Ev::Short(Key::Hash) => compose(app, b""),
        _ => {}
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let top = nav.top as usize;
    // the rows on the page: where each station's newest is, and how many of its messages are new
    let mut rows = [(0u32, 0u16); ROWS2];
    let n = pass(app, &mut |m, r, first| {
        if let Some(x) = (r as usize).checked_sub(top).and_then(|i| rows.get_mut(i)) {
            if first {
                x.0 = m.back;
            }
            x.1 += m.new() as u16;
        }
    }) as usize;
    let mut l = Buf::<32>::new();
    let _ = ufmt::uwrite!(l, "{} station{}", n, if n == 1 { "" } else { "s" });
    if app.msgs.unread > 0 {
        let _ = ufmt::uwrite!(l, " \u{b7} {} new", app.msgs.unread);
    }
    header(lcd, l.as_bytes(), b"");
    let mut y = LIST_Y;
    for (i, &(mut back, new)) in rows.iter().enumerate().take(n.saturating_sub(top)) {
        let Some(m) = msgs::next(app, &mut back) else { break };
        let (t, (mut st, mut c)) = (when(app, &m), words(app, &m));
        // APRS-43: a saved contact's name beside its callsign, or at the start of the line under it
        let (mut title, mut sub) = (Buf::<24>::from(m.peer.as_bytes()), Buf::<96>::new());
        if let Some(name) = keep::name_of(app, m.peer.as_bytes()).filter(|n| !n.is_empty()) {
            let mut both = title;
            both.push(b" ");
            both.push(name.as_bytes());
            if text4_width(both.as_bytes(), &TITLE) <= W - 32 - text4_width(t.as_bytes(), &BODY_B) {
                title = both;
            } else {
                sub.push(name.as_bytes());
                sub.push(" \u{b7} ".as_bytes());
            }
        }
        if m.flags == 0 {
            sub.push(b"You: ");
        }
        sub.push(m.text.as_bytes());
        if new > 0 {
            (st, c) = (Buf::new(), 0);
            let _ = ufmt::uwrite!(st, "{} new", new);
        }
        let tag: &[u8] = if m.flags & msgs::ALL != 0 { b"All" } else { b"" };
        let r = Row2 { tag, title: title.as_bytes(), big: true, right: t.as_bytes(), sub: sub.as_bytes(), sub_c: if c == RED { c } else { 0 }, sub_right: st.as_bytes(), dot: new > 0, selected: top + i == nav.sel as usize, ..Row2::default() };
        row2(lcd, y, &r, cue2(top, n));
        y += ROW2_H;
    }
    end2(lcd, y, if app.aprs_on() { b"No messages" } else { b"APRS mode is off: MENU 0 5 3" });
}
