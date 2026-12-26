//! What APRS keeps over a power-off (docs/APRS.md): its settings (Ferrite's record of them, LINK-43), the contacts, one's own
//! quick messages and the stations heard, together in one 4 KB sector of the SPI flash. There are two; each save writes all of it to the other one,
//! its first line last, and the newest whose sum is right counts: the power going at any moment leaves the save before.
//!
//! **Wear.** A setting or a contact is saved at once. The stations are not: they are written two minutes after the first is
//! heard and then half an hour apart, and in between only when more come than the RAM holds: a few times running as the list
//! fills, but no more than one a quarter of an hour in the long run. On the busiest channel that is 96 saves a day, 48 a sector:
//! 100,000 of them last over five years; on a quiet one a few a day. Never on the air, and not with something being received.
//!
//! The code is on a page of the SPI flash ([App::job]); what a page or the link reads from the sector is here too, and small.
use crate::acfg;
use crate::aprs::Call;
use crate::heard::{Station, NEWER, STATIONS};
use crate::model::Item;
use crate::report::{Place, Text};
use crate::store::{le32, KEEP, SECTOR};
use crate::{App, Screen};
use ferrite_app::data::{Sym, AGO_UNKNOWN};
use ferrite_core::link::QUICK_OWN;
use ferrite_core::part::crc32;
use ferrite_ui::text::Buf;

/// The sector's first page: the mark, the save's number, how many contacts and stations, the length of the settings, how many
/// quick messages, the sum of all but the mark, the settings.
const HEAD: usize = 256;
const MARK: [u8; 4] = *b"AK\x01\n";
const CFG: usize = 16;
const _: () = assert!(CFG + acfg::REC <= HEAD);
/// The contacts: how many, and a record: the callsign, the name.
pub(crate) const CONTACTS: usize = 24;
const CALL: usize = 9;
pub(crate) const NAME: usize = 12;
const C_REC: usize = CALL + NAME + 1;
/// Then the quick messages that aren't the radio's own words: a record is which it is, and its text.
pub(crate) const QUICKS: usize = 9;
pub(crate) type Phrase = Buf<{ crate::aprs::TEXT }>;
const Q_REC: usize = 1 + crate::aprs::TEXT;
/// The stations, as many as there is room for (`KEPT` without a quick message): a record is a station and when it was heard: by which save's count the radio had started, its second then, the
/// time of day (0: not known).
const S_REC: usize = 92;
pub(crate) const KEPT: usize = (SECTOR as usize - HEAD - CONTACTS * C_REC) / S_REC;
const _: () = assert!(KEPT >= 36 && KEPT <= 64);
const _: () = assert!((SECTOR as usize - HEAD - CONTACTS * C_REC - QUICKS * Q_REC) / S_REC > STATIONS);

/// Between saves for the stations alone, seconds; the first after a start; and when some would be lost one is allowed for each
/// `FULL_S`, up to `AHEAD` of them ahead of time.
const HEARD_S: u32 = 30 * 60;
const FIRST_S: u32 = 2 * 60;
const FULL_S: u32 = 15 * 60;
const AHEAD: u32 = 8;

/// A contact's record in the link and in `from`: the callsign (10), the name (12), delete.
pub(crate) const CONTACT: usize = 23;
const _: () = assert!(CONTACTS == 24);
/// A quick message's: which, the flags, the text.
pub(crate) const QUICK: usize = 2 + crate::aprs::TEXT;
/// What came of one ([put]).
pub(crate) const DONE: usize = 0;
pub(crate) const NONE: usize = 1;
pub(crate) const FULL: usize = 2;
pub(crate) const BAD: usize = 3;
const FAILED: usize = 4;
/// What the radio's own pages ask for ([Keep::ask]): the contact of `msgs.to` with the name typed last, or it deleted.
pub(crate) const ADD: u8 = 1;
pub(crate) const DELETE: u8 = 2;
/// Or one of the settings' texts taken over.
pub(crate) const TYPED: u8 = 3;
/// Or the quick message that `text_st` is about, as typed; or the radio's own words for it again.
pub(crate) const OWN: u8 = 4;
pub(crate) const FACTORY: u8 = 5;

