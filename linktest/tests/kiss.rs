//! KISS on the cable (MENU 0 5 3 at KISS): its frames against Ferrite's own decoder, what is heard and sent, the checks before a
//! transmission, and the way back for Console, whatever the app was in the middle of.
mod rig;
use ferrite_app_c::aprs_live::uaprs::kiss::{encode, Decoder, Params};
use ferrite_app_c::aprs_live::{kiss_frame, kiss_txdelay};
use ferrite_core_c::link::{build, event, msg, parse, what, MAX_WIRE};
use rig::{frame, Rig};
use rt880_app::keys::{Ev, Key};
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::{Screen, APRS_SLOT};
use std::collections::VecDeque;

struct Wire(Vec<u8>);
impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// The radio with its cable: what the PC sent waits in the ring, as in USART6's.
struct Tnc {
    r: Rig,
    link: Link,
    ring: VecDeque<u8>,
    out: Wire,
    lost: u32,
}

const RING: usize = 2047;

impl Tnc {
    fn new(call: &str) -> Tnc {
        let mut t = Tnc { r: Rig::aprs(call), link: Link::new(), ring: VecDeque::new(), out: Wire(vec![]), lost: 0 };
        t.r.app.set_value(Item::AprsMode, 2);
        t.run(1000);
        t
    }

    /// The main loop's passes: 64 bytes each, 10 ms.
    fn run(&mut self, ms: u32) {
        for _ in 0..ms.div_ceil(10) {
            self.r.now += 10;
            self.r.app.tick(self.r.now, &self.r.live);
            if self.link.overrun(&mut self.r.app, self.lost) {
                self.ring.clear();
            }
            for _ in 0..64 {
                if !self.link.ready() {
                    break;
                }
                match self.ring.pop_front() {
                    Some(b) => self.link.feed(b),
                    None => break,
                }
            }
            self.link.poll(&mut self.r.app, &mut self.out);
        }
    }

    fn put(&mut self, b: &[u8]) {
        for &x in b {
            if self.ring.len() < RING {
                self.ring.push_back(x);
            } else {
                self.lost += 1;
            }
        }
    }

    /// The app sends a frame.
    fn send(&mut self, f: &[u8]) {
        let mut b = vec![];
        encode(0, f, |x| b.push(x));
        self.put(&b);
    }

    /// The channel is clear: what the radio sends.
    fn due(&mut self) -> Option<(Vec<u8>, (u16, u16))> {
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        self.link.packet_due(&mut self.r.app, &mut f).map(|(n, way)| (f[..n].to_vec(), way))
    }

    fn sent(&mut self) {
        self.link.packet_sent(&mut self.r.app, Ok(1100));
    }

    /// A link frame, and what comes back to it (its type, its payload).
    fn ask(&mut self, ty: u8, p: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let mut w = [0u8; MAX_WIRE];
        let n = build(ty, 7, p, &mut w).unwrap();
        self.put(&[0]);
        self.put(&w[..n]);
        self.out.0.clear();
        self.run(200);
        self.out.0.split_mut(|&b| b == 0).filter(|f| !f.is_empty()).filter_map(|f| parse(f).ok().map(|f| (f.ty, f.payload.to_vec()))).collect()
    }
}

/// xorshift: the same every time.
fn rnd(s: &mut u32) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    *s
}

