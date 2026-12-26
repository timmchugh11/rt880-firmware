//! APRS's settings (MENU 0 5 5 to 0 5 9): Ferrite's own record of them, as Console reads and writes it (LINK-43), but for the
//! SSID, which is with the radio's other settings. [`crate::keep`] has them over a power-off. What this radio can't do says so
//! when Console asks for it: smart beacons (without a GPS receiver), FX.25, any power but Low.
use crate::model::{Item, OFF_ON};
use crate::text::TextFor;
use crate::App;
use ferrite_app::aprs::{self as up, AprsCfg};
use ferrite_ui::text::Buf;

/// Ferrite's defaults, without FX.25.
pub(crate) const START: AprsCfg = AprsCfg { fx25: 0, ..AprsCfg::DEFAULT };

pub const SYMBOLS: [&str; up::SYMBOLS.len()] = {
    let (mut o, mut i) = ([""; up::SYMBOLS.len()], 0);
    while i < o.len() {
        o[i] = up::SYMBOLS[i].0;
        i += 1;
    }
    o
};
pub const SOURCES: [&str; 2] = ["GPS", "Fixed"];
/// Ferrite's modes, as it writes them; Smart, which it keeps as 17 (and once as 10 to 16), with a GPS receiver alone.
pub const BEACONS: [&str; 11] = ["Off", "Manual", "Every 1 min", "Every 2 min", "Every 5 min", "Every 10 min", "Every 15 min", "Every 20 min", "Every 30 min", "Every 60 min", "Smart"];
const SMART: u8 = BEACONS.len() as u8 - 1;
const _: () = assert!(BEACONS.len() == up::BEACON_STEPS);
pub const PATHS: [&str; up::PATHS.len()] = ["None", "WIDE1-1", "WIDE1-1,WIDE2-1", "Custom", "APRSAT", "ARISS"];
pub const TX_DELAYS: [&str; 10] = ["100 ms", "200 ms", "300 ms", "400 ms", "500 ms", "600 ms", "700 ms", "800 ms", "900 ms", "1000 ms"];
/// 0 5 7 3.
pub const DIGI_WAITS: [&str; up::DIGI_WAIT_MAX as usize + 1] = ["0 s", "1 s", "2 s", "3 s", "4 s", "5 s"];
const _: () = assert!(OFF_ON.len() == 2);

/// One of them; None: not one of these.
pub(crate) fn get(app: &App, it: Item) -> Option<u8> {
    let c = &app.acfg;
    Some(match it {
        Item::Symbol => c.symbol,
        Item::Ambiguity => c.ambiguity,
        Item::MicE => c.mic_e,
        Item::Beacon if c.smart() => SMART,
        Item::Beacon => c.mode(),
        Item::AfterVoice => c.after_voice as u8,
        Item::TextEvery => c.text_every,
        Item::Telemetry => c.telemetry as u8,
        Item::AprsPath => c.path,
        Item::TxDelay => (c.txdelay_10ms() + 5) / 10 - 1,
        Item::Deviation => c.tx_level,
        Item::Retries => c.retries,
        Item::Digi => c.digi & 1,
        Item::DigiAlias => c.digi >> 1 & 1,
        Item::DigiWait => c.digi_wait_s(),
        Item::AutoReply => c.reply & 1,
        Item::ReplyDelay => c.reply >> 4 & 3,
        _ => return None,
    })
}

pub(crate) fn put(app: &mut App, it: Item, v: u8) -> bool {
    let c = &mut app.acfg;
    match it {
        Item::Symbol => c.symbol = v,
        Item::Ambiguity => c.ambiguity = v,
        Item::MicE => c.mic_e = v,
        Item::Beacon => c.beacon = if v == SMART { up::SMART as u8 } else { v },
        Item::AfterVoice => c.after_voice = v == 1,
        Item::TextEvery => c.text_every = v,
        Item::Telemetry => c.telemetry = v == 1,
        Item::AprsPath => c.path = v,
        Item::TxDelay => c.txdelay = (v + 1) * 10,
        Item::Deviation => c.tx_level = v,
        Item::Retries => c.retries = v,
        Item::Digi => c.digi = c.digi & !up::DIGI_ON | v & 1,
        Item::DigiAlias => c.digi = c.digi & !up::DIGI_MYCALL | (v & 1) << 1,
        Item::DigiWait => c.digi = c.digi & 3 | v << 4,
        Item::AutoReply => c.reply = c.reply & !1 | v & 1,
        Item::ReplyDelay => c.reply = c.reply & !0x30 | v << 4,
        _ => return false,
    }
    app.keep.now = true;
    true
}

