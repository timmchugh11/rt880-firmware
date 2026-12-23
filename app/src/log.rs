//! The event log's pages (MENU 0 4 1; Ferrite's C1 and C2, INBOX-6 and INBOX-10): newest first; MENU opens one, # tunes
//! the active slot to it, * empties the log after asking (Ferrite's is in hold MENU's options, which opens the question
//! here too). A row is read from the flash as it is drawn, nothing of the log is in RAM. DTMF is the one source here
//! ([`crate::events`]), so there is no filter by source, and nothing is marked unread. Drawn with the rows the other
//! pages have, two to an event.
use crate::draw::*;
use crate::events::Event;
use crate::keys::{Ev, Key};
use crate::zones::{self, Ask};
use crate::{App, Screen};
use ferrite_app::data::AGO_UNKNOWN;
use ferrite_ui::fonts::BODY;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Two lines an event, eight events on the page.
const EV_H: i32 = 32;
const SHOWN: usize = 8;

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
    let _ = ufmt::uwrite!(l, "{}", n);
    header(lcd, b"Newest first", l.as_bytes());
    let cue = if n > SHOWN { w::Cue::new(LIST_Y, SHOWN as i32 * EV_H, top as u32, SHOWN as u32, n as u32) } else { w::Cue::default() };
    let mut y = LIST_Y;
    for (i, e) in app.store.events().enumerate().skip(top).take(SHOWN) {
        let selected = i == nav.sel as usize;
        let (t, f) = (time(app, &e), w::freq3(e.freq));
        for (y, h, name, value, grey) in [(y, 17, w::fit(e.text.as_bytes(), &BODY, 178), t.as_bytes(), false), (y + 17, 14, &slot(&e)[..], f.as_bytes(), true)] {
            w::list_row(lcd, y, h, &w::Row { num: None, name, value, dot: false, selected, grey }, cue, false);
        }
        lcd.fill(0, y + EV_H - 1, W, 1, LINE);
        y += EV_H;
    }
    lcd.fill(0, y, W, w::HINT_Y - y, BG);
    if n == 0 {
        w::field(lcd, 8, W - 16, 130, 147, 143, b"Nothing logged", &w::st(&BODY, SUB, BG, Align::Center));
    }
}

/// One event. A long string is on two rows.
fn detail(app: &App, lcd: &mut AnyPanel<'_>, e: &Event) {
    header(lcd, b"DTMF sequence", time(app, e).as_bytes());
    let mut ago = Buf::<16>::new();
    let s = app.event_ago(e);
    if s == AGO_UNKNOWN {
        ago.push(b"Before restart");
    } else {
        let (n, u) = match s {
            0..=59 => (s, "s"),
            60..=3599 => (s / 60, "min"),
            3600..=86_399 => (s / 3600, "h"),
            _ => (s / 86_400, "d"),
        };
        let _ = ufmt::uwrite!(ago, "{} {} ago", n, u);
    }
    let (a, b) = e.text.as_bytes().split_at(e.text.len().min(16));
    let (slot, f) = (slot(e), w::freq3(e.freq));
    let mut y = LIST_Y;
    for (l, v) in [("Sequence", a), ("", b), ("Slot", &slot[5..]), ("Freq", f.as_bytes()), ("Heard", ago.as_bytes())] {
        if !v.is_empty() {
            w::kv(lcd, y, 18, &w::KV_STATUS, l.as_bytes(), v, TEXT, false, w::Cue::default());
            y += 18;
        }
    }
    lcd.fill(0, y, W, 18, BG);
}
