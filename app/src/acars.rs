//! ACARS (MENU 0 3 8; Ferrite's chapter 27b, on trial): what aircraft and ground stations send each other in the airband. While
//! its screen is open the receiver listens on one of the ACARS frequencies in AM and the decoder slot has its audio
//! ([`crate::decoders`], docs/DECODERS.md). The messages heard since the start, newest first, and one message's page. Drawn as
//! Ferrite's.
//!
//! **The keys** (Ferrite's in brackets): # the next frequency (◀▶), SIDE2 scans them, \* only the messages with text, MENU opens
//! one; on its page ▲▼ scroll, and past its ends go to the next message (◀▶).
//!
//! **Where they are kept:** a block is a record of the decoders' log on the SPI flash ([`crate::store::DECODED`]); nothing of
//! them is in RAM. A message of several blocks (ACARS-2.4) is its first block's row; the others say which it is, and are read
//! after it. Ferrite keeps them in RAM and lists a message once its last block is in; here it is listed from its first.
//!
//! **Left out:** the airlines' names (no table on this radio), frequencies of your own, and a ground station's position and other
//! frequency as rows of their own (they are in its text).
//!
//! Three pages (overlay.rs): the list with the scan, the keys with what is heard (the pager's too), a message. What two of them use each has for
//! itself ([`apart`]), so that it isn't in the program flash.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::store::{le32, DC_REC, DECODED, GONE};
use crate::{App, Screen};
use crate::model::Freq10;
use core::cell::Cell;
use ferrite_app::acars::{FREQS, OWN_RANGE, SCAN_DWELL_MS, SCAN_HOLD_MS, SCAN_OPEN_MAX_MS, SLOT};
use ferrite_core::acars::{crc16, DEL, DUP_S, ETB, ETX, JOIN_S, LABELS, NAK, STX, TEXT_MAX};
use ferrite_ui::canvas::banded;
use ferrite_ui::fonts::{BODY, BODY_B, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

const SHOWN: usize = ROWS2;
/// Blocks of one message whose text is shown (Ferrite's JOIN_MAX).
const PARTS: usize = 8;
/// A line of a message's text: how wide, and how high.
const WIDE: i32 = 220;
const LINE_H: i32 = 17;

/// The screen's state; zeros at the start.
pub(crate) struct Acars {
    /// ACARS-12, a scan: on; where it is in [`FREQS`]; a frame was heard there; since when (or since the last frame), and the
    /// last moment something kept it there.
    pub scan: bool,
    pos: u8,
    held: bool,
    base: u32,
    mark: u32,
    /// The message page's first line shown, and the last it can be (as drawn).
    line: u16,
    end: Cell<u16>,
    /// What the list shows of the time and the receiver, as drawn; the second last looked at.
    seen: Cell<u32>,
    sec: u32,
    /// The last good blocks' CRCs and when they came (0: none): one sent again is kept once ([`DUP_S`]).
    recent: [(u16, u32); 8],
    recent_at: u8,
}

impl Acars {
    pub const fn new() -> Acars {
        Acars { scan: false, pos: 0, held: false, base: 0, mark: 0, line: 0, end: Cell::new(0), seen: Cell::new(0), sec: 0, recent: [(0, 0); 8], recent_at: 0 }
    }
}

/// The frequency listened on (ACARS-3): the scan's, or the one picked; the active slot's (ACARS-3.1). One of your own, set by
/// another radio's settings file, counts as the first.
fn freq(app: &App) -> Freq10 {
    let i = if app.acars.scan { app.acars.pos } else { app.set.acars_freq };
    match FREQS.get(i as usize) {
        Some(&f) => f,
        None if i == SLOT => app.slots[app.active as usize].f,
        None => FREQS[0],
    }
}

impl App {
    /// What the ACARS screen listens to (in AM), while it is open and the receiver can.
    pub fn acars_rx(&self) -> Option<Freq10> {
        let f = freq(self);
        (matches!(self.cur().s, Screen::Acars | Screen::AcarsMsg) && crate::model::bk_receives(f, 2)).then_some(f)
    }
}

// ---- a block ----

/// The record's kind, at [8].
const KIND: u8 = 2;
/// [10]: flags; over them its place in the message.
const BAD: u8 = 1;
const MORE: u8 = 2;
const GAP: u8 = 4;
const PART: u32 = 3;
/// The frame's head (mode, registration, acknowledgement, label, block ID), and what followed it.
const HEAD: usize = 20;
const BODY_AT: usize = 32;
const _: () = assert!(BODY_AT + TEXT_MAX <= DC_REC - 4);

/// The pages, for [`apart`].
const LIST: u8 = 0;
const KEYS: u8 = 1;
const MSG: u8 = 2;

/// Keeps page `P`'s copy of a function its own: the compiler makes one of two that are the same, and what two pages use is in
/// the program flash (tools/pages.py). No instruction: a remark in the assembly.
#[inline(always)]
fn apart<const P: u8>() {
    #[cfg(target_os = "none")]
    // SAFETY: nothing is done
    unsafe {
        core::arch::asm!("@ page {}", const P, options(nomem, nostack, preserves_flags))
    };
}

/// A block as its record: [1] the body's length, [9] characters with wrong parity, [10] flags and place, [11] how often it was
/// heard again, [12] the frequency (3 bytes), [15] the first block's number (its low byte), [16] when (s since the start).
struct Block<const P: u8>([u8; DC_REC]);

impl<const P: u8> Block<P> {
    const NEW: Self = Block([0; DC_REC]);

    #[inline(always)]
    fn is(&self, flag: u8) -> bool {
        self.0[10] & flag != 0
    }
    #[inline(always)]
    fn part(&self) -> usize {
        (self.0[10] >> PART) as usize
    }
    #[inline(always)]
    fn at(&self) -> u32 {
        le32(&self.0, 16)
    }
    /// Its number, the low byte (the log has 32 at most).
    #[inline(always)]
    fn id(&self) -> u8 {
        self.0[4]
    }
    #[inline(always)]
    fn freq(&self) -> Freq10 {
        le32(&self.0, 12) & 0xFF_FFFF
    }
    fn reg(&self) -> &[u8] {
        apart::<P>();
        let r = &self.0[HEAD + 1..HEAD + 8];
        &r[r.iter().take_while(|&&c| c == b'.').count()..]
    }
    #[inline(always)]
    fn label(&self) -> [u8; 2] {
        [self.0[HEAD + 9], self.0[HEAD + 10]]
    }
    #[inline(always)]
    fn block(&self) -> u8 {
        self.0[HEAD + 11]
    }
    /// From a ground station.
    #[inline(always)]
    fn up(&self) -> bool {
        !self.block().is_ascii_digit()
    }
    #[inline(always)]
    fn body(&self) -> &[u8] {
        &self.0[BODY_AT..BODY_AT + (self.0[1] as usize).min(TEXT_MAX)]
    }
    /// A downlink's message number, flight and text.
    #[inline(never)]
    fn fields(&self) -> (&[u8], &[u8], &[u8]) {
        apart::<P>();
        let b = self.body();
        if self.up() {
            return (&[], &[], b);
        }
        let (no, b) = b.split_at(b.len().min(4));
        let (flight, text) = b.split_at(b.len().min(6));
        (no, flight, text)
    }
    /// ACARS-4.3: its text is data for a machine; an H1's kind of it.
    #[inline(never)]
    fn data(&self) -> (bool, Option<[u8; 3]>) {
        apart::<P>();
        let (l, t) = (self.label(), self.fields().2);
        let t = t.strip_prefix(b"- ").unwrap_or(t);
        let sub = match t {
            [b'#', a, b, c, ..] if l == *b"H1" && [a, b, c].iter().all(|x| x.is_ascii_alphanumeric()) => Some([*a, *b, *c]),
            _ => None,
        };
        (sub.is_some() || matches!(&l, b"B6" | b"AA" | b"BA" | b"MA"), sub)
    }
    /// A row of the list: a message's first block; `only` those with text (ACARS-4.2).
    #[inline(never)]
    fn row(&self, only: bool) -> bool {
        apart::<P>();
        self.part() == 0 && (!only || !self.fields().2.is_empty() && !self.data().0)
    }
}

/// The blocks heard since the start, back from the newest: the next, and which record it is.
#[inline(never)]
fn next<const P: u8>(app: &App, back: &mut u32, b: &mut Block<P>) -> Option<u32> {
    apart::<P>();
    while let Some(i) = app.store.log_next(DECODED, back, &mut b.0) {
        if b.0[8] == KIND && app.store.log_new(DECODED, le32(&b.0, 4)) {
            return Some(i);
        }
    }
    None
}

/// How many rows the list has.
#[inline(never)]
fn count<const P: u8>(app: &App) -> usize {
    apart::<P>();
    let (mut back, mut b, mut n) = (0, Block::<P>::NEW, 0);
    while next(app, &mut back, &mut b).is_some() {
        n += b.row(app.set.acars_text) as usize;
    }
    n
}

// ---- the labels ----

/// What a message is said to be besides Ferrite's labels, in their form ("code tag meaning", each NUL-ended).
pub(crate) const MORE_LABELS: &str = "00 AIRL Airline defined\0?? MSG Unknown label\0#D - Aircraft data report\0#C - Fault report\0#M - Flight computer message\0";

/// `code`'s tag and meaning out of a row of them, if it is its.
#[inline(always)]
fn split(r: &[u8], code: [u8; 2], tag: &mut Buf<8>, mean: &mut Buf<48>) -> bool {
    if !r.starts_with(&code) {
        return false;
    }
    let at = 3 + r.iter().skip(3).take_while(|&&c| c != b' ').count();
    tag.set(r.get(3..at).unwrap_or_default());
    mean.set(r.get(at + 1..).unwrap_or_default());
    true
}

/// The list's: out of its own page.
#[inline(never)]
fn list_find(code: [u8; 2], tag: &mut Buf<8>, mean: &mut Buf<48>) -> bool {
    [LABELS, MORE_LABELS].iter().any(|t| t.as_bytes().split(|&c| c == 0).any(|r| split(r, code, tag, mean)))
}

/// The message page's, which has no room for them: from the help texts on the SPI flash.
#[inline(never)]
fn msg_find(code: [u8; 2], tag: &mut Buf<8>, mean: &mut Buf<48>) -> bool {
    let (mut at, mut b) = (0, [0u8; 48]);
    while at < LABELS.len() + MORE_LABELS.len() {
        let r = crate::helptext::labels(at, &mut b).split(|&c| c == 0).next().unwrap_or_default();
        if split(r, code, tag, mean) {
            return true;
        }
        at += r.len() + 1;
    }
    false
}

/// A block's tag, and what it is in words: its label's meaning, or a data report's kind.
#[inline(always)]
fn what<const P: u8>(find: impl Fn([u8; 2], &mut Buf<8>, &mut Buf<48>) -> bool, b: &Block<P>, tag: &mut Buf<8>, mean: &mut Buf<48>) {
    let l = b.label();
    if !find(l, tag, mean) {
        find(if l[0].is_ascii_digit() { *b"00" } else { *b"??" }, tag, mean);
    }
    if let (_, Some(s)) = b.data() {
        let known = matches!(&s, b"DFB" | b"CFB" | b"M1B" | b"M2B");
        if !known || !find([b'#', s[0]], &mut Buf::new(), mean) {
            mean.set(b"data (#");
            mean.push(&s);
            mean.push(b")");
        }
    }
}

/// A label as shown: DEL as `d`.
#[inline(always)]
fn shown(l: [u8; 2]) -> [u8; 2] {
    l.map(|c| if c == DEL { b'd' } else { c })
}

/// The time of day it came, or how long ago without a clock.
#[inline(always)]
fn when<const P: u8>(app: &App, b: &Block<P>, ago: &str) -> Buf<16> {
    let (mut t, age_s) = (Buf::new(), (app.now / 1000).wrapping_sub(b.at()));
    match app.clock() {
        Some(now) => mmss(&mut t, (now as u32 + 1440 - age_s / 60 % 1440) % 1440),
        None => {
            age(&mut t, age_s);
            t.push(ago.as_bytes());
        }
    }
    t
}

// ---- heard ----

/// A frame's bytes after SOH as a record (Ferrite's acars::parse): what can't be drawn as spaces; and its CRC. None: not a
/// frame's shape.
fn read(f: &[u8]) -> Option<(Block<KEYS>, u16)> {
    let c = |i: usize| f.get(i).map(|x| x & 0x7F);
    let from = 12 + (c(12)? == STX) as usize;
    let end = (from..f.len()).find(|&i| from == 12 || matches!(f[i] & 0x7F, ETX | ETB))?;
    let crc = u16::from_le_bytes([*f.get(end + 1)?, *f.get(end + 2)?]);
    if !matches!(c(end)?, ETX | ETB) || end - from > TEXT_MAX {
        return None;
    }
    let mut r = Block::NEW;
    (r.0[1], r.0[8]) = ((end - from) as u8, KIND);
    r.0[9] = f[..=end].iter().filter(|x| x.count_ones() % 2 == 0).count() as u8;
    r.0[10] = if crc16(&f[..=end]) != crc { BAD } else { 0 } | if c(end)? == ETB { MORE } else { 0 };
    for (i, &x) in f[..12].iter().chain(&f[from..end]).enumerate() {
        let x = x & 0x7F;
        // (the acknowledgement's NAK and the label's DEL mean something)
        r.0[HEAD + i] = if x >= b' ' && x < DEL || x == b'\n' || matches!(i, 8..=10) { x } else { b' ' };
    }
    Some((r, crc))
}

/// A frame the decoder read, while its screen is open: into the log, joined to the message it continues, or dropped as a copy
/// (ACARS-2.3, 2.4, 4.1; Ferrite's acars::Log).
#[inline(never)]
pub(crate) fn heard(app: &mut App, f: &[u8]) {
    let Some((mut r, crc)) = read(f) else { return };
    let (now, only) = (app.now / 1000, app.set.acars_text);
    // ACARS-12: the scan stays a while
    let a = &mut app.acars;
    (a.held, a.base, a.mark) = (true, app.now, app.now);
    if !r.is(BAD) {
        if a.recent.iter().any(|&(c, t)| c == crc && t != 0 && now.wrapping_sub(t).wrapping_add(1) <= DUP_S) {
            return;
        }
        a.recent[a.recent_at as usize % 8] = (crc, now | 1);
        a.recent_at = a.recent_at.wrapping_add(1);
    }
    let fr = freq(app).to_le_bytes();
    r.0[12..15].copy_from_slice(&fr[..3]);
    r.0[16..20].copy_from_slice(&now.to_le_bytes());
    let (mut back, mut b, mut rows) = (0, Block::<KEYS>::NEW, 0u16);
    let (mut first, mut last, mut again, mut part) = (true, true, None, None);
    // a copy of this block in the list and whether this one is better; the messages that go on after their first block
    let (mut copy, mut long) = (None, 0u32);
    while let Some(i) = next(app, &mut back, &mut b) {
        let old = now.wrapping_sub(b.at());
        // a block with a bad CRC stands alone: its fields can't be trusted
        let good = !r.is(BAD) && !b.is(BAD);
        let ((no, flight, text), (no1, flight1, text1)) = (r.fields(), b.fields());
        if b.0[HEAD..HEAD + 8] == r.0[HEAD..HEAD + 8] {
            let (same, up) = (b.label() == r.label(), b.up());
            let joins = good && up == r.up() && if up { same } else { no.get(..3) == no1.get(..3) && flight == flight1 };
            // a text-less row like its aircraft's newest one: that one counted into this
            if first && good && same && up == r.up() && flight == flight1 && text.is_empty() && text1.is_empty() && b.part() == 0 && !b.is(MORE) && !r.is(MORE) {
                again = Some((i, rows, b.0[11].saturating_add(1)));
            }
            first = false;
            // the message it goes on with: the newest it could, if that one waits for more
            if joins && last {
                last = false;
                if b.is(MORE) && old < JOIN_S {
                    let gap = !up && no.get(3).copied() != no1.get(3).map(|c| c.wrapping_add(1));
                    let k = ((b.part() + 1).min(PARTS) as u8) << PART | if gap { GAP } else { 0 };
                    part = Some((if b.part() == 0 { b.id() } else { b.0[15] }, k));
                }
            }
        }
        // ACARS-2.6 (ferrite#853): a downlink's block heard twice, one of them or both with a bad CRC: one row, the better one's
        if copy.is_none()
            && !good
            && !no.is_empty()
            && !b.up()
            && no == no1
            && b.label() == r.label()
            && b.0[HEAD + 1..HEAD + 8] == r.0[HEAD + 1..HEAD + 8]
            && old < DUP_S
            && b.part() == 0
            && long >> (b.id() % 32) & 1 == 0
            && (b.is(BAD) || !b.is(MORE) || old >= JOIN_S)
        {
            let better = if r.is(BAD) != b.is(BAD) { b.is(BAD) } else { r.0[9] < b.0[9] };
            copy = Some((i, if b.row(only) { rows } else { u16::MAX }, better));
        }
        if b.part() > 0 {
            long |= 1 << (b.0[15] % 32);
        }
        rows += b.row(only) as u16;
    }
    if let Some((id, k)) = part {
        (again, r.0[15]) = (None, id);
        r.0[10] |= k;
    } else if let (None, Some((i, at, better)), true) = (again, copy, r.is(BAD) || !r.is(MORE)) {
        if !better {
            return;
        }
        again = Some((i, at, 0));
    }
    if let Some((i, _, times)) = again {
        r.0[11] = times;
        let _ = app.store.log_mark(DECODED, i, GONE); // (first: the new one may take its sector)
    }
    if app.store.log_add(DECODED, &mut r.0).is_err() {
        return;
    }
    // the list's cursor stays on its message (on the newest, when it is there), an open page on its own
    let (msg, n) = (app.cur().s == Screen::AcarsMsg, count::<KEYS>(app).max(1) as u16);
    app.part = true;
    app.full |= msg && (r.part() > 0 || again.is_some());
    let Some(l) = app.nav[..app.depth].iter_mut().find(|n| n.s == Screen::Acars) else { return };
    let was = l.sel;
    if r.row(only) {
        match again {
            Some((_, p, _)) if p == was => l.sel = 0,
            Some((_, p, _)) if p < was => {}
            _ => l.sel += (was > 0 || msg) as u16,
        }
    }
    l.sel = l.sel.min(n - 1);
    if l.top > 0 {
        l.top = (l.top + l.sel).saturating_sub(was);
    }
    l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let msg = app.cur().s == Screen::AcarsMsg;
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let (d, line, end) = (if k == Key::Up { -1 } else { 1 }, app.acars.line, app.acars.end.get());
            if msg && if d < 0 { line > 0 } else { line < end } {
                (app.acars.line, app.part) = ((line as i32 + d) as u16, true);
            } else if !msg || matches!(ev, Ev::Down(_)) {
                let n = count::<KEYS>(app) as i32;
                if let Some(l) = app.nav[..app.depth].iter_mut().find(|k| n > 0 && k.s == Screen::Acars) {
                    l.sel = (l.sel as i32 + d).rem_euclid(n) as u16;
                    l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
                    (app.acars.line, app.part) = (0, true);
                    app.full |= msg;
                }
            }
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ if msg => {}
        Ev::Short(Key::Menu) if count::<KEYS>(app) > 0 => {
            app.acars.line = 0;
            app.go(Screen::AcarsMsg);
        }
        // ACARS-3: the next frequency, the active slot's after the last; a scan ends
        Ev::Short(Key::Hash) => {
            app.set.acars_freq = if app.set.acars_freq >= SLOT { 0 } else { app.set.acars_freq + 1 };
            (app.acars.scan, app.dirty, app.part, app.hints_dirty) = (false, true, true, true);
        }
        // ACARS-12
        Ev::Short(Key::Side2) => {
            let a = &mut app.acars;
            (a.scan, a.pos, a.held, a.base, a.mark) = (!a.scan, 0, false, app.now, app.now);
            (app.part, app.hints_dirty) = (true, true);
        }
        // ACARS-4.2
        Ev::Short(Key::Star) => {
            (app.set.acars_text, app.dirty) = (!app.set.acars_text, true);
            app.set_sel(0);
        }
        _ => {}
    }
}

