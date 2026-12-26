//! Pushed events (LINK-46: Ferrite's link/sub.rs). A session that asked (`SUBSCRIBE`) is told of a station heard, a message in
//! or out, a message's state, an event logged and the radio state's parts that changed, so Console needn't ask over and over.
//! The answer's mask says which it is given: not Live View's screen (its tracker wants 2 KB of RAM; the cable reads it as
//! before), the lists' changes, ACARS or frames, for which nothing is there. One event a pass, within the cable's byte rate.
//! It ends with the session: a new `HELLO`, or nothing asked for [`ev::QUIET_MS`] (Console renews every 5 s).
use super::*;
use ferrite_core::link::event as ev;
use ferrite_core::liveview::{fnv, FNV0};

const GIVEN: u8 = ev::SUB_HEARD | ev::SUB_MSGS | ev::SUB_LOG | ev::SUB_STATE;
/// The newest messages watched for a change of state.
const WATCHED: usize = 4;

#[derive(Clone, Copy)]
pub(super) struct Sub {
    pub mask: u8,
    /// The events' own counter (their seq).
    seq: u8,
    /// The state parts still to go whatever they are (all of them at first).
    all: u8,
    /// The messages' version when last looked at.
    ver: u8,
    gap_ms: u16,
    /// The bytes it may still send, in thousandths (an event may take it below 0), and when that was worked out.
    budget: i32,
    at: u32,
    /// The newest station: who, how often, how many.
    heard: u32,
    /// The next message's number, and the newest few's states, each at its number's place.
    top: u32,
    msgs: [(u16, u8); WATCHED],
    /// The next event's number to send.
    log: u32,
    /// Each state part as last sent, and when it was last looked at.
    state: [u32; 1 + SLOTS],
    state_at: u32,
}

impl Sub {
    pub(super) const NONE: Sub = Sub { mask: 0, seq: 0, all: 0, ver: 0, gap_ms: 0, budget: 0, at: 0, heard: 0, top: 0, msgs: [(0, 0); WATCHED], log: 0, state: [0; 1 + SLOTS], state_at: 0 };
}

fn heard_now(app: &App) -> u32 {
    let l = app.msgs.heard.list();
    l.first().map_or(0, |s| fnv(fnv(FNV0, s.call.as_bytes()), &[s.times as u8, (s.times >> 8) as u8, l.len() as u8]))
}

fn message_state(app: &App, m: &msgs::Msg) -> (u16, u8) {
    let (st, tries) = msgs::state(app, m);
    (m.seq as u16, st | tries << 4)
}

impl Link {
    /// `SUBSCRIBE`: the mask, then the state's least gap (100 ms) and the flags. Answered with the mask given, and 0 for the
    /// Live View's dictionary: none.
    pub(super) fn subscribe(&mut self, app: &App, p: &[u8], o: &mut Out) -> Status {
        let Some(&mask) = p.first() else { return Status::BadArg };
        let mask = mask & GIVEN;
        if mask != self.sub.mask || p.get(2).is_none_or(|f| f & ev::RENEW == 0) {
            let mut s = Sub { mask, seq: self.sub.seq, all: 0x0F, ver: app.msgs.ver, at: app.now, heard: heard_now(app), log: app.store.events_top().0, ..Sub::NONE };
            let mut back = 0;
            for _ in 0..WATCHED {
                let Some(m) = msgs::next(app, &mut back) else { break };
                s.top = s.top.max(m.seq + 1);
                s.msgs[m.seq as usize % WATCHED] = message_state(app, &m);
            }
            self.sub = s;
        }
        self.sub.gap_ms = p.get(1).filter(|&&g| g > 0).map_or(ev::UI_GAP_CABLE_MS as u16, |&g| g as u16 * 100);
        o.put(&[mask, 0]);
        Status::Ok
    }

    /// The next event due, sent. Only while no request waits and nothing is streamed.
    #[inline(never)]
    pub(super) fn events(&mut self, app: &App, port: &mut dyn Port) {
        if self.quiet_ms(app) >= ev::QUIET_MS {
            self.sub.mask = 0;
            return;
        }
        let rate = ev::rate(true, false, self.audio) as i32;
        let s = &mut self.sub;
        s.budget = (s.budget + app.now.wrapping_sub(s.at).min(1_000) as i32 * rate).min(ev::BURST as i32 * 1000);
        s.at = app.now;
        if s.budget < 0 {
            return;
        }
        let mut a = [0u8; MAX_PAYLOAD];
        let mut o = Out { a: &mut a, n: 0 };
        let has = |b: u8| s.mask & b != 0;
        let heard = heard_now(app);
        if has(ev::SUB_HEARD) && heard != s.heard {
            s.heard = heard;
            let l = app.msgs.heard.list();
            o.put(&[ev::HEARD, l.len() as u8]);
            let mut b = Buf::new();
            heard::record(app, &l[0], &mut b);
            o.put(b.as_bytes());
        } else if has(ev::SUB_MSGS) && s.ver != app.msgs.ver {
            // the oldest new one, else one whose state is another; looked at again until there is neither
            let (mut back, mut found) = (0, None);
            for _ in 0..WATCHED {
                let Some(m) = msgs::next(app, &mut back) else { break };
                let (new, w) = (m.seq >= s.top, s.msgs[m.seq as usize % WATCHED]);
                let now = message_state(app, &m);
                if new || found.is_none() && w.0 == now.0 && w.1 != now.1 {
                    found = Some((m, new));
                }
            }
            match found {
                Some((m, new)) => {
                    s.top = s.top.max(m.seq + 1);
                    s.msgs[m.seq as usize % WATCHED] = message_state(app, &m);
                    o.put(&[if new { ev::MSG } else { ev::MSG_STATE }]);
                    o.put(&msgs::held(app).to_le_bytes());
                    message_record(app, &m, &mut o);
                }
                None => s.ver = app.msgs.ver,
            }
        } else if has(ev::SUB_LOG) && s.log != app.store.events_top().0 {
            // the oldest not sent yet of those still held (a log emptied: none); a long page's later part after its first
            match app.store.events().take_while(|e| e.seq + e.parts() as u32 >= s.log).last() {
                Some(e) => {
                    let second = e.seq < s.log;
                    s.log = (e.seq + second as u32).wrapping_add(1);
                    o.put(&[ev::LOG]);
                    event_record(app, &e, second, &mut o);
                }
                None => s.log = app.store.events_top().0,
            }
        } else if has(ev::SUB_STATE) && (s.all != 0 || app.now.wrapping_sub(s.state_at) >= s.gap_ms as u32) {
            s.state_at = app.now;
            o.put(&[ev::STATE, 0]);
            let r = state_record(app);
            for (i, was) in s.state.iter_mut().enumerate() {
                let part = if i == 0 { &r[..sm::RADIO_LEN] } else { &r[sm::RADIO_LEN + (i - 1) * sm::SLOT_LEN..][..sm::SLOT_LEN] };
                let now = fnv(FNV0, part);
                if s.all != 0 || now != *was {
                    *was = now;
                    o.a[1] |= 1 << i;
                    o.put(part);
                }
            }
            s.all = 0;
            if o.a[1] == 0 {
                o.n = 0;
            }
        }
        if o.n > 0 {
            let n = o.n;
            let mut w = [0u8; MAX_WIRE];
            if let Some(k) = wire::build(msg::EVENT, s.seq, &a[..n], &mut w) {
                port.write(&w[..k]);
                s.seq = s.seq.wrapping_add(1);
                s.budget -= k as i32 * 1000;
            }
        }
    }
}
