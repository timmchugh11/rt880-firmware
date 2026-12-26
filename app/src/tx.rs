//! Transmit: PTT held (Ferrite's B6). Ferrite's checks at PTT (TX-1, TX-20) decide whether it transmits; then
//! `Cmd::Tx` asks the radio side to key, which has its own limits and says what it did in `Live` (`tx_state`,
//! `tx_why`, `tx_cal`).
use ferrite_core::txplan::{self, Refusal, Region};
use crate::digits::{DIG_28, DIG_46};
use crate::draw::*;
use crate::model::*;
use crate::keys::{Ev, Key};
use crate::msgs::Holder;
use crate::{scan, App, Screen};
use ferrite_ui::canvas;
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// The slot's transmit frequency: its receive frequency and shift, or its split's own.
pub(crate) fn tx_freq(sl: &Slot) -> Freq10 {
    sl.tx_f()
}

/// The region set (MENU 0 9 4), None while it isn't.
pub(crate) fn region(app: &App) -> Option<Region> {
    let v = app.vals[Item::Region as usize] as usize;
    (1..=Region::ALL.len()).contains(&v).then(|| Region::ALL[v - 1])
}

/// What the RT-880's calibration covers (fagci's facts on stock's windows): 18-660 and 840-1300 MHz. Extend TX
/// opens these (Ferrite's own list is the RT-950's).
fn calibrated(f: Freq10) -> bool {
    (1_800_000..66_000_000).contains(&f) || (84_000_000..130_000_000).contains(&f)
}

pub(crate) const COOLING: &str = "Transmitter cooling";
pub(crate) const BATTERY: &str = "Battery low";
pub(crate) const NO_REGION: &str = "Region isn't set";

/// Ferrite's checks at PTT (TX-1, TX-20) on the RT-880: why it won't transmit (a popup's head and body), None
/// when it would. An emergency frequency is refused here (the dialler's); PTT prompts for it instead.
pub(crate) fn refusal(app: &App) -> Option<(&'static str, Buf<28>)> {
    refusal_with(app, false)
}

/// The checks, an emergency frequency passing when `emergency_ok` (PTT's own prompt decides it, TX-3).
pub(crate) fn refusal_with(app: &App, emergency_ok: bool) -> Option<(&'static str, Buf<28>)> {
    refusal_for(app, app.active as usize, emergency_ok, false)
}

/// The checks for slot `a`; `packet`: an APRS frame, all that goes out on the APRS slot.
pub(crate) fn refusal_for(app: &App, a: usize, emergency_ok: bool, packet: bool) -> Option<(&'static str, Buf<28>)> {
    // (Pager mode has it: nothing at all goes out there, nor before the slot is back on its own frequency)
    let by = app.holder().or(app.msgs.by.map(|b| b.0).filter(|&b| b == Holder::Pager));
    if let Some(by) = by.filter(|&by| a == crate::msgs::C && !(packet && by == Holder::Aprs)) {
        return Some(("Slot C held by", Buf::from(by.name().as_bytes())));
    }
    if packet && app.guarded() {
        return Some(("Keys locked", Buf::from(b"the PIN first"))); // PIN-11: no ack, no beacon, nothing of KISS's app
    }
    if app.hf.on {
        return Some(("Receive only", Buf::from(b"HF mode"))); // (Ferrite's transmits from 18 MHz)
    }
    if a == app.active as usize && !packet {
        if let Some(why) = crate::sats::refusal(app) {
            return Some(why);
        }
    }
    refusal_at(app, a, app.slots[a], emergency_ok)
}

/// A chip that no reset has put right (bkchip.rs): the radio side keys nothing then either.
pub(crate) const RF_BAD: (&str, &str) = ("Radio chip fault", "switch off, then on");

