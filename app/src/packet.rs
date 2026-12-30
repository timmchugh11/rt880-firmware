//! Packets out of the receive audio (docs/APRS.md): Ferrite's Bell 202 demodulator and HDLC deframer, without its FX.25.
//!
//! In: the ADC's samples of the speaker line, 24 kHz, as [`crate::listen`] has them; pairs are added (12 kHz: ten samples a
//! bit). The radio side runs it from its lowest interrupt, whatever the squelch says: the chip's squelch takes 0.15 s to
//! open, which is the start of a packet, and doesn't open at all for a weak one (measured 2026-12-24).
use crate::listen::{CHUNK, SAMPLE_HZ};
use ferrite_app::aprs_live::uaprs::kiss::{Access, Params};
use ferrite_core::audio::uafsk::fsk::{Config, Fsk, BELL202};
use ferrite_core::audio::uafsk::hdlc::Deframer;

/// The longest frame, without its check bytes.
pub const FRAME_MAX: usize = 328;
/// The one receiver shared with Watch (linktest/tests/aprswatch.rs has what these cost, docs/APRS.md the table): on APRS, quiet, this
/// long before a look at another watched slot. An open packet keeps the receiver until it ends.
pub const APRS_DWELL_MS: u32 = 400;
/// v0.28: a look listens this long after its retune (the chip's squelch needs it to measure and open: one read
/// at the settle missed most carriers), and a toned slot with a carrier longer for its tone.
pub const WATCH_LISTEN_MS: u32 = 120;
/// v0.52, a scan's step with REG_4E's open delay short (bits 13-11 at 0): a carrier opens the squelch 36-45 ms after
/// the retune (63-105 with the delay as the chip starts). Measured on the radio: at squelch 4 and 5 none of 20 quiet
/// channels opened in 300 ms like that; at 2, 19 did, so below 4 a scan listens as Watch does. A look from APRS listens
/// as a scan's step: a third less time away.
pub const SCAN_LISTEN_MS: u32 = 70;
pub const SCAN_FAST_SQ: u8 = 4;

/// Slicers: three guesses at how much weaker the high tone arrives.
const S: usize = 3;
/// One packet's copies from the slicers end within this many samples.
const SAME: u32 = 2000;

pub struct Modem {
    fsk: Fsk<S, 1>,
    frames: [Deframer; S],
    /// Each slicer's last tone, for NRZI.
    mark: [bool; S],
    /// The last frame's check bytes and when, so that it is given once.
    last: Option<(u16, u32)>,
    age: u32,
}

impl Default for Modem {
    fn default() -> Self {
        Modem::new()
    }
}

impl Modem {
    pub fn new() -> Modem {
        let cfg = Config::new(SAMPLE_HZ / 2);
        let mut frames = [const { Deframer::new() }; S];
        frames.iter_mut().for_each(|f| f.set_repair(cfg.repair));
        Modem { fsk: Fsk::new(cfg, BELL202), frames, mark: [false; S], last: None, age: 0 }
    }

    /// [`CHUNK`] raw counts (2 ms). `found` gets each packet once: an AX.25 frame whose check was right.
    /// Built for speed (v0.90): the loop is most of what APRS mode costs the core, 11 % less of it and no larger.
    #[optimize(speed)]
    pub fn chunk(&mut self, raw: &[u16; CHUNK], found: &mut dyn FnMut(&[u8])) {
        for p in raw.chunks_exact(2) {
            let x = ((p[0] as i32 + p[1] as i32 - 4096) * 8).clamp(-32768, 32767) as i16;
            self.age = self.age.wrapping_add(1);
            let Modem { fsk, frames, mark, last, age } = self;
            fsk.push_soft(x, |i, m, margin| {
                let i = i % S;
                let bit = (m == mark[i]) as u8;
                mark[i] = m;
                if let Some((f, fcs)) = frames[i].push_soft(bit, margin.unsigned_abs()) {
                    if !last.is_some_and(|(c, at)| c == fcs && age.wrapping_sub(at) < SAME) {
                        *last = Some((fcs, *age));
                        found(f);
                    }
                }
            });
        }
    }

    /// Packet tones on the channel now: nothing of ours is sent over them, and a watch doesn't look away.
    pub fn busy(&self) -> bool {
        self.fsk.busy()
    }
}

/// When one of ours may go out on a clear channel (APRS-10): Ferrite's dice for each 100 ms of it (p-persistence, 64 in 256), so
/// that radios which waited for the same transmission to end don't all start at once.
pub struct Turn {
    access: Option<Access>,
    dice: u32,
}

impl Default for Turn {
    fn default() -> Self {
        Turn::new()
    }
}

impl Turn {
    pub const fn new() -> Self {
        Turn { access: None, dice: 0 }
    }

    /// Asked again and again while the channel is `busy` or clear: may one go now? `noise`: anything that differs from radio to
    /// radio and from call to call.
    pub fn may(&mut self, now: u32, busy: bool, noise: u32) -> bool {
        self.dice = (self.dice ^ noise).wrapping_mul(0x9E37_79B1).rotate_left(11);
        self.access.get_or_insert_with(Access::default).may_send(&Params::default(), now, busy, (self.dice >> 24) as u8)
    }
}
