//! The satellites on the SPI flash (SAT-2, SAT-21), 0x0EE000-0x0EFFFF: the list Console writes, its info, and each satellite's
//! choices.
//!
//! **Two sectors, one of them the list.** A new list goes into the other one, whole, and counts once its header is there: the
//! header is programmed last, so a power cut at any write leaves the old list or the new one. Then the old sector is the next
//! list's.
//!
//! | In a sector | What |
//! |---|---|
//! | 0 | the mark, "RSAT" (first of all: the sector is ours) |
//! | 4 | the list's number (u32), its records' length (u16), 0, the layout (1) |
//! | 12 | the info, the link's 16 bytes (0xFF: none) |
//! | 28 | the CRC-32 of the records, and of the 32 bytes before it |
//! | 40 | the records, one after another |
//! | 3628 | the choices: 39 of 12 bytes, a new one after the last: catalogue number, Ferrite's 6 bytes, half a CRC-32 |
//!
//! **A record** is the link's (ferrite_core::sat::wire), its place in the list in byte 3 and without what is always 0: bytes
//! 0-59, then 13 a transponder. 32 satellites with 4 transponders each fit; Ferrite's own layout takes 5 each but isn't safe
//! against a cut while a list is written.
//!
//! Reading is in the program flash, all that writes in a page (overlay.rs): it is needed while Console writes, and for a choice.
use crate::flashmap::SATS;
use crate::store::{le32, Done, Flash, Store, FAULT, PAGE, SECTOR};
use crate::overlay::Work;
use crate::App;
use ferrite_core::link::{what, Status, ADD, SATS_MAX};
use ferrite_core::part::crc32;
use ferrite_core::sat::data::Prefs;
use ferrite_core::sat::wire::{self, INFO_LEN, REC_LEN};

pub const AREA: u32 = SATS.at;
const MARK: [u8; 4] = *b"RSAT";
const LAYOUT: u8 = 1;
const HEAD: usize = 36;
const RECS: u32 = 40;
const INFO_AT: usize = 12;
/// A record's bytes before its transponders, and a transponder's.
const FIXED: usize = 60;
const TP: usize = 13;
const CHOICE: usize = 12;
const CHOICES: u8 = 39;
const CHOICES_AT: u32 = SECTOR - CHOICES as u32 * CHOICE as u32;
/// The bytes there are for the records.
const ROOM: u32 = CHOICES_AT - RECS;
/// What was sent is the list once nothing has followed for this long, or when it is read or its info is written.
const QUIET_MS: u32 = 2_000;
pub const NO_ROOM: &str = "no room: fewer satellites or transponders";

/// What there is, in RAM.
pub(crate) struct Area {
    /// Looked for since the start; and whether it may be written (blank, or this list's own).
    found: bool,
    ours: bool,
    /// The list's sector, 0 or 1 (0 with none), its number, its records' length, its places (a bit each).
    bank: u8,
    seq: u32,
    len: u16,
    pub held: u32,
    /// Whether it has an info.
    pub info: bool,
    /// The choices written.
    choices: u8,
    /// +1 with every change of the list.
    pub ver: u16,
    /// The next list is being written: its records' length and places; when the last of it came.
    next: bool,
    /// It was begun by clearing all: one record of it refused, the list before stays.
    whole: bool,
    /// The list is what came of one like that before it was broken off: no info ended it. (Not known after a restart.)
    pub short: bool,
    nlen: u16,
    nheld: u32,
    at: u32,
}

impl Area {
    pub const fn new() -> Self {
        Area { found: false, ours: false, bank: 0, seq: 0, len: 0, held: 0, info: false, choices: 0, ver: 0, next: false, whole: false, short: false, nlen: 0, nheld: 0, at: 0 }
    }

    /// Something to write out by now (or it hasn't been looked for).
    pub fn due(&self, now: u32) -> bool {
        !self.found || self.next && now.wrapping_sub(self.at) >= QUIET_MS
    }

    /// To be looked for, or finished, before it is read.
    pub fn stale(&self) -> bool {
        !self.found || self.next
    }

    pub fn found(&self) -> bool {
        self.found
    }

    fn base(&self) -> u32 {
        AREA + self.bank as u32 * SECTOR
    }

    fn other(&self) -> u32 {
        AREA + (self.bank ^ 1) as u32 * SECTOR
    }
}

// ---- Reading ----

impl Store {
    /// The record `at` the start of the list's (0: the first), `at` moved to the next: its first 60 bytes, its place in byte 3.
    /// False: no more.
    #[inline(never)]
    pub(crate) fn sat_step(&self, at: &mut u16, b: &mut [u8; REC_LEN]) -> bool {
        *at < self.sats.len && self.read_raw(self.sats.base() + RECS + *at as u32, &mut b[..FIXED]) && {
            *at += (FIXED + (b[2] as usize).min(5) * TP) as u16;
            true
        }
    }

