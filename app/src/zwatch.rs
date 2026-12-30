//! Zone watch (v0.60, Watch "Zones"; nicFW's group multiwatch): every channel in the zones the three slots are on, one
//! after another. The first with a signal opens the squelch and its slot's card goes to that channel, so what is
//! shown is what is heard; quiet for STAY_MS, the slot goes back to its own channel. PTT is as ever the active slot's,
//! on the channel its card shows. Channels marked Skip are left out, and muted and off slots.
//!
//! One look a frequency: an untoned channel hears whatever is there, so the others on its frequency are left out (a
//! PMR zone of tones: 39 channels, one frequency). A slot's own channel is always its own; the rest of a zone two slots share
//! is the active slot's, else the next one's.
//!
//! What is listened with isn't what is answered on: a call on the frequency of a slot's own channel is that slot's,
//! whichever channel heard it, and the slot stays on its own, with its tones, shift and power for PTT. Only a call on
//! another frequency takes the slot along, to the channel that heard it, which its card then shows. A channel chosen by
//! hand meanwhile, the one heard too, is the slot's own from then on ([`crate::chans::tune`]).
use crate::model::*;
use crate::{App, Cmd};
use ferrite_app::chan::FLAG_SKIP;

/// The channels a slot's zone brings at most.
pub const MAX: usize = 64;
/// How long a slot stays on what it heard once that has gone quiet (time to answer), then back to its own.
pub const STAY_MS: u32 = 10_000;
/// In a list: the slot itself, on a frequency of its own.
const OWN: u16 = 0xFFFF;

/// What the lists were made from: the slots' own channels, the active slot, the muted and off slots, the store.
type Of = ([Option<u16>; SLOTS], u8, u8, u32);

pub(crate) struct ZoneWatch {
    list: [[u16; MAX]; SLOTS],
    len: [u8; SLOTS],
    pub of: Option<Of>,
    /// Where the round is, and the frequency last looked at.
    slot: u8,
    pos: u8,
    last_f: Freq10,
    /// A slot that went to a channel heard: as it was, the channel, and when that was last receiving.
    pub back: [Option<Slot>; SLOTS],
    heard: [u16; SLOTS],
    at: [u32; SLOTS],
}

impl ZoneWatch {
    pub(crate) const fn new() -> Self {
        ZoneWatch { list: [[0; MAX]; SLOTS], len: [0; SLOTS], of: None, slot: 0, pos: 0, last_f: 0, back: [None; SLOTS], heard: [0; SLOTS], at: [0; SLOTS] }
    }

    /// How many channels a round looks at.
    pub(crate) fn total(&self) -> u16 {
        self.len.iter().map(|&n| n as u16).sum()
    }
}

/// BK-A receives it with a squelch: not the broadcast receiver's, not SSB or CW.
fn listens(f: Freq10, mode: u8) -> bool {
    f >= 3_000_000 && !matches!(mode, 3..=6)
}

/// The lists made again if anything they come from has changed. (Its own stack frame, 1.5 KB, only while it runs: the
/// main loop's stays as it was for the drawing.)
#[inline(never)]
fn refresh(app: &mut App) {
    let own = |k: usize| app.zw.back[k].map_or(app.slots[k].chan, |b| b.chan);
    let of: Of = ([own(0), own(1), own(2)], app.active, app.mute | app.off, app.store.versions()[0]);
    if app.zw.of == Some(of) {
        return;
    }
    let a = app.active as usize;
    let order = [a, (a + 1) % SLOTS, (a + 2) % SLOTS];
    let on = |k: usize| of.2 & 1 << k == 0;
    let mut zones = [None; SLOTS];
    // (frequency, receive tone) of each channel kept, by slot
    let mut kept = [[(0u32, 0u16); MAX]; SLOTS];
    let zw = &mut app.zw;
    zw.len = [0; SLOTS];
    // each slot's own channel first: a call there is its card's, whichever slot brings the zone
    for k in order.into_iter().filter(|&k| on(k)) {
        match of.0[k].and_then(|n| app.store.get(n)) {
            Some(c) => {
                zones[k] = (c.zone < app.store.zones()).then_some(c.zone); // in no zone: itself alone
                add(zw, &mut kept, k, &c);
            }
            None => (zw.list[k][0], zw.len[k]) = (OWN, 1),
        }
    }
    for (i, &k) in order.iter().enumerate() {
        let Some(z) = zones[k] else { continue };
        if order[..i].iter().any(|&j| zones[j] == Some(z)) {
            continue;
        }
        for x in app.store.in_zone(z).filter(|x| x.flags & FLAG_SKIP == 0) {
            add(zw, &mut kept, k, &x);
        }
    }
    (app.zw.of, app.zw.slot, app.zw.pos, app.zw.last_f) = (Some(of), a as u8, 0, 0);
}

/// Channel `c` onto slot `k`'s list, unless one there (on any slot's) hears its frequency already.
fn add(zw: &mut ZoneWatch, kept: &mut [[(Freq10, u16); MAX]; SLOTS], k: usize, c: &ferrite_app::chan::Channel) {
    let (f, t) = (c.cfg.rx_of(c.rx), c.cfg.heard_tone());
    if !listens(f, crate::chans::mode_on(c)) || kept.iter().flatten().any(|x| x.0 == f && (x.1 == 0 || x.1 == t)) {
        return;
    }
    let mut n = zw.len[k] as usize;
    if t == 0 {
        // it hears the toned ones before it on its frequency
        let mut m = 0;
        for i in 0..n {
            if kept[k][i].0 != f {
                (kept[k][m], zw.list[k][m]) = (kept[k][i], zw.list[k][i]);
                m += 1;
            }
        }
        kept[k][m..n].fill((0, 0));
        n = m;
    }
    if n < MAX {
        (kept[k][n], zw.list[k][n]) = ((f, t), c.num);
        n += 1;
    }
    zw.len[k] = n as u8;
}

