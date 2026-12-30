//! APRS messages (MENU 0 5 2): what came to us and what we sent, their states and what is done with them; the screens are
//! [`crate::chat`]'s. And APRS mode's hold on slot C (0 5 3, APRS-15, APRS-19). The rules on the air are [`crate::aprs`]'s.
//!
//! The messages are records in the SPI flash ([`crate::store::MESSAGES`]), read from there as they are shown: the radio's list
//! and Console's Messages (link.rs) are the same ones, and they are there after a power-off.
use crate::aprs::{self, addressee, Call, Got, Rx, State, FRAME_MAX, TEXT as LEN};
use crate::draw::ROWS2;
use crate::model::*;
use crate::store::{le32, MESSAGES, MS_REC};
use crate::text::{self, TextFor};
use crate::heard::Heard;
use crate::{tx, App, Note, Screen};
use ferrite_app::aprs_traffic::Traffic;
use ferrite_core::liveview::{fnv, FNV0};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Slot C, which APRS mode takes.
pub(crate) const C: usize = 2;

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
pub(crate) const ALL: u8 = 2;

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
    /// Where its record is; and how far back from the newest one, for [next].
    i: u32,
    pub back: u32,
    b0: u8,
    pub flags: u8,
    pub peer: Call,
    pub text: Buf<LEN>,
    pub seq: u32,
    utc: u32,
    at: u32,
}

/// Who may have slot C (DEC-20): one at a time, APRS mode first.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holder {
    Aprs,
    Pager,
}

impl Holder {
    pub(crate) const fn name(self) -> &'static str {
        if matches!(self, Holder::Aprs) { "APRS mode" } else { "Pager" }
    }
}

impl Msg {
    /// To us, and not opened yet.
    pub fn new(&self) -> bool {
        self.flags != 0 && self.b0 & SEEN != 0
    }
}

/// The messages' pages, and APRS mode's own state.
pub(crate) struct Msgs {
    /// Who the message being written is to (or the contact whose name is typed), and who the conversation open is with.
    pub to: Call,
    pub peer: Call,
    /// Slot C as it was before APRS mode took it.
    pub own: Option<Slot>,
    /// What has it now, and on what frequency.
    pub by: Option<(Holder, Freq10)>,
    /// Seconds since the start, and when the last began.
    pub s: u32,
    at: u32,
    pub heard: Heard,
    /// Every packet heard lately (Ferrite's own ring, 1 KB).
    pub traffic: Traffic,
    /// Messages to us not opened yet, and whether that is counted.
    pub unread: u8,
    counted: bool,
    /// KISS's frames sent and heard since it was turned on.
    pub kiss: [u16; 2],
    /// Moves with every change of them (the link's events).
    pub ver: u8,
    /// APRS mode has just come on: for so many passes more.
    pub new: u8,
    /// The number of the message its card waits for home with (APRS-6.6).
    wait: Option<u32>,
}

impl Msgs {
    pub const fn new() -> Self {
        Msgs { to: Buf::new(), peer: Buf::new(), own: None, by: None, s: 0, at: 0, heard: Heard::new(), traffic: Traffic::new(), unread: 0, counted: false, kiss: [0; 2], ver: 0, new: 0, wait: None }
    }
}

/// The next message from `back` on, newest first (0 the newest).
#[inline(never)]
pub(crate) fn next(app: &App, back: &mut u32) -> Option<Msg> {
    let mut b = [0u8; MS_REC];
    let i = app.store.log_next(MESSAGES, back, &mut b)?;
    let back = *back - 1;
    let (n, p) = ((b[1] as usize).min(LEN), (b[9] as usize).min(10));
    Some(Msg { i, back, b0: b[0], flags: b[8], peer: Buf::from(&b[10..10 + p]), text: Buf::from(&b[TEXT_AT..TEXT_AT + n]), seq: le32(&b, 4), utc: le32(&b, 20), at: le32(&b, 24) })
}

/// The newest one `is` is true for. (Its own copy for each question, here and in [pass]: nothing is called through a pointer, which
/// tools/stack_report.py would have to take for any function at all, the cable's under the home screen's card say.)
pub(crate) fn find(app: &App, is: &mut impl FnMut(&Msg) -> bool) -> Option<Msg> {
    let mut back = 0;
    while let Some(m) = next(app, &mut back) {
        if is(&m) {
            return Some(m);
        }
    }
    None
}