/// The text of one that is typed.
pub(crate) fn text(app: &App, t: TextFor) -> &[u8] {
    let c = &app.acfg;
    match t {
        TextFor::Comment => c.comment_text(),
        TextFor::Path => c.custom_text(),
        TextFor::ReplyTo => c.reply_to_text(),
        TextFor::ReplyText => c.reply_text(),
        TextFor::Callsign => app.set.callsign.as_bytes(),
        _ => b"",
    }
}

fn fill(to: &mut [u8], t: &[u8]) {
    to.fill(0);
    let n = t.len().min(to.len());
    to[..n].copy_from_slice(&t[..n]);
}

// ---- on a page of the SPI flash (keep.rs) ----

/// One typed, still where it was.
pub(crate) fn typed(app: &mut App) {
    let (b, c) = (app.text, &mut app.acfg);
    let t = b.as_bytes().trim_ascii_end();
    match app.text_st.to {
        TextFor::Comment => fill(&mut c.comment, t),
        TextFor::ReplyText => fill(&mut c.reply_text, t),
        TextFor::ReplyTo => fill(&mut c.reply_to, if t.is_empty() { b"*" } else { t }),
        TextFor::Path if t.is_empty() => {
            fill(&mut c.custom, t);
            if c.path == up::PATH_CUSTOM {
                c.path = up::PATH_DEFAULT;
            }
        }
        TextFor::Path if up::path_ok(t) => {
            fill(&mut c.custom, t);
            c.path = up::PATH_CUSTOM;
        }
        _ => return app.note("Not a path", "one or two like WIDE2-2"),
    }
    (app.keep.now, app.full) = (true, true);
}

/// Ferrite's record of them (LINK-43): its length, and where its later parts begin.
pub(crate) const REC: usize = 138;
const V1: usize = 25;
const REPLY_AT: usize = 72;
const TEXT_AT: usize = 127;
const RETRIES_AT: usize = 128;
const HI_AT: usize = 129;

pub(crate) fn record(app: &App) -> Buf<REC> {
    let (c, mut b) = (&app.acfg, Buf::new());
    b.push(&(c.f5k as u16).to_le_bytes());
    b.push(&[c.beacon, c.power, c.path, c.digi, c.after_voice as u8, app.vals[Item::Ssid as usize]]);
    b.push(&c.custom);
    b.push(&[c.fx25, c.sound, c.symbol, c.txdelay, c.tx_level]);
    b.push(&c.comment);
    b.push(&[c.ambiguity, c.mic_e, c.telemetry as u8, c.reply]);
    b.push(&c.reply_to);
    b.push(&c.reply_text);
    b.push(&[c.text_every, c.retries, (c.f5k >> 16) as u8, c.sb_preset]);
    b.push(&c.sb);
    b
}

/// A text in a field: printable, or as `ok` has it, and nothing after its end.
fn field(t: &[u8], ok: fn(u8) -> bool) -> bool {
    let n = t.iter().position(|&b| b == 0).unwrap_or(t.len());
    t[n..].iter().all(|&b| b == 0) && t[..n].iter().all(|&b| ok(b))
}

