//! The SI4732 below 30 MHz (app/src/hf.rs) through Ferrite's driver, on a made-up chip that takes every command.
use rt880_app::hf::Hf;
use rt880_app::ssb::{AT, LEN};
use si4732::{Mode, Si4732, ADDR};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The commands written, one by one; every status read says ready. GET_REV answers with the patch ID given.
#[derive(Clone, Default)]
struct Chip(Rc<RefCell<Vec<Vec<u8>>>>, Rc<Cell<[u8; 2]>>);

impl uradio_bus::I2c for Chip {
    fn write(&mut self, a: u8, d: &[u8]) -> Result<(), uradio_bus::Nack> {
        assert_eq!(a, ADDR);
        self.0.borrow_mut().push(d.to_vec());
        Ok(())
    }

    fn read(&mut self, _: u8, b: &mut [u8]) -> Result<(), uradio_bus::Nack> {
        b.fill(0);
        b[0] = 0x80;
        if b.len() == 9 {
            b[4..6].copy_from_slice(&self.1.get());
        }
        Ok(())
    }
}

struct Wait;

impl uradio_bus::Delay for Wait {
    fn delay_us(&mut self, _: u32) {}
}

impl Chip {
    /// The commands since the last look.
    fn sent(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.0.borrow_mut())
    }
}

/// SET_PROPERTY as AN332 lays it out.
fn property(p: u16, v: u16) -> Vec<u8> {
    let (p, v) = (p.to_be_bytes(), v.to_be_bytes());
    vec![0x12, 0, p[0], p[1], v[0], v[1]]
}

/// AM_TUNE_FREQ as AN332 lays it out: `side` 0 AM, 0x40 LSB, 0x80 USB.
fn tune(side: u8, khz: u16) -> Vec<u8> {
    vec![0x40, side, (khz >> 8) as u8, khz as u8, 0, 0]
}

fn up(mode: Mode) -> (Chip, Si4732<Chip>) {
    let chip = Chip::default();
    let mut si = Si4732::new(chip.clone(), ADDR);
    si.power_up_start(mode).unwrap();
    chip.sent();
    (chip, si)
}

/// AM as Ferrite's firmware sets it (its si_apply): the 6 kHz filter, narrow AM 3 kHz, the AVC's most gain, no soft mute,
/// the AGC on; set once a mode, not at each step.
#[test]
fn am_is_set_as_ferrite_sets_it() {
    let (chip, mut si) = up(Mode::Am);
    let mut hf = Hf::NEW;
    let set = |filter| vec![property(0x3102, filter), property(0x3103, 0x7800), property(0x3302, 0), vec![0x48, 0, 0]];
    assert!(hf.go(&mut si, 90_900, 2, &mut Wait).unwrap(), "a tune to wait for");
    assert_eq!(chip.sent(), [set(0), vec![tune(0, 909)]].concat());
    hf.landed(&mut si, &mut Wait).unwrap();
    assert!(chip.sent().is_empty());
    assert!(hf.go(&mut si, 91_800, 2, &mut Wait).unwrap());
    assert_eq!(chip.sent(), [tune(0, 918)]);
    hf.go(&mut si, 91_800, 7, &mut Wait).unwrap();
    assert_eq!(chip.sent(), [set(2), vec![tune(0, 918)]].concat(), "narrow AM");
}

/// The patch goes in whole and in order, 8 records at most at a time, from its place in the SPI flash; the chip's patch
/// ID says whether it took.
#[test]
fn the_patch_goes_in_a_piece_at_a_time() {
    // made up: each record says which it is
    let patch: Vec<u8> = (0..LEN / 8).flat_map(|k| [0x16, 0, 0, 0, 0, 0, (k >> 8) as u8, k as u8]).collect();
    let read = |a: u32, b: &mut [u8]| b.copy_from_slice(&patch[(a - AT) as usize..][..b.len()]);
    for good in [true, false] {
        let (chip, mut si) = up(Mode::Ssb);
        let mut hf = Hf::NEW;
        chip.1.set(if good { patch[LEN - 2..].try_into().unwrap() } else { [0, 0] });
        let (mut got, mut pieces, mut last) = (Vec::new(), 0, 0);
        let end = loop {
            let r = hf.load(&mut si, read, &mut Wait).unwrap();
            let sent = chip.sent();
            assert!(sent.len() <= 9);
            got.extend(sent.into_iter().filter(|c| c.len() == 8).flatten());
            pieces += 1;
            assert!(hf.percent() >= last || r.is_some());
            last = hf.percent().max(last);
            if let Some(r) = r {
                break r;
            }
            assert!(!si.patched());
        };
        assert_eq!(end, good);
        assert_eq!((pieces, last), (248, 90));
        assert!(got == patch);
        assert!(si.patched() && hf.percent() == 0);
    }
}

