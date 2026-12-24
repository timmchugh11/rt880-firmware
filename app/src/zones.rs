//! A zone's settings (Ferrite's zone editor, A12; hold MENU on it in the zones list): its name, and how a scan of it
//! resumes and which of its channels it checks first. ▲▼ move, SIDE2 + ▲▼ (the knob) or MENU change a value at once,
//! # resets it; saved as the channel editor saves. Ferrite's rows that the RT-880 has no use for are grey. And the
//! question before a zone or a channel is deleted (its confirm screen, MENU-23).
use crate::draw::*;
use crate::helptext::{at, At};
use crate::keys::{Ev, Key};
use crate::store::{trim, ZONE_CAP, ZONE_CFG};
use crate::{App, Screen};
use ferrite_app::data::ZoneCfg;
use ferrite_ui::assets::UI_12B;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

pub(crate) const ROWS_N: usize = 8;
/// The rows' names and what each is for; only where the words are is in the image (helptext.rs).
pub(crate) const ROW: [(&str, &str); ROWS_N] = [
    ("Name", "Up to 16 characters"),
    ("Scan all", "The RT-880 scans one zone at a time."),
    ("Shown on home", "The RT-880 has no keys for the zones on home."),
    ("Sort by distance", "The RT-880 has no GPS."),
    ("Resume", "After a hit; the radio's rule unless set"),
    ("Dwell", "Wait before resuming"),
    ("Priority 1", "Checked during scans"),
    ("Priority 2", "Checked during scans"),
];

static ROWS: [(&str, At); ROWS_N] = {
    let (mut r, mut i) = ([("", at(false, "")); ROWS_N], 0);
    while i < ROWS_N {
        r[i] = (ROW[i].0, at(false, ROW[i].1));
        i += 1;
    }
    r
};

/// The rows this radio has no use for (Console can set them).
pub(crate) fn grey(i: usize) -> bool {
    (1..=3).contains(&i)
}

/// Zone `z`'s settings, changed here and not saved yet or as stored.
fn cfg(app: &App, z: u8) -> ZoneCfg {
    app.ched.zone.filter(|w| w.0 == z).map_or_else(|| app.store.zone_cfg(z as u16), |w| w.1)
}

/// Row `i`: its label and value.
pub(crate) fn row_text(app: &App, z: u8, i: usize) -> (&'static str, Buf<16>) {
    let c = cfg(app, z);
    let on = |v: bool| Buf::from(if v { b"On" as &[u8] } else { b"Off" });
    let mut b = Buf::new();
    match i {
        0 => b = crate::chans::zone_name(app, z as u16),
        1 => b = on(c.scan_all),
        2 => b = on(c.shown),
        3 => b = on(c.by_distance),
        4 => match c.resume {
            0 => b.push(b"Radio's"),
            11 => b.push(b"Carrier drop"),
            12 => b.push(b"Stop on hit"),
            s => {
                let _ = uwrite!(b, "After {} s", s);
            }
        },
        5 if c.dwell == 255 => b.push(b"Radio's"),
        5 => {
            let _ = uwrite!(b, "{} s", c.dwell);
        }
        // the channel's name, or its number when it has none
        _ => match c.pri[i & 1].and_then(|n| app.store.get(n)) {
            Some(c) if c.name[0] != 0 => b.push(trim(&c.name)),
            Some(c) => {
                let _ = uwrite!(b, "CH {}", c.num + 1);
            }
            None => b.push(b"None"),
        },
    }
    (ROWS[i].0, b)
}

/// A setting a step that way, or (0) back to its default.
fn step(app: &mut App, z: u8, i: usize, d: i32) {
    let mut c = cfg(app, z);
    match i {
        4 if d == 0 => c.resume = ZONE_CFG.resume,
        4 => c.resume = (c.resume as i32 + d).rem_euclid(13) as u8,
        5 if d == 0 => c.dwell = ZONE_CFG.dwell,
        // the radio's (255), then 0 to 5 s
        5 => c.dwell = ((c.dwell.wrapping_add(1).min(6) as i32 + d).rem_euclid(7) as u8).wrapping_sub(1),
        6 | 7 => {
            // none, then the zone's channels in order
            let p = &mut c.pri[i & 1];
            let at = p.and_then(|n| app.store.place_of(z as u16, n)).map_or(0, |k| k as i32 + 1);
            let k = (at + d).rem_euclid(app.store.zone_len(z as u16) as i32 + 1);
            *p = if d == 0 || k == 0 { None } else { app.store.zone_nums(z as u16).nth(k as usize - 1) };
        }
        _ => return,
    }
    (app.ched.zone, app.ched.at) = (Some((z, c)), app.now);
    app.part = true;
}

/// What the editor holds unsaved, saved (the channel editor's flush).
pub(crate) fn flush(app: &mut App) {
    if let Some((z, c)) = app.ched.zone.take().filter(|w| (w.0 as u16) < app.store.zones()) {
        put(app, z as u16, trim(&app.store.zone_name(z as u16)), c);
    }
}

/// Zone `z` stored, or why not.
fn put(app: &mut App, z: u16, name: &[u8], c: ZoneCfg) -> bool {
    let r = app.store.put_zone(z, name, c);
    if let Err(e) = r {
        app.note("Not saved", e);
    }
    app.part = true;
    r.is_ok()
}

