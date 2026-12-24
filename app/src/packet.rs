//! Packets out of the receive audio (docs/APRS.md): Ferrite's Bell 202 demodulator and HDLC deframer, without its FX.25.
//!
//! In: the ADC's samples of the speaker line, 24 kHz, as [`crate::listen`] has them; pairs are added (12 kHz: ten samples a
//! bit). The radio side runs it from its lowest interrupt, whatever the squelch says: the chip's squelch takes 0.15 s to
//! open, which is the start of a packet, and doesn't open at all for a weak one (measured 2026-12-24).
use crate::listen::{CHUNK, SAMPLE_HZ};
use ferrite_core::audio::uafsk::fsk::{Config, Fsk, BELL202};
use ferrite_core::audio::uafsk::hdlc::Deframer;

/// The longest frame, without its check bytes.
pub const FRAME_MAX: usize = 328;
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
