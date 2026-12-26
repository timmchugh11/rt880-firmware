//! Whether the image in the slot is whole: its CRC-32 against the one its trailer has (tools/rt880_slot.py). An install that stopped
//! near its end leaves an image that starts, with its last functions, constants or first values missing. Such a one never transmits:
//! `Rx::tx_on` refuses, and so does the guard of the BK4819s' registers. It says "Install again" (app/src/hello.rs), and answers the
//! installer as ever.
//!
//! One that stopped earlier leaves an image that can't run at all: [first] sees that before anything of it does, says the same by itself and
//! starts the stock bootloader's update, which waits for the installer's Recover. All of [first] is at the image's very start
//! (tools/pages.py puts it there), so only a stop in the first few blocks leaves the radio dark; PTT held at power on does the same
//! as ever, and whatever is in the slot.
use super::*;

const SLOT: u32 = 0x0800_2800;
/// "RT880SLT", the slot's address, the raw image's length, the CRC-32 of all before, the version.
const TRAILER: u32 = 0x0803_FFE0;

/// False until [check] has found it whole. In the memory that the start clears: nothing an image lacks can make it true.
static WHOLE: AtomicBool = AtomicBool::new(false);

#[inline(always)]
pub fn whole() -> bool {
    WHOLE.load(Relaxed)
}

/// Once, before anything can be keyed: 246 KB, a byte at a time through a table that is made for it.
#[inline(never)]
#[optimize(speed)]
pub fn check() {
    let mut t = [0u32; 256];
    for (i, t) in t.iter_mut().enumerate() {
        *t = (0..8).fold(i as u32, |c, _| c >> 1 ^ (c & 1).wrapping_neg() & 0xEDB8_8320);
    }
    let c = (SLOT..TRAILER).step_by(4).fold(!0u32, |c, a| (0..4).fold(c ^ rd(a), |c, _| t[c as u8 as usize] ^ c >> 8));
    WHOLE.store(!c == rd(TRAILER + 16), Relaxed);
}

extern "C" {
    static __veneer_limit: u32; // the linker's end of all that is in the flash (tools/pages.py checks that it is)
}

/// The image's last block was never written: the bootloader erases the slot, then writes it from the start.
#[inline(always)]
fn missing() -> bool {
    let end = addr_of!(__veneer_limit) as u32;
    ((end - 1 & !1023)..end).step_by(4).all(|a| rd(a) == !0)
}

/// The first of this firmware to run, before the RAM is set up: nothing here may use a static but this file's constants.
pub extern "C" fn first() {
    if missing() {
        say_so();
        start_loader()
    }
}

/// The letters below, five columns each, the top in bit 0.
const LETTERS: &[u8; 36] = b" ',-.:?ACHINPRTacdefghilmnorstuvwyb/";
static COLUMNS: [[u8; 5]; 36] = [
    [0, 0, 0, 0, 0],
    [0, 5, 3, 0, 0],
    [0, 0x50, 0x30, 0, 0],
    [8, 8, 8, 8, 8],
    [0, 0x60, 0x60, 0, 0],
    [0, 0x36, 0x36, 0, 0],
    [2, 1, 0x51, 9, 6],
    [0x7E, 0x11, 0x11, 0x11, 0x7E],
    [0x3E, 0x41, 0x41, 0x41, 0x22],
    [0x7F, 8, 8, 8, 0x7F],
    [0, 0x41, 0x7F, 0x41, 0],
    [0x7F, 4, 8, 0x10, 0x7F],
    [0x7F, 9, 9, 9, 6],
    [0x7F, 9, 0x19, 0x29, 0x46],
    [1, 1, 0x7F, 1, 1],
    [0x20, 0x54, 0x54, 0x54, 0x78],
    [0x38, 0x44, 0x44, 0x44, 0x20],
    [0x38, 0x44, 0x44, 0x48, 0x7F],
    [0x38, 0x54, 0x54, 0x54, 0x18],
    [8, 0x7E, 9, 1, 2],
    [0x0C, 0x52, 0x52, 0x52, 0x3E],
    [0x7F, 8, 4, 4, 0x78],
    [0, 0x44, 0x7D, 0x40, 0],
    [0, 0x41, 0x7F, 0x40, 0],
    [0x7C, 4, 0x18, 4, 0x78],
    [0x7C, 8, 4, 4, 0x78],
    [0x38, 0x44, 0x44, 0x44, 0x38],
    [0x7C, 8, 4, 4, 8],
    [0x48, 0x54, 0x54, 0x54, 0x20],
    [4, 0x3F, 0x44, 0x40, 0x20],
    [0x3C, 0x40, 0x40, 0x20, 0x7C],
    [0x1C, 0x20, 0x40, 0x20, 0x1C],
    [0x3C, 0x40, 0x30, 0x40, 0x3C],
    [0x0C, 0x50, 0x50, 0x50, 0x3C],
    [0x7F, 0x48, 0x44, 0x44, 0x38],
    [0x20, 0x10, 8, 4, 2],
];
/// Two sizes: 13 letters to a line, then 20.
static TEXT: [&[u8]; 11] = [
    b"Install again",
    b"",
    b"This firmware isn't",
    b"whole: an install",
    b"was cut short.",
    b"",
    b"Choose Recover in",
    b"Console, or run",
    b"--recover on the PC.",
    b"No answer? Hold PTT",
    b"and switch on.",
];

