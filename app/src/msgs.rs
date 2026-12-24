//! APRS messages (MENU 0 5 2; Ferrite's C5, C6 and A16, APRS-6 and APRS-13): what came to us and what we sent, newest
//! first; one opened, MENU replies; # writes a new one. One that comes in while home shows opens over it, as Ferrite's card.
//! And APRS mode's hold on slot C (0 5 3, APRS-15, APRS-19). The rules on the air are [`crate::aprs`]'s.
//!
//! The messages are records in the SPI flash ([`crate::store::MESSAGES`]), read from there as they are shown: the radio's list
//! and Console's Messages (link.rs) are the same ones, and they are there after a power-off.
use crate::aprs::{Call, Got, Rx, State, FRAME_MAX, TEXT as LEN};
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::store::{le32, MESSAGES, MS_REC};
use crate::text::{self, TextFor};
use crate::{tx, App, Note, Screen};
use ferrite_ui::fonts::{BODY, BODY_B, MENU, TITLE};
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Slot C, which APRS mode takes.
pub(crate) const C: usize = 2;
const SHOWN: usize = ROWS2;

/// A record: the state byte's bits, each cleared when it happens: read (one to us) or acknowledged (one of ours); refused;
/// stopped. [8] the flags, [9] the callsign's length, [10] the callsign, [20] the time of day, [24] the time since that
/// start, [TEXT_AT] the text.
const SEEN: u8 = 2;
const REFUSED: u8 = 4;
const STOPPED: u8 = 8;
const TEXT_AT: usize = 28;
const _: () = assert!(TEXT_AT + LEN <= MS_REC - 4);
/// The flags: to us; and to everyone (CQ, QST, ALL).
pub(crate) const IN: u8 = 1;
const ALL: u8 = 2;

/// A message's state: Ferrite's numbers (LINK-44).
pub(crate) mod st {
    pub const NEW: u8 = 0;
    pub const READ: u8 = 1;
    pub const WAITING: u8 = 2;
    pub const ACKED: u8 = 3;
    pub const TRYING: u8 = 4;
    pub const FAILED: u8 = 5;
    pub const REJECTED: u8 = 6;
    pub const STOPPED: u8 = 7;
}

#[derive(Clone, Copy)]
pub(crate) struct Msg {
    /// Where its record is.
    i: u32,
    b0: u8,
    pub flags: u8,
    pub peer: Call,
    pub text: Buf<LEN>,
    seq: u32,
    utc: u32,
    at: u32,
}

/// The stations heard since the start, the newest first (Ferrite's heard list, as far as home's card shows it), and how many;
/// one that has gone from the end of the list and is heard again counts again.
pub(crate) struct Stations {
    pub n: u16,
    pub list: [(Call, u32); 24],
}

impl Stations {
    fn hear(&mut self, call: &Call, now_s: u32) {
        let known = self.list.iter().position(|s| s.0 == *call);
        self.n = self.n.saturating_add(known.is_none() as u16);
        self.list[..=known.unwrap_or(23)].rotate_right(1);
        self.list[0] = (*call, now_s);
    }
}

/// The messages' pages, and APRS mode's own state.
pub(crate) struct Msgs {
    /// Who the message being written is to.
    pub to: Call,
    /// Slot C as it was before APRS mode took it.
    pub own: Option<Slot>,
    /// Seconds since the start, and when the last began.
    pub s: u32,
    at: u32,
    pub stations: Stations,
    /// Messages to us not opened yet, and whether that is counted.
    pub unread: u8,
    counted: bool,
}

impl Msgs {
    pub const fn new() -> Self {
        Msgs { to: Buf::new(), own: None, s: 0, at: 0, stations: Stations { n: 0, list: [(Buf::new(), 0); 24] }, unread: 0, counted: false }
    }
}

/// The next message from `back` on, newest first (0 the newest).
pub(crate) fn next(app: &App, back: &mut u32) -> Option<Msg> {
    let mut b = [0u8; MS_REC];
    let i = app.store.log_next(MESSAGES, back, &mut b)?;
    let (n, p) = ((b[1] as usize).min(LEN), (b[9] as usize).min(10));
    Some(Msg { i, b0: b[0], flags: b[8], peer: Buf::from(&b[10..10 + p]), text: Buf::from(&b[TEXT_AT..TEXT_AT + n]), seq: le32(&b, 4), utc: le32(&b, 20), at: le32(&b, 24) })
}