/// The checks for `sl`, slot `a` as it is to be sent (the crossband repeater's is on its receive frequency, XB-18).
pub(crate) fn refusal_at(app: &App, a: usize, sl: Slot, emergency_ok: bool) -> Option<(&'static str, Buf<28>)> {
    let f = tx_freq(&sl);
    let mut b = Buf::<28>::new();
    if !crate::TRANSMITS {
        b.push(b"this firmware can't transmit");
        return Some(("Receive only", b));
    }
    if !app.live.known {
        b.push(b"untried bootloader (0 9 8)");
        return Some(("Receive only", b));
    }
    if app.cut {
        b.push(b"this firmware isn't whole");
        return Some(("Install again", b));
    }
    if app.rf_bad {
        b.push(RF_BAD.1.as_bytes());
        return Some((RF_BAD.0, b));
    }
    // TX-20: AM and broadcast FM are receive only; HF-24: so are USB, LSB and CW, the SI4732's
    match sl.mode {
        2 | 7 => {
            b.push(b"AM has no transmitter");
            return Some(("Receive only", b));
        }
        6 => {
            b.push(b"broadcast FM");
            return Some(("Receive only", b));
        }
        3..=5 => {
            b.push(b"USB, LSB and CW");
            return Some(("Receive only here", b));
        }
        _ => {}
    }
    // TX-3: the emergency frequencies: only a person pressing PTT twice transmits there
    if txplan::emergency(f) && !emergency_ok {
        b.push(b"PTT twice");
        return Some(("Emergency frequency", b));
    }
    // Ferrite's battery cut-off (TX-20)
    if app.live.battery_cutoff {
        b.push(b"below the transmit cut-off");
        return Some((BATTERY, b));
    }
    // nothing is sent before a region is chosen (Ferrite allows 144-146 and 430-440 MHz without one): a new radio's PTT does
    // nothing until its owner has said where it is. An emergency frequency, asked for twice, still passes.
    if region(app).is_none() && !txplan::emergency(f) {
        b.push(b"MENU 0 9 4");
        return Some((NO_REGION, b));
    }
    let extend = app.vals[Item::ExtendTx as usize] == 1;
    if extend {
        if !calibrated(f) {
            b.push(w::freq3(f).as_bytes());
            b.push(b" isn't calibrated");
            return Some(("Not calibrated", b));
        }
    } else {
        let r = region(app).unwrap_or(Region::Other);
        if let Err(Refusal::OutOfBand) = txplan::check(f, r, false) {
            // TX-20: the nearest band in the region: "2 m in the UK: 144-146"
            let n = txplan::nearest(f, r);
            b.push(n.name.as_bytes());
            let _ = ufmt::uwrite!(b, ": {}-{}", n.lo / 100_000, n.hi / 100_000);
            return Some(("Out of band", b));
        }
    }
    // v0.43: the channel's own: receive only (TX-20), its busy lockout (TX-21; v0.65: the setting is the VFO's and what
    // a new channel starts with, as Ferrite's)
    let ch = sl.chan.and_then(|n| app.store.get(n));
    if ch.is_some_and(|c| c.flags & ferrite_app::chan::FLAG_RX_ONLY != 0) {
        b.push(b"this channel");
        return Some(("Receive only", b));
    }
    // heard in FM where the broadcast receiver doesn't go (chans::mode_on), it is still a WFM channel: TX-20
    if ch.is_some_and(|c| c.cfg.mode == 6) {
        b.push(b"this channel is WFM");
        return Some(("Receive only", b));
    }
    if ch.map_or(app.vals[Item::BusyLock as usize] == 1, |c| c.cfg.busy != 0) && app.live.rx[a] && app.monitor() & 1 << a == 0 {
        // (with the monitor open the squelch says nothing, and the channel is heard)
        b.push(b"busy lock is on");
        return Some(("Busy", b));
    }
    // v0.40: HF (18-32 MHz) and 800 MHz go out through A2: built, and off (TX_A2_ENABLED: no antenna there; the
    // radio side holds to it too)
    if tx_a2(f) && !TX_A2_ENABLED {
        b.push(if f < 3_200_000 { b"HF: no antenna on A2" as &[u8] } else { b"800 MHz: no antenna on A2" });
        return Some(("Disabled", b));
    }
    if (66_000_000..84_000_000).contains(&f) {
        b.push(b"660-840 MHz");
        return Some(("Not calibrated", b));
    }
    // TX-38: Ferrite's duty limit
    if app.over.hot {
        b.push(b"again in a few minutes");
        return Some((COOLING, b));
    }
    None
}

/// TX-3: how long the emergency prompt waits for the second PTT (Ferrite's EMERGENCY_MS).
const EMERGENCY_MS: u32 = 5000;

