//! The store on the RT-880's SPI flash: the channels, zones and settings as Ferrite's own records (the bytes Console
//! reads and writes), in an RT-880 layout of its own.
//!
//! **Where:** the addresses are [`crate::flashmap`]'s, all in the regions the radio's SPI dump shows free: outside every stock, nicFW and fagci
//! area and far from the factory calibration at 0x000000 and 0x001000. Every erase and program goes through a guard
//! that stops anything outside the store's sectors.
//!
//! | Sector | What |
//! |---|---|
//! | 0x0D2000-0x0D4FFF | the channels' positions, the range presets, HF mode's memory (v0.90, more.rs) |
//! | 0x0D5000 | the waypoints ([`crate::wps`]), made on the first one marked |
//! | 0x0D8000 | meta: the header, the prototype's values, Ferrite's settings record (1 KB), zones 1-24, the slots, the DTMF memories (v0.66), the pager names (v0.90; 1 slot free after them) |
//! | 0x0D9000 | scratch: a sector's new copy while it is rewritten |
//! | 0x0DA000-0x0E9FFF | channels: 16 sectors of 63 slots, channels 1-1000 |
//! | 0x0EA000-0x0EDFFF | the APRS messages |
//! | 0x0EE000-0x0EFFFF | the satellites ([`crate::satstore`]), made on the first write there |
//! | 0x0FC000-0x0FDFFF | what APRS keeps ([`crate::keep`]): its settings, the contacts, the stations heard |
//! | 0x0FE000-0x0FFFFF | what the decoders heard that is longer than an event: long pages' texts, and ACARS |
//! | 0x0F0000-0x0F1FFF | the event log (v0.57) |
//! | 0x0F2000-0x0F3FFF | the slots' log (v0.49) |
//! | 0x0F4000-0x0FBFFF | not used since v0.106: the name fonts' part of the versions before it |
//!
//! **The slots' log:** what each slot is on changes with every tuning, and each save of it rewrote the meta sector (two
//! erases, and the radio standing still for them). Now it goes to the next free 128-byte record of two sectors, 32 in
//! each: one erase in 32 saves, the last good record always in the other sector meanwhile. The newest record whose sum
//! is right counts. The meta sector's own slots record is what an older version left, read when the log is empty.
//!
//! **The event log ([`crate::events`]):** 64-byte records in two sectors, 64 in each, written as the slots' log is: one
//! erase in 64 events, which drops the oldest 64. **The APRS messages ([`crate::msgs`])** the same, 128-byte records in four
//! sectors: 96 to 128 of them. What becomes of one later (read, delivered, deleted) is bits cleared in its state byte.
//!
//! **Slots:** 64 bytes; slot 0 of a sector is its header. A slot is its state (0xFF empty, 0xFE in use, 0x00
//! deleted), the record's length and the record; a channel's slot is fixed by its number. A record into an empty
//! slot is programmed in place. Any other change rewrites the sector through the scratch sector: the new copy
//! first, its marker (with the copy's sum) last; then the sector erased and copied back, its header last; then the
//! scratch marked done. A rewrite cut short (power lost) is finished at the next start. Deleting only clears the state
//! byte; the next rewrite of that sector drops the slot. The settings record is one run of bytes through its 16 slots:
//! only the first has a state (v0.48: a rewrite had blanked the others wherever they began with a 0).
//!
//! **Faults (v0.48):** every erase and program is read back and says whether it took. A sector is erased only once its
//! new copy is whole in the scratch sector; a copy back that fails stays pending, and nothing else is written until it
//! is done. A header that doesn't read is read again; the store is made new only on blank flash (or to finish a format
//! cut short), its header alone put back when its channels are there, and anything else is left alone, read only.
//!
//! **RAM:** each channel's zone, or that there is none (1000 bytes, so a list or a scan step finds its row without
//! reading the channels before it), and a count per zone. Everything else is read from the flash when it is needed.
use crate::events::Event;
use crate::labels::{word, Label};
use crate::model::DEMO;
use crate::flashmap::{self, owned};
use crate::wps::WPS;
use ferrite_app::chan::{Channel, FLAG_HIDDEN, FLAG_RX_ONLY, NO_ZONE};
use ferrite_app::data::{ZoneCfg, DTMF_MEMS};
use ferrite_app::pager::{PagerName, NAMES, NAME_MAX};
use ferrite_app::persist::{Persist, Sink, Source};
use ferrite_app::settings::Settings;
use ferrite_app::slot::DEFAULT_CFG;
use ferrite_core::decoders::CAPCODE_MAX;
use ferrite_ui::text::Buf;

mod more;
pub use more::{preset_load, preset_save, MORE_END, PLACES, PRESET_CAP, RANGES};

/// The SPI flash as the store uses it: a W25Q32-class part, 4 KB sectors, 256-byte pages; programming only clears
/// bits.
pub trait Flash {
    fn read(&self, addr: u32, buf: &mut [u8]);
    /// The 4 KB sector at `addr` (aligned) to 0xFF: [`FAULT`] unless it reads back so.
    fn erase(&mut self, addr: u32) -> Done;
    /// `data` programmed at `addr`, inside one 256-byte page: [`FAULT`] unless it reads back so.
    fn program(&mut self, addr: u32, data: &[u8]) -> Done;
    /// Whether this flash may be written at all. A read-only one (the radio's first builds) is never erased or
    /// programmed: the store reads what is there and refuses every change.
    fn writable(&self) -> bool {
        true
    }
}

/// A change made, or why not.
pub type Done = Result<(), &'static str>;
/// An erase or a program that didn't take, or a read that isn't the same twice.
pub const FAULT: &str = "the flash didn't take it";

pub use crate::flashmap::SECTOR;
pub const PAGE: u32 = 0x100;
pub const META: u32 = flashmap::STORE.at;
pub const SCRATCH: u32 = META + SECTOR;
pub const CHANS: u32 = SCRATCH + SECTOR;
pub const CH_SECTORS: u32 = 16;
/// The end of the store's sectors.
pub const STORE_END: u32 = flashmap::STORE.end();
const _: () = assert!(STORE_END == CHANS + CH_SECTORS * SECTOR);
pub const SLOT: usize = 64;
pub(crate) const SLOTS: usize = SECTOR as usize / SLOT;
const PER_SECTOR: u16 = SLOTS as u16 - 1;
/// Channel numbers 0-999 (shown 1-1000).
pub const CH_CAP: u16 = 1000;
/// 24: nicFW's groups A-X and ferrite-store's zone count (was 16; a user's codeplug has 18 groups).
pub const ZONE_CAP: usize = 24;

pub(crate) const EMPTY: u8 = 0xFF;
pub(crate) const USED: u8 = 0xFE;
pub(crate) const GONE: u8 = 0x00;

// The meta sector's slots: the prototype's values, the settings record (16 slots), the zones (16).
const M_VALS: usize = 1;
const M_SET: usize = 2;
const M_SET_SLOTS: usize = 16;
const M_ZONES: usize = M_SET + M_SET_SLOTS;
const _: () = assert!(M_ZONES + ZONE_CAP <= SLOTS, "the zones fit the meta sector");
/// The slots' state (the App's bytes: which slot is active, and each slot's frequency, mode, tones, channel ...).
const M_SLOTS: usize = M_ZONES + ZONE_CAP;
/// The DTMF memories (v0.66): slots that were empty before it, and that an older version keeps as they are.
const M_DTMF: usize = M_SLOTS + 1;
/// The pager names (v0.90, DEC-24), kept by an older version the same way: four to a slot, each its capcode in three bytes and
/// its name, 0-padded; blank bytes where there is none.
const M_PAGER: usize = M_DTMF + DTMF_MEMS as usize;
const PAGER_REC: usize = 3 + NAME_MAX;
const _: () = assert!(M_PAGER + NAMES as usize / 4 <= SLOTS && 2 + 4 * PAGER_REC <= SLOT, "the pager names fit the meta sector");

/// Layout 1's headers, and the scratch sector's marker.
const MAGIC_META: [u8; 8] = *b"RT880UI\x01";
const MAGIC_CH: [u8; 8] = *b"RT880CH\x01";
const MAGIC_SCR: [u8; 4] = *b"R8SC";
/// The scratch marker's done byte: 0xFF until the copy back is finished.
const DONE_AT: u32 = SCRATCH + 16;
/// The marker's sum of the copy (v0.48; 0xFFFFFFFF from before it: not checked).
const SUM_AT: usize = 20;
/// In the scratch sector while a new store is made: a start that finds it with no store header makes it again.
const MAGIC_FMT: [u8; 4] = *b"R8FM";

/// Why a change is refused on a read-only flash.
pub const READ_ONLY: &str = "read only: this build doesn't write the SPI flash";

