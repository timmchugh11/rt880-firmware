//! Low Power Mode (MENU 0 7 7 2 and 3, PWR-24: Ferrite's lpm.rs) and auto power off (0 7 8, PWR-17).
//!
//! **Low Power Mode** is what receives and transmits on one slot, and nothing else, without touching a stored setting: no
//! watch, no scan, no APRS mode, no band scope, counter or tone search; the active slot (a broadcast or HF one gives way to
//! A) at Battery Save's longest sleep; the screen's light at a quarter at most, the key light off. In by On, or by Auto below
//! its battery level; out by holding SIDE1 + SIDE2 for a second, by Off, or, when Auto put it in, by itself at 80 % (the
//! charger). Home is Ferrite's own for it (lowhome.rs). Its slower core isn't here (the core sleeps between ticks).
//!
//! **Auto power off:** this radio can't switch its own supply off, as far as is known: the receivers, the audio and every
//! light go off until a key is pressed, and it starts as from power on (the radio side's `switch_off`).
use crate::{home, scan, App, Cmd, Screen};
use ferrite_app::lpm::{AUTO_OFF_PCT, AUTO_REARM, LPM_COMBO_MS};
use ferrite_app::settings::AUTO_OFF_TIMES;

/// In the mode now; Auto was left by the keys, and waits for the battery; the warning before switching off is out; Auto put it
/// in.
const ON: u8 = 1;
const HELD: u8 = 2;
const WARNED: u8 = 4;
const AUTO: u8 = 8;
/// The mode's own home is what is on the screen; the active slot was received the last time.
const SHOWN: u8 = 16;
const RX: u8 = 32;
/// What going in or out leaves as it is.
const KEPT: u8 = WARNED | SHOWN | RX;
const WARN_MS: u32 = 10_000;

pub(crate) struct Power {
    bits: u8,
    /// PWR-24.8: the slot heard last and its strongest, in -dBm, and when that ended.
    slot: u8,
    peak: u8,
    /// The second home was drawn in.
    sec: u8,
    heard: u32,
    /// SIDE1 and SIDE2 both down since then (0: they aren't).
    both: u32,
    /// The last that keeps it on besides a key: something received or sent, somebody listening at the cable's other end.
    pub awake: u32,
}

impl Power {
    pub(crate) const NEW: Power = Power { bits: 0, slot: 0, peak: 0, sec: 0, heard: 0, both: 0, awake: 0 };

    /// 0 7 7 2 set: Auto looks at the battery from now, whatever the keys have left (Ferrite's `set_lpm_mode`).
    pub(crate) fn chosen(&mut self) {
        self.bits &= !HELD;
    }
}

impl App {
    /// PWR-24: in Low Power Mode now.
    pub fn low_power(&self) -> bool {
        self.power.bits & ON != 0
    }

    /// How long SIDE1 and SIDE2 have been held to leave the mode.
    pub(crate) fn leaving(&self) -> Option<u32> {
        (self.low_power() && self.power.both != 0).then(|| self.now.wrapping_sub(self.power.both))
    }

    /// The last reception on the active slot: seconds since its end, and its strongest.
    pub(crate) fn heard_last(&self) -> Option<(u32, i16)> {
        let p = &self.power;
        (p.heard != 0 && p.slot == self.active).then(|| (self.now.wrapping_sub(p.heard) / 1000, -(p.peak as i16)))
    }

    /// Whether home is the mode's own now; when that changes everything is drawn again.
    pub(crate) fn low_home(&mut self) -> bool {
        let on = self.low_power() && self.cur().s == Screen::Home && crate::overlay::ready_for(self, &crate::overlay::Work::LowHome);
        if on != (self.power.bits & SHOWN != 0) {
            self.power.bits ^= SHOWN;
            self.full = true;
        }
        on
    }

    /// Battery Save's level as the receiver has it.
    pub fn save_level(&self) -> u8 {
        if self.low_power() { 3 } else { self.vals[crate::Item::BattSave as usize] }
    }

    /// PWR-24.4: what the mode doesn't do says so, and the way out. True when refused.
    pub(crate) fn low_refuse(&mut self) -> bool {
        if self.low_power() {
            self.note("Low Power Mode", "hold SIDE1+2: off");
        }
        self.low_power()
    }
}

/// In or out; `keys`: by SIDE1 + SIDE2 (On is Off then, and Auto waits).
fn switch(app: &mut App, on: bool, keys: bool) {
    app.power.bits = app.power.bits & KEPT | if on { ON | if app.set.lpm == 2 { AUTO } else { 0 } } else if keys { HELD } else { 0 };
    app.power.both = 0;
    if keys && app.set.lpm == 1 {
        (app.set.lpm, app.dirty) = (0, true);
    }
    if on {
        if app.scan.on {
            scan::stop(app);
        }
        let sl = app.slots[app.active as usize];
        if !app.hf.on && (sl.hf() || sl.mode == 6) {
            home::to_slot(app, 0);
        }
        app.home();
    }
    crate::msgs::hold_c(app); // (what it says of APRS mode gives way to this)
    app.full = true;
    app.note("Low Power Mode", if on { "hold SIDE1+2: off" } else { "off" });
}

/// Each pass.
#[inline(never)]
pub(crate) fn tick(app: &mut App) {
    let (now, on, l) = (app.now, app.low_power(), &app.live);
    if app.on_air() || l.listening || l.rx.iter().any(|&r| r) {
        app.power.awake = now;
    }
    let (a, p) = (app.active, &mut app.power);
    if l.rx[a as usize] {
        let v = l.rssi[a as usize].clamp(-255, 0).unsigned_abs() as u8;
        p.peak = if p.bits & RX != 0 && p.slot == a { p.peak.min(v) } else { v };
        (p.bits, p.slot, p.heard) = (p.bits | RX, a, now.max(1));
    } else {
        p.bits &= !RX;
    }
    // (its own home: the time since that, and the box that fills)
    let sec = (now / 1000) as u8;
    if on && (sec != p.sec || p.both != 0) && app.depth == 1 {
        (p.sec, app.live_dirty) = (sec, true);
    }
    if !app.on_air() {
        let (b, below) = (l.battery_pct, app.set.lpm_below);
        if b >= below.saturating_add(AUTO_REARM) {
            app.power.bits &= !HELD;
        }
        let want = match app.set.lpm {
            1 => true,
            2 if l.battery_settling => on,
            2 if app.power.bits & AUTO != 0 => b < AUTO_OFF_PCT,
            2 => app.power.bits & HELD == 0 && b < below,
            _ => false,
        };
        if want != on {
            return switch(app, want, false);
        }
    }
    if on && app.side_down == [true; 2] {
        // (their own uses, the monitor and the counter, don't happen)
        app.side_used = [true; 2];
        if app.power.both == 0 {
            app.power.both = now.max(1);
        } else if now.wrapping_sub(app.power.both) >= LPM_COMBO_MS {
            return switch(app, false, true);
        }
    } else {
        app.power.both = 0;
    }
    let off = AUTO_OFF_TIMES[app.set.auto_off as usize % AUTO_OFF_TIMES.len()] as u32 * 60_000;
    let idle = now.wrapping_sub(app.power.awake).min(now.wrapping_sub(app.lights.input));
    if off == 0 || idle + WARN_MS < off {
        app.power.bits &= !WARNED;
    } else if idle >= off {
        app.power.awake = now; // (asked once)
        app.save_now();
        app.push(Cmd::Off);
    } else if app.power.bits & WARNED == 0 {
        app.power.bits |= WARNED;
        app.lights.seen = now; // lit, to be seen
        app.note("Off in 10 s", "press a key");
    }
}
