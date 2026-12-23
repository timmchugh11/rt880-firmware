//! Battery Save (MENU 0 7 7 1, v0.51): when the receiver sleeps, by Ferrite's rules and timings (ferrite-core's rxsleep:
//! fully on for 10 s after a key, a retune or a signal, then half the time for 30 minutes, then the level's own
//! cycle). What it adds is this radio's Watch: its one receiver looks at the slots in turn, so each time it wakes it
//! listens at home, then looks at every watched slot once, straight after one another, before it may sleep again. No
//! slot is missed for being looked at only while awake.
use ferrite_core::rxsleep::{Action, Level, RxSleep};

/// What the radio side saw on this pass.
#[derive(Clone, Copy, Default)]
pub struct Seen {
    /// Battery Save's setting (0 off, 1-3).
    pub level: u8,
    /// A key, a retune, a setting: anything a person did.
    pub changed: bool,
    /// A squelch open.
    pub open: bool,
    /// Something needs the receiver on all the time (a scan, tone search, the monitor).
    pub busy: bool,
    /// Looking at a watched slot, or holding on one.
    pub looking: bool,
    /// At home, and long enough since the retune or the wake for its squelch to be believed.
    pub listened: bool,
    /// The slots watched besides the active one.
    pub others: u8,
}

pub struct Naps {
    sleep: RxSleep,
    level: u8,
    /// Milliseconds since the start, past the 49 days a u32 holds.
    ms: u64,
    last: u32,
    open: bool,
    /// Woken by its own cycle, nothing having happened since: one round, then back to sleep.
    cycling: bool,
    heard: bool,
    left: u8,
}

fn level(l: u8) -> Level {
    match l {
        0 => Level::Off,
        1 => Level::L1,
        2 => Level::L2,
        _ => Level::L3,
    }
}

impl Default for Naps {
    fn default() -> Self {
        Naps::new()
    }
}

impl Naps {
    pub fn new() -> Self {
        Naps { sleep: RxSleep::new(Level::Off, 0), level: 0, ms: 0, last: 0, open: false, cycling: false, heard: false, left: 0 }
    }

    pub fn asleep(&self) -> bool {
        self.sleep.asleep()
    }

    /// Once a pass: what to do with the receiver now.
    pub fn step(&mut self, now: u32, i: Seen) -> Action {
        self.ms += now.wrapping_sub(self.last) as u64;
        self.last = now;
        let mut act = Action::None;
        if i.level != self.level {
            self.level = i.level;
            act = self.sleep.set_level(level(i.level), self.ms);
            self.cycling = false;
        }
        if i.changed || i.open != self.open {
            self.cycling = false;
        }
        if i.changed && self.sleep.activity(self.ms) == Action::Wake {
            act = Action::Wake;
        }
        self.open = i.open;
        if self.sleep.squelch(self.ms, i.open) == Action::Wake {
            act = Action::Wake;
        }
        if act == Action::Wake {
            (self.heard, self.left) = (false, 0);
            return act;
        }
        let busy = i.busy || i.open;
        if !self.sleep.asleep() && !busy {
            self.heard |= i.listened;
            if i.looking || self.cycling && (self.left > 0 || !self.heard) {
                return Action::None;
            }
        }
        let act = self.sleep.tick(self.ms, busy);
        match act {
            Action::Sleep => (self.cycling, self.left) = (true, 0),
            Action::Wake => (self.cycling, self.heard, self.left) = (!busy, false, i.others),
            Action::None => {}
        }
        act
    }

    /// Whether to look at the next watched slot now: after `dwell` ms quiet at home; in the cycle once home has been
    /// heard, each slot once a wake.
    pub fn may_look(&self, quiet: u32, dwell: u32) -> bool {
        if self.cycling { self.heard && self.left > 0 } else { quiet >= dwell }
    }

    /// A look begun (or none to be had).
    pub fn looked(&mut self) {
        self.left = self.left.saturating_sub(1);
    }
}
