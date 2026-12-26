//! Fox hunt (Ferrite's, FOX-1; MENU 0 4 7): the active slot's signal level, for finding a transmitter. The level now in
//! home's frequency digits, its peak, a bar on the scale of the last 4 s (turning a directional antenna, a dB or two
//! shows), and a history scrolling to the left.
//!
//! One receiver here: while the screen is up it stays on the active slot (no Watch, no APRS, no Battery Save), and the
//! display stays lit. On a broadcast slot the level is the broadcast receiver's. The history is in the scan's hits'
//! place, so a scan stops when this opens, and its hits are gone.
//!
//! Keys: ▲▼ the history's length (5 to 60 s), 1 everything from now, 2 clears the peak.
use crate::digits::DIG_46;
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::scope::{all_dirty, dirty, hash};
use crate::{App, Screen};
use ferrite_app::screens::fox::{dbm, on_scale, range, scale_around, GW, SPANS};
use ferrite_ui::fonts::{BODY, BODY_ADV, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Rows of Ferrite's screen (its geometry.rs, the RT-950's).
const HEAD: (i32, i32, i32) = (21, 39, 34);
const NUM: (i32, i32) = (44, 56);
const BAR: (i32, i32) = (102, 120);
const GRAPH: (i32, i32) = (128, 270);
const FOOT: (i32, i32, i32) = (276, 294, 289);
const GROUP: usize = 32;
const LABELS: [&[u8]; 5] = [b"5 s", b"10 s", b"20 s", b"30 s", b"60 s"];

/// The readings, as dBm + 160 (0 none): one a column of the graph, the strongest in its time.
#[derive(Clone, Copy)]
pub(crate) struct Fox {
    /// The history's length, in [`SPANS`].
    span: u8,
    /// The next column's place, and how many there are.
    head: u8,
    n: u8,
    /// The strongest in the column being filled, since the peak was cleared, and the reading now.
    acc: u8,
    peak: u8,
    cur: u8,
    /// When the column being filled began.
    at: u32,
}

impl Fox {
    pub(crate) const NEW: Fox = Fox { span: 0, head: 0, n: 0, acc: 0, peak: 0, cur: 0, at: 0 };

    /// A column's time, ms.
    fn col(&self) -> u32 {
        SPANS[self.span as usize % SPANS.len()] as u32 * 1000 / GW as u32
    }
}

/// MENU 0 4 7: everything from now, 10 s of history.
pub(crate) fn open(app: &mut App) {
    if app.scan.on {
        crate::scan::stop(app);
    }
    app.fox = Fox { span: 1, at: app.now, ..Fox::NEW };
    app.go(Screen::Fox);
}

fn reset(app: &mut App, span: u8) {
    app.fox = Fox { span, at: app.now, cur: app.fox.cur, ..Fox::NEW };
}

fn push(app: &mut App, v: u8) {
    let f = &mut app.fox;
    let i = f.head as usize;
    let (w, sh) = (&mut app.trail[i / 4], i % 4 * 8);
    *w = *w & !(0xFF << sh) | (v as u32) << sh;
    f.head = ((i + 1) % GW) as u8;
    f.n = (f.n as usize + 1).min(GW) as u8;
}

/// The column `age` steps back (0 the newest finished one); 0 for none.
fn sample(app: &App, age: usize) -> u8 {
    if age >= app.fox.n as usize {
        return 0;
    }
    let i = (app.fox.head as usize + GW - 1 - age) % GW;
    (app.trail[i / 4] >> (i % 4 * 8)) as u8
}

/// The reading: into the peak and the column being filled; a finished column kept, and columns at the reading now for any
/// time a slow pass skipped. The display held lit, as by a key.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    app.wake();
    let a = app.active as usize;
    let dbm = app.live.rssi[a];
    // (-127: nothing read there)
    let v = if dbm <= -127 { 0 } else { (dbm + 160).clamp(1, 255) as u8 };
    let col = app.fox.col();
    let f = &mut app.fox;
    let k = app.now.wrapping_sub(f.at) / col;
    app.live_dirty |= f.cur != v || k != 0;
    (f.cur, f.peak, f.acc) = (v, f.peak.max(v), f.acc.max(v));
    if k == 0 {
        return;
    }
    f.at = if k as usize >= GW { app.now } else { f.at.wrapping_add(k * col) };
    let acc = core::mem::take(&mut f.acc);
    push(app, acc);
    for _ in 1..(k as usize).min(GW) {
        push(app, v);
    }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let (span, peak) = (app.fox.span, app.fox.peak);
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let to = if k == Key::Up { (span + 1).min(SPANS.len() as u8 - 1) } else { span.saturating_sub(1) };
            if to != span {
                reset(app, to); // the columns' time changes: the graph starts again, the peak kept
                app.fox.peak = peak;
            }
        }
        Ev::Short(Key::Digit(1)) => reset(app, span),
        Ev::Short(Key::Digit(2)) => app.fox.peak = 0,
        Ev::Short(Key::Exit) => return app.back(),
        Ev::Long(Key::Exit) => return app.home(),
        _ => return,
    }
    app.live_dirty = true;
}

