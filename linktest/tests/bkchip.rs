//! The BK4819s' start (app/src/bkchip.rs) on a chip in memory: its registers hold anything at power-on, as on 2026-12-25, and
//! only a reset clears them.
use rt880_app::bkchip::{start, wrong, Chip, Start, AFTER_RESET, HOLD_MS, ID, NO_CHIP, TRIES};

/// The registers as the radio's own had them at 20:09 on 2026-12-25, deaf: those that differed from a reset chip's.
const DEAF: [(u8, u16); 37] = [
    (0x10, 0x020B), (0x11, 0x021B), (0x15, 0x8001), (0x18, 0x4603), (0x1A, 0x0050), (0x20, 0x0303), (0x23, 0x0421), (0x25, 0x812A),
    (0x26, 0x0933), (0x27, 0x1010), (0x29, 0x0901), (0x2D, 0x0020), (0x2E, 0x0400), (0x34, 0x0081), (0x35, 0x1000), (0x3A, 0x0499),
    (0x3B, 0x0000), (0x3C, 0x0112), (0x46, 0x0003), (0x4B, 0x3109), (0x4C, 0xA420), (0x50, 0x0101), (0x53, 0x0047), (0x56, 0x1401),
    (0x57, 0x0043), (0x58, 0x2825), (0x5A, 0x84CF), (0x5B, 0x0023), (0x5C, 0x8441), (0x5D, 0x0400), (0x5E, 0x1004), (0x76, 0x0423),
    (0x77, 0x0402), (0x79, 0x0003), (0x7A, 0x809A), (0x7B, 0x801B), (0x7C, 0x2403),
];

/// A chip after a reset, where the maker's list gives a default; elsewhere 0.
fn fresh() -> [u16; 128] {
    let mut r = [0; 128];
    r[0] = ID;
    AFTER_RESET.iter().for_each(|&(a, _, v)| r[a as usize] = v);
    r[0x3C] |= 0x0008; // (outside the bits listed)
    r[0x7A] |= 0x089A;
    r
}

struct Fake {
    r: [u16; 128],
    /// The resets it was given; from which one on they work (0: at once).
    resets: Vec<u32>,
    works: usize,
    /// A register that no reset puts right.
    stuck: Option<(u8, u16)>,
}

impl Fake {
    fn new(r: [u16; 128]) -> Fake {
        Fake { r, resets: vec![], works: 0, stuck: None }
    }
    fn deaf() -> Fake {
        let mut r = fresh();
        DEAF.iter().for_each(|&(a, v)| r[a as usize] = v);
        Fake::new(r)
    }
}

impl Chip for Fake {
    fn get(&mut self, reg: u8) -> u16 {
        self.r[reg as usize]
    }
    fn reset(&mut self, ms: u32) {
        self.resets.push(ms);
        if self.resets.len() > self.works {
            self.r = fresh();
        }
        if let Some((a, v)) = self.stuck {
            self.r[a as usize] = v;
        }
    }
}

/// A good chip is reset all the same, once: what the list doesn't cover isn't to be trusted either.
#[test]
fn a_good_chip_is_reset_once() {
    let mut c = Fake::new(fresh());
    c.r[0x5B] = 0x1234;
    assert_eq!(start(&mut c), Start { before: 0, tries: 1, ok: true });
    assert_eq!((c.resets, c.r), (vec![HOLD_MS], fresh()));
}

/// The chip as it was: seen, and right after one reset, the undocumented registers too.
#[test]
fn the_deaf_chip_is_put_right() {
    let mut c = Fake::deaf();
    assert!(wrong(&mut c) >= 9, "{}", wrong(&mut c));
    let s = start(&mut c);
    assert!(s.ok && s.tries == 1 && s.before >= 9, "{s:?}");
    assert!(c.r == fresh());
}

/// Anything at all in it.
#[test]
fn any_contents_are_put_right() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    for _ in 0..2000 {
        let mut c = Fake::new([0; 128].map(|_: u16| {
            (x ^= x << 13, x ^= x >> 7, x ^= x << 17);
            x as u16
        }));
        c.works = (x >> 20) as usize % TRIES as usize;
        let s = start(&mut c);
        assert!(s.ok && s.before != 0 && s.tries as usize == c.works + 1 && c.r == fresh(), "{s:?}");
    }
}

/// Each register of the list matters by itself, each of its bits, and none of the others.
#[test]
fn every_bit_of_the_list_is_looked_at() {
    for (a, m, _) in AFTER_RESET {
        for b in 0..16 {
            let mut c = Fake::new(fresh());
            c.r[a as usize] ^= 1 << b;
            assert_eq!(wrong(&mut c), (m >> b & 1) as u8, "{a:02X} bit {b}");
        }
    }
}

/// A chip that stays wrong, or gives no ID: a few tries, each longer, and it is said to be wrong.
#[test]
fn a_chip_that_stays_wrong() {
    for (a, m, v) in AFTER_RESET {
        let mut c = Fake::deaf();
        c.stuck = Some((a, v ^ (m & m.wrapping_neg())));
        let s = start(&mut c);
        assert_eq!((s.ok, s.tries), (false, TRIES), "{a:02X}");
        assert_eq!(c.resets, [10, 20, 40, 80]);
    }
    for id in [0x0000, 0xFFFF, 0x4818] {
        let mut c = Fake::new(fresh());
        c.stuck = Some((0, id));
        c.r[0] = id;
        assert_eq!(start(&mut c), Start { before: NO_CHIP, tries: TRIES, ok: false });
    }
}
