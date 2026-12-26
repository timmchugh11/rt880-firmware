//! The crossband repeater running (Ferrite's chapter 19; docs/CROSSBAND.md): Ferrite's engine (`ferrite_core::xb`, unchanged)
//! over this radio's one receiver and its second chip, what stops it, and its page.
//!
//! BK-A listens to each side in turn; the one that opens is held, and BK-B sends it on the other band. The radio side is a
//! [`Chips`]: the radio's own only with `XB_TX_ENABLED`, the simulator's and the tests' `xbfake::Pair`. [`App::xb_step`]
//! runs once a pass of the main loop, before the app's own commands: PTT takes BK-B off the air first, then BK-A sends.
use crate::draw::*;
use crate::forms::grid_cell;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::scope::{dirty, hash};
use crate::xb::{cfg, here, power_text, sent, side, side_card, way, Card, Xb};
use crate::{tx, App, Screen};
use ferrite_app::screens::{parts, xb::DUTY_LIMIT};
use ferrite_core::msg::{XbCfg, XbLive, XB_COLS};
use ferrite_core::xb::{Cmd, Repeater};
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// How long BK-A stays on a quiet side: its retune, the squelch (105 ms at worst), Ferrite's 30 ms of a signal.
pub const TURN_MS: u32 = 150;
/// One way: how long the side that is only listened to keeps the receiver while it is heard, before a look at the other.
const DOWN_MS: u32 = 2000;

/// XB-10: the duty limit reached.
const HALF: &str = "half of 10 min used";

/// What BK-A hears on the side it was put on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Heard {
    /// Its squelch (and tone); None while that isn't known yet, just after a retune.
    pub open: Option<bool>,
    /// A signal whose tone hasn't had its time.
    pub wait: bool,
    pub dbm: i16,
}

/// A key-up of BK-B: the slot as it is sent (its `tx_f` and `tone`), Low or Mid, and how long at most (ms).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KeyUp {
    pub sl: Slot,
    pub power: u8,
    pub limit_ms: u32,
}

/// The radio side: BK-A's receiver and BK-B's transmitter.
pub trait Chips {
    /// The repeater starts: BK-B set up. Why not, if it can't be.
    fn start(&mut self) -> Result<(), &'static str>;
    /// BK-A on this slot (its number, and as it is received), the speaker on or off; what it hears.
    fn listen(&mut self, now: u32, slot: usize, sl: &Slot, loud: bool) -> Heard;
    /// BK-B on the air, BK-A receiving on; or why not, everything off again.
    fn key(&mut self, k: &KeyUp) -> Result<(), &'static str>;
    /// BK-A's audio to BK-B, or silence in the hang time.
    fn relay(&mut self, on: bool);
    /// BK-B off the air and asleep, after `id` in CW unless it is empty.
    fn unkey(&mut self, id: &[u8]);
    /// The radio side's own cut-off took BK-B off the air: why, once.
    fn cut(&mut self) -> Option<&'static str>;
}

#[derive(Clone, Copy)]
pub(crate) struct Run {
    pub rep: Repeater,
    /// The sides' slots as they were checked: another there, and it stops.
    slots: [Slot; 2],
    /// The side BK-A is on, and since when.
    side: u8,
    since: u32,
    heard: Heard,
    /// BK-B set up; on the air.
    ready: bool,
    pub on: bool,
    /// SIDE1 is held: what it receives is heard.
    pub listen: bool,
    /// A key has stopped it.
    end: bool,
    /// How long BK-B was on the air, the last [`DUTY_COLS`] half minutes, ms.
    sent: [u16; DUTY_COLS],
    col: u32,
    last: u32,
}

/// XB-10's ten minutes. (Counted here too: the engine's strip has one number a half minute, side 1's less side 2's, so
/// overs both ways within one cancel out there.)
const DUTY_COLS: usize = 20;
const COL_MS: u32 = 30_000;

impl Run {
    fn count(&mut self, now: u32) {
        if self.on {
            let ms = &mut self.sent[DUTY_COLS - 1];
            *ms = ms.saturating_add(now.wrapping_sub(self.last).min(COL_MS) as u16);
        }
        self.last = now;
        while now.wrapping_sub(self.col) >= COL_MS {
            self.col = self.col.wrapping_add(COL_MS);
            self.sent.copy_within(1.., 0);
            self.sent[DUTY_COLS - 1] = 0;
        }
    }

    /// Percent of the last ten minutes.
    fn duty(&self) -> u8 {
        let ms: u32 = self.sent.iter().map(|&x| x as u32).sum();
        (ms / (COL_MS * DUTY_COLS as u32 / 100)).min(100) as u8
    }
}