// ---- the list ----

/// ACARS-12: a scan stays on a frequency [`SCAN_DWELL_MS`], while there is a signal (up to [`SCAN_OPEN_MAX_MS`] without a frame),
/// and [`SCAN_HOLD_MS`] after a frame. It waits while a message is being read.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    let (now, open, on) = (app.now, app.live.scope.open, app.decoder() == crate::decoders::Kind::Acars);
    let a = &mut app.acars;
    if now / 1000 != a.sec {
        (a.sec, app.live_dirty) = (now / 1000, true);
    }
    if !a.scan || !on || open && now.wrapping_sub(a.base) < SCAN_OPEN_MAX_MS {
        a.mark = now;
    } else if now.wrapping_sub(a.mark) >= if a.held { SCAN_HOLD_MS } else { SCAN_DWELL_MS } {
        (a.pos, a.held, a.base, a.mark) = ((a.pos + 1) % FREQS.len() as u8, false, now, now);
        app.part = true;
    }
}

/// ACARS-4.
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let (now, nav, only, scan, f) = (app.now / 1000, app.cur(), app.set.acars_text, app.acars.scan, freq(app));
    let (mut back, mut b) = (0, Block::<LIST>::NEW);
    // without a clock the list shows ages: by the second for the first minute
    let young = next(app, &mut back, &mut b).is_some() && now.wrapping_sub(b.at()) < 60;
    let time = match app.clock() {
        Some(_) => 0,
        None if young => now,
        None => now / 60,
    };
    // ACARS-3, 3.1, 12: what the receiver does
    let slot = app.set.acars_freq == SLOT && !scan;
    let state: u8 = match () {
        _ if slot && !OWN_RANGE.contains(&f) => 0,
        _ if app.decoder() != crate::decoders::Kind::Acars => 1,
        _ if app.live.scope.open => 2,
        _ if scan => 3,
        _ => 4,
    };
    let seen = time << 3 | state as u32;
    if app.acars.seen.replace(seen) == seen && d == Draw::Live {
        return;
    }
    let (top, n) = (nav.top as usize, count::<LIST>(app));
    let mut l = Buf::<48>::new();
    let mut of = if only { " text" } else if n == 1 { " msg" } else { " msgs" };
    if slot {
        l.push(&[b'S', b'l', b'o', b't', b' ', b'A' + app.active % 3, b' ']);
        of = ""; // (no room beside "not airband")
    }
    l.push(w::freq3(f).as_bytes());
    let _ = uwrite!(l, "{} \u{b7} {}{}", if slot { "" } else { " AM" }, n, of);
    header(lcd, l.as_bytes(), ["not airband", "not listening", "receiving", "scanning", "listening"][state as usize % 5].as_bytes());
    let (mut y, mut i) = (LIST_Y, 0);
    back = 0;
    while i < top + SHOWN && next(app, &mut back, &mut b).is_some() {
        if !b.row(only) {
            continue;
        }
        i += 1;
        if i <= top {
            continue;
        }
        let ((_, flight, text), bad) = (b.fields(), b.is(BAD));
        let (mut sub, mut name, mut tag) = (Buf::<64>::new(), Buf::<48>::new(), Buf::<8>::new());
        what(list_find, &b, &mut tag, &mut name);
        if bad {
            sub.push("CRC bad \u{b7} ".as_bytes());
        }
        if b.data().0 {
            // ACARS-4.3: a data report: its kind and size, not its hex
            sub.push(name.as_bytes());
            let _ = uwrite!(sub, " \u{b7} {} chars", text.len());
        } else if !text.is_empty() {
            for &c in text.trim_ascii_start().iter().take(48) {
                sub.push(&[c.max(b' ')]);
            }
        } else if flight.is_empty() {
            if b.up() {
                sub.push("from ground \u{b7} ".as_bytes());
            }
            sub.push(name.as_bytes());
        } else {
            for v in [&flight[..flight.len().min(2)], " \u{b7} ".as_bytes(), b.reg()] {
                sub.push(v);
            }
        }
        // ACARS-4.1: a repeat's count before its label
        let mut lab = Buf::<16>::new();
        if b.0[11] > 0 {
            let _ = uwrite!(lab, "{}x ", b.0[11] as u16 + 1);
        }
        lab.push(&shown(b.label()));
        let t = when(app, &b, "");
        let title = if flight.is_empty() { b.reg() } else { flight };
        row2(lcd, y, &Row2 { tag: tag.as_bytes(), title, big: true, right: t.as_bytes(), sub: sub.as_bytes(), sub_c: if bad { RED } else { 0 }, sub_right: lab.as_bytes(), selected: i - 1 == nav.sel as usize, ..Row2::default() }, cue2(top, n));
        y += ROW2_H;
    }
    end2(lcd, y, if only { b"No messages with text: * shows all" } else { b"No messages yet" });
}

