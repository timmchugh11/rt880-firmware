//! The SI4732 below 30 MHz, Ferrite's HF mode: its settings by mode, its tuning and the SSB patch's way into it, as
//! Ferrite's firmware does them (its si_apply, si_ssb and ssb_patch), through Ferrite's driver. Any bus, so the tests
//! drive it with a made-up chip.
use crate::model::Freq10;
use crate::ssb::{AT, LEN};
use ferrite_core::ssb;
use si4732::{prop, Error, Si4732, Sideband, SsbConfig};
use uradio_bus::{Delay, I2c};

/// No slot's mode.
const NO_MODE: u8 = 255;
/// What one [`Hf::load`] sends, about 5 ms of bus time (Ferrite streams 6 ms before the rest gets its turn).
const PIECE: usize = 64;

/// USB, LSB and CW (Ferrite's mode ids): with the patch only.
pub fn is_ssb(mode: u8) -> bool {
    matches!(mode, 3..=5)
}

/// Ferrite's HF bands (screens/hf.rs, whose table is its own): kHz from, to and where the band key lands, and whether
/// amateur (CB with them); their names in `BAND_NAMES`. Its 6 m is BK-A's.
const BANDS: [(u16, u16, u16, bool); 18] = [
    (153, 279, 198, false),
    (530, 1710, 909, false),
    (1800, 2000, 1840, true),
    (3500, 4000, 3700, true),
    (5900, 6200, 5970, false),
    (7000, 7200, 7074, true),
    (7200, 7450, 7300, false),
    (9400, 9900, 9580, false),
    (10100, 10150, 10136, true),
    (11600, 12100, 11770, false),
    (14000, 14350, 14074, true),
    (15100, 15800, 15400, false),
    (18068, 18168, 18100, true),
    (21000, 21450, 21074, true),
    (21450, 21850, 21500, false),
    (24890, 24990, 24915, true),
    (26965, 27405, 27185, true),
    (28000, 29700, 29600, true),
];
const BAND_NAMES: &str = "LW\0MW\x00160 m\x0080 m\x0049 m\x0040 m\x0041 m\x0031 m\x0030 m\x0025 m\x0020 m\x0019 m\x0017 m\x0015 m\x0013 m\x0012 m\0CB\x0010 m\0";

fn band(f: Freq10) -> Option<usize> {
    BANDS.iter().position(|b| (b.0 as Freq10 * 100..=b.1 as Freq10 * 100).contains(&f))
}

/// The band's name below 30 MHz ("40 m"), else "HF".
pub(crate) fn band_name(f: Freq10) -> &'static str {
    band(f).and_then(|b| ferrite_core::strtab::nth(BAND_NAMES, b)).unwrap_or("HF")
}

/// The next band up or down from `f` in `mode`, round the ends (HF-32), and the mode there: from USB, LSB or CW, or AM
/// inside an amateur band, the amateur ones, where CW stays CW, else LSB below 10 MHz and USB above (AM without the
/// patch); else the broadcast ones, in AM.
pub(crate) fn next_band(f: Freq10, mode: u8, up: bool, patch: bool) -> (Freq10, u8) {
    let ham = is_ssb(mode) || band(f).is_some_and(|b| BANDS[b].3);
    let mut list = BANDS.iter().filter(|b| b.3 == ham);
    let past = |b: &&(u16, u16, u16, bool)| if up { b.0 as Freq10 * 100 > f } else { (b.1 as Freq10) * 100 < f };
    let (first, last) = (list.clone().next(), list.clone().next_back());
    let b = if up { list.find(past).or(first) } else { list.rfind(past).or(last) };
    let to = b.map_or(f, |b| b.2 as Freq10 * 100);
    let mode = match mode {
        _ if !ham || !patch => 2,
        5 => 5,
        _ if to < 1_000_000 => 4,
        _ => 3,
    };
    (to, mode)
}