/// The newest one `is` is true for.
pub(crate) fn find(app: &App, is: &mut dyn FnMut(&Msg) -> bool) -> Option<Msg> {
    let mut back = 0;
    while let Some(m) = next(app, &mut back) {
        if is(&m) {
            return Some(m);
        }
    }
    None
}

/// How many `is` is true for.
fn count(app: &App, is: fn(&Msg) -> bool) -> u16 {
    let mut n = 0;
    find(app, &mut |m| {
        n += is(m) as u16;
        false
    });
    n
}

pub(crate) fn held(app: &App) -> u16 {
    count(app, |_| true)
}

/// Its state, and how often it has been sent. One of ours that nothing more is tried with has failed.
pub(crate) fn state(app: &App, m: &Msg) -> (u8, u8) {
    let is = |bit: u8| m.b0 & bit == 0;
    let s = match m.flags {
        0 if is(SEEN) => st::ACKED,
        0 if is(REFUSED) => st::REJECTED,
        0 if is(STOPPED) => st::STOPPED,
        0 => match app.aprs.tries(m.peer.as_bytes(), m.text.as_bytes()) {
            None => st::FAILED,
            Some(0) => st::WAITING,
            Some(n) => return (st::TRYING, n),
        },
        IN if !is(SEEN) => st::NEW,
        _ => st::READ,
    };
    (s, 0)
}

/// How long ago, in seconds ([`ferrite_app::data::AGO_UNKNOWN`] when nothing says).
pub(crate) fn ago(app: &App, m: &Msg) -> u32 {
    app.ago(MESSAGES, m.seq, m.utc, m.at)
}

fn mark(app: &mut App, m: &Msg, bit: u8) {
    if m.b0 & bit != 0 {
        let _ = app.store.log_mark(MESSAGES, m.i, m.b0 & !bit);
        changed(app);
    }
}

/// Off the radio.
pub(crate) fn delete(app: &mut App, m: &Msg) {
    let _ = app.store.log_mark(MESSAGES, m.i, 0);
    changed(app);
}

/// Every one to us from `peer` (any station: empty) is read: how many were not.
pub(crate) fn read_all(app: &mut App, peer: &[u8]) -> u8 {
    let mut n = 0;
    while let Some(m) = find(app, &mut |m| state(app, m).0 == st::NEW && (peer.is_empty() || m.peer.as_bytes().eq_ignore_ascii_case(peer))) {
        mark(app, &m, SEEN);
        n += 1;
        if n == u8::MAX {
            break; // (a flash that takes nothing would go on for ever)
        }
    }
    n
}

/// APRS-13.1: one of ours still being tried stops.
pub(crate) fn stop(app: &mut App, to: &[u8], text: &[u8]) -> bool {
    let Some(m) = find(app, &mut |m| matches!(state(app, m).0, st::WAITING | st::TRYING) && m.peer.as_bytes().eq_ignore_ascii_case(to) && m.text.as_bytes() == text) else { return false };
    app.aprs.cancel(m.peer.as_bytes(), text);
    mark(app, &m, STOPPED);
    true
}

/// The messages are other than they were drawn.
fn changed(app: &mut App) {
    app.msgs.counted = false;
    app.part |= matches!(app.cur().s, Screen::Msgs | Screen::Msg);
}

impl App {
    /// APRS mode is on (0 5 3): slot C is the APRS slot.
    pub fn aprs_on(&self) -> bool {
        self.set.aprs_mode
    }

    /// The receiver's home is the APRS slot, the active one looked at from there (Ferrite's "APRS first"); not while a scan,
    /// the active slot's monitor or the watch's pause has it, nor while the active slot is the SI4732's (broadcast, HF): the
    /// two chips share the speaker's line, and the packets' noise would be heard over it.
    pub fn aprs_home(&self) -> bool {
        let sl = &self.slots[self.active as usize];
        let free = self.active as usize == C || self.monitor() & 1 << self.active == 0 && !sl.hf() && sl.mode != 6;
        self.aprs_on() && self.msgs.own.is_some() && !self.scan.on && self.paused_until.is_none() && free
    }

