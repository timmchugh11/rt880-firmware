//! The owner's boot picture (Ferrite's BOOT-20; its layout is [`ferrite_core::bootpic`]): 240 x 320 on the SPI flash, sent by
//! Console or tools/rt880_picture.py, shown at the start with Boot screen (0 7 3 3) at Picture ([`crate::hello`]).
//!
//! **Its place** is the RT-880's own, [`AT`]; all else is Ferrite's: a part's header ("FPIC", the body's length and CRC-32), the
//! body's head, then the rows in RGB565, low byte first. The sender writes the body first, reads it back, and writes the header
//! last: a transfer cut anywhere leaves no picture.
//!
//! **Shown** a strip at a time, one in each pass of the main loop, so that the receiver, the keys and the cable run under it. The CRC is
//! known with the last one, and the display is dark until then ([`App::painting`]; the radio's main loop puts the light on): of a picture that
//! isn't whole nothing is ever seen, the logo is drawn over it first.
use crate::draw::AnyPanel;
use crate::flashmap;
use crate::store::Store;
use crate::App;
use ferrite_core::bootpic as pic;
use ferrite_core::layout::BOOT_PICTURE;
use ferrite_core::part;
use ferrite_ui::panel::{Panel, H, W};

/// Where it is ([`crate::flashmap`]).
pub const AT: u32 = flashmap::PICTURE.at;
/// As much as Ferrite's own slot for it: 38 sectors.
pub const ROOM: u32 = flashmap::PICTURE.room;
const _: () = assert!(ROOM == BOOT_PICTURE.end - BOOT_PICTURE.start);

/// `DATA_READ`'s op for it, alone: 1 when a good picture is stored, else 0, then its place and its room (u32 each). A firmware
/// without one answers "bad argument".
pub const ASK: u8 = 0x83;

/// The place and the room, as [`ASK`] answers them.
pub(crate) static WHERE: [u8; 8] = {
    let ([a, b, c, d], [e, f, g, h]) = (AT.to_le_bytes(), ROOM.to_le_bytes());
    [a, b, c, d, e, f, g, h]
};

/// Whether `len` bytes at `a` are the picture's.
pub const fn ours(a: u32, len: u32) -> bool {
    flashmap::PICTURE.has(a, len)
}

/// Ferrite's address `a` on this radio's flash.
const fn here(a: u32) -> u32 {
    a - BOOT_PICTURE.start + AT
}

/// The body's length.
const BODY: u32 = pic::HEAD as u32 + 2 * (W * H) as u32;
/// Where the CRC-32 is in the part's header.
const CRC: usize = part::HEADER - 4;
/// What a stored one begins with, its CRC-32 aside: Ferrite's two headers, for this screen.
static HEADS: [u8; part::HEADER + pic::HEAD] = {
    let mut h = [0u8; part::HEADER + pic::HEAD];
    let ([m0, m1, m2, m3], [f0, f1]) = (pic::KIND.magic, part::FORMAT.to_le_bytes());
    let ([n0, n1, n2, n3], [w0, w1], [h0, h1]) = (BODY.to_le_bytes(), (W as u16).to_le_bytes(), (H as u16).to_le_bytes());
    (h[0], h[1], h[2], h[3], h[4], h[5]) = (m0, m1, m2, m3, f0, f1);
    (h[24], h[25], h[26], h[27]) = (n0, n1, n2, n3);
    (h[32], h[34], h[35], h[36], h[37]) = (1, w0, w1, h0, h1);
    h
};

/// One is stored, by its headers (BOOT-20.2): the CRC-32 its body must have. They are written last. (As ferrite_core::bootpic::stored, in half
/// the code.)
#[inline(never)]
pub(crate) fn stored(s: &Store) -> Option<u32> {
    let mut b = [0u8; HEADS.len()];
    s.read_raw(AT, &mut b);
    let crc = u32::from_le_bytes([b[CRC], b[CRC + 1], b[CRC + 2], b[CRC + 3]]);
    b[CRC..part::HEADER].fill(0);
    (b == HEADS).then_some(crc)
}

/// The CRC-32 of `len` bytes of the SPI flash at `at`.
#[inline(never)]
pub(crate) fn sum(s: &Store, at: u32, len: u32) -> u32 {
    crate::overlay::crc32(|a, b| s.read_raw(a, b), at, len)
}

/// The stored one is whole, all of it read: 0.35 s.
pub(crate) fn good(s: &Store) -> bool {
    stored(s).is_some_and(|crc| sum(s, AT + part::HEADER as u32, BODY) == crc)
}

/// [`App::pic`]: none, or the strip to draw next, counted from 1; past the last, all of it is there and good.
pub(crate) const NO: u8 = 0;
pub(crate) const FIRST: u8 = 1;
pub(crate) const DRAWN: u8 = FIRST + STRIPS;
/// Rows in a strip.
const ROWS: u16 = 10;
const STRIPS: u8 = (H as u16 / ROWS) as u8;
const _: () = assert!(H as u16 % ROWS == 0);

/// The next strip, read and drawn. From a page (overlay.rs).
#[inline(never)]
pub(crate) fn strip(app: &App, lcd: &mut AnyPanel<'_>) {
    const N: usize = 80; // pixels at a time
    let k = app.pic.get();
    let y = (k - FIRST) as u16 * ROWS;
    lcd.window(0, y as i32, W - 1, (y + ROWS) as i32 - 1);
    let mut crc = if k == FIRST { part::crc32(0, &pic::head(W as u16, H as u16)) } else { app.pic_crc.get() };
    for n in 0..ROWS as u32 * W as u32 / N as u32 {
        let mut b = [0u8; 2 * N];
        app.store.read_raw(here(pic::row_addr(W as u16, y)) + n * b.len() as u32, &mut b);
        crc = part::crc32(crc, &b);
        let px: [u16; N] = core::array::from_fn(|i| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]));
        lcd.push_buf(&px);
    }
    app.pic_crc.set(crc);
    app.pic.set(if k + 1 == DRAWN && stored(&app.store) != Some(crc) { NO } else { k + 1 });
}