/// The record taken, checked as Ferrite's link checks it; a shorter one (an older Console's) keeps the rest. What it is refused
/// for; nothing for one of no known length.
/// `kept`: its own, from the flash: before the receiver has had time to say that it is there.
pub(crate) fn apply(app: &mut App, r: &[u8], kept: bool) -> Result<(), &'static str> {
    if ![V1 - 1, V1, REPLY_AT, TEXT_AT, RETRIES_AT, HI_AT, REC].contains(&r.len()) {
        return Err("a record of another length");
    }
    let printable = |b: u8| (b' '..=b'~').contains(&b);
    let mut c = app.acfg;
    c.f5k = u16::from_le_bytes([r[0], r[1]]) as u32;
    (c.beacon, c.power, c.path, c.digi, c.after_voice) = (r[2], r[3], r[4], r[5], r[6] == 1);
    c.custom.copy_from_slice(&r[8..24]);
    c.fx25 = r.get(24).copied().unwrap_or(0);
    if !field(&c.custom, |_| true) || c.custom[0] != 0 && !up::path_ok(c.custom_text()) {
        return Err("custom path: one or two entries like WIDE2-2");
    }
    if r[7] > 15 || c.path as usize >= PATHS.len() || c.digi & !0x73 != 0 || c.digi >> 4 > up::DIGI_WAIT_MAX || c.power > 2 {
        return Err("SSID, path, power or digipeater out of range");
    }
    if c.smart() && !kept && !app.gps.seen {
        return Err("smart beacons need a GPS: not on the RT-880");
    }
    if !c.smart() && c.beacon >= SMART {
        return Err("beacon mode out of range");
    }
    if c.power != 0 {
        return Err("power: beacons and messages go out at Low on the RT-880");
    }
    if c.fx25 != 0 {
        return Err("FX.25: not on the RT-880");
    }
    if r.len() >= REPLY_AT {
        (c.sound, c.symbol, c.txdelay, c.tx_level) = (r[25], r[26], r[27], r[28]);
        c.comment.copy_from_slice(&r[29..69]);
        (c.ambiguity, c.mic_e, c.telemetry) = (r[69], r[70], r[71] == 1);
        if c.symbol as usize >= SYMBOLS.len() || c.sound as usize >= ferrite_core::tonegen::CHIMES.len() {
            return Err("message sound or symbol out of range");
        }
        if !(up::TXDELAY_MIN..=up::TXDELAY_MAX).contains(&c.txdelay) || c.tx_level > 2 {
            return Err("TX delay: 10-100 (in 10 ms); Deviation: 0-2");
        }
        if !field(&c.comment, printable) {
            return Err("comment: up to 40 characters");
        }
        if c.ambiguity > 4 || c.mic_e as usize >= up::MIC_E_NAMES.len() {
            return Err("ambiguity or Mic-E out of range");
        }
    }
    if r.len() >= TEXT_AT {
        c.reply = r[REPLY_AT];
        c.reply_to.copy_from_slice(&r[73..82]);
        c.reply_text.copy_from_slice(&r[82..127]);
        if c.reply & !0x31 != 0 {
            return Err("auto reply: on/off and a delay of 0-3");
        }
        if !field(&c.reply_to, |b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-' || b == b'*') {
            return Err("reply to: capitals, digits, - and *, up to 9");
        }
        if !field(&c.reply_text, printable) {
            return Err("reply: up to 45 printable characters");
        }
    }
    if r.len() >= RETRIES_AT {
        c.text_every = r[TEXT_AT];
        if c.text_every > 3 {
            return Err("text rate: 0-3 (all, every 2nd, 4th or 8th)");
        }
    }
    if r.len() >= HI_AT {
        c.retries = r[RETRIES_AT];
        if c.retries > up::RETRIES_DEFAULT {
            return Err("message retries: 0-4");
        }
    }
    if r.len() == REC {
        c.f5k |= (r[HI_AT] as u32) << 16;
        (c.sb_preset, c.sb) = (r[130], r[131..138].try_into().unwrap_or(c.sb));
        if c.sb_preset > 3 || !AprsCfg::sb_ok(&c.sb) {
            return Err("smart beacon: preset 0-3; each value in range");
        }
    } else if c.f5k == app.acfg.f5k & 0xFFFF {
        c.f5k = app.acfg.f5k;
    }
    if c.f5k != 0 {
        return Err("frequency: the region's on the RT-880");
    }
    if !c.path_ok(c.path) {
        return Err("path: no custom path is set");
    }
    (app.acfg, app.keep.now, app.full) = (c, true, true);
    app.vals[Item::Ssid as usize] = r[7];
    app.dirty = true;
    Ok(())
}
