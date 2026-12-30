//! The event log's pages (MENU 0 4 1; Ferrite's C1 and C2, INBOX-6 and INBOX-10), and Pages (0 4 2 1), which is the log with
//! only its pages (DEC-22): newest first; MENU opens one, # tunes the active slot to it, SIDE2 shows one source after the
//! other (INBOX-9; Ferrite's ◀▶), * empties the log after asking (Ferrite's is in hold MENU's options, which opens the question
//! here too). A row is read from the flash as it is drawn, nothing of the log is in RAM. What is logged: [`crate::events`].
//! Only a page is marked unread. Drawn as Ferrite's.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::store::{Logged, PAGE_MAX};
use crate::zones::{self, Ask};
use crate::{App, Screen};
use ferrite_app::data::{Src, AGO_UNKNOWN};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

const SHOWN: usize = ROWS2;
/// The sources this radio logs, in Ferrite's order: all of them, then one after the other.
const HERE: [Option<Src>; 4] = [None, Some(Src::Pocsag), Some(Src::Dtmf), Some(Src::Cw)];
/// [`App::log_src`] for Pages.
pub(crate) const PAGES: u8 = 1;

/// 0 4 2 1, the log with only its pages.
pub(crate) fn pages(app: &mut App) {
    app.go(Screen::Events);
    app.log_src = PAGES;
}

/// The list's place in the pages open: this one, or the one under a detail.
fn list(app: &App) -> usize {
    app.depth - 1 - (app.cur().s == Screen::Event) as usize
}

fn src(app: &App) -> Option<Src> {
    HERE[app.log_src as usize % HERE.len()]
}

/// The events of the source shown, newest first.
fn kept(app: &App) -> impl Iterator<Item = Logged> + '_ {
    let s = src(app).map(|s| s as u8);
    app.store.events().filter(move |e| s.is_none_or(|s| e.src == s))
}

fn count(app: &App) -> usize {
    match src(app) {
        None => app.store.events_top().1 as usize,
        _ => kept(app).count(),
    }
}

/// The event the page is on: the list's cursor, for a detail too.
pub(crate) fn at(app: &App) -> Option<Logged> {
    kept(app).nth(app.nav[list(app)].sel as usize)
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let n = count(app);
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => step(app, n, n as i32 - 1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => step(app, n, 1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        // INBOX-9: the next source
        Ev::Short(Key::Side2) if app.cur().s == Screen::Events => {
            app.log_src = (app.log_src + 1) % HERE.len() as u8;
            app.set_sel(0);
        }
        _ if n == 0 => {}
        // INBOX-10: Go
        Ev::Short(Key::Hash) => {
            if let Some(e) = at(app) {
                if crate::chans::to_vfo(app, app.active, e.freq) {
                    app.home();
                    app.note_buf("Tuned", w::freq3(e.freq).as_bytes());
                }
            }
        }
        _ if app.cur().s == Screen::Event => {}
        Ev::Short(Key::Menu) => {
            app.go(Screen::Event);
            read(app);
        }
        Ev::Short(Key::Star) | Ev::Long(Key::Menu) => zones::ask(app, Ask::Log),
        _ => {}
    }
}

/// `d` events on of `n`, to the older ones, round the ends.
fn step(app: &mut App, n: usize, d: i32) {
    if n > 0 {
        let i = list(app);
        let l = &mut app.nav[i];
        l.sel = ((l.sel as i32 + d) % n as i32) as u16;
        l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
        app.part = true;
        read(app);
    }
}

/// One more in the log: the open page stays on its event (a list on the newest stays on the newest).
pub(crate) fn logged(app: &mut App, from: u8) {
    let s = app.cur().s;
    if matches!(s, Screen::Events | Screen::Event) && src(app).is_none_or(|h| h as u8 == from) {
        let i = list(app);
        let l = &mut app.nav[i];
        if s == Screen::Event || l.sel > 0 {
            // (not past the oldest, when its sector went)
            l.sel += 1;
            l.top = l.top.max((l.sel + 1).saturating_sub(SHOWN as u16));
        }
        app.part = true;
        let n = count(app).max(1) as u16;
        let l = &mut app.nav[i];
        l.sel = l.sel.min(n - 1);
    }
}

/// INBOX-7, DEC-22: the page opened is read.
fn read(app: &mut App) {
    if app.cur().s != Screen::Event {
        return;
    }
    if let Some(e) = at(app).filter(Logged::unread) {
        app.store.page_read(&e);
        app.pager.counted = false;
    }
}

/// The time of day it came, "14:10"; "--:--" when that isn't known (INBOX-6.1).
fn time(app: &App, e: &Logged) -> Buf<16> {
    let mut t = Buf::new();
    match (app.clock(), app.event_ago(e)) {
        (Some(now), ago) if ago != AGO_UNKNOWN => mmss(&mut t, (now as u32 + 1440 - ago / 60 % 1440) % 1440),
        _ => t.push(b"--:--"),
    }
    t
}

fn slot(e: &Logged) -> [u8; 6] {
    [b'S', b'l', b'o', b't', b' ', b'A' + e.slot % 3]
}

#[inline(never)]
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
    let (top, n) = (nav.top as usize, count(app));
    let mut l = Buf::<24>::new();
    let _ = ufmt::uwrite!(l, "{} event{}", n, if n == 1 { "" } else { "s" });
    if app.pager.unread > 0 && matches!(src(app), None | Some(Src::Pocsag)) {
        let _ = ufmt::uwrite!(l, " \u{b7} {} new", app.pager.unread);
    }
    let mut r = Buf::<16>::new();
    match src(app) {
        Some(s) => {
            let _ = ufmt::uwrite!(r, "< {} >", s.name());
        }
        None => r.set(b"newest first"),
    }
    header(lcd, l.as_bytes(), r.as_bytes());
    let mut y = LIST_Y;
    for (i, e) in kept(app).enumerate().skip(top).take(SHOWN) {
        let (t, f, s) = (time(app, &e), w::freq3(e.freq), slot(&e));
        let name = title(app, &e, true);
        row2(lcd, y, &Row2 { sub: if e.src == Src::Dtmf as u8 { &s } else { e.text.as_bytes() }, sub_right: f.as_bytes(), selected: i == nav.sel as usize, dot: e.unread(), ..top_row(&e, &name, &t) }, cue2(top, n));
        y += ROW2_H;
    }
    end2(lcd, y, b"Nothing logged");
}

