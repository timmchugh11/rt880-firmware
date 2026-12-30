//! APRS messages (docs/APRS.md): what a packet heard means for us, the acks owed for it, and our own messages, tried until
//! they are acknowledged. The rules are Ferrite's (v0.9.17, ferrite-app aprs_live.rs, APRS-6 to APRS-34 and APRS-58); the
//! code is the RT-880's own, messages alone. No clock and no radio in here: the caller gives the seconds and takes the
//! frames to send.
use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame, Tnc2};
use ferrite_app::aprs_live::uaprs::build::{self, Report};
use ferrite_app::aprs_live::POSITION_TAIL_MAX;
use ferrite_app::aprs::{self as up, AprsCfg, REPLY_HOLD_S};
use ferrite_app::data::Fix;
use ferrite_app::gpsdata::FIXED_AGE;
use ferrite_core::liveview::{fnv, FNV0};
use ferrite_ui::text::Buf;

pub use crate::packet::FRAME_MAX;
/// A message's text (APRS 1.0.1).
pub const TEXT: usize = 67;
/// Ours being tried at once, acks owed, and messages remembered against copies.
const OUT: usize = 4;
const ACKS: usize = 4;
const SEEN: usize = 24;
/// A message without a number is a copy of the one before within this long.
const SEEN_PLAIN_S: u32 = 30;
/// A message to everyone is shown once in this long, whatever its number.
const NOTICE_S: u32 = 30 * 60;
/// Retries this far apart at least, whichever message they are for.
const AUTO_GAP_S: u32 = 30;
/// GPS-33.1: how long a beacon waits for the receiver's fix before it is skipped.
const FIX_WAIT_S: u32 = 120;
/// APRS-33: a question is answered within this long, or not at all.
const ASKED_S: u32 = 120;
/// The software's name on the air: APZ is for experiments.
pub(crate) const TOCALL: &[u8; DEST] = b"APZ880";
const DEST: usize = 6;
/// APRS-54.3: what comes before a position report's end of at most `POSITION_TAIL_MAX` characters.
const POSITION_HEAD: usize = 20;
/// A beacon as it is made: where to, and its text.
pub const BEACON_MAX: usize = DEST + 96;
/// Our last beacons kept, and how many digipeaters of each (APRS-53).
pub(crate) const SENT: usize = 8;
const SENT_BY: usize = 2;
/// Stations remembered as answered by the auto reply, and for how long (APRS-57.2).
const REPLIED: usize = 8;

/// A station's callsign and SSID as text.
pub type Call = Buf<10>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Acked,
    Rejected,
    Failed,
}

/// What a packet was to us.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Got {
    /// Nothing for us: the station that sent it.
    Heard,
    /// A message to us, for the first time; or a copy (acknowledged again, not shown).
    Message,
    Copy,
    /// To everyone (CQ, QST, ALL): never acknowledged.
    Notice,
    /// A question to us or to everyone, to be answered ([`crate::ask`]); one that isn't is [Got::Heard].
    Asked,
    /// One of ours has ended: the station it was to, and its text.
    Ours(State),
}

#[derive(Clone, Copy)]
pub struct Rx {
    pub got: Got,
    pub from: Call,
    pub text: Buf<TEXT>,
}

#[derive(Clone, Copy)]
pub(crate) struct Out {
    peer: Call,
    text: Buf<TEXT>,
    /// The callsign it went out as: its ack comes back to that one.
    from: Call,
    id: u8,
    tries: u8,
    next_s: u32,
}

pub struct Aprs {
    pub(crate) acks: [Option<(Call, Buf<5>)>; ACKS],
    seen: [(u32, u32); SEEN],
    seen_at: u8,
    pub(crate) out: [Option<Out>; OUT],
    /// The last number used (the next is one more, 1 to 99); 0: none since the start ([`Aprs::go_on`]).
    id: u8,
    /// The last retry or automatic beacon.
    pub(crate) auto: Option<u32>,
    pub(crate) beacon: Beacon,
    /// The auto reply waiting: who to, and when (APRS-57); those that have had one.
    pub(crate) reply: Option<(Call, u32)>,
    replied: [(u32, u32); REPLIED],
    replied_at: u8,
    /// Nobody has repeated what we sent last yet; then who it was, to be said (APRS-36).
    echo: bool,
    pub(crate) echoed: Call,
    pub(crate) asked: Asked,
    pub(crate) digi: crate::digi::Digi,
}

