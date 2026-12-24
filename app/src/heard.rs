//! The stations heard (MENU 0 5 1; Ferrite's C3 and one station, C4; APRS-3 to APRS-5): since the start, the newest first, what
//! each last said of itself ([`crate::report`]). This radio has no GPS: no distances and no compass; and the list is in RAM
//! alone.
use crate::aprs::{call_of, Call};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::report::{self, Place, Text};
use crate::{App, Screen};
use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame, Tnc2};
use ferrite_ui::gfx::*;
use ferrite_ui::text::{Buf, Zero};
use ferrite_ui::widgets::freq3;

/// How many are kept; the one not heard the longest makes room.
pub const STATIONS: usize = 24;
const SHOWN: usize = ROWS2;

#[derive(Clone, Copy)]
pub(crate) struct Station {
    pub call: Call,
    /// When it was last heard (the APRS seconds), and how often.
    pub at: u32,
    pub times: u16,
    /// Whether it has said where it is, and where. (Not an `Option`: the list is zeros at the start, `App::new_at`.)
    placed: bool,
    place: Place,
    /// The last digipeater it came through, or the gateway that passed it on; empty when heard direct.
    pub via: Call,
    pub comment: Text,
}

impl Station {
    const NONE: Station = Station { call: Buf::new(), at: 0, times: 0, placed: false, place: Place::NONE, via: Buf::new(), comment: Buf::new() };

    fn place(&self) -> Option<Place> {
        self.placed.then_some(self.place)
    }
}

pub(crate) struct Heard {
    /// How many since the start; one that has gone from the end of the list and is heard again counts again.
    pub n: u16,
    list: [Station; STATIONS],
}

impl Heard {
    pub const fn new() -> Self {
        Heard { n: 0, list: [Station::NONE; STATIONS] }
    }

    /// The newest first.
    pub fn list(&self) -> &[Station] {
        &self.list[..(self.n as usize).min(STATIONS)]
    }
}

/// A packet that isn't our own: the station it is from, and the one inside when a gateway passed it on (APRS-58.1).
pub(crate) fn hear(app: &mut App, frame: &[u8]) {
    let Some(f) = Frame::parse(frame) else { return };
    let call = call_of(&f.src);
    let via = f.digis().iter().rev().find(|d| d.repeated).map_or(Buf::new(), call_of);
    note(app, &call, &via, f.dest.call(), f.info);
    if let Some(t) = f.info.strip_prefix(b"}").and_then(Tnc2::split) {
        if let Some(from) = Address::from_text(t.src) {
            note(app, &call_of(&from), &call, t.dest, t.info);
        }
    }
}

/// `call` to the front, with what the packet says of it; what it doesn't say stays as it was.
#[inline(never)]
fn note(app: &mut App, call: &Call, via: &Call, dest: &[u8], info: &[u8]) {
    let h = &mut app.msgs.heard;
    let was = h.list().iter().position(|s| s.call == *call);
    h.n = h.n.saturating_add(was.is_none() as u16);
    let k = was.unwrap_or(STATIONS - 1);
    let mut s = if h.list[k].call == *call { h.list[k] } else { Station { call: *call, ..Station::NONE } };
    (s.at, s.times, s.via) = (app.msgs.s, s.times.saturating_add(1), *via);
    let mut text = Text::new();
    if let Some(p) = report::read(dest, info, &mut text) {
        (s.placed, s.place) = (true, p);
    }
    if !text.is_empty() {
        s.comment = text;
    }
    h.list.copy_within(..k, 1);
    h.list[0] = s;
    let last = h.list().len() as u16 - 1;
    // APRS-3.1: the page open stays on its station (on the last one, when its own has gone from the end)
    let Some(l) = app.nav[..app.depth].iter_mut().find(|n| n.s == Screen::Heard) else { return };
    let sel = l.sel;
    if was == Some(sel as usize) {
        l.sel = 0;
    } else if sel as usize <= k {
        l.sel = (sel + 1).min(last);
    }
    // a page at the list's top stays there while the station is on it
    if l.top > 0 || l.sel as usize >= SHOWN {
        l.top = (l.top + l.sel).saturating_sub(sel);
    }
    app.part |= matches!(app.cur().s, Screen::Heard | Screen::Station);
}

