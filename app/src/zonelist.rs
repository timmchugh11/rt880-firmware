//! The zones' list (Ferrite's zones page, C11): a line a zone, with a mark on the active slot's, and under the list what is
//! in the one the cursor is on (CHAN-27): its name and bands, its first four channels with how far each is, and how many
//! more. chans.rs has what the lists hold and the keys; Local, All, the bands and Recent are in this list too.
use crate::chans::{each, len, zid, zone_name, zone_row, zones_n, LOCAL_Z, RECENT};
use crate::draw::*;
use crate::readback::Said;
use crate::scope::{all_dirty, dirty, hash};
use crate::store::trim;
use crate::App;
use ferrite_core::freq;
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// The list's rows; the preview's band begins where they end.
pub(crate) const ROWS: usize = 7;
const ROW_H: i32 = 21;
const PV_Y: i32 = LIST_Y + ROWS as i32 * ROW_H;
const PV_HEAD: i32 = 20;
const PV_ROWS: usize = 4;
const PV_ROW: i32 = 18;
/// The preview's columns: the frequency ends at 232 and has room for "439.9875", the place for "NW 23.4km".
const FREQ_W: i32 = 8 * 7;
const PLACE_W: i32 = 9 * 7;
const GAP: i32 = 6;
/// The mark of a zone that isn't "Shown on home".
const HID_W: i32 = 3 * 7 + 8;
/// The regions drawn only when they changed: the head, the rows, the preview's band, its rows, its foot.
const R_ROW: usize = 1;
const R_PV: usize = R_ROW + ROWS;
/// Two pages, each with its own copies of what chans.rs lists (its `each`): the lines', the preview's.
const P: u8 = 2;
const PV: u8 = 3;

/// Row `k` for the readback ([`App::said`]).
#[inline(never)]
pub(crate) fn said(app: &App, k: usize) -> Said {
    let mut t = Said { n: zones_n(app) as u16, ..Said::default() };
    let z = zid(zone_row(app, k));
    t.name.set(zone_name(app, z).as_bytes());
    let _ = uwrite!(t.value, "{}", len::<P>(app, z));
    t
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if d == Draw::Full {
        all_dirty(app);
    }
    let nav = app.cur();
    let (n, sel, top) = (zones_n(app), nav.sel as usize, nav.top as usize);
    let mut h = Buf::<28>::new();
    let _ = uwrite!(h, "{} zones · {} ch", app.store.zones(), app.store.count());
    if dirty(app, 0, hash(&[h.as_bytes()])) {
        header(lcd, h.as_bytes(), b"");
    }
    for i in 0..ROWS {
        let y = LIST_Y + i as i32 * ROW_H;
        if top + i < n {
            zone(app, lcd, i, y, zone_row(app, top + i), top + i == sel, w::Cue::new(LIST_Y, ROWS as i32 * ROW_H, top as u32, ROWS as u32, n as u32));
        } else if dirty(app, R_ROW + i, 1) {
            lcd.fill(0, y, W, ROW_H, BG);
        }
    }
}

