//! The BK4819s' start (v0.91, docs/HARDWARE.md, "The chips' reset"): each is reset over its bus at every start, as the maker's
//! firmware does it, then read back. Up to v0.90 neither ever was: this firmware took what the power-on had left in the
//! registers it doesn't write, and on 2026-12-25 that was wrong in 37 of them, the crystal's frequency among them.
//!
//! The values here are what is **compared**, never written: the defaults in the maker's register list (BK4819 V3).

/// What REG_00 reads.
pub const ID: u16 = 0x4819;
/// Resets tried, each held and waited for twice as long as the one before, from [`HOLD_MS`].
pub const TRIES: u8 = 4;
/// The maker's firmware holds it 10 ms.
pub const HOLD_MS: u32 = 10;
/// [`wrong`]'s answer for a chip that doesn't give its ID.
pub const NO_CHIP: u8 = 0xFF;

/// A chip on its bus.
pub trait Chip {
    fn get(&mut self, reg: u8) -> u16;
    /// REG_00 bit 15 set, held for `ms`, cleared, then as long again for the chip to start.
    fn reset(&mut self, ms: u32);
}

/// After a reset: the register, the bits that the maker's list gives a default for, and that default. None of them is ever
/// written by this firmware.
pub const AFTER_RESET: [(u8, u16, u16); 13] = [
    (0x3B, 0xFFFF, 0x5880), // the crystal's frequency, 26 MHz in 5 Hz: the low 16 bits,
    (0x3C, 0xFFC0, 0x4F80), // the high 8, and its range (10: about 26 MHz)
    (0x1A, 0xFF00, 0x5800), // its supply and its drive
    (0x34, 0xFFFF, 0x0000), // the GPIOs plain outputs: the filters' switches, and the PAs'
    (0x35, 0xFFFF, 0x0000),
    (0x10, 0xFFFF, 0x0038), // the AGC's gains (13 and 14 are this firmware's own)
    (0x11, 0xFFFF, 0x025A),
    (0x12, 0xFFFF, 0x037B),
    (0x46, 0x07FF, 0x0050),
    (0x4B, 0x0020, 0x0000), // the transmitted audio's level control on
    (0x50, 0x8000, 0x0000), // the transmitted audio not muted
    (0x79, 0xFFFF, 0x4040),
    (0x7A, 0xF000, 0x8000),
];

/// How many of [`AFTER_RESET`] aren't so; [`NO_CHIP`] when the ID isn't there.
pub fn wrong(c: &mut impl Chip) -> u8 {
    if c.get(0x00) != ID {
        return NO_CHIP;
    }
    AFTER_RESET.iter().filter(|&&(r, m, v)| c.get(r) & m != v).count() as u8
}

/// A start as it went: what was wrong before the first reset, the resets it took, and whether the chip is right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Start {
    pub before: u8,
    pub tries: u8,
    pub ok: bool,
}

/// The chip reset, whatever is in it, until it reads back right: [`TRIES`] times at most.
pub fn start(c: &mut impl Chip) -> Start {
    let mut s = Start { before: wrong(c), tries: 0, ok: false };
    while !s.ok && s.tries < TRIES {
        c.reset(HOLD_MS << s.tries);
        (s.tries, s.ok) = (s.tries + 1, wrong(c) == 0);
    }
    s
}

/// Read before the first reset, to learn how the chip comes up (DEBUG 24): eight that this firmware sets to something else than
/// a reset does (as set: it never lost its power; the default: it reset itself), then eight that it never writes.
pub const SEEN: [u8; 16] = [0x13, 0x14, 0x1E, 0x1F, 0x2A, 0x42, 0x4A, 0x43, 0x10, 0x11, 0x1A, 0x29, 0x3B, 0x3C, 0x50, 0x7B];
