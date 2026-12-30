//! The waypoints (Ferrite's GPS-10) on the SPI flash: one sector of its own, 63 of them at the most (Ferrite's RT-950 has room for
//! 2032). Kept off it as nothing: a radio without a receiver never writes here.
//!
//! **Where:** 0x0D5000-0x0D5FFF ([`crate::flashmap`]), blank in both dumps of this radio and named by no firmware (docs/HARDWARE.md). The first
//! waypoint writes the head, on a blank sector (or one whose head was cut short); anything else there is left alone.
//!
//! **A slot** (64 bytes, the first is the head): the state (0xFF empty, 0xFE in use, anything else gone), 'W', a number that counts
//! up, the waypoint as Console has it (LINK-55: the name in 16, the latitude, the longitude, the source), and the sum of all that.
//! A new one goes into an empty slot, its state last; a deleted one's state is cleared. Changing one, and a new one when
//! only deleted slots are left, is the store's own rewrite through its scratch sector: with the power cut at any write the list is
//! the old one or the new one ([crate::store]).
use crate::place::Pos;
use crate::store::{blank, fnv, place, rewrite, Done, Flash, Store, EMPTY, SECTOR, SLOT, SLOTS, USED};
use crate::{App, Screen};
use ferrite_app::data::{Waypoint, WpSrc};
use ferrite_core::link::{Status, ADD, WAYPOINT_LEN};
use ferrite_ui::text::Buf;

pub const WPS: u32 = crate::flashmap::WAYPOINTS.at;
const _: () = assert!(crate::flashmap::WAYPOINTS.room == SECTOR);
pub const MANY: usize = SLOTS - 1;
pub(crate) const HEAD: [u8; 8] = *b"RT880WP\x01";
const REC: usize = 4;
const SUM: usize = REC + WAYPOINT_LEN;
const LEN: usize = SUM + 4;
type Slot = [u8; SLOT];

/// What a key asked for, done between two of the main loop's passes ([keep]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Ask {
    /// A waypoint where the fix is.
    Mark,
    /// The one in this slot deleted.
    Gone(u8),
}

fn at(i: usize) -> u32 {
    WPS + (i * SLOT) as u32
}

fn good(b: &Slot) -> bool {
    b[0] == USED && b[1] == b'W' && fnv(0x811C_9DC5, &b[1..SUM]).to_le_bytes() == b[SUM..LEN]
}

fn number(b: &Slot) -> u16 {
    u16::from_le_bytes([b[2], b[3]])
}

fn slot(n: u16, w: &[u8; WAYPOINT_LEN]) -> Slot {
    let mut b = [EMPTY; SLOT];
    (b[0], b[1]) = (USED, b'W');
    b[2..REC].copy_from_slice(&n.to_le_bytes());
    b[REC..SUM].copy_from_slice(w);
    let sum = fnv(0x811C_9DC5, &b[1..SUM]);
    b[SUM..LEN].copy_from_slice(&sum.to_le_bytes());
    b
}

/// LINK-55's record.
pub(crate) fn record(w: &Waypoint) -> [u8; WAYPOINT_LEN] {
    let mut b = [0; WAYPOINT_LEN];
    b[..w.name.len()].copy_from_slice(w.name.as_bytes());
    b[16..20].copy_from_slice(&w.pos.lat.to_le_bytes());
    b[20..24].copy_from_slice(&w.pos.lon.to_le_bytes());
    b[24] = w.src as u8;
    b
}

impl Store {
    fn wp_slot(&self, i: usize, b: &mut Slot) -> bool {
        *b = [0; SLOT];
        self.read_raw(at(i), &mut b[..LEN]) && good(b)
    }

    /// The waypoint in slot `i`.
    #[inline(never)]
    pub fn waypoint(&self, i: u8) -> Option<Waypoint> {
        let mut b = [0; SLOT];
        if !self.wp_slot(i as usize % SLOTS, &mut b) {
            return None;
        }
        let r = &b[REC..SUM];
        let n = r[..16].iter().position(|&c| c == 0).unwrap_or(16);
        let v = |k| i32::from_le_bytes([r[k], r[k + 1], r[k + 2], r[k + 3]]);
        let src = [WpSrc::Marked, WpSrc::Aprs, WpSrc::Link, WpSrc::Grid][r[24] as usize & 3];
        Some(Waypoint { name: Buf::from(&r[..n]), pos: Pos { lat: v(16), lon: v(20) }, src })
    }

    /// The slots in use, the newest first as Ferrite's list and Console's, and how many.
    #[inline(never)]
    pub fn waypoints(&self, out: &mut [u8; MANY]) -> usize {
        let (mut nums, mut n, mut b) = ([0u16; MANY], 0, [0; SLOT]);
        for i in 1..SLOTS {
            if self.wp_slot(i, &mut b) {
                let v = number(&b);
                let mut k = n;
                while k > 0 && nums[k - 1] < v {
                    (nums[k], out[k]) = (nums[k - 1], out[k - 1]);
                    k -= 1;
                }
                (nums[k], out[k]) = (v, i as u8);
                n += 1;
            }
        }
        n
    }
}