/// The questions that wait for their answers.
pub(crate) struct Asked {
    /// A station's own (APRS-33), one at a time.
    pub one: Option<Ask>,
    /// One to everyone (APRS-35): when it is due, and where the answers are wanted from; and when the last of these was answered.
    pub all: Option<(u32, Option<Foot>)>,
    pub last: Option<u32>,
}

/// A place in millionths of a degree, and so many metres round it.
pub(crate) type Foot = ((i32, i32), u32);

pub(crate) struct Ask {
    pub to: Call,
    pub at: u32,
    pub what: What,
    pub text: Buf<TEXT>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    Position,
    Status,
    Text,
}

/// Our beacons (MENU 0 5 6). (All zeros at the start.)
pub(crate) struct Beacon {
    /// Asked for ("Beacon now"); and one owed after a voice transmission (APRS-27).
    pub now: bool,
    pub voice: bool,
    /// APRS-24: SmartBeaconing wants one ([Aprs::smart]); and which way the last one went, degrees.
    smart: bool,
    heading: u16,
    /// One is due and waits for a fix (GPS-33.1): since when, and when it was last looked for.
    pub wait: Option<(u32, u32)>,
    /// When the last was due, and how many automatic ones were (every so many carry the comment, APRS-50.1).
    pub last: Option<u32>,
    pub n: u8,
    /// What was built last is one.
    pub built: bool,
    /// The last one's information field (APRS-53.1), and those sent lately, a ring: where the next goes, how many there are.
    pub key: u32,
    sent: [Sent; SENT],
    at: u8,
    held: u8,
}

/// A beacon sent: when, and who was heard repeating it.
#[derive(Clone, Copy)]
pub(crate) struct Sent {
    pub at: u32,
    pub by: [Call; SENT_BY],
}

impl Beacon {
    const fn new() -> Beacon {
        Beacon { now: false, voice: false, smart: false, heading: 0, wait: None, last: None, n: 0, built: false, key: 0, sent: [Sent { at: 0, by: [Buf::new(); SENT_BY] }; SENT], at: 0, held: 0 }
    }

    /// How many are kept, and the `i`th, the newest first.
    pub fn held(&self) -> usize {
        self.held as usize
    }

    pub fn get(&self, i: usize) -> Option<&Sent> {
        (i < self.held()).then(|| &self.sent[(self.at as usize + SENT - 1 - i) % SENT])
    }

    /// The one built went out.
    fn went(&mut self, now_s: u32) {
        self.sent[self.at as usize % SENT] = Sent { at: now_s, by: [Buf::new(); SENT_BY] };
        (self.at, self.held) = ((self.at + 1) % SENT as u8, (self.held + 1).min(SENT as u8));
        self.last = self.last.map(|_| now_s);
    }
}

impl Default for Aprs {
    fn default() -> Self {
        Aprs::new()
    }
}

/// A message inside a packet's information field: who to, the text, its number, and the number of ours it acknowledges.
pub(crate) struct Msg<'a> {
    pub to: &'a [u8],
    pub text: &'a [u8],
    pub id: Option<&'a [u8]>,
    /// "ack" or "rej": then `id` is one of ours.
    pub end: Option<State>,
    reply: &'a [u8],
}

fn trim(mut b: &[u8]) -> &[u8] {
    while let Some((b' ' | b'\r' | b'\n', r)) = b.split_last() {
        b = r;
    }
    b
}