/// How many there are; or, `unread`, of those to us not read yet.
fn count(app: &App, unread: bool) -> u16 {
    let mut n = 0;
    find(app, &mut |m| {
        n += (!unread || m.flags == IN && m.b0 & SEEN != 0) as u16;
        false
    });
    n
}

pub(crate) fn held(app: &App) -> u16 {
    count(app, false)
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
    let on = card(app) && at(app).is_some_and(|c| c.i == m.i);
    let _ = app.store.log_mark(MESSAGES, m.i, 0);
    changed(app);
    if on {
        return app.back();
    }
    // the pages stay within what is left; a conversation with nothing in it goes
    let (n, k) = (pass(app, &mut |_, _, _| {}), count_with(app));
    if app.cur().s == Screen::Msg && k == 0 {
        app.back();
    }
    for l in app.nav[..app.depth].iter_mut() {
        match l.s {
            Screen::Msgs => l.sel = l.sel.min(n.saturating_sub(1)),
            Screen::Msg => l.sel = l.sel.min(k.saturating_sub(1)),
            _ => continue,
        }
        l.top = l.top.min(l.sel);
    }
}

pub(crate) fn delete_all(app: &mut App) {
    // (no more than there can be: a flash that takes nothing would go on for ever)
    for _ in 0..held(app) {
        if let Some(m) = find(app, &mut |_| true) {
            delete(app, &m);
        }
    }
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
    app.msgs.ver = app.msgs.ver.wrapping_add(1);
    app.part |= matches!(app.cur().s, Screen::Msgs | Screen::Msg);
}

impl App {
    /// APRS mode or KISS is on (0 5 3): slot C is the APRS slot.
    pub fn aprs_on(&self) -> bool {
        (self.set.aprs_mode || self.kiss_set()) && !self.low_power()
    }

    /// APRS-22: without APRS mode, the active slot on a channel with the APRS mark: the packets it hears are decoded, into the
    /// stations heard and the messages. Nothing is sent for it: that is APRS mode's. Not while a scan runs.
    pub fn aprs_mark(&self) -> bool {
        let sl = &self.slots[self.active as usize];
        sl.chan.is_some() && sl.marks & APRS_MARK != 0 && sl.mode < 2 && self.off & 1 << self.active == 0 && self.holder().is_none() && !self.low_power() && !self.scan.on && !self.sat_on() && !self.hunting()
    }

    /// APRS mode is on, but what the decoder gives now it heard before that, on a channel with the APRS mark: nothing may go out for it.
    pub(crate) fn aprs_new(&self) -> bool {
        self.aprs_on() && (self.msgs.new > 0 || self.msgs.by.is_none_or(|b| b.0 != Holder::Aprs))
    }

    /// Who has slot C; nobody in Low Power Mode (PWR-24).
    pub(crate) fn holder(&self) -> Option<Holder> {
        if self.aprs_on() {
            Some(Holder::Aprs)
        } else {
            (self.set.pocsag_on && !self.low_power()).then_some(Holder::Pager)
        }
    }

    /// The receiver's home is slot C, APRS mode's or the pager's, the active one looked at from there (Ferrite's "APRS
    /// first"); not when it is off (HOME-15.3), nor while a scan, the active slot's monitor or the watch's pause has it, nor
    /// while the active slot is the SI4732's (broadcast, HF): the two chips share the speaker's line, and the packets' noise
    /// would be heard over it.
    pub fn aprs_home(&self) -> bool {
        let sl = &self.slots[self.active as usize];
        let free = self.active as usize == C || self.monitor() & 1 << self.active == 0 && !sl.hf() && sl.mode != 6;
        self.msgs.by.is_some() && self.off & 1 << C == 0 && !self.scan.on && self.paused_until.is_none() && !self.sat_on() && free
    }

    /// Our callsign and SSID on the air: empty with no callsign, one AX.25 can't carry (over 6), or while KISS's app sends.
    pub(crate) fn me(&self) -> Call {
        let (c, ssid) = (self.call(), self.vals[Item::Ssid as usize]);
        let mut b = Buf::new();
        if !self.kiss_set() && (1..=6).contains(&c.len()) && c.iter().all(u8::is_ascii_alphanumeric) {
            b.push(c);
            if ssid > 0 {
                let _ = ufmt::uwrite!(b, "-{}", ssid);
            }
        }
        b
    }