/// From the start page, its checks passed.
pub(crate) fn start(app: &mut App) {
    let c = cfg(app);
    let slots = [side(app, &c, 0), side(app, &c, 1)];
    // (one just stopped is still to be taken off the air)
    if let Some(r) = app.xb.run.first_mut().filter(|r| r.is_none()) {
        *r = Some(Run { rep: Repeater::new(c, app.now), slots, side: 0, since: app.now, heard: Heard { open: None, wait: false, dbm: -127 }, ready: false, on: false, listen: false, end: false, sent: [0; DUTY_COLS], col: app.now, last: app.now });
        (app.monitor, app.mon_held) = (0, 0);
        app.go(Screen::Repeat);
    }
}

/// XB-20.5: while it runs, any key but PTT and SIDE1 stops it, lit or dark, locked or not, and does nothing else. XB-15:
/// SIDE1 held is heard, whatever the Speaker setting. (Its squelch isn't opened as Ferrite's is: here that same squelch is
/// what keys the other band.) Not under a transmission of PTT's, whose keys are the transmit page's.
pub(crate) fn key(app: &mut App, ev: Ev) -> bool {
    let top = app.cur().s == Screen::Repeat;
    let Some(r) = app.xb.run.first_mut().and_then(|r| r.as_mut()) else { return false };
    if ev == Ev::Up(Key::Side1) {
        r.listen = false;
    }
    if !top {
        return false;
    }
    match ev {
        Ev::Down(Key::Side1) => r.listen = true,
        Ev::Down(Key::Ptt) | Ev::Up(Key::Ptt) => return false,
        Ev::Down(k) => {
            r.end = true;
            app.wake();
            app.swallow(k);
            app.back();
            app.note("Repeater stopped", "");
        }
        _ => {}
    }
    true
}

impl Xb {
    fn get(&self) -> Option<&Run> {
        self.run.first().and_then(|r| r.as_ref())
    }

    /// The slot BK-B is sending, while it is on the air.
    pub fn sending(&self) -> Option<u8> {
        let r = self.get().filter(|r| r.on)?;
        let c = r.rep.cfg;
        Some(if r.rep.from() == Some(1) { c.side1 } else { c.side2 })
    }

    /// The power it is sent with.
    pub fn power(&self) -> Option<u8> {
        self.get().filter(|r| r.on).map(|r| r.rep.cfg.power)
    }
}

impl App {
    /// For the simulator and the tests, whose second chip is made up: the repeater may start.
    #[cfg(not(target_os = "none"))]
    pub fn xb_allow(&mut self) {
        self.xb.fake = true;
    }

    /// The repeater runs (or is still to be taken off the air): the radio side's receiver is its own.
    pub fn xb_on(&self) -> bool {
        self.xb.get().is_some()
    }

    /// Its report, for the tests.
    pub fn xb_live(&self) -> Option<XbLive> {
        self.xb.get().map(|r| r.rep.live)
    }

    /// For the simulator's pictures: a past for it, as if it had been running.
    #[cfg(not(target_os = "none"))]
    pub fn xb_past(&mut self, strip: [i8; XB_COLS], run_s: u32, passes: u16, busy_s: u16) {
        if let Some(r) = self.xb.run[0].as_mut() {
            r.rep.demo_past(strip, run_s, passes, busy_s);
        }
    }

    /// One pass of the main loop while it runs.
    pub fn xb_step(&mut self, now: u32, c: &mut impl Chips) {
        let Some(mut r) = self.xb.run.first().copied().flatten() else { return };
        let was = (r.rep.live, r.heard.open);
        let why = step(self, &mut r, now, c);
        self.live_dirty |= (r.rep.live, r.heard.open) != was;
        if let Some(r0) = self.xb.run.first_mut() {
            *r0 = if why.is_some() { None } else { Some(r) };
        }
        if let Some(why) = why.filter(|w| !w.is_empty()) {
            if self.cur().s == Screen::Repeat {
                self.back();
            }
            self.pop("Repeater stopped", why);
        }
    }
}

/// BK-B off the air, if it is on: the one way out of a pass that isn't the engine's own.
fn off(r: &mut Run, c: &mut impl Chips) {
    if core::mem::take(&mut r.on) {
        c.unkey(b"");
    }
}

