//! The KISS TNC on the programming cable (MENU 0 5 3 at KISS; Ferrite's: KISS-2 to KISS-13, its `aprs_live::kiss_frame`): what is
//! heard on the APRS slot goes to the app on the PC as it was, and the app's frames go out where the radio's own packets do, with
//! every check those have. The radio's own APRS sends nothing meanwhile (KISS-10: one engine), but still lists the stations.
//!
//! One cable: while KISS has it nothing of the link is answered but Console's HELLO, whose check is right: that ends KISS, for
//! Console and for an install. (Ferrite's KISS keeps the cable until 0 5 3 is changed on the radio: it has Bluetooth besides.)
//!
//! A frame waits in the link's room for a record; the next ones wait in the cable's ring until it has gone.
use crate::{msgs, App, Item, Screen};
use ferrite_app::aprs_live::uaprs::kiss::{encode, FEND, FESC, TFEND, TFESC};
use ferrite_app::aprs_live::{CLEAR_WAIT_MS, FRAME_MAX, FRAME_MIN, KISS_TXDELAY_MIN};

/// The TX delay until the app asks for one (KISS-2), and the longest here: the longest frame still ends within the
/// transmitter's 5 s. 10 ms units.
const DELAY: u8 = 30;
const DELAY_MAX: u8 = 100;

#[derive(Default)]
pub(crate) struct Kiss {
    /// It had the cable in the last pass.
    pub on: bool,
    /// The frame coming in: its bytes so far, the type's included.
    n: u16,
    inside: bool,
    esc: bool,
    /// The app's TX delay, 10 ms units; 0: none yet.
    delay: u8,
    /// A whole one waits to go: 1 as it came, 2 from `since` on.
    waits: u8,
    since: u32,
    /// The cable's count of bytes lost, as it was.
    lost: u32,
}

impl Kiss {
    pub const fn new() -> Kiss {
        Kiss { on: false, n: 0, inside: false, esc: false, delay: 0, waits: 0, since: 0, lost: 0 }
    }

    /// A frame waits: no more bytes until it has gone.
    pub fn full(&self) -> bool {
        self.waits != 0
    }

    /// A byte from the app; the frame is put together in `b`. As Ferrite's decoder, byte for byte.
    pub fn take(&mut self, x: u8, b: &mut [u8]) {
        let x = match x {
            FEND => {
                let n = if self.inside && !self.esc { self.n as usize } else { 0 };
                (self.inside, self.esc, self.n) = (true, false, 0);
                match b.get(..n) {
                    // KISS-2.1: never under 100 ms
                    Some([1, v, ..]) => self.delay = (*v).clamp(KISS_TXDELAY_MIN, DELAY_MAX),
                    // KISS-11, KISS-12: port 0's data, long enough for two addresses, whose bytes but the last are even
                    Some([0, f @ ..]) if (FRAME_MIN..=FRAME_MAX).contains(&f.len()) && f[..13].iter().all(|c| c & 1 == 0) => {
                        (self.waits, self.n) = (1, f.len() as u16);
                    }
                    _ => {}
                }
                return;
            }
            _ if !self.inside => return,
            _ if self.esc => {
                self.esc = false;
                match x {
                    TFEND => FEND,
                    TFESC => FESC,
                    _ => return,
                }
            }
            FESC => return self.esc = true,
            x => x,
        };
        // (one too long is too long at its end)
        if let Some(to) = b.get_mut(self.n as usize) {
            *to = x;
            self.n += 1;
        }
    }

    /// KISS on or off since the last pass (true: the cable starts afresh), and the frame that waits: 5 s for a clear channel, as
    /// Ferrite's (KISS-13).
    pub fn turn(&mut self, app: &mut App) -> bool {
        let on = app.kiss();
        if on != self.on {
            *self = Kiss { on, lost: self.lost, ..Kiss::new() };
            if on {
                // the radio's own: what waited doesn't go out later
                app.aprs.quiet();
                app.aprs.stop();
                app.msgs.kiss = [0; 2];
                msgs::say(app, b"KISS on", b"the cable, 115200");
            }
            return on;
        }
        if self.waits == 1 || self.waits == 2 && app.keyed() {
            (self.waits, self.since) = (2, app.now);
        } else if self.waits == 2 && app.now.wrapping_sub(self.since) >= CLEAR_WAIT_MS {
            self.gone();
            msgs::say(app, b"KISS: not sent", b"channel busy");
        }
        false
    }

    /// The cable lost bytes: what waits in its ring is no whole frame any more, so all of it goes (true), and the app sends it
    /// again as it sees fit.
    pub fn lost(&mut self, app: &mut App, count: u32) -> bool {
        let more = count != core::mem::replace(&mut self.lost, count) && self.on;
        if more {
            (self.inside, self.n) = (false, if self.waits != 0 { self.n } else { 0 });
            msgs::say(app, b"KISS: not sent", b"too much at once");
        }
        more
    }

    /// The channel is clear: the frame's length, if there is one and the radio may send. It asks what the radio's own packets ask.
    pub fn due(&mut self, app: &mut App) -> Option<usize> {
        // (nor in Low Power Mode, or while a satellite is followed)
        if self.waits == 0 || !app.on_c() {
            return None;
        }
        if let Err((head, why)) = msgs::allowed(app) {
            self.gone();
            msgs::say(app, head.as_bytes(), why.as_bytes());
            return None;
        }
        Some(self.n as usize)
    }

    /// The flags before it.
    pub fn flags(&self) -> u16 {
        (if self.delay == 0 { DELAY } else { self.delay }) as u16 * 3 / 2
    }

    fn gone(&mut self) {
        (self.waits, self.n) = (0, 0);
    }

    pub fn sent(&mut self, app: &mut App, r: Result<u32, &'static str>) {
        self.gone();
        match r {
            Ok(ms) => {
                app.msgs.kiss[0] = app.msgs.kiss[0].wrapping_add(1);
                crate::over::sent(app, ms);
            }
            Err(why) => msgs::say(app, b"KISS: not sent", why.as_bytes()),
        }
    }
}

/// KISS-4: a frame the radio heard, for the app.
pub(crate) fn heard(app: &mut App, f: &[u8], port: &mut dyn crate::link::Port) {
    app.msgs.kiss[1] = app.msgs.kiss[1].wrapping_add(1);
    let (mut b, mut k) = ([0u8; 64], 0);
    encode(0, f, |x| {
        b[k] = x;
        k += 1;
        if k == b.len() {
            port.write(&b);
            k = 0;
        }
    });
    port.write(&b[..k]);
}

impl App {
    /// 0 5 3 is at KISS.
    pub(crate) fn kiss_set(&self) -> bool {
        self.set.kiss_port == 1
    }

    /// And has the cable: not while the setting is being turned past it.
    pub(crate) fn kiss(&self) -> bool {
        self.kiss_set() && self.cur().s != Screen::Edit(Item::AprsMode)
    }
}
