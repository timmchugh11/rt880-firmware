//! What the crossband repeater writes to the two BK4819s, and what it may (docs/CROSSBAND.md): the key-up and the unkey as
//! lists the radio side runs, and the guard's rule for them. Here and not in the radio's own code so that the tests run the
//! same lists into a model of the chips ([`crate::xbfake`]). Never sent to a radio: `XB_TX_ENABLED` is false.
//!
//! BK-B (chip 1) sends with the values this firmware has proven on BK-A, in stock's order; BK-A (chip 0) goes on receiving,
//! and has the switches of the PA's supply.
use crate::model::FM_AF;

/// REG_33: BK-A's receive filters and the supplies of its two PAs, and BK-B's one pin in use.
pub const RX_V: u16 = 0x10;
pub const RX_U: u16 = 0x20;
pub const PA_V: u16 = 0x08;
pub const PA_U: u16 = 0x04;
/// BK-B's GPIO 2: the PAs' input and the bias of its diodes are BK-B's, not BK-A's (U402, U403).
pub const B_OUT: u16 = 0x10;
/// REG_7D: the microphone's gain (bits 4-0) at 0, for BK-A's audio through 0 ohms, until the bench says better.
pub const MIC: u16 = 0xE940;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// Register `.1` of chip `.0`.
    Set(u8, u8, u16),
    /// BK-B's register must read back so, or the key-up ends there.
    Same(u8, u16),
    Wait(u8),
    /// BK-B's set-up table, the one BK-A has from the start (its PA off, its switches off, REG_30 0).
    SetUp,
    /// BK-B's transmitted sub-tone, as a slot has it (0 none).
    Tone(u16),
}
use Step::*;

/// What goes out: the frequency (10 Hz) on one band while BK-A receives on the other, and the calibration's words for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Out {
    pub f: u32,
    pub narrow: bool,
    pub tone: u16,
    pub code: u8,
    pub dev: u16,
    pub filter: u16,
}

impl Out {
    /// On 70 cm (BK-A then receives on 2 m).
    pub const fn uhf(&self) -> bool {
        self.f >= 28_000_000
    }

    /// BK-A's receive filter while it is sent.
    pub const fn rx(&self) -> u16 {
        if self.uhf() { RX_V } else { RX_U }
    }

    /// And with the supply of the other band's PA.
    pub const fn both(&self) -> u16 {
        if self.uhf() { RX_V | PA_U } else { RX_U | PA_V }
    }
}

/// The repeater starts: BK-B set up, then asleep until it is needed.
pub const START: [Step; 4] = [Set(1, 0x37, 0x1F0F), Wait(10), SetUp, Set(1, 0x37, 0x1D00)];

/// The key-up. Nothing is on the air before its last line.
pub fn key_up(o: &Out) -> [Step; 28] {
    [
        // BK-B awake, its output shut
        Set(1, 0x37, 0x1F0F),
        Wait(10),
        Set(1, 0x33, 0x0000),
        Set(1, 0x36, 0x007F),
        Set(1, 0x30, 0x0000),
        Set(1, 0x47, 0x6040),
        Set(1, 0x43, if o.narrow { 0x4048 } else { 0x3028 }),
        Set(1, 0x47, 0x6140),
        Set(1, 0x38, o.f as u16),
        Set(1, 0x39, (o.f >> 16) as u16),
        // where it will send, before the PA has its supply
        Same(0x38, o.f as u16),
        Same(0x39, (o.f >> 16) as u16),
        Tone(o.tone),
        // neither the compander nor the scrambler
        Set(1, 0x31, 0x0000),
        Set(1, 0x74, o.filter),
        Set(1, 0x44, 0x9009),
        Set(1, 0x45, 0x31A9),
        // BK-A's audio comes with the pre-emphasis it was sent with: none here
        Set(1, 0x2B, FM_AF | 1),
        Set(1, 0x7D, MIC),
        Set(1, 0x40, o.dev),
        Set(1, 0x37, 0x1D0F),
        Wait(10),
        Set(1, 0x52, 0x028F),
        Set(1, 0x30, 0x0200),
        Set(1, 0x30, 0xC1FE),
        // the PA's supply, its input from BK-B, then the drive
        Set(0, 0x33, o.both()),
        Set(1, 0x33, B_OUT),
        Set(1, 0x36, (o.code as u16) << 10 | 0x00FF),
    ]
}

