//! FM broadcast on the SI4732: what is only logic of the radio side, so the tests can run it (what RDS says of the station
//! playing, the chip's seek), the seek as home asks for it, and the sleep timer.
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{App, Note};
use ferrite_ui::text::Buf;
use si4732::rds::Rds;
use si4732::{prop, Error, Si4732, Tune};
use uradio_bus::{Delay, I2c};

/// The station playing, from its RDS (Ferrite's decoder), with what is shown of it: the name once all of it is in, and the
/// radio text by Ferrite's rule (BCR-30): a text once all of it is in, and until the next is whole (the station changed
/// it: its A/B flag) the last one stays. New at each tuning.
pub struct Station {
    rds: Rds,
    /// The station name and the radio text shown; 0s none.
    pub ps: [u8; 8],
    pub rt: [u8; 64],
}

impl Station {
    pub const NEW: Station = Station { rds: Rds::init(), ps: [0; 8], rt: [0; 64] };

    /// A group from the chip. Blocks it couldn't correct are left out by the decoder.
    pub fn group(&mut self, g: &si4732::Group) {
        let [a, b, c, d] = g.blocks;
        self.rds.feed(a, b, c, d, g.errors);
        if self.rds.ps_complete() {
            self.ps = self.rds.ps;
        }
        if self.rds.rt_complete() {
            self.rt = self.rds.rt;
        }
    }
}

/// A seek asked for: its number (1 to 255; another one is another seek), up or down, the band and the channels' spacing
/// (10 kHz; below 30 MHz kHz).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ask {
    pub n: u8,
    pub up: bool,
    pub lo: u16,
    pub hi: u16,
    pub spacing: u16,
}

/// How often the chip is asked (Ferrite's).
const POLL_MS: u32 = 20;

/// The chip's own seek (BCR-25), a step at a time: begun, then asked whether it has landed; nothing waits for it.
pub struct Seek {
    /// The one running (its number, 1 up; 0 none).
    on: u8,
    polled: u32,
    /// The last one that ended by itself: its number, and the station it landed on (as its band; 0 none).
    pub done: (u8, u16),
}

/// What a step says of the chip.
pub enum At {
    /// No seek: it plays.
    Rest,
    /// One begins; one runs: nothing else may be sent to the chip (AN332: not before the seek is complete).
    Begun,
    Running,
    /// One landed here, tuned.
    Landed(Tune),
    /// One was stopped, or found nothing: what was playing is to be tuned again.
    Lost,
}

impl Seek {
    pub const NEW: Seek = Seek { on: 0, polled: 0, done: (0, 0) };

    pub fn running(&self) -> bool {
        self.on != 0
    }

    /// The chip was turned off.
    pub fn off(&mut self) {
        self.on = 0;
    }

    pub fn step<B: I2c>(&mut self, chip: &mut Si4732<B>, now: u32, ask: Option<Ask>, d: &mut impl Delay) -> Result<At, Error> {
        if self.on == 0 {
            return match ask {
                Some(a) if self.done.0 != a.n => {
                    // quiet, as between stations; its volume comes back once it has landed
                    chip.volume(0, d)?;
                    if chip.mode() == Some(si4732::Mode::Am) {
                        // HF-31: in kHz, to the band's ends and not round them
                        chip.am_seek_band(a.lo, a.hi, d)?;
                        chip.set_property(prop::AM_SEEK_FREQ_SPACING, a.spacing, d)?;
                        chip.seek_start(a.up, false, d)?;
                        (self.on, self.polled) = (a.n, now);
                        return Ok(At::Begun);
                    }
                    // the band and the spacing are Ferrite's; what makes a station stays the chip's own (AN332's defaults:
                    // SNR 3 dB, 20 dBuV and up, properties 0x1403 and 0x1404), as Ferrite leaves it
                    chip.set_property(prop::FM_SEEK_BAND_BOTTOM, a.lo, d)?;
                    chip.set_property(prop::FM_SEEK_BAND_TOP, a.hi, d)?;
                    chip.set_property(prop::FM_SEEK_FREQ_SPACING, a.spacing, d)?;
                    chip.seek_start(a.up, true, d)?;
                    (self.on, self.polled) = (a.n, now);
                    Ok(At::Begun)
                }
                _ => Ok(At::Rest),
            };
        }
        if ask.is_none_or(|a| a.n != self.on) {
            self.on = 0;
            chip.seek_cancel(d)?;
            return Ok(At::Lost);
        }
        if now.wrapping_sub(self.polled) < POLL_MS {
            return Ok(At::Running);
        }
        self.polled = now;
        let Some(t) = chip.tune_poll(d)? else { return Ok(At::Running) };
        self.done = (self.on, if t.valid { t.freq } else { 0 });
        self.on = 0;
        Ok(if t.valid { At::Landed(t) } else { At::Lost })
    }
}