/// `:ADDRESSEE:text{id}`, the addressee padded to nine; as Ferrite's parser reads it. (Two pages of the SPI flash have it, each
/// its own: neither can call the other's, and the program flash is dearer.)
#[inline(always)]
pub(crate) fn message(mut info: &[u8]) -> Option<Msg<'_>> {
    while let Some((b'\r' | b'\n', r)) = info.split_last() {
        info = r;
    }
    let b = info.strip_prefix(b":")?;
    if b.len() < 10 || b[9] != b':' {
        return None;
    }
    // (its padding is spaces, nothing else)
    let to = &b[..b[..9].iter().rposition(|&c| c != b' ')? + 1];
    let body = &b[10..];
    // a number, and after a brace the one of ours that it acknowledges too (APRS 1.1's reply-ack)
    let brace = |b: &[u8]| b.iter().position(|&c| c == b'}').unwrap_or(b.len());
    let ok = |t: &[u8]| !t.is_empty() && t.len() <= 5 && t.iter().all(u8::is_ascii_alphanumeric);
    for (word, st) in [(&b"ack"[..], State::Acked), (b"rej", State::Rejected)] {
        if let Some(t) = body.strip_prefix(word) {
            let t = trim(t);
            let n = brace(t);
            let reply = t.get(n + 1..).unwrap_or(&[]);
            if ok(&t[..n]) && (reply.is_empty() || ok(reply)) {
                return Some(Msg { to, text: &[], id: Some(&t[..n]), end: Some(st), reply });
            }
        }
    }
    if let Some(i) = body.iter().rposition(|&c| c == b'{').filter(|i| (2..=8).contains(&(body.len() - i))) {
        let t = trim(&body[i + 1..]);
        let n = brace(t);
        if n < t.len() || n <= 5 {
            return Some(Msg { to, text: &body[..i], id: Some(&t[..n]), end: None, reply: t.get(n + 1..).unwrap_or(&[]) });
        }
    }
    Some(Msg { to, text: body, id: None, end: None, reply: &[] })
}

/// Who a message can be for. The addressee is a field of nine characters (APRS 1.0.1, chapter 14), not an address of AX.25: a
/// callsign, or a service that isn't one (WHO-IS). As Ferrite's (`MSG_SEND`): capitals, digits and the hyphen.
pub(crate) fn addressee(to: &[u8]) -> bool {
    (1..=9).contains(&to.len()) && to.iter().all(|&c| matches!(c, b'A'..=b'Z' | b'0'..=b'9' | b'-'))
}

/// Our own callsign and SSID, or our callsign with none.
fn to_me(to: &[u8], me: &Address) -> bool {
    Address::from_text(to).is_some_and(|a| a.same(me) || a.ssid == 0 && !to.contains(&b'-') && a.call() == me.call())
}

fn base(c: &[u8]) -> &[u8] {
    &c[..c.iter().position(|&b| b == b'-').unwrap_or(c.len())]
}

pub(crate) fn call_of(a: &Address) -> Call {
    let mut b = Buf::new();
    a.emit(&mut |c| b.push(&[c]));
    b
}

fn num(id: u8) -> Buf<5> {
    let mut b = Buf::new();
    if id >= 10 {
        b.push(&[b'0' + id / 10]);
    }
    b.push(&[b'0' + id % 10]);
    b
}

impl Out {
    fn is(&self, peer: &[u8], text: &[u8]) -> bool {
        self.peer.as_bytes() == peer && self.text.as_bytes() == text
    }
}

impl Aprs {
    pub const fn new() -> Aprs {
        Aprs { acks: [None; ACKS], seen: [(0, 0); SEEN], seen_at: 0, out: [None; OUT], id: 0, auto: None, beacon: Beacon::new(), reply: None, replied: [(0, 0); REPLIED], replied_at: 0, echo: false, echoed: Buf::new(), asked: Asked { one: None, all: None, last: None }, digi: crate::digi::Digi::new() }
    }