    /// A packet the radio heard on the APRS slot, or on a channel with the APRS mark (its check was right).
    pub fn packet(&mut self, frame: &[u8]) {
        let on = self.aprs_on();
        if !on && !self.aprs_mark() {
            return;
        }
        if let Some(asked) = self.job(Screen::AprsIn, frame, &mut []) {
            crate::keep::before(self);
            self.job(Screen::AprsHeard, frame, &mut []);
            self.job(Screen::AprsTraffic, frame, &mut []);
            if on && asked > 0 {
                self.job(Screen::AprsAsk, frame, &mut []);
            }
        }
        if !on {
            // no ack or reply for it waits until APRS mode is on
            self.aprs.quiet();
            self.aprs.reply = None;
        }
    }

    /// A packet may go out at all, the radio's own or KISS's: nothing is keyed, and slot C is as APRS mode holds it. (One tuned
    /// over the cable since the last pass is put back by the next: nothing goes out where it was tuned to. Nor while the region is
    /// being chosen: C is on the frequency of each one passed.)
    pub(crate) fn on_c(&self) -> bool {
        !matches!(self.cur().s, Screen::Edit(Item::Region | Item::ExtendTx)) && self.aprs_on() && !self.sat_on() && !self.keyed() && self.msgs.own.is_some() && self.slots[C] == held_c(self)
    }

    /// The APRS channel is clear and nothing is keyed: the frame to send now, if one is due. The radio sends it with no
    /// more questions, so what stops a transmission is asked here.
    pub fn packet_due(&mut self, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let (s, c) = (self.msgs.s, &self.acfg);
        // (no beacon goes while a value is being changed: the mode's own pass through every interval, and a position is typed a
        // coordinate at a time)
        let half = self.nav[..self.depth].iter().any(|n| matches!(n.s, Screen::Edit(_) | Screen::PosEntry | Screen::Smart));
        let beacon = !half && self.aprs.beacon_due(s, c);
        let answer = self.aprs.answer_due(s, c) && !half;
        let due = self.aprs.due(s, c);
        if !self.on_c() || !(beacon || answer || due) {
            return None;
        }
        if tx::refusal_for(self, C, false, true).is_some() {
            self.aprs.quiet();
            return None;
        }
        // an ack owed, one of our messages, else an answer or a beacon: made on its own page, its frame on theirs
        let mut n = if due { self.job(Screen::AprsOut, &[], out) } else { None };
        let mut b = [0; aprs::BEACON_MAX];
        let mut k = if n.is_none() && answer { self.job(Screen::AprsAsk, &[], &mut b) } else { None };
        if k == Some(0) || k.is_none() && n.is_none() && beacon {
            k = self.job(Screen::AprsBeacon, if k.is_some() { &[1] } else { &[] }, &mut b);
        }
        if let Some(k) = k {
            n = self.job(Screen::AprsOut, b.get(..k)?, out);
        }
        self.part |= matches!(self.cur().s, Screen::Msgs | Screen::Msg);
        n
    }

    /// How a packet goes out (MENU 0 5 9 3, 0 5 9 4): the flags before it, and the tones' level (docs/APRS.md: 90 is 2.9 kHz).
    pub fn packet_way(&self) -> (u16, u16) {
        (self.acfg.txdelay_10ms() as u16 * 3 / 2, [75, 90, 105][self.acfg.tx_level.min(2) as usize])
    }

    /// Those to us not read yet.
    pub fn new_messages(&self) -> u16 {
        self.msgs.unread as u16
    }

    /// How many messages there are.
    pub fn held_messages(&self) -> u16 {
        held(self)
    }

    /// It went out, `ms` on the air; or why the radio didn't send it.
    pub fn packet_sent(&mut self, r: Result<u32, &'static str>) {
        let digi = core::mem::take(&mut self.aprs.digi.going);
        match r {
            Ok(ms) => {
                if !digi {
                    self.aprs.went(self.msgs.s);
                }
                crate::over::sent(self, ms);
            }
            Err(why) => say(self, b"Not sent", why.as_bytes()),
        }
    }
}

