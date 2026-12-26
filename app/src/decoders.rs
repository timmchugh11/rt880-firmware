//! The decoder slot (docs/DECODERS.md; Ferrite's decoders.rs): what listens to the receive audio, one at a time, all in the
//! same RAM. It is as large as the largest, ACARS's.
//!
//! **Whose it is** ([`App::decoder`]): APRS mode or Pager mode (one of the two, on slot C), then the ACARS screen while it is
//! open, then CW decode, on whatever slot is heard.
//!
//! **Where it runs:** in the radio side's lowest interrupt, on the ADC's samples, 2 ms at a time. The main loop changes it
//! only with that interrupt's timer off ([`Decoder::set`]). Nothing here is on the SPI flash's pages.
use crate::listen::{CHUNK, SAMPLE_HZ};
use crate::packet::Modem;
use crate::{App, Screen};
use core::mem::MaybeUninit;
use ferrite_core::acarsrx::Demod;
use ferrite_core::decoders::{Page, PAGE_TEXT};

/// Who has the slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Kind {
    #[default]
    Off = 0,
    /// APRS mode's packets.
    Packets = 1,
    /// Pager mode's pages (POCSAG, 0 4 2), on slot C.
    Pages = 2,
    /// ACARS's frames, while its screen is open (0 3 8).
    Acars = 3,
    /// Morse, on the slot heard (0 4 6).
    Cw = 4,
}

/// The slot. `repr(u8)`: each is laid out as its number and then the decoder, so that one is written straight into the slot
/// (Ferrite's SAFE-8.3): built first and then moved there it was as much stack again.
#[allow(clippy::large_enum_variant)] // as large as its largest, that is what it is for
#[repr(u8)]
pub enum Decoder {
    Off = 0,
    Packets(Modem) = Kind::Packets as u8,
    Pages(Pager) = Kind::Pages as u8,
    Acars(Acars) = Kind::Acars as u8,
    Cw(Cw) = Kind::Cw as u8,
}

/// The pagers' decoder wants the bits' own level, and the radio's sound circuit passes nothing under some 105 Hz (one pole, measured
/// on the radio: docs/DECODERS.md): of a run of one bit at 512 baud only its start was left. What it took is put back here, down
/// to 4 Hz. Static has little down there, so it costs nothing.
pub struct Pager {
    d: upocsag::Receiver<{ ferrite_core::pagerrx::PAGE_BYTES }>,
    rest: Rest,
    was: i32,
    /// Q8.
    level: i32,
}

/// 1 - exp(-2 pi 105 / 24000), Q8.
const CUT: i32 = 7;

impl Pager {
    #[inline(never)]
    fn chunk(&mut self, raw: &[u16; CHUNK], found: &mut dyn FnMut(&[u8])) {
        for x in self.rest.off(raw, SLOWLY) {
            self.level += ((x - self.was) << 8) + self.was * CUT - (self.level >> 10);
            self.was = x;
            // half of it: a run's start on a bad signal may overshoot
            self.d.push((self.level >> 9).clamp(-32768, 32767) as i16, |m| page(m, found));
        }
    }
}

/// Where the line rests (counts, Q12), followed and taken off: it needn't be mid-scale, and moves as the chip's sound is switched on.
/// (0: from the first samples there are.)
struct Rest(i32);

/// How slowly: within some 30 ms; and within half a second, for the pagers, whose long runs of one bit are the signal.
const SOON: u32 = 4;
const SLOWLY: u32 = 8;

impl Rest {
    /// The samples about it, Q4.
    fn off(&mut self, raw: &[u16; CHUNK], how: u32) -> [i32; CHUNK] {
        let sum: i32 = raw.iter().map(|&v| v as i32).sum();
        let now = (sum << 12) / CHUNK as i32;
        self.0 = if self.0 == 0 { now } else { self.0 + ((now - self.0) >> how) };
        raw.map(|v| v as i32 * 16 - (self.0 >> 8))
    }
}

/// ACARS's demodulator wants its audio loud and without an offset, and AM's level at the ADC isn't known: the peak says how much
/// louder.
pub struct Acars {
    d: Demod,
    rest: Rest,
    peak: i32,
}

