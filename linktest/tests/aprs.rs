//! The message rules (rt880-app's aprs.rs) against Ferrite's own engine, the same packets into both.
use ferrite_app_c::aprs::AprsCfg;
use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
use ferrite_app_c::aprs_live::{AprsLive, Sending, FRAME_MAX};
use ferrite_app_c::data::MsgState;
use rt880_app::aprs::{Aprs, Got, State};

fn frame(src: &str, path: &[&str], info: &[u8]) -> Vec<u8> {
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let p: Vec<Address> = path.iter().map(|t| a(t)).collect();
    let mut o = [0u8; FRAME_MAX];
    let n = Frame::new(a(src), a("APRS"), &p, info).unwrap().write(&mut o).unwrap();
    o[..n].to_vec()
}

fn info(f: &[u8]) -> String {
    String::from_utf8_lossy(Frame::parse(f).unwrap().info).into_owned()
}

/// Both engines with one callsign: every packet into both, the clock run a second at a time, what they send compared.
struct Two {
    ours: Aprs,
    theirs: AprsLive,
    me: &'static str,
    now: u32,
    cfg: AprsCfg,
}

impl Two {
    fn new(me: &'static str) -> Two {
        Two { ours: Aprs::new(), theirs: AprsLive::new(), me, now: 1000, cfg: AprsCfg::DEFAULT }
    }

    fn hear(&mut self, f: &[u8]) -> Got {
        let ours = self.ours.receive(f, self.me.as_bytes(), self.now);
        let rx = self.theirs.receive(f, self.now, self.me.as_bytes(), &self.cfg);
        let Some(o) = ours else {
            assert!(rx.inbound.is_none() && rx.state.is_none() && rx.notice.is_none());
            return Got::Heard;
        };
        let what = String::from_utf8_lossy(f);
        assert_eq!(o.got == Got::Message, rx.inbound.is_some(), "{what}");
        assert_eq!(o.got == Got::Notice, rx.notice.is_some(), "{what}");
        if let Some((from, text)) = rx.inbound {
            assert_eq!((o.from.as_bytes(), o.text.as_bytes()), (from.as_bytes(), text.as_bytes()));
        }
        if let Got::Ours(st) = o.got {
            let (peer, text, s) = rx.state.expect("theirs ended too");
            assert_eq!((o.from.as_bytes(), o.text.as_bytes()), (peer.as_bytes(), text.as_bytes()));
            assert_eq!(s, match st { State::Acked => MsgState::Acked, State::Rejected => MsgState::Rejected, State::Failed => MsgState::Failed });
        } else if o.got != Got::Message {
            assert!(rx.state.is_none(), "{what}");
        }
        o.got
    }

    /// `s` seconds; what was sent, the same from both, and the failed.
    fn run(&mut self, s: u32) -> Vec<(u32, String)> {
        let mut sent = Vec::new();
        for _ in 0..s {
            let (mut a, mut b) = ([0u8; FRAME_MAX], [0u8; FRAME_MAX]);
            let failed = self.ours.failed(self.me.as_bytes(), self.now);
            let n = self.ours.next(self.me.as_bytes(), self.now, &mut a);
            let t = self.theirs.tick(self.now, Sending::All, true, self.me.as_bytes(), None, &self.cfg, &mut b);
            let theirs = t.states.iter().flatten().find(|s| s.2 == MsgState::Failed).map(|s| s.1);
            assert_eq!(failed.map(|f| f.1.as_bytes().to_vec()), theirs.map(|t| t.as_bytes().to_vec()), "failed at {}", self.now);
            assert_eq!(n.map(|n| info(&a[..n])), (t.len > 0).then(|| info(&b[..t.len])), "at {}", self.now);
            if let Some(n) = n {
                let f = Frame::parse(&a[..n]).unwrap();
                assert_eq!((f.src.call(), f.src.ssid, f.dest.call()), (self.me.split('-').next().unwrap().as_bytes(), self.me.split('-').nth(1).map_or(0, |s| s.parse().unwrap()), &b"APZ880"[..]));
                let g = Frame::parse(&b[..t.len]).unwrap();
                assert!(f.digis().iter().map(|d| (d.call(), d.ssid)).eq(g.digis().iter().map(|d| (d.call(), d.ssid))));
                sent.push((self.now, info(&a[..n])));
            }
            self.now += 1;
        }
        sent
    }