/// A new zone's settings, as Ferrite's default.
pub const ZONE_CFG: ZoneCfg = ZoneCfg { scan_all: false, shown: true, by_distance: false, resume: 0, dwell: 255, pri: [None, None] };

/// A name's bytes up to its first 0.
pub fn trim(n: &[u8]) -> &[u8] {
    &n[..n.iter().position(|&c| c == 0).unwrap_or(n.len())]
}

// ---- Records: Ferrite's channel and zone records, field by field as its link session writes and reads them ----

/// Bytes into a buffer, from byte `from` of what is put (a window onto a longer record); `n` counts all of it.
pub struct Win<'a> {
    pub b: &'a mut [u8],
    pub from: usize,
    pub n: usize,
}

impl Sink for Win<'_> {
    fn put(&mut self, bytes: &[u8]) {
        for (k, &c) in bytes.iter().enumerate() {
            if let Some(i) = (self.n + k).checked_sub(self.from) {
                if let Some(d) = self.b.get_mut(i) {
                    *d = c;
                }
            }
        }
        self.n += bytes.len();
    }
}

/// Bytes out of a record.
pub struct Bytes<'a> {
    pub b: &'a [u8],
    pub n: usize,
}

impl Source for Bytes<'_> {
    fn take(&mut self, out: &mut [u8]) -> bool {
        match self.b.get(self.n..self.n + out.len()) {
            Some(s) => {
                out.copy_from_slice(s);
                self.n += out.len();
                true
            }
            None => false,
        }
    }
}

/// Bytes out of the flash, from `a` up to `end`.
struct FlashBytes<'a> {
    f: &'a dyn Flash,
    a: u32,
    end: u32,
}

impl Source for FlashBytes<'_> {
    fn take(&mut self, out: &mut [u8]) -> bool {
        if self.a + out.len() as u32 > self.end {
            return false;
        }
        self.f.read(self.a, out);
        self.a += out.len() as u32;
        true
    }
}

pub fn channel_save(c: &Channel, s: &mut dyn Sink) {
    c.num.save(s);
    c.zone.save(s);
    c.rx.save(s);
    s.put(&c.name);
    c.cfg.save(s);
    c.flags.save(s);
    c.tones.save(s);
}

/// A channel record read (`idx` its number), or None when it is cut short or too long. The name is 0-filled after
/// its end.
pub fn channel_load(idx: u16, rec: &[u8]) -> Option<Channel> {
    let mut c = Channel { num: idx, zone: NO_ZONE, rx: 0, name: [0; 16], cfg: DEFAULT_CFG, flags: 0, tones: 0 };
    let mut r = Bytes { b: rec, n: 0 };
    let mut num = 0u16;
    num.load(&mut r);
    c.zone.load(&mut r);
    c.rx.load(&mut r);
    if !r.take(&mut c.name) {
        return None;
    }
    c.cfg.load(&mut r);
    c.flags.load(&mut r);
    if r.n < rec.len() {
        c.tones.load(&mut r);
    }
    if r.n != rec.len() {
        return None;
    }
    let n = trim(&c.name).len();
    c.name[n..].fill(0);
    Some(c)
}

pub fn zone_save(name: &[u8], c: &ZoneCfg, s: &mut dyn Sink) {
    let mut n = [0u8; 16];
    n[..name.len().min(16)].copy_from_slice(&name[..name.len().min(16)]);
    s.put(&n);
    for v in [c.scan_all, c.shown, c.by_distance] {
        v.save(s);
    }
    c.resume.save(s);
    c.dwell.save(s);
    0u8.save(s); // reserved (was smart scan)
    c.pri.save(s);
}

/// A zone record read: its name and settings, or None when it is cut short.
pub fn zone_load(rec: &[u8]) -> Option<([u8; 16], ZoneCfg)> {
    let mut r = Bytes { b: rec, n: 0 };
    let mut name = [0u8; 16];
    if !r.take(&mut name) {
        return None;
    }
    let mut c = ZONE_CFG;
    for v in [&mut c.scan_all, &mut c.shown, &mut c.by_distance] {
        v.load(&mut r);
    }
    c.resume.load(&mut r);
    c.dwell.load(&mut r);
    0u8.load(&mut r); // reserved
    c.pri.load(&mut r);
    Some((name, c))
}

/// A record in a slot: the state, its length, the record.
fn slot_of(save: &dyn Fn(&mut dyn Sink)) -> Option<[u8; SLOT]> {
    let mut b = [0xFF; SLOT];
    let mut w = Win { b: &mut b[2..], from: 0, n: 0 };
    save(&mut w);
    let n = w.n;
    if n > SLOT - 2 {
        return None;
    }
    (b[0], b[1]) = (USED, n as u8);
    Some(b)
}

/// A record's zone as `Store::zone` holds it.
fn zone_mark(z: u16) -> u8 {
    if (z as usize) < ZONE_CAP { z as u8 } else { LOOSE }
}

/// The settings area's slot `k`: the state, the record's length (u16), Ferrite's settings record (the radio's own
/// copy: the PIN included).
fn settings_slot(s: &Settings, k: usize) -> [u8; SLOT] {
    let len = {
        let mut w = Win { b: &mut [], from: 0, n: 0 };
        s.save(&mut w);
        w.n
    };
    let mut b = [0xFF; SLOT];
    let mut w = Win { b: &mut b, from: k * SLOT, n: 0 };
    w.put(&[USED]);
    w.put(&(len as u16).to_le_bytes());
    s.save(&mut w);
    b
}

/// The last byte of the values' slot, 0xFF in every record from v0.72 or before and 1 in v0.73's: Console could write a few
/// settings while the radio didn't use them, so what an older record holds of those was seen working by nobody, and doesn't
/// count.
const SEEN: u8 = 5;

fn vals_slot(vals: &[u8]) -> [u8; SLOT] {
    let mut b = [0xFF; SLOT];
    let n = vals.len().min(SLOT - 2);
    (b[0], b[1]) = (USED, n as u8);
    b[2..2 + n].copy_from_slice(&vals[..n]);
    b
}

// ---- The flash, guarded, and the sector rewrite ----

/// Every erase and program inside the store's own sectors, a program inside one page; anything else stops here.
pub(crate) struct Guard<'a>(&'a mut dyn Flash);

/// The slots' log.
pub const LOG: u32 = flashmap::SLOTS_LOG.at;
pub const LOG_END: u32 = flashmap::SLOTS_LOG.end();
const _: () = assert!(LOG_END == LOG + 2 * SECTOR);
const LOG_REC: u32 = 128;
const LOG_N: u32 = 2 * SECTOR / LOG_REC;
const LOG_PER: u32 = SECTOR / LOG_REC;
const LOG_MAGIC: [u8; 2] = *b"SL";

/// The event log.
pub const EV: u32 = flashmap::EVENTS.at;
pub const EV_END: u32 = flashmap::EVENTS.end();
const EV_REC: usize = 64;
const EV_TEXT: usize = 24;
const _: () = assert!(EV_TEXT + crate::events::TEXT <= EV_REC - 4 && EV_END == LOG);

/// The APRS messages' log.
pub const MS: u32 = flashmap::MESSAGES.at;
pub const MS_END: u32 = flashmap::MESSAGES.end();
pub const MS_REC: usize = 128;

/// What the decoders hear that is longer than an event (docs/DECODERS.md): long pages' texts, and ACARS.
pub const DC: u32 = flashmap::DECODED.at;
pub const DC_END: u32 = flashmap::DECODED.end();
pub const DC_REC: usize = 256;
const _: () = assert!(KEEP_END == DC); // (the reset takes the two as one)

/// The logs of records, [`Store::log_add`]'s `k`: where, a record's length, how many, and what they are marked with. A
/// record: the state, the text's length, the mark, its number, ..., the sum of all before it (from the length on).
struct Ring {
    base: u32,
    rec: usize,
    n: u32,
    magic: [u8; 2],
}
pub const EVENTS: usize = 0;
pub const MESSAGES: usize = 1;
pub const DECODED: usize = 2;
static RINGS: [Ring; 3] = [
    Ring { base: EV, rec: EV_REC, n: (EV_END - EV) / EV_REC as u32, magic: *b"EV" },
    Ring { base: MS, rec: MS_REC, n: (MS_END - MS) / MS_REC as u32, magic: *b"MS" },
    Ring { base: DC, rec: DC_REC, n: (DC_END - DC) / DC_REC as u32, magic: *b"DC" },
];

impl Ring {
    fn at(&self, i: u32) -> u32 {
        self.base + i * self.rec as u32
    }

    /// The first record of a sector.
    fn first(&self, i: u32) -> bool {
        self.at(i) % SECTOR == 0
    }