    /// Our callsign and SSID on the air: empty with no callsign, or one AX.25 can't carry (over 6).
    pub(crate) fn me(&self) -> Call {
        let (c, ssid) = (self.call(), self.vals[Item::Ssid as usize]);
        let mut b = Buf::new();
        if (1..=6).contains(&c.len()) && c.iter().all(u8::is_ascii_alphanumeric) {
            b.push(c);
            if ssid > 0 {
                let _ = ufmt::uwrite!(b, "-{}", ssid);
            }
        }
        b
    }

    /// A packet the radio heard on the APRS slot (its check was right).
    pub fn packet(&mut self, frame: &[u8]) {
        let me = self.me();
        if !self.aprs_on() {
            return;
        }
        if let Some(rx) = self.aprs.receive(frame, me.as_bytes(), self.msgs.s) {
            self.msgs.stations.hear(&rx.from, self.msgs.s);
            got(self, &rx);
        }
    }

    /// The APRS channel is clear and nothing is keyed: the frame to send now, if one is due. The radio sends it with no
    /// more questions, so what stops a transmission is asked here.
    pub fn packet_due(&mut self, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        if !self.aprs_on() || self.keyed() || !self.aprs.due(self.msgs.s) {
            return None;
        }
        if tx::refusal_for(self, C, false, true).is_some() {
            self.aprs.quiet();
            return None;
        }
        let me = self.me();
        let n = self.aprs.next(me.as_bytes(), self.msgs.s, out);
        self.part |= matches!(self.cur().s, Screen::Msgs | Screen::Msg);
        n
    }

    /// How many messages there are.
    pub fn held_messages(&self) -> u16 {
        held(self)
    }

    /// It went out, `ms` on the air; or why the radio didn't send it.
    pub fn packet_sent(&mut self, r: Result<u32, &'static str>) {
        match r {
            Ok(ms) => crate::over::sent(self, ms),
            Err(why) => say(self, b"Not sent", why.as_bytes()),
        }
    }
}

pub(crate) fn tick(app: &mut App) {
    hold_c(app);
    if !app.msgs.counted {
        app.msgs.counted = true;
        app.msgs.unread = count(app, |m| m.flags == IN && m.b0 & SEEN != 0) as u8;
    }
    let dt = app.now.wrapping_sub(app.msgs.at);
    if dt < 1000 {
        return;
    }
    (app.msgs.at, app.msgs.s) = (app.now.wrapping_sub(dt % 1000), app.msgs.s.wrapping_add(dt / 1000));
    let me = app.me();
    while let Some((peer, _)) = app.aprs.failed(me.as_bytes(), app.msgs.s) {
        changed(app);
        say(app, b"Not delivered", peer.as_bytes());
    }
}

/// APRS-15, APRS-19: slot C on the APRS frequency while the mode is on, whatever else would have it; as it was when it ends.
fn hold_c(app: &mut App) {
    let s = &app.slots[C];
    // the bench's image (its power stage locked off) tests on the bench's own frequency
    let f = if crate::DRY { 43_352_500 } else { ferrite_app::aprs::region_freq(tx::region(app)) };
    let held = Slot { f, mode: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, chan: None, ..*s };
    match (app.aprs_on(), app.msgs.own) {
        (true, None) => {
            if app.scan.on && app.active as usize == C {
                crate::scan::stop(app);
            }
            app.msgs.own = Some(app.slots[C]);
            app.slots[C] = held;
            app.off &= !(1 << C);
            app.monitor &= !(1 << C);
            app.mute = app.mute & !(1 << C) | (app.set.aprs_mute as u8) << C;
            let mut b = Buf::<28>::from(b"C on ");
            b.push(w::freq3(held.f).as_bytes());
            say(app, b"APRS mode on", b.as_bytes());
        }
        (false, Some(own)) => {
            app.slots[C] = own;
            app.msgs.own = None;
            app.mute &= !(1 << C);
            app.aprs.quiet();
            // what still waited will not go out by itself later
            app.aprs.stop();
            say(app, b"APRS mode off", b"slot C restored");
        }
        (true, Some(_)) if app.slots[C] != held => {
            app.slots[C] = held;
            say(app, b"Slot C held by", b"APRS mode");
        }
        _ => return,
    }
    app.full = true;
}