/// Which sector counts, and what of it still does. (All zeros at the start.)
pub(crate) struct Keep {
    at: u32,
    seq: u32,
    pub contacts: u8,
    /// How many quick messages are one's own.
    own: u8,
    /// The stations there that no newer one in RAM replaces, a bit each.
    pub live: u64,
    /// The start's own number: a station with another was heard before it.
    boot: u16,
    /// The seconds of the last save, and when a station was first heard that isn't in it.
    pub wrote: Option<u32>,
    pub heard: Option<u32>,
    /// When the saves made so far will have been paid for (`AHEAD`).
    paid: u32,
    looked: bool,
    /// The settings or the list were changed by hand: to be saved now.
    pub now: bool,
    pub ask: u8,
}

impl Keep {
    pub const fn new() -> Self {
        Keep { at: 0, seq: 0, contacts: 0, own: 0, live: 0, boot: 0, wrote: None, heard: None, paid: 0, looked: false, now: false, ask: 0 }
    }

    /// A station was heard at `s`.
    pub fn changed(&mut self, s: u32) {
        self.heard = self.heard.or(Some(s));
    }
}

// ---- resident: when, and what is read ----

/// The settings read at the start, and a save when one is due.
pub(crate) fn tick(app: &mut App) {
    if !app.keep.looked {
        look(app);
        return;
    }
    if app.keep.ask != 0 {
        app.job(if app.keep.ask == TYPED { Screen::AprsTake } else { Screen::AprsKeep }, &[], &mut []);
        return;
    }
    let (k, s) = (&app.keep, app.msgs.s);
    let heard = k.heard.is_some_and(|h| k.wrote.map_or(s.wrapping_sub(h) >= FIRST_S, |w| s.wrapping_sub(w) >= HEARD_S));
    let editing = matches!(app.cur().s, Screen::Edit(_) | Screen::Text | Screen::PosEntry | Screen::Smart);
    // (what the user changed is not kept waiting by a slot that receives: beacons switched off would be on again after a power-off)
    if k.now && !editing || heard && !app.live.rx.iter().any(|&r| r) {
        save(app);
    }
}

/// Whether what is kept has been read; it is now, if its page can be had. After an update it can't until the pages are in, and
/// the radio isn't started again then: a save before this would be over all that was kept.
fn look(app: &mut App) -> bool {
    app.keep.looked = app.keep.looked || app.job(Screen::AprsTake, &[], &mut []).is_some();
    app.keep.looked
}

/// All of it written. (One that fails isn't tried again and again: with the next change.)
pub(crate) fn save(app: &mut App) -> bool {
    if !look(app) {
        return false;
    }
    let s = app.msgs.s;
    (app.keep.now, app.keep.heard, app.keep.wrote, app.keep.paid) = (false, None, Some(s), app.keep.paid.max(s) + FULL_S);
    let ok = app.job(Screen::AprsKeep, &[], &mut []).is_some();
    // (the end of a full list has gone)
    let last = (crate::heard::count(app) as u16).saturating_sub(1);
    app.nav.iter_mut().filter(|n| matches!(n.s, Screen::Heard | Screen::Station)).for_each(|n| n.sel = n.sel.min(last));
    ok
}

/// Before a station is taken in: the list is saved first when the one that makes room would be lost, if that isn't too often.
/// (One that is there already, but was heard since, goes as it is there.)
pub(crate) fn before(app: &mut App) {
    let h = &app.msgs.heard;
    if h.n as usize == STATIONS && h.list[STATIONS - 1].kept & !NEWER == 0 && app.keep.paid <= app.msgs.s + (AHEAD - 1) * FULL_S {
        save(app);
    }
}