/// The next look: its slot, and that slot as it would be on the channel. `carrier`: the last look found one (without
/// its tone); without one, the other channels on that frequency are passed.
pub(crate) fn next(app: &mut App, carrier: bool) -> Option<(usize, Slot)> {
    refresh(app);
    for _ in 0..app.zw.total() as usize + SLOTS {
        let (k, p) = (app.zw.slot as usize, app.zw.pos as usize);
        if p >= app.zw.len[k] as usize {
            (app.zw.slot, app.zw.pos) = ((k as u8 + 1) % SLOTS as u8, 0);
            continue;
        }
        app.zw.pos += 1;
        let (k, sl) = match app.zw.list[k][p] {
            OWN => (k, app.slots[k].air()),
            n => match app.store.get(n) {
                Some(c) => {
                    let k = whose(app, k, c.cfg.rx_of(c.rx));
                    (k, crate::chans::slot_on(&app.slots[k], app.own_sq[k], &c).air())
                }
                None => continue,
            },
        };
        if !listens(sl.f, sl.mode) || p > 0 && !carrier && sl.f == app.zw.last_f {
            continue;
        }
        app.zw.last_f = sl.f;
        return Some((k, sl));
    }
    None
}

/// The slot a call on `f`, on slot `k`'s list, is for: the one whose own channel, or VFO, listens there (`k`, else the active
/// one, else the first), wherever a call has it now; else `k`.
#[inline(never)]
fn whose(app: &App, k: usize, f: Freq10) -> usize {
    let own = |&k: &usize| (app.mute | app.off) & 1 << k == 0 && app.own_slot(k).air().f == f;
    [k, app.active as usize, 0, 1, 2].into_iter().find(own).unwrap_or(k)
}

/// The active slot's settings are being changed: it stays on the channel they are of, a call or not (what was set would
/// go into the channel heard).
fn edited(app: &App) -> bool {
    use crate::Screen::*;
    app.cur().s == Quick || app.nav[..app.depth].iter().any(|n| matches!(n.s, Edit(_) | Entry | Tones | ChEdit | Save | ToneSearch | Fox))
}

/// The slot that hears something goes to that channel, unless that is on its own frequency; quiet long enough, back to
/// its own. Moved by hand meanwhile (a channel chosen, typed, from Console), it stays where it was put.
pub(crate) fn tick(app: &mut App) {
    // v0.80: no slot moves between a key-up's checks and the key-up: it would transmit on a channel nothing had checked
    let keying = app.keyed() || app.cmds.iter().any(|c| matches!(c, Some(Cmd::Dtmf(_))));
    // (these slots)
    let still = if keying { 0xFF } else { (edited(app) as u8) << app.active };
    let mut to_own = SLOTS;
    if let Some((k, n)) = app.live.zone_heard.map(|(k, n)| (k as usize, n)).filter(|x| still & 1 << x.0 == 0) {
        if let Some(c) = app.store.get(n).filter(|_| app.slots[k].chan != Some(n)) {
            if app.own_slot(k).air().f == c.cfg.rx_of(c.rx) {
                to_own = k;
            } else {
                app.zw.back[k] = Some(*app.own_slot(k));
                app.slots[k] = crate::chans::slot_on(&app.slots[k], app.own_sq[k], &c);
                app.part = true;
            }
        }
        if app.slots[k].chan == Some(n) {
            (app.zw.heard[k], app.zw.at[k]) = (n, app.now);
        }
    }
    for k in 0..SLOTS {
        let Some(b) = app.zw.back[k] else { continue };
        if app.slots[k].chan != Some(app.zw.heard[k]) {
            app.zw.back[k] = None;
        } else if to_own != k && (app.live.rx[k] || app.paused_until.is_some() || still & 1 << k != 0) {
            app.zw.at[k] = app.now;
        } else if to_own == k || app.now.wrapping_sub(app.zw.at[k]) >= STAY_MS {
            own(app, k, b);
        }
    }
}

/// Slot `k` back on its own channel, `b`.
fn own(app: &mut App, k: usize, b: Slot) {
    app.zw.back[k] = None;
    app.slots[k] = Slot { step: app.slots[k].step, ..b };
    match b.chan.and_then(|n| app.store.get(n)) {
        Some(c) => app.slots[k] = Slot { local: b.local, ..crate::chans::slot_on(&app.slots[k], app.own_sq[k], &c) },
        None => crate::chans::off(&mut app.slots[k], app.own_sq[k]),
    }
    app.part = true;
}

/// Every slot back on its own, at once: the crossband repeater is about to use them.
pub(crate) fn put_back(app: &mut App) {
    for k in 0..SLOTS {
        if let Some(b) = app.zw.back[k].filter(|_| app.slots[k].chan == Some(app.zw.heard[k])) {
            own(app, k, b);
        }
    }
}
