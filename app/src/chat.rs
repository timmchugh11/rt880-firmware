//! The conversation with one station (MENU 0 5 2, MENU on its row; Ferrite's C6 and A16: APRS-6, APRS-13, APRS-61): the oldest
//! message at the top, theirs from the left edge and ours set in on a tint; MENU replies. One that comes in while home shows opens
//! over it, as Ferrite's card. What there is, and the rules, are [`crate::msgs`]'s; the list of stations is [`crate::inbox`].
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::msgs::{self, at, compose, count_with, Msg};
use crate::{geo, heard, keep, menu, App, Screen};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B, MENU, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// The messages drawn on a page at most.
const TALK: usize = 10;
/// Ours start this far in from the edge.
const INDENT: i32 = W / 12;
/// Above and below a message's lines; the lines' pitch and the first one's baseline; a character's width.
const PAD: i32 = 3;
const LS: (i32, i32) = (17, 13);
const ADV: i32 = 7;

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let (card, i) = (msgs::card(app), app.depth - 1);
    match ev {
        // APRS-6.6: the card over home is the one that came: hold MENU for the rest
        Ev::Long(Key::Menu) if card => {
            msgs::read(app);
            app.home();
            app.go(Screen::Msgs);
        }
        Ev::Long(Key::Menu) => app.go(Screen::Group(menu::OPT_CHAT)),
        // a conversation stops at its ends, up to the oldest
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) if !card => {
            let n = count_with(app);
            app.nav[i].sel = (app.nav[i].sel as i32 + if k == Key::Up { 1 } else { -1 }).clamp(0, n.max(1) as i32 - 1) as u16;
            app.nav[i].top = page(app, n).top;
            msgs::read(app);
            app.part = true;
        }
        // (the card is read once a key says so)
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => {
            if card {
                msgs::read(app);
            }
            if matches!(ev, Ev::Long(_)) { app.home() } else { app.back() }
        }
        Ev::Short(Key::Menu) => {
            msgs::read(app);
            let peer = app.msgs.peer;
            compose(app, peer.as_bytes());
        }
        _ => {}
    }
}

/// When it came, "14:10"; with no time set how long ago, "5 min".
#[inline(always)]
pub(crate) fn when(app: &App, m: &Msg) -> Buf<16> {
    let ago = msgs::ago(app, m);
    let mut t = Buf::new();
    match app.clock() {
        _ if ago == ferrite_app::data::AGO_UNKNOWN => {}
        Some(now) => mmss(&mut t, (now as u32 + 1440 - ago / 60 % 1440) % 1440),
        None => age(&mut t, ago),
    }
    t
}

/// Its state in Ferrite's words, and the colour. (Both are in the list's page and this one.)
#[inline(always)]
pub(crate) fn words(app: &App, m: &Msg) -> (Buf<16>, u16) {
    use msgs::st;
    let mut b = Buf::new();
    let (t, c) = match msgs::state(app, m) {
        (st::NEW, _) => ("new", BLUE),
        (st::READ, _) => ("", SUB),
        (st::WAITING, _) => ("pending", SUB),
        (st::ACKED, _) => ("acked", GREEN),
        (st::FAILED, _) => ("failed", RED),
        (st::REJECTED, _) => ("rejected", RED),
        (st::TRYING, n) => {
            let _ = ufmt::uwrite!(b, "try {}/{}", n, app.acfg.tries());
            ("", AMBER)
        }
        _ => ("cancelled", SUB),
    };
    b.push(t.as_bytes());
    (b, c)
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if msgs::card(app) { card(app, lcd) } else { talk(app, lcd) }
}