    fn send(&mut self, to: &str, text: &str) {
        assert!(self.ours.send(to.as_bytes(), text.as_bytes(), self.now));
        assert!(self.theirs.send(to.as_bytes(), text.as_bytes()));
    }
}

#[test]
fn heard() {
    let mut t = Two::new("N0CALL-7");
    for (src, i, want) in [
        ("AB1CDE-9", &b":N0CALL-7 :On my way{12"[..], Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :On my way{12", Got::Copy),
        ("AB1CDE-9", b":N0CALL-7 :On my way{13", Got::Message),
        ("AB1CDE-9", b":N0CALL   :to the plain call{5", Got::Message),
        ("AB1CDE-9", b":N0CALL-9 :another of ours{6", Got::Heard),
        ("AB1CDE-9", b":N0CALL-0 :said to be 0{6", Got::Heard),
        ("AB1CDE-9", b":N0CALL-7:not padded{6", Got::Heard),
        ("AB1CDE-9", b":N0CALL-7 :no number", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :no number", Got::Copy),
        ("AB1CDE-9", b":N0CALL-7 :a reply-ack one{AB}12", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :a reply-ack one{AB}", Got::Copy),
        ("AB1CDE-9", b":N0CALL-7 :a brace { in the middle", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :too long a number{123456", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :ack", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :acknowledged, thanks", Got::Message),
        ("AB1CDE-9", b":CQ       :anyone about?", Got::Notice),
        ("AB1CDE-9", b":QST      :net tonight{4", Got::Notice),
        ("AB1CDE-9", b"!5130.00N/00010.00W>a position", Got::Heard),
        ("AB1CDE-9", b"", Got::Heard),
        ("AB1CDE-9", b":", Got::Heard),
        ("AB1CDE-9", b">status", Got::Heard),
        ("GATE-10", b"}XY9ZZ-5>APRS,TCPIP,GATE-10*::N0CALL-7 :from the internet{77", Got::Message),
        ("GATE-10", b"}SMSGTE>APRS,TCPIP,GATE-10*::N0CALL-7 :@5551234 hi{78", Got::Message),
        ("GATE-10", b"}-BAD>APRS::N0CALL-7 :broken{79", Got::Heard),
        ("GATE-10", b"}XY9ZZ-5 no header", Got::Heard),
        ("N0CALL-7", b":AB1CDE-9 :our own come back{1", Got::Heard),
    ] {
        assert_eq!(t.hear(&frame(src, &["WIDE1-1"], i)), want, "{}", String::from_utf8_lossy(i));
        t.run(3);
    }
}

#[test]
fn without_a_callsign_nothing_is_ours() {
    let mut a = Aprs::new();
    let rx = a.receive(&frame("AB1CDE-9", &[], b":N0CALL-7 :hello{1"), b"", 5).unwrap();
    assert_eq!((rx.got, rx.from.as_bytes()), (Got::Heard, &b"AB1CDE-9"[..]));
    let mut out = [0u8; FRAME_MAX];
    assert!(a.send(b"AB1CDE-9", b"hi", 5));
    assert_eq!(a.next(b"", 6, &mut out), None);
    assert_eq!(a.next(b"TOOLONG-7", 6, &mut out), None);
}

/// Tried five times, then failed; ended by an ack or a rejection.
#[test]
fn ours() {
    let mut t = Two::new("N0CALL-7");
    t.send("AB1CDE-9", "are you there");
    let s = t.run(1000);
    assert_eq!(s.iter().map(|s| s.0 - 1000).collect::<Vec<_>>(), [0, 30, 90, 210, 450]);
    assert!(s.iter().all(|s| s.1 == ":AB1CDE-9 :are you there{1"));
    for (reply, got) in [("ack2", Got::Ours(State::Acked)), ("rej3", Got::Ours(State::Rejected)), ("yes{9}4", Got::Message)] {
        t.send("AB1CDE-9", "again");
        t.run(40);
        assert_eq!(t.hear(&frame("AB1CDE-9", &[], format!(":N0CALL-7 :{reply}").as_bytes())), got);
        assert!(t.run(600).iter().all(|s| s.1.contains(":ack")), "{reply}");
    }
    // to a callsign with no SSID, any of its stations' ack counts; to one with, only that one's
    t.send("AB1CDE", "x");
    t.run(2);
    assert_eq!(t.hear(&frame("AB1CDE-5", &[], b":N0CALL-7 :ack5")), Got::Ours(State::Acked));
    t.send("AB1CDE-9", "x");
    t.run(2);
    assert_eq!(t.hear(&frame("AB1CDE-5", &[], b":N0CALL-7 :ack6")), Got::Heard);
}

/// Four at once and no more; their retries 30 s apart; acks go first.
#[test]
fn four_at_once() {
    let mut t = Two::new("N0CALL-7");
    (1..=4).for_each(|i| t.send("AB1CDE-9", &format!("message {i}")));
    assert!(!t.ours.send(b"AB1CDE-9", b"a fifth", t.now) && !t.theirs.send(b"AB1CDE-9", b"a fifth"));
    t.hear(&frame("AB1CDE-9", &[], b":N0CALL-7 :hello{50"));
    let s = t.run(1500);
    assert_eq!(s[0].1, ":AB1CDE-9 :ack50");
    assert_eq!(s.len(), 21);
    assert!(!t.ours.send(b"AB1CDE-9", b"not | carried", t.now));
    assert!(!t.ours.send(b"", b"to nobody", t.now));
    assert!(!t.ours.send(b"AB1CDE-9", &[b'x'; 68], t.now));
}

/// Anything at all, cut short or changed: the same from both, and no panic.
#[test]
fn rubbish() {
    let mut t = Two::new("N0CALL-7");
    let mut s = 0x1234_5678u32;
    let mut r = move |n: usize| { s ^= s << 13; s ^= s >> 17; s ^= s << 5; s as usize % n };
    // (no notices: each engine remembers those its own way, so they'd push out other messages at other times)
    let seeds: [&[u8]; 4] = [b":N0CALL-7 :hello there{12", b":N0CALL-7 :ack12}34", b"}XY9ZZ-5>APRS,TCPIP*::N0CALL-7 :hi{7}8", b":N0CALL   :rej1"];
    for _ in 0..60_000 {
        let mut i = seeds[r(4)].to_vec();
        for _ in 0..r(4) {
            let k = r(i.len());
            i[k] = b"{}:-| \r0A>*~"[r(12)];
        }
        i.truncate(i.len() - r(3).min(i.len() - 1));
        t.hear(&frame("AB1CDE-9", &[], &i));
        t.run(1);
        t.now += r(20) as u32;
    }
    for n in 0..40 {
        t.hear(&vec![0x82; n]);
    }
}

// ---- the App: slot C, the screens, two radios ----

use rt880_app::keys::{Ev, Key};
use rt880_app::model::{Item, Live};
use rt880_app::{App, Screen, APRS_SLOT};

/// A blank SPI flash.
struct Spi(Vec<u8>);

impl rt880_app::store::Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        b.copy_from_slice(&self.0[a as usize..a as usize + b.len()]);
    }
    fn erase(&mut self, a: u32) -> rt880_app::store::Done {
        self.0[a as usize..a as usize + 4096].fill(0xFF);
        Ok(())
    }
    fn program(&mut self, a: u32, d: &[u8]) -> rt880_app::store::Done {
        self.0[a as usize..].iter_mut().zip(d).for_each(|(x, y)| *x &= y);
        Ok(())
    }
}

struct Radio {
    app: Box<App>,
    now: u32,
}

impl Radio {
    /// On, with a callsign and APRS mode, in the UK.
    fn new(call: &str) -> Radio {
        let mut app = Box::new(App::new());
        app.mount(Box::leak(Box::new(Spi(vec![0xFF; 4 << 20]))));
        let mut s = ferrite_app_c::settings::Settings::DEFAULT;
        s.set_callsign(call.as_bytes());
        app.set_all(&s);
        app.set_value(Item::Region, 1 + ferrite_core_c::txplan::Region::ALL.iter().position(|r| *r == ferrite_core_c::txplan::Region::Uk).unwrap() as u8);
        let mut r = Radio { app, now: 5000 };
        r.run(20);
        r
    }

    fn aprs(call: &str) -> Radio {
        let mut r = Radio::new(call);
        r.app.set_value(Item::AprsMode, 1);
        r.run(20);
        r
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.now += 10;
            self.app.tick(self.now, &Live::new());
            while self.app.pop_cmd().is_some() {}
        }
    }

    fn tap(&mut self, k: Key) {
        for e in [Ev::Down(k), Ev::Short(k), Ev::Up(k)] {
            self.app.key(e);
        }
        self.run(20);
    }

    /// Typed on the keypad as letters: (key, taps).
    fn typed(&mut self, t: &[(u8, u8)]) {
        for &(k, n) in t {
            for _ in 0..n {
                self.tap(Key::Digit(k));
            }
            self.run(1100);
        }
    }

    fn menu(&mut self, path: &[u8]) {
        for _ in 0..8 {
            self.tap(Key::Exit);
            if self.app.screen() == Screen::Home {
                break;
            }
        }
        self.tap(Key::Menu);
        path.iter().for_each(|&d| self.tap(Key::Digit(d)));
    }

    fn due(&mut self) -> Option<Vec<u8>> {
        let mut f = [0u8; FRAME_MAX];
        self.app.packet_due(&mut f).map(|n| f[..n].to_vec())
    }
}

/// APRS-15, APRS-19: slot C on the region's frequency, held there, and back as it was.
#[test]
fn slot_c() {
    let mut r = Radio::new("N0CALL");
    r.app.set_freq(APRS_SLOT, 43_350_000);
    r.run(50);
    let was = r.app.slot(APRS_SLOT);
    assert!(!r.app.aprs_home());
    r.app.set_value(Item::AprsMode, 1);
    r.run(20);
    let c = r.app.slot(APRS_SLOT);
    assert_eq!((c.f, c.mode, c.tone, c.rx_tone, c.offset, c.power, c.chan), (14_480_000, 0, 0, 0, 0, 0, None));
    assert!(r.app.aprs_home() && r.app.muted() & 4 != 0);
    r.app.set_freq(APRS_SLOT, 14_550_000);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_480_000, "held");
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT), was);
    assert!(!r.app.aprs_home() && r.app.muted() == 0);
}

