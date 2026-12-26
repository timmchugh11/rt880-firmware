//! The DTMF dialer (Ferrite's A14, MENU 0 8 5 1): type, then MENU sends on the active slot (the BK4819 makes the
//! tones); hold MENU keeps the digits as a memory. And the memories (A15, MENU 0 8 5 2): 16 of up to 16 symbols, each
//! with a name; MENU or its digit opens one in the dialer, to send or change it, # names it, * clears it.
use crate::draw::*;
use crate::helptext::{self, words};
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Screen};
use ferrite_app::data::{Dtmf, DTMF_MEMS};
use ferrite_app::persist::Sink;
use ferrite_core::link::Status;
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// The dialer isn't a memory's: a plain dial.
pub(crate) const PLAIN: u8 = 0xFF;

/// A memory's record, as the link (LINK-56) and the store have it: how many symbols, the symbols as text, the name.
pub(crate) fn save(digits: &[u8], name: &[u8], s: &mut dyn Sink) {
    s.put(&[digits.len() as u8]);
    s.put(digits);
    s.put(name);
}

/// One read: its symbols (capitals) and its name, or the refusal and its reason.
pub(crate) fn parse(rec: &[u8]) -> Result<(Buf<16>, Buf<10>), (Status, &'static str)> {
    let Some((&n, rest)) = rec.split_first() else { return Err((Status::BadArg, "")) };
    let Some((sym, name)) = rest.split_at_checked(n as usize) else { return Err((Status::BadArg, "")) };
    let Some(d) = Dtmf::parse(sym).filter(|d| d.len > 0) else { return Err((Status::Invalid, "symbols: 1 to 16 of 0-9 A-D * #")) };
    let nm = crate::store::trim(name);
    if name.len() > 10 || !nm.iter().all(|c| (0x20..0x7F).contains(c)) {
        return Err((Status::Invalid, "name: up to 10 printable characters"));
    }
    let mut t = Buf::new();
    d.text(&mut t);
    Ok((t, Buf::from(nm)))
}

/// The dialer: empty, or on a memory.
pub(crate) fn open(app: &mut App, mem: u8) {
    app.dtmf = app.store.dtmf(mem).map_or(Buf::new(), |m| m.0);
    app.dtmf_mem = mem;
    app.go(Screen::Dtmf);
}

/// Memory `i` stored, or why not.
fn put(app: &mut App, i: u8, digits: &[u8], name: &[u8]) -> bool {
    let r = app.store.put_dtmf(i, digits, name);
    if let Err(e) = r {
        app.note("Not saved", e);
    }
    app.part = true;
    r.is_ok()
}

/// Hold MENU: the digits into the memory the dialer is on, or the first empty one.
fn keep(app: &mut App) {
    let d = app.dtmf;
    if d.is_empty() {
        return app.note("DTMF", "type digits first");
    }
    let at = if app.dtmf_mem != PLAIN { Some(app.dtmf_mem) } else { (0..DTMF_MEMS).find(|&i| app.store.dtmf(i).is_none()) };
    let Some(i) = at else { return app.note("DTMF memories", "all 16 are used") };
    let name = app.store.dtmf(i).map_or(Buf::new(), |m| m.1);
    if put(app, i, d.as_bytes(), name.as_bytes()) {
        let mut b = Buf::<16>::new();
        let _ = ufmt::uwrite!(b, "memory {}", i + 1);
        app.note_buf("DTMF saved", b.as_bytes());
    }
}

/// The name typed.
pub(crate) fn rename(app: &mut App, i: u8, name: &[u8]) {
    if let Some((d, _)) = app.store.dtmf(i) {
        put(app, i, d.as_bytes(), name);
    }
}

