//! The squelch's second check (v0.58). BK-A's own squelch weighs strength, noise and clicks, but not always: with a
//! strong signal near, on another channel, it raises REG_0C bit 5 and opens whatever its noise limit says (measured
//! on a radio: a handheld in the room on PMR 1 opened PMR 8, 87.5 kHz off, and a channel 3 MHz off,
//! noise 68-74 against a limit of 38; bit 5 up in every such opening and in no real call, whose noise was 10-20).
//! So an opening needs the noise under the level's limit, and from bit 5 until the chip's squelch shuts the noise
//! decides alone. FM and NFM: in AM the chip's squelch is taken as it is.

/// REG_0C: the squelch open; a strong signal near that isn't this channel's.
pub const OPEN: u16 = 1 << 1;
pub const NEAR: u16 = 1 << 5;
/// The noise limit's ceiling with bit 5 up: under a quiet channel's own noise (53-62), over a usable signal's.
const NEAR_MAX: u8 = 45;
/// Good readings in a row that open it with bit 5 up, at least this far apart; and how long without one shuts it.
const GOOD: u8 = 3;
const APART_MS: u32 = 4;
const LOST_MS: u32 = 80;

/// REG_4E's upper byte, the squelch's delays, in a scan and in a look at another slot: open at once.
pub const SCAN_OPEN_DELAY: u16 = 0x4200;

/// The chip's own REG_4E as it is set up, at the start and after each transmission. It is set up again then, not reset: after an
/// over begun in a scan or on a look, `read` still has the scan's delay, and what was known before stays (`was`).
pub fn own_delay(read: u16, was: u16) -> u16 {
    if read & 0xFF00 == SCAN_OPEN_DELAY { was } else { read }
}

#[derive(Clone, Copy, Default)]
pub struct Gate {
    /// Bit 5 seen since the chip's squelch last shut.
    near: bool,
    open: bool,
    good: u8,
    /// The last reading that counted, and the last good one.
    at: u32,
    good_at: u32,
}

impl Gate {
    pub const NEW: Gate = Gate { near: false, open: false, good: 0, at: 0, good_at: 0 };

    /// Another frequency: from the start.
    pub fn retuned(&mut self) {
        *self = Gate::NEW;
    }

    /// REG_0C as the receive loop should take it: bit 1 cleared while the noise says there is nothing to hear.
    /// `limit`: the level's noise limit (REG_4F's close one); None for AM and an open squelch (level 0), left alone.
    /// `noise`: REG_65, read only when it is needed.
    pub fn step(&mut self, now: u32, st: u16, limit: Option<u8>, noise: impl FnOnce() -> u8) -> u16 {
        let Some(limit) = limit else {
            *self = Gate::NEW;
            return st;
        };
        if st & NEAR != 0 {
            self.near = true;
        }
        if st & OPEN == 0 {
            (self.open, self.good) = (false, 0);
            if st & NEAR == 0 {
                self.near = false;
            }
            return st;
        }
        if self.near {
            if self.good == 0 || now.wrapping_sub(self.at) >= APART_MS {
                self.at = now;
                if noise() <= limit.min(NEAR_MAX) {
                    self.good_at = now;
                    self.good = (self.good + 1).min(GOOD);
                    self.open |= self.good >= GOOD;
                } else {
                    self.good = 0;
                    self.open &= now.wrapping_sub(self.good_at) < LOST_MS;
                }
            }
        } else if !self.open {
            self.open = noise() <= limit;
            (self.at, self.good_at) = (now, now);
        } else {
            self.good_at = now;
        }
        if self.open { st } else { st & !OPEN }
    }
}
