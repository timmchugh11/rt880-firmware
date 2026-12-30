//! PIN-5, channel-only mode: whatever is pressed, whatever comes in and whatever the cable asks, a slot on a channel stays on
//! channels, no channel is edited, and PTT transmits where the channel does. Hold # is the way out.
mod rig;
use ferrite_core_c::link::msg;
use rig::cable::ask;
use rig::Rig;
use rt880_app::keys::{Ev, Key};
use rt880_app::model::{Cmd, Item, SCOPE_BARS};
use rt880_app::{Screen, APRS_SLOT};

/// The slot that is active, with a channel on every one: slot A on the first.
fn on_channels() -> Rig {
    let mut r = Rig::new();
    // (this build's example channels are receive only until their owner says otherwise)
    for n in r.app.store().nums().collect::<Vec<_>>() {
        let mut c = r.app.store().get(n).unwrap();
        c.flags &= !ferrite_app_c::chan::FLAG_RX_ONLY;
        r.app.store_mut().put(c).unwrap();
    }
    r.app.set_value(Item::Region, 3);
    r.app.set_value(Item::Light, 0);
    r.app.set_value(Item::MenuTime, 0);
    for _ in 0..3 {
        r.run(1500);
        if r.app.slot(r.app.active()).chan.is_none() {
            r.hold(Key::Star);
        }
        assert!(r.app.slot(r.app.active()).chan.is_some());
        r.run(1500);
        r.tap(Key::Exit);
    }
    r.run(1500);
    assert_eq!(r.app.active(), 0);
    r
}

/// MENU 0 9 3 2, On.
fn chosen(r: &mut Rig) {
    assert_eq!(r.menu("0932"), Screen::Edit(Item::ChanOnly));
    r.tap(Key::Up);
    r.tap(Key::Menu);
    r.run(3500);
    assert!(r.app.settings().chan_only);
}

fn chans(r: &Rig) -> [Option<u16>; 3] {
    [0, 1, 2].map(|s| r.app.slot(s).chan)
}

/// Channel-only mode refused it, and said so; the slots are as they were.
fn refused(r: &mut Rig, what: &str, was: [rt880_app::Slot; 3]) {
    assert_eq!([0, 1, 2].map(|s| r.app.slot(s)), was, "{what}");
    r.says("Channel-only|hold # to leave");
    r.run(4000);
}

fn slots(r: &Rig) -> [rt880_app::Slot; 3] {
    [0, 1, 2].map(|s| r.app.slot(s))
}

/// SIDE2 held is the counter: it counts, and MENU, held reading or live, doesn't take the slot there.
#[test]
fn the_counter() {
    for hold in [false, true] {
        let mut r = on_channels();
        chosen(&mut r);
        let was = slots(&r);
        r.app.key(Ev::Down(Key::Side2));
        r.app.key(Ev::Long(Key::Side2));
        r.app.key(Ev::Up(Key::Side2));
        assert_eq!(r.app.screen(), Screen::Counter);
        r.live.counted = Some((44_612_500, -50));
        r.run(500);
        r.live.counted = None;
        r.says("446.125");
        if hold {
            r.tap(Key::Hash);
        }
        r.tap(Key::Menu);
        refused(&mut r, "MENU on the counter", was);
        assert_eq!(r.app.screen(), Screen::Counter, "still there to be read");
    }
}

/// Hold 1 is the scope: it shows the band and listens at the marker, but MENU doesn't tune there and PTT doesn't transmit there.
#[test]
fn the_scope() {
    let mut r = on_channels();
    chosen(&mut r);
    let was = slots(&r);
    r.hold(Key::Digit(1));
    assert_eq!(r.app.screen(), Screen::Scope);
    r.tap(Key::Up);
    r.tap(Key::Menu);
    refused(&mut r, "MENU on the scope", was);
    r.tap(Key::Side1);
    r.run(4000);
    assert!(r.app.scoping().unwrap().listen.is_some());
    while r.app.pop_cmd().is_some() {}
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(slots(&r), was);
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).all(|c| !matches!(c, Cmd::Tx(true))), "nothing on the air");
    r.app.key(Ev::Up(Key::Ptt));
    refused(&mut r, "PTT while listening", was);
    // its settings are a menu's
    r.hold(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Scope);
    refused(&mut r, "hold MENU", was);
    // back home, PTT transmits on the channel
    r.hold(Key::Exit);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!((r.app.screen(), slots(&r)), (Screen::Tx, was));
    r.app.key(Ev::Up(Key::Ptt));
}