/// Rubbish, frames cut short, escapes gone wrong, settings, other ports, lengths about the limits: the frames that go out and
/// their TX delay are those Ferrite's decoder and rules give.
#[test]
fn as_ferrites() {
    let (mut s, mut goes, mut plain) = (0x1234_5678u32, 0, 0);
    let good = frame("Q0APP-3", "APRS", &["WIDE1-1"], b">hello");
    let mut t = Tnc::new("Q0AAA");
    let (mut dec, mut par) = (Decoder::<330>::new(), Params { tx_delay: 30, ..Params::default() });
    for round in 0..4000 {
        let mut b: Vec<u8> = vec![];
        match rnd(&mut s) % 10 {
            0 => (0..rnd(&mut s) % 40).for_each(|_| b.push(rnd(&mut s) as u8)),
            1 => (0..rnd(&mut s) % 40).for_each(|_| b.push([0xC0, 0xDB, 0xDC, 0xDD, 0, 1][rnd(&mut s) as usize % 6])),
            2 => b.extend([0xC0, 1, rnd(&mut s) as u8, 0xC0]),
            3 => b.extend([0xC0, rnd(&mut s) as u8, rnd(&mut s) as u8, 0xC0]),
            4 => {
                // cut short, or with an escape gone wrong in it
                encode(0, &good, |x| b.push(x));
                let k = rnd(&mut s) as usize % b.len();
                if round % 2 == 0 { b.truncate(k) } else { b[k] = 0xDB }
            }
            5 => {
                let n = [13, 14, 15, 16, 327, 328, 329, 330, 511, 512, 700][rnd(&mut s) as usize % 11];
                let mut f = good.clone();
                f.resize(n, 0xC0 | rnd(&mut s) as u8 & 0x1F);
                encode((rnd(&mut s) % 8 == 0) as u8, &f, |x| b.push(x));
            }
            _ => {
                let info: Vec<u8> = (0..rnd(&mut s) % 200).map(|_| rnd(&mut s) as u8).collect();
                encode(0, &frame("Q0APP-3", "APRS", &[], &info), |x| b.push(x));
            }
        }
        // what they make of it
        let mut want = vec![];
        for &x in &b {
            if let Some(r) = dec.push(x) {
                if let Some(f) = kiss_frame(&r, &mut par) {
                    want.push((f.to_vec(), kiss_txdelay(par.tx_delay).min(100) as u16 * 3 / 2));
                }
            }
        }
        t.put(&b);
        for (f, flags) in want {
            t.run(400);
            // (ours looks at the addresses too: what isn't AX.25 isn't sent)
            if f[..13].iter().any(|c| c & 1 != 0) {
                plain += 1;
                continue;
            }
            let (got, way) = t.due().expect("a frame");
            assert_eq!((got.len(), way.0), (f.len(), flags), "{round}");
            assert_eq!(got, f);
            t.sent();
            goes += 1;
        }
        t.run(300);
        assert_eq!(t.due(), None, "{round}: nothing else");
        assert!(t.ring.is_empty());
    }
    assert!(goes > 1500, "{goes}");
    assert!(plain < goes, "{plain}");
    assert_eq!(t.out.0, [], "nothing goes to the app by itself");
}

/// By the keys: on, what is heard goes to the app as it was, nothing of the radio's own is sent (no ack, no beacon), the
/// stations are still listed; off again.
#[test]
fn heard_and_quiet() {
    let mut t = Tnc::new("Q0AAA");
    t.r.app.set_value(Item::AprsMode, 0);
    t.run(6000);
    let was = t.r.app.slot(APRS_SLOT);
    t.r.menu("053");
    t.r.tap(Key::Up);
    t.r.tap(Key::Up);
    t.run(200);
    t.r.says("KISS");
    t.r.hear("Q1FAR", "APRS", &[], b">not yet");
    t.r.tap(Key::Menu);
    t.run(200);
    assert_eq!(t.r.app.get(Item::AprsMode), 2);
    t.r.says("KISS on|the cable, 115200");
    assert_eq!(t.r.app.slot(APRS_SLOT).f, 14_480_000);
    let mut b = [0u8; 40];
    b[..8].copy_from_slice(b"a beacon");
    for (from, info) in [("Q1BBB", &b":Q0AAA-7  :for the radio{1"[..]), ("Q1CCC-9", b"!5000.00N/01000.00W>\xC0\xDB\x00"), ("Q1DDD", &b)] {
        let f = frame(from, "APRS", &["Q9DIG*", "WIDE2-1"], info);
        t.out.0.clear();
        t.link.packet(&mut t.r.app, &f, &mut t.out);
        let (mut dec, mut got) = (Decoder::<330>::new(), vec![]);
        for &x in &t.out.0 {
            if let Some(r) = dec.push(x) {
                assert_eq!((r.port, r.command), (0, 0));
                got.push(r.data.to_vec());
            }
        }
        assert_eq!(got, [f]);
        for _ in 0..40 {
            t.run(1000);
            assert_eq!(t.due(), None, "no ack, no answer");
        }
    }
    assert_eq!(t.r.app.heard(), 3, "the one before MENU isn't: APRS mode was off");
    // "Beacon now" and a message say why not
    for k in ["4", "1"] {
        t.r.tap(Key::Exit); // (the light on)
        t.r.menu("051");
        t.r.hold(Key::Menu);
        t.r.keys(k);
        if k == "4" {
            t.r.says("KISS is on");
        }
        t.run(6000);
    }
    t.r.tap(Key::Exit);
    t.r.menu("053");
    t.r.tap(Key::Up);
    t.r.tap(Key::Menu);
    t.run(200);
    assert_eq!(t.r.app.get(Item::AprsMode), 0);
    assert_eq!(t.r.app.slot(APRS_SLOT), was);
    t.out.0.clear();
    t.link.packet(&mut t.r.app, &frame("Q1BBB", "APRS", &[], b">x"), &mut t.out);
    assert_eq!(t.out.0, []);
}

