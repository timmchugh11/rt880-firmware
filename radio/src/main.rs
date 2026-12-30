#![no_std]
#![no_main]
// what only a key-up uses is still here to be read, but not in a receive-only image
#![cfg_attr(not(feature = "transmit"), allow(dead_code))]
//! The firmware for the radio itself: the hardware side of `rt880-app`. One main loop: the keys, the receivers, the UI,
//! the cable, the transmitter. What it holds to:
//!
//! - **Transmit** goes through one place (`Rx::tx_on`), inside its own limits whatever the UI allowed, and every BK4819
//!   write through a guard (`bk_write_ok`) that lets transmit values through only while that is keyed. The transmit
//!   lines are driven off first thing at start, and on a panic or a hard fault.
//! - **Receive only, unless it is built with `--transmit`** (the cargo feature `transmit`): without it no key-up is compiled in, and
//!   the guard lets no transmit value through, armed or not (`rx_ok`, proved for every value as it is compiled). The DEBUG message
//!   answers only what is read without the feature `diag`.
//! - **A radio with another bootloader** than the one this was tried beside is receive only too (`known_radio`).
//! - **The tx-bench build** (a cargo feature: `python tools/build.py --bench`) transmits dry only: the guard refuses
//!   the PA's switches and its drive whatever is keyed (`dry_ok`), and the cable may key it for 10 s (app/src/bench.rs).
//! - **The SPI flash** is written only where app/src/flashmap.rs says: the owner's data by the store, the pages' and the
//!   name fonts' areas by an install over the cable alone. The driver refuses the rest, the
//!   factory calibration first of all. The MCU's flash is never written.
//! - **Clocks:** the internal 8 MHz clock into the PLL, 135 MHz; time from the cycle counter. Interrupts: SysTick, 10 ms (it turns
//!   the transmitter off if the main loop doesn't, and restarts a radio whose main loop has stopped); USART6, the cable's
//!   bytes both ways; and while Console listens TMR6 with PendSV, the sound. The main loop sleeps between them when nothing is in a hurry.
//!
//! The stock bootloader runs before this on every power-on: holding PTT at power-on enters it, and Radtel's own
//! updater puts any other application back.
use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use cortex_m_rt::{entry, exception, ExceptionFrame};
use ferrite_ui::panel::Panel;
use rt880_app::decoders::{Decoder, Kind};
use rt880_app::link::{Link, Port};
use rt880_app::model::bk_receives;
use rt880_app::flashmap::may_write;
use rt880_app::store::{Done, Flash, FAULT};
use rt880_app::{fonts, App, Ev, Key, Live};

mod gps;
mod whole;
mod xb;
use rt880_app::model::XB_TX_ENABLED;

#[inline(always)]
fn rd(a: u32) -> u32 {
    // SAFETY: a peripheral or system register of the AT32F423
    unsafe { read_volatile(a as *const u32) }
}

#[inline(always)]
fn wr(a: u32, v: u32) {
    // SAFETY: as rd
    unsafe { write_volatile(a as *mut u32, v) }
}

#[inline(always)]
fn modify(a: u32, clear: u32, set: u32) {
    wr(a, rd(a) & !clear | set)
}

// ---- The core, clocks, time ----

const APP_BASE: u32 = 0x0800_2800;
const SYST_CSR: u32 = 0xE000_E010;
const SYST_CVR: u32 = 0xE000_E018;
const VTOR: u32 = 0xE000_ED08;
const DEMCR: u32 = 0xE000_EDFC;
const DWT_CTRL: u32 = 0xE000_1000;
const CYCCNT: u32 = 0xE000_1004;
const WDT_CMD: u32 = 0x4000_3000;

const CRM: u32 = 0x4002_3800;
const CRM_CTRL: u32 = CRM;
const CRM_CFG: u32 = CRM + 0x08;
const CRM_AHBEN1: u32 = CRM + 0x30;
const CRM_AHBEN2: u32 = CRM + 0x34;
const CRM_APB1EN: u32 = CRM + 0x40;
const CRM_APB2EN: u32 = CRM + 0x44;
const CRM_CTRLSTS: u32 = CRM + 0x74;
const CRM_MISC1: u32 = CRM + 0xA0;
const CRM_MISC2: u32 = CRM + 0xA4;

/// The core clock now: 8 MHz from the internal clock until clocks_135.
static SYS_HZ: AtomicU32 = AtomicU32::new(8_000_000);

fn hz() -> u32 {
    SYS_HZ.load(Relaxed)
}

const CRM_PLLCFG: u32 = CRM + 0x04;
const FLASH_PSR: u32 = 0x4002_3C00;

/// The core at 135 MHz, as fagci's firmware runs this radio (rt880-fw, board.cpp clock_init): the PLL from the
/// internal 8 MHz clock (fagci's own fallback; the crystal didn't start here), ns 135, ms 1, fr /4; AHB /1, APB1 /4,
/// APB2 /1; flash wait 4. fagci chose it so the display's SPI clock (APB2 / 4 = 33.75 MHz) keeps its harmonics out of
/// 440-470 MHz. The PLL goes off first: its settings only take while it is off, and the bootloader leaves it on (at
/// 24 MHz, measured in the v0.10 lab).
fn clocks_135() -> bool {
    modify(CRM_CTRL, 1 << 24, 0);
    wr(FLASH_PSR, rd(FLASH_PSR) & !7 | 4);
    modify(CRM_MISC1, 0, 1 << 12);
    let p = rd(CRM_PLLCFG) & !(1 << 22 | 0x1FF << 6 | 0xF | 0b111 << 16);
    wr(CRM_PLLCFG, p | 135 << 6 | 1 | 2 << 16);
    modify(CRM_CTRL, 0, 1 << 24);
    let mut n = 0u32;
    while rd(CRM_CTRL) & (1 << 25) == 0 {
        n += 1;
        if n > 2_000_000 {
            return false;
        }
    }
    modify(CRM_CFG, 0xF << 4 | 0b111 << 10 | 0b111 << 13, 5 << 10);
    modify(CRM_MISC2, 0, 0x30);
    modify(CRM_CFG, 0b11, 2);
    n = 0;
    while rd(CRM_CFG) >> 2 & 0b11 != 2 && n < 2_000_000 {
        n += 1;
    }
    modify(CRM_MISC2, 0x30, 0);
    if rd(CRM_CFG) >> 2 & 0b11 != 2 {
        return false;
    }
    SYS_HZ.store(135_000_000, Relaxed);
    true
}

// Before the runtime starts (cortex-m-rt's __pre_init): no interrupts (the bootloader's could still be live),
// SysTick stopped, this image's vector table (APP_BASE at VTOR), then whole.rs's first check.
core::arch::global_asm!(
    ".section .text.__pre_init,\"ax\",%progbits",
    ".global __pre_init",
    ".type __pre_init,%function",
    ".thumb_func",
    "__pre_init:",
    "cpsid i",
    "ldr r0, =0xE000E010",
    "movs r1, #0",
    "str r1, [r0]",
    "ldr r0, =0xE000ED08",
    "ldr r1, =0x08002800",
    "str r1, [r0]",
    "b {first}",
    ".ltorg",
    first = sym whole::first,
);
const _: () = assert!(APP_BASE == 0x0800_2800 && SYST_CSR == 0xE000_E010 && VTOR == 0xE000_ED08);

fn clocks() {
    modify(CRM_CTRL, 0, 1); // HICK on
    let mut n = 0u32;
    while rd(CRM_CTRL) & 2 == 0 && n < 1_000_000 {
        n += 1;
    }
    modify(CRM_CFG, 0b11, 0); // the system clock from HICK
    n = 0;
    while rd(CRM_CFG) >> 2 & 0b11 != 0 && n < 1_000_000 {
        n += 1;
    }
    modify(CRM_MISC1, 1 << 14, 0); // HICK to the system clock at 8 MHz, not 48
    modify(CRM_MISC2, 0b111 << 16, 0);
    modify(CRM_CFG, 0xF << 4 | 0b111 << 10 | 0b111 << 13, 0); // AHB, APB1, APB2 undivided
    // the cycle counter, for time
    modify(DEMCR, 0, 1 << 24);
    wr(CYCCNT, 0);
    modify(DWT_CTRL, 0, 1);
}

/// Milliseconds since start, from the cycle counter (its wraps counted). If the counter doesn't run, each call
/// counts as a millisecond: time crawls, nothing hangs.
struct Clock {
    last: u32,
    ms: u32,
    frac: u32,
    live: bool,
    /// Cycles the counter missed while the core slept, not counted yet.
    slept: u32,
}

impl Clock {
    fn now(&mut self) -> u32 {
        let c = rd(CYCCNT);
        if !self.live {
            self.ms += 1;
            return self.ms;
        }
        let d = c.wrapping_sub(self.last) + self.frac + self.slept;
        self.last = c;
        self.slept = 0;
        let per_ms = hz() / 1000;
        self.ms += d / per_ms;
        self.frac = d % per_ms;
        self.ms
    }
}

static mut CLOCK: Clock = Clock { last: 0, ms: 0, frac: 0, live: true, slept: 0 };

fn now() -> u32 {
    // SAFETY: one thread, no interrupts
    unsafe { (*addr_of_mut!(CLOCK)).now() }
}

/// v0.53: the core asleep until something needs it: a byte on the cable, a packet heard, or SysTick, 10 ms at the most. The
/// clocks and every peripheral run on. SysTick counts while the core sleeps, so it says how long that was.
///
/// v0.90: asleep again after an interrupt that brings none of those. The audio's samples come 24,000 times a second: with APRS
/// mode on each one ended the sleep and started a pass of the main loop, so the core was busy 93 % of the time, nearly all of
/// it with those passes.
fn idle() {
    const PERIOD_MS: u32 = TICK_MS;
    if rd(SYST_CSR) & 1 == 0 {
        return; // nothing to wake it
    }
    let period = hz() / 1000 * PERIOD_MS;
    let mut was = rd(SYST_CVR);
    loop {
        // SAFETY: interrupts held off so that a byte that comes now still ends the wait (WFI wakes on a pending one)
        unsafe { core::arch::asm!("cpsid i") };
        let (c0, v0) = (rd(CYCCNT), rd(SYST_CVR));
        // (it counts down: up again is a tick, while the interrupt before was served)
        let more = v0 <= was && RX_HEAD.load(Relaxed) == RX_TAIL.load(Relaxed) && PACKET_HEAD.load(Relaxed) == PACKET_TAIL.load(Relaxed);
        was = v0;
        if more {
            unsafe { core::arch::asm!("dsb", "wfi", "isb") };
            let c1 = rd(CYCCNT);
            was = rd(SYST_CVR);
            let real = if v0 >= was { v0 - was } else { v0 + period - was };
            // on this chip the cycle counter counts on in sleep (measured: nothing lost); made up for should it ever not
            let lost = real.saturating_sub(c1.wrapping_sub(c0));
            IDLE_CYCLES.fetch_add(real, Relaxed);
            // SAFETY: one thread; interrupts don't touch the clock
            unsafe { (*addr_of_mut!(CLOCK)).slept += lost };
        }
        unsafe { core::arch::asm!("cpsie i", "isb") };
        if !more || was > v0 {
            break;
        }
    }
    let _ = now(); // taken in at once
    let c = IDLE_CYCLES.load(Relaxed);
    IDLE_MS.fetch_add(c / (hz() / 1000), Relaxed);
    IDLE_CYCLES.store(c % (hz() / 1000), Relaxed);
}

/// How long the core has slept since the start (DEBUG 1D), and the part of a millisecond over.
static IDLE_MS: AtomicU32 = AtomicU32::new(0);
static IDLE_CYCLES: AtomicU32 = AtomicU32::new(0);

/// A delay, the cable read meanwhile. Bounded by a loop count too, so a stopped counter can't hang it.
fn delay_ms(ms: u32) {
    beat();
    let t0 = now();
    let mut n = 0u32;
    while now().wrapping_sub(t0) < ms && n < ms * (hz() / 4000) {
        uart_poll();
        n += 1;
    }
}

// ---- GPIO ----

const GPIO: u32 = 0x4002_0000;
const PA: u8 = 0;
const PB: u8 = 1;
const PC: u8 = 2;
const PD: u8 = 3;
const PF: u8 = 5;

#[derive(Clone, Copy)]
struct Pin(u8, u8);

impl Pin {
    const fn base(self) -> u32 {
        GPIO + 0x400 * self.0 as u32
    }

    fn mode(self, mode: u32, af: u32, pull: u32) {
        let (b, n) = (self.base(), self.1 as u32);
        if mode == 2 {
            let (r, s) = if n < 8 { (b + 0x20, n * 4) } else { (b + 0x24, (n - 8) * 4) };
            modify(r, 0xF << s, af << s);
        }
        modify(b + 0x0C, 3 << (2 * n), pull << (2 * n));
        modify(b + 0x04, 1 << n, 0); // push-pull
        modify(b, 3 << (2 * n), mode << (2 * n));
    }

    /// An output, its level set before it drives.
    fn output(self, high: bool) {
        self.set(high);
        self.mode(1, 0, 0);
    }

    fn input(self, pull_up: bool) {
        self.mode(0, 0, if pull_up { 1 } else { 0 });
    }

    fn mux(self, af: u32) {
        self.mode(2, af, 0);
    }

    #[inline(always)]
    fn set(self, high: bool) {
        wr(self.base() + 0x18, if high { 1 << self.1 } else { 1 << (self.1 + 16) });
    }

    #[inline(always)]
    fn high(self) -> bool {
        rd(self.base() + 0x10) & (1 << self.1) != 0
    }
}

// Held off from the start: the transmit gates, the antenna relay (at rest: V/U), BK4819-A deselected.
const TX_HF: Pin = Pin(PC, 15);
const TX_29: Pin = Pin(PB, 11);
const ANT: Pin = Pin(PF, 0);
const BK_A_SCN: Pin = Pin(PA, 8);
const BK_A_SCK: Pin = Pin(PF, 6);
// The display: SPI1 (AF5) and its lines.
const LCD_SCK: Pin = Pin(PB, 3);
const LCD_MOSI: Pin = Pin(PB, 5);
const LCD_CS: Pin = Pin(PA, 15);
const LCD_DC: Pin = Pin(PC, 13);
const LCD_RST: Pin = Pin(PC, 14);
const LCD_BL: Pin = Pin(PA, 4);
// The keys: four columns driven low in turn, four rows with pull-ups, and PTT.
const COLS: [Pin; 4] = [Pin(PB, 10), Pin(PB, 2), Pin(PB, 1), Pin(PB, 0)];
const ROWS: [Pin; 4] = [Pin(PC, 10), Pin(PC, 11), Pin(PC, 12), Pin(PD, 2)];
const PTT: Pin = Pin(PB, 6);
// The cable: USART6 (AF8).
const UART_TX: Pin = Pin(PA, 11);
const UART_RX: Pin = Pin(PA, 12);
// The SPI flash: SPI2 (AF5), chip select by hand.
const FL_CS: Pin = Pin(PB, 12);
const FL_SCK: Pin = Pin(PB, 13);
const FL_MISO: Pin = Pin(PB, 14);
const FL_MOSI: Pin = Pin(PB, 15);

/// nicFW's own GPIO set-up on this radio (its 0x0800A5BA, read in the disassembly): these pins become push-pull
/// outputs at their reset level (low), drive "stronger", before nicFW touches the display. Several are pins the
/// schematic labels differently or this build left floating (PA0-PA2, PA6, PB8, PB9, PF1, PC3-PC5, PF8, PA5, PA9).
/// The key rows keep this build's pull-ups; pins_safe runs after this (BK4819-A deselected, transmit gates low).
fn mirror_nicfw_gpio() {
    const OUT: [(u8, u16); 4] = [
        (PA, 1 << 0 | 1 << 1 | 1 << 2 | 1 << 5 | 1 << 6 | 1 << 8 | 1 << 9 | 1 << 13 | 1 << 14 | 1 << 15),
        (PB, 1 << 0 | 1 << 1 | 1 << 2 | 1 << 3 | 1 << 5 | 1 << 8 | 1 << 9 | 1 << 10 | 1 << 11 | 1 << 12 | 1 << 13 | 1 << 15),
        (PC, 1 << 3 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 | 1 << 8 | 1 << 9 | 1 << 13 | 1 << 14 | 1 << 15),
        (PF, 1 << 0 | 1 << 1 | 1 << 6 | 1 << 8),
    ];
    for (port, mask) in OUT {
        for n in 0..16u8 {
            if mask & (1 << n) != 0 {
                let p = Pin(port, n);
                p.output(false);
                modify(p.base() + 0x08, 3 << (2 * n as u32), 1 << (2 * n as u32)); // drive: stronger
            }
        }
    }
    // inputs, no pull: PA10 (charge detect), PB6 (PTT), PB14 (flash data in)
    Pin(PA, 10).input(false);
    Pin(PB, 6).input(false);
    Pin(PB, 14).input(false);
}

fn pins_safe() {
    TX_HF.output(false);
    TX_29.output(false);
    ANT.output(false);
    BK_A_SCN.output(true);
    BK_A_SCK.output(false);
}

// ---- The cable: USART6 at 115200 (230400 when Console asks), by its interrupt, a ring each way ----

const U6: u32 = 0x4001_1400;
const RING: usize = 2048;

struct Ring {
    b: [u8; RING],
}

static mut RX: Ring = Ring { b: [0; RING] };

/// v0.59: what the cable sends, from USART6's interrupt: the link's answers and the receive audio's frames, each put in
/// whole. The link's wait for room in half of it, so the audio (which never waits) finds the rest free.
const TX_RING: usize = 2048;
const TX_LINK: usize = TX_RING / 2;
static mut TX: [u8; TX_RING] = [0; TX_RING];
static TX_HEAD: AtomicUsize = AtomicUsize::new(0);
static TX_TAIL: AtomicUsize = AtomicUsize::new(0);
/// The interrupt sends (from `irq_on` on); no audio goes in: the link has waited too long, or the rate changes.
static TX_LIVE: AtomicBool = AtomicBool::new(false);
static TX_HOLD: AtomicBool = AtomicBool::new(false);
/// Framing errors since the main loop looked (LINK-11.1).
static RX_FRAMING: AtomicU32 = AtomicU32::new(0);

fn tx_used() -> usize {
    (TX_HEAD.load(Acquire) + TX_RING - TX_TAIL.load(Acquire)) % TX_RING
}

/// A whole frame into the ring if it then holds no more than `most` bytes. One writer at a time: PendSV, or the main
/// loop with PendSV held off.
fn tx_put(b: &[u8], most: usize) -> bool {
    if tx_used() + b.len() > most {
        return false;
    }
    let mut h = TX_HEAD.load(Relaxed);
    for &x in b {
        // SAFETY: free slots: the interrupt reads only up to the head, moved below
        unsafe { (*addr_of_mut!(TX))[h] = x };
        h = (h + 1) % TX_RING;
    }
    TX_HEAD.store(h, Release);
    modify(U6 + 0x0C, 0, 1 << 7); // TDBE interrupt
    true
}

/// Everything sent, the last byte off the wire. Bounded: 100 ms.
fn uart_flush() {
    let t0 = now();
    while (tx_used() != 0 || rd(U6) & (1 << 6) == 0) && now().wrapping_sub(t0) < 100 {
        uart_poll();
    }
}

/// LINK-11: the cable's rate changed, once what was sent is out.
fn uart_rate(baud: u32) {
    TX_HOLD.store(true, Relaxed);
    uart_flush();
    modify(U6 + 0x0C, 1 << 13, 0);
    wr(U6 + 0x08, (hz() + baud / 2) / baud);
    modify(U6 + 0x0C, 0, 1 << 13);
    RX_FRAMING.store(0, Relaxed);
    TX_HOLD.store(false, Relaxed);
}

fn uart_init() {
    UART_RX.mode(2, 8, 1);
    UART_TX.mux(8);
    wr(U6 + 0x0C, 0);
    wr(U6 + 0x10, 0);
    wr(U6 + 0x14, 0);
    wr(U6 + 0x08, (hz() + 115_200 / 2) / 115_200); // APB2 runs at the core clock
    wr(U6 + 0x0C, 1 << 13 | 1 << 3 | 1 << 2); // on, transmit, receive
}

/// The watchdog fed, from the busy loops. (Nothing starts it: not this firmware, nor the stock bootloader, whose code
/// never touches it. This costs nothing and would keep one going.) (v0.2: the cable's bytes now come in
/// through USART6's interrupt: polling read them too late, a byte at a time, and dropped most of a request.)
#[inline(always)]
fn uart_poll() {
    wr(WDT_CMD, 0xAAAA);
}

static RX_HEAD: AtomicUsize = AtomicUsize::new(0);
static RX_TAIL: AtomicUsize = AtomicUsize::new(0);
static RX_COUNT: AtomicU32 = AtomicU32::new(0);
static RX_LOST: AtomicU32 = AtomicU32::new(0);

/// USART6's interrupt: the byte into the ring (the only writer of the head and the bytes).
extern "C" fn usart6_irq() {
    let s = rd(U6);
    if s & (1 << 7) != 0 && rd(U6 + 0x0C) & (1 << 7) != 0 {
        let t = TX_TAIL.load(Relaxed);
        if t == TX_HEAD.load(Acquire) {
            modify(U6 + 0x0C, 1 << 7, 0); // nothing left: quiet until the next frame
        } else {
            // SAFETY: slot t was written before the head moved past it
            wr(U6 + 0x04, unsafe { (*addr_of_mut!(TX))[t] } as u32);
            TX_TAIL.store((t + 1) % TX_RING, Release);
        }
    }
    if s & (1 << 5 | 1 << 3) != 0 {
        let b = rd(U6 + 0x04) as u8;
        RX_FRAMING.fetch_add(s >> 1 & 1, Relaxed);
        let (h, t) = (RX_HEAD.load(Relaxed), RX_TAIL.load(Acquire));
        let next = (h + 1) % RING;
        RX_COUNT.fetch_add(1, Relaxed);
        if next == t {
            RX_LOST.fetch_add(1, Relaxed);
        } else {
            // SAFETY: slot h belongs to the interrupt until the head moves past it
            unsafe { (*addr_of_mut!(RX)).b[h] = b };
            RX_HEAD.store(next, Release);
        }
    }
}

fn uart_take() -> Option<u8> {
    let (h, t) = (RX_HEAD.load(Acquire), RX_TAIL.load(Relaxed));
    if h == t {
        return None;
    }
    // SAFETY: slot t was written before the head moved past it
    let b = unsafe { (*addr_of_mut!(RX)).b[t] };
    RX_TAIL.store((t + 1) % RING, Release);
    Some(b)
}

/// The interrupt vectors after the core's (cortex-m-rt's `device` table): USART6 (71) ours, the rest the default.
#[repr(C)]
#[derive(Clone, Copy)]
pub union Vector {
    handler: unsafe extern "C" fn(),
    reserved: u32,
}

extern "C" {
    fn DefaultHandler();
}

#[link_section = ".vector_table.interrupts"]
#[no_mangle]
pub static __INTERRUPTS: [Vector; 104] = {
    let mut v = [Vector { handler: DefaultHandler }; 104];
    v[gps::IRQ as usize] = Vector { handler: gps::irq };
    v[54] = Vector { handler: tmr6_irq };
    v[71] = Vector { handler: usart6_irq };
    v
};

const NVIC_ISER: u32 = 0xE000_E100;
const NVIC_ICER: u32 = 0xE000_E180;
const NVIC_ICPR: u32 = 0xE000_E280;

/// Every interrupt off and cleared (whatever the bootloader left), then USART6's on, and interrupts on.
fn irq_on() {
    for i in 0..8 {
        wr(NVIC_ICER + 4 * i, 0xFFFF_FFFF);
        wr(NVIC_ICPR + 4 * i, 0xFFFF_FFFF);
    }
    modify(U6 + 0x0C, 0, 1 << 5); // RDBF interrupt
    wr(NVIC_ISER + 4 * (71 / 32), 1 << (71 % 32));
    // v0.59: who may interrupt whom: SysTick (the transmitter's clock) first, then the audio's samples, the cable's
    // bytes, and last the audio's work (PendSV)
    // SAFETY: the priority registers, a byte each
    unsafe {
        write_volatile(0xE000_ED23 as *mut u8, 0);
        write_volatile((0xE000_E400u32 + 54) as *mut u8, 0x40);
        write_volatile((0xE000_E400u32 + 71) as *mut u8, 0x80);
        write_volatile((0xE000_E400u32 + gps::IRQ) as *mut u8, 0x80);
        write_volatile(0xE000_ED22 as *mut u8, PENDSV_PRIO);
    }
    TX_LIVE.store(true, Relaxed);
    // SAFETY: the handlers are in place
    unsafe { core::arch::asm!("cpsie i") };
}

struct Uart;

const PENDSV_PRIO: u8 = 0xC0;

impl Port for Uart {
    fn write(&mut self, bytes: &[u8]) {
        if TX_LIVE.load(Relaxed) && bytes.len() <= TX_LINK {
            let (c0, mut waited) = (rd(CYCCNT), false);
            loop {
                // SAFETY: PendSV held off while a frame goes in; it is asked again when let go
                unsafe { core::arch::asm!("msr basepri, {p}", "isb", p = in(reg) PENDSV_PRIO as u32) };
                let done = tx_put(bytes, TX_LINK);
                unsafe { core::arch::asm!("msr basepri, {p}", p = in(reg) 0u32) };
                if done {
                    break;
                }
                if !waited {
                    waited = true;
                    rt880_app::listen::WAITS.fetch_add(1, Relaxed);
                }
                // 40 ms: the audio stands back, whatever the reason, until this has gone in
                if rd(CYCCNT).wrapping_sub(c0) > hz() / 25 {
                    TX_HOLD.store(true, Relaxed);
                }
                uart_poll();
            }
            TX_HOLD.store(false, Relaxed);
            return;
        }
        for &b in bytes {
            while rd(U6) & (1 << 7) == 0 {
                uart_poll();
            }
            wr(U6 + 0x04, b as u32);
        }
    }
}

// ---- SPI, polled ----

const SPI1: u32 = 0x4001_3000;
const SPI2: u32 = 0x4000_3800;

/// `div`: the SPI clock divider's code (0 /2, 1 /4, 2 /8, 3 /16, 4 /32).
fn spi_init(b: u32, div: u32) {
    wr(b, 0);
    wr(b + 0x04, 0);
    // master, mode 0, MSB first, 8 bits, chip select by hand
    wr(b, 1 << 2 | 1 << 8 | 1 << 9 | (div & 7) << 3);
    modify(b, 0, 1 << 6);
}

#[inline(always)]
fn spi_x(b: u32, v: u8) -> u8 {
    while rd(b + 0x08) & 2 == 0 {}
    wr(b + 0x0C, v as u32);
    while rd(b + 0x08) & 1 == 0 {}
    let r = rd(b + 0x0C) as u8;
    uart_poll();
    r
}

// ---- The display: an ST7789, write only ----

struct Lcd;

// Its chip select (PA15) and data/command line (PC13), as raw set and clear registers.
const GPIOA_SCR: u32 = GPIO + 0x18;
const GPIOA_CLR: u32 = GPIO + 0x28;
const GPIOC_SCR: u32 = GPIO + 0x800 + 0x18;
const GPIOC_CLR: u32 = GPIO + 0x800 + 0x28;
const B_CS: u32 = 1 << 15;
const B_DC: u32 = 1 << 13;

