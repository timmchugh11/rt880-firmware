//! The event log's pages (MENU 0 4 1; Ferrite's C1 and C2, INBOX-6 and INBOX-10): newest first; MENU opens one, # tunes
//! the active slot to it, * empties the log after asking (Ferrite's is in hold MENU's options, which opens the question
//! here too). A row is read from the flash as it is drawn, nothing of the log is in RAM. DTMF is the one source here
//! ([`crate::events`]), so there is no filter by source, and nothing is marked unread. Drawn as Ferrite's.
use crate::draw::*;
use crate::events::Event;
use crate::keys::{Ev, Key};
use crate::zones::{self, Ask};
use crate::{App, Screen};
use ferrite_app::data::AGO_UNKNOWN;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const SHOWN: usize = ROWS2;

/// The list's place in the pages open: this one, or the one under a detail.
fn list(app: &App) -> usize {
    app.depth - 1 - (app.cur().s == Screen::Event) as usize
}

/// The event the page is on: the list's cursor, for a detail too.
pub(crate) fn at(app: &App) -> Option<Event> {
    app.store.events().nth(app.nav[list(app)].sel as usize)
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    let n = app.store.events_top().1;
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => step(app, n as i32 - 1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => step(app, 1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ if n == 0 => {}
        // INBOX-10: Go
        Ev::Short(Key::Hash) => {
            if let Some(e) = at(app) {
                crate::chans::to_vfo(app, app.active, e.freq);
                app.home();
                app.note_buf("Tuned", w::freq3(e.freq).as_bytes());
            }
        }
        _ if app.cur().s == Screen::Event => {}
        Ev::Short(Key::Menu) => app.go(Screen::Event),
        Ev::Short(Key::Star) | Ev::Long(Key::Menu) => zones::ask(app, Ask::Log),
        _ => {}
    }
}

/// `d` events on, to the older ones, round the ends.
fn step(app: &mut App, d: i32) {
    let n = app.store.events_top().1 as i32;
    if n > 0 {
        let i = list(app);
        let l = &mut app.nav[i];
        l.sel = ((l.sel as i32 + d) % n) as u16;
        l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
        app.part = true;
    }
}

/// One more in the log: the open page stays on its event (a list on the newest stays on the newest).
pub(crate) fn logged(app: &mut App) {
    let nav = app.cur();
    if nav.s == Screen::Event || nav.s == Screen::Events && nav.sel > 0 {
        step(app, 1);
    }
    app.part |= nav.s == Screen::Events;
}

/// The time of day it came, "14:10"; "--:--" when that isn't known (INBOX-6.1).
fn time(app: &App, e: &Event) -> Buf<16> {
    let mut t = Buf::new();
    match (app.clock(), app.event_ago(e)) {
        (Some(now), ago) if ago != AGO_UNKNOWN => mmss(&mut t, (now as u32 + 1440 - ago / 60 % 1440) % 1440),
        _ => t.push(b"--:--"),
    }
    t
}

fn slot(e: &Event) -> [u8; 6] {
    [b'S', b'l', b'o', b't', b' ', b'A' + e.slot % 3]
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    if nav.s == Screen::Event {
        if let Some(e) = at(app) {
            detail(app, lcd, &e);
        }
        return;
    }
    let (top, n) = (nav.top as usize, app.store.events_top().1 as usize);
    let mut l = Buf::<16>::new();
    let _ = ufmt::uwrite!(l, "{} event{}", n, if n == 1 { "" } else { "s" });
    header(lcd, l.as_bytes(), b"newest first");
    let mut y = LIST_Y;
    for (i, e) in app.store.events().enumerate().skip(top).take(SHOWN) {
        let (t, f, s) = (time(app, &e), w::freq3(e.freq), slot(&e));
        row2(lcd, y, &Row2 { sub: &s, sub_right: f.as_bytes(), selected: i == nav.sel as usize, ..top_row(&e, &t) }, cue2(top, n));
        y += ROW2_H;
    }
    end2(lcd, y, b"Nothing logged");
}

/// An event's first line.
fn top_row<'a>(e: &'a Event, t: &'a Buf<16>) -> Row2<'a> {
    Row2 { tag: b"DTMF", title: e.text.as_bytes(), right: t.as_bytes(), ..Row2::default() }
}

/// One event.
fn detail(app: &App, lcd: &mut AnyPanel<'_>, e: &Event) {
    let (ago, slot, f, t) = (ago_text(app.event_ago(e)), slot(e), w::freq3(e.freq), time(app, e));
    page2(lcd, &Row2 { sub: b"DTMF sequence", ..top_row(e, &t) }, &[("Slot", &slot[5..], TEXT), ("Freq", f.as_bytes(), TEXT), ("Heard", ago.as_bytes(), TEXT)], e.text.as_bytes());
}