/// A packet heard: what it is to us; 1: a question. None: nothing, not even a station heard.
#[inline(never)]
pub(crate) fn hear(app: &mut App, frame: &[u8], _: &mut [u8]) -> Option<usize> {
    let me = app.me();
    let rx = app.aprs.receive(frame, me.as_bytes(), app.msgs.s);
    // APRS-36: ours has been repeated
    let by = core::mem::take(&mut app.aprs.echoed);
    if !by.is_empty() {
        let mut b = Buf::<28>::from(b"by ");
        b.push(by.as_bytes());
        say(app, b"Digipeated", b.as_bytes());
    }
    let rx = rx?;
    got(app, &rx);
    Some((rx.got == Got::Asked) as usize)
}

/// What goes out now: an ack owed, or one of our messages; the frame of a beacon that was made (`from`).
#[inline(never)]
pub(crate) fn out(app: &mut App, from: &[u8], out: &mut [u8]) -> Option<usize> {
    let (me, s, c) = (app.me(), app.msgs.s, app.acfg);
    let out = out.try_into().ok()?;
    if from.is_empty() { app.aprs.next(me.as_bytes(), s, &c, out) } else { aprs::frame(me.as_bytes(), from, &c, out) }
}

/// The beacon that is due, or with something in `from` our position as an answer; without room for one (`out`), the Smart beacons' own look, once a second, by the way the radio moves (APRS-24).
#[inline(never)]
pub(crate) fn beacon(app: &mut App, from: &[u8], out: &mut [u8]) -> Option<usize> {
    let (me, s, c, at) = (app.me(), app.msgs.s, app.acfg, app.beacon_fix());
    let Ok(out) = out.try_into() else {
        app.aprs.smart(s, &c, at);
        return None;
    };
    if !from.is_empty() {
        return app.aprs.here(&at?, s, &c, app.live.battery_mv, out);
    }
    let wait = app.awaits_fix();
    let n = app.aprs.next_beacon(me.as_bytes(), s, &c, at, wait, app.live.battery_mv, out)?;
    if n == 0 {
        say(app, b"No beacon sent", if wait { b"no GPS fix" } else { b"no position: MENU 0 6 9" });
    }
    (n > 0).then_some(n)
}

/// Why nothing may go out on the APRS slot now, whoever it is from: with no callsign nothing is ever sent.
pub(crate) fn allowed(app: &App) -> Result<(), (&'static str, Buf<28>)> {
    if app.call().is_empty() {
        return Err(("No callsign", Buf::from(b"MENU 0 8 6 1")));
    }
    tx::refusal_for(app, C, false, true).filter(|r| r.0 != "Busy").map_or(Ok(()), Err)
}

/// Why nothing of ours may go out now.
fn may(app: &App) -> Result<(), (&'static str, Buf<28>)> {
    let why = if !crate::TRANSMITS {
        ("Receive only", "this firmware can't transmit")
    } else if !app.aprs_on() {
        ("APRS mode is off", "MENU 0 5 3")
    } else if app.kiss_set() {
        ("KISS is on", "the app sends")
    } else if app.me().is_empty() && !app.call().is_empty() {
        ("Callsign over 6", "no APRS")
    } else {
        return allowed(app);
    };
    Err((why.0, Buf::from(why.1.as_bytes())))
}

/// "Beacon now" (APRS-17.8), from the radio's keys or Console's: it goes as soon as the channel is clear.
pub(crate) fn beacon_now(app: &mut App) -> Result<(), (&'static str, Buf<28>)> {
    may(app)?;
    // (no receiver heard yet, and no fixed position either: refused, as in a radio without one)
    if app.place().is_none() && !(app.gps.seen && app.awaits_fix()) {
        return Err(("No position", Buf::from(b"MENU 0 6 9")));
    }
    app.aprs.ask_beacon();
    say(app, b"Beacon now", b"on a clear channel");
    Ok(())
}

