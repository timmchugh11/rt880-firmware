//! The simulator's and the tests' two BK4819s: their registers, and what the schematic says those put on the air
//! (docs/CROSSBAND.md). It runs the same lists as the radio would (`xbkey`), and after every single write it checks what
//! would be on the air against what was asked for: the first thing wrong is kept in [`Pair::bad`].
use crate::model::Slot;
use crate::xbkey::{self, Out, Regs, Step};
use crate::xbrun::{Chips, Heard, KeyUp};

/// The squelch's worst time after a retune, and a tone's.
const SETTLE_MS: u32 = 105;
const TONE_MS: u32 = 200;
/// The made-up calibration: the drive's code at Low and Mid.
const CODES: [u8; 2] = [20, 34];

/// A signal at the antenna.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Signal {
    pub f: u32,
    pub tone: u16,
    pub dbm: i16,
}

/// A carrier at the antenna, from whichever chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Air {
    pub chip: u8,
    pub f: u32,
    /// The drive's code.
    pub code: u8,
    pub audio: bool,
}

pub struct Pair {
    pub now: u32,
    /// What is on the air around it.
    pub world: [Option<Signal>; 4],
    reg: [[u16; 128]; 2],
    /// The key-up under way or on: what may be sent, until when.
    want: Option<(Out, u32)>,
    /// BK-A's slot, since when it is on it, and since when it hears something there.
    on: Option<Slot>,
    since: u32,
    heard_at: Option<u32>,
    cut: Option<&'static str>,
    /// How often it was keyed, what it sent last, the callsigns sent, and whether it was started.
    pub keyed: u32,
    pub tone: u16,
    pub ids: u32,
    pub loud: bool,
    pub started: bool,
    /// Registers written since the start.
    pub writes: u32,
    /// The guard refuses this write of the next key-up (0: none).
    pub refuse: u32,
    nth: Option<u32>,
    /// When BK-A was last listened to.
    last: u32,
    /// BK-B's frequency reads back wrong.
    pub deaf: bool,
    /// The radio side's own limit, shorter than what is asked for.
    pub limit_ms: u32,
    /// The first thing that was wrong.
    pub bad: Option<&'static str>,
}

impl Default for Pair {
    fn default() -> Self {
        Self::new()
    }
}

impl Pair {
    pub const fn new() -> Self {
        let mut reg = [[0; 128]; 2];
        // as this firmware leaves them: BK-A receiving, BK-B asleep
        (reg[0][0x30], reg[0][0x33]) = (0xBFF1, xbkey::RX_V);
        reg[1][0x37] = 0x1D00;
        Pair { now: 0, world: [None; 4], reg, want: None, on: None, since: 0, heard_at: None, cut: None, keyed: 0, tone: 0, ids: 0, loud: false, started: false, writes: 0, refuse: 0, nth: None, last: 0, deaf: false, limit_ms: u32::MAX, bad: None }
    }

    /// Time passes: the transmitter's own clock runs without the main loop, as SysTick's does.
    pub fn at(&mut self, now: u32) {
        self.now = now;
        if self.want.is_some_and(|(_, until)| (until.wrapping_sub(now) as i32) <= 0) {
            self.off();
            self.cut = Some("the radio's own limit");
        }
    }

    pub fn reg(&self, chip: u8, reg: u8) -> u16 {
        self.reg[chip as usize][reg as usize]
    }

    /// What is on the air now, by the schematic: a chip sending, its diodes biased, the PA's supply on and its drive up.
    pub fn air(&self) -> Option<Air> {
        let (a, b) = (&self.reg[0], &self.reg[1]);
        let chip = (b[0x33] & xbkey::B_OUT != 0) as usize;
        let r = &self.reg[chip];
        // REG_30: the synthesizer, the PA's gain stage, the transmitter; REG_36: the ramp's output and its level
        let sends = r[0x30] & 0x00FA == 0x00FA && r[0x36] & 0x0080 != 0 && r[0x36] >> 8 != 0;
        let supply = a[0x33] & (xbkey::PA_V | xbkey::PA_U) != 0;
        (sends && supply).then(|| Air { chip: chip as u8, f: (r[0x39] as u32) << 16 | r[0x38] as u32, code: (r[0x36] >> 10) as u8, audio: r[0x30] & 0x0004 != 0 })
    }

    /// BK-B asleep, its output shut, and neither PA supplied: how everything must end.
    pub fn quiet(&self) -> bool {
        let (a, b) = (&self.reg[0], &self.reg[1]);
        self.air().is_none() && a[0x33] & (xbkey::PA_V | xbkey::PA_U) == 0 && b[0x33] == 0 && b[0x30] == 0 && b[0x37] == 0x1D00 && b[0x36] & 0x0080 == 0
    }

    fn wrong(&mut self, why: &'static str) {
        self.bad = self.bad.or(Some(why));
    }

    /// After every write.
    fn check(&mut self) {
        let (a, b) = (self.reg[0], self.reg[1]);
        let pa = a[0x33] & (xbkey::PA_V | xbkey::PA_U);
        if a[0x30] & 0x0001 == 0 || a[0x33] & (xbkey::RX_V | xbkey::RX_U) == 0 {
            self.wrong("BK-A stopped receiving");
        }
        if a[0x30] & 0x000A != 0 {
            self.wrong("BK-A sends");
        }
        if pa == 0x0C || pa == xbkey::PA_V && a[0x33] & xbkey::RX_V != 0 || pa == xbkey::PA_U && a[0x33] & xbkey::RX_U != 0 {
            self.wrong("a PA on the band received");
        }
        if b[0x30] & 0x0001 != 0 {
            self.wrong("BK-B receives");
        }
        if pa != 0 && self.want.is_none() {
            self.wrong("a PA supplied with nothing to send");
        }
        let Some(air) = self.air() else { return };
        let Some((o, _)) = self.want else { return self.wrong("on the air unasked") };
        if air.chip != 1 {
            self.wrong("the wrong chip on the air");
        }
        if air.f != o.f || o.uhf() != (pa == xbkey::PA_U) {
            self.wrong("on the air on the wrong frequency or band");
        }
        if air.code > o.code {
            self.wrong("more power than asked for");
        }
    }

