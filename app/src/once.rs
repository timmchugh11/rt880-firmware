//! One digit for one tone. The chip's DTMF detector reports a tone when it finds it, and once in a while the same one again (seen
//! 8 ms after the first report, in a tone of 100 ms: 27 December, `226A#` for `26A#` the day before). Two
//! presses of one key can't be told from that by the code alone, but by the time: a tone and its pause are 93 ms together at
//! the least by ITU-T Q.24's table, and 100 ms from this radio at its fastest (0 8 5 3, 50 ms). So the same digit again on the
//! same frequency sooner than [`SAME_MS`] is the same tone.

/// The same digit again within this: the same tone.
pub const SAME_MS: u32 = 80;

#[derive(Clone, Copy, Default)]
pub struct Once {
    /// The last digit that counted: its code and frequency, and the earliest it can have come (the look before the one that
    /// found it). A loop held up by a drawing sees a digit late, the next one in time: without that, two presses would look
    /// nearer to each other than they were.
    last: Option<(u8, u32, u32)>,
}

impl Once {
    pub const NEW: Once = Once { last: None };

    /// A report of `code` on `freq`, seen at `now`; the chip was last looked at at `before`. Whether it counts. One that doesn't
    /// moves nothing on: the next press is measured from the tone's first report.
    pub fn counts(&mut self, code: u8, freq: u32, before: u32, now: u32) -> bool {
        if self.last.is_some_and(|(c, f, at)| (c, f) == (code, freq) && now.wrapping_sub(at) < SAME_MS) {
            return false;
        }
        self.last = Some((code, freq, before));
        true
    }
}