/// A frequency from a list: the log's # (its page open as Console switches the mode on), and a saved broadcast station.
#[test]
fn the_lists() {
    let mut r = on_channels();
    let was = slots(&r);
    r.app.log_event(rt880_app::events::Event { seq: 0, src: 0, slot: 0, freq: 44_612_500, utc: 0, at: 0, text: ferrite_ui_c::text::Buf::from(b"109") });
    r.run(500);
    assert_eq!(r.menu("041"), Screen::Events);
    r.says("109");
    let mut s = *r.app.settings();
    s.chan_only = true;
    r.app.set_all(&s);
    r.tap(Key::Hash);
    refused(&mut r, "# in the log", was);
    let mut r = on_channels();
    let n = (0..400).find(|&n| r.app.store().get(n).is_none()).expect("a free channel");
    let mut c = r.app.store().get(0).unwrap();
    (c.num, c.zone, c.rx, c.cfg.mode, c.name) = (n, u16::MAX, 9_800_000, 6, *b"Station         ");
    r.app.store_mut().put(c).expect("saved");
    chosen(&mut r);
    let was = slots(&r);
    // (the view of the broadcast band, past the zones)
    let there = (0..30).any(|k| {
        if r.app.screen() != Screen::Home {
            r.hold(Key::Exit);
        }
        r.hold(Key::Exit);
        assert_eq!(r.app.screen(), Screen::Zones);
        (0..k).for_each(|_| r.tap(Key::Down));
        r.tap(Key::Menu);
        r.app.screen() == Screen::Channels(0xF4)
    });
    assert!(there);
    r.says("Station");
    r.tap(Key::Menu);
    refused(&mut r, "a station", was);
}

/// Reverse, held ALARM here and in the quick menu on Ferrite's radios (which the mode refuses): it is kept in the channel, and PTT
/// would transmit on the repeater's output.
#[test]
fn reverse() {
    let mut r = on_channels();
    r.hold(Key::Alarm);
    assert!(r.app.slot(0).reverse);
    r.hold(Key::Alarm);
    chosen(&mut r);
    let was = slots(&r);
    r.hold(Key::Alarm);
    refused(&mut r, "reverse", was);
}

