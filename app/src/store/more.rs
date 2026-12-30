//! What the store keeps outside its first sectors (v0.90), 0x0D2000-0x0D4FFF, as Ferrite's records:
//!
//! | Sector | What |
//! |---|---|
//! | 0x0D2000, 0x0D3000 | the channels' positions (LINK-53): 504 of 8 bytes in each, by the channel's number |
//! | 0x0D4000 | the range presets (slots 1-16, preset k in slot 16 - k), HF mode's memory (17-19), the presets' skipped frequencies (20-63) |
//!
//! Each sector has its own head and is written only once it has it: blank flash is given it, anything else there is left
//! alone and what belongs there refused. One that isn't there yet reads as empty, so a radio of an older version starts
//! with no positions and no presets.
//!
//! **A power cut** leaves the old or the new: an entry goes into its blank place with its last byte last, which says whose
//! it is (0xFF: not there; 0: deleted, one byte programmed); every other change rewrites the sector through the store's
//! scratch sector, as the channels'.
use super::*;
use ferrite_app::data::{Pos, RangePreset};
use ferrite_core::link::PRESET_SKIPS_MAX;

pub const PLACES: u32 = flashmap::POSITIONS.at;
pub const RANGES: u32 = flashmap::PRESETS.at;
pub const MORE_END: u32 = flashmap::PRESETS.end();
const _: () = assert!(RANGES == PLACES + 2 * SECTOR && MORE_END == RANGES + SECTOR); // ([HEADS]: a sector each)
/// Ferrite's 16 range presets, and how long a record is.
pub const PRESET_CAP: u8 = 16;
const PRESET_LEN: usize = 24;

const HEADS: [[u8; 8]; 3] = [*b"RT880PO\x01", *b"RT880PO\x01", *b"RT880RA\x01"];
const PLACE_PER: u16 = (SLOTS as u16 - 1) * 8;
const _: () = assert!(CH_CAP <= 2 * PLACE_PER);

// 0x0D4000's slots
const R_HF: usize = PRESET_CAP as usize + 1;
pub(crate) const HF_SLOTS: usize = 3;
const R_SKIPS: usize = R_HF + HF_SLOTS;
/// Skipped frequencies in all the presets together.
pub const SKIP_ROOM: usize = (SLOTS - R_SKIPS) * SLOT / 4;

/// The head sector `a` has, when it is one of these.
pub(super) fn head_of(a: u32) -> Option<[u8; 8]> {
    HEADS.get((a.checked_sub(PLACES)? / SECTOR) as usize).copied()
}

/// What is known of these sectors: which have their head, the presets, and the last slot with a skip in it.
#[derive(Clone, Copy)]
pub(super) struct More {
    ours: u8,
    presets: u8,
    skips: u8,
    /// Looked for since the start.
    found: bool,
}

impl More {
    pub const NONE: More = More { ours: 0, presets: 0, skips: 0, found: false };
}

/// Added to a latitude, so that a stored one's last byte is never 0 (deleted) nor over 0x7F (blank).
const LAT0: i64 = 900_000_000 + (1 << 24);

fn pos_bytes(p: Pos) -> [u8; 8] {
    let mut b = [0; 8];
    b[..4].copy_from_slice(&p.lon.to_le_bytes());
    b[4..].copy_from_slice(&((p.lat as i64 + LAT0) as u32).to_le_bytes());
    b
}

fn pos_in(b: &[u8]) -> Option<Pos> {
    let lat = le32(b, 4);
    ((1 << 24)..1 << 31).contains(&lat).then(|| Pos { lat: (lat as i64 - LAT0) as i32, lon: le32(b, 0) as i32 })
}

fn pos_at(num: u16) -> u32 {
    PLACES + (num / PLACE_PER) as u32 * SECTOR + SLOT as u32 + (num % PLACE_PER) as u32 * 8
}

/// A skip as it is kept: the frequency in 27 bits, and over them the preset's number from 1 (31 blank, 0 deleted).
fn skip_word(i: u8, f: u32) -> u32 {
    f & 0x07FF_FFFF | (i as u32 + 1) << 27
}

fn skip_of(e: u32) -> Option<(u8, u32)> {
    let i = (e >> 27) as u8;
    (1..=PRESET_CAP).contains(&i).then_some((i - 1, e & 0x07FF_FFFF))
}

/// Ferrite's record of a range preset, as its link session writes and reads it (its skips are a record of their own).
pub fn preset_save(p: &RangePreset, s: &mut dyn Sink) {
    let mut n = [0u8; 12];
    n[..p.name.len()].copy_from_slice(p.name.as_bytes());
    s.put(&n);
    p.start.save(s);
    p.end.save(s);
    p.step.save(s);
    p.mode.save(s);
    p.narrow.save(s);
    p.resume.save(s);
}

