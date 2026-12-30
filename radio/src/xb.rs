//! The crossband repeater's radio side (docs/CROSSBAND.md): BK-A listens as it always does, BK-B sends. In the radio's image
//! only with `XB_TX_ENABLED`, which is false: **none of this has ever run on a radio.**
//!
//! The key-up and the unkey are `rt880_app::xbkey`'s lists. The guard lets BK-B's writes through by that module's rule while
//! [`SENDS`] and `TX_ARMED` are both set, and then nothing of BK-A's own transmitter but the other band's PA supply. The
//! transmitter's own clock (SysTick) is set before anything is armed, without PTT's rule: nobody holds a key here.
use super::*;
use rt880_app::model::{Slot, XB_TX_ENABLED, XB_TX_FIRST};
use rt880_app::xbkey::{self, Out, Regs};
use rt880_app::xbrun::{Chips, Heard, KeyUp};

// A receive-only build has no repeater, and so no rule for BK-B but its sleep values (`bk_write_ok`).
const _: () = assert!(!XB_TX_ENABLED || rt880_app::TRANSMITS);

/// The key-up under way or on is BK-B's (with `TX_ARMED`).
pub static SENDS: AtomicBool = AtomicBool::new(false);
/// What BK-A receives goes to BK-B alone: the speaker's amplifier stays off.
pub static HUSH: AtomicBool = AtomicBool::new(false);
/// While it is new: a pass at most.
const FIRST_LIMIT_MS: u32 = 10_000;

/// The guard's word for a write that is the repeater's alone: Some, whether it may.
#[inline(always)]
pub fn guard(c: usize, reg: u8, v: u16) -> Option<bool> {
    if !XB_TX_ENABLED {
        return None;
    }
    let armed = TX_ARMED.load(Relaxed) && SENDS.load(Relaxed) && whole::whole() && CHIPS_OK.load(Relaxed);
    let may = xbkey::may(c as u8, reg, v, armed, TX_CODE_MAX.load(Relaxed) as u8);
    // (BK-A: what it always may be sent, it still may; its own transmitter's values never while BK-B sends)
    (c == 1 || may).then_some(may)
}

/// BK-A's own transmitter may be armed: not while BK-B sends, nor with an image that isn't whole, nor with a chip that isn't right.
#[inline(always)]
pub fn a_armed() -> bool {
    TX_ARMED.load(Relaxed) && whole::whole() && CHIPS_OK.load(Relaxed) && !(XB_TX_ENABLED && SENDS.load(Relaxed))
}

/// BK-B's part of `tx_kill` (whose BK-A REG_33 0 has already taken the PA's supply): every write one that always passes.
#[inline(always)]
pub fn kill() {
    if XB_TX_ENABLED && SENDS.swap(false, Relaxed) {
        bk_idle(1);
        for (reg, v) in [(0x36, 0x007F), (0x33, 0), (0x30, 0), (0x37, 0x1D00)] {
            bk_write(1, reg, v);
        }
    }
}

struct Bus;

impl Regs for Bus {
    fn set(&mut self, chip: u8, reg: u8, v: u16) -> bool {
        bk_write(chip as usize, reg, v)
    }

    fn get(&mut self, chip: u8, reg: u8) -> u16 {
        bk_read(chip as usize, reg)
    }

    fn wait(&mut self, ms: u8) {
        delay_ms(ms as u32);
    }

    fn set_up(&mut self) -> bool {
        BK_RX_INIT.iter().all(|&(reg, v)| bk_write(1, reg, v))
    }

    fn tone(&mut self, t: u16) -> bool {
        tx_subtone(1, t, 1) // (Subtone level's Normal, whatever is set: the repeater's checks were made with it)
    }
}

/// What the repeater's radio side keeps between passes.
pub struct Side {
    /// Its cut-off's reason, to be told.
    why: Option<&'static str>,
    /// The key-up: when, how long at most, its deviation.
    at: u32,
    limit: u32,
    dev: u16,
}

impl Side {
    pub const fn new() -> Self {
        Side { why: None, at: 0, limit: 0, dev: 0 }
    }

    /// SysTick turned it off (`TX_CUT`).
    pub fn cut(&mut self, why: &'static str) {
        self.why = Some(why);
    }
}

pub struct Pair<'a> {
    pub rx: &'a mut Rx,
    pub side: &'a mut Side,
    /// The slot BK-A was on, for the main loop.
    pub on: usize,
    /// The digits heard count (0 4 3).
    pub dtmf: bool,
}

