//! What outlasts one transmission, by Ferrite's rules (ferrite-core's txseq.rs and tonegen.rs): when the callsign last
//! went out in CW (VOX-12), and how much heat the transmitter has in it (TX-38).
use crate::model::*;
use crate::App;
use ferrite_core::tonegen::{self, CW_WPM, TAIL_MS, TONE_LEAD_MS};
use ferrite_core::txseq::{CW_ID_MS, DUTY_DRAIN_DIV, DUTY_FULL_MS, DUTY_WARN_MS, DUTY_WEIGHT};
use ferrite_ui::text::Buf;

pub(crate) struct Over {
    /// When (0: not yet).
    last_id: u32,
    /// The keyed time at the power's weight, less what drained since: quarters of a ms at High.
    duty: u32,
    /// The callsign is to end the over that was just let go of.
    cw: bool,
    /// Full: no transmission until it is half empty.
    pub hot: bool,
    warned: bool,
}

impl Over {
    pub const fn new() -> Self {
        Over { last_id: 0, duty: 0, cw: false, hot: false, warned: false }
    }

    /// For the readback: how full, percent.
    pub fn heat(&self) -> i32 {
        (self.duty / (FULL / 100)) as i32
    }
}

/// Five minutes at High; it drains half as fast as High fills it.
const FULL: u32 = DUTY_FULL_MS * 4;
const DRAIN: u32 = 4 / DUTY_DRAIN_DIV;

/// The active slot's power in the heat it makes, or the repeater's.
fn weight(app: &App) -> u32 {
    DUTY_WEIGHT[app.xb.power().unwrap_or(app.slots[app.active as usize].power).min(2) as usize]
}

/// TX-38: `dt` ms have passed, `keyed` or not. Full, tx.rs ends the transmission and refuses the next until it is half
/// empty; TX-38.1: 30 s before, it is said, once a transmission.
pub(crate) fn heat(app: &mut App, dt: u32, keyed: bool) {
    let w = weight(app);
    let o = &mut app.over;
    o.duty = if keyed { o.duty.saturating_add(dt.saturating_mul(w)) } else { o.duty.saturating_sub(dt.saturating_mul(DRAIN)) };
    if o.duty >= FULL {
        o.hot = true;
    } else if o.duty <= FULL / 2 {
        o.hot = false;
    }
    let soon = app.tx_since.is_some() && o.duty.saturating_add(DUTY_WARN_MS * w) >= FULL;
    if soon && !o.warned {
        app.note("Transmitter hot", "under 30 s left");
    }
    app.over.warned = soon;
}

/// A packet of ours, `ms` on the air at Low.
pub(crate) fn sent(app: &mut App, ms: u32) {
    app.over.duty = app.over.duty.saturating_add(ms * DUTY_WEIGHT[0] as u32);
}

/// The longest end tone (Quindar), the two leads and the tail.
const ROUND_MS: u32 = 250 + 2 * TONE_LEAD_MS as u32 + TAIL_MS as u32;

/// PTT let go, `ms` after it was pressed: whether the callsign goes out before the transmitter goes off. Only an over
/// that a person held comes here: a time-out, a cut and the dialler end without it.
pub(crate) fn let_go(app: &mut App, ms: u32) {
    if app.aprs_on() {
        app.aprs.after_voice(&app.acfg);
    }
    let (mode, call) = (app.get(Item::CwId), Buf::<10>::from(app.call()));
    if mode == 0 || call.is_empty() || app.live.battery_low || app.live.battery_cutoff {
        return;
    }
    let last = app.over.last_id;
    if mode == 1 && last != 0 && app.now.wrapping_sub(last) < CW_ID_MS {
        return;
    }
    // TONE-11: it counts towards the time-out and the heat, with what may go round it
    let more = tonegen::cw_ms(call.as_bytes(), CW_WPM) + ROUND_MS;
    if ms + more > TOT_S[app.vals[Item::Tot as usize] as usize] * 1000 || app.over.duty.saturating_add(more * weight(app)) >= FULL {
        return app.note("No CW ID", "too near a time limit");
    }
    app.over.cw = true;
    app.popup = Some(crate::Note { head: Buf::from(b"CW ID" as &[u8]), body: Buf::from(call.as_bytes()), until: app.now.wrapping_add(15_000) });
    app.full = true;
}

impl App {
    /// PTT held, or the callsign going out after it.
    pub(crate) fn by_ptt(&self) -> bool {
        self.tx_since.is_some() || self.over.cw
    }

    /// On the air: [App::by_ptt], or the crossband repeater passing.
    pub(crate) fn keyed(&self) -> bool {
        self.by_ptt() || self.xb.sending().is_some()
    }

    /// The slot that is sent while [App::keyed].
    pub(crate) fn sent_slot(&self) -> u8 {
        self.xb.sending().unwrap_or(self.active)
    }

    /// [App::keyed], or the transmitter still on when the radio side last said: PTT let go, the over's end being sent. Or on
    /// by itself, with neither saying so.
    pub fn on_air(&self) -> bool {
        self.keyed() || self.live.tx_state == 1 || crate::overlay::TX_ARMED.load(core::sync::atomic::Ordering::Relaxed)
    }

    /// The callsign in the settings; empty for none, and for N0CALL, which nobody has.
    pub(crate) fn call(&self) -> &[u8] {
        let c = self.set.callsign.as_bytes();
        if c == b"N0CALL" { b"" } else { c }
    }

    /// The callsign for the radio side to send in CW between the end tone and the tail; empty when none is due.
    pub fn cw_id(&self) -> Buf<10> {
        Buf::from(if self.over.cw { self.call() } else { b"" })
    }

    /// The radio side is done with it: `whole` when all of it went out (then the next in 10 minutes).
    pub fn cw_id_done(&mut self, whole: bool) {
        if core::mem::take(&mut self.over.cw) {
            if whole {
                self.over.last_id = self.now.max(1);
            }
            (self.popup, self.full) = (None, true);
        }
    }
}