impl Lcd {
    /// A byte on SPI1, chip select raised after each.
    #[inline(always)]
    fn byte(&mut self, v: u8, data: bool) {
        wr(GPIOA_CLR, B_CS);
        wr(if data { GPIOC_SCR } else { GPIOC_CLR }, B_DC);
        spi_x(SPI1, v);
        wr(GPIOA_SCR, B_CS);
    }

    fn cmd(&mut self, c: u8) {
        self.byte(c, false);
    }

    fn data(&mut self, d: u8) {
        self.byte(d, true);
    }

    /// A run of pixels: chip select down and the data line up from its first byte to its last. (Nothing else is on SPI1 or
    /// moves these two pins; each byte still waits for its end, and for `uart_poll`.)
    #[inline(always)]
    fn pixels(&mut self, px: impl Iterator<Item = u16>) {
        wr(GPIOA_CLR, B_CS);
        wr(GPIOC_SCR, B_DC);
        for c in px {
            spi_x(SPI1, (c >> 8) as u8);
            spi_x(SPI1, c as u8);
        }
        wr(GPIOA_SCR, B_CS);
    }

    fn bus_on() {
        LCD_SCK.mux(5);
        LCD_MOSI.mux(5);
        // drive moderate on SCK and MOSI, as fagci's: softer edges, less noise into the receiver
        modify(GPIO + 0x400 + 0x08, 3 << 6 | 3 << 10, 2 << 6 | 2 << 10);
        spi_init(SPI1, 1); // mode 0, APB2 / 4 (33.75 MHz at 135)
    }

    /// The panel's start-up as fagci's firmware does it (rt880-fw, st7789_init): reset, SWRESET, SLPOUT, COLMOD 16-bit,
    /// MADCTL 0 (portrait, 240 x 320), NORON, DISPON. nicFW's long table (v0.3-v0.9) left this panel white in this
    /// firmware: its RAMCTRL entry (B0 11 C2) moves RAM writes to the RGB interface (found by elimination, v0.11 lab).
    fn init(&mut self) {
        LCD_CS.output(true);
        LCD_DC.output(true);
        LCD_RST.output(true);
        delay_ms(1);
        LCD_RST.set(false);
        delay_ms(10);
        LCD_RST.set(true);
        delay_ms(120);
        self.cmd(0x01);
        delay_ms(150);
        self.cmd(0x11);
        delay_ms(120);
        self.cmd(0x3A);
        self.data(0x55);
        self.cmd(0x36);
        self.data(0x00);
        self.cmd(0x13);
        self.cmd(0x29);
        delay_ms(50);
    }

    /// The whole panel one colour.
    fn fill_all(&mut self, c: u16) {
        self.window(0, 0, 239, 319);
        self.push(c, 240 * 320);
    }
}

impl Panel for Lcd {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.cmd(0x2A);
        for v in [x0, x1] {
            self.data((v >> 8) as u8);
            self.data(v as u8);
        }
        self.cmd(0x2B);
        for v in [y0, y1] {
            self.data((v >> 8) as u8);
            self.data(v as u8);
        }
        self.cmd(0x2C);
    }

    fn push(&mut self, c: u16, n: u32) {
        self.pixels((0..n).map(|_| c));
    }

    fn push_buf(&mut self, px: &[u16]) {
        self.pixels(px.iter().copied());
    }
}

// ---- Diagnostics (v0.1): text lines on the cable at each stage, and a green-LED heartbeat ----

/// The green LED (PA13; also SWDIO, unused here).
const LED_GREEN: Pin = Pin(PA, 13);
/// The red LED (PA14; also SWCLK), and the key light (PA9 through R531: the schematic's, not tried on the radio yet).
const LED_RED: Pin = Pin(PA, 14);
const KEY_LIGHT: Pin = Pin(PA, 9);

/// The LEDs (0 7 6) and the key light (0 7 4 5), `App::lamps`'s bits. The key light is never on while keyed.
fn lamps(b: u8) {
    LED_GREEN.set(b & 1 != 0);
    LED_RED.set(b & 2 != 0);
    KEY_LIGHT.set(b & 4 != 0);
}

fn say(parts: &[&[u8]]) {
    let mut u = Uart;
    for p in parts {
        u.write(p);
    }
    u.write(b"\r\n");
}

fn hex(v: u32) -> [u8; 8] {
    let mut b = [0u8; 8];
    for (i, x) in b.iter_mut().enumerate() {
        let d = (v >> (28 - 4 * i)) & 0xF;
        *x = if d < 10 { b'0' + d as u8 } else { b'a' + d as u8 - 10 };
    }
    b
}

// ---- The SPI flash ----

/// The W25Q32-class flash on SPI2 (a Puya P25Q32 here, JEDEC 0x856016). v0.13: written, but only inside the
/// store's own sectors and what an install writes, checked here as well as by the store: `may_write` (app/src/flashmap.rs). The calibration (0x000000-0x001FFF), the stock and nicFW areas can't be reached
/// from here, whatever is asked. Writes only on the known part (FL_OK); every erase and program is read back.
struct SpiFlash;

const FL_JEDEC: u32 = 0x85_6016;
static FL_OK: AtomicU32 = AtomicU32::new(0);
/// Erases and programs refused or not verified (they should stay 0).
static FL_FAULTS: AtomicU32 = AtomicU32::new(0);

fn delay_us(us: u32) {
    let n = us * (hz() / 1_000_000);
    let c0 = rd(CYCCNT);
    while rd(CYCCNT).wrapping_sub(c0) < n {}
}

impl SpiFlash {
    fn init() {
        FL_CS.output(true);
        FL_SCK.mux(5);
        FL_MISO.mux(5);
        FL_MOSI.mux(5);
        spi_init(SPI2, if hz() > 8_000_000 { 1 } else { 0 }); // APB1 / 4: 8.4 MHz at 135 MHz (v0.49; 2.1 before)
        FL_OK.store((Self::id() == FL_JEDEC) as u32, Relaxed);
    }

    fn status(cmd: u8) -> u8 {
        FL_CS.set(false);
        spi_x(SPI2, cmd);
        let s = spi_x(SPI2, 0xFF);
        FL_CS.set(true);
        s
    }

    /// Write enable; WEL latches on CS rising, so a pause before the next command (fagci's note).
    fn write_enable() {
        FL_CS.set(false);
        spi_x(SPI2, 0x06);
        FL_CS.set(true);
        delay_us(10);
    }

    /// Busy cleared, within 2 s. BUSY doesn't rise at once after CS: a pause first (fagci's note).
    fn wait_ready() -> bool {
        delay_us(100);
        let t0 = now();
        while Self::status(0x05) & 1 != 0 {
            uart_poll();
            if now().wrapping_sub(t0) > 2000 {
                return false;
            }
        }
        true
    }

    fn fault() -> Done {
        FL_FAULTS.fetch_add(1, Relaxed);
        Err(FAULT)
    }

    /// The JEDEC ID (0x856016 on this radio's Puya part).
    fn id() -> u32 {
        FL_CS.set(false);
        spi_x(SPI2, 0x9F);
        let id = (spi_x(SPI2, 0) as u32) << 16 | (spi_x(SPI2, 0) as u32) << 8 | spi_x(SPI2, 0) as u32;
        FL_CS.set(true);
        id
    }
}

impl Flash for SpiFlash {
    fn read(&self, a: u32, buf: &mut [u8]) {
        FL_CS.set(false);
        for b in [0x03, (a >> 16) as u8, (a >> 8) as u8, a as u8] {
            spi_x(SPI2, b);
        }
        for b in buf {
            *b = spi_x(SPI2, 0);
        }
        FL_CS.set(true);
    }

    fn erase(&mut self, a: u32) -> Done {
        if FL_OK.load(Relaxed) == 0 || a % 0x1000 != 0 || !may_write(a, 0x1000) {
            return Self::fault();
        }
        Self::write_enable();
        FL_CS.set(false);
        for b in [0x20, (a >> 16) as u8, (a >> 8) as u8, a as u8] {
            spi_x(SPI2, b);
        }
        FL_CS.set(true);
        if !Self::wait_ready() {
            return Self::fault();
        }
        let mut v = [0u8; 256];
        for p in (0..0x1000).step_by(256) {
            self.read(a + p, &mut v);
            if v.iter().any(|&x| x != 0xFF) {
                return Self::fault();
            }
        }
        Ok(())
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        let n = d.len() as u32;
        if FL_OK.load(Relaxed) == 0 || n == 0 || n > 256 || a % 256 + n > 256 || !may_write(a, n) {
            return Self::fault();
        }
        Self::write_enable();
        FL_CS.set(false);
        for b in [0x02, (a >> 16) as u8, (a >> 8) as u8, a as u8] {
            spi_x(SPI2, b);
        }
        for &b in d {
            spi_x(SPI2, b);
        }
        FL_CS.set(true);
        if !Self::wait_ready() {
            return Self::fault();
        }
        let mut v = [0u8; 256];
        self.read(a, &mut v[..n as usize]);
        if v[..n as usize] != *d {
            return Self::fault();
        }
        Ok(())
    }

    fn writable(&self) -> bool {
        FL_OK.load(Relaxed) != 0
    }
}

static mut FLASH: SpiFlash = SpiFlash;

/// The name fonts' reader, for drawing and for their check: a read by itself. The store's erases and programs are over
/// before they return and no interrupt uses the flash, so a draw never comes in the middle of one.
fn font_read(a: u32, b: &mut [u8]) -> bool {
    fonts::at(a, b.len()).map(|a| SpiFlash.read(a, b)).is_some()
}

/// The text fonts' reader (overlay.rs), the same way.
fn text_read(n: u32, off: u32, b: &mut [u8]) -> bool {
    rt880_app::overlay::font_at(n, off).map(|a| SpiFlash.read(a, b)).is_some()
}

// ---- The keys ----

const MAP: [Key; 16] = [
    Key::Digit(1),
    Key::Digit(4),
    Key::Digit(7),
    Key::Star,
    Key::Digit(2),
    Key::Digit(5),
    Key::Digit(8),
    Key::Digit(0),
    Key::Digit(3),
    Key::Digit(6),
    Key::Digit(9),
    Key::Hash,
    Key::Menu,
    Key::Up,
    Key::Down,
    Key::Exit,
];
const N_KEYS: usize = 20; // the matrix, PTT, then SIDE1, SIDE2, ALARM (v0.29)

fn key_of(i: usize) -> Key {
    match i {
        0..=15 => MAP[i],
        16 => Key::Ptt,
        17 => Key::Side1,
        18 => Key::Side2,
        _ => Key::Alarm,
    }
}

fn scan() -> u32 {
    let mut bits = 0;
    for (c, col) in COLS.iter().enumerate() {
        col.set(false);
        for _ in 0..400 {
            core::hint::spin_loop();
        }
        for (r, row) in ROWS.iter().enumerate() {
            if !row.high() {
                bits |= 1 << (c * 4 + r);
            }
        }
        col.set(true);
    }
    if !PTT.high() {
        bits |= 1 << 16;
    }
    bits | rt880_app::model::side_keys(adc_keyin()) << 17
}

/// A wait while the dialler sends: false as soon as EXIT is down.
fn dial_wait(ms: u32) -> bool {
    let t0 = now();
    while now().wrapping_sub(t0) < ms {
        if scan() & 1 << 15 != 0 {
            return false;
        }
        delay_ms(1);
    }
    true
}
const _: () = assert!(matches!(MAP[15], Key::Exit));

// ---- The side keys (v0.29): SIDE1, SIDE2 and ALARM on a resistor ladder, read by ADC1 on PC2 (channel 12) ----
//
// RT-880 facts (fagci's rt880-fw keyboard.cpp, as facts): SIDE2 reads 1300-2000, SIDE1 2000-2850, ALARM 2850-3100
// (12 bits). The one radio tried, measured (v0.29): at rest 4085-4091, SIDE1 2453, SIDE2 1307, ALARM 2988: SIDE2 sat 7 counts
// above fagci's floor, so the ranges are widened about the readings (v0.30). The ADC as fagci sets it up: HCLK / 16, 47.5-cycle sampling, one conversion, calibrated.

const ADC1: u32 = 0x4001_2000;
const ADC_CCTRL: u32 = 0x4001_2304;
const KEY_ADC: Pin = Pin(PC, 2);
/// v0.32: PA7 (LOWBATTY-DET), the battery through its divider, ADC1 channel 7 (fagci's rt880-fw, as facts).
const BAT_ADC: Pin = Pin(PA, 7);

fn adc_init() {
    modify(CRM_APB2EN, 0, 1 << 8);
    for p in [KEY_ADC, BAT_ADC] {
        let (b, n) = (p.base(), p.1 as u32);
        modify(b + 0x0C, 3 << (2 * n), 0);
        modify(b, 3 << (2 * n), 3 << (2 * n)); // analog
    }
    modify(ADC1 + 0x10, 7 << 21, 4 << 21); // channel 7: 47.5 cycles
    modify(ADC_CCTRL, 0xF << 16, 0x0E << 16);
    wr(ADC1 + 0x04, 0);
    wr(ADC1 + 0x08, 0);
    modify(ADC1 + 0x0C, 7 << 6, 4 << 6); // channel 12: 47.5 cycles
    modify(ADC1 + 0x2C, 0x1F << 20, 0); // one conversion
    modify(ADC1 + 0x34, 0x1F, 12); // the first: channel 12
    wr(ADC1 + 0xD0, 0x09); // as the SDK's base set-up writes it
    modify(ADC1 + 0x08, 0, 1);
    delay_ms(1);
    modify(ADC1 + 0x08, 0, 1 << 3);
    let mut k = 0u32;
    while rd(ADC1 + 0x08) & (1 << 3) != 0 && k < 200_000 {
        k += 1;
    }
    modify(ADC1 + 0x08, 0, 1 << 2);
    k = 0;
    while rd(ADC1 + 0x08) & (1 << 2) != 0 && k < 200_000 {
        k += 1;
    }
}

/// The ladder's reading (0-4095); 4095 if the conversion doesn't finish.
fn adc_keyin() -> u16 {
    adc_read(12)
}

/// v0.32: the battery, (the reading averaged over 8, mV): the divider 47k under 300k (fagci's rt880-fw, as facts)
/// on the 3.3 V reference.
fn battery() -> (u16, u16) {
    let mut sum = 0u32;
    for _ in 0..8 {
        sum += adc_read(7) as u32;
    }
    let raw = sum / 8;
    (raw as u16, (raw * 76_340 / 12_831) as u16) // 3300 * 347 / (4095 * 47), which fits whatever the reading
}

// ---- Transmit, v0.36: a dry run (nothing keyed; the transmit guard as it was) ----
//
// The RT-880's transmit calibration (fagci's notes on stock's, as facts; read only, never written): at 0x000000 (its
// copy at 0x001000) a 32-byte general block, marker 0x9A at byte 0 and the TX filter's index at byte 9, then 14 band
// records of 112 bytes: the deviation words at 3-4 (wide) and 10-11 (narrow), the PA drive codes for High at
// 16-31 and Low at 32-47, one per 5 MHz point from the band's origin. Mid is halfway (stock's).

const CAL_MARKER: u8 = 0x9A;
/// Stock's windows (lo, hi, origin, band), 10 Hz, in stock's order.
const CAL_WINDOWS: [(u32, u32, u32, u8); 15] = [
    (13_600_000, 17_400_000, 13_500_000, 0),
    (40_000_000, 48_000_000, 40_000_000, 1),
    (1_800_000, 6_400_000, 1_500_000, 2),
    (6_400_000, 13_600_000, 6_000_000, 3),
    (17_400_000, 24_000_000, 17_000_000, 4),
    (24_000_000, 32_000_000, 24_000_000, 5),
    (32_000_000, 40_000_000, 32_000_000, 6),
    (48_000_000, 56_000_000, 48_000_000, 7),
    (56_000_000, 66_000_000, 56_000_000, 8),
    (84_000_000, 92_000_000, 84_000_000, 9),
    (92_000_000, 100_000_000, 92_000_000, 10),
    (100_000_000, 108_000_000, 100_000_000, 11),
    (108_000_000, 116_000_000, 108_000_000, 12),
    (116_000_000, 124_000_000, 116_000_000, 13),
    (124_000_000, 130_000_000, 124_000_000, 13),
];
/// v0.38: a transmission stops after this long whatever the UI says: just over the longest Time-out (3 min), which
/// ends it first.
const TX_LIMIT_MS: u32 = 185_000;
/// The dialler's longest: 1 s before the first digit, 16 digits of 200 ms and as long between them, and some.
const DIAL_LIMIT_MS: u32 = 12_000;
/// v0.42: the tone cache's mark for tone search's scan detectors (no tone word has it).
const TONE_SCAN: u16 = 0xFFFF;

/// What the scan detectors heard as a tone word (Ferrite's chip::heard_tone, TSRCH-13): DCS matched against
/// Ferrite's codes in any of its 23 rotations, normal before inverted (the complement); else CTCSS (60-260 Hz)
/// snapped to the nearest of Ferrite's tones (`snap_ctcss`).
fn heard_tone(ctcss_dhz: Option<u16>, dcs_word: Option<u32>) -> Option<u16> {
    use rt880_app::model::{CTCSS, DCS};
    if let Some(w) = dcs_word {
        for inverted in [false, true] {
            let mut x = if inverted { !w & 0x7F_FFFF } else { w & 0x7F_FFFF };
            for _ in 0..23 {
                // the data bits 0-8, then the fixed 100 in bits 9-11: only a rotation with that marker is checked
                let c = (x & 0x1FF) as u16;
                if x & 0xE00 == 0x800 && dcs_codeword(c) == x && DCS.contains(&c) {
                    return Some(0x8000 | if inverted { 0x4000 } else { 0 } | c);
                }
                x = (x >> 1) | (x & 1) << 22;
            }
        }
    }
    let d = ctcss_dhz.filter(|d| (600..=2600).contains(d))?;
    snap_ctcss(d, &CTCSS)
}

/// A CTCSS reading snapped to the nearest tone (Ferrite's, TSRCH-13): refused only in the middle fifth between two.
fn snap_ctcss(d: u16, ctcss: &[u16]) -> Option<u16> {
    let near = ctcss.iter().copied().min_by_key(|&t| (t.abs_diff(d), t))?;
    let across = |up: bool| ctcss.iter().copied().filter(move |&t| if up { t > near } else { t < near });
    let other = if d >= near { across(true).min().or_else(|| across(false).max()) } else { across(false).max().or_else(|| across(true).min()) };
    let gap = other.map_or(u16::MAX, |o| o.abs_diff(near)) as u32;
    (near.abs_diff(d) as u32 * 5 <= gap * 2).then_some(near)
}

// ---- Into the stock bootloader for an update (v0.45, Ferrite's REBOOT, LINK-24) ----
//
// The stock bootloader (0x08000000, never written) takes an update only when it finds PTT (PB6) held at its start.
// fagci's facts: hold PB6 an output at 0 and lock its configuration (AT32's WPR sequence) so the bootloader can't
// make it an input again, quieten the interrupts and SysTick, then start the bootloader from its own vectors: it sees
// PTT held, as at power-on, and waits for the PC (115200, 246 blocks of 1 KB). PTT at power-on stays the way back
// whatever happens.

const STOCK_BOOT: u32 = 0x0800_0000;
/// Where it ends and this firmware begins.
const SLOT_AT: u32 = 0x0800_2800;
const PTT_PIN: u32 = 6;

fn enter_loader() -> ! {
    listen_on(false, Kind::Off);
    uart_rate(rt880_app::link::REST_BAUD);
    TX_LIVE.store(false, Relaxed);
    tx_kill();
    AF_MUTE.set(false);
    rt880_app::overlay::off(); // the bootloader starts the image it wrote by a jump: no protection of ours goes along
    start_loader()
}

/// The bootloader, with PTT held for it: no static of this firmware is used here (whole.rs).
#[inline(never)]
fn start_loader() -> ! {
    PTT.output(false);
    let wpr = PTT.base() + 0x1C;
    wr(wpr, 0x1_0000 | 1 << PTT_PIN);
    wr(wpr, 1 << PTT_PIN);
    wr(wpr, 0x1_0000 | 1 << PTT_PIN);
    let _ = rd(wpr);
    let _ = rd(wpr);
    // SAFETY: interrupts off while their lines are cleared; the bootloader doesn't clear PRIMASK itself
    unsafe { core::arch::asm!("cpsid i") };
    for i in 0..8 {
        wr(NVIC_ICER + 4 * i, 0xFFFF_FFFF);
        wr(NVIC_ICPR + 4 * i, 0xFFFF_FFFF);
    }
    wr(0xE000_E010, 0); // SysTick off
    wr(0xE000_E014, 0);
    wr(0xE000_E018, 0);
    wr(0xE000_ED04, 1 << 25 | 1 << 27); // its pending bit cleared, and PendSV's
    unsafe { core::arch::asm!("cpsie i") };
    let (sp, pc) = (rd(STOCK_BOOT), rd(STOCK_BOOT + 4));
    // SAFETY: the stock bootloader's own stack and reset vector; nothing of this firmware runs after
    unsafe { core::arch::asm!("msr msp, {sp}", "bx {pc}", sp = in(reg) sp, pc = in(reg) pc, options(noreturn)) }
}

/// Why this start happened, for DEBUG 19: CRM_CTRLSTS's reset flags (bits 31-24, here 7-0: 2 the reset pin, 3 power,
/// 4 software, 5 the watchdog), bit 8: PTT's pin was found still locked (kept over the reset that undoes it), and bits
/// 12-15: the crash before it (1 a fault, 2 the main loop stopped).
static START_WHY: AtomicU32 = AtomicU32::new(0);
const UNLOCKED_MAGIC: u32 = 0x5054_5421;

/// v0.46, first thing at start: PTT's lock from an update undone. `enter_loader` locks PB6 as an output at 0, and the
/// stock bootloader starts the image it wrote with a jump, not a reset; the lock lasts until a reset, so PTT read
/// pressed, and was ignored as held at power-on, until the radio was switched off. A lock found here: one system
/// reset (the bootloader then finds PTT free and starts this image again). Never two in a row: the reset leaves its
/// mark in RAM.
fn undo_ptt_lock() {
    let why = rd(CRM_CTRLSTS) >> 24;
    modify(CRM_CTRLSTS, 0, 1 << 24); // the flags cleared: the next start's are its own
    modify(CRM_CTRLSTS, 1 << 24, 0);
    modify(CRM_AHBEN1, 0, 1 << 1); // GPIO B readable
    let _ = rd(CRM_AHBEN1);
    let locked = rd(PTT.base() + 0x1C) & 1 << PTT_PIN != 0;
    // that reset's own mark, read once: it comes in the crash record's place, with its own magic
    let undone = rd(crash_word(0)) == UNLOCKED_MAGIC;
    if undone {
        wr(crash_word(0), 0);
    }
    START_WHY.store(why | ((locked || undone) as u32) << 8, Relaxed);
    if locked && !undone {
        wr(crash_word(0), UNLOCKED_MAGIC);
        system_reset();
    }
}

fn system_reset() -> ! {
    // SAFETY: a barrier either side of AIRCR's SYSRESETREQ
    unsafe { core::arch::asm!("dsb") };
    wr(0xE000_ED0C, 0x05FA_0004);
    unsafe { core::arch::asm!("dsb") };
    loop {
        core::hint::spin_loop();
    }
}

// ---- The stack's high-water mark (v0.44, as Ferrite's SBAR-23: stack painting) ----
//
// At start every word of free RAM below the stack pointer (from the end of .bss, cortex-m-rt's `_stack_end`, up to
// a margin under SP) is painted with a pattern; the deepest the stack has reached since is where the pattern
// stops being whole, read from the bottom up. A measurement, not a bound: interrupts (USART6's) count too.

const STACK_PAINT: u32 = 0xA5A5_5A5A;
/// Not painted just under the stack pointer at the paint: main's own frame and the paint's.
const STACK_MARGIN: u32 = 128;

extern "C" {
    static _stack_end: u32;
    static _stack_start: u32;
}

fn stack_bounds() -> (u32, u32) {
    // linker symbols, only their addresses are used
    (core::ptr::addr_of!(_stack_end) as u32, core::ptr::addr_of!(_stack_start) as u32)
}

/// Paint the free RAM under the stack pointer (once, at the very start).
fn stack_paint() {
    let (lo, _) = stack_bounds();
    let sp: u32;
    // SAFETY: reads SP
    unsafe { core::arch::asm!("mov {}, sp", out(reg) sp) };
    let mut a = (lo + 3) & !3;
    while a + 4 <= sp - STACK_MARGIN {
        // SAFETY: free RAM between the end of .bss and the live stack
        unsafe { write_volatile(a as *mut u32, STACK_PAINT) };
        a += 4;
    }
}

/// (the deepest the stack has reached, the stack's whole room), bytes.
fn stack_peak() -> (u32, u32) {
    let (lo, top) = stack_bounds();
    let mut a = (lo + 3) & !3;
    // SAFETY: free RAM, read only
    while a < top && unsafe { read_volatile(a as *const u32) } == STACK_PAINT {
        a += 4;
    }
    (top - a, top - lo)
}

/// v0.40: A2's first key-ups (TX_A2_FIRST), as 2 m's were.
const TX_A2_FIRST_LIMIT_MS: u32 = 10_000;

/// v0.38, the transmitted sub-tone, as the BK4819's sub-tone block sends it (the receive set-up's values, REG_51 bit
/// 15 on): CTCSS mode, gain 74, REG_07 the tone's word; DCS 23-bit with auto bandwidths, gain 51, REG_07 the 134.4
/// Hz bit rate, REG_08 the codeword in two halves, an inverted code as the codeword's complement. 0: none. `c`: which chip.
/// `level`: Subtone level (0 8 8 1), a place in `SUB_GAIN`.
fn tx_subtone(c: usize, t: u16, level: u8) -> bool {
    let (ctcss, dcs) = rt880_app::model::SUB_GAIN[(level as usize).min(2)];
    match t {
        0 => bk_write(c, 0x51, 0x0000),
        t if t & 0x8000 != 0 => {
            let mut w = dcs_codeword(t & 0x1FF);
            if t & 0x4000 != 0 {
                w ^= 0x7F_FFFF;
            }
            bk_write(c, 0x51, 0x8000 | 0x0300 | dcs)
                && bk_write(c, 0x07, 0x0AD7)
                && bk_write(c, 0x08, (w & 0xFFF) as u16)
                && bk_write(c, 0x08, 0x8000 | (w >> 12 & 0xFFF) as u16)
        }
        t => bk_write(c, 0x51, 0x8000 | 1 << 12 | ctcss) && bk_write(c, 0x07, ctc_word(t)),
    }
}

/// v0.38, DTMF: a symbol's pair (row, column Hz; Ferrite's bk4829 dtmf_pair), and the generators' words (Hz x
/// 10.32444) and gains (Ferrite's DTMF_GAIN 0x45 each) in REG_71/72/70; 0 Hz: off.
fn dtmf_pair(c: u8) -> Option<(u32, u32)> {
    const ROW: [u32; 4] = [697, 770, 852, 941];
    const COL: [u32; 4] = [1209, 1336, 1477, 1633];
    let i = b"123A456B789C*0#D".iter().position(|&x| x == c.to_ascii_uppercase())?;
    Some((ROW[i / 4], COL[i % 4]))
}

/// One generator alone (tone 1) at `gain` (0-127): the tone burst, an end tone's step.
fn bk_tone1(hz: u32, gain: u16) -> bool {
    let word = ((hz as u64 * 1_032_444 + 50_000) / 100_000) as u16;
    bk_write(0, 0x71, word) && bk_write(0, 0x70, 0x8000 | (gain & 0x7F) << 8)
}

