//! The tx-bench build's keying over the cable (app/src/bench.rs): what it checks, what ends it, and that nothing but the
//! bench's tone is asked for. In a program of its own, since the key is held in statics. (What the radio side makes of it,
//! the PA held off, is checked as that is compiled: radio/src/main.rs, `dry_ok`.)
#![cfg(feature = "tx-bench")]
use ferrite_core_c::link::{self as wire, build, key, msg, state, Status, MAX_WIRE};
use rt880_app::link::{Link, Port, VERSION};
use rt880_app::model::Item;
use rt880_app::{bench, App, Cmd, Ev, Key, Live, Screen};

struct Out(Vec<u8>);

impl Port for Out {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

struct Radio {
    app: App,
    link: Link,
    now: u32,
    /// What the radio side reports back: 0 idle, 1 keyed, 2 stopped.
    tx: (u8, &'static str),
}

impl Radio {
    fn new() -> Radio {
        let mut r = Radio { app: App::new(), link: Link::new(), now: 2_000, tx: (0, "") };
        r.tick(0);
        r.app.set_value(Item::Region, 3);
        let a = r.app.active();
        r.app.set_freq(a, 43_350_000);
        r.cmds();
        r
    }

    fn tick(&mut self, ms: u32) {
        self.now += ms;
        self.app.tick(self.now, &Live { tx_state: self.tx.0, tx_why: self.tx.1, ..Live::new() });
    }

    fn cmds(&mut self) -> Vec<Cmd> {
        std::iter::from_fn(|| self.app.pop_cmd()).collect()
    }

    fn ask(&mut self, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        let mut w = [0u8; MAX_WIRE];
        let n = wire::build(ty, 1, p, &mut w).unwrap();
        let mut out = Out(Vec::new());
        self.link.feed(0);
        w[..n].iter().for_each(|&b| self.link.feed(b));
        self.link.poll(&mut self.app, &mut out);
        let end = out.0.iter().rposition(|&b| b == 0).expect("an answer");
        let f = wire::parse(&mut out.0[..end]).expect("a frame");
        assert_eq!(f.ty, ty | wire::ANSWER);
        (f.payload[0], f.payload[1..].to_vec())
    }

    fn key(&mut self, p: &[u8]) -> Result<(), String> {
        match self.ask(msg::KEY, p) {
            (0, _) => Ok(()),
            (s, why) if s == Status::Invalid as u8 => Err(String::from_utf8(why).unwrap()),
            (s, _) => panic!("status {s}"),
        }
    }
}

const ON: [u8; 6] = [key::PTT, key::ON, key::ACTIVE, 0xE8, 0x03, 0]; // 1000 Hz, quiet
const ALIVE: [u8; 2] = [key::PTT, key::ALIVE];
const OFF: [u8; 2] = [key::PTT, key::OFF];

/// One test: the key is one for the whole program.
#[test]
fn keyed_over_the_cable() {
    let mut r = Radio::new();
    // it says what it is
    assert!(VERSION.ends_with("-bench"));
    let hello = r.ask(msg::HELLO, &[]).1;
    assert_eq!(hello[3 + 1 + VERSION.len()] & !build::UNOFFICIAL, build::TX_DRY_ON | build::BENCH);
    assert_eq!(r.ask(msg::STATE, &[]).1[2] & (state::DRY | state::TX), state::DRY);

    // keyed, with its tone, by the same command a PTT gives; and let go
    assert_eq!(r.key(&ALIVE), Err("not keyed".into()));
    assert_eq!(r.key(&ON), Ok(()));
    assert_eq!((r.app.screen(), bench::keyed(), bench::source()), (Screen::Tx, true, (1000, false)));
    assert_eq!(r.cmds(), [Cmd::Tx(true)]);
    assert_ne!(r.ask(msg::STATE, &[]).1[2] & state::TX, 0);
    assert_eq!(r.key(&ON), Err("already transmitting".into()));
    r.tx = (1, "");
    r.tick(1_000);
    // the keypad sends no DTMF (after it the microphone would be on)
    r.app.key(Ev::Down(Key::Digit(5)));
    r.app.key(Ev::Up(Key::Digit(5)));
    assert_eq!(r.cmds(), []);
    assert_eq!(r.key(&OFF), Ok(()));
    assert_eq!(r.cmds(), [Cmd::Tx(false)]);
    r.tx = (0, "");
    r.tick(10);
    assert!(!bench::keyed() && !(r.ask(msg::STATE, &[]).1[2] & state::TX != 0));
    assert_eq!(r.key(&OFF), Ok(()), "unkeying is always fine");
    assert_eq!(r.cmds(), []);

    // no keepalive for 2 s
    r.key(&ON).unwrap();
    r.tx = (1, "");
    r.tick(1_900);
    assert_eq!(r.key(&ALIVE), Ok(()));
    r.tick(1_999);
    assert!(bench::keyed());
    r.tick(1);
    assert_eq!(r.cmds(), [Cmd::Tx(true), Cmd::TxCut]);
    assert_eq!(r.key(&ALIVE), Err("ended: no keepalive for 2 s".into()));
    r.tx = (0, "");

    // 10 s, however often it asks
    r.tick(10);
    r.key(&ON).unwrap();
    let t0 = r.now;
    r.tx = (1, "");
    while r.key(&ALIVE).is_ok() {
        r.tick(500);
        assert!(r.now - t0 <= bench::KEY_MS);
    }
    assert_eq!((r.now - t0, r.cmds()), (bench::KEY_MS, vec![Cmd::Tx(true), Cmd::TxCut]));
    assert_eq!(r.key(&ALIVE), Err("ended: 10 s, the bench's limit".into()));
    r.tx = (0, "");

    // the operator's PTT ends it, and keys only when pressed again
    r.tick(10);
    r.key(&ON).unwrap();
    r.cmds();
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.cmds(), [Cmd::TxCut]);
    assert_eq!(r.key(&ALIVE), Err("ended: PTT pressed on the radio".into()));
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.cmds(), []);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!((r.cmds(), bench::keyed()), (vec![Cmd::Tx(true)], false), "his own, with the microphone");
    assert_eq!(r.key(&ON), Err("already transmitting".into()));
    assert_eq!(r.key(&OFF), Ok(()));
    assert_eq!(r.cmds(), [], "the cable doesn't end his");
    r.app.key(Ev::Up(Key::Ptt));
    r.cmds();

