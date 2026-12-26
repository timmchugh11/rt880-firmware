//! MENU 0 6 9, Fixed position (Ferrite's screens/posentry.rs; A8, GPS-3): where the radio is, typed in 0 6 3's format. Rows:
//! latitude, longitude, altitude, the grid square, and From GPS. Digits fill the row's template from the left; * the other
//! sign (N/S, E/W, +/-); UP and DOWN keep the row and move; MENU keeps it and leaves; # clears the position (none); EXIT
//! deletes a digit, or leaves with none typed. A typed row is checked before it is kept. On the grid square MENU types one
//! (GPS-21): the position is its centre. It is Ferrite's record's own fields, so Console's Settings page has the same, and
//! everything reads it through [`App::place`]. Stored once, as the page closes.
use crate::draw::*;
use crate::geo::{grid, grid_pos};
use crate::keys::{Ev, Key};
use crate::labels::{word, Label};
use crate::place::From;
use crate::text::TextFor;
use crate::{helptext, labels, App, Item, Screen};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const LAST: u8 = 4;
const GRID: u8 = 3;
/// The rows' names.
pub(crate) const NAMES: [&str; 5] = ["Latitude", "Longitude", "Altitude", "Grid square", "From GPS"];
static NAME: [Label; 5] = [word(NAMES[0]), word(NAMES[1]), word(NAMES[2]), word(NAMES[3]), word(NAMES[4])];

#[derive(Clone, Copy)]
pub(crate) struct PosEntry {
    row: u8,
    /// The digits typed on that row as one number, and how many (0: the row shows its saved value).
    v: u32,
    n: u8,
    /// * pressed while typing: the typed value's sign is the other one, so a first position can be south or west.
    neg: bool,
}

impl PosEntry {
    pub(crate) const NEW: Self = PosEntry { row: 0, v: 0, n: 0, neg: false };
    pub(crate) fn row(&self) -> u8 {
        self.row
    }
}

pub(crate) fn open(app: &mut App) {
    app.pos = PosEntry::NEW;
    app.go(Screen::PosEntry);
}

/// 0 6 3 as a template: 0 decimal, 1 degrees and minutes (the grid square types so too), 2 with seconds.
fn fmt(app: &App) -> u8 {
    match app.set.coord_fmt {
        f @ (0 | 2) => f,
        _ => 1,
    }
}

/// How many digits a row takes: a coordinate's degrees (2, 3), then five in each format; the altitude's five.
fn digits(row: u8) -> u8 {
    match row {
        0 | 1 => 7 + row,
        2 => 5,
        _ => 0,
    }
}

/// A coordinate's digits, all of them, as degrees x 1e7, if each part is in range. Rounded up: [`unparse`] cuts, and what
/// was typed is what it shows (Ferrite's cuts both ways: 25.291' typed shows as 25.290').
fn parse(f: u8, v: u32, max: u32) -> Option<u32> {
    const M: u32 = 100_000;
    let (deg, rest) = (v / M, v % M);
    let part = match f {
        0 => rest * 100,
        // minutes in thousandths
        1 if rest < 60_000 => (rest as u64 * 10_000_000).div_ceil(60_000) as u32,
        // minutes, then tenths of a second
        2 if rest / 1000 < 60 && rest % 1000 < 600 => ((rest / 1000 * 600 + rest % 1000) as u64 * 10_000_000).div_ceil(36_000) as u32,
        _ => return None,
    };
    (deg < max || deg == max && part == 0).then(|| deg * 10_000_000 + part)
}

/// Degrees x 1e7 as the template's digits.
fn unparse(f: u8, a: u32) -> u32 {
    let (deg, rest) = (a / 10_000_000, a % 10_000_000);
    deg * 100_000
        + match f {
            0 => rest / 100,
            1 => (rest as u64 * 60_000 / 10_000_000) as u32,
            _ => {
                let t = (rest as u64 * 36_000 / 10_000_000) as u32;
                t / 600 * 1000 + t % 600
            }
        }
}

/// The template with the first `n` digits of `v` (which has all of them), the rest as '_'.
fn fill(b: &mut Buf<24>, f: u8, row: u8, v: u32, n: u8) {
    let total = digits(row);
    // what stands before a digit: after the degrees, then in each format's own places
    let deg = 2 + row;
    for k in 0..total {
        b.push(match (k.wrapping_sub(deg), f) {
            (0, 0) => b".",
            (0, _) => "°".as_bytes(),
            (2, 1) => b".",
            (2, 2) => b"'",
            (4, 2) => b".",
            _ => b"",
        });
        b.push(&[if k < n { b'0' + (v / 10u32.pow((total - 1 - k) as u32) % 10) as u8 } else { b'_' }]);
    }
    b.push(["°", "'", "\""][f as usize].as_bytes());
}