    /// A packet. `me`: our callsign and SSID, empty for none (then nothing is ours). None: not AX.25, or our own come back.
    pub fn receive(&mut self, frame: &[u8], me: &[u8], now_s: u32) -> Option<Rx> {
        let f = Frame::parse(frame)?;
        let me = Address::from_text(me);
        if me.is_some_and(|m| f.src.same(&m)) {
            self.own(&f);
            return None;
        }
        let mut rx = Rx { got: Got::Heard, from: call_of(&f.src), text: Buf::new() };
        // a gateway's packet carries another station's (`}`): a message in it is from that one
        let mut info = f.info;
        if let Some(t) = info.strip_prefix(b"}").and_then(Tnc2::split) {
            if t.src.len() > 9 || t.src[0] == b'-' || !t.src.iter().all(|&c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'-') {
                return Some(rx);
            }
            (rx.from, info) = (Buf::from(t.src), t.info);
        }
        // (Ferrite takes one to everyone from the station's own packet alone)
        if me.is_some() && f.info.starts_with(b"?APRS?") {
            rx.text = Buf::from(&f.info[..f.info.len().min(TEXT)]);
            if !self.seen_before(&rx, None, Some(SEEN_PLAIN_S), now_s) {
                rx.got = Got::Asked;
            }
            return Some(rx);
        }
        let Some(m) = message(info) else { return Some(rx) };
        if !me.is_some_and(|me| to_me(m.to, &me)) {
            if m.end.is_none() && [&b"CQ"[..], b"QST", b"ALL"].iter().any(|g| m.to.eq_ignore_ascii_case(g)) {
                rx.text = Buf::from(&m.text[..m.text.len().min(TEXT)]);
                rx.got = if self.seen_before(&rx, None, Some(NOTICE_S), now_s) { Got::Copy } else { Got::Notice };
            }
            return Some(rx);
        }
        if let Some(st) = m.end {
            self.ended(&mut rx, m.id.unwrap_or(&[]), st);
            return Some(rx);
        }
        // every copy with a number is acknowledged: its sender tries again because it missed ours
        if let Some(id) = m.id {
            let a = (rx.from, Buf::from(id));
            if !self.acks.contains(&Some(a)) {
                if let Some(c) = self.acks.iter_mut().find(|c| c.is_none()) {
                    *c = Some(a);
                }
            }
        }
        if !m.reply.is_empty() {
            let mut r = rx;
            self.ended(&mut r, m.reply, State::Acked);
        }
        rx.text = Buf::from(&m.text[..m.text.len().min(TEXT)]);
        // APRS-33: a question isn't a message, answered or not. A retry of it is one more, unless it comes as soon as a copy does
        if is_question(&m.text[..rx.text.len()]) {
            if !self.seen_before(&rx, m.id, Some(SEEN_PLAIN_S), now_s) {
                rx.got = Got::Asked;
            }
            return Some(rx);
        }
        let once = if m.id.is_some() { None } else { Some(SEEN_PLAIN_S) };
        rx.got = if self.seen_before(&rx, m.id, once, now_s) { Got::Copy } else { Got::Message };
        Some(rx)
    }

    /// Our own, come back from a digipeater: which one, the first time after each we send (APRS-36), and in the list of our
    /// beacons (APRS-53.1).
    fn own(&mut self, f: &Frame) {
        let mut used = f.digis().iter().rev().filter(|d| d.repeated);
        let Some(by) = used.clone().find(|d| !d.call().starts_with(b"WIDE")).or_else(|| used.next()) else { return };
        let by = call_of(by);
        let b = &mut self.beacon;
        if b.held > 0 && fnv(FNV0, f.info) == b.key {
            let i = (b.at as usize + SENT - 1) % SENT;
            let l = &mut b.sent[i].by;
            if !l.contains(&by) {
                if let Some(c) = l.iter_mut().find(|c| c.is_empty()) {
                    *c = by;
                }
            }
        }
        if core::mem::take(&mut self.echo) {
            self.echoed = by;
        }
    }

    /// Ours with number `id`, to the station `rx` is from, has ended.
    fn ended(&mut self, rx: &mut Rx, id: &[u8], st: State) {
        let from = rx.from;
        let theirs = |p: &[u8]| p.eq_ignore_ascii_case(from.as_bytes()) || !p.contains(&b'-') && base(from.as_bytes()).eq_ignore_ascii_case(p);
        for c in self.out.iter_mut() {
            if let Some(o) = c.filter(|o| o.tries > 0 && theirs(o.peer.as_bytes()) && num(o.id).as_bytes() == id) {
                *c = None;
                (rx.got, rx.from, rx.text) = (Got::Ours(st), o.peer, o.text);
            }
        }
    }