pub(crate) fn tick(app: &mut App) {
    hold_c(app);
    card_waits(app);
    if !app.on_air() {
        app.msgs.new = app.msgs.new.saturating_sub(1); // (nothing is taken then either)
    }
    if !app.msgs.counted {
        app.msgs.counted = true;
        app.msgs.unread = count(app, true) as u8;
    }
    let dt = app.now.wrapping_sub(app.msgs.at);
    if dt < 1000 {
        return;
    }
    (app.msgs.at, app.msgs.s) = (app.now.wrapping_sub(dt % 1000), app.msgs.s.wrapping_add(dt / 1000));
    app.aprs.digi.old(app.msgs.s);
    // (the ages on the stations' pages)
    if app.msgs.s % 60 < dt / 1000 {
        app.part |= matches!(app.cur().s, Screen::Heard | Screen::Station | Screen::Traffic);
    }
    let me = app.me();
    while let Some((peer, _)) = app.aprs.failed(me.as_bytes(), app.msgs.s, &app.acfg) {
        changed(app);
        say(app, b"Not delivered", peer.as_bytes());
    }
    // APRS-57: the auto reply, as one of our messages. It waits out an over (it is kept on the flash, which nothing writes on
    // the air) and whatever else nothing may go out in, HF mode say
    if app.on_air() || may(app).is_err() {
        return;
    }
    if let Some(to) = app.aprs.reply_now(app.msgs.s) {
        let t = Buf::<LEN>::from(app.acfg.reply_text());
        let _ = queue(app, &to, t.as_bytes());
    }
}

/// Slot C as the mode that has it holds it: the region's APRS frequency or the pagers', FM, Low, no tone, no shift, no channel.
fn held_c(app: &App) -> Slot {
    let f = match app.holder() {
        Some(Holder::Pager) => app.set.pocsag_freq,
        // the bench's image (its power stage locked off) tests on the bench's own frequency
        _ if crate::DRY => 43_352_500,
        _ => ferrite_app::aprs::region_freq(tx::region(app)),
    };
    Slot { f, mode: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, chan: None, ..app.slots[C] }
}

/// APRS-15, APRS-19, DEC-20: slot C on the APRS frequency, or the pagers', while the mode is on, whatever else would have it;
/// as it was when it ends.
pub(crate) fn hold_c(app: &mut App) {
    // (not under an over: PTT may have been asked for on it since the mode went off, and what was checked is what goes out)
    // (nor while HF mode has it: that gives it back as it was, and nothing goes out meanwhile)
    if app.tx_since.is_some() || app.hf.on && app.hf.slot as usize == C {
        return;
    }
    let by = app.holder();
    let held = held_c(app);
    let (now, was) = (by.map(|b| (b, held.f)), app.msgs.by);
    let new = by.filter(|&b| was.is_none_or(|w| w.0 != b));
    if was.is_some_and(|w| w.0 == Holder::Aprs) && by != Some(Holder::Aprs) {
        app.aprs.quiet();
        // what still waited will not go out by itself later
        app.aprs.stop();
    }
    if by.is_some() && app.slots[C] != held && app.scan.on && app.active as usize == C {
        crate::scan::stop(app);
    }
    match (by, app.msgs.own) {
        (Some(who), own) if new.is_some() => {
            app.msgs.new = 4; // (this pass and two more: the decoder's queue holds two, and one is taken a pass)
            app.msgs.own = Some(own.unwrap_or(*app.own_slot(C)));
            app.zw.back[C] = None;
            app.slots[C] = held;
            app.off &= !(1 << C);
            app.monitor &= !(1 << C);
            // APRS-2: Mute speaker is the pager's too (DEC-20). (With the amp woken by a page, the line jumps and pages are lost)
            let muted = app.set.aprs_mute;
            app.mute = app.mute & !(1 << C) | (muted as u8) << C;
            let took = was.is_some() && by == Some(Holder::Pager);
            let mut b = Buf::<28>::from(if muted { b"C muted" } else { b"C on" });
            if !(muted && took) {
                b.push(b" ");
                b.push(w::freq3(held.f).as_bytes());
            }
            if took {
                b.push(b", APRS off");
            }
            mode(app, who, b" on", b.as_bytes());
        }
        (None, Some(own)) => {
            app.slots[C] = own;
            app.msgs.own = None;
            app.mute &= !(1 << C);
            mode(app, was.map_or(Holder::Aprs, |w| w.0), b" off", b"slot C restored");
        }
        // (0 4 2 3 changed)
        (Some(_), Some(_)) if now != was => app.slots[C] = held,
        (Some(b), Some(_)) if app.slots[C] != held => {
            app.slots[C] = held;
            say(app, b"Slot C held by", if app.kiss_set() { b"KISS" } else { b.name().as_bytes() });
        }
        // APRS-2: 0 5 9 6 changed (Console's Radio Settings, or \* on C): C muted or heard at once
        (Some(_), Some(_)) if app.set.aprs_mute != (app.mute & 1 << C != 0) => app.mute ^= 1 << C,
        _ => return,
    }
    app.msgs.by = now;
    app.full = true;
}

