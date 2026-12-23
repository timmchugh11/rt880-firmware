//! Listen (v0.59, rt880_app::listen): what the ADC reads, as Ferrite Console hears it: framed, parsed and decoded with
//! Ferrite's own code (the copy Console is built on).
use ferrite_core_c::link::{msg, parse};
use ferrite_core_c::rxaudio::{get, ulaw_decode, BCAST, HF, NO_SLOT, SQ_OPEN};
use rt880_app::listen::{Listen, CHUNK, SAMPLE_HZ};
use std::sync::Mutex;

/// The counters are the program's: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

const OPEN_B: u16 = 1 | (SQ_OPEN as u16) << 8;
const SHUT: u16 = NO_SLOT as u16;

/// ADC counts of a tone on the speaker line, about its own level.
fn counts(hz: f64, amp: f64, mid: f64, from: usize) -> [u16; CHUNK] {
    core::array::from_fn(|i| (mid + amp * (2.0 * std::f64::consts::PI * hz * (from + i) as f64 / SAMPLE_HZ as f64).sin()).round().clamp(0.0, 4095.0) as u16)
}

/// A frame as the PC gets it: seq, slot, flags, samples.
type Heard = (u16, u8, u8, Vec<i16>);

fn read(w: &[u8]) -> Heard {
    assert_eq!(w.last(), Some(&0));
    let mut b: Vec<u8> = w.iter().copied().filter(|&x| x != 0).collect();
    let f = parse(&mut b).expect("a whole frame");
    assert_eq!(f.ty, msg::AUDIO_DATA);
    let (seq, slot, flags, codes) = get(f.payload).unwrap();
    (seq, slot, flags, codes.iter().map(|&u| ulaw_decode(u)).collect())
}

fn run(l: &mut Listen, ms: usize, src: u16, silent: bool, raw: impl Fn(usize) -> [u16; CHUNK]) -> Vec<Heard> {
    let mut v = vec![];
    for k in 0..ms / 2 {
        l.chunk(&raw(k * CHUNK), src, silent, &mut |w| {
            v.push(read(w));
            true
        });
    }
    v
}

/// How much of `x` (12 kHz) is a tone at `hz`: its share of the power.
fn share(x: &[i16], hz: f64) -> f64 {
    let (mut re, mut im, mut p) = (0.0, 0.0, 0.0);
    for (i, &s) in x.iter().enumerate() {
        let a = 2.0 * std::f64::consts::PI * hz * i as f64 / 12_000.0;
        (re, im, p) = (re + s as f64 * a.cos(), im + s as f64 * a.sin(), p + (s as f64).powi(2));
    }
    2.0 * (re * re + im * im) / (x.len() as f64 * p)
}

#[test]
fn a_tone_on_the_line_is_the_tone_in_console() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    for (hz, amp, mid) in [(1000.0, 700.0, 2044.0), (400.0, 60.0, 1900.0), (2500.0, 1500.0, 2100.0)] {
        let mut l = Listen::new();
        let v = run(&mut l, 6_000, OPEN_B, false, |k| counts(hz, amp, mid, k));
        assert_eq!(v.len(), 375, "6 s of 16 ms blocks");
        assert!(v.iter().enumerate().all(|(i, h)| h.0 == i as u16 && h.1 == 1 && h.2 == SQ_OPEN && h.3.len() == 192));
        // the last second: a quiet line's gain has come up by then (24 dB, 8 a second)
        let x: Vec<i16> = v[312..].iter().flat_map(|h| h.3.clone()).collect();
        let s = share(&x, hz);
        assert!(s > 0.995, "{hz} Hz, {amp} counts: {:.2} % the tone", s * 100.0);
        let peak = x.iter().map(|v| v.unsigned_abs()).max().unwrap();
        assert!((9_000..=23_500).contains(&peak), "{hz} Hz, {amp} counts: a level to listen to, {peak}");
        let mean = x.iter().map(|&v| v as f64).sum::<f64>() / x.len() as f64;
        assert!(mean.abs() < 100.0, "the line's own level is gone: {mean}");
    }
}