/// The station the page is on.
pub(crate) fn at(app: &App) -> Option<&Station> {
    let l = app.nav[..app.depth].iter().find(|n| n.s == Screen::Heard)?;
    app.msgs.heard.list().get(l.sel as usize)
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => step(app, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => step(app, 1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        Ev::Short(Key::Menu) => {
            if let Some(call) = at(app).map(|s| s.call) {
                if app.cur().s == Screen::Heard {
                    app.go(Screen::Station);
                } else {
                    crate::msgs::compose(app, call.as_bytes());
                }
            }
        }
        _ => {}
    }
}

fn step(app: &mut App, d: i32) {
    let n = app.msgs.heard.list().len() as i32;
    if let Some(l) = app.nav[..app.depth].iter_mut().find(|k| n > 0 && k.s == Screen::Heard) {
        l.sel = (l.sel as i32 + d).rem_euclid(n) as u16;
        l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
        app.part = true;
    }
}

/// "50\u{b0}46.120'N 1\u{b0}18.400'W".
fn place(p: &Place) -> Buf<32> {
    let mut b = Buf::new();
    for (v, [plus, minus], end) in [(p.lat, [b"N", b"S"], &b" "[..]), (p.lon, [b"E", b"W"], b"")] {
        let a = v.unsigned_abs();
        let m = ((a % 1_000_000 * 6 + 50) / 100).min(59_999);
        let _ = ufmt::uwrite!(b, "{}\u{b0}{}.{}'", a / 1_000_000, Zero(m / 1000, 2), Zero(m % 1000, 3));
        b.push(if v < 0 { minus } else { plus });
        b.push(end);
    }
    b
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if app.cur().s == Screen::Station {
        if let Some(s) = at(app) {
            station(app, lcd, s);
        }
        return;
    }
    let (nav, list) = (app.cur(), app.msgs.heard.list());
    let (top, n) = (nav.top as usize, list.len());
    let mut l = Buf::<16>::new();
    let _ = ufmt::uwrite!(l, "{} heard", n);
    let mut r = Buf::<32>::from(b"newest first");
    if app.aprs_on() {
        r.push(" \u{b7} ".as_bytes());
        r.push(freq3(app.slots[crate::msgs::C].f).as_bytes());
    }
    header(lcd, l.as_bytes(), r.as_bytes());
    let mut y = LIST_Y;
    for (i, s) in list.iter().enumerate().skip(top).take(SHOWN) {
        let (mut b, mut t) = (Buf::<32>::new(), Buf::<16>::new());
        age(&mut t, app.msgs.s.wrapping_sub(s.at));
        let (how, by): (&[u8], &[u8]) = match () {
            _ if !s.placed => (b"no position", b""),
            _ if s.via.is_empty() => (b"direct", b""),
            _ => (b"via ", s.via.as_bytes()),
        };
        for v in [t.as_bytes(), " \u{b7} ".as_bytes(), how, by] {
            b.push(v);
        }
        row2(lcd, y, &Row2 { sub: b.as_bytes(), selected: i == nav.sel as usize, ..top_row(s) }, cue2(top, n));
        y += ROW2_H;
    }
    end2(lcd, y, if app.aprs_on() { b"No stations heard yet" } else { b"APRS mode is off: MENU 0 5 3" });
}

/// A station's first line.
fn top_row(s: &Station) -> Row2<'_> {
    Row2 { tag: s.place().map_or("HT", |p| p.sym.name()).as_bytes(), title: s.call.as_bytes(), big: true, ..Row2::default() }
}