/// "APRS mode on", "Pager off".
fn mode(app: &mut App, by: Holder, what: &[u8], body: &[u8]) {
    let mut h = Buf::<16>::from(by.name().as_bytes());
    h.push(what);
    say(app, h.as_bytes(), body);
}

pub(crate) fn say(app: &mut App, head: &[u8], body: &[u8]) {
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
        Got::Heard | Got::Copy | Got::Asked => return,
    };
    let kept = add(app, &rx.from, &rx.text, flags);
    if flags == IN {
        let me = app.me();
        app.aprs.auto_reply(&rx.from, me.as_bytes(), app.msgs.s, &app.acfg);
    }
    app.light();
    app.push(Cmd::Sound(crate::sounds::MESSAGE)); // APRS-6.1 (0 7 5 5; Off: nothing)
    let l = app.cur();
    if kept && l.s == Screen::Msg && l.sel == 0 && !card(app) && rx.from == app.msgs.peer && !app.dark() {
        read(app); // it shows in the conversation that is open
    } else if kept && flags == IN && app.set.msg_card {
        // APRS-6.6: its card in place of the toast, now or once home is back; over one that is up, the newer one's
        app.msgs.wait = next(app, &mut 0).map(|m| m.seq);
        if card(app) {
            app.back();
        }
        card_waits(app);
    } else {
        say(app, rx.from.as_bytes(), rx.text.as_bytes());
    }
}

/// APRS-6.6: the card of the message waiting for it, on home and not keyed; none once that was read or deleted, here or from
/// the PC.
fn card_waits(app: &mut App) {
    if app.msgs.wait.is_none() || app.cur().s != Screen::Home || app.hf.on || app.keyed() {
        return;
    }
    let seq = app.msgs.wait.take();
    let Some(m) = find(app, &mut |m| Some(m.seq) == seq && m.new()) else { return };
    // (what was written to that station since is above it)
    let mut above = 0;
    find(app, &mut |n| {
        above += (n.peer == m.peer && n.seq != m.seq) as u16;
        n.seq == m.seq
    });
    app.msgs.peer = m.peer;
    app.go(Screen::Msg);
    app.nav[1].sel = above;
}

/// One more, the newest. The pages open stay where they are: the list on its station, a conversation on its message, but the
/// newest selected gives way to one newer (APRS-61.6); a card on its own.
fn add(app: &mut App, peer: &Call, text: &Buf<LEN>, flags: u8) -> bool {
    let (mut b, p, t) = ([0u8; MS_REC], peer.as_bytes(), text.as_bytes());
    (b[1], b[8], b[9]) = (t.len() as u8, flags, p.len() as u8);
    b[10..10 + p.len()].copy_from_slice(p);
    b[20..24].copy_from_slice(&app.utc().unwrap_or(0).to_le_bytes());
    b[24..28].copy_from_slice(&app.now.to_le_bytes());
    b[TEXT_AT..TEXT_AT + t.len()].copy_from_slice(t);
    let list = app.nav[..app.depth].iter().position(|n| n.s == Screen::Msgs);
    let on = list.and_then(|i| station(app, app.nav[i].sel)).map(|m| m.peer);
    if app.store.log_add(MESSAGES, &mut b).is_err() {
        return false;
    }
    changed(app);
    if let (Some(i), Some(on)) = (list, on) {
        let mut row = 0;
        pass(app, &mut |m, r, first| {
            if first && m.peer == on {
                row = r;
            }
        });
        let l = &mut app.nav[i];
        (l.sel, l.top) = (row, l.top.clamp((row + 1).saturating_sub(ROWS2 as u16), row));
    }
    if *peer == app.msgs.peer {
        for (i, l) in app.nav[..app.depth].iter_mut().enumerate().filter(|(i, l)| l.s == Screen::Msg && (l.sel > 0 || *i == 1)) {
            l.sel += 1;
            l.top += (i > 1) as u16;
        }
    }
    true
}

/// The message that came while home showed is on its card over home.
pub(crate) fn card(app: &App) -> bool {
    app.cur().s == Screen::Msg && app.depth == 2
}

/// The newest message not opened yet: its sender.
pub(crate) fn new_from(app: &App) -> Call {
    find(app, &mut |m| m.flags == IN && m.new()).map_or(Buf::new(), |m| m.peer)
}

