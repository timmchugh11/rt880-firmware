//! The stations heard (MENU 0 5 1; Ferrite's C3, APRS-3 to APRS-5; one of them, C4, is [`crate::station`]): the newest first,
//! what each last said of itself ([`crate::report`]), and how far off it is from where the radio is (App::place). The newest are
//! in RAM; the rest of the list, and all of it over a power-off, in the SPI flash ([`crate::keep`]).
use crate::aprs::Call;
use crate::compass::{arrow, compass};
use crate::digits::DIG_28;
use crate::draw::*;
use crate::geo;
use crate::keys::{Ev, Key};
use crate::place::Pos;
use crate::report::{Place, Text};
use crate::{keep, App, Screen};
use ferrite_app::data::AGO_UNKNOWN;
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// How many are in RAM. The list goes on with those in the flash, which the ones here have gone out to.
pub const STATIONS: usize = 12;
/// [Station::kept]: heard since it was written there.
pub(crate) const NEWER: u8 = 0x80;
pub(crate) const SHOWN: usize = ROWS2;

#[derive(Clone, Copy)]
pub(crate) struct Station {
    pub call: Call,
    /// When it was last heard (the APRS seconds), and how often.
    pub at: u32,
    pub times: u16,
    /// Whether it has said where it is, and where. (Not an `Option`: the list is zeros at the start, `App::new_at`.)
    pub placed: bool,
    pub place: Place,
    /// The last digipeater it came through, or the gateway that passed it on; empty when heard direct.
    pub via: Call,
    pub comment: Text,
    /// Its row in the flash and 1 (0: none), and [NEWER].
    pub kept: u8,
}

impl Station {
    pub const NONE: Station = Station { call: Buf::new(), at: 0, times: 0, placed: false, place: Place::NONE, via: Buf::new(), comment: Buf::new(), kept: 0 };

    pub fn place(&self) -> Option<Place> {
        self.placed.then_some(self.place)
    }

    /// What it is, by its symbol.
    #[inline(never)]
    pub fn kind(&self) -> &[u8] {
        self.place().map_or("HT", |p| p.sym.name()).as_bytes()
    }
}