/// One radio writes to another, on the keypad: it arrives, is acknowledged, the reply too.
#[test]
fn two_radios() {
    let (mut a, mut b) = (Radio::aprs("Q0AAA"), Radio::aprs("Q0BBB"));
    a.menu(&[0, 5, 2]);
    assert_eq!(a.app.screen(), Screen::Msgs);
    a.tap(Key::Hash);
    a.typed(&[(7, 2), (0, 1), (2, 2), (2, 2), (2, 2), (1, 1), (7, 5)]); // Q0BBB-7
    a.tap(Key::Menu);
    a.typed(&[(4, 2), (4, 3)]); // "hi"
    a.tap(Key::Menu);
    assert_eq!(a.app.screen(), Screen::Msgs);
    a.run(1000);
    let f = a.due().expect("sent");
    assert_eq!(info(&f), ":Q0BBB-7  :hi{1");
    assert_eq!(a.due(), None);
    b.app.packet(&f);
    b.run(20);
    assert_eq!(b.app.screen(), Screen::Msg, "over home");
    let ack = b.due().expect("an ack");
    assert_eq!(info(&ack), ":Q0AAA-7  :ack1");
    // the ack is lost: tried again, acknowledged again, shown once
    a.run(31_000);
    let again = a.due().expect("tried again");
    assert_eq!(info(&again), info(&f));
    b.app.packet(&again);
    let ack = b.due().expect("acknowledged again");
    a.app.packet(&ack);
    a.run(900_000);
    assert_eq!(a.due(), None, "delivered");
    // MENU replies
    b.tap(Key::Menu);
    assert_eq!(b.app.screen(), Screen::Text);
    b.typed(&[(6, 3), (5, 2)]); // "ok"
    b.app.key(Ev::Down(Key::Ptt));
    b.app.key(Ev::Up(Key::Ptt));
    b.run(1000);
    assert!(b.app.pop_cmd().is_none(), "PTT keys nothing");
    let f = b.due().expect("the reply");
    assert_eq!(info(&f), ":Q0AAA-7  :ok{1");
    a.app.packet(&f);
    assert_eq!(info(&a.due().unwrap()), ":Q0BBB-7  :ack1");
}

