//! Receive audio to Ferrite Console over the cable (v0.59; Ferrite's LINK-13): the ADC's samples of the speaker line
//! (24 kHz, 12 bits about mid-scale) into Ferrite's own stream, 12 kHz µ-law in frames of 16 ms (ferrite-core's
//! rxaudio), at a level its automatic gain keeps (rxlevel). The radio side samples (a timer) and calls [`Listen::chunk`]
//! from its lowest interrupt; a frame goes into the cable's send ring whole or not at all.
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use ferrite_core::rxaudio::{self, Packer, BCAST, BLOCK, HF, RATE_HZ, SQ_OPEN};
use ferrite_core::rxlevel::{at_rail, Agc, UNITY};

/// Samples a call takes: 2 ms at 24 kHz.
pub const CHUNK: usize = ferrite_core::rxlevel::CHUNK;
/// The rate the ADC is read at.
pub const SAMPLE_HZ: u32 = 2 * RATE_HZ;
/// A keep-alive this many blocks apart while nothing is heard (about 1 s).
const KEEPALIVE_BLOCKS: u8 = (RATE_HZ as usize / BLOCK) as u8;
/// The line's own level followed, this many bits slower than the samples: what is under 60 Hz goes (measured: the line
/// takes 1.5 s to settle once it is let go, and a channel's noise wanders under 25 Hz).
const DC_SHIFT: u32 = 6;

/// Since the start, for the readback's `audio` line: blocks heard and framed; of those, dropped (no room on the cable);
/// samples at a rail; the loudest of the last chunk, and the gain (Q8).
pub static MADE: AtomicU32 = AtomicU32::new(0);
pub static DROPPED: AtomicU32 = AtomicU32::new(0);
/// The times a frame of the link's own had to wait for the audio's to go out first.
pub static WAITS: AtomicU32 = AtomicU32::new(0);
pub static CLIPS: AtomicU32 = AtomicU32::new(0);
pub static PEAK: AtomicU32 = AtomicU32::new(0);
pub static GAIN: AtomicU32 = AtomicU32::new(UNITY as u32);

pub struct Listen {
    /// The line's level, Q12 counts, and whether it has been read yet.
    dc: i32,
    seen: bool,
    agc: Agc,
    pack: Packer,
    seq: u16,
    quiet: u8,
}

impl Default for Listen {
    fn default() -> Self {
        Listen::new()
    }
}

/// Ferrite's [`rxaudio::source`], with `hf`: the SI4732 plays on its slot below 30 MHz. That is HF *and* broadcast audio
/// here, with its slot: a recorder leaves out what the broadcast flag marks (there is no squelch to end a call).
pub fn source(open: [bool; 3], si: Option<u8>, hf: bool) -> u16 {
    let v = rxaudio::source(open, si, false);
    if hf && (v >> 8) as u8 & BCAST != 0 { v | (HF as u16) << 8 } else { v }
}

impl Listen {
    pub const fn new() -> Self {
        Listen { dc: 0, seen: false, agc: Agc::new(), pack: Packer::new(), seq: 0, quiet: 0 }
    }

    /// [`CHUNK`] raw counts. `src`: what is heard now ([`rxaudio::source`]); `silent`: the line is the key beep's, so
    /// these count for nothing. `put`: a whole wire frame into the send ring, false when it has no room.
    pub fn chunk(&mut self, raw: &[u16; CHUNK], src: u16, silent: bool, put: &mut dyn FnMut(&[u8]) -> bool) {
        let mut x = [0i16; CHUNK];
        if !silent {
            if !self.seen {
                self.seen = true;
                self.dc = (raw.iter().map(|&v| v as i32).sum::<i32>() << 12) / CHUNK as i32;
            }
            for (o, &v) in x.iter_mut().zip(raw) {
                CLIPS.fetch_add(at_rail(v) as u32, Relaxed);
                self.dc += (((v as i32) << 12) - self.dc) >> DC_SHIFT;
                *o = ((v as i32 * 16) - (self.dc >> 8)).clamp(-32768, 32767) as i16;
            }
        }
        let (slot, flags) = rxaudio::unpack_source(src);
        let open = flags & SQ_OPEN != 0;
        PEAK.store(x.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0) as u32, Relaxed);
        self.agc.chunk(&mut x, open && !silent);
        GAIN.store(self.agc.gain() as u32, Relaxed);
        let (seq, quiet) = (&mut self.seq, &mut self.quiet);
        for v in x {
            self.pack.push(v, |b| {
                let blk = if open {
                    MADE.fetch_add(1, Relaxed);
                    *quiet = 0;
                    Some(b)
                } else {
                    *quiet += 1;
                    if *quiet < KEEPALIVE_BLOCKS {
                        return;
                    }
                    *quiet = 0;
                    None
                };
                let mut w = [0u8; ferrite_core::link::MAX_WIRE];
                let sent = rxaudio::frame(*seq, slot, flags, blk, &mut w).is_some_and(|k| put(&w[..k]));
                if blk.is_some() && !sent {
                    DROPPED.fetch_add(1, Relaxed);
                }
                // a block dropped leaves its number out, so the PC's end can tell
                *seq = seq.wrapping_add(1);
            });
        }
    }
}