/// `w` in slot `i`'s place, or added; without one the slot's is deleted.
fn write(st: &mut Store, i: Option<u8>, w: Option<&[u8; WAYPOINT_LEN]>) -> Done {
    let mut g = st.open()?;
    let (mut free, mut gone, mut top, mut own) = (None, false, 0, 0);
    let mut b = [0; SLOT];
    for k in 1..SLOTS {
        g.read(at(k), &mut b);
        if blank(&b) {
            free = free.or(Some(k));
        } else if good(&b) {
            top = top.max(number(&b));
            if i == Some(k as u8) {
                own = number(&b);
            }
        } else {
            gone = true;
        }
    }
    g.read(WPS, &mut b);
    if b[..8] != HEAD {
        // a head cut short: some of its bits still to be cleared
        let ours = !gone && top == 0 && blank(&b[8..]) && b.iter().zip(HEAD).all(|(&x, h)| x & h == h);
        if !ours {
            return Err("0x0D5000 holds something else");
        }
        g.program(WPS, &HEAD)?;
    }
    match (i, w) {
        (Some(i), None) => g.program(at(i as usize), &[0]),
        (None, None) => Ok(()),
        (None, Some(w)) if free.is_some() => place(&mut g, at(free.unwrap_or(1)), &slot(top.saturating_add(1), w)[..LEN]),
        (None, Some(_)) if !gone => Err("63 waypoints: delete one"),
        (i, Some(w)) => {
            let mut new = Some(slot(if i.is_some() { own } else { top.saturating_add(1) }, w));
            rewrite(&mut g, WPS, &HEAD, &mut |k, b| {
                if !good(b) {
                    *b = [EMPTY; SLOT];
                }
                if i.map_or(blank(b), |i| i as usize == k) {
                    *b = new.take().unwrap_or(*b);
                }
            })
        }
    }
}

/// The link's write (LINK-55), checked as Ferrite's (its link/lists.rs): at an index of the list, the newest first; past it ([ADD]) a
/// new one; an empty record deletes.
#[inline(never)]
pub(crate) fn put(app: &mut App, idx: u16, rec: &[u8]) -> Result<(), (Status, &'static str)> {
    let mut l = [0; MANY];
    let n = app.store.waypoints(&mut l);
    let i = match idx {
        ADD if rec.is_empty() => return Err((Status::BadArg, "")),
        ADD => None,
        i => Some(*l[..n].get(i as usize).ok_or((Status::NotFound, ""))?),
    };
    let r: Option<&[u8; WAYPOINT_LEN]> = if rec.is_empty() { None } else { Some(rec.try_into().map_err(|_| (Status::BadArg, ""))?) };
    if let Some(r) = r {
        let len = r[..16].iter().position(|&c| c == 0).unwrap_or(16);
        let v = |k: usize| i32::from_le_bytes([r[k], r[k + 1], r[k + 2], r[k + 3]]).unsigned_abs();
        let why = if len == 0 || r[..len].iter().any(|c| !(b' '..=b'~').contains(c)) || r[len..16].iter().any(|&c| c != 0) {
            "name: 1 to 16 printable characters"
        } else if v(16) > 900_000_000 || v(20) > 1_800_000_000 {
            "position: latitude -90 to 90, longitude -180 to 180"
        } else if r[24] > 3 {
            "source: 0 marked, 1 APRS, 2 link, 3 grid"
        } else {
            ""
        };
        if !why.is_empty() {
            return Err((Status::Invalid, why));
        }
        // as it is already: nothing written
        if i.and_then(|i| app.store.waypoint(i)).is_some_and(|w| record(&w) == *r) {
            return Ok(());
        }
    }
    let page = app.nav[..app.depth].iter().position(|k| k.s == Screen::Waypoints);
    let on = page.and_then(|k| l[..n].get(app.nav[k].sel as usize).copied());
    write(&mut app.store, i, r).map_err(|e| (Status::Invalid, e))?;
    // the pages open stay with the waypoint they are of, wherever in the list it is now; gone, to the list; "MENU again" was for before
    if let (Some(k), Some(on)) = (page, on) {
        let n = app.store.waypoints(&mut l);
        match l[..n].iter().position(|&i| i == on) {
            Some(at) => app.nav[k].sel = at as u16,
            None => (app.depth, app.full, app.nav[k].sel) = (k + 1, true, app.nav[k].sel.min(n.saturating_sub(1) as u16)),
        }
    }
    (app.live_dirty, app.part, app.gps.sure) = (true, true, false);
    Ok(())
}

/// What a key asked for.
#[inline(never)]
pub(crate) fn keep(app: &mut App) {
    let Some(ask) = app.gps.ask.take() else { return };
    let r = match ask {
        Ask::Gone(i) => write(&mut app.store, Some(i), None).map(|()| ("Deleted", "the waypoint")),
        // GPS-10: at a fix, never at the fixed position standing in for one (GPS-3)
        Ask::Mark => match app.fix().map(|f| Pos { lat: f.lat, lon: f.lon }) {
            None => Err("no GPS fix"),
            Some(pos) => {
                let n = app.store.waypoints(&mut [0; MANY]) as u32 + 1;
                let mut name = Buf::<16>::from(b"Marked ");
                let _ = ufmt::uwrite!(name, "{}", n);
                write(&mut app.store, None, Some(&record(&Waypoint { name, pos, src: WpSrc::Marked }))).map(|()| ("Waypoint marked", "here"))
            }
        },
    };
    match r {
        Ok((a, b)) => app.note(a, b),
        Err(why) => app.note("Not done", why),
    }
    app.part = true;
}