/// What PTT and the radio's own packets ask, KISS's ask: a callsign in the radio, the battery, nobody at PTT, a clear channel
/// within 5 s, the transmitter's rest. One that may not go is dropped with a word.
#[test]
fn the_checks() {
    let f = frame("Q0APP-3", "APRS", &[], b">hello");
    let mut t = Tnc::new("Q0AAA");
    t.send(&f);
    t.run(100);
    assert_eq!(t.due().unwrap().0, f);
    assert_eq!(t.due().unwrap().1 .0, 45, "300 ms of flags");
    t.sent();
    assert_eq!(t.due(), None);
    // slot C tuned over the cable since the last pass: not where it was tuned to
    t.send(&f);
    t.run(100);
    t.r.app.set_freq(APRS_SLOT, 14_550_000);
    assert_eq!((t.r.app.slot(APRS_SLOT).f, t.due()), (14_550_000, None));
    t.run(20);
    assert_eq!(t.due().unwrap().0, f);
    t.sent();
    // no callsign: nothing is ever sent
    let mut s = *t.r.app.settings();
    s.set_callsign(b"");
    t.r.app.set_all(&s);
    t.run(100);
    t.send(&f);
    t.run(100);
    assert_eq!(t.due(), None);
    t.r.says("No callsign");
    s.set_callsign(b"Q0AAA");
    t.r.app.set_all(&s);
    t.run(6000);
    assert_eq!(t.due(), None, "it is gone");
    // the battery
    (t.r.live.battery_low, t.r.live.battery_cutoff) = (true, true);
    t.send(&f);
    t.run(300);
    assert_eq!(t.due(), None);
    (t.r.live.battery_low, t.r.live.battery_cutoff) = (false, false);
    t.run(300);
    assert_eq!(t.due(), None, "it is gone");
    // busy for 5 s: gone, and the next has its own 5 s
    t.send(&f);
    t.send(&frame("Q0APP-3", "APRS", &[], b">second"));
    t.run(4900);
    assert!(t.due().is_some(), "still there");
    t.run(300);
    t.r.says("channel busy");
    let (g, _) = t.due().expect("the second");
    assert!(g.ends_with(b">second"));
    t.run(4600);
    assert!(t.due().is_some());
    t.run(500);
    assert_eq!(t.due(), None);
    // at PTT meanwhile: it waits, and then has its time
    t.r.app.set_value(Item::AprsMode, 0);
    t.run(300);
    t.r.app.set_freq(0, 14_550_000);
    t.r.app.set_value(Item::AprsMode, 2);
    t.r.menu("");
    t.r.tap(Key::Exit);
    while t.r.app.active() != 0 {
        t.r.tap(Key::Exit);
    }
    t.run(100);
    t.send(&f);
    t.run(100);
    t.r.app.key(Ev::Down(Key::Ptt));
    t.run(100);
    assert_eq!(t.r.app.screen(), Screen::Tx);
    t.run(6000);
    assert_eq!(t.due(), None, "not over the voice");
    t.r.app.key(Ev::Up(Key::Ptt));
    t.run(300);
    assert_eq!(t.due().unwrap().0, f);
    t.sent();
    // off while one waits: it goes nowhere, nor when KISS is on again
    t.send(&f);
    t.run(100);
    t.r.app.set_value(Item::AprsMode, 1);
    t.run(100);
    assert_eq!(t.due(), None);
    t.r.app.set_value(Item::AprsMode, 2);
    t.run(100);
    assert_eq!(t.due(), None);
    // Low Power Mode has APRS wait, and with it the app's frames: it is told, and nothing goes out later
    t.r.app.set_value(Item::Lpm, 1);
    t.run(300);
    assert!(t.r.app.low_power() && !t.r.app.aprs_on());
    t.send(&f);
    t.run(100);
    assert_eq!(t.due(), None);
    t.run(5200);
    t.r.says("KISS: not sent");
    t.r.app.set_value(Item::Lpm, 0);
    t.run(300);
    assert!(t.r.app.aprs_on());
    assert_eq!(t.due(), None);
}