pub fn preset_load(rec: &[u8]) -> Option<RangePreset> {
    // (a shorter one's last fields are their defaults: 0, and narrow)
    let (mut b, n) = ([0u8; PRESET_LEN], rec.len().min(PRESET_LEN));
    b[22] = 1;
    b[..n].copy_from_slice(&rec[..n]);
    (n >= 12).then(|| RangePreset { name: Buf::from(trim(&b[..12])), start: le32(&b, 12), end: le32(&b, 16), step: b[20], mode: b[21], narrow: b[22] != 0, resume: b[23], skips: 0 })
}

/// An entry into its blank place: its last byte last.
fn add(g: &mut Guard, a: u32, want: &[u8]) -> Done {
    let n = want.len() - 1;
    g.program(a, &want[..n])?;
    g.program(a + n as u32, &want[n..])
}

impl Store {
    /// After a start (its code is on a page: `App::tick` has it done): what is there, the lists' versions with it.
    pub fn more_find(&mut self) {
        let mut m = More { found: true, ..More::NONE };
        self.more = m;
        let Some(f) = self.f.as_deref().filter(|_| !self.locked) else { return };
        for (k, h) in HEADS.iter().enumerate() {
            m.ours |= (head_is(f, PLACES + k as u32 * SECTOR, h) as u8) << k;
        }
        let mut b = [0u8; SLOT];
        for k in 0..2u32 {
            for i in (1..SLOTS as u32).filter(|_| m.ours & 1 << k != 0) {
                f.read(PLACES + k * SECTOR + i * SLOT as u32, &mut b);
                if !blank(&b) {
                    self.ver[0] = fnv(self.ver[0], &b) | 1;
                }
            }
        }
        if m.ours & 4 != 0 {
            let mut h = 0x811C_9DC5;
            for i in 1..SLOTS {
                f.read(RANGES + (i * SLOT) as u32, &mut b);
                if blank(&b) || (R_HF..R_SKIPS).contains(&i) {
                    continue;
                }
                h = fnv(h, &b);
                if i >= R_SKIPS {
                    m.skips = i as u8;
                } else {
                    m.presets += 1;
                }
            }
            self.ver[2] = h | 1;
        }
        self.more = m;
    }

    pub(crate) fn found(&self) -> bool {
        self.more.found
    }

    /// Sector `k` of these with its head: blank flash (or one whose head was cut short) gets it now.
    #[inline(never)]
    fn begin<const P: u8>(&mut self, k: usize) -> Done {
        core::hint::black_box(P);
        if self.more.ours & 1 << k != 0 {
            return Ok(());
        }
        let (a, h) = (PLACES + k as u32 * SECTOR, HEADS[k]);
        let g = &mut self.open()?;
        for i in 0..SLOTS {
            let mut b = sure(&*g.0, a + (i * SLOT) as u32)?;
            if i == 0 && b.iter().zip(h).all(|(b, h)| b & h == h) {
                b[..8].fill(0xFF);
            }
            if !blank(&b) {
                return Err("the flash there isn't free");
            }
        }
        g.program(a, &h)?;
        self.more.ours |= 1 << k;
        Ok(())
    }

    // ---- The channels' positions ----

    fn pos_raw(&self, num: u16) -> Option<[u8; 8]> {
        if num >= CH_CAP || self.more.ours & 1 << (num / PLACE_PER) == 0 {
            return None;
        }
        let mut b = [0; 8];
        self.f.as_deref()?.read(pos_at(num), &mut b);
        Some(b)
    }

    /// Where channel `num` is (its repeater, say), if that is known.
    pub fn position(&self, num: u16) -> Option<Pos> {
        if self.has(num) { pos_in(&self.pos_raw(num)?) } else { None }
    }

    /// Channel `num`'s position taken away.
    pub(super) fn forget_position(&mut self, num: u16) -> Done {
        if self.pos_raw(num).and_then(|b| pos_in(&b)).is_some() {
            self.open()?.program(pos_at(num) + 7, &[0])?;
            self.ver[0] = self.ver[0].wrapping_add(1);
        }
        Ok(())
    }

    /// Channel `num`'s position set, or taken away.
    pub fn put_position(&mut self, num: u16, p: Option<Pos>) -> Done {
        self.set_position::<0>(num, p)
    }

