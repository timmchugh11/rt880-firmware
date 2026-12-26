//! Every packet heard lately, whatever it was (Ferrite's Traffic, C3b: APRS-59), newest first, in RAM alone: the ring is
//! Ferrite's own (ferrite_app::aprs_traffic). MENU opens the station when the list has it.
use crate::aprs::{call_of, message, State};
use crate::draw::*;
use crate::geo;
use crate::heard;
use crate::keys::{Ev, Key};
use crate::{App, Screen};
use ferrite_app::aprs;
use ferrite_app::aprs_live::uaprs::ax25::{Frame, Tnc2};
use ferrite_app::aprs_traffic::{Kind, Rec, COUNT_MAX};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Its rows are lower than a station's (Ferrite's compact ones).
const ROW: i32 = 25;
pub(crate) const SHOWN: usize = ((w::HINT_Y - LIST_Y) / ROW) as usize;

/// APRS-59.1: a packet heard, by its kind: a message's addressee and text (an ack's or a rejection's number; a question, `?`
/// first, is a query), an object's or item's name, the station inside a gateway's.
pub fn kind_of(i: &[u8]) -> (Kind, &[u8], &[u8]) {
    let from = |n: usize| i.get(n..).unwrap_or(b"");
    let place = |n: usize| {
        let p = from(n);
        let (sym, end) = if p.first().is_some_and(u8::is_ascii_digit) { (18, 19) } else { (9, 13) };
        // (a weather station that says no more than where it is: a position)
        (if p.len() > end && p[sym] == b'_' { Kind::Weather } else { Kind::Position }, &b""[..], &b""[..])
    };
    match i.first().copied().unwrap_or(0) {
        b'!' | b'=' => place(1),
        b'/' | b'@' => place(8),
        b'`' | b'\'' => (Kind::Position, b"", b""),
        b':' => match message(i) {
            Some(m) => match m.end {
                Some(e) => (if e == State::Acked { Kind::Ack } else { Kind::Rej }, m.to, m.id.unwrap_or(b"")),
                None if m.text.first() == Some(&b'?') => (Kind::Query, m.to, m.text),
                None => (Kind::Message, m.to, m.text),
            },
            None => (Kind::Other, b"", b""),
        },
        b';' => (Kind::Object, b"", i.get(1..10).unwrap_or(b"").trim_ascii_end()),
        b')' => (Kind::Item, b"", from(1).split(|&c| c == b'!' || c == b'_').next().unwrap_or(b"").trim_ascii_end()),
        b'>' => (Kind::Status, b"", b""),
        b'_' => (Kind::Weather, b"", b""),
        b'T' if i.get(1) == Some(&b'#') => (Kind::Telemetry, b"", b""),
        b'?' => (Kind::Query, b"", b""),
        b'}' => match Tnc2::split(from(1)) {
            Some(t) => (Kind::ThirdParty, t.src, b""),
            None => (Kind::Other, b"", b""),
        },
        // an old tracker with something before its position
        c => match i.iter().take(40).position(|&c| c == b'!').filter(|&n| c != b'<' && i.len() > n + 13) {
            Some(n) => place(n + 1),
            None => (Kind::Other, b"", b""),
        },
    }
}

/// A packet that isn't our own, into the list.
#[inline(never)]
pub(crate) fn note(app: &mut App, frame: &[u8], _: &mut [u8]) -> Option<usize> {
    let f = Frame::parse(frame)?;
    let (kind, to, text) = kind_of(f.info);
    let t = &app.msgs.traffic;
    let was = t.added();
    t.set_now(app.msgs.s);
    t.push(kind, f.digis().iter().any(|d| d.repeated), call_of(&f.src).as_bytes(), to, text);
    // APRS-59.9: the page open stays on its packet as another comes in above it
    let (new, last) = (t.added() != was, t.len().saturating_sub(1));
    if let Some(l) = app.nav[..app.depth].iter_mut().find(|n| n.s == Screen::Traffic) {
        if new && l.sel > 0 {
            l.sel = (l.sel + 1).min(last);
            l.top = if l.top > 0 { (l.top + 1).min(last) } else { (l.sel + 1).saturating_sub(SHOWN as u16) };
        }
        app.part = true;
    }
    None
}