/// A zone's line: its name, the active slot's letter when it is on it, HID when home's keys pass it over, how many channels;
/// an empty one is dim.
fn zone(app: &App, lcd: &mut AnyPanel<'_>, i: usize, y: i32, z: u8, selected: bool, cue: w::Cue) {
    let name = zone_name(app, zid(z));
    let mut v = Buf::<8>::new();
    let n = len::<P>(app, zid(z));
    let _ = uwrite!(v, "{}", n);
    let a = app.active;
    let sl = &app.slots[a as usize];
    let on = if sl.local { z == LOCAL_Z } else { sl.chan.and_then(|c| app.store.get(c)).is_some_and(|c| c.zone == z as u16) };
    let hid = !app.store.zone_cfg(z as u16).shown;
    if !dirty(app, R_ROW + i, hash(&[name.as_bytes(), v.as_bytes(), &[selected as u8, on as u8 * (a + 1), hid as u8, app.cur().top as u8]])) {
        return;
    }
    canvas::banded(lcd, 0, y, W, ROW_H, BG, |b| {
        let bg = if selected { BLUE } else { BG };
        let (fg, sub) = if selected { (BLUE_FG, BLUE_FG) } else if n == 0 { (DIM, DIM) } else { (TEXT, SUB) };
        b.fill(0, y, W, ROW_H, bg);
        let base = y + ROW_H / 2 + 5;
        let x = W - 8 - text4_width(v.as_bytes(), &BODY);
        let chips = if on { 28 } else { 0 } + if hid { HID_W + 4 } else { 0 };
        let mut end = 8 + b.text4(8, base, w::fit_name(name.as_bytes(), &BODY, x - 16 - chips), &BODY, fg, bg) + 6;
        if on {
            // (Ferrite's chip: filled in the slot's colour, a dot and the letter; on the cursor's row the other way round)
            let (fill, ink) = if selected { (BLUE_FG, w::slot_colour(a)) } else { (w::slot_colour(a), BLUE_FG) };
            b.fill_r(end, base - 12, 24, 15, 2, fill);
            b.fill_r(end + 4, base - 7, 6, 6, 3, ink);
            b.text4_rows(end + 13, base, &[b'A' + a], &BODY_B, ink, fill, base - 11, base + 2);
            end += 28;
        }
        if hid {
            let ink = if selected { BLUE_FG } else { DIM };
            b.text4_rows(end + 4, base, b"HID", &BODY_B, ink, bg, base - 11, base + 2);
            b.frame_r(end, base - 12, HID_W, 15, 2, ink);
        }
        b.text4(x, base, v.as_bytes(), &BODY, sub, bg);
        cue.draw(b);
    });
}

/// The bands' names, in the order of their frequencies, and the one `f` is in: a ham or service band before the plain VHF
/// and UHF (CHAN-27, Ferrite's).
const BANDS: &str = "HF\x006m\0VHF\0air\x002m\0marine\x001.25m\x0070cm\0UHF\0";

fn band(f: u32) -> u8 {
    match f / 100_000 {
        0..=49 => 0,
        50..=53 => 1,
        108..=136 => 3,
        144..=147 => 4,
        156..=162 => 5,
        220..=224 => 6,
        420..=449 => 7,
        54..=299 => 2,
        _ => 8,
    }
}

/// "146.520": three decimals, more when they aren't zero.
fn mhz(f: u32) -> Buf<12> {
    let mut t = w::freq3(f);
    let last = f & !freq::NAMED;
    let (tens, ones) = ((last % 100 / 10) as u8, (last % 10) as u8);
    if tens + ones > 0 {
        t.push(&[b'0' + tens]);
        if ones > 0 {
            t.push(&[b'0' + ones]);
        }
    }
    t
}