/// BCR-32: the broadcast's gain (0 2 6 2): 0 automatic, as the chip starts, or fixed at 1 (the most) to 10.
pub struct Gain {
    pub want: u8,
    has: u8,
}

impl Gain {
    pub const NEW: Gain = Gain { want: 0, has: 0 };

    /// The chip was turned off.
    pub fn off(&mut self) {
        self.has = 0;
    }

    /// The chip told, where it hasn't been. If it doesn't take it the broadcast plays on, and it is told again next time.
    pub fn step<B: I2c>(&mut self, chip: &mut Si4732<B>, d: &mut impl Delay) {
        if self.want != self.has && chip.agc(ferrite_core::msg::SiOpts::agc_index(self.want, 26), d).is_ok() {
            self.has = self.want;
        }
    }
}

/// The seek on home: one runs (`on`) from `f`, or landed there at `t`.
#[derive(Clone, Copy)]
pub(crate) struct Seeking {
    pub on: bool,
    pub up: bool,
    n: u8,
    slot: u8,
    f: Freq10,
    t: u32,
}

/// After a landing UP and DOWN seek on to the next station for this long; then they tune again.
const ON_MS: u32 = 5000;
/// A seek that never lands ends: round 87.5-108 MHz by 50 kHz is 411 channels of at most 60 ms (AN332's tSTC), 25 s.
const GIVE_UP_MS: u32 = 30_000;

impl Seeking {
    pub const NEW: Seeking = Seeking { on: false, up: true, n: 0, slot: 0, f: 0, t: 0 };
}

/// The active slot is a broadcast on its VFO: UP and DOWN tune it by the FM step (0 2 6 1), and it seeks.
pub(crate) fn vfo(app: &App) -> bool {
    let s = &app.slots[app.active as usize];
    s.mode == 6 && s.chan.is_none() && si_receives(s.f, 6)
}

/// The broadcast receiver is the active slot's, and on.
pub(crate) fn on(app: &App) -> bool {
    let s = &app.slots[app.active as usize];
    s.mode == 6 && si_receives(s.f, 6) && app.off & 1 << app.active == 0 && app.scoping().is_none() && app.counting().is_none()
}

/// That slot is where the seek was, or landed.
fn there(app: &App) -> bool {
    let s = &app.seek;
    (app.hf.on || vfo(app) && on(app)) && app.active == s.slot && app.slots[s.slot as usize].f == s.f
}

/// UP and DOWN are the seek's: while it runs, and shortly after a landing.
pub(crate) fn arrows(app: &App) -> bool {
    app.seek.on || app.seek.f != 0 && app.now.wrapping_sub(app.seek.t) < ON_MS && there(app)
}

/// BCR-25: to the next station up or down, round the band's ends. On its VFO, as on Ferrite.
pub(crate) fn start(app: &mut App, up: bool) {
    let a = app.active;
    if app.off & 1 << a != 0 {
        return app.off_refuse(a);
    }
    if !vfo(app) {
        return app.note("Seek is for the VFO", "hold * for it");
    }
    if app.seek.on && app.seek.up == up {
        return;
    }
    seek(app, up);
}

/// A seek begun on the active slot (HF mode's too: HF-31).
pub(crate) fn seek(app: &mut App, up: bool) {
    let a = app.active;
    app.seek = Seeking { on: true, up, n: app.seek.n % 255 + 1, slot: a, f: app.slots[a as usize].f, t: app.now };
    app.part = true;
}

/// Stopped: the slot is still on the station it began from.
pub(crate) fn stop(app: &mut App) {
    (app.seek.on, app.seek.f) = (false, 0);
    app.part = true;
}

