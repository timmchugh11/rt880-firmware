//! The crossband repeater's start page (MENU 0 3 4; Ferrite's screens/xb.rs and its manual's chapter 19): each side's slot, the
//! settings in Ferrite's grid, its checks before a start. Its settings are Ferrite's own record's (`XbCfg`), so Console has
//! them too. What runs once # has started it: xbrun.rs.
//!
//! **It doesn't start on the radio:** `XB_TX_ENABLED` is false, the page says so and # says it again. On this radio one chip
//! receives and the other sends (docs/CROSSBAND.md), so a side is on 2 m and the other on 70 cm.
use crate::digits::DIG_26;
use crate::draw::*;
use crate::forms::grid_cell;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::xbrun::Run;
use crate::{tx, App, Screen};
use ferrite_app::screens::parts;
use ferrite_app::slot::band_name;
use ferrite_core::msg::XbCfg;
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Whether a repeater can run in this build at all: anywhere but on the radio, whose image has none of it while
/// `XB_TX_ENABLED` is false.
pub(crate) const BUILT: bool = XB_TX_ENABLED || cfg!(not(target_os = "none"));

pub struct Xb {
    /// The simulator's and the tests' second chip: nothing is on the air there.
    #[cfg(not(target_os = "none"))]
    pub fake: bool,
    /// The repeater while it runs. (No room for one where none can.)
    pub run: [Option<Run>; BUILT as usize],
}

impl Xb {
    pub const fn new() -> Self {
        Xb {
            #[cfg(not(target_os = "none"))]
            fake: false,
            run: [const { None }; BUILT as usize],
        }
    }

    /// It may start.
    fn allowed(&self) -> bool {
        #[cfg(not(target_os = "none"))]
        if self.fake {
            return true;
        }
        XB_TX_ENABLED
    }
}

/// Why it doesn't start here.
pub(crate) const NOT_TRIED: &str = "Not tried on this radio yet";
/// Ferrite's times (10 s units), to the radio side's own limit; its hang times (0.1 s).
const TIMEOUTS: [u8; 4] = [3, 6, 12, 18];
const HANGS: [u8; 7] = [0, 5, 10, 15, 20, 25, 30];
const GRID: [&str; 6] = ["Power", "Timeout", "Hang", "Tone gate", "ID", "Speaker"];
/// The page's cells: the two sides, the grid's six, the direction.
const DIR: u16 = 8;

/// The settings, as this radio can have them.
pub(crate) fn cfg(app: &App) -> XbCfg {
    let mut c = app.set.xb;
    if c.side1 == c.side2 || c.side1.max(c.side2) as usize >= SLOTS {
        (c.side1, c.side2) = (0, 1);
    }
    c.power = c.power.min(1);
    c.timeout_10s = c.timeout_10s.clamp(TIMEOUTS[0], TIMEOUTS[TIMEOUTS.len() - 1]);
    c.hang_ds = c.hang_ds.min(30);
    c
}

/// Side `i`'s slot as it is received.
pub(crate) fn side(app: &App, c: &XbCfg, i: u8) -> Slot {
    app.slots[[c.side1, c.side2][i as usize & 1] as usize % SLOTS].air()
}

/// And as it is sent on: simplex both ways (XB-18), one way with its own shift or split (XB-21).
pub(crate) fn sent(app: &App, c: &XbCfg, i: u8) -> Slot {
    let s = side(app, c, i);
    if c.one_way() { s } else { Slot { offset: 0, split: false, ..s } }
}

