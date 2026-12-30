//! Nothing changes by looking: a page opened and its rows gone through, or a setting's choices gone through and left by EXIT, leaves
//! everything as it was, whatever else is on. By the keys, through every page of the menus.
mod rig;
use rig::Rig;
use rt880_app::keys::{Ev, Key};
use rt880_app::model::Item;
use rt880_app::{Screen, Slot, APRS_SLOT};

const PAGER_F: u32 = 43_998_750;

fn pager(mut r: Rig) -> Rig {
    r.app.set_value(Item::Pocsag, 1);
    r.run(1000);
    assert_eq!((r.app.value(Item::Pocsag), r.app.slot(APRS_SLOT).f), (1, PAGER_F));
    r
}

/// The ways out of a setting that aren't MENU: EXIT, EXIT held, the menu's time-out, PTT.
const OUT: [(&str, fn(&mut Rig)); 4] = [
    ("EXIT", |r| r.tap(Key::Exit)),
    ("EXIT held", |r| r.hold(Key::Exit)),
    ("the time-out", |r| r.run(11_000)),
    ("PTT", |r| {
        r.app.key(Ev::Down(Key::Ptt));
        r.run(200);
        r.app.key(Ev::Up(Key::Ptt));
        r.run(200);
        r.hold(Key::Exit);
    }),
];

/// 0 5 3 gone through with the pager on: it stays on, with slot C, until a mode is chosen with MENU (then one ends the other).
#[test]
fn the_pager_stays_on_when_aprs_mode_is_looked_at() {
    for (name, out) in OUT {
        for n in 0..4 {
            let mut r = pager(Rig::aprs("Q0AAA"));
            r.app.set_value(Item::MenuTime, 1);
            assert_eq!(r.menu("053"), Screen::Edit(Item::AprsMode));
            for _ in 0..n {
                r.tap(Key::Up);
                r.run(300);
                assert_eq!((r.app.value(Item::Pocsag), r.app.slot(APRS_SLOT).f), (1, PAGER_F), "still, with the choice on the screen");
            }
            out(&mut r);
            r.run(1000);
            assert_eq!((r.app.screen(), r.app.value(Item::Pocsag), r.app.value(Item::AprsMode)), (if name == "EXIT" { Screen::Group(5) } else { Screen::Home }, 1, 0), "{name} after {n}");
            assert_eq!(r.app.slot(APRS_SLOT).f, PAGER_F, "{name} after {n}");
            // the pager off: APRS mode, which it replaced, comes back
            r.app.set_value(Item::Pocsag, 0);
            assert_eq!(r.app.value(Item::AprsMode), 1, "{name} after {n}");
        }
    }
    let mut r = pager(Rig::aprs("Q0AAA"));
    r.menu("053");
    r.tap(Key::Up);
    r.tap(Key::Menu);
    r.run(1000);
    assert_eq!((r.app.value(Item::Pocsag), r.app.value(Item::AprsMode), r.app.slot(APRS_SLOT).f), (0, 1, 14_480_000), "MENU: chosen");
}

/// 0 4 2 2 the same with APRS mode and KISS, and what waits to be sent isn't lost.
#[test]
fn aprs_mode_and_its_messages_stay_when_the_pager_is_looked_at() {
    for (name, out) in OUT {
        for (path, it) in [("0422", Item::Pocsag), ("053", Item::AprsMode)] {
            for n in 1..4 {
                let mut r = Rig::aprs("Q0AAA");
                r.app.set_value(Item::MenuTime, 1);
                // a message to us: its ack is owed, and it is still when the setting has been looked at
                r.hear("Q1BBB", "APRS", &[], b":Q0AAA-7  :hello{12");
                assert_eq!(r.menu(path), Screen::Edit(it));
                for _ in 0..n {
                    r.tap(Key::Up);
                }
                r.run(200);
                out(&mut r);
                r.run(1000);
                assert_eq!((r.app.value(Item::Pocsag), r.app.value(Item::AprsMode)), (0, 1), "{path}, {name} after {n}");
                let f = r.due().unwrap_or_else(|| panic!("the ack is lost: {path}, {name} after {n}"));
                assert!(String::from_utf8_lossy(&f).contains("ack12"));
            }
        }
    }
    for (name, out) in OUT {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::MenuTime, 1);
        r.app.set_value(Item::AprsMode, 2);
        r.menu("0422");
        r.tap(Key::Up);
        r.run(500);
        out(&mut r);
        r.run(500);
        assert_eq!((r.app.value(Item::Pocsag), r.app.value(Item::AprsMode)), (0, 2), "{name}: KISS has the cable still");
    }
}