/// For the radio side: the seek to run. Ferrite's band (BCR-21: 87.5-108 MHz, 76-95 in Japan), out to all the chip's from a
/// station outside it, by the FM step.
pub(crate) fn ask(app: &App) -> Option<Ask> {
    let s = &app.seek;
    if !s.on || !there(app) {
        return None;
    }
    if app.hf.on {
        // HF-31, HF-34: the SI4732's AM, by the band's channels: 9 or 10 kHz on medium wave, 9 below, 5 above
        let am = ferrite_core::msg::SiOpts { flags: if app.set.region().is_none_or(|r| r.americas()) { 0 } else { ferrite_core::msg::SiOpts::MW_9K }, ..Default::default() };
        return Some(Ask { n: s.n, up: s.up, lo: 150, hi: 18_000, spacing: am.am_space((s.f / 100) as u16) });
    }
    let (lo, hi) = ferrite_app::bcast::band(app.set.region());
    let (lo, hi) = if (lo..=hi).contains(&s.f) { (lo, hi) } else { ferrite_app::bcast::WFM_BAND };
    Some(Ask { n: s.n, up: s.up, lo: (lo / 1000) as u16, hi: (hi / 1000) as u16, spacing: (step(app) / 1000) as u16 })
}

/// 0 2 6 1, the FM step (10 Hz).
pub(crate) fn step(app: &App) -> u32 {
    ferrite_app::settings::FM_STEPS[app.vals[Item::FmStep as usize] as usize % 3].0 as u32 * 1000
}

/// BCR-5, the sleep timer (0 2 6 4): since when the broadcast has played, the setting then, and its last minute said.
#[derive(Clone, Copy)]
pub(crate) struct Sleep {
    since: u32,
    set: u8,
    said: bool,
}

impl Sleep {
    pub const NEW: Sleep = Sleep { since: 0, set: 0, said: false };
}

const LAST_MS: u32 = 60_000;

/// The whole time again.
fn again(app: &mut App) {
    if app.sleep.said {
        (app.toast, app.hints_dirty) = (None, true);
    }
    app.sleep = Sleep { since: app.now, set: app.vals[Item::FmSleep as usize], said: false };
}

/// Its time up, the broadcast's slot is muted (Ferrite's quick mute: \* plays it again, for the whole time). It counts while
/// the slot plays, from when it was set; never while keyed. Its last minute is said (Ferrite's isn't): on a screen that
/// receiving may light (0 7 4 4), lit for it.
fn sleep(app: &mut App) {
    let bit = 1 << app.active;
    let set = app.vals[Item::FmSleep as usize];
    if set == 0 || set != app.sleep.set || !on(app) || app.mute & bit != 0 || app.tx_since.is_some() {
        return again(app);
    }
    let time = ferrite_app::settings::SLEEP_TIMES[set as usize % 7] as u32 * 60_000;
    let left = time.saturating_sub(app.now.wrapping_sub(app.sleep.since));
    if left == 0 {
        again(app);
        app.mute |= bit;
        app.part = true;
        app.note("Sleep timer", "broadcast muted");
    } else if left <= LAST_MS && !app.sleep.said {
        app.sleep.said = true;
        app.light();
        app.toast = Some(Note { head: Buf::from(b"Sleep in 1 min"), body: Buf::from(b"any key: play on"), until: app.now.wrapping_add(left) });
        app.toast_drawn = false;
    }
}

/// In its last minute a key starts the time again, and does nothing else (PTT does).
pub(crate) fn play_on(app: &mut App, ev: Ev) -> bool {
    match ev {
        Ev::Down(k) if app.sleep.said && k != Key::Ptt => {
            again(app);
            app.swallow(k);
            app.note("Sleep timer", "starts again");
            true
        }
        _ => false,
    }
}

pub(crate) fn tick(app: &mut App) {
    sleep(app);
    let s = app.seek;
    if !s.on {
        return;
    }
    if !there(app) {
        return stop(app); // tuned elsewhere meanwhile: typed, from Console, another slot
    }
    let (n, f) = app.live.sought;
    let unit = if app.hf.on { 100 } else { 1000 };
    let to = if n == s.n {
        f as Freq10 * unit
    } else if app.now.wrapping_sub(s.t) >= GIVE_UP_MS {
        0
    } else {
        return;
    };
    stop(app);
    if to == 0 || to / unit == s.f / unit {
        app.note("No station found", "");
    } else {
        app.slots[s.slot as usize].f = to;
        (app.seek.f, app.seek.t) = (to, app.now);
    }
}