    /// (A copy for each page that has it: Console's writes 0, the channel editor 1.)
    #[inline(never)]
    pub(crate) fn set_position<const P: u8>(&mut self, num: u16, p: Option<Pos>) -> Done {
        core::hint::black_box(P);
        let Some(p) = p else { return self.forget_position(num) };
        let raw = self.pos_raw(num);
        if num >= CH_CAP || raw.and_then(|b| pos_in(&b)) == Some(p) {
            return Ok(());
        }
        let (a, k, want) = (pos_at(num), (num / PLACE_PER) as usize, pos_bytes(p));
        self.begin::<P>(k)?;
        let mut g = self.open()?;
        if raw.is_none_or(|b| b == [0xFF; 8]) {
            add(&mut g, a, &want)?;
        } else {
            let base = PLACES + k as u32 * SECTOR;
            rewrite(&mut g, base, &HEADS[k], &mut |i, b| {
                for (j, e) in b.chunks_exact_mut(8).enumerate() {
                    if base + (i * SLOT + j * 8) as u32 == a {
                        e.copy_from_slice(&want);
                    } else if pos_in(e).is_none() {
                        e.fill(0xFF);
                    }
                }
            })?;
        }
        self.ver[0] = self.ver[0].wrapping_add(1);
        Ok(())
    }

    // ---- The range presets ----

    pub fn presets(&self) -> u8 {
        self.more.presets
    }

    /// Preset `i`'s record, as it is stored.
    pub(crate) fn preset_raw(&self, i: u8) -> Option<[u8; PRESET_LEN]> {
        let f = self.f.as_deref().filter(|_| i < self.more.presets)?;
        let mut b = [0u8; PRESET_LEN];
        f.read(preset_at(i) + 2, &mut b);
        Some(b)
    }

    pub fn preset(&self, i: u8) -> Option<RangePreset> {
        let mut p = preset_load(&self.preset_raw(i)?)?;
        self.skips(&mut |j, _| {
            p.skips += (j == i) as u8;
            false
        });
        Some(p)
    }

    /// Preset `i` stored (one past the last adds one); its skips stay.
    pub fn put_preset(&mut self, i: u8, p: &RangePreset) -> Done {
        if i > self.more.presets || i >= PRESET_CAP {
            return Err("full: 16 range presets");
        }
        let Some(want) = slot_of(&|s| preset_save(p, s)) else { return Err("record too long") };
        self.begin::<0>(2)?;
        let a = preset_at(i);
        let mut g = self.open()?;
        let cur = sure(&*g.0, a)?;
        if cur == want {
            return Ok(());
        }
        if blank(&cur) {
            place(&mut g, a, &want)?;
        } else {
            rewrite(&mut g, RANGES, &HEADS[2], &mut |k, b| {
                if RANGES + (k * SLOT) as u32 == a {
                    *b = want;
                }
            })?;
        }
        self.more.presets = self.more.presets.max(i + 1);
        self.ver[2] = self.ver[2].wrapping_add(1);
        Ok(())
    }

    /// Preset `i` deleted with its skips; the ones after it move down.
    pub fn delete_preset(&mut self, i: u8) -> Done {
        if i >= self.more.presets {
            return Ok(());
        }
        let mut g = self.open()?;
        // (preset k is in slot 16 - k: the one after it is read before it)
        let mut before = [0xFF; SLOT];
        rewrite(&mut g, RANGES, &HEADS[2], &mut |k, b| match k {
            1..R_HF if k <= (PRESET_CAP - i) as usize => core::mem::swap(b, &mut before),
            R_SKIPS.. => each_word(b, &mut |e| match skip_of(e) {
                Some((j, f)) if j != i => skip_word(j - (j > i) as u8, f),
                _ => u32::MAX,
            }),
            _ => {}
        })?;
        self.more.presets -= 1;
        self.ver[2] = self.ver[2].wrapping_add(1);
        Ok(())
    }

    /// The skipped frequencies, each with its preset, to `f`, until it says true: whether it did.
    pub(crate) fn skips(&self, f: &mut dyn FnMut(u8, u32) -> bool) -> bool {
        let Some(fl) = self.f.as_deref() else { return false };
        let mut b = [0u8; SLOT];
        (R_SKIPS..=self.more.skips as usize).any(|k| {
            fl.read(RANGES + (k * SLOT) as u32, &mut b);
            b.chunks_exact(4).filter_map(|c| skip_of(le32(c, 0))).any(|(i, x)| f(i, x))
        })
    }

    /// Skipped frequency `j` of preset `i`.
    pub fn preset_skip(&self, i: u8, j: u8) -> Option<u32> {
        let (mut n, mut out) = (0, None);
        self.skips(&mut |k, f| {
            let it = k == i && n == j;
            if it {
                out = Some(f);
            }
            n += (k == i) as u8;
            it
        });
        out
    }

    /// Whether preset `i`'s scan leaves `f` out.
    pub fn preset_skipped(&self, i: u8, f: u32) -> bool {
        self.skips(&mut |k, x| k == i && x == f)
    }