fn bk_tones(f1: u32, f2: u32) -> bool {
    let word = |hz: u32| ((hz as u64 * 1_032_444 + 50_000) / 100_000) as u16;
    let on = |f: u32| (f != 0) as u16;
    bk_write(0, 0x71, word(f1)) && bk_write(0, 0x72, word(f2)) && bk_write(0, 0x70, on(f1) << 15 | 0x45 << 8 | on(f2) << 7 | 0x45 * on(f2))
}
/// REG_74 for the general block's filter index.
const TX_FILTER: [u16; 6] = [0xE61C, 0xDF22, 0xD42D, 0xCC35, 0xFA02, 0xF50B];

/// The calibration's general block, from the copy whose marker is there (its address).
fn cal_general() -> Option<([u8; 32], u32)> {
    let mut g = [0u8; 32];
    for base in [0u32, 0x1000] {
        SpiFlash.read(base, &mut g);
        if g[0] == CAL_MARKER {
            return Some((g, base));
        }
    }
    None
}

/// What a transmission on `f` at `power` (0 Low, 1 Mid, 2 High) would use; None outside the calibration's windows
/// or where its code is 0.
fn tx_cal(f: u32, power: u8, narrow: bool) -> Option<rt880_app::model::TxCal> {
    let (g, base) = cal_general()?;
    let &(_, _, origin, band) = CAL_WINDOWS.iter().find(|w| f >= w.0 && f <= w.1)?;
    let point = ((f - origin) / 500_000).min(15) as u8;
    let mut r = [0u8; 112];
    SpiFlash.read(base + 32 + band as u32 * 112, &mut r);
    let (hi, lo) = (r[16 + point as usize], r[32 + point as usize]);
    let code = match power {
        2 => hi,
        1 => ((hi as u16 + lo as u16) / 2) as u8,
        _ => lo,
    } & 0x3F;
    if code == 0 {
        return None;
    }
    // the PA path: 1 the HF gates (18-32 MHz), 3 the VHF PA (32-260), 4 the UHF PA (260-660), 5 800 MHz
    let route = match f {
        1_800_000..=3_199_999 => 1,
        3_200_000..=25_999_999 => 3,
        26_000_000..=66_000_000 => 4,
        84_000_000..=130_000_000 => 5,
        _ => return None,
    };
    let dev = if narrow { u16::from_le_bytes([r[10], r[11]]) } else { u16::from_le_bytes([r[3], r[4]]) };
    Some(rt880_app::model::TxCal { route, band, point, code, dev, filter: TX_FILTER[(g[9] as usize).min(5)], a2: route != 3 && route != 4 })
}

// ---- The screen's light and the key beep (v0.34) ----

const TMR14: u32 = 0x4000_2000;
/// The tone line into the speaker amp (fagci's rt880-fw, as facts; an output in nicFW too).
const TONE: Pin = Pin(PA, 5);

/// DISP-16: the screen's light by TMR14 channel 1 PWM on PA4 (mux 9), 200 Hz (div 135, period 2500 on the 67.5
/// MHz timer clock: fagci's rt880-fw, as facts). Starts dark; `bl_set` sets the duty.
fn bl_init() {
    modify(CRM_APB1EN, 0, 1 << 8);
    let (b, n) = (LCD_BL.base(), LCD_BL.1 as u32);
    modify(b + 0x20, 0xF << (4 * n), 9 << (4 * n)); // muxl: AF9, TMR14_CH1
    modify(b, 3 << (2 * n), 2 << (2 * n)); // mux mode
    wr(TMR14, 0);
    wr(TMR14 + 0x28, 134); // div
    wr(TMR14 + 0x2C, 2499); // period
    wr(TMR14 + 0x34, 0); // channel 1: dark
    wr(TMR14 + 0x18, 6 << 4 | 1 << 3); // channel 1: PWM mode A, its value buffered
    wr(TMR14 + 0x20, 1); // channel 1 on, active high
    wr(TMR14 + 0x14, 1); // div and period loaded
    modify(TMR14 + 0x44, 0, 1 << 15); // outputs on (only advanced timers have it; harmless here)
    wr(TMR14, 1 << 7 | 1); // period buffered, counting
}

/// The light's duty, thousandths.
fn bl_set(permille: u16) {
    wr(TMR14 + 0x34, permille.min(1000) as u32 * 2500 / 1000);
}

/// A busy wait of `us` on the cycle counter, the cable read meanwhile.
fn wait_us(us: u32) {
    let c0 = rd(CYCCNT);
    let n = us * (hz() / 1_000_000);
    let mut k = 0u32;
    while rd(CYCCNT).wrapping_sub(c0) < n && k < n {
        uart_poll();
        k += 1;
    }
}

/// The sound `s` (`App::sound`) on the speaker's tone line, its notes against the clock so that what a wait takes doesn't add
/// up. The amp must be on and awake. False: a key pressed meanwhile ended it, or, with `ptt` (talk permit), PTT let go.
fn play(app: &App, s: u8, ptt: bool) -> bool {
    let listening = LISTENING.load(Relaxed);
    if listening {
        BEEPING.store(u32::MAX, Relaxed); // the line is the sound's: silence to the PC
        TONE.output(false);
    }
    let (us, down) = (hz() / 1_000_000, scan());
    let until = |t: u32| {
        // (bounded, should the counter stop)
        let mut k = 0u32;
        while (t.wrapping_sub(rd(CYCCNT)) as i32) > 0 && k < hz() / 16 {
            uart_poll();
            k += 1;
        }
    };
    let (mut at, mut look, mut i, mut whole) = (rd(CYCCNT), 0, 0, true);
    let mut end = at;
    while let Some((f, long, pulse)) = app.sound(s, i).filter(|_| whole) {
        end = end.wrapping_add(long * us);
        // (a silence in steps of 5 ms)
        let period = if f == 0 { 5000 * us } else { hz() / f as u32 };
        while whole && (end.wrapping_sub(at) as i32) > 0 {
            if f != 0 {
                TONE.set(true);
                until(at.wrapping_add(period / 1000 * pulse as u32));
                TONE.set(false);
            }
            at = at.wrapping_add(period);
            look += period / us;
            if look >= 10_000 {
                look = 0;
                beat();
                let k = scan();
                whole = if ptt { k & 1 << 16 != 0 && TX_ARMED.load(Relaxed) } else { k & !down == 0 };
            }
            until(at);
        }
        i += 1;
    }
    if listening {
        analog(TONE);
        BEEPING.store(10, Relaxed); // and 20 ms for the line to settle
    }
    whole
}

// ---- Listen (v0.59, LINK-13): the receive audio to Console ----
//
// The tone line PA5 is also ADC1's channel 5, and carries what goes to the speaker, ahead of the volume knob. While Console listens it is an analog input: TMR6 at 24 kHz
// reads the last conversion and starts the next as a preempted one (the side keys' and battery's own conversions carry
// on around it), and every 2 ms PendSV, under everything but the main loop, takes the samples through listen.rs into
// the cable's ring. A redraw can't hold it up.

const TMR6: u32 = 0x4000_1000;
const RAW: usize = 8 * rt880_app::listen::CHUNK;
static mut RAW_BUF: [u16; RAW] = [0; RAW];
static RAW_HEAD: AtomicUsize = AtomicUsize::new(0);
static RAW_TAIL: AtomicUsize = AtomicUsize::new(0);
/// Made afresh each time Console starts to listen.
static mut LISTEN: MaybeUninit<rt880_app::listen::Listen> = MaybeUninit::uninit();
/// The line is being read, and whom for: Console (bit 0), APRS mode's packets (bit 1).
static LISTENING: AtomicBool = AtomicBool::new(false);
static LISTENERS: AtomicU32 = AtomicU32::new(0);
/// What is heard now (`ferrite_core::rxaudio::source`), from the main loop.
static AUDIO_SRC: AtomicU32 = AtomicU32::new(0xFF);
/// Chunks that count for nothing: the key beep has the line (MAX: until it ends).
static BEEPING: AtomicU32 = AtomicU32::new(0);

fn analog(p: Pin) {
    let (b, n) = (p.base(), p.1 as u32);
    modify(b + 0x0C, 3 << (2 * n), 0);
    modify(b, 3 << (2 * n), 3 << (2 * n));
}

fn listen_on(console: bool, decoder: Kind) {
    let who = console as u32 | (decoder as u32) << 1;
    let was = LISTENERS.load(Relaxed);
    if who == was {
        return;
    }
    if who ^ was == 1 && decoder != Kind::Off {
        // Console beside a decoder: that one goes on (a page being received isn't cut)
        if console {
            // SAFETY: PendSV looks at it only while LISTENERS says so
            unsafe { (*addr_of_mut!(LISTEN)).write(rt880_app::listen::Listen::new()) };
        }
        return LISTENERS.store(who, Release);
    }
    // another decoder: stopped, and started again for those there are
    if LISTENING.load(Relaxed) {
        wr(TMR6, 0);
        wr(TMR6 + 0x0C, 0);
        wr(NVIC_ICER + 4, 1 << (54 - 32));
        LISTENING.store(false, Relaxed);
    }
    LISTENERS.store(who, Relaxed);
    if who != 0 {
        analog(TONE);
        modify(ADC1 + 0x10, 7 << 15, 4 << 15); // channel 5: 47.5 cycles
        wr(ADC1 + 0x38, 5 << 15); // the preempted group: one conversion, channel 5
        modify(ADC1 + 0x08, 3 << 20, 0); // started by software only
        modify(CRM_APB1EN, 0, 1 << 4);
        wr(TMR6, 0);
        RAW_HEAD.store(0, Relaxed);
        RAW_TAIL.store(0, Relaxed);
        BEEPING.store(10, Relaxed); // the line's own level first
        // SAFETY: the timer is off and PendSV has run dry: nothing else has them
        unsafe {
            (*addr_of_mut!(LISTEN)).write(rt880_app::listen::Listen::new());
            (&mut *addr_of_mut!(DECODER)).set(decoder);
        }
        // what the last one found that nobody took: another decoder's
        PACKET_TAIL.store(PACKET_HEAD.load(Relaxed), Relaxed);
        MORSE_TAIL.store(MORSE_HEAD.load(Relaxed), Relaxed);
        wr(TMR6 + 0x28, 0);
        wr(TMR6 + 0x2C, hz() / 2 / rt880_app::listen::SAMPLE_HZ - 1); // the timer clock: half the core's
        wr(TMR6 + 0x14, 1);
        wr(TMR6 + 0x10, 0);
        wr(TMR6 + 0x0C, 1);
        wr(NVIC_ICPR + 4, 1 << (54 - 32));
        wr(NVIC_ISER + 4, 1 << (54 - 32));
        LISTENING.store(true, Relaxed);
        wr(TMR6, 1);
    } else {
        TONE.output(false);
    }
}

// ---- The decoders (docs/DECODERS.md, docs/APRS.md): out of the same samples, one at a time ----

static mut DECODER: Decoder = Decoder::Off;
/// The line has the decoder's audio on it now (APRS mode's: squelch or not); packet tones are on the channel.
static TAP: AtomicBool = AtomicBool::new(false);
static PACKET_TONES: AtomicBool = AtomicBool::new(false);
/// Frames heard, from PendSV to the main loop: their length first. (One that finds it full is lost: its sender tries again.)
const PACKETS: usize = 3;
static mut PACKET_BUF: [(usize, [u8; rt880_app::packet::FRAME_MAX]); PACKETS] = [(0, [0; rt880_app::packet::FRAME_MAX]); PACKETS];
static PACKET_HEAD: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "tx-bench")]
static PACKET_AT: AtomicU32 = AtomicU32::new(0);
static PACKET_TAIL: AtomicUsize = AtomicUsize::new(0);
/// Morse characters, the same way: a second's worth at 40 words a minute.
static MORSE: [AtomicU8; 16] = [const { AtomicU8::new(0) }; 16];
static MORSE_HEAD: AtomicUsize = AtomicUsize::new(0);
static MORSE_TAIL: AtomicUsize = AtomicUsize::new(0);

/// What the decoder found, from PendSV.
fn found_put(f: &[u8]) {
    if LISTENERS.load(Relaxed) >> 1 != Kind::Cw as u32 {
        return packet_put(f);
    }
    let h = MORSE_HEAD.load(Relaxed);
    let next = (h + 1) % MORSE.len();
    if next != MORSE_TAIL.load(Acquire) {
        MORSE[h].store(f[0], Relaxed);
        MORSE_HEAD.store(next, Release);
    }
}

/// The Morse character heard next.
fn morse_take() -> Option<u8> {
    let t = MORSE_TAIL.load(Relaxed);
    (t != MORSE_HEAD.load(Acquire)).then(|| {
        let c = MORSE[t].load(Relaxed);
        MORSE_TAIL.store((t + 1) % MORSE.len(), Release);
        c
    })
}

fn packet_put(f: &[u8]) {
    let (h, n) = (PACKET_HEAD.load(Relaxed), f.len().min(rt880_app::packet::FRAME_MAX));
    let next = (h + 1) % PACKETS;
    if next != PACKET_TAIL.load(Acquire) {
        // SAFETY: PendSV is the only writer, and the main loop doesn't read this one until HEAD has passed it
        let p = unsafe { &mut (*addr_of_mut!(PACKET_BUF))[h] };
        p.0 = n;
        p.1[..n].copy_from_slice(&f[..n]);
        PACKET_HEAD.store(next, Release);
    }
}

/// The oldest frame heard, to `f`.
fn packet_take(mut f: impl FnMut(&[u8])) {
    let t = PACKET_TAIL.load(Relaxed);
    if t != PACKET_HEAD.load(Acquire) {
        // SAFETY: PendSV is done with it, and writes there again only once TAIL has passed it
        let p = unsafe { &(*addr_of_mut!(PACKET_BUF))[t] };
        f(&p.1[..p.0]);
        PACKET_TAIL.store((t + 1) % PACKETS, Release);
    }
}

extern "C" fn tmr6_irq() {
    wr(TMR6 + 0x10, 0);
    let x = rd(ADC1 + 0x3C) as u16;
    modify(ADC1 + 0x08, 0, 1 << 22);
    let h = RAW_HEAD.load(Relaxed);
    // SAFETY: this interrupt is the only writer; PendSV is 8 chunks behind at the most, or the samples are lost
    unsafe { (*addr_of_mut!(RAW_BUF))[h] = x };
    let h = (h + 1) % RAW;
    RAW_HEAD.store(h, Release);
    if h % rt880_app::listen::CHUNK == 0 {
        wr(0xE000_ED04, 1 << 28); // PendSV
    }
}

#[exception]
fn PendSV() {
    use rt880_app::listen::CHUNK;
    while LISTENING.load(Relaxed) {
        let t = RAW_TAIL.load(Relaxed);
        if (RAW_HEAD.load(Acquire) + RAW - t) % RAW < CHUNK {
            break;
        }
        // SAFETY: a whole chunk the timer has left; LISTEN and DECODER are made before the timer runs, and PendSV's alone while
        // it does
        let (raw, d) = unsafe { (&*(addr_of_mut!(RAW_BUF) as *const u16).add(t).cast::<[u16; CHUNK]>(), &mut *addr_of_mut!(DECODER)) };
        let b = BEEPING.load(Relaxed);
        if b != 0 && b != u32::MAX {
            BEEPING.store(b - 1, Relaxed);
        }
        if LISTENERS.load(Relaxed) & 1 != 0 {
            // SAFETY: as above
            let l = unsafe { (*addr_of_mut!(LISTEN)).assume_init_mut() };
            l.chunk(raw, AUDIO_SRC.load(Relaxed) as u16, b != 0, &mut |w| !TX_HOLD.load(Relaxed) && tx_put(w, TX_RING - 1));
        }
        let tap = b == 0 && TAP.load(Relaxed);
        if tap {
            d.chunk(raw, &mut found_put);
        } else {
            d.rest(&mut found_put);
        }
        PACKET_TONES.store(tap && d.busy(), Relaxed);
        RAW_TAIL.store((t + CHUNK) % RAW, Release);
    }
}

/// The speaker amp (AF MUTE, PF8, powering U510 through Q506/Q507: fagci's notes) takes more than 25 ms to
/// open: a beep from a sleeping amp waits this long for it (v0.34's 20 ms left only a click; with the amp already
/// on, the beep was heard), the keys not held up meanwhile.
const BEEP_LEAD_MS: u32 = 40;
const BEEP_TAIL_MS: u32 = 10;

/// One conversion of ADC1 channel `ch` (0-4095; 4095 if it doesn't finish).
fn adc_read(ch: u32) -> u16 {
    modify(ADC1 + 0x34, 0x1F, ch);
    wr(ADC1, 0);
    modify(ADC1 + 0x08, 0, 1 << 30);
    let mut k = 0u32;
    while rd(ADC1) & (1 << 1) == 0 {
        k += 1;
        if k > 50_000 {
            return 4095;
        }
    }
    (rd(ADC1 + 0x4C) & 0xFFF) as u16
}

/// Debounced keys and their events, as the simulator makes them: Down at once; Short (if not long) and Up on
/// release; Long after 500 ms; Repeat for UP and DOWN from 400 ms, every 120 ms. A key held at power-on (PTT, to
/// enter the bootloader) is ignored until it is let go.
struct Keys {
    raw: u32,
    since: u32,
    stable: u32,
    ignore: u32,
    down_at: [u32; N_KEYS],
    long: u32,
    rep_at: [u32; N_KEYS],
}

/// The keys held at power-on and still ignored (DEBUG 19).
static KEYS_IGNORED: AtomicU32 = AtomicU32::new(0);

impl Keys {
    fn new(now: u32) -> Keys {
        let b = scan();
        KEYS_IGNORED.store(b, Relaxed);
        Keys { raw: b, since: now, stable: b, ignore: b, down_at: [0; N_KEYS], long: 0, rep_at: [0; N_KEYS] }
    }

    fn poll(&mut self, now: u32, app: &mut App) {
        let b = scan();
        if b != self.raw {
            (self.raw, self.since) = (b, now);
        }
        if now.wrapping_sub(self.since) >= 20 && self.raw != self.stable {
            let (was, is) = (self.stable, self.raw);
            self.stable = is;
            self.ignore &= is;
            KEYS_IGNORED.store(self.ignore, Relaxed);
            for i in 0..N_KEYS {
                let bit = 1 << i;
                if self.ignore & bit != 0 {
                    continue;
                }
                if is & bit != 0 && was & bit == 0 {
                    self.down_at[i] = now;
                    self.rep_at[i] = now;
                    self.long &= !bit;
                    app.key(Ev::Down(key_of(i)));
                } else if is & bit == 0 && was & bit != 0 {
                    if self.long & bit == 0 {
                        app.key(Ev::Short(key_of(i)));
                    }
                    app.key(Ev::Up(key_of(i)));
                }
            }
        }
        for i in 0..N_KEYS {
            let bit = 1 << i;
            if self.stable & bit == 0 || self.ignore & bit != 0 {
                continue;
            }
            let held = now.wrapping_sub(self.down_at[i]);
            if self.long & bit == 0 && held >= 500 {
                self.long |= bit;
                app.key(Ev::Long(key_of(i)));
            }
            let k = key_of(i);
            if matches!(k, Key::Up | Key::Down) && held >= 400 && now.wrapping_sub(self.rep_at[i]) >= 120 {
                self.rep_at[i] = now;
                app.key(Ev::Repeat(k));
            }
        }
    }
}

/// v0.32: Ferrite's battery gauge (PWR-22: its averages, curve, deadband and warning) on stock's default thresholds
/// (6.2 to 7.7 V; this radio's own calibration isn't read), fed the RT-880's mV on Ferrite's scale.
#[derive(Default)]
struct Bat {
    gauge: ferrite_core::battery::Battery,
    at: u32,
    mv: u16,
}

impl Bat {
    /// Read twice a second, and what the screen has.
    #[inline(never)]
    fn poll(&mut self, t: u32, live: &mut Live) {
        if self.mv == 0 || t.wrapping_sub(self.at) >= 500 {
            (self.at, self.mv) = (t, battery().1);
        }
        const GAUGE: ferrite_core::txcal::Gauge = ferrite_core::txcal::Gauge([0x81, 0x87, 0x8E, 0x93, 0x98, 0xA0, 0xBB]);
        // on the RT-950's scale: (reading >> 4) x 48.2 mV
        if let Some(sh) = self.gauge.update(&GAUGE, (self.mv as u32 * 160 / 482) as u16, t, false) {
            live.battery_pct = sh.pct;
            (live.battery_low, live.battery_cutoff, live.battery_settling) = (sh.low, sh.cutoff, sh.settling);
        }
        live.battery_mv = self.mv;
    }
}

/// The cable: what came in, and the answers.
#[inline(never)]
fn cable(link: &mut Link, app: &mut App) {
    if link.overrun(app, RX_LOST.load(Relaxed)) {
        RX_TAIL.store(RX_HEAD.load(Acquire), Release);
    }
    for _ in 0..64 {
        if !link.ready() {
            break;
        }
        match uart_take() {
            Some(b) => link.feed(b),
            None => break,
        }
    }
    if RX_FRAMING.swap(0, Relaxed) != 0 {
        link.framing_error();
    }
    link.poll(app, &mut Uart);
    if let Some(r) = link.rate_asked() {
        uart_rate(r);
    }
}

// ---- Main ----

// Made at the start of main, in place: with their values they would be in flash whole (5.5 KB), for a few fields.
static mut APP: MaybeUninit<App> = MaybeUninit::uninit();
static mut LINK: MaybeUninit<Link> = MaybeUninit::uninit();