/// Some: it has stopped, and why (empty: a key did it, or its page was left).
fn step(app: &mut App, r: &mut Run, now: u32, c: &mut impl Chips) -> Option<&'static str> {
    let set = r.rep.cfg;
    r.count(now);
    // 1. what ends it: a key, its page left whichever way, what it was checked with changed (Console, APRS mode, ALARM)
    let end = if r.end {
        Some("")
    } else if !here(app) {
        app.note("Repeater stopped", "");
        Some("")
    } else if cfg(app) != set || [side(app, &set, 0), side(app, &set, 1)] != r.slots || app.holder().is_some() || app.antenna() {
        Some("its settings changed")
    } else if !r.ready {
        r.ready = true;
        c.start().err()
    } else {
        None
    };
    if end.is_some() {
        off(r, c);
        return end;
    }
    // 2. the radio side's own clock was first
    if let Some(why) = c.cut().filter(|_| r.on) {
        r.on = false;
        r.rep.cut(now);
        app.note("Pass cut", why);
    }
    // 3. XB-14: PTT, BK-A's own transmission. BK-B goes off the air before BK-A is keyed, and nothing is heard until it is done
    let ptt = app.by_ptt() || app.live.tx_state == 1;
    if ptt != r.rep.held() {
        off(r, c);
        r.rep.hold(ptt, now);
        r.since = now;
    }
    if ptt {
        return None;
    }
    // 4. what may end a pass in its middle: XB-10's duty, the transmitter's heat, the battery
    if r.on {
        let why = if r.duty() >= DUTY_LIMIT {
            HALF
        } else if app.over.hot {
            tx::COOLING
        } else if app.live.battery_cutoff {
            tx::BATTERY
        } else {
            ""
        };
        if !why.is_empty() {
            off(r, c);
            r.rep.cut(now);
            app.note("Pass cut", why);
        }
    }
    // 5. the side being passed on, or each in its turn
    let down = set.rx_only_side() == Some(r.side);
    let turn = if down && r.heard.open == Some(true) { DOWN_MS } else { TURN_MS };
    let to = match r.rep.from() {
        Some(from) => from,
        None if now.wrapping_sub(r.since) >= turn && !r.rep.pending(r.side) && !r.heard.wait => 1 - r.side,
        None => r.side,
    };
    if to != r.side {
        (r.side, r.since) = (to, now);
    }
    let mut sl = r.slots[to as usize];
    if set.flags & XbCfg::TONE_GATE == 0 {
        sl.rx_tone = 0;
    }
    let loud = r.listen || set.flags & XbCfg::SPEAKER != 0 && set.rx_only_side().is_none_or(|s| s == to);
    r.heard = c.listen(now, [set.side1, set.side2][to as usize] as usize, &sl, loud);
    r.rep.set_rssi(r.heard.dbm);
    let mut heard = [None; 2];
    heard[to as usize] = r.heard.open;
    // 6. the engine
    let cmd = r.rep.tick(now, heard);
    r.rep.live.duty = r.duty();
    match cmd {
        Some(Cmd::Key { from }) => {
            let to = 1 - from;
            let sl = sent(app, &set, to);
            let slot = [set.side1, set.side2][to as usize] as usize;
            // Ferrite's checks at PTT, on what is about to be sent
            let no = if r.duty() >= DUTY_LIMIT { Some(HALF) } else { tx::refusal_at(app, slot, sl, false).map(|x| x.0) };
            let limit_ms = r.rep.timeout_ms() + 2000;
            match no.map_or_else(|| c.key(&KeyUp { sl, power: set.power, limit_ms }), Err) {
                Ok(()) => r.on = true,
                Err(why) => {
                    r.rep.refused(now);
                    app.note("No pass", why);
                }
            }
        }
        Some(Cmd::Unkey { id }) => {
            if core::mem::take(&mut r.on) {
                c.unkey(if id { app.call() } else { b"" });
            }
        }
        Some(Cmd::Drop) => c.relay(false),
        Some(Cmd::Reopen) => c.relay(true),
        None => {}
    }
    None
}

/// The page's four cells (XB-17).
fn cells(c: &XbCfg, x: &XbLive) -> [Buf<16>; 4] {
    let mut v = [const { Buf::<16>::new() }; 4];
    let _ = uwrite!(v[0], "{} \u{b7} {} min", x.passes, x.busy_s / 60);
    let _ = uwrite!(v[1], "{}% of {}%", x.duty, DUTY_LIMIT);
    if c.flags & XbCfg::ID != 0 {
        let _ = uwrite!(v[2], "CW in {} min", x.next_id_s.div_ceil(60));
    } else {
        v[2].push(b"Off");
    }
    if matches!(x.state, 1 | 2) {
        v[3].push(b"now");
    } else if x.last_dir != 0 {
        v[3] = ago_text(x.idle_s as u32);
    } else {
        v[3].push(b"none yet");
    }
    v
}