/// The name typed.
pub(crate) fn rename(app: &mut App, z: u8, name: &[u8]) {
    if name.is_empty() {
        return app.note("Not saved", "1 to 16 characters");
    }
    put(app, z as u16, name, cfg(app, z));
}

/// # in the list: a new zone after the last.
pub(crate) fn new(app: &mut App) {
    let z = app.store.zones();
    let mut b = Buf::<16>::new();
    if z as usize >= ZONE_CAP {
        let _ = uwrite!(b, "{} zones at most", ZONE_CAP);
        return app.note_buf("No room", b.as_bytes());
    }
    let _ = uwrite!(b, "Zone {}", z + 1);
    if put(app, z, b.as_bytes(), ZONE_CFG) {
        app.set_sel(z as usize);
        app.note_buf("New zone", b.as_bytes());
    }
}

pub(crate) fn key(app: &mut App, z: u8, ev: Ev) {
    if z as u16 >= app.store.zones() {
        return app.home(); // deleted from Console
    }
    let i = app.cur().sel as usize;
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let up = k == Key::Up;
            if app.side_down[1] {
                app.side_used[1] = true;
                step(app, z, i, if up { 1 } else { -1 });
            } else {
                app.move_sel(ROWS_N, if up { -1 } else { 1 });
                app.hints_dirty = true;
            }
        }
        Ev::Short(Key::Menu) if i == 0 => {
            let n = app.store.zone_name(z as u16);
            crate::text::open(app, crate::text::TextFor::ZoneName(z), trim(&n));
        }
        Ev::Short(Key::Menu) => step(app, z, i, 1),
        Ev::Short(Key::Hash) => step(app, z, i, 0),
        Ev::Short(Key::Exit | Key::Slot) | Ev::Long(Key::Exit) => {
            crate::chedit::flush(app);
            if matches!(ev, Ev::Short(_)) { app.back() } else { app.home() }
        }
        _ => {}
    }
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, z: u8, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let sel = app.cur().sel as usize;
    let mut r = Buf::<16>::new();
    let _ = uwrite!(r, "{} channels", app.store.zone_len(z as u16));
    header(lcd, crate::chans::zone_name(app, z as u16).as_bytes(), r.as_bytes());
    for i in 0..ROWS_N {
        let (l, v) = row_text(app, z, i);
        row(lcd, i, None, l.as_bytes(), v.as_bytes(), i == sel, grey(i), cue(0, ROWS_N));
    }
    help_at(lcd, ROWS[sel % ROWS_N].1, b"MENU 0 2 1");
}

/// What is asked about before it is deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Ask {
    Channel(u16),
    Zone(u8),
    Log,
}

pub(crate) fn ask(app: &mut App, a: Ask) {
    crate::chedit::flush(app); // nothing left to be saved into it afterwards
    app.ask = a;
    app.go(Screen::Confirm);
}

/// The question, what it is about, and what stays.
pub(crate) fn words(app: &App) -> (&'static str, Buf<32>, &'static str) {
    let mut b = Buf::new();
    match app.ask {
        Ask::Channel(n) => {
            let _ = uwrite!(b, "CH {}", n + 1);
            if let Some(c) = app.store.get(n) {
                b.push(" · ".as_bytes());
                b.push(trim(&c.name));
            }
            ("Delete this channel?", b, "Every other channel, and the zone it was in.")
        }
        Ask::Zone(z) => {
            b.push(crate::chans::zone_name(app, z as u16).as_bytes());
            let _ = uwrite!(b, " · {} channels", app.store.zone_len(z as u16));
            ("Delete this zone?", b, "Its channels: they move to no zone and stay in All.")
        }
        Ask::Log => {
            let _ = uwrite!(b, "All {} events", app.store.events_top().1);
            ("Clear the log?", b, "Channels, zones and settings.")
        }
    }
}

pub(crate) fn confirm_key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Short(Key::Menu) => {
            let mut b = Buf::<16>::new();
            let r = match app.ask {
                Ask::Channel(n) => {
                    let _ = uwrite!(b, "CH {}", n + 1);
                    let r = app.store.delete(n);
                    crate::chans::follow(app, n);
                    r
                }
                Ask::Zone(z) => {
                    b = crate::chans::zone_name(app, z as u16);
                    app.store.delete_zone(z as u16)
                }
                Ask::Log => {
                    b.push(b"all events");
                    app.clear_events()
                }
            };
            app.back();
            crate::chans::settle(app);
            match r {
                // an earlier zone than the last stays, empty: the others keep their numbers
                Ok(()) if matches!(app.ask, Ask::Zone(z) if (z as u16) < app.store.zones()) => app.note_buf("Emptied", b.as_bytes()),
                Ok(()) => app.note_buf("Deleted", b.as_bytes()),
                Err(e) => app.note("Not deleted", e),
            }
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

pub(crate) fn confirm_draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let (title, what, kept) = words(app);
    w::field(lcd, 12, 216, 36, 54, 50, title.as_bytes(), &w::st(&UI_12B, AMBER, BG, Align::Left));
    lcd.fill_r(8, 64, 224, 30, 2, SURFACE);
    w::field(lcd, 16, 208, 70, 88, 84, what.as_bytes(), &w::st(&UI_12B, TEXT, SURFACE, Align::Left));
    w::field(lcd, 12, 216, 104, 121, 117, b"Kept", &w::st(&UI_12B, SUB, BG, Align::Left));
    w::help_box(lcd, 124, HELP_H, kept.as_bytes(), b"");
}