#[entry]
fn main() -> ! {
    undo_ptt_lock();
    clocks();
    let fast = clocks_135();
    stack_paint(); // v0.44: the high-water mark's ground, before anything goes deep
    modify(CRM_AHBEN1, 0, 0b10_1111); // GPIO A, B, C, D, F
    modify(CRM_AHBEN2, 1 << 7, 0); // USB off: it can hold PA11/PA12
    modify(CRM_APB2EN, 0, 1 << 5 | 1 << 12); // USART6, SPI1
    modify(CRM_APB1EN, 0, 1 << 14); // SPI2
    mirror_nicfw_gpio();
    pins_safe();
    tx_kill(); // v0.37: a reset of the MCU alone (a watchdog) would leave BK-A as it was
    uart_init();
    LED_GREEN.output(true);
    LED_RED.output(false);
    KEY_LIGHT.output(false);
    #[cfg(feature = "transmit")]
    say(&[concat!("rt880-radio v", rt880_app::build!(), ": A started").as_bytes()]);
    #[cfg(not(feature = "transmit"))]
    say(&[concat!("rt880-radio v", rt880_app::build!(), " receive only: A started").as_bytes()]);
    whole::check();
    if !whole::whole() {
        say(&[b"B1 the image isn't whole: nothing is transmitted"]);
    }
    if !fast {
        say(&[b"B2 the PLL did not start: 8 MHz"]);
    }
    // the cycle counter: running?
    let c0 = rd(CYCCNT);
    for _ in 0..100 {
        core::hint::spin_loop();
    }
    if rd(CYCCNT) == c0 {
        // SAFETY: one thread
        unsafe { (*addr_of_mut!(CLOCK)).live = false };
    }
    for p in COLS {
        p.output(true);
    }
    for p in ROWS {
        p.input(true);
    }
    PTT.input(true); // with its pull-up, as fagci's: a released PTT never floats
    adc_init();
    SpiFlash::init();
    irq_on();
    let mut lcd = Lcd;
    // the backlight off through the panel's start-up; on once the first screen is drawn
    TONE.output(false);
    bl_init(); // dark until the first screen is drawn
    Lcd::bus_on();
    lcd.init();
    lcd.fill_all(0x0000);
    // SAFETY: one thread, no interrupts: the only references to these statics
    let app = App::new_at(unsafe { &mut *addr_of_mut!(APP) });
    let link = Link::new_at(unsafe { &mut *addr_of_mut!(LINK) });
    if SpiFlash::id() >> 8 != 0 {
        app.mount(unsafe { &mut *addr_of_mut!(FLASH) });
        fonts::mount(font_read);
        ferrite_ui::textpix::set_reader(text_read);
        rt880_app::overlay::mount(app);
    }
    say(&[b"E store mounted, channels=", &hex(app.store().count() as u32), b" flash faults=", &hex(FL_FAULTS.load(Relaxed))]);
    let mut rx = Rx::new();
    rx.init();
    let mut xb_side = xb::Side::new();
    let mut gps = gps::Gps::new();
    rt880_app::link::set_debug(debug);
    let mut paused = false;
    let mut keys = Keys::new(now());
    let mut live = Live::new();
    live.rssi = [-127; 3];
    live.battery_settling = true; // no reading yet
    KNOWN.store(flash_crc(STOCK_BOOT, SLOT_AT - STOCK_BOOT) == rt880_app::BOOTLOADER_CRC, Relaxed);
    live.known = known_radio();
    let mut bat = Bat::default();
    let mut drawn = false;
    let mut bl_duty = 0u16;
    let mut tx_dry: Option<rt880_app::model::TxCal> = None;
    let mut tx_state: (u8, &'static str) = (0, "");
    let (mut extras, mut extras_at) = (rt880_app::model::TxExtras::default(), 0u32);
    let mut stack_at = 0u32;
    // the last start ended in a crash: said on the screen, and here
    if let Some((why, at)) = crash_last() {
        START_WHY.fetch_or(why << 12, Relaxed);
        say(&[b"H restarted after a crash: cause=", &hex(why), b" at=", &hex(at)]);
        app.restarted(match why { CRASH_STOPPED => "the main loop stopped", CRASH_STACK => "out of stack", _ => "a fault at" }, at);
    }
    app.power_on();
    app.cut = !whole::whole();
    app.hello(now());
    let (started, mut steady) = (now(), false);
    tick_on();
    loop {
        let t = now();
        beat();
        if !steady && t.wrapping_sub(started) >= 60_000 {
            steady = true;
            crash_clear();
        }
        keys.poll(t, app);
        let slots = [app.slot(0).air(), app.slot(1).air(), app.slot(2).air()];
        let now_paused = RX_PAUSED.load(Relaxed);
        if paused && !now_paused {
            // the cable drove BK-A: everything set again
            (rx.want, rx.sq, rx.tone) = (None, None, None);
        }
        paused = now_paused;
        // the key-up extras (the tail on receive here): the active channel's record read twice a second, not each pass
        if t.wrapping_sub(extras_at) >= 500 {
            (extras, extras_at) = (app.tx_extras(), t);
        }
        let tone_scan = app.tone_searching();
        let ctl = Ctl { aprs: app.aprs_home() && !tone_scan && !app.hunting(), mark: app.aprs_mark() && !tone_scan, dec: app.decoder(), watch: if tone_scan { 0 } else { app.watch_mask() }, monitor: app.monitor(), mute: app.muted(), off: app.off(), tail_rx: extras.tail_rx, bass: extras.rx_bass, tone_scan, save: if app.hunting() { 0 } else { app.save_level() }, input: app.last_input(), scan: app.scanning(), zones: app.zones_on() && !tone_scan, dtmf: app.dtmf_wanted() };
        rx.si.ask = app.seeking();
        rx.si.gain.want = app.fm_gain();
        rx.si.hf.want = app.hf_opts();
        let mut slots = slots;
        // SCAN-12: a scan's look at a priority channel, the slot staying where it is
        if let Some(sl) = app.scan_look() {
            slots[app.active()] = sl;
        }
        // no USB, LSB or CW without a good SSB patch: a mode nothing receives
        if app.ssb_patch() != rt880_app::ssb::State::Verified {
            slots.iter_mut().filter(|s| rt880_app::hf::is_ssb(s.mode)).for_each(|s| s.mode = 255);
        }
        // tone search hears the active slot's carrier, whatever its own receive tone
        if tone_scan {
            slots[app.active()].rx_tone = 0;
        } else if rx.search != ferrite_core::tonesearch::Search::new() {
            rx.search = ferrite_core::tonesearch::Search::new();
            rx.detect = rt880_app::Detect::NEW;
        }
        live.counted = None;
        let mut sweep = None;
        let scope = app.scoping();
        // v0.41: the band scope listening at one of its bars; or the ACARS screen
        let (one, acars) = match ctl.dec {
            Kind::Acars => (app.acars_rx().map(|f| (f, 2)), true),
            _ => (scope.and_then(|q| q.listen), false),
        };
        let on = if rx.txing {
            app.active()
        } else if paused {
            rx.wake(); // the cable's to drive
            if XB_TX_ENABLED {
                xb::Pair { rx: &mut rx, side: &mut xb_side, on: 0, dtmf: false }.paused();
            }
            app.active()
        } else if XB_TX_ENABLED && app.xb_on() {
            // before the app's own commands: PTT takes BK-B off the air, then BK-A sends
            let mut p = xb::Pair { rx: &mut rx, side: &mut xb_side, on: app.active(), dtmf: ctl.dtmf };
            app.xb_step(t, &mut p);
            let on = p.on;
            xb::HUSH.store(app.xb_on() && xb::HUSH.load(Relaxed), Relaxed);
            on
        } else if let Some((f, mode)) = one {
            // the active slot as that frequency and mode, no watch
            rx.sweep_off();
            let mut sl = slots[app.active()];
            (sl.f, sl.mode, sl.rx_tone, sl.chan) = (f, mode, 0, None);
            if acars && sl.sq == 0 {
                sl.sq = 4; // (its squelch says whether there is a signal)
            }
            let one = [sl; rt880_app::SLOTS];
            let quiet = Ctl { aprs: false, mark: false, dec: if acars { ctl.dec } else { Kind::Off }, watch: 0, monitor: if acars { ctl.monitor } else { 0 }, mute: 0, off: 0, tail_rx: false, bass: false, tone_scan: false, save: 0, input: 0, scan: false, zones: false, dtmf: ctl.dtmf };
            rx.poll(t, &one, app.active(), quiet);
            live.scope.open = rx.open;
            app.active()
        } else if let Some(q) = scope {
            sweep = Some((q, false));
            rx.speaker(t);
            app.active()
        } else if let Some(band) = app.counting() {
            rx.sweep_off();
            live.counted = rx.count(t, band);
            rx.speaker(t);
            app.active()
        } else {
            if !rx.naps.asleep() {
                rx.sweep_off();
            }
            if rx.counting {
                rx.count_off();
            }
            // v0.60: the zone watch's next look
            if ctl.zones {
                if let Some(carrier) = rx.more.take() {
                    match app.zone_next(carrier) {
                        Some((s, sl)) => (rx.look, rx.probe, rx.landed) = (Look::Look { s, since: t }, sl, false),
                        None => rx.look = Look::Home,
                    }
                }
            }
            let on = rx.poll(t, &slots, app.active(), ctl);
            // home's Single + scope: its strip, only while Battery Save has the receiver asleep
            if rx.naps.asleep() {
                sweep = app.strip().map(|q| (q, true));
            }
            on
        };
        if let Some((q, strip)) = sweep {
            rx.sweep(t, &q, &mut live.scope, strip);
        }
        let act = slots[app.active()];
        live.heard = rx.verdict.map(|h| (act.f, act.rx_tone, h));
        live.zone_heard = match (rx.look, rx.probe.chan) {
            (Look::Hold { s, .. }, Some(n)) if ctl.zones && rx.open => Some((s as u8, n)),
            _ => None,
        };
        live.rssi = rx.rssi;
        live.ps = [[0; 8]; rt880_app::SLOTS];
        (live.rt, live.stereo, live.snr) = ([0; 64], false, 0);
        live.loading = rx.si.hf.percent();
        if si_mode(&slots[app.active()]).is_some() {
            live.ps[app.active()] = rx.si.station.ps;
            (live.rt, live.stereo, live.snr) = (rx.si.station.rt, rx.si.stereo, rx.si.snr);
        }
        live.sought = rx.si.seek.done;
        // the antenna connector the UI asks for (ALARM), the relay switched at most every 300 ms
        if !rx.txing && app.antenna() != rx.ant && t.wrapping_sub(rx.ant_at) >= 300 {
            ANT.set(app.antenna());
            (rx.ant, rx.ant_at) = (app.antenna(), t);
        }
        live.rx = [false; rt880_app::SLOTS];
        live.rx[on] = rx.open;
        // v0.59: what the speaker has, for Console's Listen
        let mut play = [false; rt880_app::SLOTS];
        play[on] = rx.play && !rx.txing;
        let bcast = (!rx.txing && rx.si.playing() && !rx.si.muted).then_some(app.active() as u8);
        AUDIO_SRC.store(rt880_app::listen::source(play, bcast, slots[app.active()].hf()) as u32, Relaxed);
        for k in 0..rt880_app::SLOTS {
            live.dtmf[k] = rx.dtmf[k].heard;
        }
        #[cfg(feature = "diag")]
        match DEBUG_EVENT.swap(0, Relaxed) {
            0 => {}
            CLEAR_EVENTS if rx.txing => {} // an erase: not on the air
            CLEAR_EVENTS => {
                let _ = app.clear_events();
            }
            d => {
                let s = (d >> 8 & 0xFF) as usize % rt880_app::SLOTS;
                rx.digits.digit(s, d as u8, slots[s].f, t);
            }
        }
        if let Some(e) = rx.digits.ended(t) {
            app.log_event(e);
        }
        live.minutes = 0xFFFF; // no clock of its own: the time is Console's (App::clock)
        // v0.44: the stack's high-water mark, read once a second
        if t.wrapping_sub(stack_at) >= 1000 {
            stack_at = t;
            let (peak, room) = stack_peak();
            (live.stack_peak, live.stack_room) = (peak as u16, room as u16);
        }
        bat.poll(t, &mut live);
        gps.poll(app, t);
        app.tick(t, &live);
        // v0.79: PTT's commands before the screen is drawn. A whole screen takes 0.3 s: after it, the voice went out that
        // much late, and the transmitter's own clock (0.3 s from PTT let go) had it off before its end tone, callsign or
        // tail. The beep and the dialler's sending wait for the drawing, as ever
        // (v0.80) the dialler's slot as it was checked: Console may tune it before the sending
        let (mut sound, mut dial) = (None, None);
        while let Some(c) = app.pop_cmd() {
            match c {
                rt880_app::Cmd::Beep => sound = sound.or(Some(rt880_app::sounds::KEY)),
                rt880_app::Cmd::Sound(s) => sound = Some(s),
                // (the store wiped just before: nothing of it is saved again)
                rt880_app::Cmd::Restart => {
                    say(&[b"G reset"]);
                    delay_ms(30);
                    system_reset()
                }
                rt880_app::Cmd::Off => rx.switch_off(),
                // v0.37: keyed (Low, 2 m or 70 cm), or why not
                rt880_app::Cmd::Tx(true) | rt880_app::Cmd::TxEmergency => {
                    let confirmed = matches!(c, rt880_app::Cmd::TxEmergency);
                    match rx.tx_on(&app.slot(app.active()).air(), now(), confirmed, !by_cable(), app.tx_extras()) {
                        Ok(cal) => {
                            (tx_dry, tx_state) = (Some(cal), (1, ""));
                            rx.permit(app);
                        }
                        Err(why) => (tx_dry, tx_state) = (None, (2, why)),
                    }
                }
                // a release: the end tone, the callsign and the tail, then off; the time-out: off at once (TONE-11)
                rt880_app::Cmd::Tx(false) | rt880_app::Cmd::TxCut => {
                    if c != rt880_app::Cmd::TxCut {
                        let (x, id) = (app.tx_extras(), app.cw_id());
                        let whole = rx.tx_end(x, id.as_bytes(), || {
                            cable(link, app);
                            bat.poll(now(), &mut live);
                            !(live.battery_low || live.battery_cutoff)
                        });
                        app.cw_id_done(whole);
                        // the EXIT that ended it does nothing else
                        let exit = scan() & 1 << 15;
                        (keys.raw, keys.stable, keys.long) = (keys.raw | exit, keys.stable | exit, keys.long | exit);
                    }
                    rx.tx_off();
                    (tx_dry, tx_state) = (None, (0, ""));
                }
                rt880_app::Cmd::Keyed(sym) => rx.keyed(sym),
                rt880_app::Cmd::Dtmf(d) => dial = Some((d, app.slot(app.active()).air())),
                _ => {}
            }
        }
        app.render(&mut lcd);
        if !drawn && !app.painting() {
            bl_set(app.backlight_duty()); // the light on once the first screen is there, all of it
            bl_duty = app.backlight_duty();
            drawn = true;
        }
        cable(link, app);
        // (not when the decoder is another than the one this pass knows of: a frame of one is nothing to the other)
        if !rx.txing && app.takes(ctl.dec) && LISTENERS.load(Relaxed) >> 1 == ctl.dec as u32 {
            packet_take(|f| {
                #[cfg(feature = "tx-bench")]
                PACKET_AT.store(now(), Relaxed);
                // (APRS's go to KISS's app too)
                if ctl.dec == Kind::Packets { link.packet(app, f, &mut Uart) } else { app.decoded(ctl.dec, f) }
            });
        }
        while let Some(c) = morse_take() {
            app.decoded(Kind::Cw, &[c]);
        }
        rx.aprs(app, link, ctl.aprs && ctl.dec == Kind::Packets);
        listen_on(link.listening(), app.decoder());
        live.listening = link.listening();
        // a bench tool that paused the receiver and went away: receiving again (v0.80: whatever else talks on the cable)
        if now().wrapping_sub(DEBUG_AT.load(Relaxed)) > 30_000 {
            RX_PAUSED.store(false, Relaxed);
        }
        // v0.45, LINK-24: REBOOT answered: what is unsaved saved, the answer's last bytes out, then the bootloader
        if !rx.txing && rt880_app::link::reboot_asked() {
            app.save_now();
            delay_ms(30);
            enter_loader();
        }
        if let Some(s) = sound {
            rx.beep(now(), s);
        }
        // the dialler's digits, keyed and sent (not while PTT already has it keyed); its result counted
        if let Some((d, sl)) = dial.filter(|_| !rx.txing) {
            let r = rx.send_dtmf(&sl, d.as_bytes(), now(), app.tx_extras());
            live.dtmf_seq = live.dtmf_seq.wrapping_add(1);
            (live.dtmf_ok, live.dtmf_why) = match r {
                Ok(()) => (true, ""),
                Err(why) => (false, why),
            };
        }
        #[cfg(feature = "tx-bench")]
        rx.packet();
        // v0.47: the transmitter's own clock turned it off (or DEBUG 1B tried it): the receiver back
        match TX_CUT.swap(0, Relaxed) {
            0 => {}
            why => {
                if XB_TX_ENABLED && app.xb_on() {
                    xb_side.cut("the radio's own limit");
                }
                if rx.txing {
                    rx.tx_off();
                    rx.tx_cut = why != CUT_PTT;
                    tx_state = (2, ["", "PTT let go", "the radio was too busy", "the radio's time limit"][why.min(3) as usize]);
                } else {
                    rx.bk_a_init();
                    (rx.want, rx.sq, rx.tone) = (None, None, None);
                }
            }
        }
        // v0.37: the PTT line itself (let go 150 ms: off, whatever the UI said), and the hard limit
        if rx.txing {
            let t = now();
            if ptt_up() {
                let at = *rx.ptt_up_at.get_or_insert(t);
                if t.wrapping_sub(at) >= 150 {
                    rx.tx_off();
                    tx_state = (2, "PTT let go");
                }
            } else {
                rx.ptt_up_at = None;
            }
            if rx.txing && t.wrapping_sub(rx.tx_at) >= rx.tx_limit {
                rx.tx_off();
                rx.tx_cut = true;
                tx_state = (2, if rx.tx_limit < TX_LIMIT_MS { "the 10 s first-test limit" } else { "the radio's 3 min limit" });
            }
        }
        // PTT let go: the hard limit's lock and a stop's report clear (the next press starts afresh)
        if !rx.txing && ptt_up() {
            rx.tx_cut = false;
            if tx_state.0 == 2 {
                tx_state = (0, "");
            }
        }
        live.tx_cal = tx_dry;
        live.tone_found = rx.search.found;
        (live.tx_state, live.tx_why) = tx_state;
        app.chips(CHIPS_OK.load(Relaxed));
        rx.beep_due(app);
        lamps(app.lamps(rx.open, rx.txing));
        // DISP-16: the brightness, live as it is edited
        if drawn && app.backlight_duty() != bl_duty {
            bl_duty = app.backlight_duty();
            bl_set(bl_duty);
        }
        LOOPS.fetch_add(1, Relaxed);
        // v0.53: the core rests until the next 10 ms tick when nothing is in a hurry. Not with anything on the speaker
        // (its supply's 100 Hz steps could be heard), nor keyed, scanning, sweeping or counting, nor the cable in use
        let hurry = rx.txing
            || paused
            || rx.play
            || rx.si.state != SiState::Off
            || rx.beep_at.is_some()
            || (rx.amp_hold.wrapping_sub(now()) as i32) > 0
            || app.scanning()
            || tone_scan
            || app.scoping().is_some()
            || rx.sweeping
            || app.counting().is_some()
            || XB_TX_ENABLED && app.xb_on()
            // v0.96: nor while pages are listened for: the rest spoils them (docs/DECODERS.md)
            || LISTENERS.load(Relaxed) >> 1 == Kind::Pages as u32
            || link.busy()
            || link.quiet_ms(app) < 200;
        if !hurry {
            idle();
        }
    }
}

/// Passes of the main loop (DEBUG 1D).
static LOOPS: AtomicU32 = AtomicU32::new(0);

// ---- The BK4819s (v0.15): their 3-wire bus, and a guard that keeps transmit off ----
//
// RT-880 facts (fagci's rt880-fw notes and measurements): BK-A (U201) is the only receiver on the antenna, its GPIO
// outputs (REG_33) switch the band filters; BK-B (U400) has no receive input and is kept asleep. The bus is
// bit-banged: SCN low, 8 address bits (bit 7 set to read), 16 data bits, MSB first, data set while SCK is high and
// taken on its rising edge; on a read the chip drives SDA after each falling edge, slowly on this board (sampled
// 2.5 us after). Timings: half clock 150 ns, 1 us from the address to the data.

struct BkPins {
    scn: Pin,
    sda: Pin,
    sck: Pin,
}

const BK: [BkPins; 2] = [
    BkPins { scn: Pin(PA, 8), sda: Pin(PC, 9), sck: Pin(PF, 6) },
    BkPins { scn: Pin(PC, 7), sda: Pin(PC, 6), sck: Pin(PC, 8) },
];

fn cycles_ns(n: u32) -> u32 {
    (hz() / 1_000_000 * n / 1000).max(1)
}

fn wait_cycles(c: u32) {
    let c0 = rd(CYCCNT);
    while rd(CYCCNT).wrapping_sub(c0) < c {}
}

/// Both lines high and the chip deselected.
fn bk_idle(c: usize) {
    let p = &BK[c];
    p.scn.output(true);
    p.sck.output(true);
    p.sda.output(true);
}

fn bk_bits(p: &BkPins, v: u32, n: u32, half: u32) {
    for i in (0..n).rev() {
        p.sda.set(v >> i & 1 != 0);
        wait_cycles(half);
        p.sck.set(false);
        wait_cycles(half);
        p.sck.set(true);
        wait_cycles(half);
    }
}

/// v0.37: set inside `Rx::tx_on` (and cleared first thing in `tx_off` and `tx_kill`): while it is, the guard lets the
/// transmit values through, the PA's drive no higher than TX_CODE_MAX (the calibration's code for the power chosen, at the
/// frequency being keyed). Besides `tx_on` only DEBUG 1B sets it, for 4 s at most, to time SysTick: nothing is keyed then.
/// The interface asks it too (App::on_air): whatever keyed, no page loads or runs and nothing is written to the flash.
use rt880_app::overlay::TX_ARMED;
static TX_CODE_MAX: AtomicU32 = AtomicU32::new(0);

/// REG_7D with the microphone's gain (its low 5 bits, 0.5 dB each) at 0: fagci's value.
const MIC_7D: u16 = 0xE940;

/// What may be written to a BK4819 here. BK-B: its sleep values alone (REG_30 0, REG_37 0x1D00). BK-A, receive:
/// not REG_30's PA gain, mic ADC or TX DSP (bits 3, 2, 1); not REG_33's transmit path switches (VHF TX 0x08, UHF TX
/// 0x04) or anything beyond its receive GPIOs (HF 0x01, 800 0x02, VHF 0x10, UHF 0x20, DCS 0x40); REG_36 (PA drive)
/// only off (0, or stock's 0x007F); not REG_51's transmit sub-tone (bit 15); never REG_00 (`Bk::reset` alone writes it).
/// Transmitting (v0.37, TX_ARMED; v0.91: and both chips right, CHIPS_OK): REG_30's transmit bits; REG_33 one PA switch alone (0x04 or 0x08); REG_36 on, at
/// most TX_CODE_MAX (the calibration's code for the power chosen); REG_51's transmit sub-tone (v0.38).
/// REG_7D: the microphone's gain alone (bits 4-0), the rest as fagci has it.
///
/// The crossband repeater's own, with `XB_TX_ENABLED`: `xb::guard`.
///
/// The tx-bench build: `dry_ok` first, armed or not.
fn bk_write_ok(c: usize, reg: u8, v: u16) -> bool {
    #[cfg(feature = "tx-bench")]
    if !dry_ok(reg, v) {
        return false;
    }
    if let Some(may) = xb::guard(c, reg, v) {
        return may;
    }
    if c == 1 {
        return (reg == 0x30 && v == 0) || (reg == 0x37 && v == 0x1D00);
    }
    // what is always right on receive; a transmit value: only while keyed, and never in a receive-only build
    if rx_ok(reg, v) {
        return true;
    }
    rt880_app::TRANSMITS
        && xb::a_armed()
        && match reg {
            0x30 | 0x51 => true,
            0x33 => v == 0x0004 || v == 0x0008,
            0x36 => v & 0x03FF == 0x00FF && (v >> 10) as u32 <= TX_CODE_MAX.load(Relaxed),
            _ => false,
        }
}

/// What BK-A may always be sent: nothing here turns on any part of the transmitter.
const fn rx_ok(reg: u8, v: u16) -> bool {
    match reg {
        0x00 => false,
        0x30 => v & 0x000E == 0,
        0x33 => v & !0x0073 == 0,
        0x36 => v == 0 || v == 0x007F,
        0x51 => v & 0x8000 == 0,
        0x7D => v & !0x001F == MIC_7D,
        _ => true,
    }
}

// Every value there is, tried as this is compiled: no build's receive rule lets through the transmit DSP, the microphone's ADC
// or the PA's gain (REG_30 bits 1, 2, 3), a PA switch (REG_33 bits 2, 3), the PA's bias or its enable (REG_36), or the
// transmit sub-tone (REG_51 bit 15). A receive-only build has no other rule.
const _: () = {
    let mut v = 0;
    while v <= 0xFFFF_u32 {
        let w = v as u16;
        assert!(!rx_ok(0x30, w) || v & 0x000E == 0);
        assert!(!rx_ok(0x33, w) || v & 0x000C == 0);
        assert!(!rx_ok(0x36, w) || v & 0xFF80 == 0);
        assert!(!rx_ok(0x51, w) || v & 0x8000 == 0);
        v += 1;
    }
};

/// The tx-bench build's own rule: neither PA switch in REG_33, and no drive in REG_36 (its high byte is the PA's bias, its
/// bit 7 what turns that on), ever. The two registers are the PA's only way on, and `bk_write` the only way to them.
#[cfg(feature = "tx-bench")]
const fn dry_ok(reg: u8, v: u16) -> bool {
    match reg {
        0x33 => v & !0x0073 == 0,
        0x36 => v & !0x007F == 0,
        _ => true,
    }
}

// Every value there is, tried as this is compiled: a build whose rule lets a PA switch, the bias or its enable through
// doesn't build.
#[cfg(feature = "tx-bench")]
const _: () = {
    let mut v = 0;
    while v <= 0xFFFF_u32 {
        assert!(!dry_ok(0x33, v as u16) || v & 0x000C == 0);
        assert!(!dry_ok(0x36, v as u16) || v & 0xFF80 == 0);
        v += 1;
    }
};

/// PTT let go, for the main loop's own checks: not while the cable holds the key.
#[inline(always)]
fn ptt_up() -> bool {
    #[cfg(feature = "tx-bench")]
    if by_cable() {
        return false;
    }
    PTT.high()
}

/// Keyed over the cable (the tx-bench build's bench.rs), not by PTT: it has its own limits.
#[inline(always)]
fn by_cable() -> bool {
    #[cfg(feature = "tx-bench")]
    return rt880_app::bench::keyed();
    #[cfg(not(feature = "tx-bench"))]
    false
}

/// The transmitter off, from anywhere (start-up, a panic, a hard fault): disarmed, the gates low, BK-A's PA switches,
/// drive and transmit bits off. Every write a value the guard always lets through.
fn tx_kill() {
    TX_ARMED.store(false, Relaxed);
    TX_CODE_MAX.store(0, Relaxed);
    TX_HF.output(false);
    TX_29.output(false);
    bk_idle(0);
    bk_write(0, 0x33, 0x0000);
    bk_write(0, 0x36, 0x0000);
    bk_write(0, 0x30, 0x0000);
    xb::kill();
}

/// A guarded write: false (and nothing sent) when the guard refuses it.
fn bk_write(c: usize, reg: u8, v: u16) -> bool {
    BK_BUSY.store(true, Relaxed);
    core::sync::atomic::compiler_fence(Acquire);
    let ok = c <= 1 && reg <= 0x7F && bk_write_ok(c, reg, v);
    if ok {
        bk_send(c, reg, v, 150);
    }
    core::sync::atomic::compiler_fence(Release);
    BK_BUSY.store(false, Relaxed);
    ok
}

/// v0.91: the chips read right after their last start (`Rx::chips_start`). Nothing is armed without it: see `xb::a_armed`.
static CHIPS_OK: AtomicBool = AtomicBool::new(false);
/// How they started (DEBUG 23): for each, what was wrong before its first reset (255: no ID) and the resets it took; then
/// how often they had to be started again before a transmission.
static CHIPS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];
/// BK-A's registers `bkchip::SEEN` before its first reset (DEBUG 24), two to a word.
static CHIP_SEEN: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];

/// A BK4819 for `bkchip`. Its reset is the one write of REG_00 there is, never while a transmitter is armed; its bits go out
/// slowly (a half clock of 2 us): fagci's notes have a chip lose its ID after one sent fast.
struct Bk(usize);

impl rt880_app::bkchip::Chip for Bk {
    fn get(&mut self, reg: u8) -> u16 {
        bk_read(self.0, reg)
    }

    fn reset(&mut self, ms: u32) {
        if TX_ARMED.load(Relaxed) {
            return;
        }
        for v in [0x8000, 0x0000] {
            BK_BUSY.store(true, Relaxed);
            core::sync::atomic::compiler_fence(Acquire);
            bk_send(self.0, 0x00, v, 2_000);
            core::sync::atomic::compiler_fence(Release);
            BK_BUSY.store(false, Relaxed);
            delay_ms(ms);
        }
    }
}

/// The write itself, for `bk_write` and the reset alone; `ns`: half a clock.
fn bk_send(c: usize, reg: u8, v: u16, ns: u32) {
    let (p, half) = (&BK[c], cycles_ns(ns));
    p.scn.set(true);
    p.sck.set(true);
    wait_cycles(half);
    p.scn.set(false);
    bk_bits(p, reg as u32, 8, half);
    bk_bits(p, v as u32, 16, half);
    p.scn.set(true);
    wait_cycles(half);
    p.sck.set(true);
    p.sda.set(true);
}

fn bk_read(c: usize, reg: u8) -> u16 {
    if c > 1 || reg > 0x7F {
        return 0xFFFF;
    }
    BK_BUSY.store(true, Relaxed);
    let (p, half) = (&BK[c], cycles_ns(150));
    p.scn.set(true);
    p.sck.set(true);
    wait_cycles(half);
    p.scn.set(false);
    bk_bits(p, (reg | 0x80) as u32, 8, half);
    wait_cycles(cycles_ns(1000));
    p.sda.input(false);
    let mut v = 0u16;
    for _ in 0..16 {
        p.sck.set(true);
        wait_cycles(half);
        p.sck.set(false);
        wait_cycles(cycles_ns(2500));
        v = v << 1 | p.sda.high() as u16;
    }
    p.sda.output(true);
    p.scn.set(true);
    wait_cycles(half);
    p.sck.set(true);
    BK_BUSY.store(false, Relaxed);
    v
}

// ---- Receive (v0.16): BK-A on the active slot, its squelch on the speaker ----

/// The speaker amplifier's supply (PF8, "AF MUTE" on the schematic: Q506, Q507, U510): high plays.
const AF_MUTE: Pin = Pin(PF, 8);

/// REG_2B, FM and NFM (v0.63): the receive de-emphasis off (bit 8). With it on BK-A clips a voice square ahead of its
/// gains, whatever they are; off, the voice is whole but some 20 dB down, thinner, and with more hiss
/// (docs/HARDWARE.md, Audio). Chosen by ear. The other filters: `rx_af`, `TX_AF`.
#[cfg(feature = "transmit")]
use rt880_app::model::TX_AF;
use rt880_app::model::{rx_af, ACARS_AF, AM_AF, FLAT_AF, FM_AF};
/// REG_48, the receive audio's gains: Gain2 (bits 9-4, 0.5 dB each), then the AF DAC (bits 3-0). FM and NFM (v0.63): what
/// the de-emphasis gave made up here, Gain2 at its most and the DAC at 11: a voice about as loud as v0.62's.
const FM_GAIN: u16 = 0xB000 | 0x3F << 4 | 11;
/// While pages are listened for: 12 dB less. The line rests 515 counts under the ADC's top, and a page is some 1,300 high: its tops
/// were cut off, which costs pages (docs/DECODERS.md).
const PAGES_GAIN: u16 = FM_GAIN - (24 << 4);
/// AM and NAM, their de-emphasis as it was: v0.62's gains.
const AM_GAIN: u16 = 0xB000 | 0x22 << 4 | 4;