/// USB, LSB and CW as Ferrite's firmware sets and tunes them: SSB_MODE with the 3 kHz audio (CW 0.5), the 28 kHz grid
/// with the rest on the BFO, a retune only off the grid point or to the other sideband, and the AGC again after one.
#[test]
fn ssb_is_set_and_tuned_as_ferrite_does() {
    let (chip, mut si) = up(Mode::Ssb);
    let mut hf = Hf::NEW;
    let bfo = |hz: i16| property(0x0100, hz as u16);
    let agc = vec![0x48, 0, 0];
    // AFC off, AVC on, the sideband cut-off for 3 kHz audio (2), CW 0.5 kHz (4)
    let set = |audio: u16, hz: i16| vec![property(0x0101, 0x9010 | audio), bfo(hz), property(0x3103, 0x7800), property(0x3302, 0), agc.clone()];
    let ferrite = |f: u32, id: u8| ferrite_core_c::ssb::tune(f, id == 3, id == 5);
    // 7.1 MHz LSB: grid point 7112 kHz, 12 kHz above
    assert_eq!(ferrite(710_000, 4), (7112, false, 12_000));
    assert!(hf.go(&mut si, 710_000, 4, &mut Wait).unwrap());
    assert_eq!(chip.sent(), [set(2, 12_000), vec![tune(0x40, 7112)]].concat());
    hf.landed(&mut si, &mut Wait).unwrap();
    assert_eq!(chip.sent(), [agc.clone(), bfo(12_000)]);
    // 100 Hz up: the BFO alone, nothing to wait for
    assert!(!hf.go(&mut si, 710_010, 4, &mut Wait).unwrap());
    assert_eq!(chip.sent(), [bfo(11_900)]);
    // the other sideband there: its settings and a retune
    assert!(hf.go(&mut si, 710_010, 3, &mut Wait).unwrap());
    assert_eq!(chip.sent(), [set(2, 11_900), vec![tune(0x80, 7112)]].concat());
    // CW: USB, 700 Hz below, through its own filter; on the same grid point, so no retune
    assert!(!hf.go(&mut si, 710_010, 5, &mut Wait).unwrap());
    assert_eq!(chip.sent(), [set(4, 12_600), vec![bfo(12_600)]].concat());
    // off the grid point
    assert_eq!(ferrite(1_407_400, 3).0, 14_084);
    assert!(hf.go(&mut si, 1_407_400, 3, &mut Wait).unwrap());
    assert_eq!(chip.sent().last().unwrap(), &tune(0x80, 14_084));
}

/// HF mode's filter and AGC (HF-14, HF-35): told to the chip when they change, no patch and no other setting; without HF mode a
/// mode's own again.
#[test]
fn hf_modes_filter_and_agc_reach_the_chip() {
    let (chip, mut si) = up(Mode::Am);
    let mut hf = Hf::NEW;
    hf.want = Some((3, 1));
    hf.go(&mut si, 958_000, 2, &mut Wait).unwrap();
    let sent = chip.sent();
    assert!(sent.contains(&property(0x3102, 3)) && sent.contains(&vec![0x48, 1, 0]), "2 kHz, the most gain: {sent:02x?}");
    assert!(!hf.stale(2));
    hf.want = Some((3, 10));
    assert!(hf.stale(2));
    hf.go(&mut si, 958_000, 2, &mut Wait).unwrap();
    assert!(chip.sent().contains(&vec![0x48, 1, 37]), "the least");
    hf.want = None;
    assert!(hf.stale(2));
    hf.go(&mut si, 958_000, 2, &mut Wait).unwrap();
    let sent = chip.sent();
    assert!(sent.contains(&property(0x3102, 0)) && sent.contains(&vec![0x48, 0, 0]), "{sent:02x?}");
    // a sideband through 1.2 kHz, at a fixed gain that a retune keeps
    let (chip, mut si) = up(Mode::Ssb);
    let mut hf = Hf::NEW;
    hf.want = Some((2, 4));
    hf.go(&mut si, 707_400, 4, &mut Wait).unwrap();
    assert!(chip.sent().iter().any(|c| c[..4] == [0x12, 0, 1, 1] && c[5] & 15 == ferrite_core_c::ssb::audio_bw(2) as u8));
    hf.landed(&mut si, &mut Wait).unwrap();
    assert_eq!(chip.sent()[0], [0x48, 1, 12]);
}

/// HF-31: AM's seek is the chip's own, between 150 and 18000 kHz by the band's channels, and stops at the ends.
#[test]
fn am_seeks_with_the_chips_own() {
    use rt880_app::fm::{Ask, At, Seek};
    let (chip, mut si) = up(Mode::Am);
    let mut seek = Seek::NEW;
    let ask = Some(Ask { n: 1, up: true, lo: 150, hi: 18_000, spacing: 9 });
    assert!(matches!(seek.step(&mut si, 1_000, ask, &mut Wait).unwrap(), At::Begun));
    assert_eq!(chip.sent(), [property(0x4000, 0), property(0x3400, 150), property(0x3401, 18_000), property(0x3402, 9), vec![0x41, 8, 0, 0, 0, 0]]);
    assert!(seek.running());
}