impl Pair<'_> {
    /// BK-A's receive filter now.
    fn filter(&self) -> u16 {
        if self.rx.want.is_some_and(|w| w.0 >= 24_000_000) { xbkey::RX_U } else { xbkey::RX_V }
    }

    /// Off and asleep: disarmed first, each write one that always passes.
    pub fn off(&mut self) {
        if SENDS.load(Relaxed) {
            TX_ARMED.store(false, Relaxed);
            TX_CODE_MAX.store(0, Relaxed);
            xbkey::off(self.filter(), &mut Bus);
            SENDS.store(false, Relaxed);
        }
    }

    /// The cable drives BK-A (a bench tool): off, and it waits.
    pub fn paused(&mut self) {
        if SENDS.load(Relaxed) {
            self.off();
            self.side.cut("the cable has the receiver");
        }
    }

    /// The callsign in CW from BK-B's generator, its microphone input off; any key or the clock ends it.
    fn cw(&mut self, id: &[u8]) {
        use ferrite_core::tonegen::{cw_ms, Cw, CW_HZ, CW_WPM, TONE_LEAD_MS};
        let ms = cw_ms(id, CW_WPM) + TONE_LEAD_MS as u32;
        if !TX_ARMED.load(Relaxed) || now().wrapping_sub(self.side.at) + ms + 1000 > self.side.limit {
            return;
        }
        TX_LEFT.store((ms + 1000) / TICK_MS, Relaxed);
        let word = ((CW_HZ as u64 * 1_032_444 + 50_000) / 100_000) as u16;
        bk_write(1, 0x70, 0x0000);
        bk_write(1, 0x40, (self.side.dev & 0xF000) | 0x043C);
        bk_write(1, 0x30, 0xC3FA);
        bk_write(1, 0x71, word);
        let (t0, mut at, mut up) = (now(), 0, now());
        for (on, ms) in core::iter::once((false, TONE_LEAD_MS)).chain(Cw::new(id, CW_WPM)) {
            bk_write(1, 0x70, if on { 0x8000 | 0x17 << 8 } else { 0x0000 });
            at += ms as u32;
            while now().wrapping_sub(t0) < at {
                if scan() == 0 {
                    up = now();
                }
                if now().wrapping_sub(up) >= 20 || !TX_ARMED.load(Relaxed) {
                    return;
                }
                delay_ms(1);
            }
        }
    }
}

impl Chips for Pair<'_> {
    fn start(&mut self) -> Result<(), &'static str> {
        self.rx.sweep_off();
        if self.rx.counting {
            self.rx.count_off();
        }
        self.rx.wake();
        xbkey::run(&xbkey::START, &mut Bus)
    }

    fn listen(&mut self, now: u32, slot: usize, sl: &Slot, loud: bool) -> Heard {
        HUSH.store(!loud, Relaxed);
        let one = [*sl; rt880_app::SLOTS];
        let quiet = Ctl { aprs: false, mark: false, dec: Kind::Off, watch: 0, monitor: 0, mute: 0, off: 0, tail_rx: false, bass: false, tone_scan: false, save: 0, input: 0, scan: false, zones: false, dtmf: self.dtmf };
        self.on = self.rx.poll(now, &one, slot, quiet);
        let open = if self.rx.open { Some(true) } else { self.rx.verdict };
        Heard { open, wait: self.rx.tone_wait, dbm: self.rx.rssi[slot] }
    }

    fn key(&mut self, k: &KeyUp) -> Result<(), &'static str> {
        // this side's own checks, whatever the UI has allowed
        let f = k.sl.tx_f();
        if self.rx.txing || TX_ARMED.load(Relaxed) {
            return Err("already transmitting");
        }
        if !whole::whole() {
            return Err("the firmware isn't whole");
        }
        if !matches!(f, 13_600_000..=17_400_000 | 40_000_000..=48_000_000) || ferrite_core::txplan::emergency(f) {
            return Err("not a transmit range");
        }
        if !matches!(k.sl.mode, 0 | 1) || self.rx.ant {
            return Err("FM and NFM on A1 only");
        }
        let narrow = k.sl.mode == 1;
        let cal = tx_cal(f, if XB_TX_FIRST { 0 } else { k.power.min(1) }, narrow).filter(|c| matches!(c.route, 3 | 4)).ok_or("not calibrated here")?;
        let out = Out { f, narrow, tone: k.sl.tone, code: cal.code, dev: cal.dev, filter: cal.filter };
        if !self.rx.tuned || self.filter() != out.rx() {
            return Err("both on one band");
        }
        self.side.why = None;
        let most = if XB_TX_FIRST { FIRST_LIMIT_MS } else { TX_LIMIT_MS };
        (self.side.at, self.side.limit, self.side.dev) = (now(), most, cal.dev);
        TX_CODE_MAX.store(cal.code as u32, Relaxed);
        tx_clock(false, k.limit_ms.min(most));
        SENDS.store(true, Relaxed);
        TX_ARMED.store(true, Relaxed);
        let done = xbkey::key(&out, &mut Bus);
        if done.is_err() {
            self.off();
        }
        done
    }

    fn relay(&mut self, on: bool) {
        let _ = xbkey::run(&[xbkey::relay(on)], &mut Bus);
    }

    fn unkey(&mut self, id: &[u8]) {
        if !id.is_empty() {
            self.cw(id);
        }
        self.off();
    }

    fn cut(&mut self) -> Option<&'static str> {
        self.side.why.take()
    }
}