/// BK-A's receive set-up, as heard working in the v0.15 lab (values: fagci's rt880-fw BK4819_Init and
/// SetModulation, as facts): LDO, the band filters off, PA off, AGC (FM, automatic), the AF chain, FM demodulation.
const BK_RX_INIT: [(u8, u16); 30] = [
    (0x37, 0x1D0F), (0x33, 0x0000), (0x36, 0x0000), (0x37, 0x1F0F), (0x1E, 0x4C58), (0x1F, 0x5454),
    (0x13, 0x03DF), (0x14, 0x0210), (0x49, 0x2AB2), (0x7E, 0x302E), (0x3F, 0x0000), (0x3E, 0xA037),
    (0x48, FM_GAIN), (0x19, 0x1041), (0x24, 0x0000), (0x54, 0x9009), (0x55, 0x31A9), (0x75, 0xF50B),
    (0x47, 0x6142), (0x3D, 0x2AAB), (0x4A, 0x542E), (0x42, 0x6B5A), (0x2A, 0x7400), (0x2B, FM_AF),
    (0x2F, 0x9890), (0x28, 0x0600), (0x2C, 0x6662), (0x43, 0x1228), (0x30, 0x0000), (0x31, 0x0000),
];
/// REG_30, receive: VCO calibration, the RX link, discriminator, PLL/VCO and RX DSP; the AF DAC (bit 9) by the
/// squelch. No transmit bit (3, 2, 1): the guard refuses them anyway.
const RX_ON: u16 = 0xBDF1;
const AF_DAC: u16 = 1 << 9;
/// REG_30 ahead of RX_ON (its bit 15 from 0 to 1 calibrates the VCO), v0.77: everything off, the AF DAC with it. The 0x0200
/// of stock and fagci has the DAC on, and it stays on after (0xBFF1); here it is off until a squelch opens, so each
/// retune switched it on and off again, on the line the FM broadcast plays on.
const RX_RESET: u16 = 0x0000;

/// The CTC1 word for a CTCSS tone in tenths of a Hz (the BK4819's 20.64888 per Hz).
fn ctc_word(dhz: u16) -> u16 {
    ((dhz as u32 * 20_649 + 5_000) / 10_000) as u16 & 0x1FFF
}

/// A DCS code's 23-bit Golay codeword in the BK4819's order (the 12 data bits low: the code and 0x800; the 11
/// parity bits above), for code `c` (its octal digits' value, 0o023 for D023).
fn dcs_codeword(c: u16) -> u32 {
    let cw = (c as u32 & 0x1FF) | 0x800;
    let mut w = cw;
    for _ in 0..12 {
        w <<= 1;
        if w & 0x1000 != 0 {
            w ^= 0x08EA;
        }
    }
    cw | (w & 0x0FFE) << 11
}

/// The squelch thresholds for a level, 0 (always open) to 9: fagci's rt880-fw GetSql on its 0-10 scale (facts):
/// RSSI open 60-180 (REG_67's half-dB scale), noise open 64 down to 12, glitch open 100 down to 0; the close
/// thresholds 4 beyond. Returns (REG_78, REG_4F, glitch open, glitch close).
fn squelch_regs(level: u8) -> (u16, u16, u16, u16) {
    if level == 0 {
        return (0x0000, 0xFFFF, 0xFF, 0xFF);
    }
    let l = level.min(10) as i32;
    let ro = 60 + (120 * l + 5) / 10;
    let no = 64 - (52 * l + 5) / 10;
    let go = 100 - 10 * l;
    let (rc, nc, gc) = (ro - 4, no + 4, go + 4);
    ((ro << 8 | rc) as u16, (nc << 8 | no) as u16, go as u16, gc as u16)
}

/// BK-A receiving at (f, mode), which it can (`bk_receives`).
fn bk_tune(f: u32, mode: u8) {
    let filter = if f < 3_000_000 {
        0x01 // HF
    } else if f < 24_000_000 {
        0x10 // VHF
    } else if f < 80_000_000 {
        0x20 // UHF
    } else {
        0x02 // 800
    };
    bk_write(0, 0x33, filter);
    // the IF filter: FM 20 kHz, NFM 12, AM 10, NAM 6 (fagci's bandwidth table)
    bk_write(0, 0x43, match mode {
        0 => 0x47A8,
        1 => 0x1228,
        2 => 0x34CC,
        _ => 0x005C,
    });
    for (r, v) in if mode == 2 || mode == 7 { AM_REGS } else { FM_REGS } {
        bk_write(0, r, v);
    }
    bk_write(0, 0x38, f as u16);
    bk_write(0, 0x39, (f >> 16) as u16);
    bk_write(0, 0x30, RX_RESET);
    bk_write(0, 0x30, RX_ON);
    delay_ms(2);
}

/// REG_67 (half a dB each, 0 at -160 dBm) at `f`, `us` after going there, through the 12 kHz filter or the 20 kHz one.
fn bk_level(f: u32, narrow: bool, us: u32) -> u16 {
    bk_write(0, 0x43, if narrow { 0x1228 } else { 0x47A8 });
    bk_write(0, 0x38, f as u16);
    bk_write(0, 0x39, (f >> 16) as u16);
    bk_write(0, 0x30, RX_RESET);
    bk_write(0, 0x30, RX_ON);
    wait_us(us);
    bk_read(0, 0x67) & 0x1FF
}

/// The counter's: a carrier at `f`, strong and 6 dB over 200 kHz away; its level in dBm.
fn carrier(f: u32) -> Option<i16> {
    let off = if f + 20_000 > 130_000_000 { f - 20_000 } else { f + 20_000 };
    let on = bk_level(f, true, 5_000);
    let noise = bk_level(off, true, 5_000);
    (on >= rt880_app::counter::STRONG && on > noise + 12).then(|| (on / 2) as i16 - 160)
}

/// A squelch level on BK-A, the open and close delays (REG_4D and REG_4E's high bytes) kept.
fn squelch_set(level: u8, r4d: u16, r4e: u16) {
    let (r78, r4f, go, gc) = squelch_regs(level);
    bk_write(0, 0x78, r78);
    bk_write(0, 0x4F, r4f);
    bk_write(0, 0x4D, r4d & 0xFF00 | gc);
    bk_write(0, 0x4E, r4e & 0xFF00 | go);
}

/// BK-A in its deep sleep (its registers kept), and receiving again (REG_37: its regulators and crystal).
fn bk_sleep() {
    bk_write(0, 0x30, 0x0000);
    bk_write(0, 0x37, 0x1D00);
}

fn bk_wake() {
    bk_write(0, 0x37, 0x1F0F);
    bk_write(0, 0x30, RX_RESET);
    bk_write(0, 0x30, RX_ON);
}

/// The slot's receive tone heard, from REG_0C: CTCSS bit 10; a normal DCS code bit 14, an inverted one bit 15 (only
/// the channel's own polarity opens, as Ferrite's tone_heard). No tone: always.
fn tone_heard(rx_tone: u16, st: u16) -> bool {
    match rx_tone {
        0 => true,
        t if t & 0x8000 == 0 => st & 1 << 10 != 0,
        t if t & 0x4000 != 0 => st & 1 << 15 != 0,
        _ => st & 1 << 14 != 0,
    }
}

/// The DTMF detector's coefficients (REG_09, one per symbol).
const DTMF_COEFFS: [u8; 16] = [111, 107, 103, 98, 80, 71, 58, 44, 65, 55, 37, 23, 228, 203, 181, 159];

/// FM's and AM's own registers (fagci's SetModulation and SetAGC, as facts): AF out, REG_31's AM bit, the AF and
/// noise gate settings, and the AGC (REG_13/14/49: automatic; AM's faster).
const FM_REGS: [(u8, u16); 13] = [
    (0x48, FM_GAIN),
    (0x47, 0x6142), (0x31, 0x0000), (0x42, 0x6B5A), (0x2A, 0x7400), (0x2B, FM_AF), (0x2F, 0x9890),
    (0x28, 0x0600), (0x2C, 0x6662), (0x4A, 0x542E), (0x13, 0x03DF), (0x14, 0x0210), (0x49, 0x2AB2),
];
const AM_REGS: [(u8, u16); 13] = [
    (0x48, AM_GAIN),
    (0x47, 0x6742), (0x31, 0x0001), (0x42, 0x6F5C), (0x2A, 0x7434), (0x2B, AM_AF), (0x2F, 0x9990),
    (0x28, 0x0B40), (0x2C, 0x1822), (0x4A, 0x547F), (0x13, 0x03DF), (0x14, 0x0000), (0x49, 0x1032),
];

// ---- The SI4732 (v0.25): broadcast FM and AM below 30 MHz, through Ferrite's si4732 driver ----
//
// RT-880 facts (fagci's rt880-fw, as facts): I2C on PC0 (SCL) and PC1 (SDA), address 0x11 (SEN low); reset PB9, held
// low while it is off; its own crystal; analog audio into the speaker amp (PF8), the level set on the chip (the
// knob after it). Bit-banged here, about 100 kHz, open-drain with the pull-ups on.

const SI_SCL: Pin = Pin(PC, 0);
const SI_SDA: Pin = Pin(PC, 1);
const SI_RST: Pin = Pin(PB, 9);
/// PB9 is also what stock and nicFW drive high while the RT-880G's GPS is on (docs/GPS.md): high while either wants it so. An
/// SI4732 that is off with the line held high has been powered down by command.
const PB9_SI: u32 = 1;
pub(crate) const PB9_GPS: u32 = 2;
static PB9: AtomicU32 = AtomicU32::new(0);

pub(crate) fn pb9(who: u32, on: bool) {
    let v = PB9.load(Relaxed) & !who | if on { who } else { 0 };
    PB9.store(v, Relaxed);
    SI_RST.set(v != 0);
}

fn si_bus_init() {
    for p in [SI_SCL, SI_SDA] {
        let (b, n) = (p.base(), p.1 as u32);
        p.set(true);
        modify(b + 0x0C, 3 << (2 * n), 1 << (2 * n)); // pull-up
        modify(b + 0x04, 0, 1 << n); // open-drain
        modify(b, 3 << (2 * n), 1 << (2 * n)); // output
    }
    SI_RST.output(false);
}

struct SiBus;

/// The bus's half period, us: 5, and 3 while the SSB patch goes in (Ferrite's PATCH_HALF_US; the pull-ups are slow).
static SI_HALF: AtomicU32 = AtomicU32::new(5);

impl SiBus {
    fn half() {
        wait_cycles(cycles_ns(1_000) * SI_HALF.load(Relaxed));
    }

    /// SCL released, waiting while the chip stretches it.
    fn scl_high() {
        SI_SCL.set(true);
        let mut n = 0u32;
        while !SI_SCL.high() && n < 20_000 {
            n += 1;
        }
    }

    fn start() {
        SI_SDA.set(true);
        Self::scl_high();
        Self::half();
        SI_SDA.set(false);
        Self::half();
        SI_SCL.set(false);
        Self::half();
    }

    fn stop() {
        SI_SDA.set(false);
        Self::half();
        Self::scl_high();
        Self::half();
        SI_SDA.set(true);
        Self::half();
    }

    /// A byte out; true when acknowledged.
    fn put(b: u8) -> bool {
        for i in (0..8).rev() {
            SI_SDA.set(b >> i & 1 != 0);
            Self::half();
            Self::scl_high();
            Self::half();
            SI_SCL.set(false);
        }
        SI_SDA.set(true);
        Self::half();
        Self::scl_high();
        Self::half();
        let ack = !SI_SDA.high();
        SI_SCL.set(false);
        Self::half();
        ack
    }

    /// A byte in, acknowledged when more follow.
    fn get(ack: bool) -> u8 {
        SI_SDA.set(true);
        let mut v = 0u8;
        for _ in 0..8 {
            Self::half();
            Self::scl_high();
            Self::half();
            v = v << 1 | SI_SDA.high() as u8;
            SI_SCL.set(false);
        }
        SI_SDA.set(!ack);
        Self::half();
        Self::scl_high();
        Self::half();
        SI_SCL.set(false);
        SI_SDA.set(true);
        Self::half();
        v
    }
}

impl uradio_bus::I2c for SiBus {
    fn write(&mut self, addr: u8, data: &[u8]) -> Result<(), uradio_bus::Nack> {
        Self::start();
        let ok = Self::put(addr << 1) && data.iter().all(|&b| Self::put(b));
        Self::stop();
        if ok {
            Ok(())
        } else {
            Err(uradio_bus::Nack)
        }
    }

    fn read(&mut self, addr: u8, buf: &mut [u8]) -> Result<(), uradio_bus::Nack> {
        Self::start();
        if !Self::put(addr << 1 | 1) {
            Self::stop();
            return Err(uradio_bus::Nack);
        }
        let n = buf.len();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = Self::get(i + 1 < n);
        }
        Self::stop();
        Ok(())
    }
}

struct Wait;

impl uradio_bus::Delay for Wait {
    fn delay_us(&mut self, us: u32) {
        wait_cycles(cycles_ns(1000) * us);
    }
}