impl Acars {
    #[inline(never)]
    fn chunk(&mut self, raw: &[u16; CHUNK], found: &mut dyn FnMut(&[u8])) {
        let x = self.rest.off(raw, SOON);
        self.peak = x.iter().fold(self.peak - (self.peak >> 4), |p, v| p.max(v.abs()));
        // to between a quarter and half of full scale
        let up = (self.peak | 15).leading_zeros().saturating_sub(18);
        for v in x {
            self.d.push((v << up).clamp(-32768, 32767) as i16, &mut *found);
        }
    }
}

/// Ferrite's Morse decoder, and what it lacks for an ID right after somebody has talked: speech leaves it with a wrong tone that
/// it holds for 5 s, and of an ID within 2 s four in five were read wrong or not at all. So a silence longer than a string's
/// own gaps starts it afresh, unless characters of the string have come out already.
pub struct Cw {
    d: udsp::cw::Decoder,
    /// Taken off first: the decoder looks for a tone with two fifths of all the energy, and an offset counts as some.
    rest: Rest,
    /// How loud it is (the counts' mean distance from their own mean, over some 16 ms) and has been lately; and for how long it
    /// has been quiet beside that (blocks of 2 ms). Not the peaks: a weak signal's clicks would be the loudest.
    level: u32,
    top: u32,
    quiet: u16,
    open: bool,
}

impl Cw {
    #[inline(never)]
    fn chunk(&mut self, raw: &[u16; CHUNK], found: &mut dyn FnMut(&[u8])) {
        let mean = raw.iter().map(|&v| v as u32).sum::<u32>() / CHUNK as u32;
        self.level = self.level - (self.level >> 3) + raw.iter().map(|&v| (v as u32).abs_diff(mean)).sum::<u32>();
        self.top = self.level.max(self.top - (self.top >> 10));
        self.quiet = if self.level * 3 < self.top { self.quiet.saturating_add(1) } else { 0 };
        // eight dots; half a second while it doesn't know the speed
        if !self.open && self.quiet as u32 == self.d.wpm().map_or(250, |w| 4800 / w.max(4)) {
            self.d.finish(&mut |_| ());
        }
        let open = &mut self.open;
        let x = self.rest.off(raw, SOON).map(|v| v.clamp(-32768, 32767) as i16);
        self.d.feed(&x, &mut |c| {
            *open = true;
            found(&[c])
        });
        self.open &= self.d.tone_hz().is_some();
    }
}

/// One of [`Decoder`]'s, as the language lays it out.
#[repr(C)]
struct In<T> {
    kind: u8,
    d: T,
}

/// `make`'s decoder where it lives, its number last: until then the slot is off.
#[inline(always)]
fn put<T>(slot: &mut Decoder, kind: Kind, make: impl FnOnce() -> T) {
    *slot = Decoder::Off;
    let p = (slot as *mut Decoder).cast::<In<MaybeUninit<T>>>();
    // SAFETY: under `repr(u8)` a variant `V(T) = kind` is `In<T>` (the Reference, "Primitive representation of enums with
    // fields"); the callers below pair each kind with its type; `slot` is ours alone, and off while this is written
    unsafe {
        (*core::ptr::addr_of_mut!((*p).d)).write(make());
        core::ptr::addr_of_mut!((*p).kind).write(kind as u8);
    }
}

#[inline(never)]
fn put_packets(s: &mut Decoder) {
    put(s, Kind::Packets, Modem::new);
}

#[inline(never)]
fn put_cw(s: &mut Decoder) {
    put(s, Kind::Cw, || Cw { d: udsp::cw::Decoder::new(SAMPLE_HZ), rest: Rest(0), level: 0, top: 0, quiet: 0, open: false });
}

#[inline(never)]
fn put_pages(s: &mut Decoder) {
    put(s, Kind::Pages, || Pager { d: upocsag::Receiver::new(SAMPLE_HZ), rest: Rest(0), was: 0, level: 0 });
}

#[inline(never)]
fn put_acars(s: &mut Decoder) {
    put(s, Kind::Acars, || Acars { d: Demod::new(SAMPLE_HZ), rest: Rest(0), peak: 0 });
}