/// A contact added or renamed by its callsign, or deleted, or a quick message: its record in, and all of it saved.
pub(crate) fn put(app: &mut App, rec: &[u8]) -> usize {
    if !matches!(rec.len(), CONTACT | QUICK) {
        return BAD;
    }
    if !look(app) {
        return FAILED;
    }
    app.job(Screen::AprsKeep, rec, &mut []).unwrap_or(FAILED)
}

impl App {
    /// Bytes of the save in use, read until two readings agree, as the store's own: a slip of the bus would be in the next save.
    fn kept(&self, at: usize, b: &mut [u8]) -> bool {
        let sure = |a: u32, b: &mut [u8]| {
            let again = &mut [0u8; 16][..b.len()];
            (0..4).any(|_| self.store.read_raw(a, b) && self.store.read_raw(a, again) && b == again)
        };
        self.keep.at != 0 && b.chunks_mut(16).zip((self.keep.at + at as u32..).step_by(16)).all(|(b, a)| sure(a, b))
    }
}

fn stations_at(k: &Keep) -> usize {
    HEAD + k.contacts as usize * C_REC + k.own as usize * Q_REC
}

/// The callsign or name in a field padded with zeros.
fn field<const N: usize>(b: &[u8]) -> Buf<N> {
    Buf::from(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}

/// Contact `i`, in the order of their callsigns: the callsign and the name.
#[inline(never)]
pub(crate) fn contact(app: &App, i: usize) -> Option<(Call, Buf<NAME>)> {
    let mut b = [0u8; C_REC];
    let ok = i < app.keep.contacts as usize && app.kept(HEAD + i * C_REC, &mut b);
    ok.then(|| (field(&b[..CALL]), field(&b[CALL..CALL + NAME])))
}

/// Quick message `i` where it is one's own.
#[inline(never)]
pub(crate) fn phrase(app: &App, i: usize) -> Option<Phrase> {
    let mut b = [0u8; Q_REC];
    let at = |k: usize| HEAD + app.keep.contacts as usize * C_REC + k * Q_REC;
    let k = (0..app.keep.own as usize).find(|&k| app.kept(at(k), &mut b[..1]) && b[0] as usize == i)?;
    app.kept(at(k), &mut b).then(|| field(&b[1..]))
}

/// The name `call` is saved with.
pub(crate) fn name_of(app: &App, call: &[u8]) -> Option<Buf<NAME>> {
    (0..app.keep.contacts as usize).find_map(|i| contact(app, i).filter(|c| c.0.as_bytes() == call)).map(|c| c.1)
}

/// The rows of the stations there that the list goes on with, the newest first.
pub(crate) fn rows(app: &App) -> impl Iterator<Item = usize> + '_ {
    (0..KEPT).filter(|r| app.keep.live >> r & 1 != 0)
}

/// How many of them were heard in the last hour (the card on home).
pub(crate) fn hour(app: &App) -> usize {
    rows(app).filter(|&r| ago(app, r) < 3600).count()
}

/// How long ago station `r` there was heard, seconds.
fn ago(app: &App, r: usize) -> u32 {
    let mut b = [0u8; 10];
    app.kept(stations_at(&app.keep) + r * S_REC + 20, &mut b);
    let (s, utc) = (app.msgs.s, le32(&b, 6));
    match app.utc() {
        _ if u16::from_le_bytes([b[0], b[1]]) == app.keep.boot => s.wrapping_sub(le32(&b, 2)),
        Some(t) if utc != 0 && t >= utc => t - utc,
        _ => AGO_UNKNOWN,
    }
}

/// The callsign alone of station `r` there.
pub(crate) fn call(app: &App, r: usize) -> Call {
    let mut b = [0u8; CALL];
    if app.kept(stations_at(&app.keep) + r * S_REC, &mut b) { field(&b) } else { Buf::new() }
}