    // the radio side wouldn't, or stopped it
    r.tick(40_000);
    r.key(&ON).unwrap();
    r.tx = (2, "not calibrated here");
    r.tick(10);
    r.tick(10);
    assert_eq!(r.key(&ALIVE), Err("ended on the radio".into()));
    r.tx = (0, "");
    r.cmds();

    // what PTT refuses: out of the band, receive only, an emergency frequency (never the prompt); and nonsense
    let a = r.app.active();
    for (f, why) in [(44_600_625, "Out of band"), (14_550_000 + 1_000_000, "Out of band"), (40_605_000, "emergency frequency")] {
        r.tick(10);
        r.app.set_freq(a, f);
        let e = r.key(&ON).unwrap_err();
        assert!(e.starts_with(why), "{f}: {e}");
        assert!(!bench::keyed() && r.app.screen() != Screen::Emergency);
        assert!(!r.cmds().iter().any(|c| matches!(c, Cmd::Tx(true) | Cmd::TxEmergency)));
    }
    r.app.set_freq(a, 43_350_000);
    for bad in [&[key::PTT, key::ON, key::ACTIVE, 10, 0, 0][..], &[key::PTT, key::ON, key::ACTIVE, 0, 0, 2], &[key::PTT, key::ON, key::ACTIVE, 0], &[key::PTT, key::ON, (a as u8 + 1) % 3]] {
        assert!(r.key(bad).is_err(), "{bad:?}");
        assert!(!bench::keyed());
    }
    assert_eq!(r.cmds(), []);
    // test packets (APRS): when they are due, and that Ferrite's own modem reads what the radio side is told to send
    use ferrite_core_c::audio::uafsk::{demod::Config, Demodulator};
    assert_eq!(r.key(&[key::PTT, key::ON, a as u8, 40, 2 | 30 << 2, 2]), Ok(()));
    assert_eq!((bench::source(), bench::packets(r.now)), ((0, false), None), "a pause first");
    let way = bench::packets(r.now + 300).expect("then the first");
    assert_eq!(way, bench::Way { low: 40, high: 60, both: false, own_dev: true });
    let mut rx: Demodulator = Demodulator::new(Config::new(12_000));
    let (mut phase, mut heard, mut bits) = (0f64, Vec::new(), 0);
    for _ in 0..3 {
        bench::packet(|mark| {
            bits += 1;
            for _ in 0..10 {
                phase += std::f64::consts::TAU * if mark { 1200.0 } else { 2200.0 } / 12_000.0;
                rx.push((phase.sin() * 16_000.0) as i16, |f| heard.push(f.to_vec()));
            }
            true
        });
        (0..3_000).for_each(|_| rx.push(0, |f| heard.push(f.to_vec())));
    }
    assert_eq!(heard.len(), 3, "each read");
    assert!(heard[1].ends_with(b"\x03\xF0:N0CALL-9 :RT-880 transmit test 02, the quick brown fox jumps{02"), "{:?}", String::from_utf8_lossy(&heard[1]));
    assert!(bits / 3 < 1_400, "one is under the transmitter's clock's 1.5 s: {bits}");
    // the time one takes, with the cable not read, isn't silence on it
    r.tx = (1, "");
    r.now += 1_100;
    bench::sent(1_100, r.now);
    assert_eq!((bench::packets(r.now + 299), bench::packets(r.now + 300)), (None, Some(way)));
    r.tick(1_999);
    assert!(bench::keyed());
    r.tick(1);
    assert!(!bench::keyed() && bench::packets(r.now).is_none());
    r.tx = (0, "");
    r.tick(10);
    r.cmds();
    assert!(r.key(&[key::PTT, key::ON, a as u8, 128, 0, 2]).is_err());
    // no tone, the chip's output at its most
    assert_eq!(r.key(&[key::PTT, key::ON, a as u8, 0, 0, 1]), Ok(()));
    assert_eq!(bench::source(), (0, true));
}
