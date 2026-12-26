//! The RT-880G's GPS receiver, the wires: its one line comes in on PA3, USART2's receive (docs/GPS.md). Nothing goes back to it.
//!
//! What is asked for (off, or on at a rate) is the app's to say ([rt880_app::gps]); here the bytes are taken by USART2's
//! interrupt into a ring and handed to the app from the main loop (a byte doesn't end the core's sleep between two passes).
//! With the receiver off the port and its interrupt are off, so a radio without one pays for a comparison a pass.
//!
//! **Noise can't hold the radio up:** an interrupt comes once a frame at the most, 960 a second at 9600 baud, below the
//! transmitter's clock and the audio's; a line held low is one framing error, then nothing until it goes high again.
use super::*;
use core::sync::atomic::{AtomicU16, AtomicU8};
use rt880_app::gps::Line;

const U2: u32 = 0x4000_4400;
pub(crate) const IRQ: u32 = 38;
const RXD: Pin = Pin(PA, 3);

/// 0.27 s at 9600 baud. A new screen drawn takes up to 0.3 s, now and then a sentence is lost over it; nothing else takes so long.
static mut RING: [u8; 256] = [0; 256];
/// Where the next byte goes and which is read next; the same: empty.
static HEAD: AtomicU8 = AtomicU8::new(0);
static TAIL: AtomicU8 = AtomicU8::new(0);
static BYTES: AtomicU32 = AtomicU32::new(0);
/// Framing errors, noise, overruns, and bytes the ring had no room for.
static ERRORS: [AtomicU16; 4] = [const { AtomicU16::new(0) }; 4];
/// Something is missing (a byte lost, spoilt or overrun, or the port just on): nothing goes into the ring before the next
/// sentence's start, so the halves of two are never read as one (their sum would be right once in 256).
static GAP: AtomicBool = AtomicBool::new(true);

/// One more of these errors (the interrupt alone writes them).
fn count(k: usize) {
    ERRORS[k].store(ERRORS[k].load(Relaxed).saturating_add(1), Relaxed);
}

/// USART2's interrupt. Reading the status, then the data, clears both.
pub(crate) unsafe extern "C" fn irq() {
    let (st, b) = (rd(U2), rd(U2 + 4) as u8);
    for k in 0..3 {
        if st & 2 << k != 0 {
            count(k);
        }
    }
    BYTES.store(BYTES.load(Relaxed).wrapping_add(1), Relaxed);
    if st & (1 << 1 | 1 << 3) != 0 {
        GAP.store(true, Relaxed);
    }
    // a frame without its stop bit isn't a byte: another rate, a line held low, or noise
    if st & 1 << 1 != 0 {
        return;
    }
    if b == b'$' {
        GAP.store(false, Relaxed);
    } else if GAP.load(Relaxed) {
        return;
    }
    let h = HEAD.load(Relaxed);
    if h.wrapping_add(1) == TAIL.load(Acquire) {
        count(3);
        GAP.store(true, Relaxed);
        return;
    }
    // SAFETY: a free place: the main loop reads only up to the head, moved below
    unsafe { (*addr_of_mut!(RING))[h as usize] = b };
    HEAD.store(h.wrapping_add(1), Release);
}

fn line() -> Line {
    let [framing, noise, overrun, lost] = [0, 1, 2, 3].map(|k: usize| ERRORS[k].load(Relaxed));
    Line { bytes: BYTES.load(Relaxed), framing, noise, overrun, lost }
}

/// Hand over at so many, or once the line has been quiet so long (a sentence's end).
const MANY: u8 = 128;
const QUIET_MS: u32 = 20;
/// The counts alone, this often.
const TELL_MS: u32 = 500;

pub(crate) struct Gps {
    /// What the port is set to: the rate, and the power line high.
    set: Option<(u32, bool)>,
    head: u8,
    at: u32,
    told: u32,
}

/// At auto power off: the port off, the receiver without power.
pub(crate) fn off() {
    port_off();
    pb9(PB9_GPS, false);
}

/// The port and its interrupt off, its pin as at a start; what was heard is gone.
fn port_off() {
    wr(NVIC_ICER + 4 * (IRQ / 32), 1 << (IRQ % 32));
    modify(CRM_APB1EN, 0, 1 << 17);
    wr(U2 + 0x0C, 0);
    modify(CRM_APB1EN, 1 << 17, 0);
    TAIL.store(HEAD.load(Relaxed), Relaxed);
    GAP.store(true, Relaxed);
    RXD.input(false);
}

impl Gps {
    pub const fn new() -> Gps {
        Gps { set: None, head: 0, at: 0, told: 0 }
    }

    /// Every pass of the main loop.
    pub fn poll(&mut self, app: &mut App, t: u32) {
        let want = app.gps_line();
        if want != self.set {
            self.start(want);
        }
        if want.is_none() {
            return;
        }
        let (h, tail) = (HEAD.load(Acquire), TAIL.load(Relaxed));
        if h != self.head {
            (self.head, self.at) = (h, t);
        }
        let n = h.wrapping_sub(tail);
        if n >= MANY || n != 0 && t.wrapping_sub(self.at) >= QUIET_MS {
            let end = if h < tail { 256 } else { h as usize };
            // SAFETY: the interrupt writes only outside tail..head, and the tail moves after this
            let b = unsafe { &(&(*addr_of_mut!(RING)))[tail as usize..end] };
            app.gps_rx(b, line());
            TAIL.store(end as u8, Release);
        } else if t.wrapping_sub(self.told) >= TELL_MS {
            self.told = t;
            app.gps_rx(&[], line());
        }
    }

    fn start(&mut self, want: Option<(u32, bool)>) {
        port_off();
        self.set = want;
        pb9(PB9_GPS, want.is_some_and(|w| w.1)); // (once: another rate leaves it as it is)
        let Some((baud, _)) = want else { return };
        modify(CRM_APB1EN, 0, 1 << 17); // USART2's clock
        RXD.mode(2, 7, 1); // with its pull-up: no receiver, silence
        // APB1 is a quarter of the core's clock with the PLL on (clocks_135), the core's own without it
        let clk = if hz() > 100_000_000 { hz() / 4 } else { hz() };
        wr(U2 + 0x10, 0);
        wr(U2 + 0x14, 0);
        wr(U2 + 0x08, (clk + baud / 2) / baud);
        wr(U2 + 0x0C, 1 << 13 | 1 << 5 | 1 << 2); // on, its receive interrupt, receive
        let _ = (rd(U2), rd(U2 + 4));
        wr(NVIC_ICPR + 4 * (IRQ / 32), 1 << (IRQ % 32));
        wr(NVIC_ISER + 4 * (IRQ / 32), 1 << (IRQ % 32));
    }
}