    fn sum(&self, b: &[u8]) -> [u8; 4] {
        fnv(0x811C_9DC5, &b[1..self.rec - 4]).to_le_bytes()
    }

    /// Record `i` read: whether it is one (a deleted one too).
    fn read(&self, f: &dyn Flash, i: u32, b: &mut [u8]) -> bool {
        f.read(self.at(i), &mut b[..self.rec]);
        b[0] != EMPTY && b[2..4] == self.magic && self.sum(b) == b[self.rec - 4..self.rec]
    }
}

/// What APRS keeps ([`crate::keep`]): two sectors.
pub const KEEP: u32 = flashmap::APRS.at;
const KEEP_END: u32 = flashmap::APRS.end();

/// A record of the decoders' log: [8] what it is, and a page's text at [DC_TEXT] (ACARS's: acars.rs).
pub const PAGE_KIND: u8 = 1;
const DC_TEXT: usize = 12;
/// DEC-4.5: a page's most characters.
pub const PAGE_MAX: usize = ferrite_core::decoders::PAGE_TEXT;
/// As much of it as goes over the link in one record (LINK-42).
pub const PART: usize = 192;
const _: () = assert!(DC_TEXT + PAGE_MAX <= DC_REC - 4);

/// How many numbers record `b` of log `k` takes: a page of two parts two, the later one has its own over the link.
fn numbers(k: usize, b: &[u8]) -> u32 {
    1 + (k == EVENTS && le32(b, EV_PAGE) & PARTS != 0) as u32
}

/// An event as it is on the flash. A page's (DEC-4) has its capcode, function and speed with it, and is unread until it is
/// opened; a text longer than an event's is in the decoders' log, its start here.
#[derive(Clone, Copy)]
pub struct Logged {
    pub e: Event,
    /// Which record it is, and its state byte.
    pub i: u32,
    b0: u8,
    /// The capcode (21 bits), the function (2), the speed (2: [`BAUDS`]), [`PARTS`], [`LONG`].
    page: u32,
    /// The number of its text in the decoders' log, the low half.
    text_at: u16,
}

/// POCSAG's speeds, in Ferrite's order.
pub use ferrite_core::pagerrx::BAUDS;
const LONG: u32 = 1 << 31;
/// Over [`PART`] characters.
const PARTS: u32 = 1 << 30;
/// The state byte's bit that goes when a page is opened.
const UNREAD: u8 = 2;
/// Where they are in an event's record.
const EV_AT: usize = 10;
const EV_PAGE: usize = 56;

impl core::ops::Deref for Logged {
    type Target = Event;
    fn deref(&self) -> &Event {
        &self.e
    }
}

impl Logged {
    pub fn capcode(&self) -> u32 {
        self.page & 0x1F_FFFF
    }
    pub fn function(&self) -> u8 {
        (self.page >> 21) as u8 & 3
    }
    pub fn baud(&self) -> u16 {
        BAUDS[((self.page >> 23) as usize & 3) % BAUDS.len()]
    }
    /// Its text is longer than `text`.
    pub fn long(&self) -> bool {
        self.page & LONG != 0
    }
    /// It is two records over the link.
    pub fn parts(&self) -> bool {
        self.page & PARTS != 0
    }
    pub fn unread(&self) -> bool {
        self.src == ferrite_app::data::Src::Pocsag as u8 && self.b0 & UNREAD != 0
    }
}

/// An event's record: the source, the slot, the frequency, the time of day, the time since that start, the text.
fn ev_rec(e: &Event) -> [u8; EV_REC] {
    let mut b = [0u8; EV_REC];
    let t = e.text.as_bytes();
    b[1] = t.len() as u8;
    (b[8], b[9]) = (e.src, e.slot);
    b[12..16].copy_from_slice(&e.freq.to_le_bytes());
    b[16..20].copy_from_slice(&e.utc.to_le_bytes());
    b[20..24].copy_from_slice(&e.at.to_le_bytes());
    b[EV_TEXT..EV_TEXT + t.len()].copy_from_slice(t);
    b
}

fn ev_of(i: u32, b: &[u8; EV_REC]) -> Logged {
    let n = (b[1] as usize).min(crate::events::TEXT);
    let e = Event { seq: le32(b, 4), src: b[8], slot: b[9], freq: le32(b, 12), utc: le32(b, 16), at: le32(b, 20), text: Buf::from(&b[EV_TEXT..EV_TEXT + n]) };
    Logged { e, i, b0: b[0], page: le32(b, EV_PAGE), text_at: u16::from_le_bytes([b[EV_AT], b[EV_AT + 1]]) }
}

pub(crate) fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// A slots record: the state, the data's length, the magic, the number that counts up, the data, the sum of all before
/// it (from the length on).
fn log_rec(seq: u32, d: &[u8]) -> [u8; LOG_REC as usize] {
    let mut b = [0u8; LOG_REC as usize];
    let n = d.len().min(LOG_REC as usize - 12);
    (b[0], b[1]) = (USED, n as u8);
    b[2..4].copy_from_slice(&LOG_MAGIC);
    b[4..8].copy_from_slice(&seq.to_le_bytes());
    b[8..8 + n].copy_from_slice(&d[..n]);
    let sum = fnv(0x811C_9DC5, &b[1..124]);
    b[124..].copy_from_slice(&sum.to_le_bytes());
    b
}

impl Flash for Guard<'_> {
    fn read(&self, a: u32, b: &mut [u8]) {
        self.0.read(a, b)
    }

    fn erase(&mut self, a: u32) -> Done {
        assert!(a % SECTOR == 0 && owned(a, SECTOR), "store: erase outside its sectors");
        self.0.erase(a)
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        let n = d.len().max(1) as u32;
        assert!(owned(a, n) && a / PAGE == (a + n - 1) / PAGE, "store: program outside its sectors");
        self.0.program(a, d)
    }
}

pub(crate) fn blank(b: &[u8]) -> bool {
    b.iter().all(|&x| x == 0xFF)
}

/// A slot read until two readings agree: one wrong bit on the bus isn't copied into the store.
fn sure(f: &dyn Flash, a: u32) -> Result<[u8; SLOT], &'static str> {
    let (mut b, mut again) = ([0u8; SLOT], [0u8; SLOT]);
    f.read(a, &mut b);
    for _ in 0..4 {
        f.read(a, &mut again);
        if b == again {
            return Ok(b);
        }
        b = again;
    }
    Err(FAULT)
}

/// `want` at a, one of the heads: a few tries, since what follows a wrong answer is drastic.
fn head_is(f: &dyn Flash, a: u32, want: &[u8]) -> bool {
    let mut h = [0u8; 8];
    (0..5).any(|_| {
        f.read(a, &mut h[..want.len()]);
        h[..want.len()] == *want
    })
}

/// The whole store reads blank, twice (but for `format`'s mark, perhaps half written).
fn all_blank(f: &dyn Flash) -> bool {
    let mut b = [0u8; SLOT];
    (0..2).all(|_| {
        (META..STORE_END).step_by(SLOT).filter(|&a| a != SCRATCH).all(|a| {
            f.read(a, &mut b);
            blank(&b)
        })
    })
}

/// A record into its empty slot: the state byte last, so one cut short isn't taken for a record.
pub(crate) fn place(f: &mut Guard, a: u32, want: &[u8]) -> Done {
    f.program(a + 1, &want[1..])?;
    f.program(a, &want[..1])
}

/// Sector `target` rewritten through the scratch sector (see the top). `edit` gets each slot (1-63) as it is
/// (a deleted one already empty) and leaves it as it should be; slot 0 becomes `head`.
pub(crate) fn rewrite(f: &mut Guard, target: u32, head: &[u8; 8], edit: &mut dyn FnMut(usize, &mut [u8; SLOT])) -> Done {
    f.erase(SCRATCH)?;
    let mut sum = 0x811C_9DC5u32;
    for i in 1..SLOTS {
        let mut b = sure(&*f.0, target + (i * SLOT) as u32)?;
        // the settings' later slots have no state byte, nor have the sectors before the store's (more.rs)
        let run = target < META || target == META && (M_SET + 1..M_ZONES).contains(&i);
        if b[0] != USED && !run {
            b = [EMPTY; SLOT];
        }
        edit(i, &mut b);
        if !blank(&b) {
            f.program(SCRATCH + (i * SLOT) as u32, &b)?;
        }
        sum = fnv(sum, &b);
    }
    let mut m = [0xFFu8; SUM_AT + 4];
    m[..4].copy_from_slice(&MAGIC_SCR);
    m[4..8].copy_from_slice(&target.to_le_bytes());
    m[8..16].copy_from_slice(head);
    m[SUM_AT..].copy_from_slice(&(sum & 0x7FFF_FFFF).to_le_bytes());
    f.program(SCRATCH, &m)?;
    copy_back(f, target, head)
}