#[inline(never)]
pub(crate) fn list_key(app: &mut App, ev: Ev) {
    let i = app.cur().sel as u8;
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(DTMF_MEMS as usize, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(DTMF_MEMS as usize, 1),
        // DTMF-14: a digit opens its memory as MENU does, 0 the 10th
        Ev::Short(Key::Digit(d)) => {
            let i = if d == 0 { 9 } else { d - 1 };
            app.set_sel(i as usize);
            open(app, i);
        }
        Ev::Short(Key::Menu) => open(app, i),
        Ev::Short(Key::Star) if app.store.dtmf(i).is_some() => {
            if put(app, i, b"", b"") {
                app.note("DTMF memory", "cleared");
            }
        }
        Ev::Short(Key::Hash) => match app.store.dtmf(i) {
            Some((_, name)) => crate::text::open(app, crate::text::TextFor::DtmfName(i), name.as_bytes()),
            None => app.note("Empty memory", "type digits first"),
        },
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// Memory `i`'s row: "3 Link on", its digits.
pub(crate) fn row_text(app: &App, i: u8) -> (Buf<16>, Buf<16>) {
    let mut l = Buf::new();
    let _ = ufmt::uwrite!(l, "{} ", i + 1);
    match app.store.dtmf(i) {
        Some((d, name)) => {
            l.push(name.as_bytes());
            (l, d)
        }
        None => (l, Buf::from(b"-")),
    }
}

#[inline(never)]
pub(crate) fn list_draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let used = (0..DTMF_MEMS).filter(|&i| app.store.dtmf(i).is_some()).count();
    let mut r = Buf::<16>::new();
    let _ = ufmt::uwrite!(r, "{} of {}", used, DTMF_MEMS);
    header(lcd, b"DTMF memories", r.as_bytes());
    let top = nav.top as usize;
    for vi in 0..ROWS {
        let i = top + vi;
        let (l, v) = row_text(app, i as u8);
        row(lcd, vi, None, l.as_bytes(), v.as_bytes(), i == nav.sel as usize, false, cue(top, DTMF_MEMS as usize));
    }
    help_at(lcd, words::MEMORIES, b"MENU 0 8 5 2");
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Long(Key::Menu) => keep(app),
        Ev::Short(Key::Digit(d)) => add(app, b'0' + d),
        Ev::Long(Key::Digit(d)) if (1..=4).contains(&d) => add(app, b'A' + d - 1),
        Ev::Short(Key::Star) => add(app, b'*'),
        Ev::Short(Key::Hash) => add(app, b'#'),
        Ev::Short(Key::Menu) => send(app),
        Ev::Short(Key::Exit) => {
            if app.dtmf.is_empty() {
                app.back();
            } else {
                let mut t = [0u8; 16];
                let n = app.dtmf.len();
                t[..n].copy_from_slice(app.dtmf.as_bytes());
                app.dtmf.set(&t[..n - 1]);
                app.part = true;
            }
        }
        Ev::Long(Key::Exit) => app.back(),
        _ => {}
    }
}

fn add(app: &mut App, c: u8) {
    if app.dtmf.len() < 16 {
        app.dtmf.push(&[c]);
        app.part = true;
    }
}

fn send(app: &mut App) {
    if app.dtmf.is_empty() {
        return app.note("DTMF", "type digits first");
    }
    if app.from_cable {
        return app.note("Not from Console", "MENU on the radio sends");
    }
    // v0.46: a scan ends first, as at PTT: the checks and the key-up are both for where the slot lands
    if app.scan.on {
        crate::scan::stop(app);
    }
    // v0.38: Ferrite's checks at PTT first (the band, the mode, busy lock, the battery); TX-3: no DTMF on an
    // emergency frequency
    if ferrite_core::txplan::emergency(crate::tx::tx_freq(&app.slots[app.active as usize])) {
        return app.note("No DTMF", "emergency frequency");
    }
    if let Some((head, body)) = crate::tx::refusal(app) {
        return app.note_buf(head, body.as_bytes());
    }
    let d = app.dtmf;
    app.push(Cmd::Dtmf(d));
    // v0.39: "Sent" (or why not) once the radio side says (Live::dtmf_seq)
    app.note_buf("Sending", d.as_bytes());
}

/// "Dialer", or "Memory 3 Link on".
pub(crate) fn head(app: &App) -> Buf<24> {
    let mut b = Buf::new();
    if app.dtmf_mem == PLAIN {
        b.push(b"Dialer");
    } else {
        b.push(b"Memory ");
        b.push(row_text(app, app.dtmf_mem).0.as_bytes());
    }
    b
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let mut cnt = Buf::<8>::new();
    let _ = ufmt::uwrite!(cnt, "{}/16", app.dtmf.len());
    header(lcd, head(app).as_bytes(), cnt.as_bytes());
    let digits = app.dtmf;
    canvas::banded(lcd, 8, 60, 224, 56, BG, |b| {
        b.frame_r(8, 60, 224, 56, 3, LINE);
        if digits.is_empty() {
            b.text4_aligned(W / 2, 93, Align::Center, b"type the digits", &BODY, DIM, BG);
        } else {
            b.text4_aligned(W / 2, 95, Align::Center, digits.as_bytes(), &TITLE, FREQ, BG);
        }
    });
    if d == Draw::Full {
        let a = app.active;
        let f3 = w::freq3(app.slots[a as usize].tx_f());
        let mut l = Buf::<32>::new();
        l.push(b"Sends on slot ");
        l.push(&[b'A' + a]);
        l.push(" · ".as_bytes());
        l.push(f3.as_bytes());
        canvas::banded(lcd, 0, 128, W, 18, BG, |b| {
            b.text4(8, 141, l.as_bytes(), &BODY, SUB, BG);
        });
        w::help_box(lcd, w::HINT_Y - 52, 48, helptext::read(words::DIALER, &mut [0; helptext::MAX]), b"MENU 0 8 5 1");
    }
}
