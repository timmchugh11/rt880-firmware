//! Every way of sending there is besides PTT's voice, each tried in both kinds of build: a build that transmits sends in each
//! (so the test does try it), a receive-only one in none. PTT and the keys: tests/rxonly.rs. That the radio side of a
//! receive-only build couldn't send either is proved as it is compiled (`rx_ok` in radio/src/main.rs).
//! cargo test --test sends, and with --no-default-features
mod rig;
use ferrite_app_c::aprs_live::uaprs::kiss::encode;
use ferrite_app_c::settings::Settings;
use ferrite_console_core::aprs::msg_send_payload;
use ferrite_core_c::link::{build, msg, MAX_WIRE};
use ferrite_core_c::msg::XbCfg;
use rig::{frame, Rig};
use rt880_app::link::{Link, Port};
use rt880_app::model::{Item, XB_TX_ENABLED};
use rt880_app::packet::FRAME_MAX;
use rt880_app::xbfake::{Pair, Signal};
use rt880_app::{App, Cmd, Ev, Key, Live, Screen, TRANSMITS};

struct Nowhere;
impl Port for Nowhere {
    fn write(&mut self, _: &[u8]) {}
}

struct Radio {
    r: Rig,
    link: Link,
}

impl Radio {
    /// A callsign, APRS mode, a region and a place: all that sending asks for.
    fn new() -> Radio {
        let mut r = Rig::aprs("Q0AAA");
        let mut s = *r.app.settings();
        s.fixed_on = true;
        (s.fixed.lat, s.fixed.lon) = (515_000_000, -1_250_000);
        r.app.set_all(&s);
        r.run(30_000);
        Radio { r, link: Link::new() }
    }

    fn hear(&mut self, from: &str, via: &[&str], info: &[u8]) {
        self.link.packet(&mut self.r.app, &frame(from, "APRS", via, info), &mut Nowhere);
    }

    /// A request from the cable.
    fn ask(&mut self, ty: u8, p: &[u8]) {
        let mut w = [0u8; MAX_WIRE];
        let n = build(ty, 7, p, &mut w).unwrap();
        for &b in [0].iter().chain(&w[..n]) {
            self.link.feed(b);
        }
        self.link.poll(&mut self.r.app, &mut Nowhere);
    }

    /// How many packets go out in `s` seconds of a clear channel; nothing is keyed otherwise.
    fn sent(&mut self, s: u32) -> usize {
        let (mut n, mut f) = (0, [0; FRAME_MAX]);
        for _ in 0..s {
            if self.link.packet_due(&mut self.r.app, &mut f).is_some() {
                n += 1;
                self.link.packet_sent(&mut self.r.app, Ok(700));
            }
            self.link.poll(&mut self.r.app, &mut Nowhere);
            self.r.run(1000);
            while let Some(c) = self.r.app.pop_cmd() {
                assert!(!matches!(c, Cmd::Tx(true) | Cmd::TxEmergency | Cmd::Keyed(1..) | Cmd::Dtmf(_)));
            }
        }
        n
    }
}

fn tried(what: &str, r: &mut Radio, s: u32) {
    let n = r.sent(s);
    assert_eq!(n > 0, TRANSMITS, "{what}: {n} packets");
}

#[test]
fn aprs() {
    let on = |it: Item, v: u8| {
        let mut r = Radio::new();
        r.r.app.set_value(it, v);
        r
    };
    tried("a beacon every ten minutes", &mut on(Item::Beacon, 5), 3_600);
    let mut r = on(Item::Beacon, 1);
    r.ask(msg::BEACON, &[]);
    tried("a beacon asked for over the cable", &mut r, 60);
    let mut r = Radio::new();
    r.ask(msg::MSG_SEND, &msg_send_payload("Q0ABC", "hello").unwrap());
    tried("a message from Console", &mut r, 120);
    let mut r = Radio::new();
    r.hear("Q0ABC-9", &[], b":Q0AAA-7  :hello{12");
    tried("an acknowledgment", &mut r, 60);
    let mut r = on(Item::Beacon, 9); // (it answers only with automatic beacons on: hourly ones, the first of them gone)
    assert_eq!(r.sent(60), TRANSMITS as usize);
    r.hear("Q0ABC-9", &[], b":Q0AAA-7  :?APRSP");
    tried("an answer to a question", &mut r, 300);
    let mut r = on(Item::Digi, 1);
    r.hear("Q0ABC-9", &["WIDE1-1"], b">on the road");
    tried("a packet repeated", &mut r, 60);
}

#[test]
fn kiss() {
    let mut r = Radio::new();
    r.r.app.set_value(Item::AprsMode, 2);
    r.sent(2);
    let mut b = vec![];
    encode(0, &frame("Q0APP-3", "APRS", &[], b">hello"), |x| b.push(x));
    for x in b {
        r.link.feed(x);
    }
    tried("a frame of KISS's app", &mut r, 60);
}

/// With the leave its own tests have (the radio's has none: `XB_TX_ENABLED`), and the made-up second chip.
#[test]
fn crossband() {
    assert!(!XB_TX_ENABLED);
    let (mut app, mut pair, live, mut ms) = (App::new(), Pair::new(), Live { minutes: 0xFFFF, battery_pct: 80, ..Live::new() }, 0);
    app.xb_allow();
    app.set_all(&Settings { xb: XbCfg { hang_ds: 0, timeout_10s: 3, ..XbCfg::DEFAULT }, backlight: 0, ..Settings::DEFAULT });
    let mut run = |app: &mut App, pair: &mut Pair, n: u32| {
        let mut aired = 0;
        for _ in 0..n / 10 {
            ms += 10;
            pair.at(ms);
            app.xb_step(ms, pair);
            app.tick(ms, &live);
            aired += pair.air().is_some() as u32;
        }
        aired
    };
    run(&mut app, &mut pair, 2_000);
    app.set_value(Item::Region, 3);
    for (s, f) in [(0, 14_550_000), (1, 43_350_000)] {
        app.set_freq(s, f);
        [Item::Mode, Item::Tones, Item::Offset].into_iter().for_each(|it| app.set_value(it, 0));
    }
    let tap = |app: &mut App, k: Key| [Ev::Down(k), Ev::Short(k), Ev::Up(k)].into_iter().for_each(|e| app.key(e));
    for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(4)] {
        tap(&mut app, k);
    }
    assert_eq!(app.screen(), Screen::Crossband);
    tap(&mut app, Key::Hash);
    assert_eq!(app.xb_on(), TRANSMITS);
    run(&mut app, &mut pair, 500);
    pair.world[0] = Some(Signal { f: 14_550_000, tone: 0, dbm: -80 });
    let aired = run(&mut app, &mut pair, 5_000);
    assert_eq!((app.xb_on(), aired > 0), (TRANSMITS, TRANSMITS), "{aired}");
}