/// The row as shown: what is typed so far, else its value, else a dash.
fn row_text(app: &App, row: u8) -> Buf<24> {
    let (s, set, mut b) = (app.pos, &app.set, Buf::new());
    let typing = s.row == row && s.n > 0;
    if row == LAST {
        b.push(if matches!(app.place(), Some((_, From::Gps(_)))) { b"Fix" } else { b"No fix" });
    } else if !typing && !set.fixed_on {
        b.push(b"-");
    } else if row == GRID {
        b.push(&grid(set.fixed));
    } else if row == 2 {
        let _ = if typing { uwrite!(b, "{}{} m", if (set.fixed_alt < 0) != s.neg { "-" } else { "" }, s.v) } else { uwrite!(b, "{} m", set.fixed_alt) };
    } else {
        let f = fmt(app);
        let v = if row == 0 { set.fixed.lat } else { set.fixed.lon };
        if typing {
            fill(&mut b, f, row, s.v * 10u32.pow((digits(row) - s.n) as u32), s.n);
        } else {
            fill(&mut b, f, row, unparse(f, v.unsigned_abs()), 9);
        }
        let neg = (v < 0) != (typing && s.neg);
        b.push([[b" N", b" S"], [b" E", b" W"]][row as usize][neg as usize]);
    }
    b
}

/// The typed row kept, if it is whole and in range; false, and said, if not.
fn keep(app: &mut App) -> bool {
    let s = app.pos;
    if s.n == 0 {
        return true;
    }
    let f = fmt(app);
    let set = &mut app.set;
    if s.row == 2 {
        let v = s.v.min(i16::MAX as u32) as i16;
        set.fixed_alt = if (set.fixed_alt < 0) != s.neg { -v } else { v };
    } else {
        let max = if s.row == 0 { 90 } else { 180 };
        let a = if s.n == digits(s.row) { parse(f, s.v, max).ok_or("out of range") } else { Err("type every digit") };
        match a {
            Ok(a) => {
                let v = if s.row == 0 { &mut set.fixed.lat } else { &mut set.fixed.lon };
                *v = if (*v < 0) != s.neg { -(a as i32) } else { a as i32 };
            }
            Err(why) => {
                app.note(NAME[s.row as usize].get(), why);
                return false;
            }
        }
    }
    app.set.fixed_on = true;
    app.dirty = true;
    true
}

fn say_kept(app: &mut App) {
    if app.set.fixed_on {
        let g = grid(app.set.fixed);
        app.note_buf("Fixed position", &g);
    }
}

/// GPS-21: a grid square typed: its centre. One that isn't stays to be put right.
pub(crate) fn typed_grid(app: &mut App) {
    match grid_pos(app.text.as_bytes()) {
        Some(p) => {
            (app.set.fixed, app.set.fixed_on, app.dirty) = (p, true, true);
            app.back();
            say_kept(app);
        }
        None => app.note("Grid square", "like FN31 or FN31PR"),
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let mut s = app.pos;
    match ev {
        Ev::Short(Key::Digit(d)) if s.n < digits(s.row) => (s.v, s.n) = (s.v * 10 + d as u32, s.n + 1),
        Ev::Short(Key::Star) if s.row < GRID && s.n > 0 => s.neg = !s.neg,
        Ev::Short(Key::Star) if s.row < GRID => {
            let set = &mut app.set;
            match s.row {
                0 => set.fixed.lat = -set.fixed.lat,
                1 => set.fixed.lon = -set.fixed.lon,
                _ => set.fixed_alt = -set.fixed_alt,
            }
            app.dirty = true;
        }
        Ev::Down(Key::Up | Key::Down) | Ev::Repeat(Key::Up | Key::Down) => {
            if !keep(app) {
                return;
            }
            let d = if ev.key() == Key::Up { LAST } else { 1 };
            s = PosEntry { row: (s.row + d) % (LAST + 1), ..PosEntry::NEW };
        }
        Ev::Short(Key::Menu) if s.row == GRID => {
            let g = Buf::<6>::from(&grid(app.set.fixed));
            return crate::text::open(app, TextFor::Grid, if app.set.fixed_on { g.as_bytes() } else { b"" });
        }
        // GPS-35: a receiver's fix becomes the fixed position
        Ev::Short(Key::Menu) if s.row == LAST => match app.place() {
            Some((p, From::Gps(_))) => (app.set.fixed, app.set.fixed_on, app.dirty) = (p, true, true),
            _ => return app.note("No GPS fix", "no GPS here"),
        },
        Ev::Short(Key::Menu) => {
            if keep(app) {
                app.back();
                say_kept(app);
            }
            return;
        }
        Ev::Short(Key::Hash) if s.row < LAST => {
            (app.set.fixed_on, app.dirty) = (false, true);
            s.n = 0;
            app.note("Fixed position", "none");
        }
        Ev::Short(Key::Exit) if s.n > 0 => (s.v, s.n) = (s.v / 10, s.n - 1),
        Ev::Short(Key::Exit) => return app.back(),
        Ev::Long(Key::Exit) => return app.home(),
        _ => return,
    }
    if s.n == 0 {
        (s.v, s.neg) = (0, false);
    }
    app.pos = s;
    app.part = true;
    app.hints_dirty = true;
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if d == Draw::Full {
        header(lcd, b"Fixed position", labels::choice(Item::CoordFmt, app.set.coord_fmt).as_bytes());
        clear_rows(lcd, NAMES.len());
    }
    for (i, n) in NAME.iter().enumerate() {
        let v = row_text(app, i as u8);
        row(lcd, i, None, n.get().as_bytes(), v.as_bytes(), i as u8 == app.pos.row, i as u8 == LAST, w::Cue::default());
    }
    help_at(lcd, helptext::words::POS[app.pos.row.saturating_sub(2) as usize], b"MENU 0 6 9");
}
