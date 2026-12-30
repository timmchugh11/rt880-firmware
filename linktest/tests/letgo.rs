//! PTT let go: the transmitter is still on until the main loop has run the app's command, after the keys and the tick of that pass.
//! Nothing is written to the flash until then, whatever other key is held or let go in the same pass (an erase takes 0.1 s and more,
//! on the air). A ten times longer soak found it: 2 held, its half second up as PTT was let go.
mod rig;
use rig::Rig;
use rt880_app::model::{Cmd, Item};
use rt880_app::{Ev, Key, Screen};

/// Slot A on a channel it may transmit on, or on its VFO.
fn radio(channel: bool) -> Rig {
    let mut r = Rig::new();
    // (this build's example channels are receive only until their owner says otherwise)
    for n in r.app.store().nums().collect::<Vec<_>>() {
        let mut c = r.app.store().get(n).unwrap();
        c.flags &= !ferrite_app_c::chan::FLAG_RX_ONLY;
        r.app.store_mut().put(c).unwrap();
    }
    r.app.set_value(Item::Region, 3);
    r.app.set_value(Item::Light, 0);
    r.run(1500);
    for _ in 0..2 {
        if r.app.slot(0).chan.is_some() != channel {
            r.hold(Key::Star);
            r.run(1500);
        }
    }
    r.run(8000); // (the slots saved)
    assert_eq!((r.app.active(), r.app.slot(0).chan.is_some(), r.app.screen()), (0, channel, Screen::Home));
    r
}

/// `k` down, then PTT, on the air for a while.
fn on_the_air(r: &mut Rig, k: Key) {
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Down(Key::Ptt));
    r.run(100);
    let mut keyed = false;
    while let Some(c) = r.app.pop_cmd() {
        keyed |= c == Cmd::Tx(true);
    }
    assert!(keyed, "{k:?}: not keyed, {:?}", r.app.screen());
    r.live.tx_state = 1;
    r.run(200);
    assert_eq!(r.app.screen(), Screen::Tx);
}

const KEYS: [Key; 19] = [
    Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5), Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9),
    Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Star, Key::Hash, Key::Side1, Key::Side2, Key::Alarm,
];

#[test]
fn nothing_is_written_in_the_pass_that_lets_go() {
    let mut wrote = Vec::new();
    for channel in [true, false] {
        for k in KEYS {
            for ev in [Ev::Long(k), Ev::Short(k), Ev::Repeat(k)] {
                let mut r = radio(channel);
                on_the_air(&mut r, k);
                let was = r.chip.0.borrow().ops;
                // the main loop's pass: the keys, the tick with the transmitter still on, then the command
                r.app.key(Ev::Up(Key::Ptt));
                r.app.key(ev);
                r.now += 10;
                r.app.tick(r.now, &r.live);
                if r.chip.0.borrow().ops != was {
                    wrote.push((channel, ev));
                }
                let mut off = false;
                while let Some(c) = r.app.pop_cmd() {
                    off |= c == Cmd::Tx(false);
                }
                assert!(off, "{ev:?}: the transmitter isn't told to go off");
            }
        }
    }
    assert!(wrote.is_empty(), "written on the air: {wrote:?}");
}

/// Once it is off the keys are as ever: 2 held changes the channel's power, and that is kept.
#[test]
fn and_after_it_the_keys_work() {
    let mut r = radio(true);
    let was = r.app.slot(0).power;
    on_the_air(&mut r, Key::Digit(2));
    r.app.key(Ev::Up(Key::Ptt));
    r.app.key(Ev::Long(Key::Digit(2)));
    assert_eq!(r.app.slot(0).power, was);
    r.app.key(Ev::Up(Key::Digit(2)));
    r.run(100);
    while r.app.pop_cmd().is_some() {}
    r.live.tx_state = 0;
    r.run(100);
    r.hold(Key::Digit(2));
    assert_ne!(r.app.slot(0).power, was);
    let (n, now) = (r.app.slot(0).chan.unwrap(), r.app.slot(0).power);
    assert_eq!(r.app.store().get(n).unwrap().cfg.power as u8, now as u8);
}