/// The line let go by the beep's pin: 1.5 s to its own level (measured on the radio), under a quiet voice.
#[test]
fn the_line_settling_isnt_heard() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut l = Listen::new();
    let v = run(&mut l, 1_500, OPEN_B, false, |k| counts(600.0, 200.0, 2044.0 - 600.0 * (-(k as f64) / SAMPLE_HZ as f64 / 0.5).exp(), k));
    let x: Vec<i16> = v[6..].iter().flat_map(|h| h.3.clone()).collect();
    let s = share(&x[x.len() - 6_000..], 600.0);
    assert!(s > 0.98, "{:.1} % the tone", s * 100.0);
    for w in x.chunks_exact(1_200) {
        let (mean, top) = (w.iter().map(|&v| v as f64).sum::<f64>() / 1_200.0, w.iter().map(|v| v.unsigned_abs()).max().unwrap() as f64);
        assert!(mean.abs() < 0.05 * top, "{mean} under {top}");
    }
}

#[test]
fn nothing_heard_is_a_keepalive_a_second() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut l = Listen::new();
    let v = run(&mut l, 5_000, SHUT, false, |k| counts(700.0, 500.0, 2044.0, k));
    assert_eq!(v.len(), 5);
    assert!(v.iter().all(|h| (h.1, h.2, h.3.len()) == (NO_SLOT, 0, 0)), "no audio with the squelch shut");
    let b = run(&mut l, 100, 2 | ((SQ_OPEN | BCAST) as u16) << 8, false, |k| counts(700.0, 500.0, 2044.0, k));
    assert!(b.len() >= 6 && b.iter().all(|h| (h.1, h.2) == (2, SQ_OPEN | BCAST)));
}

#[test]
fn the_key_beep_is_silence_and_leaves_the_level_alone() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut l = Listen::new();
    let before = run(&mut l, 2_000, OPEN_B, false, |k| counts(1000.0, 300.0, 2044.0, k));
    // the beep: the pin driven rail to rail
    let beep = run(&mut l, 64, OPEN_B, true, |k| core::array::from_fn(|i| if (k + i) / 12 % 2 == 0 { 4095 } else { 0 }));
    let after = run(&mut l, 500, OPEN_B, false, |k| counts(1000.0, 300.0, 2044.0, k));
    assert!(beep[1..].iter().flat_map(|h| &h.3).all(|&s| s.abs() <= 8), "silence");
    let top = |v: &[Heard]| v.iter().flat_map(|h| h.3.iter().map(|s| s.unsigned_abs())).max().unwrap() as f64;
    let (a, b) = (top(&before[before.len() - 20..]), top(&after[2..]));
    assert!((b / a - 1.0).abs() < 0.25, "as loud after as before: {a} then {b}");
}

#[test]
fn a_full_cable_drops_whole_blocks_and_says_so() {
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    use rt880_app::listen::{DROPPED, MADE};
    use std::sync::atomic::Ordering::Relaxed;
    let (d0, m0) = (DROPPED.load(Relaxed), MADE.load(Relaxed));
    let (mut l, mut v, mut n) = (Listen::new(), vec![], 0);
    for k in 0..1_000 {
        l.chunk(&counts(1000.0, 500.0, 2044.0, k * CHUNK), OPEN_B, false, &mut |w| {
            n += 1;
            let room = n % 5 != 0;
            if room {
                v.push(read(w).0);
            }
            room
        });
    }
    assert_eq!((MADE.load(Relaxed) - m0, DROPPED.load(Relaxed) - d0), (125, 25));
    assert_eq!(v.len(), 100);
    assert!(v.iter().all(|s| s % 5 != 4), "a dropped block's number is missing");
}

/// Below 30 MHz the SI4732's audio is HF's and, for a recorder, a broadcast's: with no squelch it would never end. An
/// open slot is heard over it, as itself.
#[test]
fn hf_audio_is_marked_and_not_recorded() {
    use rt880_app::listen::source;
    let of = |v: u16| (v as u8, (v >> 8) as u8);
    assert_eq!(of(source([false; 3], Some(2), true)), (2, SQ_OPEN | BCAST | HF));
    assert_eq!(of(source([false; 3], Some(2), false)), (2, SQ_OPEN | BCAST));
    assert_eq!(of(source([true, false, false], Some(2), true)), (0, SQ_OPEN));
    assert_eq!(of(source([false; 3], None, true)), (NO_SLOT, 0), "tuning, or muted: nothing to hear");
}
