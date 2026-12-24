//! APRS messages (docs/APRS.md): what a packet heard means for us, the acks owed for it, and our own messages, tried until
//! they are acknowledged. The rules are Ferrite's (v0.9.17, ferrite-app aprs_live.rs, APRS-6 to APRS-34 and APRS-58); the
//! code is the RT-880's own, messages alone. No clock and no radio in here: the caller gives the seconds and takes the
//! frames to send.
use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame, Tnc2};
use ferrite_app::aprs_live::uaprs::build;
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
/// Between tries, seconds; the last also from the fifth try to giving up.
const RETRY_S: [u32; 5] = [30, 60, 120, 240, 240];
/// Retries this far apart at least, whichever message they are for.
const AUTO_GAP_S: u32 = 30;
/// The software's name on the air: APZ is for experiments.
const TOCALL: &[u8] = b"APZ880";
const PATH: [&[u8]; 2] = [b"WIDE1-1", b"WIDE2-1"];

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
    /// The last number used (the next is one more, 1 to 99).
    id: u8,
    /// The last retry.
    pub(crate) auto: Option<u32>,
}

impl Default for Aprs {
    fn default() -> Self {
        Aprs::new()
    }
}

/// A message inside a packet's information field: who to, the text, its number, and the number of ours it acknowledges.
struct Msg<'a> {
    to: &'a [u8],
    text: &'a [u8],
    id: Option<&'a [u8]>,
    /// "ack" or "rej": then `id` is one of ours.
    end: Option<State>,
    reply: &'a [u8],
}

fn trim(mut b: &[u8]) -> &[u8] {
    while let Some((b' ' | b'\r' | b'\n', r)) = b.split_last() {
        b = r;
    }
    b
}

/// `:ADDRESSEE:text{id}`, the addressee padded to nine; as Ferrite's parser reads it.
fn message(mut info: &[u8]) -> Option<Msg<'_>> {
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
        Aprs { acks: [None; ACKS], seen: [(0, 0); SEEN], seen_at: 0, out: [None; OUT], id: 0, auto: None }
    }

    /// A packet. `me`: our callsign and SSID, empty for none (then nothing is ours). None: not AX.25, or our own come back.
    pub fn receive(&mut self, frame: &[u8], me: &[u8], now_s: u32) -> Option<Rx> {
        let f = Frame::parse(frame)?;
        let me = Address::from_text(me);
        if me.is_some_and(|m| f.src.same(&m)) {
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
        let Some(m) = message(info) else { return Some(rx) };
        if !me.is_some_and(|me| to_me(m.to, &me)) {
            if m.end.is_none() && [&b"CQ"[..], b"QST", b"ALL"].iter().any(|g| m.to.eq_ignore_ascii_case(g)) {
                rx.text = Buf::from(&m.text[..m.text.len().min(TEXT)]);
                rx.got = if self.seen_before(&rx, None, NOTICE_S, now_s) { Got::Copy } else { Got::Notice };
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
        rx.got = if self.seen_before(&rx, m.id, SEEN_PLAIN_S, now_s) { Got::Copy } else { Got::Message };
        Some(rx)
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

    /// The same sender, number and text as one before (a retry), or without a number the same within `plain_s`.
    fn seen_before(&mut self, rx: &Rx, id: Option<&[u8]>, plain_s: u32, now_s: u32) -> bool {
        let (numbered, id) = (id.is_some(), id.unwrap_or(&[]));
        let k = [rx.from.as_bytes(), id, rx.text.as_bytes()].iter().fold(FNV0, |k, b| fnv(fnv(k, b), &[0]));
        let k = k & !1 | numbered as u32 | 2; // (never an empty entry's 0)
        if self.seen.iter().any(|&(key, at)| key == k && (numbered || now_s.wrapping_sub(at) < plain_s)) {
            return true;
        }
        self.seen[self.seen_at as usize] = (k, now_s);
        self.seen_at = (self.seen_at + 1) % SEEN as u8;
        false
    }

    /// Ours, to be sent at the next `tick`. False: no room (four are being tried), or not to be carried by APRS.
    pub fn send(&mut self, to: &[u8], text: &[u8], now_s: u32) -> bool {
        let bad = to.len() > 9 || Address::from_text(to).is_none() || text.is_empty() || text.len() > TEXT || text.iter().any(|c| b"|~{".contains(c));
        let Some(o) = self.out.iter_mut().find(|o| o.is_none()).filter(|_| !bad) else { return false };
        self.id = self.id % 99 + 1;
        *o = Some(Out { peer: Buf::from(to), text: Buf::from(text), from: Buf::new(), id: self.id, tries: 0, next_s: now_s });
        true
    }

    /// APRS mode off, or nothing may be sent: the acks owed are dropped (they would be stale). Ours wait.
    pub fn quiet(&mut self) {
        self.acks = [None; ACKS];
    }

    /// Every message of ours given up.
    pub fn stop(&mut self) {
        self.out = [None; OUT];
    }

    /// One of ours whose time is up, or sent as a callsign that isn't ours any more: its station and text.
    pub fn failed(&mut self, me: &[u8], now_s: u32) -> Option<(Call, Buf<TEXT>)> {
        let c = self.out.iter_mut().find(|c| {
            c.is_some_and(|o| o.tries > 0 && (o.from.as_bytes() != me || o.tries as usize == RETRY_S.len() && past(now_s, o.next_s)))
        })?;
        c.take().map(|o| (o.peer, o.text))
    }

    /// Something is due: an ack, or one of ours whose time has come.
    pub fn due(&self, now_s: u32) -> bool {
        self.acks.iter().any(Option::is_some) || self.out.iter().flatten().any(|o| (o.tries as usize) < RETRY_S.len() && past(now_s, o.next_s))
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
    pub fn next(&mut self, me: &[u8], now_s: u32, out: &mut [u8; FRAME_MAX]) -> Option<usize> {
        let my = Address::from_text(me)?;
        let mut info = [0u8; 96];
        let n = if let Some((peer, id)) = self.acks.iter_mut().find_map(Option::take) {
            build::ack(peer.as_bytes(), id.as_bytes(), &mut info)?
        } else {
            let gap = self.auto.is_none_or(|at| now_s.wrapping_sub(at) >= AUTO_GAP_S);
            let o = self.out.iter_mut().flatten().find(|o| (o.tries as usize) < RETRY_S.len() && past(now_s, o.next_s) && (o.tries == 0 || gap))?;
            if o.tries == 0 {
                o.from = Buf::from(me);
            } else {
                self.auto = Some(now_s);
            }
            o.next_s = now_s.wrapping_add(RETRY_S[o.tries as usize]);
            o.tries += 1;
            build::message(o.peer.as_bytes(), o.text.as_bytes(), Some(num(o.id).as_bytes()), &mut info)?
        };
        let path = [Address::from_text(PATH[0])?, Address::from_text(PATH[1])?];
        Frame::new(my, Address::from_text(TOCALL)?, &path, &info[..n])?.write(out)
    }
}

fn past(now_s: u32, at: u32) -> bool {
    now_s.wrapping_sub(at) as i32 >= 0
}