/// The packet the page is on.
pub(crate) fn at(app: &App) -> Option<Rec> {
    app.msgs.traffic.get(app.cur().sel)
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let n = app.msgs.traffic.len() as i32;
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) if n > 0 => {
            let l = &mut app.nav[app.depth - 1];
            l.sel = (l.sel as i32 + if k == Key::Up { -1 } else { 1 }).rem_euclid(n) as u16;
            l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
            app.part = true;
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        // APRS-59.7: the station, when the list has it (the one inside a gateway's packet first); else a message shows whole
        Ev::Short(Key::Menu) => {
            let Some(r) = at(app) else { return };
            let find = heard::find;
            let k = (r.kind == Kind::ThirdParty).then(|| find(app, r.to.as_bytes())).flatten().or_else(|| find(app, r.src.as_bytes()));
            if let Some(k) = k {
                heard::open(app, k as u16);
            } else {
                let mut b = Buf::<28>::from(b"not in the list any more");
                if !r.text.is_empty() {
                    b = Buf::from(r.text.as_bytes());
                }
                crate::msgs::say(app, r.src.as_bytes(), b.as_bytes());
            }
        }
        _ => {}
    }
}

/// APRS-59.6: what a row says: who sent it (and to whom), then what it was, how far off, and how often in a row; whether it is
/// an emergency.
fn row(app: &App, r: &Rec) -> (Buf<24>, Buf<48>, bool) {
    let (mut title, mut sub, mut alarm) = (Buf::<24>::from(r.src.as_bytes()), Buf::<48>::new(), false);
    if !r.to.is_empty() && r.kind != Kind::ThirdParty {
        title.push(b" > ");
        title.push(r.to.as_bytes());
    }
    if r.kind == Kind::Message {
        for t in [b"\"", r.text.as_bytes(), b"\""] {
            sub.push(t);
        }
    } else {
        sub.push(r.kind.name().as_bytes());
        let what = if r.kind == Kind::ThirdParty { r.to.as_bytes() } else { r.text.as_bytes() };
        if !what.is_empty() {
            sub.push(b" ");
            sub.push(what);
        }
    }
    if r.kind == Kind::Position {
        if let Some(s) = heard::find(app, r.src.as_bytes()).and_then(|i| heard::get(app, i)) {
            // APRS-5.3: a Mic-E station's status
            if let Some(p) = s.place().filter(|p| p.mic_e != 0) {
                let mut m = Buf::new();
                aprs::mic_e_name(p.mic_e, &mut m);
                sub.push(" \u{b7} ".as_bytes());
                sub.push(m.as_bytes());
                alarm = p.mic_e == aprs::MIC_E_EMERGENCY;
            }
            if let Some((m, deg)) = heard::off(app, &s) {
                sub.push(" \u{b7} ".as_bytes());
                sub.push(geo::dist_text(m, app.set.units).as_bytes());
                sub.push(b" ");
                sub.push(geo::compass_name(deg).as_bytes());
            }
        }
    }
    if r.count > 1 {
        let _ = uwrite!(sub, " \u{b7} x{}{}", r.count, if r.count == COUNT_MAX { "+" } else { "" });
    }
    (title, sub, alarm)
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let t = &app.msgs.traffic;
    t.set_now(app.msgs.s);
    let (nav, n) = (app.cur(), t.len() as usize);
    let mut l = Buf::<16>::new();
    let _ = uwrite!(l, "{} heard", n);
    header(lcd, l.as_bytes(), b"newest first");
    let cue = if n > SHOWN { w::Cue::new(LIST_Y, SHOWN as i32 * ROW, nav.top as u32, SHOWN as u32, n as u32) } else { w::Cue::default() };
    let mut y = LIST_Y;
    for i in nav.top..(nav.top + SHOWN as u16).min(n as u16) {
        let Some(r) = t.get(i) else { break };
        let ((title, sub, alarm), sel) = (row(app, &r), i == nav.sel);
        let (bg, fg, sc) = if sel { (BLUE, BLUE_FG, BLUE_FG) } else { (BG, TEXT, if alarm { RED } else { SUB }) };
        let mut a = Buf::<12>::new();
        age(&mut a, r.ago_s);
        canvas::banded(lcd, 0, y, W, ROW, bg, |b| {
            b.fill(0, y + ROW - 1, W, 1, LINE);
            let end = W - 8 - text4_width(a.as_bytes(), &BODY_B);
            b.text4_rows(end, y + 10, a.as_bytes(), &BODY_B, fg, bg, y, y + 13);
            b.text4_rows(8, y + 10, w::fit(title.as_bytes(), &BODY_B, end - 14), &BODY_B, fg, bg, y + 1, y + 13);
            b.text4_rows(8, y + 22, w::fit(sub.as_bytes(), &BODY, W - 22), &BODY, sc, bg, y + 13, y + ROW - 1);
            cue.draw(b);
        });
        y += ROW;
    }
    end2(lcd, y, if app.aprs_on() { b"Nothing heard yet" } else { b"APRS mode is off: MENU 0 5 3" });
}