/// What the chip is set to, from its power-up on.
pub struct Hf {
    /// The mode (Ferrite's id) its settings are for.
    pub id: u8,
    /// In SSB, where the chip is tuned (kHz, USB) and the rest, on its BFO (Hz).
    at: Option<(u16, bool)>,
    bfo: i16,
    /// The patch's bytes sent so far; 0 when it isn't being loaded.
    sent: u16,
}

impl Hf {
    pub const NEW: Hf = Hf { id: NO_MODE, at: None, bfo: 0, sent: 0 };

    /// The next piece of the SSB patch, as `read` has it from the SPI flash, to a chip powered up for it. Once whole:
    /// whether the chip has it, its patch ID (GET_REV) being the last record's last two bytes, as stock checks.
    pub fn load<B: I2c>(&mut self, chip: &mut Si4732<B>, read: impl Fn(u32, &mut [u8]), d: &mut impl Delay) -> Result<Option<bool>, Error> {
        let at = self.sent as usize;
        let mut b = [0u8; PIECE];
        let b = &mut b[..PIECE.min(LEN - at)];
        read(AT + at as u32, b);
        for r in b.as_chunks::<8>().0 {
            chip.patch_record(r, d)?;
        }
        self.sent += b.len() as u16;
        if (self.sent as usize) < LEN {
            return Ok(None);
        }
        self.sent = 0;
        chip.patch_done();
        Ok(Some(b.ends_with(&chip.revision(d)?.patch.to_be_bytes())))
    }

    /// How much of the patch is in, in tens of percent (each is a redraw of the card); 0 when it isn't being loaded.
    pub fn percent(&self) -> u8 {
        (self.sent as usize * 10 / LEN) as u8 * 10
    }

    /// To `f` in mode `id`: its settings where the mode is new, then the tune. True when that has to be waited for (the
    /// driver polls it, then [`Hf::landed`]); an SSB step on the same grid point only moves the BFO.
    pub fn go<B: I2c>(&mut self, chip: &mut Si4732<B>, f: Freq10, id: u8, d: &mut impl Delay) -> Result<bool, Error> {
        let (khz, usb, bfo) = if is_ssb(id) { ssb::tune(f, id == 3, id == 5) } else { ((f / 100) as u16, true, 0) };
        if self.id != id {
            if is_ssb(id) {
                // the 3 kHz audio filter, CW 0.5 kHz: Ferrite's to start with
                let audio_bw = ssb::audio_bw(if id == 5 { 3 } else { 0 });
                chip.ssb(SsbConfig { audio_bw, sideband_cutoff: 1, avc_divider: 0, avc: true, soft_mute_snr: false, afc_off: true }, bfo, d)?;
            } else {
                // AM through the 6 kHz filter, narrow AM 3 kHz (the chip starts at 2)
                chip.set_property(prop::AM_CHANNEL_FILTER, if id == 7 { 2 } else { 0 }, d)?;
            }
            chip.set_property(prop::AM_AVC_MAX_GAIN, 0x7800, d)?;
            chip.set_property(prop::AM_SOFT_MUTE_MAX_ATTENUATION, 0, d)?;
            chip.agc(None, d)?;
            self.id = id;
        }
        self.bfo = bfo;
        if is_ssb(id) && self.at == Some((khz, usb)) {
            chip.bfo(bfo, d)?;
            return Ok(false);
        }
        self.at = Some((khz, usb));
        chip.tune_start(khz, if usb { Sideband::Usb } else { Sideband::Lsb }, d)?;
        Ok(true)
    }

    /// The tune done: in SSB the gain again, then the BFO.
    pub fn landed<B: I2c>(&mut self, chip: &mut Si4732<B>, d: &mut impl Delay) -> Result<(), Error> {
        if is_ssb(self.id) {
            chip.agc(None, d)?;
            chip.bfo(self.bfo, d)?;
        }
        Ok(())
    }
}
