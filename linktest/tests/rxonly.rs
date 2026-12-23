//! The receive-only build (without the feature `transmit`): nothing in the UI ever asks for a key-up, whatever is pressed or
//! set. That the radio side couldn't do it either is proved as it is compiled (`rx_ok` in radio/src/main.rs).
//! cargo test --no-default-features --test rxonly
#![cfg(not(feature = "transmit"))]
use rt880_app::model::Item;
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
    }
}