    /// The same sender, number and text as one before; where `within` says so, only as long ago as that.
    fn seen_before(&mut self, rx: &Rx, id: Option<&[u8]>, within: Option<u32>, now_s: u32) -> bool {
        let k = [rx.from.as_bytes(), id.unwrap_or(&[]), rx.text.as_bytes()].iter().fold(FNV0, |k, b| fnv(fnv(k, b), &[0]));
        let k = k & !1 | within.is_none() as u32 | 2; // (never an empty entry's 0)
        if self.seen.iter().any(|&(key, at)| key == k && within.is_none_or(|w| now_s.wrapping_sub(at) < w)) {
            return true;
        }
        self.seen[self.seen_at as usize] = (k, now_s);
        self.seen_at = (self.seen_at + 1) % SEEN as u8;
        false
    }

    /// APRS-13.8: our numbers go on over a restart, or a station that had message 1 before it takes the next 1 for a retry of that.
    /// `n`: the number the message log gives its next record. Each message of ours is one more there, and each to us, so what
    /// comes next is past every number used before, until they go round at 99.
    pub(crate) fn go_on(&mut self, n: u32) {
        if self.id == 0 {
            self.id = (n % 99) as u8;
        }
    }

    /// Ours, to be sent at the next `tick`. False: no room (four are being tried), or not to be carried by APRS.
    pub fn send(&mut self, to: &[u8], text: &[u8], now_s: u32) -> bool {
        let bad = !addressee(to) || text.is_empty() || text.len() > TEXT || text.iter().any(|c| b"|~{".contains(c));
        let Some(o) = self.out.iter_mut().find(|o| o.is_none()).filter(|_| !bad) else { return false };
        self.id = self.id % 99 + 1;
        *o = Some(Out { peer: Buf::from(to), text: Buf::from(text), from: Buf::new(), id: self.id, tries: 0, next_s: now_s });
        true
    }

    /// APRS mode off, or nothing may be sent: the acks owed are dropped (they would be stale), and a beacon asked for. Ours
    /// wait.
    pub fn quiet(&mut self) {
        self.acks = [None; ACKS];
        (self.beacon.now, self.beacon.voice, self.beacon.wait) = (false, false, None);
        (self.asked.one, self.asked.all) = (None, None);
        self.digi.n = 0;
    }

    /// An answer may go now: like every automatic transmission, and only with automatic beacons on (APRS-33). One that has waited too
    /// long, or was asked for before they went off, is dropped.
    pub(crate) fn answer_due(&mut self, now_s: u32, c: &AprsCfg) -> bool {
        let (on, a) = (c.beacons_on(), &mut self.asked);
        if a.one.as_ref().is_some_and(|q| !on || now_s.wrapping_sub(q.at) > ASKED_S) {
            a.one = None;
        }
        if a.all.is_some_and(|g| !on || past(now_s, g.0 + ASKED_S + 1)) {
            a.all = None;
        }
        (a.one.is_some() || a.all.is_some_and(|g| past(now_s, g.0))) && self.auto_ok(now_s)
    }

    /// The last automatic transmission is long enough ago for another (APRS-9).
    pub(crate) fn auto_ok(&self, now_s: u32) -> bool {
        self.auto.is_none_or(|at| now_s.wrapping_sub(at) >= AUTO_GAP_S)
    }

    /// A beacon is due: asked for, or its time has come, or after a voice transmission (not with the mode Off). One that waits for a fix: once
    /// a second.
    pub(crate) fn beacon_due(&self, now_s: u32, c: &AprsCfg) -> bool {
        let b = &self.beacon;
        let time = |m: u8| b.last.is_none_or(|l| now_s.wrapping_sub(l) >= m as u32 * 60);
        b.wait.is_none_or(|w| w.1 != now_s) && (b.now || self.auto_ok(now_s) && (b.voice && c.mode() != 0 || b.smart && c.smart() || c.every_min().is_some_and(time)))
    }