/// The SI4732's mode for a slot it receives: FM broadcast (WFM, 64-108 MHz), or AM, NAM, USB, LSB and CW below 30 MHz.
fn si_mode(sl: &rt880_app::Slot) -> Option<si4732::Mode> {
    rt880_app::model::si_receives(sl.f, sl.mode).then_some(match sl.mode {
        6 => si4732::Mode::Fm,
        m if rt880_app::hf::is_ssb(m) => si4732::Mode::Ssb,
        _ => si4732::Mode::Am,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SiState {
    Off,
    /// POWER_UP sent; ready within about 110 ms.
    Booting { since: u32 },
    /// Up for SSB: its patch going in, a piece a pass.
    Loading { since: u32 },
    /// Up; the crystal given 500 ms before tuning.
    Warming { since: u32 },
    On,
}

/// What the SI4732 is doing, for the DEBUG message's status: state (0 off, 1 booting, 2 its crystal, 3 on, 4 tuning, 5
/// seeking, 6 the SSB patch going in), last error, error count, part number.
static SI_DIAG: AtomicU32 = AtomicU32::new(0);
/// The receiver's state for the DEBUG message (v0.27): Watch's state and slot (bits 0-1, 4-5), BK-A open (8), the
/// SI muted (9) and playing (10), the active slot (12-13), BK-A tuned (16).
static RX_DIAG: AtomicU32 = AtomicU32::new(0);

struct Si {
    chip: si4732::Si4732<SiBus>,
    state: SiState,
    mode: Option<si4732::Mode>,
    /// The frequency (10 Hz) tuned or being tuned.
    tuned: Option<u32>,
    tuning: bool,
    /// Its settings below 30 MHz (the app's hf.rs).
    hf: rt880_app::hf::Hf,
    /// The SSB patch at the bus's usual speed: a load at the faster one failed.
    slow: bool,
    retry_at: u32,
    errors: u8,
    last_err: u8,
    part: u8,
    rssi: i16,
    snr: u8,
    stereo: bool,
    last_rsq: u32,
    /// Quieted (while BK-A plays a watched slot).
    muted: bool,
    /// RDS (v0.29, FM): the station, and the last poll.
    station: rt880_app::fm::Station,
    last_rds: u32,
    /// BCR-25: its seek, and the one the UI asks for.
    seek: rt880_app::fm::Seek,
    ask: Option<rt880_app::fm::Ask>,
    /// BCR-32: the broadcast's AGC, or its fixed gain.
    gain: rt880_app::fm::Gain,
}

impl Si {
    fn new() -> Self {
        Si {
            chip: si4732::Si4732::new(SiBus, si4732::ADDR),
            state: SiState::Off,
            mode: None,
            tuned: None,
            tuning: false,
            hf: rt880_app::hf::Hf::NEW,
            slow: false,
            retry_at: 0,
            errors: 0,
            last_err: 0,
            part: 0,
            rssi: -127,
            snr: 0,
            stereo: false,
            last_rsq: 0,
            muted: false,
            station: rt880_app::fm::Station::NEW,
            last_rds: 0,
            seek: rt880_app::fm::Seek::NEW,
            ask: None,
            gain: rt880_app::fm::Gain::NEW,
        }
    }

    /// Quiet or not (only once it is on; a power-up starts at full volume): its volume 0 or 63, as fagci's
    /// firmware quiets it on this radio (v0.27; the hard mute didn't interrupt the broadcast).
    fn set_mute(&mut self, m: bool) {
        if self.state == SiState::On && !self.seek.running() && self.muted != m && self.chip.volume(if m { 0 } else { 63 }, &mut Wait).is_ok() {
            self.muted = m;
        }
    }

    fn diag(&self) {
        let st = match self.state {
            SiState::Off => 0,
            SiState::Booting { .. } => 1,
            SiState::Warming { .. } => 2,
            SiState::On if self.seek.running() => 5,
            SiState::On => 3 + self.tuning as u32,
            SiState::Loading { .. } => 6,
        };
        SI_DIAG.store(st | (self.last_err as u32) << 8 | (self.errors as u32) << 16 | (self.part as u32) << 24, Relaxed);
    }

    /// Off: powered down and held in reset, unless the GPS wants that line high. A chip that didn't take the command has its reset pulsed
    /// then: it would play on, on the slots' own speaker.
    fn off(&mut self) {
        if self.state == SiState::Off || self.chip.power_down(&mut Wait).is_err() {
            SI_RST.set(false);
            delay_ms(1);
        }
        pb9(PB9_SI, false);
        (self.state, self.mode, self.tuned, self.tuning, self.rssi, self.snr, self.stereo, self.muted) = (SiState::Off, None, None, false, -127, 0, false, false);
        (self.station, self.hf) = (rt880_app::fm::Station::NEW, rt880_app::hf::Hf::NEW);
        self.seek.off();
        self.gain.off();
        self.diag();
    }

    /// An error: off, and another try in 2 s.
    fn fail(&mut self, now: u32, e: si4732::Error) {
        use si4732::Error as E;
        self.errors = self.errors.wrapping_add(1);
        self.last_err = match e {
            E::Nack => 1,
            E::Timeout => 2,
            E::Rejected => 3,
            E::OutOfBand => 4,
            E::WrongMode => 5,
        };
        self.off();
        self.retry_at = now.wrapping_add(2000);
        self.diag();
    }

    /// A piece of the SSB patch (about 5 ms), on the faster bus unless that failed before. The chip says at the end
    /// whether it has the patch: no is another try at the usual speed, and then it is used, the error count saying so.
    fn load(&mut self) -> Result<bool, si4732::Error> {
        SI_HALF.store(if self.slow { 5 } else { 3 }, Relaxed);
        let r = self.hf.load(&mut self.chip, |a, b| SpiFlash.read(a, b), &mut Wait);
        SI_HALF.store(5, Relaxed);
        match r {
            Ok(Some(false)) if self.slow => {
                self.errors = self.errors.wrapping_add(1);
                self.last_err = 6;
                Ok(true)
            }
            Ok(Some(true)) => Ok(true),
            Ok(None) => Ok(false),
            Ok(Some(false)) | Err(_) => {
                self.slow = true;
                Err(r.err().unwrap_or(si4732::Error::Rejected))
            }
        }
    }

    fn settle(&mut self, mode: si4732::Mode) -> Result<u8, si4732::Error> {
        let rev = self.chip.revision(&mut Wait)?;
        if mode == si4732::Mode::Fm {
            self.chip.set_property(si4732::prop::FM_DEEMPHASIS, 1, &mut Wait)?; // 50 us (Europe; the Americas have 75)
            self.chip.rds_on(&mut Wait)?;
        }
        self.chip.volume(63, &mut Wait)?;
        Ok(rev.part)
    }

    /// One step towards receiving (mode, f, the slot's mode id) (None: off), or in a seek asked for there. Nothing here waits
    /// long: power-up, the crystal, tuning and a seek are polled.
    fn run(&mut self, now: u32, want: Option<(si4732::Mode, u32, u8)>) {
        let Some((mode, f, id)) = want else {
            if self.state != SiState::Off {
                self.off();
            }
            return;
        };
        if self.mode.is_some() && self.mode != Some(mode) {
            self.off();
        }
        match self.state {
            SiState::Off => {
                if (now.wrapping_sub(self.retry_at) as i32) >= 0 {
                    // (its reset is pulsed whatever the GPS wants of the line: as it always was)
                    SI_RST.set(false);
                    delay_ms(1);
                    pb9(PB9_SI, true);
                    delay_ms(10);
                    match self.chip.power_up_start(mode) {
                        Ok(()) => {
                            self.mode = Some(mode);
                            self.state = SiState::Booting { since: now };
                        }
                        Err(e) => self.fail(now, e),
                    }
                }
            }
            SiState::Booting { since } => match self.chip.ready() {
                Ok(true) if mode == si4732::Mode::Ssb => self.state = SiState::Loading { since: now },
                Ok(true) => self.state = SiState::Warming { since: now },
                Ok(false) if now.wrapping_sub(since) < 300 => {}
                Ok(false) => self.fail(now, si4732::Error::Timeout),
                Err(e) => self.fail(now, e),
            },
            SiState::Loading { since } => match self.load() {
                Ok(true) => self.state = SiState::Warming { since },
                Ok(false) => {}
                Err(e) => self.fail(now, e),
            },
            SiState::Warming { since } => {
                if now.wrapping_sub(since) >= 500 {
                    match self.settle(mode) {
                        Ok(part) => {
                            self.part = part;
                            self.state = SiState::On;
                        }
                        Err(e) => self.fail(now, e),
                    }
                }
            }
            SiState::On => {
                if self.tuning {
                    match self.chip.tune_poll(&mut Wait) {
                        Ok(Some(t)) => {
                            self.tuning = false;
                            self.rssi = t.rssi as i16 - 107; // dBuV to dBm (50 ohms)
                            self.snr = t.snr;
                            if let Err(e) = self.hf.landed(&mut self.chip, &mut Wait) {
                                self.fail(now, e);
                            }
                        }
                        Ok(None) => {}
                        Err(e) => self.fail(now, e),
                    }
                } else if !self.seek.running() && (self.tuned != Some(f) || mode != si4732::Mode::Fm && self.hf.stale(id)) {
                    let r = match mode {
                        si4732::Mode::Fm => self.chip.tune_start((f / 1000) as u16, si4732::Sideband::Usb, &mut Wait).map(|()| true),
                        _ => self.hf.go(&mut self.chip, f, id, &mut Wait),
                    };
                    match r {
                        Ok(tuning) => {
                            self.tuning = tuning;
                            self.tuned = Some(f);
                            (self.station, self.stereo) = (rt880_app::fm::Station::NEW, false);
                        }
                        Err(e) => self.fail(now, e),
                    }
                } else if mode != si4732::Mode::Ssb && (self.ask.is_some() || self.seek.running()) {
                    use rt880_app::fm::At;
                    match self.seek.step(&mut self.chip, now, self.ask, &mut Wait) {
                        Ok(At::Begun) => (self.muted, self.station, self.stereo) = (true, rt880_app::fm::Station::NEW, false),
                        // the UI takes the station over before the next pass
                        Ok(At::Landed(t)) => (self.tuned, self.rssi, self.snr) = (Some(t.freq as u32 * if mode == si4732::Mode::Fm { 1000 } else { 100 }), t.rssi as i16 - 107, t.snr),
                        Ok(At::Lost) => self.tuned = None,
                        Ok(_) => {}
                        Err(e) => self.fail(now, e),
                    }
                } else if now.wrapping_sub(self.last_rsq) >= 500 {
                    self.last_rsq = now;
                    if mode == si4732::Mode::Fm {
                        self.gain.step(&mut self.chip, &mut Wait);
                    }
                    match self.chip.rsq(&mut Wait) {
                        Ok(q) => {
                            self.rssi = q.rssi as i16 - 107;
                            (self.snr, self.stereo) = (q.snr, q.stereo);
                        }
                        Err(e) => self.fail(now, e),
                    }
                } else if mode == si4732::Mode::Fm && now.wrapping_sub(self.last_rds) >= 40 {
                    // RDS: up to 4 groups a poll (about 11 a second come); a read that fails only skips RDS
                    self.last_rds = now;
                    for _ in 0..4 {
                        match self.chip.rds_read(&mut Wait) {
                            Ok(Some(g)) => self.station.group(&g),
                            _ => break,
                        }
                    }
                }
            }
        }
        self.diag();
    }

    fn playing(&self) -> bool {
        self.state == SiState::On && !self.tuning && !self.seek.running()
    }
}

/// Watch (v0.22): the one receiver shared by the slots, as nicFW's dual watch. On the active slot, quiet this long,
/// before a look at another watched slot; a look's settle; a carrier there, its tone given this long; a watched slot
/// held this long after it closes (a reply isn't missed).
use rt880_app::packet::{APRS_DWELL_MS, SCAN_FAST_SQ, SCAN_LISTEN_MS, WATCH_LISTEN_MS};
/// The channel heard clear this long before one of ours.
const APRS_CLEAR_MS: u32 = 300;
const WATCH_DWELL_MS: u32 = 300;
const WATCH_SETTLE_MS: u32 = 40;
/// A toned slot with a carrier is given this long for its tone.
const WATCH_TONE_MS: u32 = 1000;
const WATCH_HANG_MS: u32 = 2000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    /// On the active slot.
    Home,
    /// A look at watched slot `s` since `since`.
    Look { s: usize, since: u32 },
    /// Receiving watched slot `s`, last open at `last`.
    Hold { s: usize, last: u32 },
}

/// What the UI asks of the receiver (v0.31): the watched slots (none while paused or scanning), the slots held open
/// (SIDE1's monitor), muted (received, never heard) and off (not received).
#[derive(Clone, Copy, PartialEq)]
struct Ctl {
    /// The receiver's home is slot C, APRS mode's or Pager mode's, and the active one is among those looked at (`App::aprs_home`).
    aprs: bool,
    /// APRS-22: the active slot is on a channel with the APRS mark, and its packets are decoded (`App::aprs_mark`).
    mark: bool,
    /// Who has the decoder slot (`App::decoder`): CW hears whatever FM slot is open.
    dec: Kind,
    watch: u8,
    monitor: u8,
    mute: u8,
    off: u8,
    /// v0.39, TONE-6: tail elimination on receive (an untoned slot's 55 Hz tail mutes).
    tail_rx: bool,
    /// 0 8 8 8: the receive high-pass out where it may be.
    bass: bool,
    /// v0.42, tone search: the active slot's sub-tone detectors in scan (its squelch the carrier's alone).
    tone_scan: bool,
    /// v0.51: Battery Save's level, the last key's time, and a scan on.
    save: u8,
    input: u32,
    scan: bool,
    /// v0.60: the zone watch (the UI says what each look is at: `App::zone_next`).
    zones: bool,
    /// 0 4 3: the digits heard count (`App::dtmf_wanted`).
    dtmf: bool,
}

struct Rx {
    /// v0.51, Battery Save: when BK-A sleeps, whether it is down now, what the last pass was asked (a change is
    /// activity), and a carrier on a toned slot whose tone hasn't had its time.
    naps: rt880_app::naps::Naps,
    down: bool,
    seen: Option<([rt880_app::Slot; rt880_app::SLOTS], usize, Ctl)>,
    tone_wait: bool,
    nap_at: u32,
    /// The antenna connector set on the relay (PF0: false A1 VHF/UHF, true A2 HF/800 MHz) and when (v0.29).
    ant: bool,
    ant_at: u32,
    /// The SI4732 (v0.25): FM broadcast and AM below 30 MHz, on the active slot.
    si: Si,
    /// DTMF heard on each slot (Ferrite's dtmfrx: a gap starts a new string, it clears after the carrier).
    dtmf: [ferrite_core::dtmfrx::Track; rt880_app::SLOTS],
    /// The same digits as whole strings, for the event log.
    digits: rt880_app::events::Digits,
    /// A tone reported twice counts once; when the chip was last looked at.
    once: rt880_app::once::Once,
    looked_at: u32,
    /// The (frequency in 10 Hz, Ferrite's mode id) BK-A was last asked for, received or not.
    want: Option<(u32, u8)>,
    /// The squelch level and receive tone set on BK-A (None: to be set); its open delay the short one (a scan).
    sq: Option<u8>,
    fast: bool,
    tone: Option<u16>,
    /// REG_2B as set for FM and NFM.
    af: u16,
    /// What the decoder's slot needs instead.
    own_af: Option<u16>,
    /// REG_48 at PAGES_GAIN.
    low: bool,
    /// REG_4D and REG_4E as the chip started (their open and close delays are kept).
    r4d: u16,
    r4e: u16,
    /// v0.58: the squelch's own look at the noise (a strong signal on another channel opens the chip's).
    gate: rt880_app::gate::Gate,
    /// Whether BK-A is receiving what it was asked for.
    tuned: bool,
    open: bool,
    /// Heard: open and not muted (BK-A's AF DAC and the speaker).
    play: bool,
    /// The APRS slot's audio on the line for its packets, whatever its squelch says, the speaker's amp off; off again while
    /// a key beep has the amp on; and until when the receiver stays there, whatever else is watched.
    tap: bool,
    hush: bool,
    stay: Option<u32>,
    /// When one of ours may go on a clear channel.
    turn: rt880_app::packet::Turn,
    /// The scan's verdict on the active slot (v0.31): its squelch once BK-A has listened long enough (None before).
    verdict: Option<bool>,
    last_rssi: u32,
    /// The signal last measured on each slot (v0.23: held between measurements, so Watch's looks elsewhere don't
    /// blank a slot's meter; a slot neither active nor watched shows none).
    rssi: [i16; rt880_app::SLOTS],
    /// When BK-A was last retuned (a look's settle counts from it).
    tuned_at: u32,
    /// v0.37, transmitting: since when, stopped by the hard limit (until PTT is let go), the antenna before it, and
    /// since when the PTT line has read released.
    txing: bool,
    tx_at: u32,
    tx_cut: bool,
    /// v0.39: the key-up's TX tone and deviation word (the end tone's tail and the keyed tones put them back); the
    /// receive tail detector as set.
    tx_tone: u16,
    tx_dev: u16,
    tail_set: bool,
    /// The hard limit for this key-up (A2's first tests: 10 s).
    tx_limit: u32,
    /// v0.42, tone search: Ferrite's search, and when the detectors were last read.
    search: ferrite_core::tonesearch::Search,
    search_at: u32,
    detect: rt880_app::Detect,
    /// v0.41, the band scope's sweep: running, what it sweeps (centre, step, bars, mode), the next bar, and the band
    /// filter set.
    sweeping: bool,
    sweep_cfg: (u32, u32, u8, u8),
    sweep_i: usize,
    sweep_filter: u16,
    tx_ant: bool,
    ptt_up_at: Option<u32>,
    /// The key beep (v0.35): when its tone plays (the amp woken for it), and the amp held on until.
    beep_at: Option<(u32, u8)>,
    amp_hold: u32,
    /// PTT was let go during talk permit: the key-up ends without a release's own sounds. And the digits sent are heard.
    cut: bool,
    side: bool,
    /// The frequency counter (v0.34): running, its band, the signal it is on (0: none) and when that was last looked
    /// at; the way there from the chip's rough reading (v0.78).
    counting: bool,
    cnt_band: u8,
    cnt_on: u32,
    cnt_at: u32,
    cnt_seek: Option<rt880_app::counter::Seek>,
    /// Watch: where the receiver is, the active slot it was last told, its last open on the active slot, and the
    /// last slot looked at (the looks go round).
    look: Look,
    /// v0.60, the zone watch: what the look or hold is at (the slot as it would be on the channel), that the UI has
    /// moved the slot there, and that the next look is wanted (with whether this one found a carrier).
    probe: rt880_app::Slot,
    landed: bool,
    more: Option<bool>,
    zones: bool,
    active: usize,
    quiet_since: u32,
    looked: usize,
}

impl Rx {
    fn new() -> Self {
        Rx {
            naps: rt880_app::naps::Naps::new(),
            down: false,
            seen: None,
            tone_wait: false,
            nap_at: 0,
            ant: false,
            ant_at: 0,
            si: Si::new(),
            dtmf: [ferrite_core::dtmfrx::Track::NEW; rt880_app::SLOTS],
            digits: rt880_app::events::Digits::new(),
            once: rt880_app::once::Once::NEW,
            looked_at: 0,
            want: None,
            sq: None,
            fast: false,
            tone: None,
            af: FM_AF,
            own_af: None,
            low: false,
            r4d: 0xA000,
            r4e: 0x4A00,
            gate: rt880_app::gate::Gate::NEW,
            tuned: false,
            open: false,
            play: false,
            tap: false,
            hush: false,
            stay: None,
            turn: rt880_app::packet::Turn::new(),
            verdict: None,
            last_rssi: 0,
            rssi: [-127; rt880_app::SLOTS],
            tuned_at: 0,
            txing: false,
            tx_at: 0,
            tx_cut: false,
            tx_tone: 0,
            tx_dev: 0,
            tail_set: false,
            tx_limit: TX_LIMIT_MS,
            search: ferrite_core::tonesearch::Search::new(),
            search_at: 0,
            detect: rt880_app::Detect::NEW,
            sweeping: false,
            sweep_cfg: (0, 0, 0, 0),
            sweep_i: 0,
            sweep_filter: 0,
            tx_ant: false,
            ptt_up_at: None,
            beep_at: None,
            amp_hold: 0,
            cut: false,
            side: false,
            counting: false,
            cnt_band: 0,
            cnt_on: 0,
            cnt_at: 0,
            cnt_seek: None,
            look: Look::Home,
            probe: rt880_app::Slot { f: 0, mode: 0, sq: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 0, chan: None, local: false, marks: 0 },
            landed: false,
            more: None,
            zones: false,
            active: 0,
            quiet_since: 0,
            looked: 0,
        }
    }

    /// BK-B to sleep (no receive input on this board), BK-A set up, the speaker off.
    fn init(&mut self) {
        AF_MUTE.output(false);
        si_bus_init();
        bk_idle(0);
        bk_idle(1);
        for (w, r) in CHIP_SEEN.iter().zip(rt880_app::bkchip::SEEN.chunks_exact(2)) {
            w.store(bk_read(0, r[0]) as u32 | (bk_read(0, r[1]) as u32) << 16, Relaxed);
        }
        let s = self.chips_start();
        for (w, s) in CHIPS.iter().zip(s) {
            w.store(s.before as u32 | (s.tries as u32) << 8, Relaxed);
        }
    }

    /// v0.91: both chips reset, whatever is in them, and read back (bkchip.rs); then BK-B to sleep, BK-A set up.
    fn chips_start(&mut self) -> [rt880_app::bkchip::Start; 2] {
        CHIPS_OK.store(false, Relaxed);
        let s = [0, 1].map(|c| rt880_app::bkchip::start(&mut Bk(c)));
        bk_write(1, 0x30, 0x0000);
        bk_write(1, 0x37, 0x1D00);
        self.bk_a_init();
        CHIPS_OK.store(s.iter().all(|s| s.ok), Relaxed);
        s
    }

    /// Before each key-up: BK-A still as a reset leaves it, where this firmware doesn't write. If it isn't, or wasn't at the
    /// start, both are started again; false when that doesn't help: then nothing is keyed.
    fn chips_ready(&mut self) -> bool {
        if !CHIPS_OK.load(Relaxed) || rt880_app::bkchip::wrong(&mut Bk(0)) != 0 {
            CHIPS[2].fetch_add(1, Relaxed);
            self.chips_start();
            (self.want, self.sq, self.tone) = (None, None, None);
        }
        CHIPS_OK.load(Relaxed)
    }

    /// BK-A set up for receive (after its reset, and after a transmission).
    fn bk_a_init(&mut self) {
        self.down = false; // BK_RX_INIT's REG_37 wakes it
        for (r, v) in BK_RX_INIT {
            bk_write(0, r, v);
        }
        let r73 = bk_read(0, 0x73);
        bk_write(0, 0x73, r73 & !(1 << 4)); // AFC on
        // DTMF decode (v0.19): the detector's coefficients, REG_21, REG_24 (threshold 24, up to 14 symbols, DTMF),
        // its interrupt (REG_3F bit 11); values: fagci's rt880-fw, as facts
        for (i, c) in DTMF_COEFFS.iter().enumerate() {
            bk_write(0, 0x09, (i as u16) << 12 | *c as u16);
        }
        bk_write(0, 0x21, 0x06D8);
        bk_write(0, 0x24, 0x8C7E);
        bk_write(0, 0x3F, 1 << 11);
        self.r4d = bk_read(0, 0x4D);
        self.r4e = rt880_app::gate::own_delay(bk_read(0, 0x4E), self.r4e);
    }

    fn squelch(&mut self, level: u8) {
        squelch_set(level, self.r4d, if self.fast { rt880_app::gate::SCAN_OPEN_DELAY } else { self.r4e });
        self.sq = Some(level);
    }

    /// The receive sub-tone detector for the slot's tone (REG_51's transmit enable, bit 15, stays off: the guard).
    fn subtone(&mut self, t: u16, tail: bool) {
        match t {
            // TONE-6 (Ferrite's chip::subtone): no tone to lose, so the CTCSS detector listens for the 55 Hz tail
            // instead (REG_07 0x21CD, CTC2 mode)
            0 if tail => {
                bk_write(0, 0x51, 1 << 12 | 74);
                bk_write(0, 0x07, 0x2000 | 25391 / 55);
                bk_write(0, 0x52, 0x0292);
            }
            0 => {
                bk_write(0, 0x51, 0);
            }
            t if t & 0x8000 != 0 => {
                // DCS: CDCSS mode, 23 bits, auto bandwidths, gain 51; the code's normal codeword (both polarities
                // are reported, REG_0C 14 and 15); the bit rate as a CTC1 word (134.4 Hz)
                let w = dcs_codeword(t & 0x1FF);
                bk_write(0, 0x51, 0x0333);
                bk_write(0, 0x07, 0x0AD7);
                bk_write(0, 0x08, (w & 0xFFF) as u16);
                bk_write(0, 0x08, 0x8000 | (w >> 12 & 0xFFF) as u16);
            }
            t => {
                // CTCSS: CTCSS mode, gain 74 and the detection threshold 0x0292 (Ferrite's ctcss_rx; v0.18: the
                // threshold left at its start-up value let a strong untoned signal open a 233.6 Hz channel)
                bk_write(0, 0x51, 1 << 12 | 74);
                bk_write(0, 0x07, ctc_word(t));
                bk_write(0, 0x52, 0x0292);
            }
        }
        (self.tone, self.tail_set) = (Some(t), tail);
    }

    /// BK-A's sound: its AF DAC, the receive LED and the state. The speaker amp is decided once a pass
    /// (`speaker`, v0.27: switching it at every retune cut the broadcast in and out: the amp takes some 25 ms).
    fn audio(&mut self, open: bool, play: bool) {
        self.sound(open, play, false);
    }

    fn sound(&mut self, open: bool, play: bool, tap: bool) {
        let open = open && self.tuned;
        let play = play && open;
        self.tap = tap;
        TAP.store(tap, Relaxed);
        if self.tuned {
            bk_write(0, 0x30, if play || tap && !self.hush { RX_ON | AF_DAC } else { RX_ON });
        }
        (self.open, self.play) = (open, play);
    }

    /// MENU 0 7 8: everything the firmware can turn off, off, until a key (not PTT) or a byte on the cable, then a start as
    /// from power on: the supply has a switch of its own, and nothing is known to cut it from here. Not run while keyed, and
    /// nothing here transmits.
    fn switch_off(&mut self) -> ! {
        say(&[b"G off"]);
        self.audio(false, false);
        AF_MUTE.set(false);
        self.si.off();
        gps::off(); // (the main loop, which does it otherwise, doesn't come round again)
        bk_sleep();
        lamps(0);
        bl_set(0);
        let heard = RX_HEAD.load(Relaxed);
        RX_TAIL.store(heard, Relaxed);
        // a key down now is not a press; one is when two scans have it
        let (mut was, mut last) = (!0, 0);
        loop {
            beat();
            idle();
            let k = scan() & !(1 << 16);
            if k & last & !was != 0 || RX_HEAD.load(Relaxed) != heard {
                break;
            }
            (was, last) = (was & (k | last), k);
        }
        // (a key held at a start is ignored, but PTT held is the bootloader's)
        let mut up = 0;
        while up < 5 {
            delay_ms(10);
            up = if scan() == 0 { up + 1 } else { 0 };
        }
        system_reset()
    }

    /// The speaker amp: on while BK-A plays or the broadcast does (unmuted), or for a key beep.
    fn speaker(&mut self, now: u32) {
        let beeping = self.beep_at.is_some() || (self.amp_hold.wrapping_sub(now) as i32) > 0;
        let play = self.play && !(XB_TX_ENABLED && xb::HUSH.load(Relaxed));
        AF_MUTE.set(play || self.si.playing() && !self.si.muted || beeping);
        if self.hush && !beeping {
            self.hush = false;
            self.sound(self.open, self.play, self.tap);
        }
        let look = match self.look {
            Look::Home => 0,
            Look::Look { s, .. } => 1 | (s as u32) << 4,
            Look::Hold { s, .. } => 2 | (s as u32) << 4,
        };
        RX_DIAG.store(
            look | (self.open as u32) << 8 | (self.si.muted as u32) << 9 | (self.si.playing() as u32) << 10 | (self.active as u32) << 12 | (self.tuned as u32) << 16,
            Relaxed,
        );
    }

    /// BK-A to (f, mode): FM (20 kHz filter), NFM (12), AM (10) and NAM (6) inside BK-A's range (18-660, 840-1300
    /// MHz); anything else leaves it idle and the speaker off (FM broadcast and HF: the SI4732, to come).
    fn tune(&mut self, f: u32, mode: u8) {
        self.wake();
        self.audio(false, false);
        if !bk_receives(f, mode) {
            bk_write(0, 0x30, 0x0000);
            self.tuned = false;
            return;
        }
        bk_tune(f, mode);
        self.tuned = true;
    }

    /// BK-A set for a slot: a retune when its frequency or mode differ, its squelch level and receive tone.
    fn set(&mut self, sl: &rt880_app::Slot, now: u32, c: &Ctl, tone_scan: bool, scan: bool) {
        let tail = c.tail_rx;
        let w = (sl.f, sl.mode);
        if self.want != Some(w) {
            self.want = Some(w);
            self.tune(w.0, w.1);
            self.tuned_at = now;
            self.gate.retuned();
            self.sq = None;
            self.tone = None;
            self.af = if matches!(sl.mode, 2 | 7) { AM_AF } else { FM_AF }; // the set-up's
            self.low = false;
        }
        if !self.tuned {
            return;
        }
        // SND-15: live, with no retune, and only when it is another
        let af = self.own_af.or_else(|| rx_af(sl, tail || tone_scan, c.bass)).unwrap_or(AM_AF);
        if af != self.af {
            bk_write(0, 0x2B, af);
            self.af = af;
        }
        let low = self.own_af == Some(FLAT_AF);
        if low != self.low {
            bk_write(0, 0x48, if low { PAGES_GAIN } else { FM_GAIN });
            self.low = low;
        }
        // v0.52: a scan listens with the chip's squelch opening sooner, from a level noise doesn't open like that; once
        // it has opened, as always
        let fast = scan && sl.sq >= SCAN_FAST_SQ && !self.open;
        if self.sq != Some(sl.sq) || self.fast != fast {
            self.fast = fast;
            self.squelch(sl.sq);
        }
        // v0.42, tone search: the detectors in scan, marked as a tone no slot has
        if tone_scan {
            if self.tone != Some(TONE_SCAN) {
                for (r, v) in self.detect.regs() {
                    bk_write(0, r, v);
                }
                self.tone = Some(TONE_SCAN);
                self.tuned_at = now;
            }
        } else if self.tone != Some(sl.rx_tone) || (sl.rx_tone == 0 && self.tail_set != tail) {
            self.subtone(sl.rx_tone, tail);
            self.tuned_at = now; // v0.31: the tone detector starts again (a scan's channels with other tones)
        }
    }

    /// The next watched slot after the last one looked at, other than the active one, that BK-A can receive.
    fn next_watched(&self, slots: &[rt880_app::Slot; rt880_app::SLOTS], watch: u8, home: usize) -> Option<usize> {
        let n = rt880_app::SLOTS;
        (1..=n).map(|k| (self.looked + k) % n).find(|&s| s != home && watch & 1 << s != 0 && bk_receives(slots[s].f, slots[s].mode))
    }

    /// One pass. The SI4732 follows the active slot when it is a broadcast one (off otherwise). BK-A: Home on the
    /// active slot when it is a BK one; Look and Hold on a watched one. With the active slot on the SI, BK-A has no
    /// home: it still looks at the watched slots after the dwell, and one that opens mutes the broadcast while it
    /// plays (v0.26). The slot's squelch and tone to the speaker, DTMF, the signal every 100 ms, then where next.
    /// Returns the slot heard.
    fn poll(&mut self, now: u32, slots: &[rt880_app::Slot; rt880_app::SLOTS], active: usize, c: Ctl) -> usize {
        let was = Some((*slots, active, c));
        let changed = self.seen != was;
        self.seen = was;
        let i = rt880_app::naps::Seen {
            level: c.save,
            changed,
            open: self.open,
            // the broadcast's looks at the watched slots go on as they are
            // somebody listens at the other end of the cable (Console, or a recorder): no call is heard late or missed
            busy: LISTENERS.load(Relaxed) & 1 != 0 || c.aprs || c.mark || c.scan || c.zones || c.tone_scan || c.monitor & 1 << active != 0 || si_mode(&slots[active]).is_some() || !bk_receives(slots[active].f, slots[active].mode),
            looking: !matches!(self.look, Look::Home),
            listened: now.wrapping_sub(self.tuned_at) >= WATCH_LISTEN_MS && !self.tone_wait,
            others: (0..rt880_app::SLOTS).filter(|&k| k != active && c.watch & 1 << k != 0 && bk_receives(slots[k].f, slots[k].mode)).count() as u8,
        };
        let dt = now.wrapping_sub(self.nap_at);
        self.nap_at = now;
        if self.down { &NAP_ASLEEP } else { &NAP_AWAKE }.fetch_add(dt, Relaxed);
        match self.naps.step(now, i) {
            ferrite_core::rxsleep::Action::Sleep => {
                if self.open {
                    self.audio(false, false);
                }
                bk_sleep();
                self.down = true;
            }
            ferrite_core::rxsleep::Action::Wake => {
                self.wake();
                self.sweeping = false; // the strip's: it left nothing set, so this pass tunes home again
                (self.tuned_at, self.quiet_since) = (now, now);
                NAP_WAKES.fetch_add(1, Relaxed);
            }
            ferrite_core::rxsleep::Action::None => {}
        }
        let s = if self.naps.asleep() {
            self.verdict = None;
            for t in self.dtmf.iter_mut() {
                t.tick(now, false);
            }
            active
        } else {
            self.pass(now, slots, active, c)
        };
        self.speaker(now);
        s
    }

    /// BK-A out of its sleep, for whatever needs it (its registers are kept).
    fn wake(&mut self) {
        if self.down {
            self.down = false;
            if self.tuned {
                bk_wake();
            } else {
                bk_write(0, 0x37, 0x1F0F);
            }
        }
    }

    fn pass(&mut self, now: u32, slots: &[rt880_app::Slot; rt880_app::SLOTS], active: usize, c: Ctl) -> usize {
        // APRS mode: home is its slot, and the active one is watched with the rest
        let (home, watch) = if c.aprs { (rt880_app::APRS_SLOT, (c.watch | 1 << active) & !c.off & !(1 << rt880_app::APRS_SLOT)) } else { (active, c.watch) };
        self.verdict = None;
        if active != self.active || c.zones != self.zones {
            (self.active, self.zones) = (active, c.zones);
            (self.look, self.more) = (Look::Home, None);
            self.quiet_since = now;
        }
        // a look or hold on a slot no longer watched (the watch paused, a scan, the slot turned off) ends
        if let Look::Look { s, .. } | Look::Hold { s, .. } = self.look {
            let gone = if c.zones {
                // SIDE1's monitor is the active slot's own; a slot muted, turned off or moved by hand while held
                let held = matches!(self.look, Look::Hold { .. });
                // (heard on its own frequency, the slot stays on its own channel)
                let there = slots[s].chan == self.probe.chan || slots[s].f == self.probe.f;
                self.landed |= held && there;
                c.monitor & 1 << active != 0 || (c.mute | c.off) & 1 << s != 0 || held && self.landed && !there
            } else {
                watch & 1 << s == 0
            };
            if gone {
                self.look = Look::Home;
                self.quiet_since = now;
            }
        }
        let home_off = c.off & 1 << active != 0;
        // a slot neither active nor watched (nor receivable), or off, shows no signal
        for k in 0..rt880_app::SLOTS {
            let watched = (k == home && (c.aprs || !home_off)) || watch & 1 << k != 0;
            if !watched || !(bk_receives(slots[k].f, slots[k].mode) || si_mode(&slots[k]).is_some()) {
                self.rssi[k] = -127;
            }
        }
        // the SI4732 on the active slot (not when it is off), or off
        let si_home = if home_off { None } else { si_mode(&slots[active]) };
        match si_home {
            Some(m) => self.si.run(now, Some((m, slots[active].f, slots[active].mode))),
            None => {
                if self.si.state != SiState::Off {
                    self.si.run(now, None);
                }
            }
        }
        if si_home.is_some() {
            self.rssi[active] = if self.si.playing() { self.si.rssi } else { -127 };
        }
        // v0.60: a look of the zone watch is at the slot as it would be on the channel
        let (s, sl) = match self.look {
            Look::Home => (home, slots[home]),
            Look::Look { s, .. } | Look::Hold { s, .. } if c.zones && slots[s].chan != self.probe.chan => (s, self.probe),
            Look::Look { s, .. } | Look::Hold { s, .. } => (s, slots[s]),
        };
        if matches!(self.look, Look::Home) && !c.aprs && (si_home.is_some() || home_off || !bk_receives(slots[active].f, slots[active].mode)) {
            // home on the broadcast (or on an off slot, or where neither receiver goes, 660 to 840 MHz: nothing; v0.87,
            // Watch stopped there): BK-A's speaker off, the SI's on (unless the slot is muted); after the dwell, a look at
            // a watched slot
            if self.open {
                self.audio(false, false);
            }
            self.si_audio(c.mute & 1 << active != 0);
            self.verdict = Some(false);
            if c.zones {
                self.more = Some(false);
            } else if now.wrapping_sub(self.quiet_since) >= WATCH_DWELL_MS {
                if let Some(k) = self.next_watched(slots, watch, home) {
                    self.looked = k;
                    self.look = Look::Look { s: k, since: now };
                }
                self.quiet_since = now;
            }
            return active;
        }
        // what the decoder needs, while its audio is what is heard
        self.own_af = match c.dec {
            Kind::Pages if c.aprs && s == home => Some(FLAT_AF),
            Kind::Acars => Some(ACARS_AF),
            _ => None,
        };
        self.set(&sl, now, &c, c.tone_scan && s == active, c.scan || c.zones || c.aprs && s != home);
        if !self.tuned {
            if c.zones {
                self.more = Some(false);
            } else if s != home {
                self.look = Look::Home;
            } else {
                self.verdict = Some(false); // nothing BK-A can hear there
            }
            return s;
        }
        let st = bk_read(0, 0x0C);
        #[cfg(feature = "diag")]
        let st = if (HIDE_UNTIL.load(Relaxed).wrapping_sub(now) as i32) > 0 {
            st & !2 // DEBUG 1E: no carrier, as far as the receive loop knows
        } else {
            st
        };
        // v0.58: bit 1 as the noise bears it out (a signal on another channel, near, opens the chip's squelch)
        let limit = (sl.sq > 0 && matches!(sl.mode, 0 | 1)).then(|| (squelch_regs(sl.sq).1 >> 8) as u8);
        let since = now.wrapping_sub(self.tuned_at);
        // v0.104: a scan's step or the zone watch's look with nothing on it, left before the squelch's time is up
        let empty = (c.scan || c.zones) && self.gate.empty(now, since, st, limit, || (bk_read(0, 0x65) & 0x7F) as u8);
        let st = self.gate.step(now, st, limit, || (bk_read(0, 0x65) & 0x7F) as u8);
        // nothing read during a retune's settle (it would be the last frequency's)
        let settling = since < WATCH_SETTLE_MS;
        // (nor, in the zone watch, another channel's signal on the slot's meter; the level is right by the time it is empty)
        if (!settling || empty) && now.wrapping_sub(self.last_rssi) >= 100 && (sl.f == slots[s].f || matches!(self.look, Look::Hold { .. })) {
            self.last_rssi = now;
            self.rssi[s] = ((bk_read(0, 0x67) & 0x1FF) / 2) as i16 - 160;
        }
        let look_settling = matches!(self.look, Look::Look { .. }) && settling;
        // v0.42, tone search: every 100 ms the scan detectors' reading through Ferrite's search (TSRCH-3, TSRCH-3.1):
        // CTCSS averaged then snapped, DCS matched in any rotation, two agreeing reads with the carrier
        if c.tone_scan && s == active && !settling && now.wrapping_sub(self.search_at) >= 100 {
            self.search_at = now;
            let carrier = st >> 1 & 1 != 0;
            let c68 = bk_read(0, 0x68);
            let dhz = (c68 & 0x8000 == 0).then(|| ((c68 as u32 & 0x1FFF) * 4843 / 10000) as u16);
            let hi = bk_read(0, 0x69);
            let dcs = (hi & 0x8000 == 0).then(|| (hi as u32 & 0xFFF) << 12 | (bk_read(0, 0x6A) as u32 & 0xFFF));
            let avg = self.search.average(carrier, dhz);
            let word = heard_tone(avg, dcs);
            self.search.step(carrier, word);
            if self.detect.step(now, carrier, self.search.found != 0) {
                self.tone = None;
            }
        }
        // TONE-6: on an untoned slot with tail elimination, the 55 Hz tail (the CTCSS detector's bit 10) mutes
        let tail = sl.rx_tone == 0 && self.tail_set && st & 1 << 10 != 0;
        let sq = !look_settling && st >> 1 & 1 != 0 && tone_heard(sl.rx_tone, st) && !tail;
        // SQL-9: SIDE1's monitor holds the active slot's squelch open (and the receiver home)
        self.tone_wait = st >> 1 & 1 != 0 && sl.rx_tone != 0 && since < WATCH_TONE_MS;
        let mon = s == active && matches!(self.look, Look::Home) && c.monitor & 1 << s != 0;
        let open = sq || mon;
        // HOME-15: a muted slot is received (state, meter, LED) but never heard, and never holds the receiver
        let muted = c.mute & 1 << s != 0;
        let hold = open && !muted;
        // the scan's verdict on the active slot (v0.31): a signal once past the settle (before it the squelch is the
        // last frequency's); none once BK-A has listened WATCH_LISTEN_MS (a carrier on a toned slot: its tone's time)
        if s == active && matches!(self.look, Look::Home) {
            let carrier = st >> 1 & 1 != 0;
            self.verdict = if !settling && sq {
                Some(true)
            } else if (empty || since >= if self.fast { SCAN_LISTEN_MS } else { WATCH_LISTEN_MS }) && !(carrier && sl.rx_tone != 0 && since < WATCH_TONE_MS) {
                Some(false)
            } else {
                None
            };
        }
        // an interrupt waiting (REG_0C bit 0): REG_02 cleared, then read; bit 11 a DTMF symbol, its code in REG_0B
        let before = core::mem::replace(&mut self.looked_at, now);
        if st & 1 != 0 {
            bk_write(0, 0x02, 0);
            if bk_read(0, 0x02) & 1 << 11 != 0 {
                let code = (bk_read(0, 0x0B) >> 8 & 0xF) as u8;
                // with a carrier, and not the last frequency's: the BK4819 finds digits in noise too, and in pages
                if c.dtmf && !settling && st >> 1 & 1 != 0 && !(c.dec == Kind::Pages && s == home) && self.once.counts(code, sl.f, before, now) {
                    self.dtmf[s].digit(code, now);
                    self.digits.digit(s, code, sl.f, now); // the event log's
                }
            }
        }
        for (k, t) in self.dtmf.iter_mut().enumerate() {
            t.tick(now, open && k == s);
        }
        let packets = (c.aprs || c.mark) && s == home;
        let tap = packets || c.dec == Kind::Acars || c.dec == Kind::Cw && open && !matches!(sl.mode, 2 | 7);
        if open != self.open || (open && !muted) != self.play || tap != self.tap {
            self.sound(open, !muted, tap);
        }
        // APRS-21: nothing else is looked at while packet tones are on the channel, nor right after one of ours; nor while there
        // is a signal on the pagers' (a look would cut a page in two), which their squelch takes for noise: static reads 75 to 80
        // in REG_65, a page 44 to 51
        if packets && (PACKET_TONES.load(Relaxed) || c.dec == Kind::Pages && (sq || !settling && bk_read(0, 0x65) & 0x7F < 62) || self.stay.is_some_and(|u| (u.wrapping_sub(now) as i32) > 0)) {
            self.quiet_since = now;
        } else {
            self.stay = None;
        }
        if si_home.is_some() {
            // the broadcast muted while a watched slot plays (or while it is muted itself)
            self.si_audio(self.play || c.mute & 1 << active != 0);
        }
        // v0.60, the zone watch: from one look straight to the next (each as long as a scan's step), the active slot's
        // own channel in its turn like the rest; a signal held as Watch holds one
        if c.zones {
            let listen = if self.fast { SCAN_LISTEN_MS } else { WATCH_LISTEN_MS };
            let since = now.wrapping_sub(self.tuned_at);
            self.look = match self.look {
                Look::Home if mon => Look::Home,
                Look::Home if hold && !settling => {
                    (self.probe, self.landed) = (sl, true);
                    Look::Hold { s, last: now }
                }
                Look::Look { .. } | Look::Hold { .. } if hold => Look::Hold { s, last: now },
                Look::Hold { last, .. } if now.wrapping_sub(last) < WATCH_HANG_MS => Look::Hold { s, last },
                at => {
                    if (empty || since >= listen) && !self.tone_wait {
                        self.more = Some(st >> 1 & 1 != 0);
                    }
                    at
                }
            };
            return s;
        }
        self.look = match self.look {
            Look::Home if hold => {
                self.quiet_since = now;
                Look::Home
            }
            Look::Home if self.naps.may_look(now.wrapping_sub(self.quiet_since), if c.aprs { APRS_DWELL_MS } else { WATCH_DWELL_MS }) => {
                self.naps.looked();
                match self.next_watched(slots, watch, home) {
                    Some(k) => {
                        self.looked = k;
                        NAP_LOOKS.fetch_add(1, Relaxed);
                        Look::Look { s: k, since: now }
                    }
                    None => Look::Home,
                }
            }
            Look::Home => Look::Home,
            Look::Look { s, .. } if hold => Look::Hold { s, last: now },
            Look::Look { s, since } if settling => Look::Look { s, since },
            // listening a while after the retune: the chip's squelch takes time to open
            Look::Look { s, since } if now.wrapping_sub(self.tuned_at) < if self.fast { SCAN_LISTEN_MS } else { WATCH_LISTEN_MS } => Look::Look { s, since },
            // a carrier on a toned slot: its tone given time to be heard (from the retune)
            Look::Look { s, since } if st >> 1 & 1 != 0 && sl.rx_tone != 0 && now.wrapping_sub(self.tuned_at) < WATCH_TONE_MS => {
                Look::Look { s, since }
            }
            Look::Look { .. } => {
                self.quiet_since = now;
                Look::Home
            }
            Look::Hold { s, .. } if hold => Look::Hold { s, last: now },
            Look::Hold { s, last } if now.wrapping_sub(last) < WATCH_HANG_MS => Look::Hold { s, last },
            Look::Hold { .. } => {
                self.quiet_since = now;
                Look::Home
            }
        };
        s
    }

    /// A sound (`sounds`): at once with the amp on (its sound playing), else the amp woken now and the sound after
    /// BEEP_LEAD_MS (`beep_due`). One at a time, any other before a key's. None while keyed.
    fn beep(&mut self, now: u32, s: u8) {
        if self.txing || self.beep_at.is_some_and(|b| b.1 != rt880_app::sounds::KEY || s == b.1) {
            return;
        }
        let on = self.play || self.si.playing() && !self.si.muted;
        let lead = if on { 0 } else { BEEP_LEAD_MS };
        if self.tap && !self.play {
            self.hush = true;
            self.sound(self.open, false, true);
        }
        self.beep_at = Some((now.wrapping_add(lead), s));
        AF_MUTE.set(true);
    }

    /// The sound itself, once the amp has had its time.
    fn beep_due(&mut self, app: &App) {
        if let Some((_, s)) = self.beep_at.filter(|b| (now().wrapping_sub(b.0) as i32) >= 0) {
            play(app, s, false);
            self.beep_at = None;
            self.amp_hold = now().wrapping_add(BEEP_TAIL_MS);
        }
    }

    /// TONE-21, talk permit: just keyed by PTT with the microphone off (`tx_on`, `TxExtras::permit`): the sequence on the
    /// speaker, the amp off again and Ferrite's 30 ms of quiet, then the microphone. PTT let go meanwhile leaves it off, and
    /// the release's own sounds aren't sent: the pass that sees it goes straight to off.
    fn permit(&mut self, app: &App) {
        if !self.txing || by_cable() || !app.permit() {
            return;
        }
        // (the chip's own sound output shut: only the tone line may be heard)
        bk_write(0, 0x47, 0x6040);
        AF_MUTE.set(true);
        delay_ms(BEEP_LEAD_MS);
        if !play(app, rt880_app::sounds::PERMIT, true) {
            // (one look with its line up may be the contact bouncing: let go is 20 ms of it, as for the keys)
            let t0 = now();
            while ptt_up() && now().wrapping_sub(t0) < 20 {
                delay_ms(1);
            }
            self.cut = ptt_up() || !TX_ARMED.load(Relaxed);
        }
        AF_MUTE.set(false);
        if !self.cut {
            delay_ms(ferrite_core::permit::GUARD_MS as u32);
            bk_write(0, 0x47, 0x6140);
            bk_write(0, 0x30, 0xC1FE);
        }
    }

    /// v0.34, the frequency counter (Ferrite's Counter screen; the BK4819's facts from fagci's rt880-fw): BK-A's
    /// frequency-scan mode (REG_32: bit 0 on, its threshold 0x244 in bits 13-1, 200 ms) finds the strongest carrier
    /// in reach of the band filter; REG_0D bit 15 clear: done, the frequency in REG_0D 10-0 and REG_0E (10 Hz).
    /// v0.78: that reading is megahertz low unless the radio keyed is right beside this one, so it is only where
    /// [`rt880_app::counter::Seek`] starts from, in the band's window (not FM broadcast), 3 ms a hop, in bursts of about
    /// 40 ms between the screen's drawings as the scope's sweep. What it finds with a carrier there is a hit, returned
    /// as (frequency, dBm), and looked at again four times a second until it goes. The speaker stays off.
    fn count(&mut self, now: u32, band: u8) -> Option<(u32, i16)> {
        use rt880_app::counter::{Seek, Step};
        self.wake();
        const MIDDLE: [u32; 3] = [14_600_000, 44_600_000, 86_800_000];
        const WINDOW: [(u32, u32); 3] = [(3_000_000, 24_000_000), (24_000_000, 80_000_000), (80_000_000, 130_000_000)];
        let band = band.min(2);
        self.verdict = None;
        if !self.counting || self.cnt_band != band {
            if self.si.state != SiState::Off {
                self.si.run(now, None);
            }
            self.audio(false, false);
            self.look = Look::Home;
            // as Ferrite's (TSRCH-10): on the band's middle, FM
            bk_tune(MIDDLE[band as usize], 0);
            bk_write(0, 0x32, 0x0245);
            (self.counting, self.cnt_band, self.cnt_on, self.cnt_seek) = (true, band, 0, None);
            // normal receive sets everything again afterwards
            (self.want, self.sq, self.tone) = (None, None, None);
            self.rssi = [-127; rt880_app::SLOTS];
            return None;
        }
        // on a signal: still there?
        if self.cnt_on != 0 {
            if now.wrapping_sub(self.cnt_at) < 250 {
                return None;
            }
            self.cnt_at = now;
            let hit = carrier(self.cnt_on).map(|dbm| (self.cnt_on, dbm));
            if hit.is_none() {
                self.cnt_on = 0;
                bk_write(0, 0x32, 0x0245);
            }
            return hit;
        }
        let Some(mut seek) = self.cnt_seek.take() else {
            let hi = bk_read(0, 0x0D);
            if hi & 0x8000 == 0 {
                let f = (hi as u32 & 0x7FF) << 16 | bk_read(0, 0x0E) as u32;
                bk_write(0, 0x32, 0x0244);
                self.cnt_seek = Some(Seek::new(f, WINDOW[band as usize]));
            }
            return None;
        };
        let t0 = crate::now();
        let mut first = true;
        while first || crate::now().wrapping_sub(t0) < 40 {
            let step = seek.step(&mut |f, narrow| {
                let us = if first || narrow { 5_000 } else { 3_000 };
                first = false;
                bk_level(f, narrow, us)
            });
            match step {
                Step::Go => {}
                Step::Found(f) => match carrier(f) {
                    Some(dbm) => {
                        (self.cnt_on, self.cnt_at) = (f, crate::now());
                        return Some((f, dbm));
                    }
                    None => seek.none_there(f),
                },
                Step::End => {
                    bk_write(0, 0x32, 0x0245);
                    return None;
                }
            }
        }
        self.cnt_seek = Some(seek);
        None
    }

    /// Out of the counter: its scan off, receive as before.
    fn count_off(&mut self) {
        bk_write(0, 0x32, 0x0244);
        self.counting = false;
        (self.want, self.sq, self.tone) = (None, None, None);
    }

    /// A slot keyed by BK-A as stock does it (fagci's Radio_TxStart, as facts), within the radio side's own limits
    /// whatever the UI allowed (v0.38): 32-660 MHz (the VHF and UHF PAs; the HF gates and 800 MHz not yet), FM and
    /// NFM, the slot's power from the calibration, its TX sub-tone. The guard armed only for this sequence's values.
    /// `by_ptt`: PTT holds it, so its release ends it (the dialler's: false). `x`: the microphone's gain and the audio filters.
    #[cfg(feature = "transmit")]
    fn tx_on(&mut self, sl: &rt880_app::Slot, now: u32, confirmed: bool, by_ptt: bool, x: rt880_app::model::TxExtras) -> Result<rt880_app::model::TxCal, &'static str> {
        if self.txing || XB_TX_ENABLED && xb::SENDS.load(Relaxed) {
            return Err("already transmitting");
        }
        if !known_radio() {
            return Err("an untried bootloader");
        }
        KEYED_REGS.iter().for_each(|r| r.store(0, Relaxed)); // a key-up refused leaves nothing to read back
        if !whole::whole() {
            return Err("the firmware isn't whole");
        }
        if self.tx_cut {
            return Err("let PTT go first");
        }
        let f = sl.tx_f();
        // v0.40: the VHF and UHF PAs (32-660 MHz) always; A2's paths (HF through the HF gate, 800 MHz through the UHF
        // PA) only with TX_A2_ENABLED, and while TX_A2_FIRST, Low for at most 10 s
        let a2 = rt880_app::model::tx_a2(f);
        if !(3_200_000..=66_000_000).contains(&f) && !(a2 && (1_800_000..=130_000_000).contains(&f)) {
            return Err("not a transmit range");
        }
        if a2 && !rt880_app::model::TX_A2_ENABLED {
            return Err("A2 transmit is disabled");
        }
        let first = a2 && rt880_app::model::TX_A2_FIRST;
        // TX-35: an emergency frequency only with a person's second PTT (the UI's prompt)
        if ferrite_core::txplan::emergency(f) && !confirmed {
            return Err("emergency frequency: PTT twice");
        }
        if !matches!(sl.mode, 0 | 1) {
            return Err("FM and NFM only");
        }
        let narrow = sl.mode == 1;
        let cal = tx_cal(f, if first { 0 } else { sl.power.min(2) }, narrow).ok_or("not calibrated here")?;
        if !matches!(cal.route, 1 | 3 | 4 | 5) || cal.a2 != a2 {
            return Err("no transmit path here");
        }
        if !self.chips_ready() {
            return Err("radio chip fault");
        }
        // receive off
        self.wake();
        if self.counting {
            self.count_off();
        }
        self.audio(false, false);
        (self.beep_at, self.amp_hold, self.cut, self.side) = (None, now, false, x.sidetone);
        AF_MUTE.set(false);
        lamps((x.led as u8) << 1);
        TX_HF.set(false);
        TX_29.set(false);
        // the antenna the path needs: A1 for the VHF and UHF PAs, A2 for HF and 800 MHz; the relay at most every
        // 300 ms
        self.tx_ant = self.ant;
        if self.ant != cal.a2 {
            let since = now.wrapping_sub(self.ant_at);
            if since < 300 {
                delay_ms(300 - since);
            }
            ANT.set(cal.a2);
            (self.ant, self.ant_at) = (cal.a2, crate::now());
            delay_ms(5);
        }
        TX_CODE_MAX.store(cal.code as u32, Relaxed);
        self.tx_limit = if first { TX_A2_FIRST_LIMIT_MS } else { TX_LIMIT_MS };
        tx_clock(by_ptt, if by_ptt { self.tx_limit + 2000 } else { DIAL_LIMIT_MS });
        TX_ARMED.store(true, Relaxed);
        let mut ok = true;
        let mut w = |r: u8, v: u16| ok &= bk_write(0, r, v);
        w(0x33, 0x0000);
        w(0x36, 0x007F);
        w(0x30, 0x0000);
        w(0x47, 0x6040);
        w(0x43, if narrow { 0x4048 } else { 0x3028 });
        w(0x47, 0x6140);
        w(0x38, f as u16);
        w(0x39, (f >> 16) as u16);
        ok &= tx_subtone(0, sl.tone, x.sub);
        let mut w = |r: u8, v: u16| ok &= bk_write(0, r, v);
        w(0x71, 0x68DC);
        let r31 = bk_read(0, 0x31);
        w(0x31, r31 & 0xFFFD);
        w(0x74, cal.filter);
        w(0x44, 0x9009); // the TX audio's 300 Hz response at 0 dB (fagci's table, its default)
        w(0x45, 0x31A9);
        // SND-15: the filters (0 8 8 6 and 7); all in, as ever, nothing is written. `tx_off` sets the receiver's again
        if x.tx_af != 0 {
            w(0x2B, FM_AF | x.tx_af & TX_AF);
        }
        w(0x7D, MIC_7D | x.mic.min(31) as u16); // the mic's gain (0 8 3 1), fagci's 10 its default
        w(0x40, cal.dev);
        w(0x37, 0x1D0F);
        delay_ms(10);
        let mut w = |r: u8, v: u16| ok &= bk_write(0, r, v);
        w(0x52, 0x028F);
        w(0x30, 0x0200);
        // FM TX DSP and the mic ADC (or the tone generators alone, made silent: the microphone off while talk permit plays)
        if by_ptt && x.permit {
            w(0x70, 0x0000);
        }
        w(0x30, if by_cable() || by_ptt && x.permit { 0xC3FA } else { 0xC1FE });
        // the PA: VHF (route 3), UHF (4, and 800 MHz, 5); HF (1) through the HF gate instead (fagci's facts)
        #[cfg(feature = "tx-bench")]
        {
            // dry: the PA's path stays shut and its drive off; the chip's own output at its least, or its most if asked
            let (tone, loud) = rt880_app::bench::source();
            w(0x36, if loud && by_cable() { 0x007F } else { 0x0000 });
            if by_cable() {
                w(0x70, 0x0000);
                w(0x40, (cal.dev & 0xF000) | 0x043C);
                ok &= tone == 0 || bk_tone1(tone, 0x17);
            }
        }
        #[cfg(not(feature = "tx-bench"))]
        match cal.route {
            3 => w(0x33, 0x0008),
            4 | 5 => w(0x33, 0x0004),
            _ => TX_HF.set(true),
        }
        #[cfg(not(feature = "tx-bench"))]
        let mut w = |r: u8, v: u16| ok &= bk_write(0, r, v);
        #[cfg(not(feature = "tx-bench"))]
        w(0x36, (cal.code as u16) << 10 | 0x00FF); // its drive: the calibration's code for the power chosen
        self.txing = true;
        (self.tx_at, self.ptt_up_at) = (crate::now(), None);
        (self.tx_tone, self.tx_dev) = (sl.tone, cal.dev);
        if !ok {
            self.tx_off();
            return Err("a register write was refused");
        }
        for (r, (hi, lo)) in KEYED_REGS.iter().zip([(0x33, 0x36), (0x40, 0x43)]) {
            r.store((bk_read(0, hi) as u32) << 16 | bk_read(0, lo) as u32, Relaxed);
        }
        Ok(cal)
    }

    /// A receive-only build has no key-up.
    #[cfg(not(feature = "transmit"))]
    fn tx_on(&mut self, _: &rt880_app::Slot, _: u32, _: bool, _: bool, _: rt880_app::model::TxExtras) -> Result<rt880_app::model::TxCal, &'static str> {
        Err("a receive-only firmware")
    }

    /// v0.38, DTMF from the dialler: keyed as for voice (its TX sub-tone too), then the generators as the source
    /// (REG_30 0xC3FA, Ferrite's tone transmit value) at Ferrite's tone deviation (REG_40's low bits 0x43C), each
    /// symbol 100 ms on and 100 ms off after a 300 ms lead, then unkeyed. At most 16 symbols (3.8 s).
    fn send_dtmf(&mut self, sl: &rt880_app::Slot, digits: &[u8], now: u32, x: rt880_app::model::TxExtras) -> Result<(), &'static str> {
        let cal = self.tx_on(sl, now, false, false, x)?;
        let mut ok = bk_write(0, 0x40, (cal.dev & 0xF000) | 0x043C) && bk_write(0, 0x30, 0xC3FA);
        self.heard(true);
        // DTMF-3: Ferrite's first digit delay and speed (0 8 5 5, 0 8 5 3); v0.47: EXIT stops it
        let mut go = dial_wait((x.dtmf_delay_ms as u32).min(1000));
        let ms = (x.dtmf_ms as u32).clamp(50, 200);
        for &c in digits.iter().take(16) {
            if !(ok && go) {
                break;
            }
            if let Some((r, k)) = dtmf_pair(c) {
                ok &= bk_tones(r, k);
                go = dial_wait(ms);
                ok &= bk_tones(0, 0);
                go = go && dial_wait(ms);
            }
        }
        let cut = TX_CUT.swap(0, Relaxed) != 0;
        self.tx_off();
        match (cut, go, ok) {
            (true, ..) => Err("cut off: it took too long"),
            (_, false, _) => Err("stopped with EXIT"),
            (.., false) => Err("a register write was refused"),
            _ => Ok(()),
        }
    }

    /// v0.39, while keyed (DTMF-7, DTMF-11, TONE-13; Ferrite's chip::keyed_tone): a DTMF symbol, or 1 the 1750 Hz
    /// burst, from the generators at Ferrite's tone deviation, the microphone off (REG_30 straight to 0xC3FA, never
    /// through 0x0200 with the PA biased); 0 back to the microphone (0xC1FE) and the key-up's deviation. v0.79: the burst
    /// at stock's level for this radio (gain 0x40, the channel's own deviation): Ferrite's 0x17 is a third of it here.
    fn keyed(&mut self, sym: u8) {
        if !self.txing {
            return;
        }
        let on = match sym {
            0 => false,
            1 => bk_tone1(1750, 0x40),
            c => dtmf_pair(c).is_some_and(|(r, k)| bk_tones(r, k)),
        };
        if on {
            bk_write(0, 0x40, if sym == 1 { self.tx_dev } else { (self.tx_dev & 0xF000) | 0x043C });
            bk_write(0, 0x30, 0xC3FA);
        } else {
            bk_write(0, 0x70, 0x0000);
            bk_write(0, 0x40, self.tx_dev);
            bk_write(0, 0x30, 0xC1FE);
        }
        self.heard(on);
    }

    /// DTMF-9 (0 8 5 4, off by default: not tried on the radio yet): the digits sent on the speaker, the chip's sound output
    /// set to its tone generator (REG_47's AF route 3, Ferrite's for it) and the amp on. The microphone is off meanwhile.
    fn heard(&self, on: bool) {
        if self.side {
            bk_write(0, 0x47, if on { 0x6340 } else { 0x6140 });
            AF_MUTE.set(on);
        }
    }

    /// APRS: one frame of ours, if one is due (`App::packet_due` asks what PTT asks) and the channel is clear: heard for a
    /// while with no packet and its squelch shut, nobody at PTT, and the dice say now. The one transmission no hand holds: at Low, FM, on the APRS
    /// slot, its length known before it starts, and the transmitter's own clock set to 5 s for it.
    fn aprs(&mut self, app: &mut App, link: &mut Link, home: bool) {
        let t = now();
        if !home || self.open || PACKET_TONES.load(Relaxed) {
            self.turn.may(t, true, t);
        }
        let clear = home && self.tap && !self.open && matches!(self.look, Look::Home) && !PACKET_TONES.load(Relaxed);
        if !clear || self.txing || self.beep_at.is_some() || !ptt_up() || t.wrapping_sub(self.tuned_at) < APRS_CLEAR_MS || t.wrapping_sub(self.quiet_since) < APRS_CLEAR_MS {
            return;
        }
        #[cfg(feature = "tx-bench")]
        if t.wrapping_sub(PACKET_AT.load(Relaxed)) < 1500 {
            return; // the SDR that sent it turns round to listen
        }
        // APRS-10: and the dice, cast with the receiver's own noise and the core's clock (nothing here makes random numbers)
        if !self.turn.may(t, false, rd(CYCCNT) ^ (bk_read(0, 0x67) as u32) << 7 ^ (bk_read(0, 0x65) as u32) << 19) {
            return;
        }
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        let Some((n, way)) = link.packet_due(app, &mut f) else { return };
        let x = rt880_app::model::TxExtras { led: app.tx_extras().led, ..Default::default() };
        let r = self.tx_on(&app.slot(rt880_app::APRS_SLOT).air(), t, false, false, x).and_then(|cal| {
            TX_LEFT.store(5000 / TICK_MS, Relaxed);
            #[cfg(feature = "tx-bench")]
            bk_write(0, 0x36, 0x007F); // the chip's own output at its most: what the SDR hears of a dry one
            let whole = bk_write(0, 0x40, (cal.dev & 0xF000) | 0x043C) && bk_write(0, 0x30, 0xC3FA) && self.bell(&f[..n], way);
            let ms = now().wrapping_sub(self.tx_at);
            let cut = TX_CUT.swap(0, Relaxed) != 0;
            self.tx_off();
            if whole && !cut { Ok(ms) } else { Err("cut off") }
        });
        self.stay = Some(now().wrapping_add(1000));
        link.packet_sent(app, r);
    }

    /// A frame as Bell 202 from the tone generator (the chip has no audio input the MCU could play into): told the next
    /// bit's tone every 833 us. The level and this way of it: 49 of 49 read back (docs/APRS.md).
    fn bell(&mut self, frame: &[u8], (flags, gain): (u16, u16)) -> bool {
        let word = |hz: u32| ((hz as u64 * 1_032_444 + 50_000) / 100_000) as u16;
        let bit = hz() / 1200;
        let (mut at, mut mark, mut was) = (rd(CYCCNT), true, None);
        bk_write(0, 0x70, 0x8000 | gain << 8);
        for b in ferrite_core::audio::uafsk::hdlc::Framer::new(frame, flags, 3) {
            // NRZI: a 0 changes the tone
            mark ^= b == 0;
            while rd(CYCCNT).wrapping_sub(at) < bit {}
            at = at.wrapping_add(bit);
            if was != Some(mark) {
                bk_write(0, 0x71, word(if mark { 1200 } else { 2200 }));
                was = Some(mark);
            }
            beat(); // (the frame's length is the limit here, and the clock)
            if !TX_ARMED.load(Relaxed) {
                return false;
            }
        }
        while rd(CYCCNT).wrapping_sub(at) < bit {}
        bk_write(0, 0x70, 0x0000);
        true
    }

    /// Keyed over the cable for test packets (bench.rs): one, if it is due, as Bell 202 from the tone generators. The chip has
    /// no audio input the MCU could play into, so its generator is told the next bit's tone every 833 us.
    #[cfg(feature = "tx-bench")]
    fn packet(&mut self) {
        let t0 = now();
        let Some(way) = rt880_app::bench::packets(t0).filter(|_| self.txing && by_cable()) else { return };
        beat(); // a packet is about a second; the clock cuts at 1.5 s without this
        let word = |hz: u32| ((hz as u64 * 1_032_444 + 50_000) / 100_000) as u16;
        let gain = |mark| match (way.both, mark) {
            (_, true) => 0x8000 | way.low << 8,
            (false, _) => 0x8000 | way.high << 8,
            (true, _) => 0x0080 | way.high,
        };
        bk_write(0, 0x40, if way.own_dev { self.tx_dev } else { (self.tx_dev & 0xF000) | 0x043C });
        bk_write(0, 0x72, word(2200));
        let bit = hz() / 1200;
        let (mut at, mut was) = (rd(CYCCNT).wrapping_sub(bit), None);
        let wait = |at: &mut u32| {
            while rd(CYCCNT).wrapping_sub(*at) < bit {}
            *at = at.wrapping_add(bit);
        };
        rt880_app::bench::packet(|mark| {
            wait(&mut at);
            if was != Some(mark) {
                if was.is_none() || !way.both {
                    bk_write(0, 0x71, word(if mark || way.both { 1200 } else { 2200 }));
                }
                if was.is_none() || gain(mark) != gain(!mark) {
                    bk_write(0, 0x70, gain(mark));
                }
                was = Some(mark);
            }
            TX_ARMED.load(Relaxed)
        });
        wait(&mut at);
        bk_write(0, 0x70, 0x0000);
        beat();
        let t = now();
        rt880_app::bench::sent(t.wrapping_sub(t0), t);
    }

    /// v0.39, a PTT release's own sounds before the unkey (Ferrite's TONE-10, TONE-5): the end tone
    /// (`tonegen::END_TONES`: the generators at Ferrite's tone gain 0x17 and deviation, after its 200 ms lead), then
    /// tail elimination for 400 ms: the 55 Hz tail (REG_51 0x9000 | 74, REG_07 0x0471) with no sub-tone, else
    /// REG_52's phase shift (`tonegen::tail_kind`; on DCS the turn-off code). The stops that aren't a release (the
    /// time-out, the limits, PTT's line) go straight to `tx_off`.
    /// Between the two, VOX-12: the callsign `id` in CW (empty: none), as the end tone's steps, while `go` runs the rest
    /// of the radio; PTT, EXIT, the clock or `go` (a low battery) ends it, and the tail with it. True: it went out whole.
    fn tx_end(&mut self, x: rt880_app::model::TxExtras, id: &[u8], mut go: impl FnMut() -> bool) -> bool {
        use ferrite_core::tonegen::{cw_ms, Cw, CW_HZ, CW_WPM, END_TONES, TONE_LEAD_MS};
        // PTT is up from here on: the clock gives the end tone and tail 3 s, whatever PTT does. Already cut: nothing left
        TX_BY_PTT.store(false, Relaxed);
        TX_LEFT.store(3000 / TICK_MS, Relaxed);
        if !self.txing || self.cut || !TX_ARMED.load(Relaxed) {
            return false;
        }
        // the bench's tone ends where a voice would
        #[cfg(feature = "tx-bench")]
        bk_write(0, 0x70, 0x0000);
        // the generator in the microphone's place, silent while it settles
        let begin = || {
            bk_write(0, 0x70, 0x0000);
            bk_write(0, 0x40, (self.tx_dev & 0xF000) | 0x043C);
            bk_write(0, 0x30, 0xC3FA);
        };
        let steps = END_TONES.get(x.end_tone as usize).copied().unwrap_or(&[]);
        if !steps.is_empty() {
            begin();
            delay_ms(TONE_LEAD_MS as u32);
            for &(hz, ms) in steps {
                bk_tone1(hz as u32, 0x17);
                delay_ms(ms as u32);
            }
            bk_write(0, 0x70, 0x0000);
        }
        // the whole over inside this side's own limit, and the clock given the ID's own time more
        let ms = cw_ms(id, CW_WPM) + TONE_LEAD_MS as u32;
        let whole = !id.is_empty() && now().wrapping_sub(self.tx_at) + ms + 1000 <= self.tx_limit;
        if whole {
            TX_LEFT.store((ms + 1000) / TICK_MS, Relaxed);
            begin();
            // (each step against the start, so what `go` takes doesn't add up)
            let (t0, mut at, mut up) = (now(), 0, now());
            for (on, ms) in core::iter::once((false, TONE_LEAD_MS)).chain(Cw::new(id, CW_WPM)) {
                if on {
                    bk_tone1(CW_HZ as u32, 0x17);
                } else {
                    bk_write(0, 0x70, 0x0000);
                }
                at += ms as u32;
                while now().wrapping_sub(t0) < at {
                    // PTT or EXIT down for 20 ms
                    if scan() & (1 << 15 | 1 << 16) == 0 {
                        up = now();
                    }
                    if now().wrapping_sub(up) >= 20 || !TX_ARMED.load(Relaxed) || !go() {
                        return false;
                    }
                    delay_ms(1);
                }
            }
            bk_write(0, 0x70, 0x0000);
            bk_write(0, 0x40, self.tx_dev);
        }
        if x.tail_tx {
            match ferrite_core::tonegen::tail_kind(self.tx_tone, x.tail_phase) {
                ferrite_core::tonegen::TailKind::Tone55 => {
                    bk_write(0, 0x51, 0x9000 | 74);
                    bk_write(0, 0x07, 0x0471);
                }
                ferrite_core::tonegen::TailKind::Shift(p) => {
                    let low = bk_read(0, 0x52) & 0x1FFF;
                    bk_write(0, 0x52, low | 0x8000 | (p as u16 & 3) << 13);
                }
            }
            delay_ms(ferrite_core::tonegen::TAIL_MS as u32);
        }
        whole
    }

    /// The transmitter off and receive back: disarmed first, so each write is one the guard always lets through.
    fn tx_off(&mut self) {
        TX_ARMED.store(false, Relaxed);
        TX_CODE_MAX.store(0, Relaxed);
        TX_HF.set(false);
        TX_29.set(false);
        // BK-A only when this keyed it (tx_on sets `txing` before anything can fail): a stop with nothing keyed would
        // leave the receiver off (REG_30 0) with nothing to set it up again
        if !self.txing {
            return;
        }
        AF_MUTE.set(false);
        bk_write(0, 0x33, 0x0000);
        bk_write(0, 0x36, 0x007F);
        bk_write(0, 0x30, 0x0000);
        bk_write(0, 0x47, 0x6040);
        bk_write(0, 0x70, 0x0000); // the tone generators off (DTMF)
        bk_write(0, 0x51, 0x0000); // the transmitted sub-tone off
        LED_RED.set(false);
        self.txing = false;
        // the antenna back as it was
        if self.tx_ant != self.ant {
            let since = now().wrapping_sub(self.ant_at);
            if since < 300 {
                delay_ms(300 - since);
            }
            ANT.set(self.tx_ant);
            (self.ant, self.ant_at) = (self.tx_ant, now());
        }
        self.bk_a_init();
        (self.want, self.sq, self.tone) = (None, None, None);
    }

    /// v0.41, the band scope's sweep (Ferrite's SCOPE, after nicFW's): BK-A muted, set up for the listening mode
    /// once, then at each bar the frequency written and the VCO recalibrated by a REG_30 pulse (bit 15 low, then back:
    /// fagci's fast tune, the receiver kept on), the band filter where it changes, the dwell, then REG_67's RSSI as
    /// Ferrite's level (dBm + 160: half REG_67); 0 where BK-A can't receive. Bars in bursts of about 40 ms between the
    /// screen's drawings, the first of each after at least 5 ms: the display's SPI is heard around 437-441 MHz and
    /// spoils a reading straight after a frame (fagci's facts).
    ///
    /// `strip`: home's little one, in Battery Save's sleeps: a bar a pass, so that the wake is on time; on from where the
    /// last sleep left it; the slots' signals kept.
    fn sweep(&mut self, now: u32, q: &rt880_app::model::ScopeReq, out: &mut rt880_app::model::ScopeLive, strip: bool) {
        let cfg = (q.centre, q.step, q.n, q.mode);
        let n = (q.n as usize).clamp(1, rt880_app::model::SCOPE_BARS);
        let other = self.sweep_cfg != cfg;
        if !self.sweeping || other {
            if self.si.state != SiState::Off {
                self.si.run(now, None);
            }
            if self.counting {
                self.count_off();
            }
            self.look = Look::Home;
            self.tune(q.centre, q.mode);
            bk_write(0, 0x51, 0x0000);
            (self.want, self.sq, self.tone) = (None, None, None);
            if !strip || other {
                self.sweep_i = 0;
            }
            (self.sweeping, self.sweep_cfg, self.sweep_filter) = (true, cfg, 0);
            if out.centre != q.centre || out.n != q.n {
                out.bars = [0; rt880_app::model::SCOPE_BARS];
            }
            (out.centre, out.n, out.open) = (q.centre, q.n, false);
            if !strip {
                self.rssi = [-127; rt880_app::SLOTS];
            }
            return;
        }
        let t0 = crate::now();
        let dwell = q.dwell as u32 * 100;
        let mut first = true;
        while first || !strip && crate::now().wrapping_sub(t0) < 40 {
            let i = self.sweep_i;
            let off = (i as i64 - n as i64 / 2) * q.step as i64;
            let f = (q.centre as i64 + off).max(0) as u32;
            out.bars[i] = if bk_receives(f, q.mode) {
                let filter = if f < 3_000_000 {
                    0x01
                } else if f < 24_000_000 {
                    0x10
                } else if f < 80_000_000 {
                    0x20
                } else {
                    0x02
                };
                if filter != self.sweep_filter {
                    bk_write(0, 0x33, filter);
                    self.sweep_filter = filter;
                }
                bk_write(0, 0x38, f as u16);
                bk_write(0, 0x39, (f >> 16) as u16);
                bk_write(0, 0x30, RX_ON & !0x8000);
                bk_write(0, 0x30, RX_ON);
                wait_us(if first { dwell.max(5_000) } else { dwell });
                ((bk_read(0, 0x67) & 0x1FF) / 2).clamp(1, 255) as u8
            } else {
                0
            };
            first = false;
            self.sweep_i += 1;
            if self.sweep_i >= n {
                self.sweep_i = 0;
                out.sweeps = out.sweeps.wrapping_add(1);
                break;
            }
        }
    }

    /// Out of the scope's sweep: receive set up again on the next pass.
    fn sweep_off(&mut self) {
        if self.sweeping {
            self.sweeping = false;
            (self.want, self.sq, self.tone) = (None, None, None);
        }
    }

    /// The broadcast muted while BK-A plays a watched slot.
    fn si_audio(&mut self, bk_open: bool) {
        self.si.set_mute(bk_open);
    }
}