/// KISS and Pager mode, one switched on after the other: a frame that waits never goes out on the pagers' frequency, not even
/// before the app's next pass, which is what moves slot C; and the one switched on last has the slot.
#[test]
fn never_on_the_pagers_frequency() {
    const PAGERS: u32 = 43_998_750;
    let f = frame("Q0APP-3", "APRS", &[], b">hello");
    // Pager mode on while a frame waits
    let mut t = Tnc::new("Q0AAA");
    t.send(&f);
    t.run(100);
    assert!(t.due().is_some());
    t.r.app.set_value(Item::Pocsag, 1);
    assert_eq!((t.r.app.value(Item::AprsMode), t.due()), (0, None));
    t.run(100);
    assert_eq!((t.r.app.slot(APRS_SLOT).f, t.due()), (PAGERS, None));
    t.send(&f);
    t.run(6000);
    assert_eq!(t.due(), None);
    // off again: KISS doesn't take the cable back by itself, and nothing old goes out
    t.r.app.set_value(Item::Pocsag, 0);
    t.run(100);
    assert_eq!((t.r.app.value(Item::AprsMode), t.due()), (0, None));
    // KISS after Pager mode: slot C is still on the pagers' frequency until the next pass
    let mut t = Tnc::new("Q0AAA");
    t.r.app.set_value(Item::Pocsag, 1);
    t.run(100);
    t.r.app.set_value(Item::AprsMode, 2);
    assert_eq!(t.r.app.value(Item::Pocsag), 0);
    t.link.poll(&mut t.r.app, &mut t.out);
    let mut b = vec![];
    encode(0, &f, |x| b.push(x));
    b.iter().for_each(|&x| t.link.feed(x));
    assert_eq!((t.r.app.slot(APRS_SLOT).f, t.due()), (PAGERS, None));
    t.run(20);
    assert_eq!((t.r.app.slot(APRS_SLOT).f, t.due().map(|d| d.0)), (14_480_000, Some(f)));
}

/// More than the cable's ring holds: what is left of it isn't sent as a frame made of two; the next whole one is.
#[test]
fn too_much_at_once() {
    let mut t = Tnc::new("Q0AAA");
    let all: Vec<_> = (0..40).map(|i| frame("Q0APP-3", "APRS", &[], format!(">number {i} {}", "x".repeat(150)).as_bytes())).collect();
    // (at the cable's rate: 11 bytes a millisecond, nothing sent meanwhile)
    for f in &all {
        t.send(f);
        t.run(20);
    }
    let mut n = 0;
    for _ in 0..200 {
        t.run(50);
        if let Some((f, _)) = t.due() {
            assert!(all.contains(&f));
            t.sent();
            n += 1;
        }
    }
    assert!((1..20).contains(&n), "the one that waited, and what came whole after the last loss: {n}");
    t.send(&all[39]);
    t.run(100);
    assert_eq!(t.due().unwrap().0, all[39]);
}