fn say(app: &mut App, head: &[u8], body: &[u8]) {
    app.toast = Some(Note { head: Buf::from(head), body: Buf::from(body), until: app.now.wrapping_add(crate::TOAST_MS) });
    app.toast_drawn = false;
}

fn got(app: &mut App, rx: &Rx) {
    let flags = match rx.got {
        Got::Message => IN,
        Got::Notice => IN | ALL,
        Got::Ours(st) => {
            let bit = if st == State::Acked { SEEN } else { REFUSED };
            let open = SEEN | REFUSED | STOPPED;
            if let Some(m) = find(app, &mut |m| m.flags == 0 && m.b0 & open == open && m.peer == rx.from && m.text == rx.text) {
                mark(app, &m, bit);
            }
            // APRS-34 (an ack only moves the state)
            if st == State::Rejected {
                say(app, b"Rejected by", rx.from.as_bytes());
            }
            return;
        }
        Got::Heard | Got::Copy => return,
    };
    let kept = add(app, &rx.from, &rx.text, flags);
    app.light();
    if app.vals[Item::Beep as usize] == 1 {
        app.push(Cmd::Beep);
    }
    if kept && flags == IN && app.cur().s == Screen::Home && !app.locked() && !app.keyed() {
        app.go(Screen::Msg);
    } else {
        say(app, rx.from.as_bytes(), rx.text.as_bytes());
    }
}

/// One more, the newest; the page open stays on its message.
fn add(app: &mut App, peer: &Call, text: &Buf<LEN>, flags: u8) -> bool {
    let (mut b, p, t) = ([0u8; MS_REC], peer.as_bytes(), text.as_bytes());
    (b[1], b[8], b[9]) = (t.len() as u8, flags, p.len() as u8);
    b[10..10 + p.len()].copy_from_slice(p);
    b[20..24].copy_from_slice(&app.utc().unwrap_or(0).to_le_bytes());
    b[24..28].copy_from_slice(&app.now.to_le_bytes());
    b[TEXT_AT..TEXT_AT + t.len()].copy_from_slice(t);
    if app.store.log_add(MESSAGES, &mut b).is_err() {
        return false;
    }
    changed(app);
    if app.nav[..app.depth].iter().any(|n| matches!(n.s, Screen::Msgs | Screen::Msg)) {
        step(app, 1);
    }
    true
}

/// The page with the cursor: the list, or a message opened over home.
fn place(app: &App) -> usize {
    (0..app.depth).find(|&i| matches!(app.nav[i].s, Screen::Msgs | Screen::Msg)).unwrap_or(app.depth - 1)
}

/// The message that came while home showed is on its card over home.
fn card(app: &App) -> bool {
    app.cur().s == Screen::Msg && app.depth == 2
}

/// The newest message not opened yet: its sender.
pub(crate) fn new_from(app: &App) -> Call {
    find(app, &mut |m| m.flags == IN && m.b0 & SEEN != 0).map_or(Buf::new(), |m| m.peer)
}

/// The text of the message at the cursor, for the readback.
pub(crate) fn shown(app: &App) -> Buf<LEN> {
    at(app).map_or(Buf::new(), |m| m.text)
}

fn at(app: &App) -> Option<Msg> {
    let mut k = app.nav[place(app)].sel;
    find(app, &mut |_| {
        k = k.wrapping_sub(1);
        k == u16::MAX
    })
}

fn step(app: &mut App, d: i32) {
    let n = held(app) as i32;
    if n > 0 {
        let i = place(app);
        let l = &mut app.nav[i];
        l.sel = (l.sel as i32 + d).rem_euclid(n) as u16;
        l.top = l.top.clamp((l.sel + 1).saturating_sub(SHOWN as u16), l.sel);
        app.part = true;
    }
}