/// Station `r` there.
#[inline(never)]
pub(crate) fn station(app: &App, r: usize) -> Option<Station> {
    let mut b = [0u8; S_REC];
    if !app.kept(stations_at(&app.keep) + r * S_REC, &mut b) {
        return None;
    }
    let half = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let flags = b[47];
    Some(Station {
        call: field(&b[..CALL]),
        via: field(&b[CALL..2 * CALL]),
        times: half(18),
        at: app.msgs.s.wrapping_sub(ago(app, r)),
        placed: flags & 1 != 0,
        place: Place {
            lat: le32(&b, 30) as i32,
            lon: le32(&b, 34) as i32,
            sym: Sym { table: b[38], code: b[39] },
            course: (flags & 2 != 0).then(|| (half(40), half(42))),
            alt: (flags & 4 != 0).then(|| half(44) as i16 as i32),
            mic_e: b[46] & 15,
            device: b[48],
        },
        comment: Text::from(field::<40>(&b[49..89]).as_bytes()),
        kept: r as u8 + 1,
    })
}

// ---- on two pages: what is read or taken; what is written ----

/// The newest save read (nothing in `from`); or the settings' record in it taken: how long the reason in `to` is when it isn't.
#[inline(never)]
pub(crate) fn take(app: &mut App, from: &[u8], to: &mut [u8]) -> Option<usize> {
    if from.is_empty() {
        if app.keep.ask == TYPED {
            app.keep.ask = 0;
            acfg::typed(app);
            return Some(0);
        }
        let _ = load(app); // (None: nothing is kept yet)
        return Some(0);
    }
    let why = acfg::apply(app, from, false).err().unwrap_or("").as_bytes();
    to.get_mut(..why.len())?.copy_from_slice(why);
    Some(why.len())
}

/// All of it saved, with the contact or the quick message in `from` added, changed or deleted; or with room in `to` the settings' record into it.
#[inline(never)]
pub(crate) fn give(app: &mut App, from: &[u8], to: &mut [u8]) -> Option<usize> {
    if to.is_empty() {
        return if app.keep.ask != 0 { asked(app) } else { write(app, from) };
    }
    let r = acfg::record(app);
    to.get_mut(..r.len())?.copy_from_slice(r.as_bytes());
    Some(r.len())
}

/// [Keep::ask].
fn asked(app: &mut App) -> Option<usize> {
    let ask = core::mem::take(&mut app.keep.ask);
    if ask >= OWN {
        return Some(phrased(app, ask == OWN));
    }
    let (mut r, call, name) = ([0u8; CONTACT], app.msgs.to, app.text);
    let name = name.as_bytes().trim_ascii_end();
    let n = name.len().min(NAME);
    r[..call.len()].copy_from_slice(call.as_bytes());
    r[10..10 + n].copy_from_slice(&name[..n]);
    r[CONTACT - 1] = (ask == DELETE) as u8;
    let what: &[u8] = match write(app, &r) {
        Some(DONE) if ask == DELETE => b"Contact deleted",
        Some(DONE) => b"Contact saved",
        Some(FULL) => b"24 contacts: full",
        _ => b"Not saved",
    };
    let l = &mut app.nav[app.depth - 1];
    l.sel = l.sel.min((app.keep.contacts as u16).saturating_sub((l.s == Screen::Contacts) as u16));
    app.full = true;
    crate::msgs::say(app, what, call.as_bytes());
    Some(0)
}

/// The quick message that was edited, or put back.
fn phrased(app: &mut App, own: bool) -> usize {
    let crate::text::TextFor::Quick(i) = app.text_st.to else { return 0 };
    let (mut r, t) = ([0u8; QUICK], app.text);
    let t = t.as_bytes().trim_ascii_end();
    // (the radio's own words kept as they are stay the radio's)
    let mine = own && (t != crate::phrases::factory(i as usize) || phrase(app, i as usize).is_some());
    (r[0], r[1]) = (i, mine as u8 * QUICK_OWN);
    r[2..2 + t.len()].copy_from_slice(t);
    let (what, why): (&[u8], &[u8]) = match write(app, &r) {
        Some(DONE) if own => (b"Quick message kept", t),
        Some(DONE) => (b"Factory text", b""),
        Some(BAD) => (b"Not kept", b"APRS can't carry | ~ {"),
        _ => (b"Not saved", b""),
    };
    app.full = true;
    crate::msgs::say(app, what, why);
    0
}

