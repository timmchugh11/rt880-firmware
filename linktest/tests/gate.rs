//! The squelch's second check (v0.58, rt880_app::gate), against made-up readings in the shape of what the radio's
//! registers read with a handheld on another channel in the room, and then with real calls.
use rt880_app::gate::{Gate, NEAR, OPEN};

struct Row {
    ms: u32,
    slot: char,
    noise: u8,
    st: u16,
}

fn readings() -> Vec<Row> {
    include_str!("data/squelch-near.csv")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
        .map(|l| {
            let v: Vec<&str> = l.split(',').collect();
            Row { ms: v[0].parse().unwrap(), slot: v[1].chars().next().unwrap(), noise: v[2].parse().unwrap(), st: u16::from_str_radix(v[3], 16).unwrap() }
        })
        .collect()
}

/// The readings through the gate at a noise limit: (ms, slot) of every reading it leaves open.
fn opened(limit: u8) -> Vec<(u32, char)> {
    let (mut g, mut at, mut out) = (Gate::NEW, ' ', vec![]);
    for r in readings() {
        if r.slot != at {
            g.retuned();
            at = r.slot;
        }
        if g.step(r.ms, r.st, Some(limit), || r.noise) & OPEN != 0 {
            out.push((r.ms, r.slot));
        }
    }
    out
}

#[test]
fn a_signal_on_another_channel_stays_shut() {
    // the chip alone opened hundreds of readings on two slots
    let chip = readings().iter().filter(|r| r.ms < 100_000 && r.st & OPEN != 0).count();
    assert!(chip > 300, "the readings show the fault: {chip}");
    // the noise limits of squelch 1 to 9 (REG_4F's close one)
    for l in 1..=9i32 {
        let limit = (64 - (52 * l + 5) / 10 + 4) as u8;
        let bad: Vec<_> = opened(limit).into_iter().filter(|o| o.0 < 100_000).collect();
        assert!(bad.is_empty(), "squelch {l}: {bad:?}");
    }
}

#[test]
fn a_real_call_opens_as_it_did() {
    let chip: Vec<_> = readings().iter().filter(|r| r.ms > 100_000 && r.st & OPEN != 0).map(|r| (r.ms, r.slot)).collect();
    assert!(chip.len() > 100);
    assert_eq!(opened(42), chip, "no reading of a real call lost, first and last included");
}

#[test]
fn a_call_with_a_strong_signal_beside_it() {
    let mut g = Gate::NEW;
    let mut heard = |t: u32, st: u16, n: u8| g.step(t, st, Some(42), || n) & OPEN != 0;
    // a call, then the other signal comes up beside it: still heard, one bad reading or two let through
    assert!(heard(0, OPEN, 15));
    for t in 1..50 {
        assert!(heard(t * 5, OPEN | NEAR, if t % 7 == 0 { 60 } else { 25 }), "at {t}");
    }
    // the call ends, the other stays: shut within 100 ms, and stays shut after bit 5 has gone
    let t0 = 250;
    let shut = (0..40).find(|k| !heard(t0 + k * 5, OPEN | NEAR, 71)).expect("shuts");
    assert!(shut * 5 <= 100, "{} ms", shut * 5);
    for k in 0..12 {
        assert!(!heard(500 + k * 5, OPEN, 57), "the chip's own tail");
    }
    // the chip shuts, and the next call opens at once
    assert!(!heard(600, 0, 57));
    assert!(heard(605, OPEN, 14));
}

#[test]
fn a_call_that_starts_beside_a_strong_signal_opens() {
    let mut g = Gate::NEW;
    let first = (0..20u32).find(|k| g.step(k * 2, OPEN | NEAR, Some(42), || 20) & OPEN != 0).expect("opens");
    assert!(first * 2 <= 12, "after {} ms", first * 2);
}

#[test]
fn am_and_an_open_squelch_are_the_chips() {
    let mut g = Gate::NEW;
    for st in [0, OPEN, NEAR, OPEN | NEAR, 0x4402] {
        assert_eq!(g.step(0, st, None, || panic!("not read")), st);
    }
    // nothing read while the chip's squelch is shut; the other bits as they were
    assert_eq!(g.step(0, 0x0480 | NEAR, Some(42), || panic!("not read")), 0x0480 | NEAR);
    assert_eq!(g.step(5, 0x0480 | NEAR | OPEN, Some(42), || 70), 0x0480 | NEAR);
}

/// An over begun while the scan's quick squelch is set: the radio chip is set up again after it, not reset, and what is read back then
/// is the scan's delay, no slot's. Until v0.90 every slot kept it from there on, and its squelch opened with no delay.
#[test]
fn the_scans_delay_is_never_taken_for_the_chips() {
    use rt880_app::gate::{own_delay, SCAN_OPEN_DELAY};
    let fresh = own_delay(0x4A3C, 0x4A00); // the start: as the chip has it
    assert_eq!(fresh, 0x4A3C);
    // the level's own number is in the lower byte
    for go in [0x00, 0x32, 0x3C, 0xFF] {
        assert_eq!(own_delay(SCAN_OPEN_DELAY | go, fresh), fresh);
        assert_eq!(own_delay(0x4A00 | go, fresh), 0x4A00 | go);
    }
}