/// The unkey: the drive, the PA's supply (BK-A receiving on), then BK-B to sleep. Every write one the guard always lets
/// through, so it is the same whatever stopped the key-up, and where.
pub fn unkey(rx: u16) -> [Step; 8] {
    [
        Set(1, 0x36, 0x007F),
        Set(0, 0x33, rx),
        Set(1, 0x33, 0x0000),
        Set(1, 0x30, 0x0000),
        Set(1, 0x47, 0x6040),
        Set(1, 0x70, 0x0000),
        Set(1, 0x51, 0x0000),
        Set(1, 0x37, 0x1D00),
    ]
}

/// BK-A's audio on its way out (Ferrite's Reopen), or BK-B's input shut in the hang time (its Drop).
pub const fn relay(on: bool) -> Step {
    Set(1, 0x30, if on { 0xC1FE } else { 0xC3FA })
}

/// The two chips' bus.
pub trait Regs {
    /// False: the guard refused it.
    fn set(&mut self, chip: u8, reg: u8, v: u16) -> bool;
    fn get(&mut self, chip: u8, reg: u8) -> u16;
    fn wait(&mut self, ms: u8);
    fn set_up(&mut self) -> bool;
    fn tone(&mut self, t: u16) -> bool;
}

fn one(s: Step, r: &mut impl Regs) -> Result<(), &'static str> {
    let ok = match s {
        Set(chip, reg, v) => r.set(chip, reg, v),
        Same(reg, v) if r.get(1, reg) != v => return Err("second chip didn't tune"),
        Same(..) => true,
        Wait(ms) => {
            r.wait(ms);
            true
        }
        SetUp => r.set_up(),
        Tone(t) => r.tone(t),
    };
    if ok { Ok(()) } else { Err("refused by the guard") }
}

/// A list, to its end or to the first step that fails.
pub fn run(l: &[Step], r: &mut impl Regs) -> Result<(), &'static str> {
    l.iter().try_for_each(|&s| one(s, r))
}

/// BK-B on the air; or why not, and it is off again.
pub fn key(o: &Out, r: &mut impl Regs) -> Result<(), &'static str> {
    let k = run(&key_up(o), r);
    if k.is_err() {
        off(o.rx(), r);
    }
    k
}

/// BK-B off the air: every step, whatever became of the one before. `rx`: BK-A's receive filter now.
pub fn off(rx: u16, r: &mut impl Regs) {
    for s in unkey(rx) {
        let _ = one(s, r);
    }
}

/// The guard: what BK-B may be sent, and BK-A's REG_33 besides what it always may. `armed`: a key-up is under way or on;
/// `most`: the calibration's code for it.
pub fn may(chip: u8, reg: u8, v: u16, armed: bool, most: u8) -> bool {
    match (chip, reg) {
        (0, 0x33) => armed && (v == RX_V | PA_U || v == RX_U | PA_V),
        (0, _) | (_, 0x00) => false,
        // no receiver there, so nothing but its transmitter's own values
        (_, 0x30) => v == 0 || armed && matches!(v, 0x0200 | 0xC1FE | 0xC3FA),
        (_, 0x33) => v == 0 || armed && v == B_OUT,
        (_, 0x36) => v == 0 || v == 0x007F || armed && v & 0x03FF == 0x00FF && (v >> 10) as u8 <= most,
        (_, 0x51) => v & 0x8000 == 0 || armed,
        (_, 0x7D) => v & !0x001F == MIC,
        _ => true,
    }
}