    /// One more for preset `i` (SCAN-17).
    pub fn add_preset_skip(&mut self, i: u8, f: u32) -> Done {
        let Some(p) = self.preset(i) else { return Err("no such preset") };
        if self.preset_skipped(i, f) {
            return Ok(());
        }
        if p.skips as usize >= PRESET_SKIPS_MAX {
            return Err("48 per preset");
        }
        for again in [false, true] {
            let mut g = self.open()?;
            for k in R_SKIPS..SLOTS {
                let b = sure(&*g.0, RANGES + (k * SLOT) as u32)?;
                if let Some(j) = b.chunks_exact(4).position(|c| c == [0xFF; 4]) {
                    add(&mut g, RANGES + (k * SLOT + 4 * j) as u32, &skip_word(i, f).to_le_bytes())?;
                    self.more.skips = self.more.skips.max(k as u8);
                    self.ver[2] = self.ver[2].wrapping_add(1);
                    return Ok(());
                }
            }
            // no blank place: the deleted ones' made free, once
            if !again {
                rewrite(&mut g, RANGES, &HEADS[2], &mut |k, b| {
                    if k >= R_SKIPS {
                        each_word(b, &mut |e| if skip_of(e).is_some() { e } else { u32::MAX });
                    }
                })?;
            }
        }
        Err("no room")
    }

    /// Preset `i`'s whole list (LINK-58), a frequency each 4 bytes; none clears it.
    pub fn put_preset_skips(&mut self, i: u8, list: &[u8]) -> Done {
        let n = list.len() / 4;
        let at = |j: usize| le32(list, 4 * j);
        let (mut other, mut same) = (0, 0);
        self.skips(&mut |k, f| {
            if k != i {
                other += 1;
            } else if same < n && at(same) == f {
                same += 1;
            } else {
                same = usize::MAX / 2;
            }
            false
        });
        if same == n {
            return Ok(());
        }
        if other + n > SKIP_ROOM {
            return Err("no room");
        }
        self.begin::<0>(2)?;
        let (mut j, mut last) = (0, 0);
        rewrite(&mut self.open()?, RANGES, &HEADS[2], &mut |k, b| {
            if k < R_SKIPS {
                return;
            }
            each_word(b, &mut |e| match skip_of(e) {
                Some((o, _)) if o != i => e,
                _ if j < n => {
                    j += 1;
                    skip_word(i, at(j - 1))
                }
                _ => u32::MAX,
            });
            if !blank(b) {
                last = k;
            }
        })?;
        self.more.skips = last as u8;
        self.ver[2] = self.ver[2].wrapping_add(1);
        Ok(())
    }

    // ---- HF mode's memory ----

    /// HF mode's record read into `b`: false when there is none.
    pub(crate) fn hf(&self, b: &mut [u8]) -> bool {
        let mut h = [0u8; 2];
        let Some(f) = self.f.as_deref().filter(|_| self.more.ours & 4 != 0) else { return false };
        f.read(HF_AT, &mut h);
        if h != [USED, b.len() as u8] {
            return false;
        }
        f.read(HF_AT + 2, b);
        true
    }

    /// And stored: nothing written when it is as it was.
    pub(crate) fn put_hf(&mut self, d: &[u8]) -> Done {
        self.begin::<0>(2)?;
        let mut want = [0xFF; HF_SLOTS * SLOT];
        (want[0], want[1]) = (USED, d.len() as u8);
        want[2..2 + d.len()].copy_from_slice(d);
        let mut g = self.open()?;
        let mut cur = [0u8; HF_SLOTS * SLOT];
        g.read(HF_AT, &mut cur);
        if cur == want {
            return Ok(());
        }
        if blank(&cur) {
            return place(&mut g, HF_AT, &want);
        }
        rewrite(&mut g, RANGES, &HEADS[2], &mut |k, b| {
            if let Some(w) = k.checked_sub(R_HF).and_then(|i| want.chunks_exact(SLOT).nth(i)) {
                b.copy_from_slice(w);
            }
        })
    }
}

/// HF mode's record: its three slots are one run, inside one page.
const HF_AT: u32 = RANGES + (R_HF * SLOT) as u32;
const _: () = assert!(HF_AT / PAGE == (HF_AT + (HF_SLOTS * SLOT) as u32 - 1) / PAGE);

fn preset_at(i: u8) -> u32 {
    RANGES + (PRESET_CAP - i) as u32 * SLOT as u32
}

/// Each 4 bytes of a slot made what `f` says.
fn each_word(b: &mut [u8; SLOT], f: &mut dyn FnMut(u32) -> u32) {
    for c in b.chunks_exact_mut(4) {
        let e = f(le32(c, 0));
        c.copy_from_slice(&e.to_le_bytes());
    }
}