/// "A > B" with a drawn arrow; its width.
fn from_to(lcd: &mut impl Panel, x: i32, base: i32, from: u8, to: u8, c: u16, bg: u16) -> i32 {
    let mut px = x + lcd.text4_rows(x, base, &[b'A' + from, b' '], &UI_12B, c, bg, base - 13, base + 4);
    lcd.fill(px, base - 13, 14, 17, bg);
    parts::arrow(lcd, px, base - 4, 12, 3, c);
    px += 14;
    px + lcd.text4_rows(px, base, &[b' ', b'A' + to], &UI_12B, c, bg, base - 13, base + 4) - x
}

/// The last 30 minutes (XB-16): side 1 to 2 above the line, 2 to 1 below; this pass red.
fn strip(lcd: &mut AnyPanel<'_>, x: &XbLive, s: [u8; 2], passing: bool) {
    let (y, h) = (146, 60);
    canvas::banded(lcd, 6, y, 228, h, BG, |lcd| {
        lcd.fill_r(6, y, 228, h, 3, SURFACE);
        from_to(lcd, 12, y + 13, s[0], s[1], SUB, SURFACE);
        w::field(lcd, 150, 78, y + 2, y + 16, y + 13, b"Last 30 min", &w::st(&UI_12, SUB, SURFACE, Align::Right));
        from_to(lcd, 12, y + h - 4, s[1], s[0], SUB, SURFACE);
        w::field(lcd, 150, 78, y + h - 16, y + h - 1, y + h - 4, b"now", &w::st(&UI_12, SUB, SURFACE, Align::Right));
        let mid = y + h / 2;
        lcd.fill(12, mid, 216, 1, LINE);
        for (i, &v) in x.strip.iter().enumerate().filter(|(_, v)| **v != 0) {
            let bx = 13 + i as i32 * 216 / XB_COLS as i32;
            let bh = (v.unsigned_abs() as i32 * 14 / 30).clamp(3, 14);
            let (y, slot) = if v > 0 { (mid - bh, s[0]) } else { (mid + 1, s[1]) };
            lcd.fill(bx, y, 3, bh, if i == XB_COLS - 1 && passing { RED } else { w::slot_colour(slot) });
        }
    });
}