pub(crate) struct Heard {
    /// How many are here.
    pub n: u8,
    pub list: [Station; STATIONS],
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

/// How many there are, here and in the flash.
pub(crate) fn count(app: &App) -> usize {
    app.msgs.heard.list().len() + app.keep.live.count_ones() as usize
}

/// The `i`th, the newest first.
#[inline(never)]
pub(crate) fn get(app: &App, i: usize) -> Option<Station> {
    let l = app.msgs.heard.list();
    match l.get(i) {
        Some(s) => Some(*s),
        None => keep::station(app, keep::rows(app).nth(i - l.len())?),
    }
}

/// Where `call` is.
#[inline(never)]
pub(crate) fn find(app: &App, call: &[u8]) -> Option<usize> {
    let l = app.msgs.heard.list();
    l.iter().position(|s| s.call.as_bytes() == call).or_else(|| keep::rows(app).position(|r| keep::call(app, r).as_bytes() == call).map(|i| l.len() + i))
}

/// The top of one's own page: what it is, how far and which way, the compass.
#[inline(never)]
pub(crate) fn top(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let Some(s) = at(app).filter(|_| d != Draw::Live) else { return };
    let (p, off) = (s.place(), off(app, &s));
    let mut t = Buf::<24>::from(s.kind());
    t.push(match p.and_then(|p| p.course) {
        Some((_, 1..)) => " \u{b7} moving",
        Some(_) => " \u{b7} stopped",
        None => " \u{b7} fixed",
    }.as_bytes());
    // the distance's number large, its unit beside it, the way under it
    let (mut d, mut way, c) = (Buf::<12>::from(b"-"), Buf::<24>::new(), if off.is_some() { TEXT } else { SUB });
    match off {
        Some((m, deg)) => {
            d = geo::dist_text(m, app.set.units);
            let _ = uwrite!(way, "{} {}\u{b0}", geo::compass_name(deg), deg);
        }
        None => way.push(if p.is_none() { b"No position" } else { b"0 6 9: where are you" }),
    }
    let (n, unit) = d.as_bytes().split_at(d.as_bytes().iter().position(|&c| c == b' ').unwrap_or(d.len()));
    canvas::banded(lcd, 0, 20, W, 102, BG, |b| {
        b.text4(8, 42, s.call.as_bytes(), &TITLE, TEXT, BG);
        b.text4(8, 61, t.as_bytes(), &BODY, SUB, BG);
        let x = 12 + b.text4(8, 98, n, &DIG_28, c, BG);
        b.text4(x, 98, unit.get(1..).unwrap_or(b""), &BODY_B, TEXT, BG);
        b.text4(8, 117, way.as_bytes(), if off.is_some() { &BODY_B } else { &BODY }, c, BG);
        compass(b, 194, 71, 33, off.map(|o| o.1));
        b.fill(0, 121, W, 1, LINE);
    });
}

/// The station the page is on.
pub(crate) fn at(app: &App) -> Option<Station> {
    let l = app.nav[..app.depth].iter().rev().find(|n| matches!(n.s, Screen::Heard | Screen::Station))?;
    get(app, l.sel as usize)
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => step(app, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => step(app, 1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        Ev::Short(Key::Menu) => {
            let sel = app.cur().sel;
            if at(app).is_some() {
                open(app, sel);
            }
        }
        Ev::Long(Key::Menu) => app.go(Screen::Group(crate::menu::OPT_HEARD)),
        _ => {}
    }
}

/// The page of the `sel`th.
pub(crate) fn open(app: &mut App, sel: u16) {
    app.go(Screen::Station);
    app.nav[app.depth - 1].sel = sel;
}

/// To the next; on a station's page the list under it goes along.
#[inline(never)]
pub(crate) fn step(app: &mut App, d: i32) {
    let (n, on) = (count(app) as i32, app.cur().sel);
    for l in app.nav[..app.depth].iter_mut().filter(|k| n > 0 && matches!(k.s, Screen::Heard | Screen::Station) && k.sel == on) {
        l.sel = (l.sel as i32 + d).rem_euclid(n) as u16;
        l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
        app.part = true;
    }
}

/// How far off it is and which way, when both places are known.
#[inline(never)]
pub(crate) fn off(app: &App, s: &Station) -> Option<(u32, u16)> {
    let (me, p) = (app.place()?.0, s.place()?);
    Some(geo::dist_bearing(me, Pos { lat: p.lat * 10, lon: p.lon * 10 }))
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let (top, n) = (nav.top as usize, count(app));
    let mut l = Buf::<16>::new();
    let _ = uwrite!(l, "{} heard", n);
    let mut r = Buf::<32>::from(b"newest first");
    if app.aprs_on() {
        r.push(" \u{b7} ".as_bytes());
        r.push(w::freq3(app.slots[crate::msgs::C].f).as_bytes());
    }
    header(lcd, l.as_bytes(), r.as_bytes());
    let mut y = LIST_Y;
    for i in top..n.min(top + SHOWN) {
        let Some(s) = get(app, i) else { break };
        let mut b = Buf::<40>::new();
        match app.msgs.s.wrapping_sub(s.at) {
            AGO_UNKNOWN => b.push(b"before restart"),
            t => age(&mut b, t),
        }
        b.push(" \u{b7} ".as_bytes());
        b.push(if !s.placed { b"no position" } else if s.via.is_empty() { b"direct" } else { b"via " });
        if s.placed {
            b.push(s.via.as_bytes());
        }
        // (the arrow's room is at the right end, the dash's too when it has no position: APRS-5)
        let (off, sel) = (off(app, &s), i == nav.sel as usize);
        let right = off.map_or(Buf::new(), |o| geo::dist_text(o.0, app.set.units));
        let room = if off.is_some() || !s.placed { 18 } else { 0 };
        row2(lcd, y, &Row2 { tag: s.kind(), title: s.call.as_bytes(), big: true, sub: b.as_bytes(), right: right.as_bytes(), room, selected: sel, ..Row2::default() }, cue2(top, n));
        let (fg, bg) = if sel { (BLUE_FG, BLUE) } else { (TEXT, BG) };
        match off {
            Some((_, deg)) => canvas::banded(lcd, W - 22, y + 6, 13, 13, bg, |b| arrow(b, W - 16, y + 12, 6, deg, fg, bg)),
            None if !s.placed => lcd.fill(W - 21, y + 12, 9, 2, fg),
            None => {}
        }
        y += ROW2_H;
    }
    end2(lcd, y, if app.aprs_on() { b"No stations heard yet" } else { b"APRS mode is off: MENU 0 5 3" });
}

impl App {
    /// How many stations the list has, and a station's record (the tests).
    #[cfg(not(target_os = "none"))]
    pub fn heard(&self) -> u16 {
        count(self) as u16
    }

    /// The one the page is on.
    #[cfg(not(target_os = "none"))]
    pub fn heard_at(&self) -> Option<Call> {
        at(self).map(|s| s.call)
    }

    #[cfg(not(target_os = "none"))]
    pub fn heard_record(&self, i: u16) -> Option<Buf<128>> {
        let mut b = Buf::new();
        record(self, &get(self, i as usize)?, &mut b);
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
