//! The receive-only build (without the feature `transmit`): nothing in the UI ever asks for a key-up, whatever is pressed or
//! set. That the radio side couldn't do it either is proved as it is compiled (`rx_ok` in radio/src/main.rs).
//! cargo test --no-default-features --test rxonly
#![cfg(not(feature = "transmit"))]
use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
use rt880_app::model::Item;
use rt880_app::packet::FRAME_MAX;
use rt880_app::{App, Cmd, Ev, Key, Live, Screen};

fn quiet(app: &mut App, what: &str) {
    while let Some(c) = app.pop_cmd() {
        assert!(!matches!(c, Cmd::Tx(true) | Cmd::TxEmergency | Cmd::Keyed(1..) | Cmd::Dtmf(_)), "{what}: a transmit command");
    }
}

#[test]
fn it_says_so() {
    assert!(!rt880_app::TRANSMITS);
    assert!(rt880_app::link::VERSION.ends_with("-rx"), "{}", rt880_app::link::VERSION);
}

/// PTT on every band, in every region, with Extend TX and without: refused, and no command.
#[test]
fn ptt_does_nothing_anywhere() {
    for region in 0..12 {
        for extend in 0..2 {
            let mut app = App::new();
            app.set_value(Item::Region, region);
            app.set_value(Item::ExtendTx, extend);
            let a = app.active();
            for f in [2_850_000, 5_150_000, 7_020_000, 12_150_000, 14_550_000, 14_650_000, 22_350_000, 24_300_000, 43_350_000, 44_600_625, 46_250_000, 90_200_000, 129_700_000] {
                app.set_freq(a, f);
                for mode in [0, 1] {
                    app.set_mode(a, mode);
                    assert_eq!(rt880_app::tx_refusal(&app).map(|r| r.0), Some("Receive only"), "{f}");
                    for _ in 0..2 {
                        // (twice: an emergency frequency's second press)
                        app.key(Ev::Down(Key::Ptt));
                        assert!(app.screen() != Screen::Tx && app.screen() != Screen::Emergency);
                        app.key(Ev::Up(Key::Ptt));
                    }
                    quiet(&mut app, "PTT");
                }
            }
        }
    }
}

/// Two hundred thousand keys at random, PTT and the held ones among them, with the clock running.
#[test]
fn no_key_finds_a_way() {
    let mut keys: Vec<Key> = (0..10).map(Key::Digit).collect();
    keys.extend([Key::Star, Key::Hash, Key::Menu, Key::Up, Key::Down, Key::Exit, Key::Side1, Key::Side2, Key::Alarm, Key::Ptt]);
    let (mut app, mut seed, mut t) = (App::new(), 0x2026_1223u32, 1u32);
    app.set_value(Item::Region, 3);
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for _ in 0..200_000 {
        let k = keys[next(keys.len())];
        app.key(Ev::Down(k));
        app.key(if next(4) == 0 { Ev::Long(k) } else { Ev::Short(k) });
        app.key(Ev::Up(k));
        t = t.wrapping_add(next(400) as u32);
        app.tick(t, &Live::new());
        quiet(&mut app, "a key");
        assert!(app.packet_due(&mut [0; FRAME_MAX]).is_none(), "a packet to send");
    }
}

/// A blank SPI flash, for the messages.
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

/// APRS mode with a callsign: a message to us is kept and shown, and neither it nor anything asked of the radio is sent.
#[test]
fn a_message_is_shown_and_not_acknowledged() {
    let mut app = App::new();
    app.mount(Box::leak(Box::new(Spi(vec![0xFF; 4 << 20]))));
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    s.region = 3;
    s.aprs_mode = true;
    s.set_callsign(b"Q0TEST");
    app.set_all(&s);
    let (mut t, mut out) = (1u32, [0u8; FRAME_MAX]);
    let mut run = |app: &mut App, ms: u32| {
        for _ in 0..ms / 50 {
            t += 50;
            app.tick(t, &Live::new());
            quiet(app, "APRS mode");
            assert!(app.packet_due(&mut out).is_none(), "a packet to send");
        }
    };
    run(&mut app, 2000);
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let mut f = [0u8; FRAME_MAX];
    let n = Frame::new(a("Q0ABC-9"), a("APRS"), &[], b":Q0TEST-7 :hello{12").unwrap().write(&mut f).unwrap();
    app.packet(&f[..n]);
    assert!(matches!(app.screen(), Screen::Msg), "it opens over home");
    run(&mut app, 60_000);
    // MENU would reply, # and PTT write a new one
    for k in [Key::Menu, Key::Ptt, Key::Hash] {
        app.key(Ev::Down(k));
        app.key(Ev::Short(k));
        app.key(Ev::Up(k));
        assert!(!matches!(app.screen(), Screen::Text), "{k:?} writes a message");
        run(&mut app, 1000);
    }
    // the stations heard are kept, and a message to one from its page isn't written either
    let n = Frame::new(a("Q0XYZ-9"), a("APRS"), &[], b"!5130.12N/00007.51W>on the road").unwrap().write(&mut f).unwrap();
    app.packet(&f[..n]);
    assert_eq!(app.heard(), 2);
    app.key(Ev::Down(Key::Exit));
    app.key(Ev::Long(Key::Exit));
    app.key(Ev::Up(Key::Exit));
    run(&mut app, 1000);
    for (k, on) in [(Key::Menu, None), (Key::Digit(0), None), (Key::Digit(5), None), (Key::Digit(1), Some(Screen::Heard)), (Key::Menu, Some(Screen::Station)), (Key::Menu, Some(Screen::Station))] {
        app.key(Ev::Down(k));
        app.key(Ev::Short(k));
        app.key(Ev::Up(k));
        assert!(on.is_none_or(|s| app.screen() == s), "{k:?}");
        run(&mut app, 100);
    }
}