/// 1 on 2 m, 2 on 70 cm: where the antenna's filters let one band receive while the other sends. 0 elsewhere.
fn band_at(f: Freq10) -> u8 {
    match f {
        13_600_000..=17_400_000 => 1,
        40_000_000..=48_000_000 => 2,
        _ => 0,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Ok,
    Warn,
    Fail,
}

/// A line of the checks.
type Line = (Check, Buf<40>);
const NONE: Line = (Check::Ok, Buf::new());

#[inline(never)]
fn say(l: &mut Line, k: Check, a: &str, b: &[u8]) {
    l.0 = k;
    l.1.push(a.as_bytes());
    l.1.push(b);
}

/// XB-2's checks, in Ferrite's order and words where they fit this radio.
fn checks(app: &App) -> [Line; 4] {
    let mut out = [NONE; 4];
    let c = cfg(app);
    let f = [side(app, &c, 0), side(app, &c, 1)];
    let ids = [c.side1, c.side2];
    // where BK-A receives and BK-B sends: a side on each band, what goes out there on the band it is received on
    let bands = [f[0].f, sent(app, &c, 0).tx_f(), f[1].f, sent(app, &c, 1).tx_f()].map(band_at);
    // (a side may be the slot one of them has)
    let no = if let Some(by) = app.holder() {
        if by == crate::msgs::Holder::Aprs { "APRS mode is on" } else { "Pager mode is on" }
    } else if app.antenna() {
        "Antenna is on A2"
    } else if app.off & (1 << c.side1 | 1 << c.side2) != 0 {
        "A side's slot is off"
    } else if f[0].mode.max(f[1].mode) > 1 {
        "FM or NFM on both sides"
    } else if !matches!(bands, [1, 1, 2, 2] | [2, 2, 1, 1]) {
        "One on 2 m, one on 70 cm"
    } else {
        ""
    };
    match no {
        "" => say(&mut out[0], Check::Ok, "VHF and UHF, two chips", b""),
        _ => say(&mut out[0], Check::Fail, no, b""),
    }
    // where it may transmit
    let l = &mut out[1];
    let refused = |i: usize| c.allows_from(1 - i as u8).then(|| tx::refusal_at(app, ids[i] as usize, sent(app, &c, i as u8), false)).flatten().map(|r| (i, r.0));
    if !app.xb.allowed() {
        say(l, Check::Fail, NOT_TRIED, b"");
    } else if let Some((i, why)) = refused(0).or_else(|| refused(1)) {
        // (what isn't the side's own is said as it is)
        let why = if matches!(why, tx::COOLING | tx::NO_REGION | tx::BATTERY) { why } else { ["Side 1 can't transmit there", "Side 2 can't transmit there"][i] };
        say(l, Check::Fail, why, b"");
    } else if f[0].sq == 0 || f[1].sq == 0 {
        say(l, Check::Fail, "Squelch is 0 on a side", b"");
    } else if let Some(i) = c.rx_only_side() {
        say(l, Check::Ok, "One-way TX ", w::freq3(sent(app, &c, i).tx_f()).as_bytes());
        l.1.push(b" MHz");
    } else if f.iter().any(|s| s.offset != 0 || s.split) {
        say(l, Check::Warn, "Simplex: shifts are ignored", b"");
    } else {
        say(l, Check::Ok, "Transmit allowed on both", b"");
    }
    // XB-12
    if c.flags & XbCfg::ID == 0 {
        say(&mut out[2], Check::Ok, "ID off", b"");
    } else if app.call().is_empty() {
        say(&mut out[2], Check::Fail, "ID needs a callsign", b"");
    } else {
        say(&mut out[2], Check::Ok, "ID as ", app.call());
    }
    // (Ferrite's hours are its own radio's: not worked out for this one)
    out[3].0 = Check::Warn;
    let _ = uwrite!(out[3].1, "Battery {}%: runs unattended", app.live.battery_pct);
    out
}

fn grid_value(c: &XbCfg, i: usize) -> Buf<16> {
    let mut b = Buf::new();
    let on = |f: u8| if c.flags & f != 0 { "On" } else { "Off" };
    let (n, unit) = if c.timeout_10s < 6 { (c.timeout_10s * 10, "s") } else { (c.timeout_10s / 6, "min") };
    let _ = match i {
        0 => uwrite!(b, "{}", if c.power == 0 { "Low" } else { "Mid" }),
        1 => uwrite!(b, "{} {}", n, unit),
        2 => uwrite!(b, "{}.{} s", c.hang_ds / 10, c.hang_ds % 10),
        3 => uwrite!(b, "{}", on(XbCfg::TONE_GATE)), // (Ferrite's "Off (carrier)" is cut here)
        4 => uwrite!(b, "{}", if c.flags & XbCfg::ID != 0 { "CW 10 m" } else { "Off" }),
        _ => uwrite!(b, "{}", on(XbCfg::SPEAKER)),
    };
    b
}

/// The knob on a cell (SIDE2 + ▲▼): Ferrite's `change`.
fn change(app: &mut App, cell: u16, d: i32) {
    let mut c = cfg(app);
    let next = |l: &[u8], v: u8| l[(l.iter().position(|&x| x >= v).unwrap_or(0) as i32 + d).clamp(0, l.len() as i32 - 1) as usize];
    match cell {
        0 | 1 => {
            let (mine, other) = if cell == 0 { (&mut c.side1, c.side2) } else { (&mut c.side2, c.side1) };
            // the three slots less the other side's: the next is one or two on
            let n = SLOTS as i32;
            let one = (*mine as i32 + d).rem_euclid(n);
            *mine = if one == other as i32 { (one + d).rem_euclid(n) } else { one } as u8;
        }
        2 => c.power = (c.power as i32 + d).clamp(0, 1) as u8,
        3 => c.timeout_10s = next(&TIMEOUTS, c.timeout_10s),
        4 => c.hang_ds = next(&HANGS, c.hang_ds),
        5 => c.flags ^= XbCfg::TONE_GATE,
        6 => c.flags ^= XbCfg::ID,
        7 => c.flags ^= XbCfg::SPEAKER,
        _ => c.set_dir((c.dir() as i32 + d).clamp(0, 2) as u8),
    }
    app.set.xb = c;
    (app.dirty, app.part) = (true, true);
}

/// # (XB-2): the repeater, or why not.
fn start(app: &mut App) {
    if !app.xb.allowed() {
        return app.note("", NOT_TRIED);
    }
    if app.from_cable {
        return app.note("Not from Console", "# on the radio starts");
    }
    // a scan ends first, and the zone watch's slots go back to their own: what is checked is what will be repeated
    if app.scan.on {
        crate::scan::stop(app);
    }
    crate::zwatch::put_back(app);
    if let Some((_, why)) = checks(app).iter().find(|(k, _)| *k == Check::Fail) {
        return app.note_buf("", why.as_bytes());
    }
    if BUILT {
        crate::xbrun::start(app);
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let cell = app.cur().sel;
    match ev {
        // the knob
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if app.side_down[1] => {
            app.side_used[1] = true;
            change(app, cell, if ev.key() == Key::Up { 1 } else { -1 });
        }
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(DIR as usize + 1, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(DIR as usize + 1, 1),
        // the next value, round
        Ev::Short(Key::Menu) => {
            let was = cfg(app);
            change(app, cell, 1);
            if cfg(app) == was {
                (0..HANGS.len()).for_each(|_| change(app, cell, -1)); // the last: on to the first
            }
        }
        Ev::Short(Key::Hash) => start(app),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// A side's card (104 x 70): letter, band and tag; the frequency; its tone; a last line.
pub(crate) struct Card<'a> {
    pub x: i32,
    pub y: i32,
    pub slot: u8,
    pub f: Freq10,
    pub tone: u16,
    pub border: u16,
    pub fill: u16,
    pub tag: (&'a [u8], u16),
    pub last: &'a [u8],
}

pub(crate) fn side_card(lcd: &mut AnyPanel<'_>, c: &Card) {
    let (x, y, fill) = (c.x, c.y, c.fill);
    canvas::banded(lcd, x, y, 104, 70, BG, |lcd| {
        lcd.fill_r(x, y, 104, 70, 3, fill);
        lcd.text4(x + 6, y + 40, w::freq3(c.f).as_bytes(), &DIG_26, TEXT, fill); // (first: its box reaches the row above)
        w::badge(lcd, x + 6, y + 5, c.slot, true, fill);
        lcd.text4_aligned(x + 98, y + 16, Align::Right, c.tag.0, &UI_12B, c.tag.1, fill);
        let t = tone_text(c.tone);
        let t = if t.is_empty() { b"no tone" as &[u8] } else { t.as_bytes() };
        for (dx, dy, s, col) in [(24, 16, band_name(c.f).as_bytes(), SUB), (6, 53, t, TEXT), (6, 66, c.last, SUB)] {
            lcd.text4(x + dx, y + dy, s, &UI_12, col, fill);
        }
        lcd.frame_r(x, y, 104, 70, 3, c.border);
    });
}

/// A row's box across the page: `l` at its left in `lc`, `r` at its right (or, with no `l`, in the middle).
fn across(lcd: &mut AnyPanel<'_>, y: i32, h: i32, (fill, border): (u16, u16), (l, lc): (&[u8], u16), (r, rc): (&[u8], u16)) {
    canvas::banded(lcd, 6, y, 228, h, BG, |lcd| {
        lcd.fill_r(6, y, 228, h, 2, fill);
        lcd.text4(12, y + h / 2 + 4, l, &UI_12, lc, fill);
        let (x, al) = if l.is_empty() { (120, Align::Center) } else { (228, Align::Right) };
        lcd.text4_aligned(x, y + h / 2 + 4, al, r, &UI_12B, rc, fill);
        lcd.frame_r(6, y, 228, h, 2, border);
    });
}

/// The arrow between the sides: Ferrite's.
pub(crate) fn way(lcd: &mut AnyPanel<'_>, y: i32, dir: u8, c: u16) {
    canvas::banded(lcd, 110, y - 7, 20, 14, BG, |lcd| match dir {
        1 => parts::arrow(lcd, 112, y, 16, 3, c),
        2 => parts::arrow(lcd, 112, y, 16, 2, c),
        _ => parts::arrow2(lcd, 111, y, 18, c),
    });
}

/// Ferrite's drawing (ui/rt950/xb.rs render_start), with this radio's keys.
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let c = cfg(app);
    let cell = app.cur().sel;
    let look = |i: u16| if cell == i { (FOCUS, BLUE, BLUE) } else { (SURFACE, LINE, SUB) };
    canvas::banded(lcd, 0, 21, 240, 20, BG, |lcd| {
        lcd.text4(8, 34, b"Crossband repeater", &UI_12B, TEXT, BG);
        lcd.text4_aligned(232, 34, Align::Right, b"Transmit", &UI_12, SUB, BG);
        lcd.fill(0, 40, 240, 1, LINE);
    });
    way(lcd, 78, c.dir(), if c.one_way() { GREEN } else { SUB });
    for i in 0..2u8 {
        let slot = [c.side1, c.side2][i as usize];
        let sl = side(app, &c, i);
        let (fill, border, tc) = look(i as u16);
        let last: &[u8] = if cell == i as u16 { b"MENU: slot" } else { &[b's', b'l', b'o', b't', b' ', b'A' + slot] };
        side_card(lcd, &Card { x: 6 + i as i32 * 124, y: 43, slot, f: sl.f, tone: sl.tone, border, fill, tag: (&[b'S', b'i', b'd', b'e', b' ', b'1' + i], tc), last });
    }
    for (i, l) in GRID.iter().enumerate() {
        let (x, y) = (6 + (i as i32 % 3) * 77, 114 + (i as i32 / 3) * 29);
        grid_cell(lcd, x, y, 74, 28, l.as_bytes(), grid_value(&c, i).as_bytes(), cell == 2 + i as u16, false);
    }
    let (fill, border, lc) = look(DIR);
    across(lcd, 173, 20, (fill, border), (b"Direction", lc), ([b"Both ways" as &[u8], b"1 -> 2", b"2 -> 1"][c.dir() as usize % 3], TEXT));
    let out = checks(app);
    canvas::banded(lcd, 6, 196, 228, 68, BG, |lcd| {
        lcd.fill_r(6, 196, 228, 68, 3, SURFACE);
        for (i, (k, t)) in out.iter().enumerate() {
            let y = 211 + 16 * i as i32;
            let (mark, mc, tc): (&[u8], _, _) = match k {
                Check::Ok => (b"", GREEN, TEXT),
                Check::Warn => (b"!", AMBER, TEXT),
                Check::Fail => (b"x", RED, RED),
            };
            if mark.is_empty() {
                parts::tick(lcd, 13, y - 8, mc);
            }
            lcd.text4(14, y, mark, &UI_12B, mc, SURFACE);
            lcd.text4(26, y, t.as_bytes(), &UI_12, tc, SURFACE);
        }
    });
    let (bg, fg, t): (u16, u16, &[u8]) = if out.iter().any(|(k, _)| *k == Check::Fail) { (LINE, SUB, b"Can't start yet") } else { (GREEN, BLUE_FG, b"# Start") };
    across(lcd, 267, 24, (bg, bg), (b"", 0), (t, fg));
}

/// The grid's power for the running page: "TX Low".
pub(crate) fn power_text(c: &XbCfg) -> Buf<16> {
    let mut b = Buf::from(b"TX " as &[u8]);
    b.push(grid_value(c, 0).as_bytes());
    b
}

/// Its page is the one on top, the repeater's own or a transmission over it.
pub(crate) fn here(app: &App) -> bool {
    let n = app.depth;
    matches!(app.cur().s, Screen::Repeat) || matches!(app.cur().s, Screen::Tx | Screen::Emergency) && n > 1 && app.nav[n - 2].s == Screen::Repeat
}
