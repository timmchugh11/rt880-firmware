//! One digit for one tone (app/src/once.rs): the chip's reports as they come, and what is made of them.

use rt880_app::once::{Once, SAME_MS};

const PMR8: u32 = 44_609_375;

/// Reports as (ms, code), looked for every `pass` ms from `phase` on, the loop held up in `busy` (from, to): the digits that count.
/// The chip has room for one report: a later one takes its place.
fn heard(reports: &[(u32, u8)], pass: u32, phase: u32, busy: &[(u32, u32)]) -> Vec<u8> {
    let (mut o, mut out, mut before, mut k) = (Once::NEW, vec![], 0, 0);
    let mut t = 1000 + phase;
    while t < 4000 {
        if !busy.iter().any(|&(a, b)| (a..b).contains(&(t - 1000))) {
            let mut code = None;
            while k < reports.len() && reports[k].0 + 1000 <= t {
                code = Some(reports[k].1);
                k += 1;
            }
            if code.is_some_and(|c| o.counts(c, PMR8, before, t)) {
                out.push(code.unwrap());
            }
            before = t;
        }
        t += pass;
    }
    out
}

/// 26A# with its first tone reported twice ("226A#", 26 December): once, however far apart in a tone of 100 ms, at any moment of the loop.
#[test]
fn one_tone_reported_twice_counts_once() {
    for again in 4..70 {
        for phase in 0..3 {
            let r = [(30, 2), (30 + again, 2), (230, 6), (430, 10), (630, 15)];
            assert_eq!(heard(&r, 3, phase, &[]), [2, 6, 10, 15], "again after {again} ms");
        }
    }
    // three times: neither of the later two counts
    assert_eq!(heard(&[(30, 2), (60, 2), (95, 2), (230, 6)], 3, 0, &[]), [2, 6]);
}

/// Two presses of one key are two digits: at the fastest the standard has (93 ms) and this radio sends (100), each as early or late
/// as the detector may be, and with the loop held up by a drawing of any length over either of them.
#[test]
fn two_presses_count_twice() {
    for per in [93, 100, 120, 200] {
        for (a, b) in [(0, 0), (0, 6), (6, 0)] {
            for phase in 0..3 {
                assert_eq!(heard(&[(30 + a, 5), (30 + per + b, 5), (30 + 2 * per, 5)], 3, phase, &[]), [5, 5, 5], "{per} ms apart");
            }
        }
    }
    for from in 0..140 {
        for long in 1..90 {
            // held up for less than the two are apart, so the chip still has both in turn
            assert_eq!(heard(&[(40, 5), (140, 5)], 3, 1, &[(from, from + long)]), [5, 5], "held up from {from} for {long} ms");
        }
    }
}

/// Another digit, or the same on another frequency, always counts; and the limit is the first report's, not a dropped one's.
#[test]
fn only_the_same_digit_and_channel() {
    let mut o = Once::NEW;
    assert!(o.counts(2, PMR8, 997, 1000));
    assert!(o.counts(6, PMR8, 1000, 1003));
    assert!(o.counts(2, PMR8, 1003, 1006));
    assert!(o.counts(2, 44_600_625, 1006, 1009));
    let mut o = Once::NEW;
    assert!(o.counts(2, PMR8, 1000, 1000));
    assert!(!o.counts(2, PMR8, 1060, 1000 + SAME_MS - 1));
    assert!(o.counts(2, PMR8, 1090, 1000 + SAME_MS));
    // the clock's turn, and long after
    let mut o = Once::NEW;
    assert!(o.counts(2, PMR8, u32::MAX - 10, u32::MAX - 10));
    assert!(!o.counts(2, PMR8, 5, 20) && o.counts(2, PMR8, 80, 90));
}