/// PWR-24.3: Auto left by SIDE1 and SIDE2 waits for the battery to come up again; to look at the setting isn't to choose it, to choose
/// it is. And its level gone through doesn't start the mode.
#[test]
fn low_power_mode_is_not_started_by_looking() {
    let mut r = Rig::new();
    r.live.battery_pct = 15;
    r.app.set_value(Item::LpmBelow, 1); // 20 %
    r.app.set_value(Item::Lpm, 2);
    r.run(1000);
    assert!(r.app.low_power());
    let both = |r: &mut Rig| {
        [Key::Side1, Key::Side2].into_iter().for_each(|k| r.app.key(Ev::Down(k)));
        r.run(1500);
        [Key::Side1, Key::Side2].into_iter().for_each(|k| r.app.key(Ev::Long(k)));
        [Key::Side1, Key::Side2].into_iter().for_each(|k| r.app.key(Ev::Up(k)));
        r.run(500);
    };
    both(&mut r);
    assert_eq!((r.app.low_power(), r.app.value(Item::Lpm)), (false, 2));
    for (n, out) in [(0, 0), (1, 0), (2, 1), (3, 1)] {
        assert_eq!(r.menu("0772"), Screen::Edit(Item::Lpm));
        (0..n).for_each(|_| r.tap(Key::Up));
        r.run(500);
        OUT[out].1(&mut r);
        r.run(2000);
        assert_eq!((r.app.low_power(), r.app.value(Item::Lpm)), (false, 2), "{n} up, {}", OUT[out].0);
    }
    // chosen: Off and Auto again
    for (n, v) in [(1, 0), (2, 2)] {
        r.menu("0772");
        (0..n).for_each(|_| r.tap(Key::Up));
        r.tap(Key::Menu);
        r.run(1000);
        assert_eq!((r.app.value(Item::Lpm), r.app.low_power()), (v, v == 2));
    }
    // the level: 20 % with the battery at 45, past 50 and 60 and back
    let mut r = Rig::new();
    r.live.battery_pct = 45;
    r.app.set_value(Item::LpmBelow, 1);
    r.app.set_value(Item::Lpm, 2);
    r.run(1000);
    assert_eq!(r.menu("0773"), Screen::Edit(Item::LpmBelow));
    for _ in 0..12 {
        r.tap(Key::Up);
        r.run(500);
        assert_eq!((r.app.low_power(), r.app.screen()), (false, Screen::Edit(Item::LpmBelow)));
    }
    r.tap(Key::Exit);
    r.run(1000);
    assert!(!r.app.low_power());
}

/// The watch hold 4 puts back on is the last one chosen, not one gone through.
#[test]
fn hold_4_has_the_watch_that_was_chosen() {
    let mut r = Rig::new();
    r.app.set_value(Item::Watch, 1);
    r.hold(Key::Digit(4));
    assert_eq!(r.app.value(Item::Watch), 0);
    assert_eq!(r.menu("7"), Screen::Edit(Item::Watch));
    for _ in 0..3 {
        r.tap(Key::Up);
    }
    r.tap(Key::Exit);
    r.hold(Key::Exit);
    r.hold(Key::Digit(4));
    assert_eq!(r.app.value(Item::Watch), 1);
}

/// What must be as it was: Ferrite's settings record, the values shown at every row, the slots, and what is on.
#[derive(Clone, PartialEq, Debug)]
struct State {
    set: ferrite_app_c::settings::Settings,
    values: Vec<(Item, u8)>,
    slots: [Slot; 3],
    active: usize,
    muted: u8,
    on: [bool; 5],
}

