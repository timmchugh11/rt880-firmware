//! Console writes a list while the radio's own page of it is open: what was begun on the radio is of the entry it was begun on, not of
//! whichever has its place now.
mod rig;
use ferrite_app_c::data::RangePreset;
use ferrite_core_c::link::{build, msg, parse, what, ADD, MAX_WIRE};
use rig::Rig;
use rt880_app::link::{Link, Port};
use rt880_app::{Key, Screen};

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn ask(r: &mut Rig, ty: u8, p: &[u8]) -> u8 {
    let (mut l, mut w, mut out) = (Link::new(), [0u8; MAX_WIRE], Wire(vec![]));
    l.feed(0);
    l.poll(&mut r.app, &mut out);
    let n = build(ty, 1, p, &mut w).unwrap();
    for &b in &w[..n] {
        l.feed(b);
    }
    l.poll(&mut r.app, &mut out);
    let n = out.0.iter().position(|&b| b == 0).expect("an answer");
    parse(&mut out.0[..n]).unwrap().payload[0]
}

fn preset(name: &[u8]) -> RangePreset {
    RangePreset { name: ferrite_ui_c::text::Buf::from(name), start: 14_400_000, end: 14_600_000, step: 10, mode: 1, narrow: true, skips: 0, resume: 0 }
}

/// A range preset changed on the radio, and within the second and a half until it is saved one before it deleted by Console, or the list
/// written in another order: the change is that preset's, and no other is lost.
#[test]
fn a_preset_changed_as_console_writes() {
    for deleted in [true, false] {
        let mut r = Rig::new();
        r.run(500);
        while r.app.store().presets() > 0 {
            r.app.store_mut().delete_preset(0).unwrap();
        }
        for (k, n) in [b"One", b"Two", b"Six"].iter().enumerate() {
            r.app.store_mut().put_preset(k as u8, &preset(*n)).unwrap();
        }
        assert_eq!(r.menu("014"), Screen::Ranges);
        r.tap(Key::Down);
        r.tap(Key::Menu);
        assert_eq!(r.app.screen(), Screen::Range(1));
        (0..3).for_each(|_| r.tap(Key::Down));
        r.tap(Key::Menu); // its step
        assert_eq!(r.app.store().preset(1).unwrap().step, 10, "not saved yet");
        if deleted {
            assert_eq!(ask(&mut r, msg::DELETE, &[what::PRESET, 0, 0]), 0);
        } else {
            // (as Console's records: One and Two change places)
            for (k, n) in [(0u8, b"Two"), (1, b"One")] {
                let mut b = [0u8; 24];
                b[..3].copy_from_slice(n);
                b[12..16].copy_from_slice(&14_400_000u32.to_le_bytes());
                b[16..20].copy_from_slice(&14_600_000u32.to_le_bytes());
                (b[20], b[21], b[22]) = (10, 1, 1);
                assert_eq!(ask(&mut r, msg::WRITE_MANY, &[&[what::PRESET, k, 0, 24][..], &b].concat()), 0);
            }
        }
        r.run(3_000);
        let l: Vec<_> = (0..r.app.store().presets()).map(|k| r.app.store().preset(k).unwrap()).map(|p| (String::from_utf8(p.name.as_bytes().to_vec()).unwrap(), p.step != 10)).collect();
        let want: &[(&str, bool)] = if deleted { &[("Two", true), ("Six", false)] } else { &[("Two", false), ("One", false), ("Six", false)] };
        assert_eq!(l.iter().map(|(n, s)| (n.as_str(), *s)).collect::<Vec<_>>(), want);
    }
}

fn waypoint(name: &str, lat: i32) -> Vec<u8> {
    let mut b = vec![0u8; 25];
    b[..name.len()].copy_from_slice(name.as_bytes());
    b[16..20].copy_from_slice(&lat.to_le_bytes());
    b
}

fn write(r: &mut Rig, idx: u16, rec: &[u8]) {
    let r_ = [&[what::WAYPOINT][..], &idx.to_le_bytes(), &[rec.len() as u8], rec].concat();
    assert_eq!(ask(r, msg::WRITE_MANY, &r_), 0);
}

fn names(r: &Rig) -> Vec<String> {
    let mut l = [0; rt880_app::wps::MANY];
    let n = r.app.store().waypoints(&mut l);
    l[..n].iter().map(|&i| String::from_utf8(r.app.store().waypoint(i).unwrap().name.as_bytes().to_vec()).unwrap()).collect()
}

/// "MENU again: it goes" asked for one waypoint, and Console adds one (the newest is the first), or deletes one before it: MENU then deletes
/// no other, and the page stays that waypoint's. Its own waypoint deleted: the list.
#[test]
fn a_waypoint_asked_about_as_console_writes() {
    #[derive(Debug, PartialEq)]
    enum Way {
        Added,
        Before,
        Itself,
    }
    for way in [Way::Added, Way::Before, Way::Itself] {
        let mut r = Rig::new();
        r.chip.0.borrow_mut().ours = |a| (0x0D_2000..0x0D_6000).contains(&a) || (0x0D_8000..0x0E_E000).contains(&a) || (0x0F_0000..0x0F_4000).contains(&a);
        let t = "GPTXT,01,01,01,ANTENNA OK";
        r.app.gps_rx(format!("${t}*{:02X}\r\n", t.bytes().fold(0, |a, b| a ^ b)).as_bytes(), rt880_app::gps::Line::default());
        r.run(500);
        for (k, n) in ["Camp", "Pond", "Hill"].iter().enumerate() {
            write(&mut r, ADD, &waypoint(n, 500_000_000 + k as i32));
        }
        assert_eq!(names(&r), ["Hill", "Pond", "Camp"]);
        assert_eq!(r.menu("067"), Screen::Waypoints);
        r.tap(Key::Down);
        r.tap(Key::Menu);
        assert_eq!(r.app.screen(), Screen::GoTo);
        r.says("Pond");
        r.hold(Key::Menu);
        assert_eq!(r.app.screen(), Screen::WpOpts);
        r.tap(Key::Up); // the last: Delete
        r.tap(Key::Menu);
        r.says("MENU again");
        match way {
            Way::Added => write(&mut r, ADD, &waypoint("New", 1)),
            Way::Before => write(&mut r, 0, &[]),
            Way::Itself => write(&mut r, 1, &[]),
        }
        let now = names(&r);
        if way == Way::Itself {
            assert_eq!(r.app.screen(), Screen::Waypoints);
            assert_eq!(now, ["Hill", "Camp"]);
            continue;
        }
        r.tap(Key::Menu);
        r.run(1_000);
        assert_eq!(names(&r), now, "asked again, {way:?}");
        r.tap(Key::Menu);
        r.run(1_000);
        assert_eq!(names(&r), now.into_iter().filter(|n| n != "Pond").collect::<Vec<_>>(), "{way:?}");
    }
}