    /// Place `k`'s record, the link's 152 bytes. False: nothing there.
    #[inline(never)]
    pub fn sat_rec(&self, k: u8, b: &mut [u8; REC_LEN]) -> bool {
        b.fill(0);
        let mut at = 0;
        while self.sat_step(&mut at, b) {
            if b[3] == k {
                b[3] = 0;
                let n = (b[2] as usize).min(5);
                let a = self.sats.base() + RECS + at as u32 - (n * TP) as u32;
                for i in 0..n {
                    self.read_raw(a + (i * TP) as u32, &mut b[72 + 16 * i..][..TP]);
                }
                return true;
            }
        }
        false
    }

    /// The info record; None: none was written.
    pub fn sat_info(&self) -> Option<[u8; INFO_LEN]> {
        let mut b = [0u8; INFO_LEN];
        (self.sats.info && self.read_raw(self.sats.base() + INFO_AT as u32, &mut b)).then_some(b)
    }

    /// The choices kept for satellite `id`.
    #[inline(never)]
    pub fn sat_choice(&self, id: u32) -> Option<Prefs> {
        let mut b = [0u8; CHOICE];
        (0..self.sats.choices).rev().find_map(|i| {
            self.read_raw(self.sats.base() + CHOICES_AT + i as u32 * CHOICE as u32, &mut b);
            let [_, _, _, _, p @ .., _, _] = b;
            (le32(&b, 0) == id && sum(&b) == [b[10], b[11]]).then(|| wire::prefs_decode(&p))
        })
    }

    /// Whether satellite record `rec` has room at place `k`, beside those of the other places.
    #[inline(never)]
    fn sat_fits(&self, k: u16, rec: &[u8]) -> bool {
        let (mut b, mut at, mut len) = ([0u8; REC_LEN], 0, self.sats.nlen);
        if !self.sats.next {
            len = 0;
            loop {
                let from = at;
                if !self.sat_step(&mut at, &mut b) {
                    break;
                }
                len += if b[3] as u16 == k { 0 } else { at - from };
            }
        }
        rec.len() != REC_LEN || len as u32 + (FIXED + (rec[2] as usize).min(5) * TP) as u32 <= ROOM
    }

    // ---- Writing (in the page) ----

    fn sat_write(&mut self, mut a: u32, mut d: &[u8]) -> Done {
        let mut g = self.open()?;
        while !d.is_empty() {
            let (now, rest) = d.split_at(d.len().min((PAGE - a % PAGE) as usize));
            g.program(a, now)?;
            (a, d) = (a + now.len() as u32, rest);
        }
        Ok(())
    }

    /// Nothing there yet, but for a mark cut short.
    fn sat_blank(&self) -> bool {
        let mut b = [0u8; 64];
        (AREA..AREA + 2 * SECTOR).step_by(64).all(|a| {
            self.read_raw(a, &mut b);
            b[if a % SECTOR == 0 { 4 } else { 0 }..].iter().all(|&x| x == 0xFF)
        })
    }

    /// The list: the newer of the two whose sums are right.
    fn sat_find(&mut self) {
        let mut s = Area { found: true, ver: self.sats.ver.wrapping_add(1), ..Area::new() };
        for bank in 0..2u8 {
            let mut h = [0u8; HEAD];
            // (once more, should the bus have slipped)
            for _ in 0..2 {
                self.read_raw(AREA + bank as u32 * SECTOR, &mut h);
                s.ours |= h[..4] == MARK;
                let (seq, len) = (le32(&h, 4), u16::from_le_bytes([h[8], h[9]]));
                if h[..4] != MARK || h[11] != LAYOUT || crc32(0, &h[..32]) != le32(&h, 32) || len as u32 > ROOM || s.seq != 0 && (seq.wrapping_sub(s.seq) as i32) < 0 {
                    continue;
                }
                if crate::bootpic::sum(self, AREA + bank as u32 * SECTOR + RECS, len as u32) == le32(&h, 28) {
                    (s.bank, s.seq, s.len, s.info) = (bank, seq, len, h[INFO_AT..][..INFO_LEN].iter().any(|&x| x != 0xFF));
                    break;
                }
            }
        }
        s.ours = s.ours || self.sat_blank();
        self.sats = s;
        if self.sats.seq == 0 {
            return;
        }
        let (mut at, mut b) = (0, [0u8; REC_LEN]);
        while self.sat_step(&mut at, &mut b) {
            self.sats.held |= 1 << (b[3] & 31);
        }
        // the choices: past the last that isn't blank
        let mut b = [0u8; CHOICE];
        for i in 0..CHOICES {
            self.read_raw(self.sats.base() + CHOICES_AT + i as u32 * CHOICE as u32, &mut b);
            if b.iter().any(|&x| x != 0xFF) {
                self.sats.choices = i + 1;
            }
        }
    }