// ---- a message ----

/// The text of the message whose blocks are at `at` (their places back from the newest, plus 1), wrapped on words and at its line
/// feeds: `f(k, line)` for each line. How many.
fn lines(app: &App, at: &[u8; PARTS], f: &mut dyn FnMut(i32, &[u8])) -> i32 {
    let (mut b, mut l, mut n, mut k) = (Block::<MSG>::NEW, [0u8; 64], 0, 0);
    for &i in at.iter().filter(|&&i| i > 0) {
        if app.store.log_next(DECODED, &mut (i as u32 - 1), &mut b.0).is_none() {
            continue;
        }
        for &c in b.fields().2 {
            if c == b'\n' {
                let t = l[..n].trim_ascii_end();
                if n == 0 || !t.is_empty() {
                    f(k, t);
                    k += 1;
                }
                n = 0;
                continue;
            }
            l[n] = c;
            n += 1;
            if n == l.len() || text4_width(&l[..n], &BODY) > WIDE {
                let cut = l[..n].iter().rposition(|&c| c == b' ').filter(|&p| p > 0).unwrap_or(n - 1);
                f(k, &l[..cut]);
                k += 1;
                let from = cut + (l[cut] == b' ') as usize;
                l.copy_within(from..n, 0);
                n -= from;
            }
        }
    }
    let t = l[..n].trim_ascii_end();
    if !t.is_empty() {
        f(k, t);
        k += 1;
    }
    k
}