/// The card of a message that came while home showed (APRS-6.6): ▲▼ leave it, hold MENU goes to the list, where EXIT is home.
#[test]
fn the_card_over_home() {
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&frame("Q0BBB-7", &[], b":Q0AAA-7  :first{1"));
    r.app.packet(&frame("Q0CCC-7", &[], b":Q0AAA-7  :second{2"));
    r.run(20);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.tap(Key::Down);
    r.tap(Key::Up);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.app.key(Ev::Down(Key::Menu));
    r.app.key(Ev::Long(Key::Menu));
    r.app.key(Ev::Up(Key::Menu));
    assert_eq!(r.app.screen(), Screen::Msgs);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Msgs, "opened from the list");
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Home);
}

/// Nothing goes out with the mode off, no callsign, one too long, no region, or from the cable's keys.
#[test]
fn nothing_sent() {
    let msg = frame("AB1CDE-9", &[], b":Q0AAA-7  :hello{1");
    let mut r = Radio::new("Q0AAA");
    r.app.packet(&msg);
    assert_eq!((r.due(), r.app.screen()), (None, Screen::Home), "off");
    for call in ["", "Q0AAAAA", "N0CALL", "Q0/A"] {
        let mut r = Radio::aprs(call);
        r.app.packet(&msg);
        r.run(20);
        assert_eq!((r.due(), r.app.screen()), (None, Screen::Home), "{call}");
    }
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    let mut low = Live::new();
    low.battery_cutoff = true;
    r.now += 10;
    r.app.tick(r.now, &low);
    assert_eq!(r.due(), None, "battery below the transmit cut-off");
    // no region chosen: Ferrite's own 144.390
    let mut r = Radio::aprs("Q0AAA");
    r.app.set_value(Item::Region, 0);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_439_000);
    // the mode off drops what waited
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    r.app.set_value(Item::AprsMode, 1);
    r.run(2000);
    assert_eq!(r.due(), None);
    // keyed by hand: not over it
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.due(), None);
    r.app.key(Ev::Up(Key::Ptt));
    assert!(r.due().is_some());
}