/// Who or what: a page's capcode, or the name it has now (DEC-24.1); the callsign in what was heard in CW, the digits.
fn title(app: &App, e: &Logged, row: bool) -> Buf<32> {
    let mut b = Buf::new();
    if e.src == Src::Pocsag as u8 {
        b.push(app.store.pager_name_of(e.capcode()).as_bytes());
        if b.is_empty() {
            let _ = ufmt::uwrite!(b, "{}{}", if row { "" } else { "Capcode " }, e.capcode());
        }
    } else {
        b.push(match ferrite_core::cwrx::callsign(e.text.as_bytes()) {
            Some(c) if e.src == Src::Cw as u8 => c,
            _ => e.text.as_bytes(),
        });
    }
    b
}

/// An event's first line.
fn top_row<'a>(e: &Logged, title: &'a Buf<32>, t: &'a Buf<16>) -> Row2<'a> {
    let tag = Src::ALL.get(e.src as usize).map_or("", |s| s.name());
    Row2 { tag: tag.as_bytes(), title: title.as_bytes(), right: t.as_bytes(), ..Row2::default() }
}

/// One event.
fn detail(app: &App, lcd: &mut AnyPanel<'_>, e: &Logged) {
    let (ago, slot, f, t, name) = (ago_text(app.event_ago(e)), slot(e), w::freq3(e.freq), time(app, e), title(app, e, false));
    let (freq, heard, none) = (("Freq", f.as_bytes(), TEXT), ("Heard", ago.as_bytes(), TEXT), ("", &b""[..], TEXT));
    let (mut baud, mut func, mut whole, mut cap) = (Buf::<32>::new(), Buf::<8>::new(), Buf::<PAGE_MAX>::new(), Buf::<8>::new());
    let text = e.text.as_bytes();
    let (sub, rows, n, text): (&[u8], _, _, _) = if e.src == Src::Pocsag as u8 {
        let l = [(b'A' + e.function()) as char];
        let _ = ufmt::uwrite!(baud, "{}", e.baud());
        let _ = ufmt::uwrite!(func, "{} ({})", e.function(), l[0]);
        app.store.page_text(e, &mut whole);
        let named = !name.as_bytes().starts_with(b"Capcode ");
        if e.long() || named {
            // DEC-4.5: one row for both, so 240 characters fit under the rows
            let _ = ufmt::uwrite!(baud, " \u{b7} function {} ({})", e.function(), l[0]);
        }
        let b = ("Baud", baud.as_bytes(), TEXT);
        let _ = ufmt::uwrite!(cap, "{}", e.capcode());
        let (rows, n) = match (named, e.long()) {
            (true, _) => ([("Capcode", cap.as_bytes(), TEXT), b, freq, heard], 4), // DEC-24.1: the name is the title
            (_, true) => ([b, freq, heard, none], 3),
            _ => ([b, ("Function", func.as_bytes(), TEXT), freq, heard], 4),
        };
        (b"POCSAG pager", rows, n, whole.as_bytes())
    } else if e.src == Src::Cw as u8 {
        (b"CW ID", [("Heard", text, TEXT), ("Slot", &slot[5..], TEXT), freq, heard], 4, b"")
    } else {
        (b"DTMF sequence", [("Slot", &slot[5..], TEXT), freq, heard, none], 3, text)
    };
    page2(lcd, &Row2 { sub, ..top_row(e, &name, &t) }, &rows[..n], text);
}