/// The sector from its whole copy in the scratch, a few tries. Failed: the marker stays, and `settle` tries again
/// before anything else is written.
fn copy_back(f: &mut Guard, target: u32, head: &[u8; 8]) -> Done {
    let mut once = || {
        f.erase(target)?;
        for i in 1..SLOTS {
            let b = sure(&*f.0, SCRATCH + (i * SLOT) as u32)?;
            if !blank(&b) {
                f.program(target + (i * SLOT) as u32, &b)?;
            }
        }
        f.program(target, head)
    };
    let mut r = once();
    for _ in 0..2 {
        if r.is_err() {
            r = once();
        }
    }
    r?;
    f.program(DONE_AT, &[0])
}

/// A rewrite cut short finished from the scratch copy. True when one was.
fn settle(f: &mut Guard) -> Result<bool, &'static str> {
    let m = sure(&*f.0, SCRATCH)?;
    if m[..4] != MAGIC_SCR || m[16] != 0xFF {
        return Ok(false);
    }
    let target = u32::from_le_bytes([m[4], m[5], m[6], m[7]]);
    let head = match target {
        _ if target % SECTOR != 0 => None,
        META => Some(MAGIC_META),
        CHANS..STORE_END => Some(MAGIC_CH),
        WPS => Some(crate::wps::HEAD),
        _ => more::head_of(target),
    };
    let Some(head) = head.filter(|h| m[8..16] == *h) else {
        return Ok(false); // the marker itself cut short: the sector hasn't been touched yet
    };
    let want = u32::from_le_bytes([m[SUM_AT], m[SUM_AT + 1], m[SUM_AT + 2], m[SUM_AT + 3]]);
    let mut sum = 0x811C_9DC5u32;
    for i in 1..SLOTS {
        sum = fnv(sum, &sure(&*f.0, SCRATCH + (i * SLOT) as u32)?);
    }
    // a sum that doesn't match: the marker was cut short, or the copy has gone bad. With the sector's own head there it
    // is still whole; without, the copy is all there is
    if want != u32::MAX && want != sum & 0x7FFF_FFFF && head_is(&*f.0, target, &head) {
        return Ok(false);
    }
    copy_back(f, target, &head)?;
    Ok(true)
}

fn ch_sector(num: u16) -> u32 {
    CHANS + (num / PER_SECTOR) as u32 * SECTOR
}

fn ch_index(num: u16) -> usize {
    1 + (num % PER_SECTOR) as usize
}

fn ch_addr(num: u16) -> u32 {
    ch_sector(num) + (ch_index(num) * SLOT) as u32
}

fn meta_addr(i: usize) -> u32 {
    META + (i * SLOT) as u32
}

/// FNV-1a, for the lists' versions at a start.
pub(crate) fn fnv(h: u32, b: &[u8]) -> u32 {
    b.iter().fold(h, |h, &c| (h ^ c as u32).wrapping_mul(0x0100_0193))
}

/// `DEMO`'s channels as the image has them: the frequency, the name, the tone, the offset in 100 kHz and the mode.
#[derive(Clone, Copy)]
struct Demo([u8; 4], Label, [u8; 2], i8, u8);

const fn demo_len() -> usize {
    let (mut n, mut z) = (0, 0);
    while z < DEMO.len() {
        n += DEMO[z].chans.len();
        z += 1;
    }
    n
}

/// Its zones: the name, and how many of the channels that follow are its.
static DEMO_ZONES: [(Label, u8); DEMO.len()] = {
    let (mut o, mut z) = ([(word(""), 0); DEMO.len()], 0);
    while z < DEMO.len() {
        o[z] = (word(DEMO[z].name), DEMO[z].chans.len() as u8);
        z += 1;
    }
    o
};
static DEMO_CHANS: [Demo; demo_len()] = {
    let (mut o, mut n, mut z) = ([Demo([0; 4], word(""), [0; 2], 0, 0); demo_len()], 0, 0);
    while z < DEMO.len() {
        let mut k = 0;
        while k < DEMO[z].chans.len() {
            let c = &DEMO[z].chans[k];
            let off = c.offset / 10_000;
            assert!(off * 10_000 == c.offset && off as i8 as i32 == off && c.name.len() <= 16);
            o[n] = Demo(c.f.to_le_bytes(), word(c.name), c.tone.to_le_bytes(), off as i8, c.mode);
            n += 1;
            k += 1;
        }
        z += 1;
    }
    o
};

/// The store made new, with the demo channels and zones, on blank flash (or over a format cut short).
fn format(g: &mut Guard) -> Done {
    // its mark first, and never erased here: without it a cut would leave the channels a reset is to take away
    g.program(SCRATCH, &MAGIC_FMT)?;
    g.erase(META)?;
    for k in 0..CH_SECTORS {
        g.erase(CHANS + k * SECTOR)?;
    }
    let (mut num, mut chans) = (0u16, DEMO_CHANS.iter());
    for (z, &(zone, n)) in DEMO_ZONES.iter().enumerate() {
        if let Some(b) = slot_of(&|s| zone_save(zone.get().as_bytes(), &ZONE_CFG, s)) {
            g.program(meta_addr(M_ZONES + z), &b)?;
        }
        for &Demo(f, label, tone, offset, mode) in chans.by_ref().take(n as usize) {
            let mut cfg = DEFAULT_CFG;
            cfg.mode = mode;
            cfg.narrow = mode == 1 || mode == 7;
            cfg.tx_tone = u16::from_le_bytes(tone);
            cfg.offset = offset as i32 * 10_000;
            let mut name = [0u8; 16];
            name.iter_mut().zip(label.get().bytes()).for_each(|(a, b)| *a = b);
            // examples, and somebody's real frequencies: receive only until the owner says otherwise (the channel's editor)
            let c = Channel { num, zone: z as u16, rx: u32::from_le_bytes(f), name, cfg, flags: FLAG_RX_ONLY, tones: 0 };
            if let Some(b) = slot_of(&|s| channel_save(&c, s)) {
                g.program(ch_addr(num), &b)?;
            }
            num += 1;
        }
    }
    for k in 0..M_SET_SLOTS {
        let b = settings_slot(&Settings::DEFAULT, k);
        if !blank(&b) {
            g.program(meta_addr(M_SET + k), &b)?;
        }
    }
    for k in 0..CH_SECTORS {
        g.program(CHANS + k * SECTOR, &MAGIC_CH)?;
    }
    g.program(META, &MAGIC_META)?; // last: a format cut short is done again
    g.program(SCRATCH, &[0; 4]) // and its mark goes: with it left, a header that stops reading would mean "make it new"
}

/// How the store came up.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mounted {
    /// Layout 1 found.
    Found,
    /// None there: the layout made, with the demo channels and zones.
    Made,
    /// Found, after finishing a rewrite cut short.
    Recovered,
    /// None there, and the flash is read only: nothing made, the store empty.
    Blank,
    /// Its header was lost and its channels are there: the header put back.
    Rebuilt,
    /// Something that isn't this store: left as it is, the store empty and read only.
    Foreign,
    /// The flash doesn't take what is written.
    Failed,
}

/// `Store::zone`'s marks: no channel at that number; a channel in no zone (or one that can't be).
const NONE: u8 = 0xFF;
const LOOSE: u8 = 0xFE;

/// Where the slots' log is: the newest record, and what the next save makes.
#[derive(Clone, Copy)]
struct Log {
    newest: Option<u32>,
    next: u32,
    seq: u32,
    /// Its sectors are the store's to write (blank, or holding its records).
    ours: bool,
}

/// Where a log of records is.
#[derive(Clone, Copy)]
struct EvLog {
    /// The newest record's place, where the next goes, and its number; how many are held.
    newest: Option<u32>,
    next: u32,
    seq: u32,
    held: u16,
    /// Its sectors are the store's to write (blank, or holding its records).
    ours: bool,
    /// The first number of this start: from it on, the records' times since the start are this start's.
    start: u32,
}

const EV_NONE: EvLog = EvLog { newest: None, next: 0, seq: 0, held: 0, ours: false, start: 0 };

pub struct Store {
    f: Option<&'static mut dyn Flash>,
    /// Each channel's zone by number, LOOSE, or NONE.
    pub(crate) zone: [u8; CH_CAP as usize],
    log: Log,
    logs: [EvLog; RINGS.len()],
    n: u16,
    nz: u16,
    per_zone: [u16; ZONE_CAP],
    /// LINK-71: the channels', zones' and range presets' versions: from the contents at a start, then +1 a change.
    ver: [u32; 3],
    more: more::More,
    /// Nothing is written: what is there isn't this store, or the flash failed at the start.
    locked: bool,
    /// Some channel is hidden from the lists (or was, since the start).
    pub(crate) hides: bool,
    pub(crate) sats: crate::satstore::Area,
    /// There is a GPS receiver: the link gives the waypoints out.
    pub(crate) wps: bool,
}

