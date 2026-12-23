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

/// `KEY` 0x80: Ferrite's payload; `ON` may go on with a tone (u16, Hz) and 1 for the chip's output at its most.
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
            let (tone, loud) = match p[3..] {
                [] => (0, false),
                [a, b, l @ 0..=1] => (u16::from_le_bytes([a, b]) as u32, l == 1),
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