    /// The other sector made ready for a list, with this one's records of the places in `of`. It is the next list's only once all
    /// of them are there: any of it failing, the list stays as it is.
    fn sat_begin(&mut self, of: u32) -> Done {
        if !self.sats.ours && self.writable() {
            return Err("the satellites' place in the flash isn't free");
        }
        let (at, used) = (self.sats.other(), !self.sat_blank());
        self.sats.next = false;
        let mut g = self.open()?;
        if used {
            g.erase(at)?; // (not with no mark in either yet: cut short, it would leave what can't be told from someone else's)
        }
        g.program(at, &MARK)?;
        (self.sats.ours, self.sats.nlen, self.sats.nheld) = (true, 0, 0);
        let mut b = [0u8; REC_LEN];
        for i in 0..SATS_MAX as u8 {
            if of & self.sats.held & 1 << i != 0 {
                if !self.sat_rec(i, &mut b) {
                    return Err(FAULT); // (one read wrong: the list stays)
                }
                self.sat_append(i, &b)?;
            }
        }
        (self.sats.next, self.sats.whole) = (true, of == 0);
        Ok(())
    }

    /// (There is room: [`write`] sees to it.)
    fn sat_append(&mut self, k: u8, rec: &[u8; REC_LEN]) -> Done {
        let mut b = [0u8; FIXED + 5 * TP];
        b[..FIXED].copy_from_slice(&rec[..FIXED]);
        b[3] = k;
        let n = (rec[2] as usize).min(5);
        for i in 0..n {
            b[FIXED + TP * i..][..TP].copy_from_slice(&rec[72 + 16 * i..][..TP]);
        }
        let len = FIXED + TP * n;
        self.sat_write(self.sats.other() + RECS + self.sats.nlen as u32, &b[..len])?;
        self.sats.nlen += len as u16;
        self.sats.nheld |= 1 << k;
        Ok(())
    }

    /// The list being written is the list, from the moment its header is there.
    fn sat_commit(&mut self, info: Option<[u8; INFO_LEN]>) -> Done {
        let (at, len) = (self.sats.other(), self.sats.nlen);
        self.sats.next = false;
        // the choices made for the satellites it has; one broken off: all of them, for the rest of it
        let (mut a, mut n) = (at + RECS, 0u8);
        let mut h = [0u8; 8];
        while self.sats.whole && n < self.sats.choices {
            let (mut c, i) = ([0u8; CHOICE], n as u32 * CHOICE as u32);
            self.read_raw(self.sats.base() + CHOICES_AT + i, &mut c);
            self.sat_write(at + CHOICES_AT + i, &c)?;
            n += 1;
        }
        while !self.sats.whole && a < at + RECS + len as u32 {
            self.read_raw(a, &mut h);
            let id = le32(&h, 4);
            if let Some(p) = self.sat_choice(id) {
                self.sat_write(at + CHOICES_AT + n as u32 * CHOICE as u32, &entry(id, &p))?;
                n += 1;
            }
            a += (FIXED + (h[2] as usize).min(5) * TP) as u32;
        }
        let mut b = [0u8; HEAD];
        b[..4].copy_from_slice(&MARK);
        let seq = self.sats.seq.wrapping_add(1).max(1);
        b[4..8].copy_from_slice(&seq.to_le_bytes());
        b[8..10].copy_from_slice(&len.to_le_bytes());
        b[11] = LAYOUT;
        b[INFO_AT..][..INFO_LEN].copy_from_slice(&info.unwrap_or([0xFF; INFO_LEN]));
        b[28..32].copy_from_slice(&crate::bootpic::sum(self, at + RECS, len as u32).to_le_bytes());
        let c = crc32(0, &b[..32]);
        b[32..].copy_from_slice(&c.to_le_bytes());
        self.sat_write(at + 4, &b[4..])?;
        let s = &mut self.sats;
        s.short |= s.whole;
        (s.bank, s.seq, s.len, s.held, s.info, s.choices, s.ver) = (s.bank ^ 1, seq, len, s.nheld, info.is_some(), n, s.ver.wrapping_add(1));
        Ok(())
    }

    fn sat_choose(&mut self, id: u32, p: &Prefs) -> Done {
        if self.sat_choice(id) == Some(*p) || self.sats.seq == 0 {
            return Ok(());
        }
        if self.sats.choices >= CHOICES {
            self.sat_begin(u32::MAX)?;
            self.sat_commit(self.sat_info())?;
        }
        let i = self.sats.choices;
        self.sats.choices += 1;
        self.sat_write(self.sats.base() + CHOICES_AT + i as u32 * CHOICE as u32, &entry(id, p))
    }
}