/// A scale around the newest `cols` columns and the one filling, `pad` dB of room, at least `min` dB.
fn scale(app: &App, cols: usize, pad: i32, min: i32) -> Option<(u8, u8)> {
    let (mut lo, mut hi) = (255u8, 0u8);
    for v in (0..cols).map(|k| sample(app, k)).chain([app.fox.acc]).filter(|&v| v != 0) {
        (lo, hi) = (lo.min(v), hi.max(v));
    }
    (hi != 0).then(|| scale_around(lo, hi, pad, min))
}

/// Ferrite's drawing (its screens/fox.rs), region by region.
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full {
        all_dirty(app);
    }
    let a = app.active;
    let sl = app.slots[a as usize].air();
    let f = app.shown(&sl);
    let (v, pk, open) = (app.fox.cur, app.fox.peak, app.live.rx[a as usize]);
    // the slot and its frequency, the peak
    let (y0, y1, base) = HEAD;
    if dirty(app, 1, hash(&[&[a, pk], &f.to_le_bytes()])) {
        w::badge(lcd, 8, y0 + (y1 - y0 - w::BADGE) / 2, a, true, BG);
        let fx = 8 + w::BADGE + 6;
        w::field(lcd, fx, W / 2 - fx, y0, y1, base, w::freq3(f).as_bytes(), &w::st(&BODY_B, TEXT, BG, Align::Left));
        let mut p = Buf::<16>::from(&b"Peak "[..]);
        p.push(dbm(pk).as_bytes());
        w::field(lcd, W / 2, W / 2 - 8, y0, y1, base, p.as_bytes(), &w::st(&BODY_B, AMBER, BG, Align::Right));
        lcd.fill(0, y1 + 1, W, 1, LINE);
    }
    // the level, green while the squelch is open
    let (ny, nh) = NUM;
    if dirty(app, 2, hash(&[&[v, open as u8]])) {
        let num = if v == 0 { Buf::<12>::from(&b"---"[..]) } else { dbm(v) };
        let nw = text4_width(num.as_bytes(), &DIG_46);
        let x = (W - nw - text4_width(b" dBm", &TITLE)) / 2 + nw;
        let base = ny + (nh + w::digit_h(&DIG_46)) / 2;
        w::field(lcd, 0, x, ny, ny + nh, base, num.as_bytes(), &w::st(&DIG_46, if open { GREEN } else { TEXT }, BG, Align::Right));
        w::field(lcd, x, W - x, ny, ny + nh, base, b" dBm", &w::st(&TITLE, SUB, BG, Align::Left));
    }
    // the bar, on the last 4 s' scale
    let fill = scale(app, (4000 / app.fox.col()) as usize, 1, 6).map_or(0, |s| on_scale(v, s, 100)) as u8;
    if dirty(app, 3, hash(&[&[fill]])) {
        w::progress(lcd, 8, (BAR.0 + BAR.1 + 1 - 12) / 2, W - 16, 12, fill, BLUE);
    }
    // the history, 32 columns a region: each column its bar and the background over it
    let (top, gbase) = GRAPH;
    let sc = scale(app, GW, 2, 20);
    let (lo, hi) = sc.unwrap_or((0, 0));
    for g in 0..GW / GROUP {
        if lcd.input_pending() {
            return; // the rest stays dirty: the key first
        }
        let part: [u8; GROUP] = core::array::from_fn(|k| sample(app, GW - 1 - g * GROUP - k));
        if !dirty(app, 4 + g, hash(&[&part, &[lo, hi]])) {
            continue;
        }
        let gx = (W - GW as i32) / 2 + (g * GROUP) as i32;
        for (k, &cv) in part.iter().enumerate() {
            let h = sc.map_or(0, |sc| on_scale(cv, sc, gbase - top));
            lcd.fill(gx + k as i32, top, 1, gbase - top - h, BG);
            lcd.fill(gx + k as i32, gbase - h, 1, h, BLUE);
        }
        lcd.fill(gx, gbase, GROUP as i32, 1, LINE);
    }
    // its scale and its length
    let mut t = range(sc, b" to ");
    t.push(if sc.is_none() { b"No reading yet" } else { b" dBm" });
    let (fy0, fy1, fbase) = FOOT;
    let sw = 5 * BODY_ADV;
    let span = app.fox.span;
    if dirty(app, 4 + GW / GROUP, hash(&[t.as_bytes(), &[span]])) {
        w::field(lcd, 8, W - 16 - sw, fy0, fy1, fbase, t.as_bytes(), &w::st(&BODY, SUB, BG, Align::Left));
        w::field(lcd, W - 8 - sw, sw, fy0, fy1, fbase, LABELS[span as usize % 5], &w::st(&BODY_B, TEXT, BG, Align::Right));
    }
}