/// DEBUG 1E: every carrier hidden from the receive loop until then (ms), so a bench test can have a signal begin.
#[cfg(feature = "diag")]
static HIDE_UNTIL: AtomicU32 = AtomicU32::new(0);
/// Battery Save as it went (DEBUG 1D): ms asleep and awake, wakes, looks at watched slots.
static NAP_ASLEEP: AtomicU32 = AtomicU32::new(0);
static NAP_AWAKE: AtomicU32 = AtomicU32::new(0);
static NAP_WAKES: AtomicU32 = AtomicU32::new(0);
static NAP_LOOKS: AtomicU32 = AtomicU32::new(0);

/// The debug message's pause (v0.24): the receiver loop stops while the cable drives BK-A.
static RX_PAUSED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The last debug message (ms).
static DEBUG_AT: AtomicU32 = AtomicU32::new(0);
/// The last key-up's registers, read back from the chip once it was on (v0.80, DEBUG 22): REG_33 (the PA's switches) and
/// REG_36 (its drive), then REG_40 (the deviation) and REG_43 (the filters). 0: none, or the last was refused.
static KEYED_REGS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// DEBUG 20 and 21, for the main loop: a digit (bit 16 set, the slot, the code), or the log to empty; 0 nothing.
#[cfg(feature = "diag")]
static DEBUG_EVENT: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "diag")]
const CLEAR_EVENTS: u32 = u32::MAX;

