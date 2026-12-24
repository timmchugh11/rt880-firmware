//! The tx-bench build (a cargo feature of Ferrite's name; the everyday image has none of this): transmissions keyed over
//! the cable, for the RF bench, by an image that can't drive the transmitter's power stage (the radio's `dry_ok`).
//!
//! Ferrite's remote PTT (LINK-20: `KEY` 0x80, on, alive, off), by its rules: every check PTT has, and never an emergency
//! frequency; the operator's own PTT ends it; no keepalive for 2 s ends it. More here: 10 s at the most, whatever keeps
//! asking, and the microphone stays off: what goes out is the slot's sub-tone and one tone of the bench's choice, or none.
use crate::keys::Key;
use crate::{tx, App, Cmd, Screen};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::Relaxed};
use ferrite_core::link::{key, Ptt};
use ferrite_core::txplan;
use ferrite_ui::text::Buf;

/// The longest key-up over the cable.
pub const KEY_MS: u32 = 10_000;

/// Keyed over the cable: since when, and the last keepalive.
static ON: AtomicBool = AtomicBool::new(false);
static SINCE: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicU32 = AtomicU32::new(0);
/// Why the last one ended (an index into [`ENDS`]).
static WHY: AtomicU8 = AtomicU8::new(0);
/// Its tone in Hz (0 none), and whether the chip's own output is at its most.
static TONE: AtomicU32 = AtomicU32::new(0);
static LOUD: AtomicBool = AtomicBool::new(false);
/// Test packets in the tone's place (APRS: can the tone generators make Bell 202?): 0 none, else `Way`'s fields.
static PACKETS: AtomicU32 = AtomicU32::new(0);
/// How many have gone out in this key-up, and when the next may.
static SENT: AtomicU32 = AtomicU32::new(0);
static NEXT: AtomicU32 = AtomicU32::new(0);
/// The quiet before each packet, ms.
const GAP_MS: u32 = 300;

const ENDS: [&str; 5] = ["not keyed", "ended: no keepalive for 2 s", "ended: 10 s, the bench's limit", "ended: PTT pressed on the radio", "ended on the radio"];
const OFF: u8 = 0;
const QUIET: u8 = 1;
const LIMIT: u8 = 2;
const LOCAL: u8 = 3;
const STOPPED: u8 = 4;

/// The cable holds the key.
pub fn keyed() -> bool {
    ON.load(Relaxed)
}

/// For the radio side: the tone (Hz, 0 none), and the chip's output at its most (else at its least).
pub fn source() -> (u32, bool) {
    (TONE.load(Relaxed), LOUD.load(Relaxed))
}

/// How the packets are made: each tone's gain (1 to 127); 1200 and 2200 Hz from a generator each, switched by their gains
/// (else one generator, its frequency rewritten); at the channel's own deviation (else the tones', REG_40 0x43C).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Way {
    pub low: u16,
    pub high: u16,
    pub both: bool,
    pub own_dev: bool,
}

/// For the radio side: a packet is due, and how.
pub fn packets(now: u32) -> Option<Way> {
    let p = PACKETS.load(Relaxed);
    if p == 0 || !keyed() || (now.wrapping_sub(NEXT.load(Relaxed)) as i32) < 0 {
        return None;
    }
    Some(Way { low: p as u16 & 0x7F, high: (p >> 8) as u16 & 0x7F, both: p >> 16 & 1 != 0, own_dev: p >> 17 & 1 != 0 })
}

/// The next packet, a call of `bit` for each bit's tone (true: 1200 Hz), 833 us each, until it says stop.
pub fn packet(mut bit: impl FnMut(bool) -> bool) {
    let mut f = [0u8; 100];
    let n = frame(SENT.fetch_add(1, Relaxed) + 1, &mut f);
    let mut mark = true;
    for b in ferrite_core::audio::uafsk::hdlc::Framer::new(&f[..n], 45, 3) {
        // NRZI: a 0 changes the tone
        mark ^= b == 0;
        if !bit(mark) {
            return;
        }
    }
}

/// A packet took `ms`, to `now`. The cable wasn't read meanwhile, so the time doesn't count as silence on it.
pub fn sent(ms: u32, now: u32) {
    LAST.fetch_add(ms, Relaxed);
    NEXT.store(now.wrapping_add(GAP_MS), Relaxed);
}

/// Test message `n` as an AX.25 frame: from nobody (N0CALL), to nobody.
fn frame(n: u32, out: &mut [u8; 100]) -> usize {
    let mut at = 0;
    let mut put = |b: &[u8]| b.iter().for_each(|&c| (out[at] = c, at += 1).1);
    for (call, ssid) in [(b"APZ880", 0xE0), (b"N0CALL", 0x6E), (b"WIDE1 ", 0x63)] {
        call.iter().for_each(|c| put(&[c << 1]));
        put(&[ssid]);
    }
    put(b"\x03\xF0:N0CALL-9 :RT-880 transmit test ");
    let id = [b'0' + (n / 10 % 10) as u8, b'0' + (n % 10) as u8];
    put(&id);
    put(b", the quick brown fox jumps{");
    put(&id);
    at
}

