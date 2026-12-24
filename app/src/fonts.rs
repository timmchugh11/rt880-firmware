//! The channel names' large fonts (NAME_26 and NAME_22) and the frequencies' large digits ([`crate::digits`]): their
//! pixels, 22 KB, on the SPI flash instead of in the firmware. The part is Ferrite's own (`ferrite_core::part::NAMES`: a
//! header with the build it is for, its length and its CRC-32, then the pixels), and Ferrite's code reads and draws it
//! (`ferrite_ui::names`); only its place is the RT-880's, since Ferrite's own (0x280000) holds stock data here.
//!
//! **Checked** whole at the start ([`mount`]) and after an install ([`good`]), not at each draw. Without a good part
//! (none there, damaged, another build's, one being written) names draw in the title font and digits in DIG_17, never
//! blank. The names come first, as Ferrite has them, so v0.67 to v0.69 take this part too; theirs has no digits, and here
//! it is good for its names alone.
//!
//! **Installed** over the link: `DATA_WRITE` takes this area alone (link.rs), and [`ASK`] says what the radio has.
//! `tools/build.py` puts the part after the slot image in the one file that is installed.
use crate::{digits, helptext};
use crate::store::{owned, EV, LOG_END, REGION, SECTOR, STORE_END};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use ferrite_core::part::{self, NAMES};

/// The part's area: blank in both dumps of this radio, and no stock, nicFW or fagci address (docs/HARDWARE.md).
pub const AREA: u32 = 0x0F_4000;
pub const AREA_END: u32 = AREA + ROOM;
/// As much as Ferrite's own slot for it.
pub const ROOM: u32 = NAMES.slot.end - NAMES.slot.start;

const _: () = {
    assert!(AREA % SECTOR == 0 && ROOM % SECTOR == 0 && ROOM == 0x8000);
    assert!(REGION.start <= AREA && AREA_END <= REGION.end, "inside the free region: not the calibration, nor stock's");
    assert!(STORE_END <= EV && EV < LOG_END && LOG_END <= AREA, "after the store and its logs");
    // and as the guards have it: no byte is both the store's and the fonts'
    let mut a = REGION.start;
    while a < REGION.end {
        assert!(!(owned(a, SECTOR) && ours(a, SECTOR)));
        a += SECTOR;
    }
};

/// Whether `len` bytes at `a` are the fonts' area's.
pub const fn ours(a: u32, len: u32) -> bool {
    a >= AREA && a.saturating_add(len) <= AREA_END
}

/// `DATA_READ`'s op for the fonts (not Ferrite's; a firmware with its pixels built in answers "bad argument"): the
/// op alone; the answer is 1 when the part is good, names, digits and help texts, the area's address and size (u32 each), the build
/// it must be for (16 bytes, 0-filled).
pub const ASK: u8 = 0x80;

/// What an image says about its fonts: this, then the build its part must be for. tools/rt880_slot.py and Console look
/// for it; an image without it has the pixels built in.
const MARK: [u8; 8] = *b"RT880FNT";
#[used]
static WANT: [u8; 24] = {
    let (mut w, b, mut k) = ([0u8; 24], ferrite_core::BUILD.as_bytes(), 0);
    while k < 8 {
        w[k] = MARK[k];
        k += 1;
    }
    k = 0;
    while k < b.len() && k < 16 {
        w[8 + k] = b[k];
        k += 1;
    }
    w
};

/// The area has been written since it was last checked: nothing is read from it until it is checked again.
static STALE: AtomicBool = AtomicBool::new(false);
/// The part is good and has this firmware's digits after its names, and its help texts after those.
static DIGITS: AtomicBool = AtomicBool::new(false);
static TEXTS: AtomicBool = AtomicBool::new(false);

/// Where Ferrite's address `a` is on this radio's flash, for the reader: the part's own place alone, so no other of
/// Ferrite's parts is looked for in the stock data.
pub fn at(a: u32, len: usize) -> Option<u32> {
    let off = a.checked_sub(NAMES.slot.start)?;
    (!STALE.load(Relaxed) && ours(AREA.checked_add(off)?, len as u32)).then_some(AREA + off)
}

/// The reader set (each place [`at`] gives, off the flash) and the part checked.
pub fn mount(read: part::ReadFn) {
    part::set_reader(read);
    check();
}

fn check() {
    STALE.store(false, Relaxed);
    part::mount();
    let has = |at, stamp| {
        let mut b = [0; 4];
        part::read_body(&NAMES, at, &mut b) && b == stamp
    };
    DIGITS.store(has(digits::STAMP_AT, digits::STAMP), Relaxed);
    TEXTS.store(has(helptext::STAMP_AT, helptext::STAMP), Relaxed);
}

/// About to be written: what was there no longer counts.
pub(crate) fn changing() {
    if !STALE.swap(true, Relaxed) {
        part::mount(); // reads nothing now: every part is "not good"
        DIGITS.store(false, Relaxed);
        TEXTS.store(false, Relaxed);
    }
}

/// Whether names and digits have their fonts and the help box its words; after a write, the part checked first (the second is true then: draw again).
pub(crate) fn good() -> (bool, bool) {
    let again = STALE.load(Relaxed);
    if again {
        check();
    }
    (digits() && texts(), again)
}

/// Whether the digits are there; the names are too then.
pub fn digits() -> bool {
    DIGITS.load(Relaxed)
}

/// Whether the help texts are there.
pub(crate) fn texts() -> bool {
    TEXTS.load(Relaxed)
}

/// Digits, or names too, draw in a plain font, or the help box is empty: no good part, or an older one, on a radio that
/// needs one.
pub(crate) fn missing() -> bool {
    !(digits() && texts()) && ferrite_ui::names::from_part(&ferrite_ui::assets::NAME_26)
}

/// The build this firmware's part must be for.
pub(crate) fn want() -> &'static [u8] {
    &WANT[8..]
}