/// The link's DEBUG (0x7E, this firmware's own): 01 on: the receiver loop paused (1) or running (0); 02 chip reg:
/// a BK4819 register read (u16 LE); 03 chip reg lo hi: a write, through the transmit guard (Refused when it
/// refuses).
#[cfg(not(feature = "diag"))]
fn debug(p: &[u8], out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    use ferrite_core::link::Status;
    match *p {
        [0x18] => debug_stack(out),
        [0x19] => debug_start(out),
        [0x1A, a0, a1, a2, a3, n0, n1, n2, n3] => debug_crc(u32::from_le_bytes([a0, a1, a2, a3]), u32::from_le_bytes([n0, n1, n2, n3]), out),
        [0x23] => debug_chips(out),
        [0x24] => debug_seen(out),
        _ => (Status::Refused, 0),
    }
}

/// 18: the stack (v0.44): the deepest it has reached since start, and its whole room (bytes)
fn debug_stack(out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    let (peak, room) = stack_peak();
    out[..4].copy_from_slice(&peak.to_le_bytes());
    out[4..8].copy_from_slice(&room.to_le_bytes());
    (ferrite_core::link::Status::Ok, 8)
}

/// 19 (v0.46): this start: START_WHY, PTT's pin (1 released), GPIO B's lock word, the keys ignored since power-on
fn debug_start(out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    out[..4].copy_from_slice(&START_WHY.load(Relaxed).to_le_bytes());
    out[4] = PTT.high() as u8;
    out[5..9].copy_from_slice(&rd(PTT.base() + 0x1C).to_le_bytes());
    out[9..13].copy_from_slice(&KEYS_IGNORED.load(Relaxed).to_le_bytes());
    (ferrite_core::link::Status::Ok, 13)
}

/// 23 (v0.91): how the chips started: `CHIPS` (u16 each), then whether they are right now
fn debug_chips(out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    for (o, w) in out.chunks_exact_mut(2).zip(&CHIPS) {
        o.copy_from_slice(&(w.load(Relaxed) as u16).to_le_bytes());
    }
    out[6] = CHIPS_OK.load(Relaxed) as u8;
    (ferrite_core::link::Status::Ok, 7)
}

/// 24 (v0.91): BK-A's `bkchip::SEEN` as the power-on left them (u16 each)
fn debug_seen(out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    for (o, w) in out.chunks_exact_mut(4).zip(&CHIP_SEEN) {
        o.copy_from_slice(&w.load(Relaxed).to_le_bytes());
    }
    (ferrite_core::link::Status::Ok, 32)
}

/// 1A addr len (v0.46): the CRC-32 of the MCU's own flash there: an install checked (tools/rt880_flash.py)
fn debug_crc(a: u32, n: u32, out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    if a % 4 != 0 || a < 0x0800_0000 || n > 0x4_0000 || a - 0x0800_0000 + n > 0x4_0000 {
        return (ferrite_core::link::Status::BadArg, 0);
    }
    out[..4].copy_from_slice(&flash_crc(a, n).to_le_bytes());
    (ferrite_core::link::Status::Ok, 4)
}

#[cfg(feature = "diag")]
fn debug(p: &[u8], out: &mut [u8]) -> (ferrite_core::link::Status, usize) {
    use ferrite_core::link::Status;
    DEBUG_AT.store(now(), Relaxed);
    match *p {
        // (10 to 12, 15 and 1C, measurements of v0.25 to v0.51, went in v0.88)
        // 13 (v0.25): the SI4732: its state, last error, error count, part number
        [0x13] => {
            out[..4].copy_from_slice(&SI_DIAG.load(Relaxed).to_le_bytes());
            (Status::Ok, 4)
        }
        // 14: the receiver's state (RX_DIAG)
        [0x14] => {
            out[..4].copy_from_slice(&RX_DIAG.load(Relaxed).to_le_bytes());
            (Status::Ok, 4)
        }
        [0x18] => debug_stack(out),
        [0x19] => debug_start(out),
        // 1B n (v0.47): the transmitter's own clock tried: the guard armed with nothing keyed (no transmit register is
        // written), then this waits up to 4 s for SysTick to disarm it: n 1 as PTT let go, 2 the main loop stopped, 3
        // the time limit (0.5 s here). Answers why it cut (0 it didn't) and after how many ms. Not while transmitting
        [0x1B, n @ 1..=3] if !TX_ARMED.load(Relaxed) => {
            tx_clock(n == 1, if n == 3 { 500 } else { 10_000 });
            let t0 = now();
            TX_ARMED.store(true, Relaxed);
            while TX_ARMED.load(Relaxed) && now().wrapping_sub(t0) < 4000 {
                if n != 2 {
                    beat();
                }
            }
            TX_ARMED.store(false, Relaxed);
            out[0] = TX_CUT.load(Relaxed) as u8;
            out[1..3].copy_from_slice(&(now().wrapping_sub(t0) as u16).to_le_bytes());
            (Status::Ok, 3)
        }
        // 20 s c (v0.57): a DTMF digit (code c) for slot s's event log as if heard; 21: the event log emptied. Each done
        // by the main loop's next pass
        #[cfg(feature = "diag")]
        [0x20, s, c] => {
            DEBUG_EVENT.store(1 << 16 | (s as u32) << 8 | c as u32, Relaxed);
            (Status::Ok, 0)
        }
        #[cfg(feature = "diag")]
        [0x21] => {
            DEBUG_EVENT.store(CLEAR_EVENTS, Relaxed);
            (Status::Ok, 0)
        }
        // 22 (v0.80): the last key-up as the chip had it: REG_36, REG_33, REG_43, REG_40 (u16 each)
        [0x22] => {
            for (o, r) in out.chunks_exact_mut(4).zip(&KEYED_REGS) {
                o.copy_from_slice(&r.load(Relaxed).to_le_bytes());
            }
            (Status::Ok, 8)
        }
        [0x23] => debug_chips(out),
        [0x24] => debug_seen(out),
        // 25 (v0.93): the last 96 samples of the speaker's line as the ADC read them (u16 each), 24,000 a second; zeros: nobody listens
        #[cfg(feature = "diag")]
        [0x25] => {
            let t = RAW_TAIL.load(Relaxed);
            for (k, o) in out.chunks_exact_mut(2).take(96).enumerate() {
                // SAFETY: a reader of its own; a sample the timer writes meanwhile is the newer one, whole
                let v = unsafe { (addr_of_mut!(RAW_BUF) as *const u16).add((t + RAW - 96 + k) % RAW).read_volatile() };
                o.copy_from_slice(&v.to_le_bytes());
            }
            (Status::Ok, 192)
        }
        // 1F k (v0.54): the firmware stopped on purpose, to see it start again (tools/rt880_crash.py): 1 a fault, 2 the
        // main loop standing still. Never while keyed
        #[cfg(feature = "diag")]
        [0x1F, k @ (1 | 2)] if !TX_ARMED.load(Relaxed) => {
            if k == 1 {
                // SAFETY: an undefined instruction: the hard fault's handler, which doesn't return
                unsafe { core::arch::asm!("udf #0") };
            }
            loop {
                uart_poll();
            }
        }
        // 1E s (v0.51): carriers hidden from the receive loop for s seconds (60 at the most; 0 seen again)
        #[cfg(feature = "diag")]
        [0x1E, s] => {
            HIDE_UNTIL.store(now().wrapping_add(s.min(60) as u32 * 1000), Relaxed);
            (Status::Ok, 0)
        }
        // 1D (v0.51): Battery Save since the start (ms asleep, ms awake, wakes, looks: u32 each), RX_DIAG, and the
        // screen's light now (its PWM, of 2500; 0 dark); v0.53: ms the core slept, the main loop's passes, the clock (ms)
        [0x1D] => {
            for (k, v) in [&NAP_ASLEEP, &NAP_AWAKE, &NAP_WAKES, &NAP_LOOKS, &RX_DIAG].iter().enumerate() {
                out[k * 4..][..4].copy_from_slice(&v.load(Relaxed).to_le_bytes());
            }
            for (k, v) in [rd(TMR14 + 0x34), IDLE_MS.load(Relaxed), LOOPS.load(Relaxed), now()].iter().enumerate() {
                out[20 + k * 4..][..4].copy_from_slice(&v.to_le_bytes());
            }
            (Status::Ok, 36)
        }
        [0x1A, a0, a1, a2, a3, n0, n1, n2, n3] => debug_crc(u32::from_le_bytes([a0, a1, a2, a3]), u32::from_le_bytes([n0, n1, n2, n3]), out),
        // 17: the transmit calibration's general block (32 bytes; none: no marker at 0 or 0x1000)
        [0x17] => match cal_general() {
            Some((g, base)) => {
                out[..32].copy_from_slice(&g);
                out[32..34].copy_from_slice(&(base as u16).to_le_bytes());
                (Status::Ok, 34)
            }
            None => (Status::Refused, 0),
        },
        // 16: the battery now (the reading averaged, mV)
        [0x16] => {
            let (raw, mv) = battery();
            out[..2].copy_from_slice(&raw.to_le_bytes());
            out[2..4].copy_from_slice(&mv.to_le_bytes());
            (Status::Ok, 4)
        }
        [0x01, on] => {
            RX_PAUSED.store(on != 0, Relaxed);
            (Status::Ok, 0)
        }
        [0x02, c, r] if c < 2 && r < 0x80 => {
            out[..2].copy_from_slice(&bk_read(c as usize, r).to_le_bytes());
            (Status::Ok, 2)
        }
        [0x03, c, r, lo, hi] if c < 2 && r < 0x80 => {
            // never while transmitting (the guard is armed then)
            if !TX_ARMED.load(Relaxed) && bk_write(c as usize, r, u16::from_le_bytes([lo, hi])) {
                (Status::Ok, 0)
            } else {
                (Status::Refused, 0)
            }
        }
        _ => (Status::BadArg, 0),
    }
}

/// The bootloader's own 10 KB are the ones this firmware was tried beside. Worked out at the start (`main`).
static KNOWN: AtomicBool = AtomicBool::new(false);

fn known_radio() -> bool {
    KNOWN.load(Relaxed)
}

/// CRC-32 (as zip and Python's zlib have it) of `n` bytes of the MCU's flash at `a`: a nibble at a time, about 60 ms for
/// the whole slot.
fn flash_crc(a: u32, n: u32) -> u32 {
    const T: [u32; 16] = {
        let mut t = [0u32; 16];
        let mut i = 0;
        while i < 16 {
            let (mut c, mut k) = (i as u32, 0);
            while k < 4 {
                c = if c & 1 != 0 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 };
                k += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };
    let mut c = !0u32;
    for k in 0..n {
        // SAFETY: the caller keeps it inside the MCU's 256 KB
        c ^= unsafe { read_volatile((a + k) as *const u8) } as u32;
        c = c >> 4 ^ T[(c & 15) as usize];
        c = c >> 4 ^ T[(c & 15) as usize];
        if k & 0xFFF == 0 {
            uart_poll();
        }
    }
    !c
}

// ---- The transmitter's own clock, and what happens when the firmware stops (v0.47) ----
//
// Every limit on a transmission used to run in the main loop, so a loop that hung, or was busy writing the SPI flash
// for Console, left the transmitter keyed. SysTick now ticks every 10 ms whatever the main loop does, and turns the
// transmitter off itself (`tx_kill`) when:
// - PTT held it and has been up 0.3 s (the main loop does it after 0.15 s, with the end tone and tail);
// - the main loop hasn't come round for 1.5 s (nothing it does while keyed takes that long between waits);
// - the key-up has lasted longer than it may (`tx_limit` and 2 s; 12 s for the dialler; 3 s for the end tone and tail, and
//   the CW ID's own length).
// The main loop then finds `TX_CUT` and puts the receiver back.
//
// A hard fault (a panic too: this build's panics are one) or a main loop that stops for 30 s: the transmitter off, the
// cause kept in RAM a reset doesn't clear, and a system reset. The next start names it on the screen. Three in a row
// without a minute's running in between: it stays stopped, as before v0.47.
//
// Not the MCU's own watchdog: once started it can't be stopped, and it would reset the stock bootloader in the middle
// of an update.

const TICK_MS: u32 = 10;
const CUT_PTT: u32 = 1;
const CUT_STOPPED: u32 = 2;
const CUT_LIMIT: u32 = 3;
/// Why the clock turned the transmitter off, for the main loop to find: 0 it didn't.
static TX_CUT: AtomicU32 = AtomicU32::new(0);
/// Ticks the key-up may still last, and whether PTT holds it (not the dialler, not the end tone and tail).
static TX_LEFT: AtomicU32 = AtomicU32::new(0);
static TX_BY_PTT: AtomicBool = AtomicBool::new(false);
/// Ticks PTT has been up, and since the main loop last showed it runs (`beat`).
static TX_UP: AtomicU32 = AtomicU32::new(0);
static QUIET: AtomicU32 = AtomicU32::new(0);
/// A BK4819 transfer is under way (the guard's check included), and how many ticks in a row found one.
static BK_BUSY: AtomicBool = AtomicBool::new(false);
static BK_WAIT: AtomicU32 = AtomicU32::new(0);

/// The main loop runs: once round it, and at each wait inside a long step.
fn beat() {
    QUIET.store(0, Relaxed);
}

fn tick_on() {
    beat();
    wr(0xE000_E014, hz() / 1000 * TICK_MS - 1);
    wr(0xE000_E018, 0);
    wr(0xE000_ED10, 0); // WFI is plain sleep, never deep sleep, whatever the bootloader left (SCR)
    wr(SYST_CSR, 0b111); // on, its interrupt, the core clock
}

/// The clock for a key-up set, before the guard is armed.
fn tx_clock(by_ptt: bool, limit_ms: u32) {
    TX_CUT.store(0, Relaxed);
    TX_UP.store(0, Relaxed);
    TX_LEFT.store(limit_ms / TICK_MS, Relaxed);
    TX_BY_PTT.store(by_ptt, Relaxed);
    beat();
}

#[exception]
fn SysTick() {
    let quiet = QUIET.load(Relaxed) + 1;
    QUIET.store(quiet, Relaxed);
    // v0.89: the stack in its last 4 KB (four words of its paint, 1 KB apart: the drawing's band alone is 4 KB)
    if (0..4).any(|k| rd(((stack_bounds().0 + 3) & !3) + STACK_GUARD + k * 1024) != STACK_PAINT) {
        crash(CRASH_STACK, 0);
    }
    if quiet >= 30_000 / TICK_MS {
        crash(CRASH_STOPPED, 0);
    }
    if !TX_ARMED.load(Relaxed) {
        return;
    }
    let up = if PTT.high() { TX_UP.load(Relaxed) + 1 } else { 0 };
    TX_UP.store(up, Relaxed);
    let left = TX_LEFT.load(Relaxed).saturating_sub(1);
    TX_LEFT.store(left, Relaxed);
    let why = if TX_BY_PTT.load(Relaxed) && up >= 300 / TICK_MS {
        CUT_PTT
    } else if quiet >= 1500 / TICK_MS {
        CUT_STOPPED
    } else if left == 0 {
        CUT_LIMIT
    } else {
        return;
    };
    // a register write under way may be one the guard has already let through: it finishes first, and the next tick
    // cuts (a transfer is under 0.1 ms; three ticks in a row in one means it is what stopped)
    let waited = BK_WAIT.load(Relaxed);
    if BK_BUSY.load(Relaxed) && waited < 3 {
        BK_WAIT.store(waited + 1, Relaxed);
        return;
    }
    BK_WAIT.store(0, Relaxed);
    tx_kill();
    TX_CUT.store(why, Relaxed);
}

const CRASH_FAULT: u32 = 1;
const CRASH_STOPPED: u32 = 2;
const CRASH_STACK: u32 = 3;
/// The lowest of the words looked at: so far above the statics.
const STACK_GUARD: u32 = 256;
const CRASH_MAGIC: u32 = 0x5254_3838;
/// The last crash, in RAM that start-up code leaves alone (the stock bootloader's own RAM ends well below it): the
/// magic, the cause (0 told already), where, and how many in a row.
#[link_section = ".uninit.CRASH"]
static mut CRASH: core::mem::MaybeUninit<[u32; 4]> = core::mem::MaybeUninit::uninit();

fn crash_word(i: u32) -> u32 {
    addr_of_mut!(CRASH) as u32 + 4 * i
}

fn crash(why: u32, at: u32) -> ! {
    tx_kill();
    let n = if rd(crash_word(0)) == CRASH_MAGIC { rd(crash_word(3)).min(99) + 1 } else { 1 };
    wr(crash_word(0), CRASH_MAGIC);
    wr(crash_word(1), why);
    wr(crash_word(2), at);
    wr(crash_word(3), n);
    if n < 3 {
        // v0.80: PTT let go first (50 ms of it): the stock bootloader takes a held PTT for an update, and waited for one
        // with the screen dark until the radio was switched off. v0.81: for longer than any over lasts (it was 30 s), the
        // light off: nothing is being sent
        bl_set(0);
        let (mut up, mut waited) = (0, 0);
        while up < 5 && waited < TX_LIMIT_MS / 10 + 500 {
            wait_cycles(hz() / 100);
            up = if PTT.high() { up + 1 } else { 0 };
            waited += 1;
        }
        system_reset();
    }
    loop {
        wr(WDT_CMD, 0xAAAA);
    }
}

/// The crash before this start, once: (cause, where).
fn crash_last() -> Option<(u32, u32)> {
    if rd(crash_word(0)) != CRASH_MAGIC {
        wr(crash_word(0), 0);
        return None;
    }
    let (why, at) = (rd(crash_word(1)), rd(crash_word(2)));
    wr(crash_word(1), 0);
    (why != 0).then_some((why, at))
}

/// A minute's running: the next crash is the first again.
fn crash_clear() {
    wr(crash_word(0), 0);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    crash(CRASH_FAULT, 0)
}

/// A hard fault: where, from the frame it stacked.
#[exception]
unsafe fn HardFault(f: &ExceptionFrame) -> ! {
    crash(CRASH_FAULT, f.pc())
}