fn sum(app: &App, a: u32, n: usize, mut crc: u32) -> u32 {
    let (mut b, mut i) = ([0u8; 64], 0);
    while i < n {
        let k = (n - i).min(64);
        app.store.read_raw(a + i as u32, &mut b[..k]);
        crc = crc32(crc, &b[..k]);
        i += k;
    }
    crc
}

/// A good save in the sector at `a`: its number, its contacts, its stations, its quick messages.
#[inline(never)]
fn good(app: &App, a: u32) -> Option<(u32, [u8; 3])> {
    let mut h = [0u8; CFG];
    let ok = app.store.read_raw(a, &mut h) && h[..4] == MARK && h[8] as usize <= CONTACTS && h[9] as usize <= KEPT && h[10] as usize <= HEAD - CFG;
    let body = h[8] as usize * C_REC + h[9] as usize * S_REC + h[11] as usize * Q_REC;
    if !ok || body > SECTOR as usize - HEAD {
        return None;
    }
    let crc = sum(app, a + HEAD as u32, body, 0);
    let crc = sum(app, a + CFG as u32, h[10] as usize, crc32(crc, &h[4..12]));
    (crc == le32(&h, 12)).then(|| (le32(&h, 4), [h[8], h[9], h[11]]))
}

#[inline(never)]
fn load(app: &mut App) -> Option<()> {
    // (once more, should the bus have slipped: the older save, or none, would be taken for the newest)
    let [a, b] = [KEEP, KEEP + SECTOR].map(|a| (0..2).find_map(|_| good(app, a)).map(|g| (a, g)));
    let (at, (seq, [contacts, n, own])) = match (a, b) {
        (Some(a), Some(b)) => if (a.1.0.wrapping_sub(b.1.0) as i32) > 0 { a } else { b },
        (a, b) => a.or(b)?,
    };
    (app.keep.at, app.keep.seq, app.keep.contacts, app.keep.own, app.keep.live, app.keep.boot) = (at, seq, contacts, own, bits(n as usize), seq.wrapping_add(1) as u16);
    let mut b = [0u8; HEAD - CFG];
    let mut n = [0u8];
    app.kept(10, &mut n);
    let n = n[0] as usize;
    app.kept(CFG, &mut b[..n]);
    // (one that another version wrote and this one doesn't take: as delivered. The SSID is the radio's settings' own)
    let (ssid, dirty) = (app.vals[Item::Ssid as usize], app.dirty);
    let _ = acfg::apply(app, &b[..n], true);
    (app.vals[Item::Ssid as usize], app.dirty, app.keep.now) = (ssid, dirty, false);
    Some(())
}

const fn bits(n: usize) -> u64 {
    if n >= 64 { u64::MAX } else { (1 << n) - 1 }
}

/// Bytes on their way into the new sector, a flash page at a time.
struct Out {
    a: u32,
    b: [u8; 256],
    n: usize,
    crc: u32,
    ok: bool,
}

impl Out {
    fn put(&mut self, app: &mut App, d: &[u8]) {
        self.crc = crc32(self.crc, d);
        for &c in d {
            self.b[self.n] = c;
            self.n += 1;
            if self.n == self.b.len() {
                self.flush(app);
            }
        }
    }

    fn flush(&mut self, app: &mut App) {
        self.ok &= self.n == 0 || app.store.keep_program(self.a, &self.b[..self.n]).is_ok();
        self.a += self.n as u32;
        self.n = 0;
    }
}