impl Default for Store {
    fn default() -> Self {
        Store::new()
    }
}

impl Store {
    /// No flash yet: empty until [`Store::mount`].
    pub const fn new() -> Store {
        Store { f: None, zone: [NONE; CH_CAP as usize], log: Log { newest: None, next: 0, seq: 0, ours: false }, logs: [EV_NONE; RINGS.len()], n: 0, nz: 0, per_zone: [0; ZONE_CAP], ver: [0; 3], more: more::More::NONE, locked: false, hides: false, sats: crate::satstore::Area::new(), wps: false }
    }

    /// The flash attached: a rewrite cut short finished, layout 1 found (or made, with the demo channels and zones,
    /// when the store's sectors hold none), and the RAM index built.
    pub fn mount(&mut self, f: &'static mut dyn Flash) -> Mounted {
        let writable = f.writable();
        let settled = if writable { settle(&mut Guard(&mut *f)) } else { Ok(false) };
        let mut g = Guard(&mut *f);
        let how = if head_is(&*g.0, META, &MAGIC_META) {
            if writable && head_is(&*g.0, SCRATCH, &MAGIC_FMT) {
                let _ = g.program(SCRATCH, &[0; 4]); // power went between a format's last two steps
            }
            match settled {
                Ok(true) => Mounted::Recovered,
                // (a copy back that failed is tried again before the next change)
                _ => Mounted::Found,
            }
        } else if !writable {
            Mounted::Blank
        } else if settled.is_err() {
            Mounted::Failed
        } else if head_is(&*g.0, SCRATCH, &MAGIC_FMT) || all_blank(&*g.0) {
            match format(&mut g) {
                Ok(()) => Mounted::Made,
                Err(_) => Mounted::Failed,
            }
        } else if (0..CH_SECTORS).any(|k| head_is(&*g.0, CHANS + k * SECTOR, &MAGIC_CH)) {
            match rewrite(&mut g, META, &MAGIC_META, &mut |_, _| {}) {
                Ok(()) => Mounted::Rebuilt,
                Err(_) => Mounted::Failed,
            }
        } else {
            Mounted::Foreign
        };
        self.f = Some(f);
        self.locked = matches!(how, Mounted::Foreign | Mounted::Failed);
        if !matches!(how, Mounted::Blank | Mounted::Foreign) {
            self.index();
        }
        self.log = self.log_find();
        for k in 0..RINGS.len() {
            self.logs[k] = self.ring_find(k);
        }
        how
    }

    /// Whether changes can be stored (a flash attached, and writable).
    pub fn writable(&self) -> bool {
        !self.locked && self.f.as_deref().is_some_and(|f| f.writable())
    }

    /// The flash to change: writable, and no rewrite left unfinished.
    pub(crate) fn open(&mut self) -> Result<Guard<'_>, &'static str> {
        if !self.writable() {
            return Err(READ_ONLY);
        }
        let mut g = Guard(self.f.as_deref_mut().ok_or("no flash")?);
        settle(&mut g)?;
        Ok(g)
    }

    /// Raw bytes of the SPI flash at `addr` (for backups: `DATA_READ`). False without a flash.
    pub fn read_raw(&self, addr: u32, buf: &mut [u8]) -> bool {
        match self.f.as_deref() {
            Some(f) => {
                f.read(addr, buf);
                true
            }
            None => false,
        }
    }

    /// APRS's sectors ([`crate::keep`]): one erased, or written.
    pub(crate) fn keep_erase(&mut self, a: u32) -> Done {
        assert!(a >= KEEP);
        self.open()?.erase(a)
    }

    pub(crate) fn keep_program(&mut self, a: u32, d: &[u8]) -> Done {
        assert!(a >= KEEP);
        self.open()?.program(a, d)
    }

    /// The name fonts' area ([`crate::fonts`]) written: the sector at `a` erased, or `d` programmed there. The one
    /// write that isn't the store's; anywhere else is refused, here and in the radio's driver.
    pub(crate) fn fonts_write(&mut self, a: u32, d: Option<&[u8]>) -> Done {
        let n = d.map_or(SECTOR, |d| d.len() as u32);
        let f = self.f.as_deref_mut().filter(|f| f.writable()).ok_or(READ_ONLY)?;
        if crate::fonts::ours(a, n) {
            crate::fonts::changing();
        } else if crate::overlay::ours(a, n) {
            crate::overlay::changing();
        } else if !crate::bootpic::ours(a, n) {
            return Err(READ_ONLY);
        }
        match d {
            Some(d) => f.program(a, d),
            None => f.erase(a),
        }
    }

