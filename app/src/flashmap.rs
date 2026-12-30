//! Where everything of this firmware's is on the SPI flash: the one list ([AREAS]). Every other module takes its addresses from
//! here, and so do the radio's driver ([may_write]) and the build (tools/pages.py compares the pages' and the fonts' places with
//! the installers', tools/rt880_slot.py).
//!
//! **The owner's data** is in 0x0D2000-0x0FFFFF: what the firmware itself writes, through the store's guard ([owned]).
//!
//! **What an install writes** is in one block, 0x343000 up (v0.106): the pages, then the fonts and the help words. After
//! them is the owner's boot picture (v0.107), which Console or tools/rt880_picture.py sends over the same link. Stock's voice prompts are at 0x352000-0x3DCFFF, so its own firmware has no voice until they are put back
//! from a backup; an installer asks before it replaces them (tools/rt880_flash.py). 0x3D1000-0x3FEFFF is spare: nothing writes it.
//!
//! **Before that** the pages were in three places (0x3DD000, 0x343000, 0x0C6000) and the fonts at 0x0F4000. What an older version
//! left there stays, so going back to it needs little written again. No version from v0.106 on writes or reads it.
pub const SECTOR: u32 = 0x1000;

/// Who writes an area.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum By {
    /// The firmware itself, through the store's guard.
    Store,
    /// An install, or who sends the boot picture: over the link (`DATA_WRITE`).
    Install,
    /// Nobody: only read, or kept for what is to come.
    Nobody,
}

pub struct Area {
    pub what: &'static str,
    pub at: u32,
    pub room: u32,
    pub by: By,
}

impl Area {
    pub const fn end(&self) -> u32 {
        self.at + self.room
    }

    /// Whether `len` bytes at `a` are all in it.
    pub const fn has(&self, a: u32, len: u32) -> bool {
        a >= self.at && a.saturating_add(len) <= self.end()
    }
}

const fn area(what: &'static str, at: u32, sectors: u32, by: By) -> Area {
    Area { what, at, room: sectors * SECTOR, by }
}

pub const POSITIONS: Area = area("the channels' positions", 0x0D_2000, 2, By::Store);
pub const PRESETS: Area = area("the range presets, HF mode's memory", 0x0D_4000, 1, By::Store);
pub const WAYPOINTS: Area = area("the waypoints", 0x0D_5000, 1, By::Store);
/// The meta sector, the scratch sector and 16 of channels.
pub const STORE: Area = area("the settings, the zones, the channels", 0x0D_8000, 18, By::Store);
pub const MESSAGES: Area = area("the APRS messages", 0x0E_A000, 4, By::Store);
pub const SATS: Area = area("the satellites", 0x0E_E000, 2, By::Store);
pub const EVENTS: Area = area("the event log", 0x0F_0000, 2, By::Store);
pub const SLOTS_LOG: Area = area("the slots' log", 0x0F_2000, 2, By::Store);
pub const APRS: Area = area("what APRS keeps", 0x0F_C000, 2, By::Store);
pub const DECODED: Area = area("what the decoders heard", 0x0F_E000, 2, By::Store);
pub const PAGES: Area = area("the pages, the text fonts", 0x34_3000, 0x60, By::Install);
pub const FONTS: Area = area("the names' fonts, the help words", 0x3A_3000, 8, By::Install);
pub const PICTURE: Area = area("the boot picture", 0x3A_B000, 0x26, By::Install);

/// All of them, by address.
pub const AREAS: [Area; 13] = [POSITIONS, PRESETS, WAYPOINTS, STORE, MESSAGES, SATS, EVENTS, SLOTS_LOG, APRS, DECODED, PAGES, FONTS, PICTURE];

/// The factory calibration, both copies.
pub const CALIBRATION: Area = area("the calibration", 0, 2, By::Nobody);
/// Stock's SSB patch, only read ([`crate::ssb`]).
pub const SSB_PATCH: Area = area("the SSB patch", 0x12_6000, 4, By::Nobody);
/// What none of [AREAS] may touch: the calibration and what follows it (stock's settings and channels, nicFW's); two sectors stock uses;
/// its pictures, its fonts and the SSB patch; the flash's last sector (docs/HARDWARE.md).
const OTHERS: [(u32, u32); 4] = [(0, 0x0C_6000), (0x0D_6000, 0x0D_8000), (0x10_0000, 0x34_3000), (0x3F_F000, 0x40_0000)];

/// Whether a list is one the firmware may have: each in its order and past the one before, some room, none in [OTHERS].
pub const fn sound(list: &[Area]) -> bool {
    let (mut k, mut from) = (0, 0);
    while k < list.len() {
        let (at, room) = (list[k].at, list[k].room);
        if at < from || at % SECTOR != 0 || room == 0 || room % SECTOR != 0 || at >= 0x40_0000 || room > 0x40_0000 - at {
            return false;
        }
        let mut i = 0;
        while i < OTHERS.len() {
            if at < OTHERS[i].1 && OTHERS[i].0 < at + room {
                return false;
            }
            i += 1;
        }
        from = at + room;
        k += 1;
    }
    true
}

const _: () = {
    assert!(sound(&AREAS), "two areas overlap, or one is in the calibration's or in stock's data");
    assert!(OTHERS[0].0 == CALIBRATION.at && CALIBRATION.end() <= OTHERS[0].1);
    assert!(OTHERS[2].0 <= SSB_PATCH.at && SSB_PATCH.end() <= OTHERS[2].1 && crate::ssb::LEN as u32 <= SSB_PATCH.room);
};

/// The areas `by` writes, those that touch as one: `N` of them.
const fn runs<const N: usize>(by: By) -> [(u32, u32); N] {
    let (mut out, mut n, mut k) = ([(0, 0); N], 0, 0);
    while k < AREAS.len() {
        let a = &AREAS[k];
        if a.by as u8 == by as u8 {
            if n > 0 && out[n - 1].1 == a.at {
                out[n - 1].1 = a.end();
            } else {
                out[n] = (a.at, a.end());
                n += 1;
            }
        }
        k += 1;
    }
    assert!(n == N, "runs' count");
    out
}

static OWNED: [(u32, u32); 3] = runs(By::Store);
const INSTALLED: [(u32, u32); 1] = runs(By::Install);

/// The flash the store writes, and nothing else does.
pub fn owned(a: u32, len: u32) -> bool {
    let end = a.saturating_add(len);
    OWNED.iter().any(|r| a >= r.0 && end <= r.1)
}

/// What is written over the link: an install's, and the boot picture.
pub fn installed(a: u32, len: u32) -> bool {
    a >= INSTALLED[0].0 && a.saturating_add(len) <= INSTALLED[0].1
}

/// All that may be erased and programmed: for the radio's driver.
pub fn may_write(a: u32, len: u32) -> bool {
    owned(a, len) || installed(a, len)
}