/// The parts of a line, one after another.
#[inline(never)]
fn join(b: &mut Buf<48>, v: &[&[u8]]) {
    v.iter().for_each(|t| b.push(t));
}

/// " · 3 blocks".
#[inline(never)]
fn plus(b: &mut Buf<48>, n: u32, of: &str) {
    let _ = uwrite!(b, " \u{b7} {}{}", n, of);
}

const DOT: &[u8] = " \u{b7} ".as_bytes();

/// ACARS-7: one message.
#[inline(never)]
pub(crate) fn msg_draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let mut sel = app.nav[..app.depth].iter().find(|n| n.s == Screen::Acars).map_or(0, |l| l.sel);
    let (mut back, mut m) = (0, Block::<MSG>::NEW);
    loop {
        if next(app, &mut back, &mut m).is_none() {
            return end2(lcd, LIST_Y, b"No such message");
        }
        if m.row(app.set.acars_text) {
            if sel == 0 {
                break;
            }
            sel -= 1;
        }
    }
    // its other blocks: all later than it
    let first = back;
    let (mut at, mut blocks, mut parity, mut gap, mut cut, mut last) = ([0u8; PARTS], 1, m.0[9] as u32, false, false, (0, m.is(MORE)));
    at[0] = back as u8;
    let mut b = Block::<MSG>::NEW;
    back = 0;
    while back < first && next(app, &mut back, &mut b).is_some() {
        let k = b.part();
        if k == 0 || b.0[15] != m.id() {
            continue;
        }
        (blocks, parity) = (blocks + 1, parity + b.0[9] as u32);
        gap |= b.is(GAP);
        if k >= last.0 {
            last = (k, b.is(MORE));
        }
        match at.get_mut(k) {
            Some(a) => *a = back as u8,
            None => cut = true,
        }
    }
    gap |= last.1; // its last block isn't in
    let ((no, flight, text), up) = (m.fields(), m.up());
    // ACARS-7.1: a ground station's squitter names an airport: "02XS", its IATA and its ICAO code
    let sq = m.label() == *b"SQ";
    let port = text.get(4..11).filter(|t| sq && t.iter().all(|c| c.is_ascii_uppercase()));
    let title = port.map_or(if flight.is_empty() { m.reg() } else { flight }, |p| &p[3..]);
    let who = if up { b"From a ground station" } else if flight.is_empty() { &[][..] } else { m.reg() };
    let (mut chip, mut name) = (Buf::<48>::new(), Buf::<48>::new());
    what(msg_find, &m, &mut Buf::new(), &mut name);
    join(&mut chip, &[&shown(m.label()), DOT, name.as_bytes()]);
    let chip = w::fit(chip.as_bytes(), &BODY_B, 210);
    let cw = text4_width(chip, &BODY_B) + 12;
    banded(lcd, 0, 20, W, 70, BG, |lcd| {
        lcd.text4(8, 42, title, &TITLE, if m.is(BAD) { RED } else { TEXT }, BG);
        lcd.text4(8, 61, who, &BODY, SUB, BG);
        lcd.text4(14, 80, chip, &BODY_B, BLUE, BG);
        lcd.frame_r(8, 67, cw, 17, 1, BLUE);
        lcd.fill(0, 89, W, 1, LINE);
    });
    let mut v = [Buf::<48>::new(); 5];
    match (port, flight.get(..2)) {
        (Some(p), _) => join(&mut v[0], &[&p[..3], DOT, &p[3..]]),
        (_, Some(c)) if !sq => join(&mut v[0], &[c, b" (not in the table)"]),
        _ => v[0].push(b"-"),
    }
    join(&mut v[1], &[if up { b"ground" } else { b"aircraft" }, DOT, b"block ", &[m.block()]]);
    v[2].push(if no.is_empty() { b"-" } else { no });
    if blocks > 1 {
        plus(&mut v[2], blocks, " blocks");
    }
    join(&mut v[3], &[when(app, &m, " ago").as_bytes(), DOT, w::freq3(m.freq()).as_bytes()]);
    if m.0[11] > 0 {
        plus(&mut v[3], m.0[11] as u32 + 1, "x");
    }
    let (check, colour): (&[u8], _) = match () {
        _ if m.is(BAD) => (b"CRC bad", RED),
        _ if gap => (b"blocks missing", AMBER),
        _ if cut => (b"text cut", AMBER),
        _ => (b"CRC ok", TEXT),
    };
    v[4].push(check);
    if parity > 0 {
        plus(&mut v[4], parity, " parity");
    }
    join(&mut v[4], &[DOT, b"mode ", &m.0[HEAD..HEAD + 1]]);
    if m.0[HEAD + 8] != NAK {
        join(&mut v[4], &[DOT, b"ack ", &m.0[HEAD + 8..HEAD + 9]]);
    }
    let names = [if sq { "Airport" } else { "Airline" }, "From", "Message", "Heard", "Check"];
    let mut y = 90;
    for (k, (l, v)) in names.iter().zip(&v).enumerate() {
        let h = w::kv_h(&w::KV_DETAIL, v.as_bytes(), 0);
        w::kv(lcd, y, h, &w::KV_DETAIL, l.as_bytes(), v.as_bytes(), if k == 4 { colour } else { TEXT }, false, w::Cue::default());
        y += h;
    }
    // the text, from the line scrolled to
    let (y, skip) = (y + 6, app.acars.line as i32);
    let rows = ((w::HINT_Y - 2 - y) / LINE_H).max(1);
    let mut put = |k: i32, t: &[u8], c: u16| {
        if (skip..skip + rows).contains(&k) {
            let y = y + (k - skip) * LINE_H;
            w::field(lcd, 8, WIDE, y, y + LINE_H, y + 13, t, &w::st(&BODY, c, BG, Align::Left));
        }
    };
    let total = lines(app, &at, &mut |k, t| put(k, t, TEXT));
    if total == 0 {
        put(0, b"No text", DIM);
    }
    (total.max(1)..skip + rows).for_each(|k| put(k, b"", TEXT));
    app.acars.end.set((total - rows).max(0) as u16);
    if total > rows {
        w::Cue::new(y, rows * LINE_H, skip as u32, rows as u32, total as u32).draw(lcd);
    }
}

#[cfg(not(target_os = "none"))]
impl App {
    /// The tests' and the simulator's: how many messages the list has.
    pub fn acars_rows(&self) -> usize {
        count::<LIST>(self)
    }
}