fn sum(b: &[u8; CHOICE]) -> [u8; 2] {
    (crc32(0, &b[..10]) as u16).to_le_bytes()
}

fn entry(id: u32, p: &Prefs) -> [u8; CHOICE] {
    let mut b = [0u8; CHOICE];
    b[..4].copy_from_slice(&id.to_le_bytes());
    b[4..10].copy_from_slice(&wire::prefs_encode(p));
    let s = sum(&b);
    b[10..].copy_from_slice(&s);
    b
}

/// The link's write of `SAT` or `SAT_INFO`: [`put`], once there is known to be room, so that a refusal leaves what there is. All
/// cleared and then more than there is room for: the list from before stays.
#[inline(never)]
pub(crate) fn write(app: &mut App, w: u8, idx: u16, rec: &[u8]) -> Result<(), (Status, &'static str)> {
    if w == what::SAT {
        let s = &app.store.sats;
        // (a place that the list being written has already: that list first)
        if !s.found || s.next && idx < SATS_MAX && s.nheld & 1 << idx != 0 {
            let was = s.ver;
            app.work(Work::SatKeep(true))?;
            crate::sats::follow(app);
            if app.store.sats.ver == was {
                return Err((Status::Invalid, FAULT));
            }
        }
        if !app.store.sat_fits(idx, rec) {
            app.store.sats.next &= !app.store.sats.whole;
            return Err((Status::Invalid, NO_ROOM));
        }
    }
    let r = app.work(Work::SatPut(w, idx, rec));
    crate::sats::follow(app);
    r
}

/// The link's write of `SAT` (LINK-63: replaced in its place, deleted with an empty record, all deleted with an empty record at
/// `ADD`) or `SAT_INFO` (LINK-64). Nothing is written when it is as kept.
#[inline(never)]
pub(crate) fn put(app: &mut App, w: u8, idx: u16, rec: &[u8]) -> Result<(), (Status, &'static str)> {
    let now = app.now;
    app.part |= app.cur().s == crate::Screen::Sats;
    let st = &mut app.store;
    if !st.sats.found {
        st.sat_find();
    }
    let no = |why| (Status::Invalid, why);
    st.sats.at = now;
    let pending = st.sats.next;
    let all = if pending { st.sats.nheld } else { st.sats.held };
    if w == what::SAT_INFO {
        if idx != 0 {
            return Err((Status::NotFound, ""));
        }
        let new = match <[u8; INFO_LEN]>::try_from(rec) {
            Ok(b) => Some(wire::Info::decode(&b).map_err(no)?.encode()),
            Err(_) if rec.is_empty() => None,
            Err(_) => return Err((Status::BadArg, "")),
        };
        if !pending {
            if new == st.sat_info() && !st.sats.short {
                return Ok(());
            }
            st.sat_begin(u32::MAX).map_err(no)?;
        }
        (st.sats.whole, st.sats.short) = (false, false);
        return st.sat_commit(new).map_err(no);
    }
    if rec.is_empty() && idx == ADD {
        return if all == 0 && !pending { Ok(()) } else { st.sat_begin(0).map_err(no) };
    }
    if idx >= SATS_MAX {
        return Err((Status::NotFound, ""));
    }
    let (k, there) = (idx as u8, all & 1 << idx != 0);
    if rec.is_empty() && !there {
        return Ok(());
    }
    let mut b = [0u8; REC_LEN];
    if !rec.is_empty() {
        if rec.len() != REC_LEN {
            return Err((Status::BadArg, ""));
        }
        let s = wire::decode(rec).map_err(no)?;
        if !pending && there && st.sat_rec(k, &mut b) && b == wire::encode(&s) {
            return Ok(());
        }
        b = wire::encode(&s);
    }
    // what was sent before it and answered: that stays whatever becomes of this one
    let sent = st.sats.next && !st.sats.whole;
    if !st.sats.next {
        st.sat_begin(!(1 << k)).map_err(no)?;
    }
    if rec.is_empty() {
        return Ok(());
    }
    let r = st.sat_append(k, &b);
    if r.is_err() {
        st.sats.next = sent;
    }
    r.map_err(no)
}

/// What is due: the list looked for, one being written finished (`now`: at once), a choice kept.
#[inline(never)]
pub(crate) fn keep(app: &mut App, now: bool) {
    let st = &mut app.store;
    if !st.sats.found {
        st.sat_find();
    }
    if st.sats.next && (now || st.sats.due(app.now)) {
        let _ = st.sat_commit(st.sat_info());
    }
    app.part = true;
    if !app.store.sats.next {
        if let Some((id, p, _)) = app.sat.choice.take() {
            let _ = app.store.sat_choose(id, &p);
        }
    }
}