/// A page as it goes to the main loop: its capcode, function and place in POCSAG's speeds, then its text.
pub const PAGE_HEAD: usize = 6;

#[inline(never)]
fn page(m: &upocsag::Message, found: &mut dyn FnMut(&[u8])) {
    let p = Page::from(m);
    let mut b = [0u8; PAGE_HEAD + PAGE_TEXT];
    b[..4].copy_from_slice(&p.capcode.to_le_bytes());
    b[4] = p.function;
    b[5] = crate::store::BAUDS.iter().position(|&x| x == p.baud).unwrap_or(0) as u8;
    let t = p.text();
    b[PAGE_HEAD..PAGE_HEAD + t.len()].copy_from_slice(t);
    found(&b[..PAGE_HEAD + t.len()]);
}

impl Decoder {
    pub fn kind(&self) -> Kind {
        match self {
            Decoder::Off => Kind::Off,
            Decoder::Packets(_) => Kind::Packets,
            Decoder::Pages(_) => Kind::Pages,
            Decoder::Acars(_) => Kind::Acars,
            Decoder::Cw(_) => Kind::Cw,
        }
    }

    /// Another in the slot, afresh, each in a frame of its own. Never while the interrupt may run it.
    pub fn set(&mut self, k: Kind) {
        match k {
            Kind::Off => *self = Decoder::Off,
            Kind::Packets => put_packets(self),
            Kind::Pages => put_pages(self),
            Kind::Acars => put_acars(self),
            Kind::Cw => put_cw(self),
        }
    }

    /// [`CHUNK`] raw counts (2 ms). `found` gets what they end: a packet's bytes, a page, an ACARS frame's, a Morse character.
    pub fn chunk(&mut self, raw: &[u16; CHUNK], found: &mut dyn FnMut(&[u8])) {
        match self {
            Decoder::Off => {}
            Decoder::Packets(m) => m.chunk(raw, found),
            Decoder::Pages(p) => p.chunk(raw, found),
            Decoder::Acars(d) => d.chunk(raw, found),
            Decoder::Cw(c) => c.chunk(raw, found),
        }
    }

    /// Nothing to hear now, or not any more: the Morse character in progress ends, and what comes next is a string of its own.
    pub fn rest(&mut self, found: &mut dyn FnMut(&[u8])) {
        match self {
            Decoder::Pages(p) => p.d.flush(|m| page(m, found)),
            Decoder::Cw(c) => c.d.finish(&mut |c| found(&[c])),
            _ => {}
        }
    }

    /// Something is being received that a look at another slot would break off, or a packet of ours talk over.
    pub fn busy(&self) -> bool {
        match self {
            Decoder::Packets(m) => m.busy(),
            _ => false,
        }
    }
}

impl App {
    /// Which decoder the slot is for now.
    pub fn decoder(&self) -> Kind {
        if self.aprs_on() {
            Kind::Packets
        } else if self.holder().is_some() {
            Kind::Pages
        } else if self.acars_rx().is_some() {
            Kind::Acars
        } else if self.aprs_mark() {
            Kind::Packets
        } else if self.cw_wanted() {
            Kind::Cw
        } else {
            Kind::Off
        }
    }

    /// Whether what it found is taken now. Not on the air: it is kept on the SPI flash and worked on by code from there, neither to
    /// be had then, so a packet taken in the pass that keys was lost, a message to us with no word. It waits in the queue.
    pub fn takes(&self, k: Kind) -> bool {
        k != Kind::Off && !self.on_air()
    }

    /// What it found, from the radio side (its main loop, never the interrupt).
    pub fn decoded(&mut self, k: Kind, b: &[u8]) {
        match k {
            Kind::Packets => self.packet(b),
            Kind::Cw => crate::cw::heard(self, b),
            Kind::Pages => self.frame(k, b),
            Kind::Acars if self.acars_rx().is_some() => self.frame(k, b),
            _ => {}
        }
    }

    /// The audio of whatever slot is heard goes to the decoder (CW decode): nothing else that needs the receiver is on.
    pub fn cw_wanted(&self) -> bool {
        self.set.cw_rx && !self.low_power() && !matches!(self.cur().s, Screen::Counter | Screen::Scope | Screen::ToneSearch | Screen::Tx)
    }
}