/// APRS-6.6: over home, as Ferrite's message card.
fn card(app: &App, lcd: &mut AnyPanel<'_>) {
    let Some(m) = at(app) else { return };
    let (t, name) = (when(app, &m), keep::name_of(app, m.peer.as_bytes()).unwrap_or(Buf::new()));
    canvas::banded(lcd, 8, 28, 224, 264, BG, |b| {
        b.fill_r(8, 28, 224, 264, 6, SURFACE);
        b.frame_r(8, 28, 224, 264, 6, LINE);
        w::envelope(b, 22, 42, BLUE);
        b.text4(40, 51, b"Message", &BODY_B, BLUE, SURFACE);
        b.text4_aligned(220, 51, Align::Right, t.as_bytes(), &BODY, SUB, SURFACE);
        b.text4(20, 77, m.peer.as_bytes(), &TITLE, TEXT, SURFACE);
        b.text4_aligned(220, 77, Align::Right, name.as_bytes(), &BODY, SUB, SURFACE);
        b.fill(20, 106, 200, 1, LINE);
        w::wrap(b, 20, 200, 112, 284, 128, 18, m.text.as_bytes(), &MENU, TEXT, SURFACE);
    });
}

/// The messages on a conversation's page, from the newest (`top`, at the bottom) up, with their heights.
struct Page {
    top: u16,
    n: usize,
    h: [i32; TALK],
}

/// Where a wrapped line of `s` ends: before the last space that leaves it whole in `px`, else where it no longer fits.
fn cut(s: &[u8], px: i32) -> usize {
    let fit = w::fit(s, &BODY, px).len();
    if fit == s.len() {
        return fit;
    }
    s[..=fit].iter().rposition(|&c| c == b' ').filter(|&p| p > 0).unwrap_or(fit.max(1))
}

/// A message's lines and their width, and whether its time and state (`meta` wide) need a line of their own.
fn lines(m: &Msg, meta: i32) -> (i32, i32, bool) {
    let wide = W - 16 - if m.flags == 0 { INDENT } else { 0 };
    let (mut rest, mut n, mut last) = (m.text.as_bytes(), 0, 0);
    while !rest.is_empty() {
        let k = cut(rest, wide);
        last = text4_width(&rest[..k], &BODY);
        rest = rest[k..].strip_prefix(b" ").unwrap_or(&rest[k..]);
        n += 1;
    }
    let own = last + ADV + meta > wide || n == 0;
    (n + own as i32, wide, own)
}

/// Its time and state ("14:31", "14:29 acked"), the state's place and colour; one to everyone says so.
fn meta(app: &App, m: &Msg) -> (Buf<40>, usize, u16) {
    let mut b = Buf::<40>::from(if m.flags & msgs::ALL != 0 { b"to all " as &[u8] } else { b"" });
    b.push(when(app, m).as_bytes());
    let (st, c) = words(app, m);
    if !st.is_empty() {
        b.push(b" ");
    }
    let at = b.len();
    b.push(st.as_bytes());
    (b, at, c)
}

/// The `k`th of the conversation, the newest first.
fn msg(app: &App, set: &[u32; 4], k: u16) -> Option<Msg> {
    let mut left = k + 1;
    let mut back = (0..128u32).find(|b| {
        left -= (set[*b as usize / 32] >> (b % 32) & 1) as u16;
        left == 0
    })?;
    msgs::next(app, &mut back)
}

/// The page with the selection on it, as little moved as can be: from `top` up as many messages as fit whole.
#[inline(never)]
fn page(app: &App, n: u16) -> Page {
    let (set, l) = (msgs::with(app), app.cur());
    let room = w::HINT_Y - LIST_Y;
    let height = |k: u16| msg(app, &set, k).map_or(0, |m| lines(&m, text4_width(meta(app, &m).0.as_bytes(), &BODY)).0 * LS.0 + 2 * PAD);
    let mut t = Page { top: l.top.min(l.sel), n: 0, h: [0; TALK] };
    loop {
        let mut used = 0;
        t.n = 0;
        while t.n < TALK && t.top + (t.n as u16) < n {
            let h = height(t.top + t.n as u16);
            if used + h > room {
                break;
            }
            (t.h[t.n], used, t.n) = (h, used + h, t.n + 1);
        }
        if t.n == 0 || l.sel < t.top + t.n as u16 {
            // the oldest on it with room to spare: a newer one too
            if t.top > 0 && t.n < TALK && t.top + t.n as u16 == n && used + height(t.top - 1) <= room {
                t.top -= 1;
                continue;
            }
            return t;
        }
        // the selection is above it: one more up
        t.top += 1;
    }
}