    fn off(&mut self) {
        let rx = self.reg[0][0x33] & (xbkey::RX_V | xbkey::RX_U);
        xbkey::off(rx, self);
        self.want = None;
        self.check();
    }

    /// The key-up of `o`, for `ms` at most.
    pub fn send(&mut self, o: Out, ms: u32) -> Result<(), &'static str> {
        self.want = Some((o, self.now.wrapping_add(ms)));
        self.nth = Some(0);
        let k = xbkey::key(&o, self);
        self.nth = None;
        if k.is_err() {
            self.want = None;
            self.check();
        }
        k
    }

    /// One step of a list by itself, a key-up of `o` under way (the tests' own).
    pub fn step(&mut self, o: Option<Out>, s: Step) -> Result<(), &'static str> {
        self.want = o.map(|o| (o, u32::MAX));
        xbkey::run(&[s], self)
    }
}

impl Regs for Pair {
    fn set(&mut self, chip: u8, reg: u8, v: u16) -> bool {
        self.writes += 1;
        let (armed, most) = (self.want.is_some(), self.want.map_or(0, |(o, _)| o.code));
        // BK-A's REG_33 with a receive filter alone is what it always may be sent
        let refused = match &mut self.nth {
            Some(n) => {
                *n += 1;
                *n == self.refuse
            }
            None => false,
        };
        if refused {
            (self.nth, self.refuse) = (None, 0);
        }
        if refused || !xbkey::may(chip, reg, v, armed, most) && !(chip == 0 && reg == 0x33 && matches!(v, xbkey::RX_V | xbkey::RX_U)) {
            return false;
        }
        self.reg[chip as usize][reg as usize] = v;
        self.check();
        true
    }

    fn get(&mut self, chip: u8, reg: u8) -> u16 {
        self.reg[chip as usize][reg as usize] ^ (self.deaf && chip == 1) as u16
    }

    fn wait(&mut self, _: u8) {}

    fn set_up(&mut self) -> bool {
        [(0x30, 0), (0x33, 0), (0x36, 0x007F)].into_iter().all(|(reg, v)| self.set(1, reg, v))
    }

    fn tone(&mut self, t: u16) -> bool {
        self.tone = t;
        self.set(1, 0x51, if t == 0 { 0 } else { 0x904A })
    }
}

impl Chips for Pair {
    fn start(&mut self) -> Result<(), &'static str> {
        self.started = true;
        xbkey::run(&xbkey::START, self)
    }

    fn listen(&mut self, now: u32, _: usize, sl: &Slot, loud: bool) -> Heard {
        self.at(now);
        self.loud = loud;
        // (after PTT's own transmission it starts again too)
        if self.on.is_none_or(|o| o.f != sl.f || o.mode != sl.mode) || now.wrapping_sub(self.last) > 100 {
            if self.air().is_some() {
                self.wrong("BK-A moved while BK-B sends");
            }
            (self.reg[0][0x38], self.reg[0][0x39]) = (sl.f as u16, (sl.f >> 16) as u16);
            self.reg[0][0x33] = if sl.f >= 28_000_000 { xbkey::RX_U } else { xbkey::RX_V };
            (self.since, self.heard_at) = (now, None);
        }
        (self.on, self.last) = (Some(*sl), now);
        let best = self.world.iter().flatten().filter(|s| s.f.abs_diff(sl.f) <= 600).max_by_key(|s| s.dbm).copied();
        let dbm = best.map_or(-125, |s| s.dbm);
        if now.wrapping_sub(self.since) < SETTLE_MS {
            return Heard { open: None, wait: false, dbm };
        }
        let level = best.filter(|s| s.dbm > -120);
        let Some(s) = level else {
            self.heard_at = None;
            return Heard { open: Some(false), wait: false, dbm };
        };
        let at = *self.heard_at.get_or_insert(now);
        if sl.rx_tone == 0 {
            return Heard { open: Some(true), wait: false, dbm };
        }
        let known = now.wrapping_sub(at) >= TONE_MS;
        Heard { open: Some(known && s.tone == sl.rx_tone), wait: !known, dbm }
    }

    fn key(&mut self, k: &KeyUp) -> Result<(), &'static str> {
        self.keyed += 1;
        let o = Out { f: k.sl.tx_f(), narrow: k.sl.mode == 1, tone: k.sl.tone, code: CODES[k.power.min(1) as usize], dev: if k.sl.mode == 1 { 0x34CC } else { 0x34F0 }, filter: 0xF50B };
        self.send(o, k.limit_ms.min(self.limit_ms))
    }

    fn relay(&mut self, on: bool) {
        let _ = xbkey::run(&[xbkey::relay(on)], self);
    }

    fn unkey(&mut self, id: &[u8]) {
        self.ids += !id.is_empty() as u32;
        self.off();
    }

    fn cut(&mut self) -> Option<&'static str> {
        self.cut.take()
    }
}