pub(crate) fn ptt(app: &mut App, down: bool) {
    #[cfg(feature = "tx-bench")]
    if down && crate::bench::taken(app) {
        return;
    }
    if down {
        if app.cut {
            crate::hello::say_cut(app);
            return app.push(Cmd::Sound(crate::sounds::REFUSED));
        }
        if crate::TRANSMITS && app.rf_bad {
            app.note(RF_BAD.0, RF_BAD.1);
            return app.push(Cmd::Sound(crate::sounds::REFUSED));
        }
        if app.cur().s == Screen::Tx {
            return;
        }
        // APRS-18: PTT sends the message being written, and on the APRS slot opens a new one: no voice there
        if app.cur().s == Screen::Text && app.text_st.to == crate::text::TextFor::MsgText {
            return crate::msgs::send(app);
        }
        if app.aprs_on() && app.active as usize == crate::msgs::C && matches!(app.cur().s, Screen::Home | Screen::Msgs) {
            return if app.locked() { app.say_locked() } else { crate::msgs::compose(app, b"") };
        }
        // DEC-21: on the pager's slot it opens the pages
        if app.holder() == Some(Holder::Pager) && app.active as usize == crate::msgs::C && matches!(app.cur().s, Screen::Home | Screen::Events) {
            if app.locked() {
                app.say_locked();
            } else if app.cur().s == Screen::Home {
                crate::log::pages(app);
            }
            return;
        }
        // SCOPE-12: on the scope, PTT transmits only while listening, on that frequency
        if app.cur().s == Screen::Scope && !crate::scope::ptt(app) {
            return;
        }
        // SCAN-19 (v0.46): PTT ends a scan before anything is checked. Stopped between hits the slot goes back to
        // where the scan started, and that is what gets checked and keyed, not the step the scan was on
        if app.scan.on {
            scan::stop_ptt(app);
        }
        // TX-3: a second PTT on the emergency prompt, within its 5 s, confirms it
        let confirmed = app.cur().s == Screen::Emergency && (app.emergency_until.wrapping_sub(app.now) as i32) > 0;
        if confirmed {
            app.back();
        }
        if let Some((head, body)) = refusal_with(app, true) {
            app.popup = Some(crate::Note { head: Buf::from(head.as_bytes()), body: Buf::from(body.as_bytes()), until: app.now.wrapping_add(2500) });
            app.full = true;
            return app.push(Cmd::Sound(crate::sounds::REFUSED));
        }
        let f = tx_freq(&app.slots[app.active as usize]);
        if txplan::emergency(f) && !confirmed {
            app.emergency_until = app.now.wrapping_add(EMERGENCY_MS);
            app.go(Screen::Emergency);
            return;
        }
        app.tx_since = Some(app.now);
        app.tx_shown = u32::MAX;
        app.push(if confirmed { Cmd::TxEmergency } else { Cmd::Tx(true) });
        app.go(Screen::Tx);
    } else if let Some(t0) = app.tx_since.take() {
        app.push(Cmd::Tx(false));
        if app.cur().s == Screen::Tx {
            app.back();
        }
        pause_watch(app);
        crate::over::let_go(app, app.now.wrapping_sub(t0));
    }
}

/// WATCH-16: after a transmission the watch stays on this slot until 30 s of quiet, so the reply isn't missed (Ferrite's
/// TX_PAUSE_S). A key ends it.
pub(crate) const TX_PAUSE_MS: u32 = 30_000;

fn pause_watch(app: &mut App) {
    if (app.vals[Item::Watch as usize] != 0 || app.holder().is_some()) && (app.paused_until.is_none() || app.tx_pause) {
        (app.paused_until, app.tx_pause) = (Some(app.now.wrapping_add(TX_PAUSE_MS)), true);
        app.hints_dirty = true;
    }
}

/// DTMF-7, DTMF-11, TONE-13, while keyed: a digit, * or # sends its DTMF for as long as it is held, A-D on MENU, UP,
/// DOWN and EXIT (as nicFW and Ferrite); SIDE2 the 1750 Hz tone burst.
#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let sym = |k: Key| -> Option<u8> {
        Some(match k {
            Key::Digit(d) => b'0' + d,
            Key::Star => b'*',
            Key::Hash => b'#',
            Key::Menu => b'A',
            Key::Up => b'B',
            Key::Down => b'C',
            Key::Exit => b'D',
            Key::Side2 => 1,
            _ => return None,
        })
    };
    match ev {
        #[cfg(feature = "tx-bench")]
        Ev::Down(k) | Ev::Up(k) if crate::bench::mutes(k) => {}
        Ev::Down(k) => {
            if let Some(s) = sym(k) {
                app.push(Cmd::Keyed(s));
            }
        }
        Ev::Up(k) => {
            if sym(k).is_some() {
                app.push(Cmd::Keyed(0));
            }
        }
        _ => {}
    }
}