/// Everything into the other sector, with `change` made to the contacts or the quick messages. None: not written, and the save before stays.
fn write(app: &mut App, change: &[u8]) -> Option<usize> {
    let new = <&[u8; CONTACT]>::try_from(change).ok();
    if let Some(r) = new {
        let call = field::<10>(&r[..10]);
        let (there, gone) = (name_of(app, call.as_bytes()), r[CONTACT - 1] & 1 != 0);
        if !(3..=9).contains(&call.len()) || !call.as_bytes().iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'-') {
            return Some(BAD);
        } else if gone && there.is_none() {
            return Some(NONE);
        } else if !gone && there == Some(name(r)) {
            return Some(DONE);
        } else if !gone && there.is_none() && app.keep.contacts as usize >= CONTACTS {
            return Some(FULL);
        }
    }
    let phrased = <&[u8; QUICK]>::try_from(change).ok().map(|r| (r[0] as usize, (r[1] & QUICK_OWN != 0).then(|| field(&r[2..]))));
    if let Some((i, t)) = &phrased {
        if *i >= QUICKS {
            return Some(NONE);
        } else if t.as_ref().is_some_and(|t: &Phrase| t.as_bytes().iter().any(|c| b"|~{".contains(c) || !(b' '..=b'~').contains(c))) {
            return Some(BAD);
        } else if phrase(app, *i) == *t {
            return Some(DONE);
        }
    }
    // one of the two has our mark at any moment: without it, what a cut leaves can't be told from somebody else's
    let marked = [KEEP, KEEP + SECTOR].map(|a| ours(app, a));
    let to = if app.keep.at == KEEP || app.keep.at == 0 && marked[0] { KEEP + SECTOR } else { KEEP };
    if app.keep.at != 0 || marked != [false; 2] {
        app.store.keep_erase(to).ok()?;
    } else if ![KEEP, KEEP + SECTOR].iter().all(|&a| blank(app, a)) {
        return None; // somebody else's
    }
    app.store.keep_program(to, &MARK).ok()?;
    let mut o = Out { a: to + HEAD as u32, b: [0; 256], n: 0, crc: 0, ok: true };
    // the contacts, by callsign, the new one in its place
    let (mut n, mut i, mut waits) = (0usize, 0, new.filter(|r| r[CONTACT - 1] & 1 == 0));
    loop {
        let old = contact(app, i);
        let before = |r: &[u8; CONTACT]| old.as_ref().is_none_or(|c| *field::<10>(&r[..10]).as_bytes() <= *c.0.as_bytes());
        if let Some(r) = waits.filter(|r| n < CONTACTS && before(r)) {
            waits = None;
            put_contact(app, &mut o, &r[..CALL], name(r).as_bytes());
            n += 1;
        }
        let Some((c, name)) = old else { break };
        i += 1;
        if new.is_none_or(|r| field::<10>(&r[..10]) != c) && n < CONTACTS {
            put_contact(app, &mut o, c.as_bytes(), name.as_bytes());
            n += 1;
        }
    }
    let mut own = 0;
    for i in 0..QUICKS {
        let t = match &phrased {
            Some((k, t)) if *k == i => *t,
            _ => phrase(app, i),
        };
        if let Some(t) = t {
            let mut b = [0u8; Q_REC];
            b[0] = i as u8;
            b[1..1 + t.len()].copy_from_slice(t.as_bytes());
            o.put(app, &b);
            own += 1;
        }
    }
    let room = ((SECTOR as usize - HEAD - n * C_REC - own * Q_REC) / S_REC).min(KEPT);
    // the stations: those in RAM, then the ones kept before
    let (ram, boot) = (app.msgs.heard.n as usize, app.keep.boot);
    for k in 0..ram {
        let s = app.msgs.heard.list[k];
        let ago = app.msgs.s.wrapping_sub(s.at);
        let utc = app.utc().map_or(0, |t| t.saturating_sub(ago));
        let r = record(&s, boot, utc);
        o.put(app, &r);
    }
    let (mut m, old) = (ram, app.keep.live);
    for r in (0..KEPT).filter(|r| old >> r & 1 != 0) {
        let mut b = [0u8; S_REC];
        if m < room && app.kept(stations_at(&app.keep) + r * S_REC, &mut b) {
            o.put(app, &b);
            m += 1;
        }
    }
    o.flush(app);
    // the first page, and with it the sum that makes it count
    let seq = app.keep.seq.wrapping_add(1);
    let cfg = acfg::record(app);
    let mut h = [0u8; HEAD];
    h[4..8].copy_from_slice(&seq.to_le_bytes());
    (h[8], h[9], h[10], h[11]) = (n as u8, m as u8, cfg.len() as u8, own as u8);
    h[CFG..CFG + cfg.len()].copy_from_slice(cfg.as_bytes());
    let crc = crc32(crc32(o.crc, &h[4..12]), cfg.as_bytes());
    h[12..16].copy_from_slice(&crc.to_le_bytes());
    let end = CFG + cfg.len();
    if !o.ok || app.store.keep_program(to + 4, &h[4..end]).is_err() || good(app, to) != Some((seq, [n as u8, m as u8, own as u8])) {
        return None;
    }
    (app.keep.at, app.keep.seq, app.keep.contacts, app.keep.own, app.keep.live) = (to, seq, n as u8, own as u8, bits(m) & !bits(ram));
    for (k, s) in app.msgs.heard.list[..ram].iter_mut().enumerate() {
        s.kept = k as u8 + 1;
    }
    Some(DONE)
}