    /// What was built last went out.
    pub fn went(&mut self, now_s: u32) {
        self.echo = true;
        if core::mem::take(&mut self.beacon.built) {
            self.beacon.went(now_s);
        }
    }

    /// APRS-57: a message to us from `from` that the auto reply answers, once its delay is up.
    pub fn auto_reply(&mut self, from: &Call, me: &[u8], now_s: u32, c: &AprsCfg) {
        let f = from.as_bytes();
        let k = fnv(FNV0, f) | 1; // (never an empty entry's 0)
        let ok = c.reply_on()
            && !c.reply_text().is_empty()
            && c.reply_matches(f)
            && base(f) != base(me)
            && ![&b"SMSGTE"[..], b"EMAIL-2", b"WXBOT", b"ANSRVR", b"WHO-IS", b"GWALL"].contains(&f)
            && self.reply.is_none()
            && !self.replied.iter().any(|&(q, at)| q == k && now_s.wrapping_sub(at) < REPLY_HOLD_S);
        if ok {
            self.reply = Some((*from, now_s.wrapping_add(c.reply_delay_s() as u32)));
        }
    }

    /// Who it goes to now; no other goes there for half an hour.
    pub fn reply_now(&mut self, now_s: u32) -> Option<Call> {
        let (to, _) = self.reply.filter(|r| past(now_s, r.1))?;
        self.reply = None;
        self.replied[self.replied_at as usize % REPLIED] = (fnv(FNV0, to.as_bytes()) | 1, now_s);
        self.replied_at = (self.replied_at + 1) % REPLIED as u8;
        Some(to)
    }

    /// Every message of ours given up, the auto reply that waits too.
    pub fn stop(&mut self) {
        (self.out, self.reply) = ([None; OUT], None);
    }

    /// One of ours whose time is up, or sent as a callsign that isn't ours any more: its station and text.
    pub fn failed(&mut self, me: &[u8], now_s: u32, c: &AprsCfg) -> Option<(Call, Buf<TEXT>)> {
        let tries = c.tries();
        let c = self.out.iter_mut().find(|c| {
            c.is_some_and(|o| o.tries > 0 && (o.from.as_bytes() != me || o.tries >= tries && past(now_s, o.next_s)))
        })?;
        c.take().map(|o| (o.peer, o.text))
    }

    /// Something is due: an ack, or one of ours whose time has come.
    pub fn due(&self, now_s: u32, c: &AprsCfg) -> bool {
        self.acks.iter().any(Option::is_some) || self.out.iter().flatten().any(|o| o.tries < c.tries() && past(now_s, o.next_s))
    }

    /// How often ours to `peer` has been sent; None when it isn't being tried.
    pub(crate) fn tries(&self, peer: &[u8], text: &[u8]) -> Option<u8> {
        self.out.iter().flatten().find(|o| o.is(peer, text)).map(|o| o.tries)
    }

    /// Ours to `peer` isn't tried any more (APRS-13.1).
    pub(crate) fn cancel(&mut self, peer: &[u8], text: &[u8]) {
        self.out.iter_mut().filter(|o| o.as_ref().is_some_and(|o| o.is(peer, text))).for_each(|o| *o = None);
    }

    /// The next frame to send, if one is due. An ack first, then ours.
    pub fn next(&mut self, me: &[u8], now_s: u32, c: &AprsCfg, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let my = Address::from_text(me)?;
        let mut info = [0u8; 96];
        let n = if let Some((peer, id)) = self.acks.iter_mut().find_map(Option::take) {
            build::ack(peer.as_bytes(), id.as_bytes(), &mut info)?
        } else {
            let gap = self.auto_ok(now_s);
            let o = self.out.iter_mut().flatten().find(|o| o.tries < c.tries() && past(now_s, o.next_s) && (o.tries == 0 || gap))?;
            if o.tries == 0 {
                o.from = Buf::from(me);
            } else {
                self.auto = Some(now_s);
            }
            o.tries += 1;
            o.next_s = now_s.wrapping_add(up::retry_wait_of(o.tries, c.tries()) as u32);
            build::message(o.peer.as_bytes(), o.text.as_bytes(), Some(num(o.id).as_bytes()), &mut info)?
        };
        framed(my, TOCALL, &info[..n], c, out)
    }
}