/// Ferrite's drawing (ui/rt950/xb.rs render_running), each part when what it shows has changed.
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let Some(r) = app.xb.get() else { return };
    let (c, x) = (r.rep.cfg, r.rep.live);
    if d == Draw::Full {
        crate::scope::all_dirty(app);
    }
    let passing = matches!(x.state, 1 | 2);
    let s = [c.side1, c.side2];
    let (inp, outp) = if x.state == 2 { (1, 0) } else { (0, 1) };
    // READY and how long it has run, or PASSING A > B and how long this pass has
    let mut t = Buf::<16>::new();
    if passing {
        mmss(&mut t, x.pass_s as u32);
    } else {
        let m = x.run_s / 60;
        let _ = uwrite!(t, "{}h {}m", m / 60, m % 60);
    }
    if dirty(app, 0, hash(&[&[x.state], t.as_bytes()])) {
        let (border, fill) = if passing { (GREEN, SURFACE) } else { (LINE, SURFACE) };
        canvas::banded(lcd, 6, 25, 228, 22, BG, |lcd| {
            lcd.fill_r(6, 25, 228, 22, 2, fill);
            lcd.frame_r(6, 25, 228, 22, 2, border);
            parts::dot(lcd, 14, 32, 7, if passing { RED } else { GREEN }, fill);
            if passing {
                let wd = lcd.text4_rows(26, 41, b"PASSING ", &UI_12B, GREEN, fill, 27, 46);
                from_to(lcd, 26 + wd, 41, s[inp], s[outp], GREEN, fill);
            } else {
                let wd = lcd.text4_rows(26, 41, b"READY ", &UI_12B, TEXT, fill, 27, 46);
                let state: &[u8] = match x.state {
                    3 => b"hang",
                    4 => b"timed out",
                    _ if c.one_way() => b"listening",
                    _ => b"listening both",
                };
                lcd.text4_rows(26 + wd, 41, state, &UI_12, SUB, fill, 27, 46);
            }
            w::field(lcd, 180, 48, 27, 45, 41, t.as_bytes(), &w::st(&UI_12, TEXT, fill, Align::Right));
        });
    }
    // the sides: IN with its signal and OUT with its power while passing, what opens each while not
    let lit = (w::meter_level(x.rssi) as u32 * 8 / 20) as u8;
    for i in 0..2usize {
        let (is_in, is_out) = (passing && i == inp, passing && i == outp);
        let is_rx = !passing && c.rx_only_side() == Some(i as u8) && r.side as usize == i && r.heard.open == Some(true);
        let sl = r.slots[i];
        let f = if is_out && c.one_way() { sl.tx_f() } else { sl.f };
        let on = if is_in || is_rx { lit } else { 0 };
        let tag: (&[u8], u16) = if is_in { (b"IN", GREEN) } else if is_out { (b"OUT", RED) } else if is_rx { (b"RX", GREEN) } else { (b"", LINE) };
        if !dirty(app, 1 + i, hash(&[&[x.state, on], tag.0])) {
            continue;
        }
        let mut last = Buf::<16>::new();
        if tag.0.is_empty() {
            if c.flags & XbCfg::TONE_GATE == 0 || sl.rx_tone == 0 {
                last.push(b"on carrier");
            } else if sl.rx_tone == sl.tone {
                last.push(b"on its tone");
            } else {
                last.push(b"needs ");
                last.push(tone_text(sl.rx_tone).as_bytes());
            }
        }
        let px = 6 + i as i32 * 124;
        side_card(lcd, &Card { x: px, y: 53, slot: s[i], f, tone: sl.tone, border: tag.1, fill: SURFACE, tag, last: last.as_bytes() });
        let (y, base) = (109, 118);
        if is_in || is_rx {
            lcd.text4_rows(px + 6, base, b"S", &UI_12, SUB, SURFACE, y, y + 12);
            parts::segs(lcd, px + 18, y + 3, 8, on, 6, 8, 6, GREEN, SURFACE);
        } else if is_out {
            lcd.text4_rows(px + 6, base, power_text(&c).as_bytes(), &UI_12, SUB, SURFACE, y, y + 12);
        }
    }
    if dirty(app, 3, hash(&[&[x.state]])) {
        way(lcd, 82, if passing { x.state } else { c.dir() }, if passing { GREEN } else { SUB });
    }
    // this pass against its time-out (XB-9), or the last one
    let v = cells(&c, &x);
    let mut line = Buf::<40>::new();
    if passing {
        mmss(&mut line, x.pass_s as u32);
        line.push(b" / ");
        mmss(&mut line, r.rep.timeout_ms() / 1000);
    } else if x.last_dir != 0 {
        line.push(b", ");
        line.push(v[3].as_bytes());
        line.push(b", ");
        mmss(&mut line, x.pass_s as u32);
    } else {
        line.push(b"No passes yet");
    }
    if dirty(app, 4, hash(&[&[passing as u8, x.last_dir], line.as_bytes()])) {
        canvas::banded(lcd, 0, 127, 240, 17, BG, |lcd| {
            if passing {
                w::field(lcd, 8, 50, 127, 144, 140, b"Timeout", &w::st(&UI_12, SUB, BG, Align::Left));
                parts::bar(lcd, 60, 132, 88, 6, x.pass_s as u32, r.rep.timeout_ms() / 1000, SUB, BG);
                w::field(lcd, 150, 82, 127, 144, 140, line.as_bytes(), &w::st(&UI_12, TEXT, BG, Align::Right));
                return;
            }
            let mut at = 8;
            if x.last_dir != 0 {
                at += lcd.text4_rows(at, 140, b"Last ", &UI_12, SUB, BG, 127, 144);
                let (a, b) = if x.last_dir == 2 { (s[1], s[0]) } else { (s[0], s[1]) };
                at += from_to(lcd, at, 140, a, b, SUB, BG);
            }
            lcd.text4_rows(at, 140, line.as_bytes(), &UI_12, SUB, BG, 127, 144);
        });
    }
    let bars = x.strip.map(|v| v as u8);
    if dirty(app, 5, hash(&[&bars, &[passing as u8]])) {
        strip(lcd, &x, s, passing);
    }
    const CELLS: [&[u8]; 4] = [b"Passes", b"Duty, 10 min", b"Next ID", b"Last pass"];
    for (i, (l, v)) in CELLS.iter().zip(&v).enumerate() {
        if dirty(app, 6 + i, hash(&[v.as_bytes()])) {
            grid_cell(lcd, 6 + (i as i32 % 2) * 116, 210 + (i as i32 / 2) * 34, 112, 30, l, v.as_bytes(), false, false);
        }
    }
}