pub(crate) fn tick(app: &mut App) {
    // TX-3: the emergency prompt's time out
    if app.cur().s == Screen::Emergency {
        if (app.emergency_until.wrapping_sub(app.now) as i32) <= 0 {
            app.home();
        } else {
            app.live_dirty = true;
        }
    }
    // v0.39: the dialler's send, as the radio side reports it
    if app.live.dtmf_seq != app.dtmf_seen {
        app.dtmf_seen = app.live.dtmf_seq;
        if app.live.dtmf_ok {
            let d = app.dtmf;
            app.note_buf("Sent", d.as_bytes());
        } else {
            let why = app.live.dtmf_why;
            app.popup = Some(crate::Note { head: Buf::from(b"DTMF not sent" as &[u8]), body: Buf::from(why.as_bytes()), until: app.now.wrapping_add(3000) });
            app.full = true;
            app.push(Cmd::Sound(crate::sounds::REFUSED));
        }
    }
    // v0.37: the radio side stopped it (the 10 s limit, PTT let go) or wouldn't key: the screen closes, saying why
    if app.tx_since.is_some() && app.live.tx_state == 2 {
        app.tx_since = None;
        if app.cur().s == Screen::Tx {
            app.back();
        }
        let why = app.live.tx_why;
        app.popup = Some(crate::Note { head: Buf::from(b"Transmit stopped" as &[u8]), body: Buf::from(why.as_bytes()), until: app.now.wrapping_add(3000) });
        app.full = true;
        app.push(Cmd::Sound(crate::sounds::REFUSED));
        return pause_watch(app);
    }
    if let Some(t0) = app.tx_since {
        let el = app.now.wrapping_sub(t0) / 1000;
        let tot = TOT_S[app.vals[Item::Tot as usize] as usize];
        if el >= tot || app.over.hot {
            app.tx_since = None;
            app.push(Cmd::TxCut);
            if app.cur().s == Screen::Tx {
                app.back();
            }
            app.note(if el >= tot { "Timeout" } else { "Transmitter hot" }, "transmit stopped");
            app.push(Cmd::Sound(crate::sounds::ALERT)); // TX-30.2, once the transmitter is off
            pause_watch(app);
        } else if el != app.tx_shown {
            app.tx_shown = el;
            app.live_dirty = true;
        }
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let a = app.active;
    let sl = app.slots[a as usize];
    let (y, h) = (25, 150);
    let el = app.tx_since.map(|t| app.now.wrapping_sub(t) / 1000).unwrap_or(0);
    let tot = TOT_S[app.vals[Item::Tot as usize] as usize];
    if d == Draw::Full {
        card_frame(lcd, y, h, RED, true);
        let mut head = Buf::<28>::new();
        head_text(&app.store, &sl, &mut head);
        canvas::banded(lcd, 8, y + 26, 224, 16, SURFACE, |b| {
            w::badge(b, 14, y + 27, a, true, SURFACE);
            b.text4(34, y + 38, head.as_bytes(), &BODY, TEXT, SURFACE);
        });
        canvas::banded(lcd, 8, y + 44, 224, 56, SURFACE, |b| {
            w::freq(b, 14, 226, y + 94, tx_freq(&sl), &DIG_46, &DIG_28, FREQ, SUB, SURFACE); // where it transmits
        });
        let tone = tone_text(sl.sent_tone());
        w::chip_slot(lcd, w::SLOT_MODE, y + 102, mode_name(sl.mode).as_bytes(), TEXT, LINE, SURFACE);
        w::chip_slot(lcd, w::SLOT_TONE, y + 102, tone.as_bytes(), RED, RED, SURFACE);
        w::chip_slot(lcd, w::SLOT_POWER, y + 102, POWER_CHIP[sl.power as usize].as_bytes(), TEXT, LINE, SURFACE);

    }
    let mut t = Buf::<8>::new();
    mmss(&mut t, el);
    // v0.37: red on the air, amber while the radio side keys
    let on = app.live.tx_state == 1;
    let mut tw = Buf::<24>::from(if crate::DRY { b"DRY TX \xC2\xB7 " as &[u8] } else { b"TRANSMIT \xC2\xB7 " });
    tw.push(POWER_CHIP[sl.power as usize].as_bytes());
    let (bar, fg, word): (u16, u16, &[u8]) = if on { (RED, WHITE, tw.as_bytes()) } else { (AMBER, BG, b"KEYING...") };
    canvas::banded(lcd, 7, y + 1, 226, 22, bar, |b| {
        b.text4(14, y + 16, word, &BODY_B, fg, bar);
        b.text4_aligned(226, y + 16, Align::Right, t.as_bytes(), &BODY_B, fg, bar);
    });
    // what the radio would do, from the calibration
    let rows: [(&[u8], Buf<24>); 4] = match app.live.tx_cal {
        Some(c) => {
            let route: &[u8] = match c.route {
                1 => b"HF (18-32 MHz) gates",
                3 => b"VHF PA",
                4 => b"UHF PA",
                _ => b"800 MHz PA",
            };
            let mut r = Buf::<24>::from(route);
            r.push(if c.a2 { " · A2" } else { " · A1" }.as_bytes());
            // v0.40: A2's first key-ups are Low whatever is chosen (the radio side's TX_A2_FIRST)
            let first = tx_a2(tx_freq(&sl)) && TX_A2_FIRST;
            let mut p = Buf::<24>::from(if first { "Low (A2 first tests)" } else { crate::labels::choice(Item::Power, sl.power) }.as_bytes());
            let _ = ufmt::uwrite!(p, " · code {}", c.code);
            let mut dv = Buf::<24>::from(hex4(c.dev).as_bytes());
            dv.push(b" / ");
            dv.push(hex4(c.filter).as_bytes());
            let mut cb = Buf::<24>::new();
            let _ = ufmt::uwrite!(cb, "band {} · point {}", c.band, c.point);
            [(b"Route" as &[u8], r), (b"Power", p), (b"Dev / filter", dv), (b"Calibration", cb)]
        }
        None => [(b"Calibration" as &[u8], Buf::from(b"reading..." as &[u8])), (b"", Buf::new()), (b"", Buf::new()), (b"", Buf::new())],
    };
    for (i, (k, v)) in rows.iter().enumerate() {
        let yy = y + h + 8 + i as i32 * 20;
        canvas::banded(lcd, 0, yy, W, 20, BG, |b| {
            b.text4(14, yy + 14, k, &BODY, SUB, BG);
            b.text4_aligned(226, yy + 14, Align::Right, v.as_bytes(), &BODY, TEXT, BG);
        });
    }
    let pct = (el * 100 / tot).min(100) as u8;
    let mut of = Buf::<12>::new();
    of.push(b"of ");
    mmss(&mut of, tot);
    canvas::banded(lcd, 8, y + 124, 224, 20, SURFACE, |b| {
        b.text4(14, y + 138, b"TOT", &BODY, SUB, SURFACE);
        w::progress(b, 48, y + 131, 120, 6, pct, AMBER);
        b.text4_aligned(226, y + 138, Align::Right, of.as_bytes(), &BODY, SUB, SURFACE);
    });
}

/// "0x3000".
fn hex4(v: u16) -> Buf<8> {
    const H: &[u8; 16] = b"0123456789ABCDEF";
    let mut b = Buf::from(b"0x" as &[u8]);
    b.push(&[H[(v >> 12) as usize & 15], H[(v >> 8) as usize & 15], H[(v >> 4) as usize & 15], H[v as usize & 15]]);
    b
}

/// TX-3's prompt (Ferrite's render_emergency): the frequency kept for distress, "PTT again to transmit", the 5 s.
#[inline(never)]
pub(crate) fn draw_emergency(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let (y, h) = (80, 120);
    if d == Draw::Full {
        let f = tx_freq(&app.slots[app.active as usize]);
        card_frame(lcd, y, h, AMBER, true);
        let mut a = Buf::<64>::from(w::freq3(f).as_bytes());
        a.push(b" MHz is kept for distress and rescue.");
        canvas::banded(lcd, 8, y + 3, 224, 86, SURFACE, |b| {
            b.text4(16, y + 20, b"Emergency frequency", &BODY_B, AMBER, SURFACE);
            w::wrap(b, 16, 208, y + 28, y + 64, y + 44, 15, a.as_bytes(), &BODY, TEXT, SURFACE);
            b.text4(16, y + 84, b"PTT again to transmit", &BODY_B, AMBER, SURFACE);
        });
    }
    let left = app.emergency_until.wrapping_sub(app.now).min(EMERGENCY_MS);
    let mut s = Buf::<8>::new();
    let _ = ufmt::uwrite!(s, "{} s", left.div_ceil(1000));
    canvas::banded(lcd, 8, y + 94, 224, 20, SURFACE, |b| {
        w::progress(b, 16, y + 101, 170, 6, (left * 100 / EMERGENCY_MS) as u8, AMBER);
        b.text4_aligned(226, y + 108, Align::Right, s.as_bytes(), &BODY, SUB, SURFACE);
    });
}