/// One station: Ferrite's rows without the distance, the weather and what it wrote to others.
fn station(app: &App, lcd: &mut AnyPanel<'_>, s: &Station) {
    let dash = Buf::<32>::from(b"-");
    let (p, pos) = (s.place(), s.place().as_ref().map_or(dash, place));
    let (mut course, mut alt) = (dash, dash);
    if let Some((c, v)) = p.and_then(|p| p.course) {
        course = Buf::new();
        let _ = ufmt::uwrite!(course, "{}\u{b0} \u{b7} {} km/h", c, v);
    }
    if let Some(m) = p.and_then(|p| p.alt) {
        alt = Buf::new();
        let _ = ufmt::uwrite!(alt, "{} m", m);
    }
    let path: &[u8] = if s.via.is_empty() { b"direct" } else { s.via.as_bytes() };
    let mut heard = Buf::<32>::from(ago_text(app.msgs.s.wrapping_sub(s.at)).as_bytes());
    let _ = ufmt::uwrite!(heard, " \u{b7} {} time{}", s.times, if s.times == 1 { "" } else { "s" });
    let sub: &[u8] = match p.map(|p| p.course) {
        None => b"no position",
        Some(Some((_, 1..))) => b"moving",
        Some(Some(_)) => b"stopped",
        Some(None) => b"fixed",
    };
    page2(lcd, &Row2 { sub, ..top_row(s) }, &[("Position", pos.as_bytes(), TEXT), ("Course", course.as_bytes(), TEXT), ("Altitude", alt.as_bytes(), TEXT), ("Path", path, TEXT), ("Heard", heard.as_bytes(), TEXT)], s.comment.as_bytes());
}

impl App {
    /// How many stations the list has, and a station's record (the tests).
    #[cfg(not(target_os = "none"))]
    pub fn heard(&self) -> u16 {
        self.msgs.heard.list().len() as u16
    }

    /// The one the page is on.
    #[cfg(not(target_os = "none"))]
    pub fn heard_at(&self) -> Option<Call> {
        at(self).map(|s| s.call)
    }

    #[cfg(not(target_os = "none"))]
    pub fn heard_record(&self, i: u16) -> Option<Buf<128>> {
        let mut b = Buf::new();
        record(self, self.msgs.heard.list().get(i as usize)?, &mut b);
        Some(b)
    }
}

/// A station's record in `HEARD` (LINK-44), Ferrite's: what it has (1 a position, 2 course and speed, 4 altitude), callsign,
/// kind, age (u32 s), times (u16), those, the path, the comment; each text with its length first. How long it is.
pub(crate) fn record(app: &App, s: &Station, o: &mut Buf<128>) {
    let text = |o: &mut Buf<128>, t: &[u8]| {
        o.push(&[t.len() as u8]);
        o.push(t);
    };
    let (course, alt) = s.place().map_or((None, None), |p| (p.course, p.alt));
    o.push(&[s.placed as u8 | (course.is_some() as u8) << 1 | (alt.is_some() as u8) << 2]);
    text(o, s.call.as_bytes());
    o.push(&[s.place().map_or(ferrite_app::data::SymKind::Ht, |p| p.sym.kind()) as u8]);
    o.push(&app.msgs.s.wrapping_sub(s.at).to_le_bytes());
    o.push(&s.times.to_le_bytes());
    if let Some(p) = s.place() {
        o.push(&(p.lat * 10).to_le_bytes());
        o.push(&(p.lon * 10).to_le_bytes());
    }
    if let Some((c, v)) = course {
        o.push(&c.to_le_bytes());
        o.push(&v.to_le_bytes());
    }
    if let Some(a) = alt {
        o.push(&a.to_le_bytes());
    }
    // (the one it came by, marked as used)
    let mut via = s.via;
    if !via.is_empty() {
        via.push(b"*");
    }
    text(o, via.as_bytes());
    text(o, s.comment.as_bytes());
}