/// Console finds the radio again whatever KISS is in the middle of: its HELLO is answered and ends KISS, then all is as ever,
/// an install's REBOOT too. Nothing else is answered before, and the setting stays off after a restart.
#[test]
fn console_comes_back() {
    let f = frame("Q0APP-3", "APRS", &[], b">hello");
    let mut whole = vec![];
    encode(0, &f, |x| whole.push(x));
    for cut in 0..=whole.len() {
        let mut t = Tnc::new("Q0AAA");
        for ty in [msg::READ, msg::INFO, msg::REBOOT, msg::USED, msg::MSG_SEND, 0x7E] {
            assert_eq!(t.ask(ty, &[1, 0, 0]), [], "KISS has the cable");
        }
        assert!(!rt880_app::link::reboot_asked());
        t.put(&whole[..cut]);
        t.run(50);
        let mut a = t.ask(msg::HELLO, &[]);
        for _ in 0..4 {
            if a.is_empty() {
                // (one that waits for a clear channel has its 5 s first; Console asks again)
                t.run(2000);
                a = t.ask(msg::HELLO, &[]);
            }
        }
        assert!(a.iter().any(|a| a.0 & 0x7F == msg::HELLO), "{cut}: {a:?}");
        assert_eq!(t.r.app.get(Item::AprsMode), 0);
        t.r.says("APRS mode off");
        assert_eq!(t.ask(msg::INFO, &[]).len(), 1);
        assert_eq!(t.due(), None, "what waited is gone");
        if cut % 20 == 0 {
            let a = t.ask(msg::REBOOT, b"BOOT");
            assert_eq!(a.len(), 1, "{a:?}");
            rt880_app::link::reboot_asked();
            t.run(3000);
            let r = t.r.restart();
            assert_eq!(r.app.get(Item::AprsMode), 0);
        }
    }
}

/// What KISS sent just before is no part of the answer to HELLO, wherever the PC began to listen.
#[test]
fn the_answer_stands_alone() {
    let mut t = Tnc::new("Q0AAA");
    let f = frame("Q1TST", "APRS", &[], b">heard");
    t.link.packet(&mut t.r.app, &f, &mut t.out);
    assert!(!t.out.0.is_empty());
    let mut w = [0u8; MAX_WIRE];
    let n = build(msg::HELLO, 7, &[], &mut w).unwrap();
    t.put(&[0]);
    t.put(&w[..n]);
    t.run(200);
    let got: Vec<u8> = t.out.0.split_mut(|&b| b == 0).filter_map(|f| parse(f).ok().map(|f| f.ty & 0x7F)).collect();
    assert_eq!(got, [msg::HELLO]);
}

/// KISS stays on over a power-off, and rubbish on the cable is never answered nor taken for Console.
#[test]
fn kept_and_deaf() {
    let mut t = Tnc::new("Q0AAA");
    t.run(5000);
    let Tnc { r, .. } = t;
    let mut t = Tnc { r: r.restart(), link: Link::new(), ring: VecDeque::new(), out: Wire(vec![]), lost: 0 };
    t.run(500);
    assert_eq!(t.r.app.get(Item::AprsMode), 2);
    let mut s = 99u32;
    for _ in 0..400_000 {
        let b = rnd(&mut s);
        t.ring.push_back(if b % 7 == 0 { [0, 0xC0][b as usize >> 8 & 1] } else { (b >> 16) as u8 });
        if t.ring.len() == 64 {
            t.run(10);
            if t.due().is_some() {
                t.sent();
            }
        }
    }
    assert_eq!(t.r.app.get(Item::AprsMode), 2);
    assert_eq!(t.out.0, []);
    assert!(t.ask(msg::HELLO, &[]).len() == 1);
    assert_eq!(t.r.app.screen(), Screen::Home);
}