/// The conversation: the station's line, then its messages, the oldest at the top.
fn talk(app: &App, lcd: &mut AnyPanel<'_>) {
    let (peer, set, n) = (app.msgs.peer, msgs::with(app), count_with(app));
    // the callsign, its contact's name, and at the right how far away and which way it is, when that is known and fits
    let mut right = Buf::<16>::new();
    if let Some((m, deg)) = heard::find(app, peer.as_bytes()).and_then(|i| heard::get(app, i)).and_then(|s| heard::off(app, &s)) {
        right.push(geo::dist_text(m, app.set.units).as_bytes());
        right.push(b" ");
        right.push(geo::compass_name(deg).as_bytes());
    }
    let name = keep::name_of(app, peer.as_bytes()).unwrap_or(Buf::new());
    canvas::banded(lcd, 0, HEAD_Y, W, LIST_Y - HEAD_Y, BG, |b| {
        let x = 8 + text4_width(peer.as_bytes(), &BODY_B) + ADV;
        b.text4(8, HEAD_Y + 14, peer.as_bytes(), &BODY_B, TEXT, BG);
        b.text4(x, HEAD_Y + 14, name.as_bytes(), &BODY, SUB, BG);
        let end = W - 8 - text4_width(right.as_bytes(), &BODY);
        if x + text4_width(name.as_bytes(), &BODY) + ADV <= end {
            b.text4(end, HEAD_Y + 14, right.as_bytes(), &BODY, SUB, BG);
        }
        b.fill(0, LIST_Y - 1, W, 1, LINE);
    });
    let t = page(app, n);
    let used: i32 = t.h[..t.n].iter().sum();
    // the conversation's start is at the top of the page, else its end at the bottom
    let mut y = if t.top as usize + t.n == n as usize { LIST_Y } else { w::HINT_Y - used };
    lcd.fill(0, LIST_Y, W, y - LIST_Y, BG);
    let cue = if t.n < n as usize { w::Cue::new(LIST_Y, w::HINT_Y - LIST_Y, n as u32 - t.top as u32 - t.n as u32, t.n as u32, n as u32) } else { w::Cue::default() };
    for j in (0..t.n).rev() {
        let (k, h) = (t.top + j as u16, t.h[j]);
        if let Some(m) = msg(app, &set, k) {
            one(app, lcd, y, h, &m, k == app.cur().sel, cue);
        }
        y += h;
    }
    lcd.fill(0, y, W, w::HINT_Y - y, BG);
    if n == 0 {
        end2(lcd, LIST_Y, b"No messages");
    }
}

/// One message of the conversation; the selection a bar at the left.
fn one(app: &App, lcd: &mut AnyPanel<'_>, y: i32, h: i32, m: &Msg, on: bool, cue: w::Cue) {
    let (meta, at, c) = meta(app, m);
    let mw = text4_width(meta.as_bytes(), &BODY);
    let (n, wide, own) = lines(m, mw);
    let (x, bg) = (W - 8 - wide, if m.flags == 0 { SURFACE } else { BG });
    canvas::banded(lcd, 0, y, W, h, BG, |b| {
        if m.flags == 0 {
            b.fill_r(x - 4, y + 1, wide + 7, h - 2, 2, bg);
        }
        if on {
            b.fill(1, y + 1, 3, h - 2, BLUE);
        }
        let base = |line: i32| y + PAD + LS.1 - 1 + line * LS.0;
        // (a line's boxes end where the next one's begin: their descenders stay whole)
        let row = |line: i32| (if line > 0 { base(line - 1) + 4 } else { y + 1 }, y + h - 1);
        let mut rest = m.text.as_bytes();
        for line in 0..n - own as i32 {
            let k = cut(rest, wide);
            b.text4_rows(x, base(line), &rest[..k], &BODY, TEXT, bg, row(line).0, row(line).1);
            rest = rest[k..].strip_prefix(b" ").unwrap_or(&rest[k..]);
        }
        let (time, state) = meta.as_bytes().split_at(at);
        let (tx, (y0, y1)) = (W - 8 - mw, row(n - 1));
        b.text4_rows(tx, base(n - 1), time, &BODY, SUB, bg, y0, y1);
        b.text4_rows(tx + text4_width(time, &BODY), base(n - 1), state, &BODY, c, bg, y0, y1);
        cue.draw(b);
    });
}