/// PTT on the APRS slot writes a message; the voice transmitter and the dialler are refused there.
#[test]
fn no_voice_on_the_aprs_slot() {
    let mut r = Radio::aprs("Q0AAA");
    while r.app.active() != APRS_SLOT {
        r.run(1500);
        r.tap(Key::Exit);
    }
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Text);
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).all(|c| !matches!(c, rt880_app::Cmd::Tx(true))));
    r.app.key(Ev::Up(Key::Ptt));
}

/// APRS-3, APRS-3.1, APRS-5: the stations heard on MENU 0 5 1: the row stays on its station as others come in above it, MENU
/// opens it, MENU there writes it a message, and the ages count on.
#[test]
fn the_heard_pages() {
    let mut r = Radio::aprs("Q0AAA");
    r.menu(&[0, 5, 1]);
    assert_eq!(r.app.screen(), Screen::Heard);
    for k in [Key::Menu, Key::Up, Key::Down] {
        r.tap(k);
        assert_eq!((r.app.screen(), r.app.heard_at()), (Screen::Heard, None), "nothing in it");
    }
    let hear = |r: &mut Radio, from: &str| {
        r.app.packet(&frame(from, &[], b"!5130.12N/00007.51W>on the road"));
        r.run(20);
    };
    let on = |r: &Radio| r.app.heard_at().unwrap().as_bytes().to_vec();
    ["Q1AAA", "Q1BBB", "Q1CCC"].iter().for_each(|c| hear(&mut r, c));
    assert_eq!(on(&r), b"Q1AAA", "where it was, now the third");
    r.tap(Key::Down);
    assert_eq!(on(&r), b"Q1CCC", "round to the newest");
    r.tap(Key::Down);
    assert_eq!(on(&r), b"Q1BBB");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Station);
    for c in ["Q1DDD-9", "Q1BBB", "Q1AAA"] {
        hear(&mut r, c);
        assert_eq!((r.app.screen(), on(&r)), (Screen::Station, b"Q1BBB".to_vec()), "its page stays too");
    }
    r.tap(Key::Up);
    assert_eq!(on(&r), b"Q1AAA", "the next from its page");
    // a message to it
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.typed(&[(4, 2), (4, 3)]);
    r.tap(Key::Menu);
    r.run(1000);
    assert_eq!(info(&r.due().expect("sent")), ":Q1AAA    :hi{1");
    // more than it holds: the oldest goes, and the row's station with it once it is the one
    r.menu(&[0, 5, 1]);
    for i in 0..30 {
        hear(&mut r, &format!("Q3A{}{}", (b'A' + i / 10) as char, (b'A' + i % 10) as char));
        assert!(r.app.heard_at().is_some());
    }
    assert_eq!(r.app.heard(), 24);
    assert_eq!(on(&r), b"Q3AAG", "the last there is");
    r.tap(Key::Exit);
    assert_ne!(r.app.screen(), Screen::Heard);
    // off: nothing is heard, and what was stays
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    hear(&mut r, "Q9ZZZ");
    assert_eq!(r.app.heard(), 24);
}