/// `KEY` 0x80: Ferrite's payload; `ON` may go on with a tone (u16, Hz) and 1 for the chip's output at its most. Or with test
/// packets: the 1200 Hz tone's gain, `Way`'s two choices (bits 0 and 1) and half the 2200 Hz tone's gain (bits 2 to 7; 0: the
/// same), and 2, or 3 for the output at its most.
pub(crate) fn ptt(app: &mut App, p: &[u8]) -> Result<(), Buf<40>> {
    let no = |s: &str| Err(Buf::from(s.as_bytes()));
    match Ptt::decode(p) {
        Some(Ptt::Off) => {
            if ON.swap(false, Relaxed) {
                WHY.store(OFF, Relaxed);
                tx::ptt(app, false);
            }
            Ok(())
        }
        Some(Ptt::Alive) if keyed() => {
            LAST.store(app.now, Relaxed);
            Ok(())
        }
        Some(Ptt::Alive) => no(ENDS[WHY.load(Relaxed) as usize]),
        Some(Ptt::On(s)) => {
            let (tone, loud, way) = match p[3..] {
                [] => (0, false, 0),
                [a, b, l @ 0..=1] => (u16::from_le_bytes([a, b]) as u32, l == 1, 0),
                [a @ 1..=127, b, l @ 2..=3] => {
                    let high = if b >> 2 == 0 { a } else { b >> 2 << 1 };
                    (0, l == 3, a as u32 | (high as u32) << 8 | (b as u32 & 3) << 16)
                }
                _ => return no("a tone (Hz, 2 bytes) and 0 or 1"),
            };
            if s != key::ACTIVE && s != app.active {
                return no("that slot isn't active");
            }
            if tone != 0 && !(50..=3500).contains(&tone) {
                return no("tone: 50 to 3500 Hz, or 0");
            }
            if keyed() || app.keyed() {
                return no("already transmitting");
            }
            if app.lock == 3 {
                return no("PTT is locked on the radio");
            }
            if app.screen() == Screen::Emergency || txplan::emergency(tx::tx_freq(&app.slots[app.active as usize])) {
                return no("emergency frequency: only PTT on the radio");
            }
            (TONE.store(tone, Relaxed), LOUD.store(loud, Relaxed));
            (PACKETS.store(way, Relaxed), SENT.store(0, Relaxed), NEXT.store(app.now.wrapping_add(GAP_MS), Relaxed));
            (SINCE.store(app.now, Relaxed), LAST.store(app.now, Relaxed), ON.store(true, Relaxed));
            app.wake();
            app.popup = None;
            tx::ptt(app, true);
            if app.tx_since.is_some() {
                return Ok(());
            }
            ON.store(false, Relaxed);
            WHY.store(OFF, Relaxed);
            // refused: what the radio shows
            let mut b = Buf::<40>::new();
            match &app.popup {
                Some(n) => {
                    b.push(n.head.as_bytes());
                    b.push(b": ");
                    b.push(n.body.as_bytes());
                }
                None => b.push(b"not from this screen"),
            }
            Err(b)
        }
        None => no("not a remote PTT message"),
    }
}

/// The operator's PTT, pressed while the cable holds the key: it ends that, and does nothing else until pressed again.
pub(crate) fn taken(app: &mut App) -> bool {
    let ours = keyed() && app.tx_since.is_some();
    if ours {
        cut(app, LOCAL, "PTT on the radio");
    }
    ours
}

/// While the cable holds the key the radio's own keys send no DTMF (it would put the microphone back).
pub(crate) fn mutes(_: Key) -> bool {
    keyed()
}

pub(crate) fn tick(app: &mut App) {
    if !keyed() {
        return;
    }
    if app.tx_since.is_none() {
        // the time-out, the radio side's own limits or refusal
        ON.store(false, Relaxed);
        WHY.store(STOPPED, Relaxed);
    } else if app.now.wrapping_sub(SINCE.load(Relaxed)) >= KEY_MS {
        cut(app, LIMIT, "10 s, the bench's limit");
    } else if app.now.wrapping_sub(LAST.load(Relaxed)) >= key::KEEPALIVE_MS {
        cut(app, QUIET, "no keepalive");
    }
}

/// Off at once: no end tone, callsign or tail (TX-47).
fn cut(app: &mut App, why: u8, text: &'static str) {
    ON.store(false, Relaxed);
    WHY.store(why, Relaxed);
    if app.tx_since.take().is_some() {
        app.push(Cmd::TxCut);
        if app.screen() == Screen::Tx {
            app.back();
        }
        app.note("Remote PTT ended", text);
    }
}