fn state(r: &Rig, items: &[Item]) -> State {
    let a = &r.app;
    State {
        set: *a.settings(),
        values: items.iter().map(|&it| (it, a.value(it))).collect(),
        slots: [0, 1, 2].map(|s| a.slot(s)),
        active: a.active(),
        muted: a.muted(),
        on: [a.aprs_on(), a.low_power(), a.zones_on(), a.scanning(), a.watch() != 0],
    }
}

/// The parts of it that aren't as they were.
fn diff(a: &State, b: &State) -> String {
    let (a, b) = (format!("{a:?}"), format!("{b:?}"));
    a.split(", ").zip(b.split(", ")).filter(|(x, y)| x != y).map(|(x, y)| format!("{x} -> {y}")).take(6).collect::<Vec<_>>().join("; ")
}

/// Every page and setting of the menus, by the digits that open it.
fn paths() -> Vec<(String, Screen)> {
    let mut all: Vec<(String, Screen)> = vec![];
    let mut open = vec![String::new()];
    while let Some(p) = open.pop() {
        for d in 0..10 {
            let q = format!("{p}{d}");
            let s = Rig::new().menu(&q);
            if s != Screen::Home && !all.iter().any(|(_, t)| *t == s) {
                all.push((q.clone(), s));
                if matches!(s, Screen::Group(_) | Screen::More) && q.len() < 4 {
                    open.push(q);
                }
            }
        }
    }
    all
}

/// On a radio as `start` has it.
fn looked_at(start: impl Fn() -> Rig) {
    let all = paths();
    let items: Vec<Item> = all.iter().filter_map(|(_, s)| if let Screen::Edit(it) = s { Some(*it) } else { None }).collect();
    assert!(all.len() > 140 && items.len() > 90, "{} pages, {} settings", all.len(), items.len());
    let start = || {
        let mut r = start();
        r.run(3000);
        r
    };
    let mut bad = vec![];
    for (p, s) in &all {
        // (HF mode is on by opening it: a mode, as in Ferrite)
        if *s == Screen::Hf {
            continue;
        }
        let mut r = start();
        let was = state(&r, &items);
        let edit = matches!(s, Screen::Edit(_));
        for n in 0..if edit { 10 } else { 1 } {
            let at = r.menu(p);
            r.run(300);
            // (a page's rows; a setting's choices, from both ends)
            (0..if edit { n } else { 4 }).for_each(|_| r.tap(if n % 2 == 1 { Key::Up } else { Key::Down }));
            r.run(300);
            r.tap(Key::Exit);
            r.run(3000);
            let now = state(&r, &items);
            if now != was {
                bad.push(format!("{p} {at:?} after {n}: {}", diff(&was, &now)));
                break;
            }
        }
    }
    assert!(bad.is_empty(), "{} of them:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn nothing_by_looking() {
    looked_at(Rig::new);
}

#[test]
fn nothing_by_looking_in_aprs_mode() {
    looked_at(|| {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::Digi, 1);
        r.app.set_value(Item::AutoReply, 1);
        r
    });
}

#[test]
fn nothing_by_looking_with_kiss() {
    looked_at(|| {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::AprsMode, 2);
        r
    });
}

#[test]
fn nothing_by_looking_with_the_pager() {
    looked_at(|| pager(Rig::aprs("Q0AAA")));
}

#[test]
fn nothing_by_looking_in_low_power_mode() {
    looked_at(|| {
        let mut r = Rig::aprs("Q0AAA");
        r.live.battery_pct = 15;
        r.app.set_value(Item::Lpm, 2);
        r
    });
}

/// Values the lists don't have, as Console or another version writes them.
#[test]
fn nothing_by_looking_at_values_no_list_has() {
    looked_at(|| {
        let mut r = Rig::new();
        let mut s = *r.app.settings();
        (s.tx_timeout, s.dtmf_ms, s.dtmf_delay, s.scope_step, s.scope_dwell, s.lpm_below, s.scan_resume, s.region) = (95, 73, 133, 77, 9, 33, 0, 0);
        r.app.set_all(&s);
        r
    });
}