fn wait(ms: u32) {
    let (t0, mut n) = (rd(CYCCNT), 0);
    // (8 MHz; the second is for a counter that doesn't run)
    while rd(CYCCNT).wrapping_sub(t0) < ms * 8000 && n < ms * 2000 {
        n += 1;
    }
}

/// A byte to the panel.
fn put(v: u8, data: bool) {
    LCD_DC.set(data);
    LCD_CS.set(false);
    wr(SPI1 + 0x0C, v as u32);
    while rd(SPI1 + 0x08) & 1 << 1 == 0 {}
    while rd(SPI1 + 0x08) & 1 << 7 != 0 {}
    LCD_CS.set(true);
}

fn window(x: u32, y: u32, w: u32, h: u32) {
    for (c, a, n) in [(0x2A, x, w), (0x2B, y, h)] {
        put(c, false);
        for v in [a, a + n - 1] {
            put((v >> 8) as u8, true);
            put(v as u8, true);
        }
    }
    put(0x2C, false);
}

#[inline(never)]
fn say_so() {
    clocks();
    modify(CRM_AHBEN1, 0, 0b10_1111); // GPIO A, B, C, D, F
    modify(CRM_APB2EN, 0, 1 << 12); // SPI1
    pins_safe();
    LCD_BL.output(false);
    for p in [LCD_CS, LCD_DC, LCD_RST] {
        p.output(true);
    }
    LCD_SCK.mux(5);
    LCD_MOSI.mux(5);
    spi_init(SPI1, 0);
    // as Lcd::init
    LCD_RST.set(false);
    wait(10);
    LCD_RST.set(true);
    wait(120);
    for (c, d, ms) in [(0x01, None, 150), (0x11, None, 120), (0x3A, Some(0x55), 0), (0x36, Some(0), 0), (0x13, None, 0), (0x29, None, 50)] {
        put(c, false);
        if let Some(d) = d {
            put(d, true);
        }
        wait(ms);
    }
    window(0, 0, 240, 320);
    for _ in 0..240 * 320 * 2 {
        put(0, true);
    }
    let mut y = 24;
    for (i, line) in TEXT.iter().enumerate() {
        let k = if i == 0 { 3 } else { 2 };
        for (n, c) in line.iter().enumerate() {
            let g = LETTERS.iter().position(|l| l == c).unwrap_or(0);
            window(3 + 6 * k * n as u32, y, 6 * k, 8 * k);
            for p in 0..48 * k * k {
                let (col, row) = (p % (6 * k) / k, p / (6 * k) / k);
                let on = COLUMNS[g % COLUMNS.len()].get(col as usize).is_some_and(|b| b >> row & 1 != 0);
                put(if on { 0xFF } else { 0 }, true);
                put(if on { 0xFF } else { 0 }, true);
            }
        }
        y += if line.is_empty() { 12 } else { 11 * k };
    }
    LCD_BL.output(true);
}