    /// The flash back (to attach it to another store: a restart in the tests).
    pub fn unmount(&mut self) -> Option<&'static mut dyn Flash> {
        let f = self.f.take();
        *self = Store::new();
        f
    }

    /// The RAM index from the flash: the slots in use, the zones, the counts, and the versions.
    fn index(&mut self) {
        let (f, zone, per_zone) = (self.f.as_deref(), &mut self.zone, &mut self.per_zone);
        zone.fill(NONE);
        (*per_zone, self.n, self.nz) = ([0; ZONE_CAP], 0, 0);
        let Some(f) = f else { return };
        let mut b = [0u8; SLOT];
        let mut hz = 0x811C_9DC5u32;
        for z in 0..ZONE_CAP {
            f.read(meta_addr(M_ZONES + z), &mut b);
            if b[0] != USED {
                break;
            }
            self.nz = z as u16 + 1;
            hz = fnv(hz, &b);
        }
        let (mut hc, mut hides) = (0x811C_9DC5u32, false);
        for num in 0..CH_CAP {
            f.read(ch_addr(num), &mut b);
            if b[0] != USED {
                continue;
            }
            self.n += 1;
            let z = zone_mark(u16::from_le_bytes([b[4], b[5]]));
            zone[num as usize] = z;
            if let Some(k) = per_zone.get_mut(z as usize) {
                *k += 1;
            }
            hc = fnv(hc, &b);
            hides |= channel_load(num, &b[2..]).is_some_and(|c| c.flags & FLAG_HIDDEN != 0);
        }
        self.hides = hides;
        self.ver = [hc | 1, hz | 1, 0];
    }

    // ---- Channels ----

    pub fn count(&self) -> u16 {
        self.n
    }

    pub fn has(&self, num: u16) -> bool {
        self.zone.get(num as usize).is_some_and(|&z| z != NONE)
    }

    pub fn get(&self, num: u16) -> Option<Channel> {
        if !self.has(num) {
            return None;
        }
        let mut b = [0u8; SLOT];
        self.f.as_deref()?.read(ch_addr(num), &mut b);
        if b[0] != USED {
            return None;
        }
        channel_load(num, b.get(2..2 + b[1] as usize)?)
    }

    /// What channel `num`'s record is, whatever its number (its first word).
    pub(crate) fn sum(&self, num: u16) -> u32 {
        let mut b = [0u8; SLOT];
        if let Some(f) = self.f.as_deref() {
            f.read(ch_addr(num), &mut b);
        }
        fnv(0x811C_9DC5, &b[4..])
    }

    /// The channel numbers in use, in order.
    pub fn nums(&self) -> impl Iterator<Item = u16> + '_ {
        (0..CH_CAP).filter(move |&n| self.has(n))
    }

    /// The numbers of zone `z`'s channels (or all of them, past the last zone), in order: from RAM.
    pub fn zone_nums(&self, z: u16) -> impl Iterator<Item = u16> + '_ {
        let all = z >= self.nz;
        self.nums().filter(move |&n| all || self.zone[n as usize] as u16 == z)
    }

    /// Zone `z`'s channel `k` (from 0): the one record read.
    pub fn nth(&self, z: u16, k: usize) -> Option<Channel> {
        self.zone_nums(z).nth(k).and_then(|n| self.get(n))
    }

    /// Where channel `num` is in zone `z`.
    pub fn place_of(&self, z: u16, num: u16) -> Option<usize> {
        self.zone_nums(z).position(|n| n == num)
    }

    /// The channels of zone `z` (or all of them, past the last zone), in number order, each read.
    pub fn in_zone(&self, z: u16) -> impl Iterator<Item = Channel> + '_ {
        self.zone_nums(z).filter_map(move |n| self.get(n))
    }

    pub fn zone_len(&self, z: u16) -> usize {
        if z >= self.nz {
            self.n as usize
        } else {
            self.per_zone[z as usize] as usize
        }
    }

    /// A channel stored at its number, replacing what was there.
    pub fn put(&mut self, c: Channel) -> Result<(), &'static str> {
        if c.num >= CH_CAP {
            return Err("number: the RT-880 holds channels 1 to 1000");
        }
        let Some(want) = slot_of(&|s| channel_save(&c, s)) else { return Err("record too long") };
        if !self.has(c.num) {
            self.forget_position(c.num)?; // one that a power cut left of a deleted channel
        }
        let mut g = self.open()?;
        let a = ch_addr(c.num);
        let cur = sure(&*g.0, a)?;
        if cur == want {
            return Ok(());
        }
        if blank(&cur) {
            place(&mut g, a, &want[..2 + want[1] as usize])?;
        } else {
            let k = ch_index(c.num);
            rewrite(&mut g, ch_sector(c.num), &MAGIC_CH, &mut |i, b| {
                if i == k {
                    *b = want;
                }
            })?;
        }
        let was = core::mem::replace(&mut self.zone[c.num as usize], zone_mark(c.zone));
        if was == NONE {
            self.n += 1;
        } else {
            self.uncount(was);
        }
        if let Some(k) = self.per_zone.get_mut(c.zone as usize) {
            *k += 1;
        }
        self.ver[0] = self.ver[0].wrapping_add(1);
        self.hides |= c.flags & FLAG_HIDDEN != 0;
        Ok(())
    }

    fn uncount(&mut self, zone: u8) {
        if let Some(k) = self.per_zone.get_mut(zone as usize) {
            *k = k.saturating_sub(1);
        }
    }

    /// A channel deleted: its state byte cleared (no erase). None there: nothing to do.
    pub fn delete(&mut self, num: u16) -> Done {
        if !self.has(num) {
            return Ok(());
        }
        self.open()?.program(ch_addr(num), &[GONE])?;
        let z = core::mem::replace(&mut self.zone[num as usize], NONE);
        self.n -= 1;
        self.uncount(z);
        self.ver[0] = self.ver[0].wrapping_add(1);
        self.forget_position(num)
    }

    // ---- Zones ----

    pub fn zones(&self) -> u16 {
        self.nz
    }

    fn zone_rec(&self, z: u16) -> Option<([u8; 16], ZoneCfg)> {
        if z >= self.nz {
            return None;
        }
        let mut b = [0u8; SLOT];
        self.f.as_deref()?.read(meta_addr(M_ZONES + z as usize), &mut b);
        if b[0] != USED {
            return None;
        }
        zone_load(b.get(2..2 + b[1] as usize)?)
    }

    /// Zone `z`'s name, 0-padded.
    pub fn zone_name(&self, z: u16) -> [u8; 16] {
        self.zone_rec(z).map_or([0; 16], |r| r.0)
    }

    pub fn zone_cfg(&self, z: u16) -> ZoneCfg {
        self.zone_rec(z).map_or(ZONE_CFG, |r| r.1)
    }

    /// Slot `i` of the meta sector made `want`. False: it was that already.
    fn put_meta(&mut self, i: usize, want: &[u8; SLOT]) -> Result<bool, &'static str> {
        let mut g = self.open()?;
        let cur = sure(&*g.0, meta_addr(i))?;
        if cur == *want {
            return Ok(false);
        }
        if blank(&cur) {
            place(&mut g, meta_addr(i), want)?;
        } else {
            rewrite(&mut g, META, &MAGIC_META, &mut |k, b| {
                if k == i {
                    *b = *want;
                }
            })?;
        }
        Ok(true)
    }

    // ---- The DTMF memories ----

    /// DTMF memory `i` (DTMF-12): its symbols as text and its name; None: empty.
    pub fn dtmf(&self, i: u8) -> Option<(Buf<16>, Buf<10>)> {
        if i >= DTMF_MEMS {
            return None;
        }
        let mut b = [0u8; SLOT];
        self.f.as_deref()?.read(meta_addr(M_DTMF + i as usize), &mut b);
        if b[0] != USED {
            return None;
        }
        crate::dtmf::parse(b.get(2..2 + b[1] as usize)?).ok()
    }

    /// Memory `i` stored; without symbols it is cleared, its name with it.
    pub fn put_dtmf(&mut self, i: u8, digits: &[u8], name: &[u8]) -> Done {
        if i >= DTMF_MEMS {
            return Ok(());
        }
        let k = M_DTMF + i as usize;
        if digits.is_empty() {
            return if self.dtmf(i).is_some() { self.open()?.program(meta_addr(k), &[GONE]) } else { Ok(()) };
        }
        let Some(want) = slot_of(&|s| crate::dtmf::save(digits, name, s)) else { return Err("record too long") };
        self.put_meta(k, &want).map(|_| ())
    }

    // ---- The pager names ----

    /// Pager name `i` (DEC-24): the bytes Console wrote, or None.
    #[inline(never)]
    pub fn pager_name(&self, i: u8) -> Option<PagerName> {
        let mut b = [0u8; SLOT];
        self.f.as_deref()?.read(meta_addr(M_PAGER + i as usize / 4), &mut b);
        let r = b.get(2 + PAGER_REC * (i as usize % 4)..)?.first_chunk::<PAGER_REC>()?;
        let (capcode, name) = (u32::from_le_bytes([r[0], r[1], r[2], 0]), trim(&r[3..]));
        let ok = i < NAMES && b[0] == USED && (1..=CAPCODE_MAX).contains(&capcode) && !name.is_empty() && name.iter().all(|c| (0x20..0x7F).contains(c));
        ok.then(|| PagerName { capcode, name: Buf::from(name) })
    }

    /// DEC-24.1: the name given to `capcode`; empty: none.
    #[inline(never)]
    pub fn pager_name_of(&self, capcode: u32) -> Buf<NAME_MAX> {
        (0..NAMES).filter_map(|i| self.pager_name(i)).find(|n| n.capcode == capcode).map_or(Buf::new(), |n| n.name)
    }

    /// Pager name `i` stored or cleared, the other three of its slot as they are: in place on a blank one, else the sector
    /// through the scratch one.
    pub fn put_pager_name(&mut self, i: u8, n: Option<PagerName>) -> Done {
        if i >= NAMES || self.pager_name(i) == n {
            return Ok(());
        }
        let (k, at) = (M_PAGER + i as usize / 4, 2 + PAGER_REC * (i as usize % 4));
        let mut b = sure(self.f.as_deref().ok_or(READ_ONLY)?, meta_addr(k))?;
        if b[0] != USED {
            b = [EMPTY; SLOT];
            (b[0], b[1]) = (USED, 4 * PAGER_REC as u8);
        }
        let r = &mut b[at..at + PAGER_REC];
        r.fill(EMPTY);
        if let Some(n) = n {
            r[..3].copy_from_slice(&n.capcode.to_le_bytes()[..3]);
            r[3..].fill(0);
            r[3..3 + n.name.len()].copy_from_slice(n.name.as_bytes());
        }
        self.put_meta(k, &b).map(|_| ())
    }

    /// Zone `z` stored (one past the last adds one).
    pub fn put_zone(&mut self, z: u16, name: &[u8], cfg: ZoneCfg) -> Result<(), &'static str> {
        if z > self.nz {
            return Err("zone: no such zone");
        }
        if z as usize >= ZONE_CAP {
            return Err("full: the RT-880 holds 24 zones");
        }
        let Some(want) = slot_of(&|s| zone_save(name, &cfg, s)) else { return Err("record too long") };
        if !self.put_meta(M_ZONES + z as usize, &want)? {
            return Ok(());
        }
        self.nz = self.nz.max(z + 1);
        self.ver[1] = self.ver[1].wrapping_add(1);
        Ok(())
    }

    /// Zone `z` deleted, as Ferrite deletes one (CHAN-12): its channels go to no zone (they stay in All); the last
    /// zone's record goes, an earlier one stays as an empty zone (zone numbers don't move).
    /// No such zone: nothing to do. Stopped by a fault: the channels moved so far stay moved; the zone is still there.
    pub fn delete_zone(&mut self, z: u16) -> Done {
        if z >= self.nz {
            return Ok(());
        }
        let last = z + 1 == self.nz;
        let (mut moved, mut r) = (false, Ok(()));
        for k in 0..CH_SECTORS as u16 {
            let nums = k * PER_SECTOR..((k + 1) * PER_SECTOR).min(CH_CAP);
            if !nums.clone().any(|n| self.zone[n as usize] as u16 == z) {
                continue;
            }
            let mut g = self.open()?;
            r = rewrite(&mut g, CHANS + k as u32 * SECTOR, &MAGIC_CH, &mut |_, b| {
                if b[0] == USED && u16::from_le_bytes([b[4], b[5]]) == z {
                    b[4..6].copy_from_slice(&NO_ZONE.to_le_bytes());
                }
            });
            if r.is_err() {
                break;
            }
            for n in nums {
                if self.zone[n as usize] as u16 == z {
                    self.zone[n as usize] = LOOSE;
                    self.per_zone[z as usize] = self.per_zone[z as usize].saturating_sub(1);
                    moved = true;
                }
            }
        }
        if r.is_ok() && last {
            r = self.open()?.program(meta_addr(M_ZONES + z as usize), &[GONE]);
        }
        if moved {
            self.ver[0] = self.ver[0].wrapping_add(1);
        }
        r?;
        if last {
            self.nz -= 1;
            self.ver[1] = self.ver[1].wrapping_add(1);
        }
        Ok(())
    }

    pub fn versions(&self) -> [u32; 3] {
        self.ver
    }

    // ---- Settings ----

    /// Ferrite's settings record and the prototype's values as stored. False when there are none.
    pub fn load_settings(&self, s: &mut Settings, vals: &mut [u8]) -> bool {
        let Some(f) = self.f.as_deref() else { return false };
        let mut h = [0u8; 3];
        f.read(meta_addr(M_SET), &mut h);
        if h[0] != USED {
            return false;
        }
        let start = meta_addr(M_SET) + 3;
        let len = (u16::from_le_bytes([h[1], h[2]]) as u32).min((M_SET_SLOTS * SLOT) as u32 - 3);
        s.load(&mut FlashBytes { f, a: start, end: start + len });
        let mut v = [0u8; SLOT];
        f.read(meta_addr(M_VALS), &mut v);
        if v[0] == USED {
            let n = (v[1] as usize).min(vals.len()).min(SLOT - 2);
            vals[..n].copy_from_slice(&v[2..2 + n]);
        }
        let seen = v[SLOT - 1].wrapping_add(1);
        if seen < 6 {
            crate::model::before_97(s, vals.get(crate::Item::Tot as usize).copied().unwrap_or(1));
        }
        if seen < 5 {
            crate::model::unused(s);
        }
        if seen < 4 {
            (s.pon, s.boot_card) = (1, 0);
        }
        if seen < 3 {
            (s.cw_id, s.tx_hpf, s.preemph, s.rx_hpf) = (0, true, true, true);
        }
        if seen < 2 {
            (s.theme_color, s.fm_agc, s.fm_monitor, s.air_freq, s.smeter_dbm, s.ch_display) = (0, 0, true, false, false, 0);
        }
        true
    }

    /// The slots' log as it is on the flash.
    fn log_find(&self) -> Log {
        let mut l = Log { newest: None, next: 0, seq: 0, ours: false };
        let Some(f) = self.f.as_deref() else { return l };
        let (mut clean, mut mine) = (true, false);
        let mut b = [0u8; LOG_REC as usize];
        for i in 0..LOG_N {
            f.read(LOG + i * LOG_REC, &mut b);
            clean &= blank(&b);
            mine |= b[2..4] == LOG_MAGIC;
            if b[0] != USED || b[2..4] != LOG_MAGIC || fnv(0x811C_9DC5, &b[1..124]).to_le_bytes() != b[124..] {
                continue;
            }
            let seq = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            if l.newest.is_none() || seq.wrapping_sub(l.seq) as i32 > 0 {
                (l.newest, l.seq) = (Some(i), seq);
            }
        }
        l.ours = clean || mine;
        if let Some(i) = l.newest {
            // the next blank record after it (one cut short is passed), else the other sector's first
            l.next = i + 1;
            while l.next % LOG_PER != 0 {
                f.read(LOG + l.next * LOG_REC, &mut b);
                if blank(&b) {
                    break;
                }
                l.next += 1;
            }
            l.next %= LOG_N;
        }
        l
    }

    /// The slots' state as stored (the App's bytes) into `out`: its length, 0 when there is none.
    pub fn load_slots(&self, out: &mut [u8]) -> usize {
        let Some(f) = self.f.as_deref() else { return 0 };
        if let Some(i) = self.log.newest {
            let mut b = [0u8; LOG_REC as usize];
            f.read(LOG + i * LOG_REC, &mut b);
            let n = (b[1] as usize).min(out.len()).min(LOG_REC as usize - 12);
            out[..n].copy_from_slice(&b[8..8 + n]);
            return n;
        }
        let mut v = [0u8; SLOT];
        f.read(meta_addr(M_SLOTS), &mut v);
        if v[0] != USED {
            return 0;
        }
        let n = (v[1] as usize).min(out.len()).min(SLOT - 2);
        out[..n].copy_from_slice(&v[2..2 + n]);
        n
    }

    /// The slots' state stored when it differs from what is there: the log's next record (no erase but one in 32). A
    /// record that doesn't take: the one after it.
    pub fn save_slots(&mut self, d: &[u8]) -> Done {
        if !self.writable() {
            return Err(READ_ONLY);
        }
        let mut cur = [0u8; LOG_REC as usize];
        let n = self.load_slots(&mut cur);
        if n > 0 && cur[..n] == *d {
            return Ok(());
        }
        if !self.log.ours {
            return self.save_slots_meta(d);
        }
        let Log { mut next, seq, .. } = self.log;
        let b = log_rec(seq.wrapping_add(1), d);
        let mut g = Guard(self.f.as_deref_mut().ok_or("no flash")?);
        for _ in 0..3 {
            let a = LOG + next * LOG_REC;
            if next % LOG_PER == 0 {
                // into the other sector: the newest record stays where it is until this one is in
                let mut v = [0u8; SLOT];
                let used = (a..a + SECTOR).step_by(SLOT).any(|x| {
                    g.read(x, &mut v);
                    !blank(&v)
                });
                if used {
                    g.erase(a)?;
                }
            }
            let r = place(&mut g, a, &b);
            let at = next;
            next = (next + 1) % LOG_N;
            if r.is_ok() {
                self.log = Log { newest: Some(at), next, seq: seq.wrapping_add(1), ours: true };
                return Ok(());
            }
            if next % LOG_PER == 0 {
                break; // the other sector is the next save's to try
            }
        }
        self.log.next = next;
        Err(FAULT)
    }

    /// Log `k` as it is on the flash.
    fn ring_find(&self, k: usize) -> EvLog {
        let (mut l, r) = (EV_NONE, &RINGS[k]);
        let Some(f) = self.f.as_deref() else { return l };
        let (mut clean, mut mine) = (true, false);
        let mut b = [0u8; DC_REC];
        for i in 0..r.n {
            let good = r.read(f, i, &mut b);
            // (the first one's start aside: the first record ever, cut short before its mark was whole, is ours too)
            clean &= blank(&b[if i == 0 { 8 } else { 0 }..r.rec]);
            mine |= b[2..4] == r.magic;
            if !good {
                continue;
            }
            l.held += (b[0] != GONE) as u16;
            let seq = le32(&b, 4);
            if l.newest.is_none() || seq.wrapping_sub(l.seq) as i32 >= 0 {
                (l.newest, l.seq) = (Some(i), seq.wrapping_add(numbers(k, &b)));
            }
        }
        l.ours = clean || mine;
        l.start = l.seq;
        if let Some(i) = l.newest {
            // the next blank record after it (one cut short is passed), else the next sector's first
            l.next = i + 1;
            while !r.first(l.next) {
                r.read(f, l.next, &mut b);
                if blank(&b[..r.rec]) {
                    break;
                }
                l.next += 1;
            }
            l.next %= r.n;
        }
        l
    }

    /// A record into log `k` as its next, with the next number, the mark and the sum. One that doesn't take: the record
    /// after it.
    pub fn log_add(&mut self, k: usize, b: &mut [u8]) -> Done {
        let (r, l) = (&RINGS[k], &mut self.logs[k]);
        if self.locked || !l.ours || !self.f.as_deref().is_some_and(|f| f.writable()) {
            return Err(READ_ONLY);
        }
        let mut g = Guard(self.f.as_deref_mut().ok_or("no flash")?);
        b[0] = USED;
        b[2..4].copy_from_slice(&r.magic);
        b[4..8].copy_from_slice(&l.seq.to_le_bytes());
        let sum = r.sum(b);
        b[r.rec - 4..].copy_from_slice(&sum);
        for _ in 0..3 {
            if r.first(l.next) {
                // the oldest sector makes room
                let mut v = [0u8; DC_REC];
                let (mut used, mut gone) = (false, 0);
                for i in l.next..l.next + SECTOR / r.rec as u32 {
                    gone += (r.read(&*g.0, i, &mut v) && v[0] != GONE) as u16;
                    used |= !blank(&v[..r.rec]);
                }
                if used {
                    g.erase(r.at(l.next))?;
                    l.held -= gone;
                }
            }
            let at = l.next;
            let done = place(&mut g, r.at(at), b);
            l.next = (at + 1) % r.n;
            if done.is_ok() {
                (l.newest, l.seq, l.held) = (Some(at), l.seq.wrapping_add(numbers(k, b)), l.held + 1);
                return Ok(());
            }
            if r.first(l.next) {
                break; // the next sector is the next record's to try
            }
        }
        Err(FAULT)
    }

    /// Log `k`'s records back from the newest: the next at or after `back`, which moves past it, and where it is.
    pub fn log_next(&self, k: usize, back: &mut u32, b: &mut [u8]) -> Option<u32> {
        let r = &RINGS[k];
        let newest = self.logs[k].newest?;
        let f = self.f.as_deref()?;
        while *back < r.n {
            let i = (newest + r.n - *back) % r.n;
            *back += 1;
            if r.read(f, i, b) && b[0] != GONE {
                return Some(i);
            }
        }
        None
    }

    /// A record's state byte with fewer bits.
    pub fn log_mark(&mut self, k: usize, i: u32, state: u8) -> Done {
        if !self.writable() {
            return Err(READ_ONLY);
        }
        Guard(self.f.as_deref_mut().ok_or("no flash")?).program(RINGS[k].at(i), &[state])
    }

    /// Whether record number `seq` was logged since this start.
    pub fn log_new(&self, k: usize, seq: u32) -> bool {
        seq.wrapping_sub(self.logs[k].start) as i32 >= 0
    }

    /// The number the next record gets. It goes on over a start, and past the records deleted.
    pub(crate) fn log_seq(&self, k: usize) -> u32 {
        self.logs[k].seq
    }

    /// An event into the log.
    pub fn log_event(&mut self, e: &Event) -> Done {
        self.log_add(EVENTS, &mut ev_rec(e))
    }

    /// A page into the log (DEC-4): the event, whose text is this one's start, unread; the whole text, when it is longer, into
    /// the decoders' log first.
    pub fn log_page(&mut self, e: &Event, capcode: u32, function: u8, baud: u8, text: &[u8]) -> Done {
        let mut r = ev_rec(e);
        let mut page = capcode & 0x1F_FFFF | (function as u32 & 3) << 21 | (baud as u32 & 3) << 23;
        if text.len() > e.text.len() {
            let mut b = [0u8; DC_REC];
            let n = text.len().min(PAGE_MAX);
            b[1] = n as u8;
            b[8] = PAGE_KIND;
            b[DC_TEXT..DC_TEXT + n].copy_from_slice(&text[..n]);
            let at = self.logs[DECODED].seq;
            if self.log_add(DECODED, &mut b).is_ok() {
                page |= if n > PART { LONG | PARTS } else { LONG };
                r[EV_AT..EV_AT + 2].copy_from_slice(&(at as u16).to_le_bytes());
            }
        }
        r[EV_PAGE..EV_PAGE + 4].copy_from_slice(&page.to_le_bytes());
        self.log_add(EVENTS, &mut r)
    }

    /// A long page's whole text, or its start when the decoders' log hasn't it any more.
    pub fn page_text(&self, e: &Logged, out: &mut Buf<PAGE_MAX>) {
        out.set(e.text.as_bytes());
        let (mut back, mut b) = (0, [0u8; DC_REC]);
        while e.long() && self.log_next(DECODED, &mut back, &mut b).is_some() {
            if le32(&b, 4) as u16 == e.text_at && b[8] == PAGE_KIND {
                return out.set(&b[DC_TEXT..DC_TEXT + (b[1] as usize).min(PAGE_MAX)]);
            }
        }
    }

    /// A page opened.
    pub fn page_read(&mut self, e: &Logged) {
        if e.unread() {
            let _ = self.log_mark(EVENTS, e.i, e.b0 & !UNREAD);
        }
    }

    /// The events held, newest first.
    pub fn events(&self) -> impl Iterator<Item = Logged> + '_ {
        let mut back = 0;
        core::iter::from_fn(move || {
            let mut b = [0u8; EV_REC];
            self.log_next(EVENTS, &mut back, &mut b).map(|i| ev_of(i, &b))
        })
    }

    /// The next event's number, and how many are held.
    pub fn events_top(&self) -> (u32, u16) {
        (self.logs[EVENTS].seq, self.logs[EVENTS].held)
    }

    /// The event log emptied; the numbers go on. One of its two sectors has our mark at any moment, or a cut would leave what
    /// can't be told from somebody else's: the newest record's, until a deleted record with its number is in the other.
    pub fn clear_events(&mut self) -> Done {
        let (r, l) = (&RINGS[EVENTS], self.logs[EVENTS]);
        if !self.writable() || !l.ours {
            return Err(READ_ONLY);
        }
        let Some(i) = l.newest else { return Ok(()) };
        let mut g = Guard(self.f.as_deref_mut().ok_or("no flash")?);
        let mut empty = || {
            let old = i - i % (r.n / 2);
            let other = r.n / 2 - old;
            let mut b = [0u8; EV_REC];
            b[2..4].copy_from_slice(&r.magic);
            b[4..8].copy_from_slice(&l.seq.wrapping_sub(1).to_le_bytes());
            let sum = r.sum(&b);
            b[EV_REC - 4..].copy_from_slice(&sum);
            g.erase(r.at(other))?;
            // (in its last place: the next goes into the other sector, and that one has room for all again when its turn comes)
            place(&mut g, r.at(other + r.n / 2 - 1), &b)?;
            g.erase(r.at(old))
        };
        let done = empty();
        self.logs[EVENTS] = EvLog { start: l.start, ..self.ring_find(EVENTS) };
        done
    }

    /// Everything this firmware keeps for the user gone (0 9 7 2, BOOT-14): the channels' positions, the range presets, HF
    /// mode's memory, the messages, the satellites, the event log, the slots, what APRS keeps, what the decoders heard, the waypoints,
    /// then the settings, zones and channels. The next start makes the store new, also after a cut from
    /// the mark on; before it, all that counts is still there. Nothing is stored any more until then. Only the store's own sectors, and the boot picture's.
    #[inline(never)]
    pub fn wipe(&mut self) -> Done {
        // the boot picture (BOOT-14.3), its header last: a reset cut short finds the rest at the next one
        let picture = crate::bootpic::stored(self).is_some();
        let mut g = self.open()?;
        for a in (0..if picture { crate::bootpic::ROOM / SECTOR } else { 0 }).rev() {
            g.0.erase(crate::bootpic::AT + a * SECTOR)?;
        }
        // (their one sector only when it is ours, and by the scratch: cut short, it could be told from somebody else's no more)
        if head_is(&*g.0, WPS, &crate::wps::HEAD) {
            rewrite(&mut g, WPS, &crate::wps::HEAD, &mut |_, b| *b = [EMPTY; SLOT])?;
        }
        for a in (PLACES..MORE_END).chain(MS..LOG_END).chain(KEEP..DC_END).step_by(SECTOR as usize).filter(|&a| owned(a, SECTOR)) {
            g.erase(a)?;
        }
        g.erase(SCRATCH)?;
        g.program(SCRATCH, &MAGIC_FMT)?;
        g.program(META, &[0; 8])?; // its header first: an erase cut short can leave that and not the rest
        g.erase(META)?;
        self.locked = true;
        Ok(())
    }

    /// The slots in the meta sector, as before v0.49: when the log's sectors hold something else.
    fn save_slots_meta(&mut self, d: &[u8]) -> Done {
        self.put_meta(M_SLOTS, &vals_slot(d)).map(|_| ())
    }

    /// The settings and values stored, when they differ from what is there (one rewrite of the meta sector).
    pub fn save_settings(&mut self, s: &Settings, vals: &[u8]) -> Done {
        let mut g = self.open()?;
        let mut v = vals_slot(vals);
        v[SLOT - 1] = SEEN;
        let mut cur = [0u8; SLOT];
        let same = (0..M_SET_SLOTS).all(|k| {
            g.read(meta_addr(M_SET + k), &mut cur);
            cur == settings_slot(s, k)
        }) && {
            g.read(meta_addr(M_VALS), &mut cur);
            cur == v
        };
        if same {
            return Ok(());
        }
        rewrite(&mut g, META, &MAGIC_META, &mut |i, b| {
            if i == M_VALS {
                *b = v;
            } else if (M_SET..M_SET + M_SET_SLOTS).contains(&i) {
                *b = settings_slot(s, i - M_SET);
            }
        })
    }
}