/// The message on the page is read.
fn read(app: &mut App) {
    if let Some(m) = at(app).filter(|m| m.flags != 0) {
        mark(app, &m, SEEN);
    }
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    let open = app.cur().s == Screen::Msg;
    let m = at(app);
    match ev {
        // APRS-6.6: the card over home is the one that came: hold MENU for the rest
        Ev::Long(Key::Menu) if card(app) => {
            read(app);
            app.home();
            app.go(Screen::Msgs);
        }
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) | Ev::Down(Key::Down) | Ev::Repeat(Key::Down) if !card(app) => {
            if open {
                read(app);
            }
            step(app, if ev.key() == Key::Up { -1 } else { 1 });
            if open {
                read(app);
            }
        }
        // (a message opened over home is read once a key says so)
        Ev::Short(Key::Exit) | Ev::Long(Key::Exit) => {
            if open {
                read(app);
            }
            if matches!(ev, Ev::Long(_)) { app.home() } else { app.back() }
        }
        Ev::Short(Key::Menu) if open => {
            read(app);
            if let Some(m) = m {
                compose(app, m.peer.as_bytes());
            }
        }
        Ev::Short(Key::Menu) if m.is_some() => {
            read(app);
            app.go(Screen::Msg);
        }
        Ev::Short(Key::Hash) if !open => compose(app, b""),
        _ => {}
    }
}

/// A message to `to`, or to a callsign typed first.
pub(crate) fn compose(app: &mut App, to: &[u8]) {
    if !crate::TRANSMITS {
        return app.note("Receive only", "this firmware can't transmit");
    }
    app.msgs.to = Buf::from(to);
    text::open(app, if to.is_empty() { TextFor::MsgTo } else { TextFor::MsgText }, b"");
}

pub(crate) fn call_ok(c: &[u8]) -> bool {
    ferrite_app::aprs_live::uaprs::ax25::Address::from_text(c).is_some()
}

/// The callsign typed: the text next.
pub(crate) fn addressed(app: &mut App, to: &[u8]) {
    if call_ok(to) {
        compose(app, to);
    } else if !to.is_empty() {
        app.note("Not a callsign", "6 characters, -0 to -15");
    }
}

/// MENU or PTT on the text (APRS-18): into the queue, or why not, the text staying.
pub(crate) fn send(app: &mut App) {
    let mut t = app.text;
    while let Some((b' ', r)) = t.as_bytes().split_last() {
        t = Buf::from(r);
    }
    let to = app.msgs.to;
    match queue(app, &to, t.as_bytes()) {
        Ok(()) => app.back(),
        Err((head, body)) => {
            app.popup = Some(Note { head: Buf::from(head.as_bytes()), body, until: app.now.wrapping_add(2500) });
            app.full = true;
        }
    }
}

/// A message into the queue, the radio's own or Console's (LINK-45); or why not.
pub(crate) fn queue(app: &mut App, to: &Call, t: &[u8]) -> Result<(), (&'static str, Buf<28>)> {
    let why = if !crate::TRANSMITS {
        ("Receive only", "this firmware can't transmit")
    } else if !app.aprs_on() {
        ("APRS mode is off", "MENU 0 5 3")
    } else if app.call().is_empty() {
        ("No callsign", "MENU 0 8 6 1")
    } else if app.me().is_empty() {
        ("Callsign over 6", "no APRS")
    } else if t.is_empty() {
        ("Nothing to send", "write a message")
    } else if t.iter().any(|c| b"|~{".contains(c) || !(b' '..=b'~').contains(c)) {
        ("Not sent", "APRS can't carry | ~ {")
    } else if let Some(no) = tx::refusal_for(app, C, false, true).filter(|r| r.0 != "Busy") {
        return Err(no);
    } else if !app.aprs.send(to.as_bytes(), t, app.msgs.s) {
        ("Not sent", "4 messages sending")
    } else {
        add(app, to, &Buf::from(t), 0);
        say(app, b"Message queued", to.as_bytes());
        return Ok(());
    };
    Err((why.0, Buf::from(why.1.as_bytes())))
}

/// When it came, "14:10"; with no time set how long ago, "5 min".
fn when(app: &App, m: &Msg) -> Buf<16> {
    let ago = ago(app, m);
    let mut t = Buf::new();
    match app.clock() {
        _ if ago == ferrite_app::data::AGO_UNKNOWN => {}
        Some(now) => mmss(&mut t, (now as u32 + 1440 - ago / 60 % 1440) % 1440),
        None => age(&mut t, ago),
    }
    t
}