/// The name in a contact's record, in the characters a name has (CHAN-31).
fn name(r: &[u8; CONTACT]) -> Buf<NAME> {
    let mut b = Buf::new();
    r[10..10 + NAME].iter().take_while(|&&c| c != 0).for_each(|&c| b.push(&[ferrite_core::name::map_name(c)]));
    b
}

fn put_contact(app: &mut App, o: &mut Out, call: &[u8], name: &[u8]) {
    let mut b = [0u8; C_REC];
    b[..call.len()].copy_from_slice(call);
    b[CALL..CALL + name.len()].copy_from_slice(name);
    o.put(app, &b);
}

fn record(s: &Station, boot: u16, utc: u32) -> [u8; S_REC] {
    let (mut b, p) = ([0u8; S_REC], &s.place);
    let mut at = |i: usize, d: &[u8]| b[i..i + d.len()].copy_from_slice(d);
    let n = |t: &[u8]| t.len().min(CALL);
    at(0, &s.call.as_bytes()[..n(s.call.as_bytes())]);
    at(CALL, &s.via.as_bytes()[..n(s.via.as_bytes())]);
    at(18, &s.times.to_le_bytes());
    at(20, &boot.to_le_bytes());
    at(22, &s.at.to_le_bytes());
    at(26, &utc.to_le_bytes());
    at(30, &p.lat.to_le_bytes());
    at(34, &p.lon.to_le_bytes());
    let (c, v) = p.course.unwrap_or((0, 0));
    at(40, &c.to_le_bytes());
    at(42, &v.to_le_bytes());
    at(44, &(p.alt.unwrap_or(0).clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_le_bytes());
    at(38, &[p.sym.table, p.sym.code]);
    at(46, &[p.mic_e, s.placed as u8 | (p.course.is_some() as u8) << 1 | (p.alt.is_some() as u8) << 2, p.device]);
    at(49, s.comment.as_bytes());
    b
}

fn ours(app: &App, a: u32) -> bool {
    let mut b = [0u8; 4];
    app.store.read_raw(a, &mut b) && b == MARK
}

/// But for the mark, perhaps half written.
fn blank(app: &App, a: u32) -> bool {
    let mut b = [0u8; 64];
    (0..SECTOR / 64).all(|k| app.store.read_raw(a + k * 64, &mut b) && b[if k == 0 { MARK.len() } else { 0 }..].iter().all(|&x| x == 0xFF))
}