impl Aprs {
    /// The `i`th of our last beacons, the newest first: how long ago, and who repeated it (the tests).
    #[cfg(not(target_os = "none"))]
    pub fn beacons_sent(&self) -> usize {
        self.beacon.held()
    }

    #[cfg(not(target_os = "none"))]
    pub fn sent_beacon(&self, i: usize, now_s: u32) -> Option<(u32, [Call; SENT_BY])> {
        self.beacon.get(i).map(|s| (now_s.wrapping_sub(s.at), s.by))
    }

    /// Who repeated what we sent last, once (the tests; the App has it from `echoed`).
    #[cfg(not(target_os = "none"))]
    pub fn echoed(&mut self) -> Option<Call> {
        Some(core::mem::replace(&mut self.echoed, Call::new())).filter(|c| !c.is_empty())
    }

    /// "Beacon now"; and a voice transmission has ended (APRS-27).
    pub fn ask_beacon(&mut self) {
        self.beacon.now = true;
    }

    pub fn after_voice(&mut self, c: &AprsCfg) {
        self.beacon.voice |= c.after_voice && c.mode() != 0;
    }

    /// APRS-24, once a second in the Smart mode: whether SmartBeaconing wants a beacon now, by Ferrite's own rule: the way the radio moves (`at`)
    /// against the last one. (A radio with a GPS receiver alone: gpsread.rs, on its page.)
    pub fn smart(&mut self, now_s: u32, c: &AprsCfg, at: Option<Fix>) {
        let last = self.beacon.last.map(|at_s| up::LastBeacon { at_s, heading: self.beacon.heading, pos: None });
        self.beacon.smart = c.smart() && up::beacon_due(c, last, now_s, at);
    }

    /// The beacon that is due ([Aprs::beacon_due]), from `at`, for [frame]; Some(0): skipped, with no position to send. GPS-33: a fix older than the
    /// beacons' interval isn't one; `wait`: a receiver is on and may give one yet.
    /// `mv`: the battery's, for 0 5 6 4.
    pub fn next_beacon(&mut self, me: &[u8], now_s: u32, c: &AprsCfg, at: Option<Fix>, wait: bool, mv: u16, out: &mut [u8; BEACON_MAX]) -> Option<usize> {
        Address::from_text(me)?;
        if !self.beacon_due(now_s, c) {
            return None;
        }
        let at = at.filter(|f| fresh(f, c));
        let b = &mut self.beacon;
        if at.is_none() && wait {
            let since = b.wait.map_or(now_s, |w| w.0);
            b.wait = Some((since, now_s));
            if now_s.wrapping_sub(since) < FIX_WAIT_S {
                return None;
            }
        }
        let asked = core::mem::take(&mut b.now);
        (b.wait, b.voice, b.smart, b.last) = (None, false, false, Some(now_s));
        let Some(f) = at else { return Some(0) };
        b.heading = f.heading;
        // APRS-50.1: "Beacon now" always carries the comment, the others the first and then every so many
        let text = asked || b.n % (1 << c.text_every.min(3)) == 0;
        b.n = b.n.wrapping_add(!asked as u8);
        self.auto = Some(now_s);
        let n = position(&f, c, text, mv, out)?;
        (self.beacon.key, self.beacon.built) = (fnv(FNV0, &out[DEST..n]), true);
        Some(n)
    }
}

impl Aprs {
    /// Our position as the answer to a question (APRS-33, APRS-35): a beacon's report, always with the comment.
    pub(crate) fn here(&mut self, f: &Fix, now_s: u32, c: &AprsCfg, mv: u16, out: &mut [u8; BEACON_MAX]) -> Option<usize> {
        self.auto = Some(now_s);
        position(f, c, true, mv, out)
    }
}