/// The text of the message at the cursor, for the readback.
pub(crate) fn shown(app: &App) -> Buf<LEN> {
    at(app).map_or(Buf::new(), |m| m.text)
}

/// One pass over the messages, the newest first: each with its station's row in the list (APRS-61.1: the station with the
/// newest message first), and whether it is that station's newest. How many stations there are.
#[inline(never)]
pub(crate) fn pass(app: &App, each: &mut impl FnMut(&Msg, u16, bool)) -> u16 {
    let (mut seen, mut n, mut back) = ([0u32; 128], 0, 0);
    while let Some(m) = next(app, &mut back) {
        let h = fnv(FNV0, m.peer.as_bytes());
        let r = seen[..n].iter().position(|&s| s == h);
        if r.is_none() && n < seen.len() {
            seen[n] = h;
            n += 1;
        }
        each(&m, r.unwrap_or(n - 1) as u16, r.is_none());
    }
    n as u16
}

/// The newest message of the list's row `row`.
fn station(app: &App, row: u16) -> Option<Msg> {
    let mut found = None;
    pass(app, &mut |m, r, first| {
        if first && r == row {
            found = Some(*m);
        }
    });
    found
}

/// The messages with the station whose conversation is open: a bit each, by how far back they are; and how many.
pub(crate) fn with(app: &App) -> [u32; 4] {
    let mut set = [0; 4];
    find(app, &mut |m| {
        set[m.back as usize / 32 % 4] |= ((m.peer == app.msgs.peer) as u32) << (m.back % 32);
        false
    });
    set
}

pub(crate) fn count_with(app: &App) -> u16 {
    with(app).iter().map(|w| w.count_ones() as u16).sum()
}

/// The message the cursor is on: a station's newest in the list, one of the conversation.
pub(crate) fn at(app: &App) -> Option<Msg> {
    let l = app.nav[..app.depth].iter().rev().find(|n| matches!(n.s, Screen::Msgs | Screen::Msg))?;
    if l.s == Screen::Msgs {
        return station(app, l.sel);
    }
    let mut k = l.sel;
    find(app, &mut |m| {
        k = k.wrapping_sub((m.peer == app.msgs.peer) as u16);
        k == u16::MAX
    })
}

/// The conversation read as its newest message is selected (APRS-61.5); a card's message alone.
pub(crate) fn read(app: &mut App) {
    if card(app) {
        if let Some(m) = at(app).filter(|m| m.flags != 0) {
            mark(app, &m, SEEN);
        }
    } else if app.cur().s == Screen::Msg && app.cur().sel == 0 {
        let peer = app.msgs.peer;
        read_all(app, peer.as_bytes());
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

const ADDRESS: &str = "1-9 letters, digits and -";

/// The callsign typed: the text next.
pub(crate) fn addressed(app: &mut App, to: &[u8]) {
    if addressee(to) {
        compose(app, to);
    } else if !to.is_empty() {
        app.note("Not a callsign", ADDRESS);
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
    may(app)?;
    app.aprs.go_on(app.store.log_seq(MESSAGES));
    let why = if t.is_empty() {
        ("Nothing to send", "write a message")
    } else if t.iter().any(|c| b"|~{".contains(c) || !(b' '..=b'~').contains(c)) {
        ("Not sent", "APRS can't carry | ~ {")
    } else if !app.aprs.send(to.as_bytes(), t, app.msgs.s) {
        // (a contact's or a gateway's callsign may be one no message can have)
        if addressee(to.as_bytes()) { ("Not sent", "4 messages sending") } else { ("Not a callsign", ADDRESS) }
    } else {
        add(app, to, &Buf::from(t), 0);
        say(app, b"Message queued", to.as_bytes());
        return Ok(());
    };
    Err((why.0, Buf::from(why.1.as_bytes())))
}

/// One of ours sent again, as a new message (APRS-13.2).
pub(crate) fn again(app: &mut App, m: &Msg) {
    if let Err((head, body)) = queue(app, &m.peer, m.text.as_bytes()) {
        app.note_buf(head, body.as_bytes());
    }
}

/// The whole conversation off the radio.
pub(crate) fn delete_chat(app: &mut App, peer: &Call) {
    for _ in 0..held(app) {
        let Some(m) = find(app, &mut |m| m.peer == *peer) else { break };
        delete(app, &m);
    }
    say(app, b"Chat deleted", peer.as_bytes());
}