/// What is in the zone picked, in one pass over its channels (App::draw_more).
#[inline(never)]
pub(crate) fn preview(app: &App, lcd: &mut AnyPanel<'_>) {
    let z = zone_row(app, app.cur().sel as usize);
    let mut rows = [(Buf::<16>::new(), Buf::<12>::new(), Buf::<12>::new()); PV_ROWS];
    // (a zone's bands are asked of all its channels; for the lists that are none, the first four do: not every record at every key)
    let (own, total) = ((z as u16) < app.store.zones(), len::<PV>(app, zid(z)));
    let (mut n, mut bands) = (0usize, 0u16);
    let mut take = |c: &ferrite_app::chan::Channel| {
        bands |= 1 << band(c.rx);
        if let Some(r) = rows.get_mut(n) {
            r.0.push(trim(&c.name));
            if r.0.is_empty() {
                let _ = uwrite!(r.0, "CH {}", c.num + 1);
            }
            (r.1, r.2) = (crate::local::place_text::<PV>(app, c.num), mhz(c.rx));
        }
        n += 1;
        !own && n == total.min(PV_ROWS)
    };
    if total > 0 {
        each::<PV>(app, zid(z), 0, &mut take);
    }
    let n = total;
    let (mut state, mut foot) = (Buf::<24>::new(), Buf::<40>::new());
    let local = z == LOCAL_Z;
    if local && app.place().is_none() {
        state.push(b"no position");
        foot.push(if app.gps.seen { b"Wait for a fix, or set 0 6 9" } else { b"Set the fixed one (0 6 9)" });
    } else {
        if local {
            let _ = uwrite!(state, "within {} km", crate::local::km(app));
        } else if z == RECENT {
            state.push(b"newest first");
        } else if n == 0 {
            state.push(b"empty");
        } else if own {
            // at most three
            let (mut left, mut k) = (3, 0);
            while bands >> k != 0 {
                if bands >> k & 1 != 0 {
                    if left == 0 {
                        let _ = uwrite!(state, " +{}", (bands >> k).count_ones());
                        break;
                    }
                    state.push(if left < 3 { " · ".as_bytes() } else { b"" });
                    state.push(ferrite_core::strtab::nth(BANDS, k).unwrap_or("").as_bytes());
                    left -= 1;
                }
                k += 1;
            }
        }
        if n > PV_ROWS {
            let _ = uwrite!(foot, "+{} more", n - PV_ROWS);
        }
        let dot = |f: &mut Buf<40>| if !f.is_empty() { f.push(" · ".as_bytes()) };
        if local {
            if n == 0 {
                foot.push(b"no channels in range");
            } else {
                dot(&mut foot);
                foot.push(b"nearest first");
            }
        } else if let Some(c) = app.store.zone_cfg(z as u16).pri[0].and_then(|c| app.store.get(c)) {
            // the first priority channel: a scan of the zone looks at it between the others
            dot(&mut foot);
            foot.push("★ ".as_bytes());
            foot.push(trim(&c.name));
        }
    }
    let mut head = Buf::<16>::new();
    zone_name(app, zid(z)).as_bytes().iter().for_each(|c| head.push(&[c.to_ascii_uppercase()]));
    if dirty(app, R_PV, hash(&[head.as_bytes(), state.as_bytes()])) {
        canvas::banded(lcd, 0, PV_Y, W, PV_HEAD, LINE, |b| {
            b.fill(0, PV_Y, W, PV_HEAD, LINE);
            b.fill(0, PV_Y, W, 2, DIM);
            let x = 232 - text4_width(state.as_bytes(), &BODY);
            b.text4_rows(x, PV_Y + 16, state.as_bytes(), &BODY, SUB, LINE, PV_Y + 2, PV_Y + PV_HEAD);
            b.text4_rows(8, PV_Y + 16, w::fit_name(head.as_bytes(), &BODY_B, x - 16), &BODY_B, TEXT, LINE, PV_Y + 2, PV_Y + PV_HEAD);
        });
    }
    // (the places have a column when a row has one)
    let far = rows.iter().any(|r| !r.1.is_empty());
    for (i, (name, place, f)) in rows.iter().enumerate() {
        let y = PV_Y + PV_HEAD + i as i32 * PV_ROW;
        if !dirty(app, R_PV + 1 + i, hash(&[name.as_bytes(), place.as_bytes(), f.as_bytes(), &[far as u8]])) {
            continue;
        }
        canvas::banded(lcd, 0, y, W, PV_ROW, SURFACE, |b| {
            b.fill(0, y, W, PV_ROW, SURFACE);
            let fw = text4_width(f.as_bytes(), &BODY);
            let x = 232 - fw.max(FREQ_W) - if far { GAP + PLACE_W } else { 0 };
            b.text4_rows(8, y + 13, w::fit_name(name.as_bytes(), &BODY, x - GAP - 8), &BODY, TEXT, SURFACE, y, y + PV_ROW);
            b.text4_rows(x, y + 13, place.as_bytes(), &BODY, GREEN, SURFACE, y, y + PV_ROW);
            b.text4_rows(232 - fw, y + 13, f.as_bytes(), &BODY, SUB, SURFACE, y, y + PV_ROW);
        });
    }
    let y = PV_Y + PV_HEAD + PV_ROWS as i32 * PV_ROW;
    if dirty(app, R_PV + 1 + PV_ROWS, hash(&[foot.as_bytes()])) {
        canvas::banded(lcd, 0, y, W, w::HINT_Y - y, SURFACE, |b| {
            b.fill(0, y, W, w::HINT_Y - y, SURFACE);
            b.text4_rows(8, y + 14, w::fit_name(foot.as_bytes(), &BODY, 224), &BODY, DIM, SURFACE, y, w::HINT_Y);
        });
    }
}