/// PIN-11: until the power-on PIN is given nothing goes out, whatever is on: no ack, no answer, no beacon, timed or Console's, no
/// frame of KISS's app; and no slot is heard. What was asked for meanwhile doesn't follow later.
#[test]
fn nothing_before_the_pin() {
    for kiss in [false, true] {
        let mut t = Tnc::new("Q0AAA");
        t.r.app.set_value(Item::AprsMode, 1 + kiss as u8);
        let mut s = *t.r.app.settings();
        (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 450_000_000, 30_000_000);
        (s.pin, s.pin_len, s.pin_mode) = (1234, 4, 1);
        t.r.app.set_all(&s);
        t.r.app.set_value(Item::Beacon, 5);
        t.run(6000);
        t.r.app.save_now();
        let Tnc { r, .. } = t;
        let mut r = r.restart();
        r.app.power_on();
        let mut t = Tnc { r, link: Link::new(), ring: VecDeque::new(), out: Wire(vec![]), lost: 0 };
        assert_eq!(t.r.app.screen(), Screen::Pin(0));
        assert_eq!(t.r.app.get(Item::AprsMode), 1 + kiss as u8);
        t.r.hear("Q1BBB", "APRS", &[], b":Q0AAA-7  :hello{1");
        if kiss {
            t.send(&frame("Q0APP-3", "APRS", &[], b">hello"));
        } else {
            assert_ne!(t.ask(msg::BEACON, &[])[0].1[0], 0, "asked for over the cable");
        }
        assert_eq!(t.r.app.muted(), 7);
        for _ in 0..1500 {
            t.run(1000);
            assert_eq!(t.due(), None, "KISS {kiss}: before the PIN");
        }
        assert_eq!(t.r.app.screen(), Screen::Pin(0));
        t.r.tap(Key::Exit); // (the light on)
        t.r.keys("1234");
        t.r.tap(Key::Menu);
        t.run(1000);
        if !kiss {
            assert_eq!(t.r.app.screen(), Screen::Msg, "the message heard meanwhile: its card, home being back (APRS-6.6)");
            t.r.tap(Key::Exit);
        }
        assert_eq!(t.r.app.screen(), Screen::Home);
        assert_eq!(t.r.app.muted(), 1 << APRS_SLOT, "as it was: the APRS slot's own mute");
        // after it: the timed beacon alone
        let next = t.due().map(|f| String::from_utf8_lossy(&f.0).into_owned());
        assert_eq!(next.is_some(), !kiss, "{next:?}");
        assert!(next.is_none_or(|f| f.contains("4500.00N/00300.00E")));
    }
}

/// KISS has the whole cable: what Console asked to be told of doesn't go on between the app's frames, and a record Console had
/// begun to write isn't finished afterwards with the app's bytes in it.
#[test]
fn nothing_left_of_consoles() {
    let mut t = Tnc::new("Q0AAA");
    t.ask(msg::HELLO, &[]);
    let mut rec = vec![];
    for at in [0u16, 200, 400] {
        rec.extend(&t.ask(msg::READ, &[&[what::SETTINGS, 0, 0][..], &at.to_le_bytes(), &[200]].concat())[0].1[3..]);
    }
    let part = |k: usize| [&[what::SETTINGS, 0, 0][..], &(k as u16 * 200).to_le_bytes(), &(rec.len() as u16).to_le_bytes(), rec.chunks(200).nth(k).unwrap()].concat();
    assert_eq!(t.ask(msg::WRITE, &part(0))[0].1[0], 0);
    assert_eq!(t.ask(msg::SUBSCRIBE, &[event::SUB_STATE | event::SUB_HEARD, 0, 0, 0])[0].1[0], 0);
    t.r.app.set_value(Item::AprsMode, 2);
    t.run(100);
    t.out.0.clear();
    t.r.hear("Q1BBB", "APRS", &[], b">heard");
    t.send(&frame("Q0APP-3", "APRS", &[], &[b'x'; 200]));
    t.run(3000);
    assert_eq!(t.out.0, []);
    assert!(t.due().is_some());
    t.sent();
    t.ask(msg::HELLO, &[]);
    for k in 1..rec.len().div_ceil(200) {
        assert_ne!(t.ask(msg::WRITE, &part(k))[0].1[0], 0, "part {k} of a record whose first isn't there any more");
    }
    assert_eq!(t.r.app.settings().callsign.as_bytes(), b"Q0AAA");
}