/// APRS-33: a question a program asks (`?APRSP`, `?PING?`), not somebody's message that starts with a question mark.
fn is_question(t: &[u8]) -> bool {
    let t = t.trim_ascii();
    let is = |q: &[u8]| t.eq_ignore_ascii_case(q);
    t.get(..5).is_some_and(|s| s.eq_ignore_ascii_case(b"?APRS")) || [&b"?PING?"[..], b"?VER", b"?VER?", b"?WX?", b"?IGATE?"].into_iter().any(is)
}

/// A fix not older than the beacons' interval (GPS-33), or the fixed position.
#[inline(always)]
pub(crate) fn fresh(f: &Fix, c: &AprsCfg) -> bool {
    f.age_s == FIXED_AGE || c.every_min().is_none_or(|m| f.age_s as u32 <= m as u32 * 60)
}

/// Our position report, for [frame], with 0 5 5 3's comment (`text`) and after it what 0 5 6 4 adds (APRS-54): the battery to 0.1 V.
/// (Ferrite adds the processor's temperature and the power too: neither has been measured on this radio, so neither is said.) It is
/// left out where the report would be longer than APRS allows; in a Mic-E report there is no such end.
#[inline(never)]
fn position(f: &Fix, c: &AprsCfg, text: bool, mv: u16, out: &mut [u8; BEACON_MAX]) -> Option<usize> {
    let comment = if text { c.comment_text() } else { b"" };
    let mut t = Buf::<{ up::COMMENT_LEN + 8 }>::from(comment);
    if c.telemetry && mv > 0 {
        let d = (mv as u32 + 50) / 100;
        let _ = ufmt::uwrite!(t, "{}{}.{}V", if t.is_empty() { "" } else { " " }, d / 10, d % 10);
    }
    let (table, code) = c.symbol_chars();
    let mut r = Report {
        lat: f.pos.lat / 10,
        lon: f.pos.lon / 10,
        table,
        code,
        // APRS-52.1: 360 is north, 0 not known: a receiver's 0 (0.0 to 0.9 degrees) while moving is north (it went out as 001)
        course_speed: (f.speed_kmh > 0).then(|| (if f.heading == 0 { 360 } else { f.heading.min(360) }, (f.speed_kmh as u32 * 1000 / 1852) as u16)),
        altitude: f.three_d.then_some(f.alt_m * 10_000 / 3048),
        messaging: true,
        timestamp: None,
        comment: t.as_bytes(),
        ambiguity: c.ambiguity,
    };
    // APRS-52: a Mic-E report has its latitude where the software's name is otherwise
    let (dest, info) = out.split_first_chunk_mut::<DEST>()?;
    *dest = *TOCALL;
    if c.mic_e != 0 {
        return Some(DEST + build::mic_e(&r, 8 - c.mic_e, dest, info)?);
    }
    let mut n = build::position(&r, info)?;
    if n > POSITION_HEAD + POSITION_TAIL_MAX && t.len() > comment.len() {
        r.comment = comment;
        n = build::position(&r, info)?;
    }
    Some(DEST + n)
}

/// The frame of what [Aprs::next_beacon] made: on the messages' page, as theirs (what two pages share would stay in the image).
pub fn frame(me: &[u8], beacon: &[u8], c: &AprsCfg, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
    let (dest, info) = beacon.split_first_chunk::<DEST>()?;
    framed(Address::from_text(me)?, dest, info, c, out)
}

/// Our frame, by the path of MENU 0 5 9 1.
fn framed(my: Address, dest: &[u8], info: &[u8], c: &AprsCfg, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
    let names = c.path();
    let mut path = [my; 2];
    for (a, n) in path.iter_mut().zip(names.iter()) {
        *a = Address::from_text(n)?;
    }
    Frame::new(my, Address::from_text(dest)?, &path[..names.len().min(2)], info)?.write(out)
}

fn past(now_s: u32, at: u32) -> bool {
    now_s.wrapping_sub(at) as i32 >= 0
}
