//! A packet heard, for the list of the stations ([`crate::heard`]): who sent it, and what it says of them. On a page of its own
//! (App::job), with the reader of the reports.
use crate::aprs::{call_of, Call};
use crate::heard::{count, find, get, Station, NEWER, SHOWN, STATIONS};
use crate::report::{self, Text};
use crate::{App, Screen};
use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame, Tnc2};
use ferrite_ui::text::Buf;

/// A packet that isn't our own: the station it is from, and the one inside when a gateway passed it on (APRS-58.1).
#[inline(never)]
pub(crate) fn hear(app: &mut App, frame: &[u8], _: &mut [u8]) -> Option<usize> {
    let f = Frame::parse(frame)?;
    let call = call_of(&f.src);
    let via = f.digis().iter().rev().find(|d| d.repeated).map_or(Buf::new(), call_of);
    note(app, &call, &via, f.dest.call(), f.info);
    if let Some(t) = f.info.strip_prefix(b"}").and_then(Tnc2::split) {
        if let Some(from) = Address::from_text(t.src) {
            note(app, &call_of(&from), &call, t.dest, t.info);
        }
    }
    None
}

/// `call` to the front, with what the packet says of it; what it doesn't say stays as it was.
#[inline(never)]
fn note(app: &mut App, call: &Call, via: &Call, dest: &[u8], info: &[u8]) {
    let (was, ram) = (find(app, call.as_bytes()), app.msgs.heard.list().len());
    // the pages open (the list, a station's over it or from elsewhere), and their stations
    let on = app.nav.map(|n| Some(n).filter(|n| matches!(n.s, Screen::Heard | Screen::Station)).and_then(|n| get(app, n.sel as usize)).map(|s| s.call));
    let mut s = was.and_then(|i| get(app, i)).unwrap_or(Station { call: *call, ..Station::NONE });
    if was.is_some_and(|i| i >= ram) {
        app.keep.live &= !(1 << (s.kept - 1)); // (back out of the flash)
    }
    (s.at, s.times, s.via, s.kept) = (app.msgs.s, s.times.saturating_add(1), *via, s.kept | NEWER);
    let mut text = Text::new();
    if let Some(p) = report::read(dest, info, &mut text) {
        (s.placed, s.place) = (true, p);
    }
    if !text.is_empty() {
        s.comment = text;
    }
    let h = &mut app.msgs.heard;
    let k = was.filter(|&i| i < ram).unwrap_or_else(|| {
        // the last here makes room: it is in the flash, as it was when that was written
        if ram == STATIONS {
            app.keep.live |= (h.list[ram - 1].kept & !NEWER).checked_sub(1).map_or(0, |r| 1 << r);
        }
        h.n = (ram + 1).min(STATIONS) as u8;
        h.n as usize - 1
    });
    h.list.copy_within(..k, 1);
    h.list[0] = s;
    app.keep.changed(app.msgs.s);
    // APRS-3.1: it stays on its station (on the last one, when its own has gone from the end); at the list's top it stays
    // there while the station is on it
    app.part |= matches!(app.cur().s, Screen::Heard | Screen::Station);
    for (i, on) in on.iter().enumerate() {
        let Some(on) = on else { continue };
        let to = find(app, on.as_bytes()).unwrap_or(count(app) - 1) as u16;
        let l = &mut app.nav[i];
        if l.top > 0 || to as usize >= SHOWN {
            l.top = (l.top + to).saturating_sub(l.sel).clamp((to + 1).saturating_sub(SHOWN as u16), to);
        }
        l.sel = to;
    }
}