/// Its state in Ferrite's words, and the colour.
fn words(app: &App, m: &Msg) -> (Buf<16>, u16) {
    let mut b = Buf::new();
    let (t, c) = match state(app, m) {
        (st::NEW, _) => ("new", BLUE),
        (st::READ, _) => ("", SUB),
        (st::WAITING, _) => ("pending", SUB),
        (st::ACKED, _) => ("acked", GREEN),
        (st::FAILED, _) => ("failed", RED),
        (st::REJECTED, _) => ("rejected", RED),
        (st::TRYING, n) => {
            let _ = ufmt::uwrite!(b, "try {}/5", n);
            ("", AMBER)
        }
        _ => ("cancelled", SUB),
    };
    b.push(t.as_bytes());
    (b, c)
}

/// Its first line in the list and on its page.
fn top_row<'a>(m: &'a Msg, t: &'a Buf<16>) -> Row2<'a> {
    let tag: &[u8] = if m.flags == 0 { b"To" } else if m.flags & ALL != 0 { b"All" } else { b"From" };
    Row2 { tag, title: m.peer.as_bytes(), big: true, right: t.as_bytes(), ..Row2::default() }
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    if app.cur().s == Screen::Msg {
        let Some(m) = at(app) else { return };
        let t = when(app, &m);
        if card(app) {
            // APRS-6.6: over home, as Ferrite's message card
            return ferrite_ui::canvas::banded(lcd, 8, 28, 224, 264, BG, |b| {
                b.fill_r(8, 28, 224, 264, 6, SURFACE);
                b.frame_r(8, 28, 224, 264, 6, LINE);
                w::envelope(b, 22, 42, BLUE);
                b.text4(40, 51, b"Message", &BODY_B, BLUE, SURFACE);
                b.text4_aligned(220, 51, Align::Right, t.as_bytes(), &BODY, SUB, SURFACE);
                b.text4(20, 77, m.peer.as_bytes(), &TITLE, TEXT, SURFACE);
                b.fill(20, 106, 200, 1, LINE);
                w::wrap(b, 20, 200, 112, 284, 128, 18, m.text.as_bytes(), &MENU, TEXT, SURFACE);
            });
        }
        let (ago, (st, c)) = (ago_text(ago(app, &m)), words(app, &m));
        let sent = m.flags == 0;
        // (a received one's second line empty, as Ferrite's)
        let state: (&str, &[u8], u16) = if sent { ("State", st.as_bytes(), c) } else { ("", b"", c) };
        page2(lcd, &Row2 { sub: if sent { b"Sent" } else { b"Received" }, ..top_row(&m, &t) }, &[("Age", ago.as_bytes(), TEXT), state], m.text.as_bytes());
        return;
    }
    let nav = app.cur();
    let (top, n) = (nav.top as usize, held(app) as usize);
    let mut l = Buf::<32>::new();
    let _ = ufmt::uwrite!(l, "{} message{}", n, if n == 1 { "" } else { "s" });
    if app.msgs.unread > 0 {
        let _ = ufmt::uwrite!(l, " \u{b7} {} new", app.msgs.unread);
    }
    header(lcd, l.as_bytes(), b"");
    let mut y = LIST_Y;
    let (mut back, mut i) = (0, 0);
    while let Some(m) = next(app, &mut back).filter(|_| i < top + SHOWN) {
        if i >= top {
            let (t, (st, c)) = (when(app, &m), words(app, &m));
            let r = Row2 { sub: m.text.as_bytes(), sub_c: if c == RED { c } else { 0 }, sub_right: st.as_bytes(), dot: m.flags == IN && m.b0 & SEEN != 0, selected: i == nav.sel as usize, ..top_row(&m, &t) };
            row2(lcd, y, &r, cue2(top, n));
            y += ROW2_H;
        }
        i += 1;
    }
    end2(lcd, y, if app.aprs_on() { b"No messages" } else { b"APRS mode is off: MENU 0 5 3" });
}
