//! The counter's way from the chip's rough reading to the signal (v0.78, rt880_app::counter::Seek), over a made-up band
//! with what the radio's own registers read on 12-23: a handheld close by at -47 dBm, the most REG_67 shows; the noise
//! -74 +-6 dBm at 446 MHz and -63 +-6 at 145; a steady -57 at 450.025.
use rt880_app::counter::{Seek, Step, STRONG};

const UHF: (u32, u32) = (24_000_000, 80_000_000);
const VHF: (u32, u32) = (3_000_000, 24_000_000);

struct Band {
    /// What is keyed (10 Hz), its true level (dBm; the reading stops at -47), the noise's middle.
    on: Option<(u32, i32)>,
    noise: i32,
    seed: u32,
    looks: u32,
}

impl Band {
    fn level(&mut self, f: u32, narrow: bool) -> u16 {
        self.looks += 1;
        self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let r = (self.seed >> 16) as i32 % 13 - 6;
        let mut dbm = self.noise + r;
        if f.abs_diff(45_002_500) < 1_000 {
            dbm = dbm.max(-57);
        }
        if let Some((s, level)) = self.on {
            // flat over the filter, then 8 dB each kHz down to 70
            let half = if narrow { 6_000 } else { 10_000 };
            let out = (f.abs_diff(s) as i32 * 10 - half).max(0);
            dbm = dbm.max((level - (out / 125).min(70)).min(-47) + r / 5);
        }
        ((dbm + 160) * 2) as u16
    }

    fn run(&mut self, rough: u32, window: (u32, u32)) -> Option<u32> {
        let mut s = Seek::new(rough, window);
        for _ in 0..2_000 {
            match s.step(&mut |f, n| self.level(f, n)) {
                Step::Go => {}
                Step::Found(f) => return Some(f),
                Step::End => return None,
            }
        }
        panic!("it never ends");
    }
}

/// The two readings of 446.00625 there were, and others: found to a kilohertz, within 3 s of looks.
#[test]
fn finds_what_the_chip_reads_low() {
    for f in [44_600_625u32, 44_601_875, 44_611_250, 43_350_000, 43_361_250, 46_256_250, 14_550_000, 14_551_250, 14_598_750, 15_680_000] {
        let (window, noise) = if f < 24_000_000 { (VHF, -63) } else { (UHF, -74) };
        for dbm in [-47, -30, -12] {
            for (n, low) in [0i32, 1_300, 100_000, 240_000, 770_000, 900_000, -300_000].into_iter().enumerate() {
                let mut b = Band { on: Some((f, dbm)), noise, seed: f + n as u32, looks: 0 };
                let got = b.run((f as i32 - low) as u32, window).unwrap_or_else(|| panic!("{f} at {dbm} not found from {low} below"));
                assert!(got.abs_diff(f) <= 100, "{f} at {dbm} from {low} below: {got}");
                assert!(b.looks < 860, "{f} from {low} below: {} looks", b.looks);
            }
        }
    }
}

/// Nothing keyed: the noise of either band and the steady one at 450.025 are no signal.
#[test]
fn noise_is_no_signal() {
    for seed in 0..40 {
        let mut b = Band { on: None, noise: -74, seed, looks: 0 };
        assert_eq!(b.run(43_600_000 + seed * 40_000, UHF), None);
        let mut b = Band { on: None, noise: -63, seed, looks: 0 };
        assert_eq!(b.run(13_800_000 + seed * 20_000, VHF), None);
    }
}

/// It keeps to the band's window and out of FM broadcast, and a place that proved to be none is passed.
#[test]
fn keeps_to_its_window() {
    for (rough, window) in [(8_500_000u32, VHF), (11_000_000, VHF), (23_900_000, VHF), (24_100_000, UHF), (79_900_000, UHF), (3_010_000, VHF)] {
        let mut s = Seek::new(rough, window);
        while s.step(&mut |f, _| {
            assert!((window.0..window.1).contains(&f) && !(8_800_000..=10_800_000).contains(&f), "{f}");
            0
        }) != Step::End
        {}
    }
    let mut b = Band { on: Some((44_600_625, -30)), noise: -74, seed: 1, looks: 0 };
    let mut s = Seek::new(44_400_000, UHF);
    let mut found = 0;
    loop {
        match s.step(&mut |f, n| b.level(f, n)) {
            Step::Go => {}
            Step::Found(f) => {
                found += 1;
                s.none_there(f);
            }
            Step::End => break,
        }
    }
    assert_eq!(found, 1, "not stopped at twice");
    assert!(STRONG > (160 - 56) * 2);
}

/// Tone search's detectors: Ferrite's newest set-up (its driver's `subtone_scan_on`, from 203.5 Hz up too) first; the older one
/// after two seconds of a carrier with nothing found, until the carrier goes.
#[test]
fn tone_searchs_two_set_ups() {
    let new = [(0x51, 0x1033), (0x52, 0x149A), (0x07, 0x0AD7)];
    let old = [(0x51, 0x0300), (0x52, 0x0292), (0x07, 0x0AD7)];
    let mut d = rt880_app::Detect::NEW;
    assert_eq!(d.regs(), new);
    assert!((0..100).all(|k| !d.step(50_000 + k * 100, false, false)), "waiting for a signal changes nothing");
    let t = 60_000;
    assert!((0..19).all(|k| !d.step(t + k * 100, true, false)));
    assert_eq!(d.regs(), new);
    assert!(d.step(t + 2_000, true, false));
    assert_eq!(d.regs(), old);
    assert!(!d.step(t + 4_100, true, false) && !d.step(t + 4_200, true, true), "kept while the carrier is there");
    assert!(d.step(t + 4_300, false, true));
    assert_eq!(d.regs(), new);
    // found by the first: it stays
    assert!((0..100).all(|k| !d.step(t + 5_000 + k * 100, true, k > 7)));
    assert_eq!(d.regs(), new);
}