/// What had the slot as the mode came on gives it back on the channel it left, not on a frequency: a scan of the band, the zone
/// watch, APRS mode, HF mode; and the mode switched on by Console does what the menu's does.
#[test]
fn what_had_the_slot_gives_back_a_channel() {
    type Do = fn(&mut Rig);
    let ways: [(&str, usize, Do, Do); 5] = [
        ("nothing", 0, |_| (), |_| ()),
        (
            "a scan",
            0,
            |r| {
                r.tap(Key::Side2);
                assert!(r.app.scanning());
                r.tap(Key::Exit);
            },
            |r| {
                if r.app.scanning() {
                    r.tap(Key::Side2);
                }
            },
        ),
        (
            "the zone watch",
            0,
            |r| {
                r.app.set_value(Item::Watch, 3);
                r.live.zone_heard = Some((0, 5));
                r.live.rx[0] = true;
                r.run(500);
                assert_eq!(r.app.slot(0).chan, Some(5));
            },
            |r| {
                (r.live.zone_heard, r.live.rx[0]) = (None, false);
                r.run(30_000);
            },
        ),
        (
            "APRS mode",
            APRS_SLOT,
            |r| {
                let mut s = *r.app.settings();
                s.set_callsign(b"Q0AAA");
                s.aprs_mode = true;
                r.app.set_all(&s);
                r.run(500);
                assert!(r.app.aprs_on() && r.app.slot(APRS_SLOT).f == 14_480_000);
            },
            |r| {
                let mut s = *r.app.settings();
                s.aprs_mode = false;
                r.app.set_all(&s);
                r.run(1000);
            },
        ),
        (
            "HF mode",
            0,
            |r| assert_eq!(r.menu("033"), Screen::Hf),
            |r| {
                r.hold(Key::Exit);
                r.run(1000);
            },
        ),
    ];
    let mut bad = vec![];
    for (name, s, on, off) in ways {
        for cable in [false, true] {
            let mut r = on_channels();
            while r.app.active() != s {
                r.run(1500);
                r.tap(Key::Exit);
            }
            let n = r.app.slot(s).chan;
            r.hold(Key::Star);
            assert_eq!(r.app.slot(s).chan, None, "V/M: on its VFO");
            r.run(1500);
            on(&mut r);
            if cable {
                let mut v = *r.app.settings();
                v.chan_only = true;
                r.app.set_all(&v);
                r.run(500);
            } else if name == "HF mode" {
                r.hold(Key::Menu);
                r.keys("932");
                assert_eq!(r.app.screen(), Screen::Edit(Item::ChanOnly));
                r.tap(Key::Up);
                r.tap(Key::Menu);
            } else {
                chosen(&mut r);
            }
            off(&mut r);
            r.run(1000);
            assert!(r.app.settings().chan_only);
            if r.app.slot(s).chan != n {
                bad.push(format!("after {name}, the mode by the {}: {:?} on {}", if cable { "cable" } else { "menu" }, r.app.slot(s).chan, r.app.slot(s).f));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// What Console asks: a slot's frequency or mode is refused in Ferrite's words, a channel isn't.
#[test]
fn the_cable() {
    use ferrite_core_c::link::{slot, tune as t};
    let mut r = on_channels();
    chosen(&mut r);
    let was = slots(&r);
    for (mask, rest) in [(slot::FREQ | slot::VFO, &43_300_000u32.to_le_bytes()[..]), (slot::VFO, &[]), (slot::POWER, &[2]), (slot::MODE, &[1])] {
        let mut p = vec![0];
        p.extend(mask.to_le_bytes());
        p.extend(rest);
        let (st, why) = ask(&mut r, msg::SLOT, &p);
        assert!(st != 0, "{mask:x}: {}", String::from_utf8_lossy(&why));
        assert_eq!(slots(&r), was);
    }
    assert_eq!(ask(&mut r, msg::TUNE, &[0, t::STEP, 1]).0, 0, "the next channel");
    assert!(chans(&r).iter().all(Option::is_some) && slots(&r) != was);
}

/// Any keys but the one that leaves, held and tapped, a side key held under others, with calls, counted and swept signals and the
/// zone watch: the slots stay on channels, the channels stay as they were (but for their own squelch, SIDE1 and the arrows), and what
/// is transmitted is the channel's.
#[test]
fn any_keys() {
    let threads: Vec<_> = (0..8u64)
        .map(|seed| {
            std::thread::spawn(move || {
                let mut r = on_channels();
                r.app.set_value(Item::Watch, [2, 3][seed as usize % 2]);
                chosen(&mut r);
                let store = |r: &Rig| {
                    (0..400u16)
                        .filter_map(|n| r.app.store().get(n))
                        .map(|mut c| {
                            c.cfg.squelch = 0;
                            c
                        })
                        .collect::<Vec<_>>()
                };
                let (was, mut x) = (store(&r), seed * 7919 + 1);
                let mut rnd = move |n: u64| {
                    x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                    (x >> 33) % n
                };
                let (mut log, mut keyed, mut seen) = (Vec::<String>::new(), 0, std::collections::BTreeSet::new());
                for step in 0..30_000 {
                    let k = match rnd(24) {
                        d @ 0..=9 => Key::Digit(d as u8),
                        10 | 11 => Key::Menu,
                        12 => Key::Exit,
                        13 | 14 => Key::Up,
                        15 => Key::Down,
                        16 => Key::Star,
                        17 => Key::Hash,
                        18 => Key::Ptt,
                        19 | 20 => Key::Side1,
                        21 | 22 => Key::Side2,
                        _ => [Key::Alarm, Key::Slot, Key::VfoMem][rnd(3) as usize],
                    };
                    let long = rnd(3) == 0 && k != Key::Hash;
                    let under = [None, None, None, None, Some(Key::Side1), Some(Key::Side2)][rnd(6) as usize].filter(|&u| u != k);
                    log.push(format!("{under:?} {k:?} {long}"));
                    under.into_iter().for_each(|u| r.app.key(Ev::Down(u)));
                    r.app.key(Ev::Down(k));
                    if k == Key::Ptt {
                        r.run(200);
                    } else {
                        r.app.key(if long { Ev::Long(k) } else { Ev::Short(k) });
                    }
                    r.app.key(Ev::Up(k));
                    under.into_iter().for_each(|u| r.app.key(Ev::Up(u)));
                    // what the receivers have
                    r.live.rx = [0, 1, 2].map(|_| rnd(4) == 0);
                    r.live.counted = (rnd(2) == 0).then(|| (44_612_500 + rnd(100) as u32 * 1250, -50));
                    r.live.zone_heard = (rnd(6) == 0 && r.app.zones_on()).then(|| (rnd(2) as u8, rnd(12) as u16));
                    if let Some(q) = r.app.scoping() {
                        (r.live.scope.centre, r.live.scope.n, r.live.scope.sweeps) = (q.centre, q.n, r.live.scope.sweeps.wrapping_add(1));
                        r.live.scope.bars = [40; SCOPE_BARS];
                        r.live.scope.bars[rnd(q.n as u64) as usize] = 150;
                    }
                    let ms = [100, 100, 300, 1200, 4000][rnd(5) as usize];
                    let last = |log: &Vec<String>| log[log.len().saturating_sub(12)..].join(", ");
                    for c in std::iter::from_fn(|| r.app.pop_cmd()) {
                        if matches!(c, Cmd::Tx(true) | Cmd::TxEmergency) {
                            keyed += 1;
                        }
                    }
                    r.run(ms);
                    seen.insert(format!("{:?}", r.app.screen()));
                    assert!(r.app.settings().chan_only);
                    for s in 0..3 {
                        let sl = r.app.slot(s);
                        let n = sl.chan.unwrap_or_else(|| panic!("{seed}, {step}: slot {s} on {} after {}", sl.f, last(&log)));
                        let c = r.app.store().get(n).expect("its channel");
                        assert_eq!((sl.f, sl.tone, sl.power, sl.reverse), (c.rx, c.cfg.tx_tone, c.cfg.power.min(2), c.cfg.reverse), "{seed}, {step}: slot {s} after {}", last(&log));
                    }
                }
                assert!(store(&r) == was, "{seed}: a channel was changed");
                assert!(keyed > 20, "{keyed}");
                seen
            })
        })
        .collect();
    let seen: std::collections::BTreeSet<String> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
    for s in ["Scope", "Counter", "Zones", "Channels", "Scan", "Entry", "Help"] {
        assert!(seen.iter().any(|x| x.starts_with(s)), "{s}: {seen:?}");
    }
}
