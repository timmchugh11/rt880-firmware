//! `gps-shots DIR`: the screens of a radio with a GPS receiver (the RT-880G), fed with made-up sentences, and what a radio without one
//! shows. The place is Ferrite's own test position, the waypoints are made up around it.
use super::*;
use rt880_app::gps::Line;
use rt880_app::model::Item;
use rt880_app::Screen;

const SKY: &[&str] = &[
    "GPGSV,3,1,09,02,45,080,42,05,30,150,40,06,10,300,22,12,70,020,45,0",
    "GPGSV,3,2,09,15,05,210,0,19,15,260,18,24,08,330,20,25,55,110,44,0",
    "GPGSV,3,3,09,29,35,060,41,0",
    "BDGSV,2,1,06,06,62,120,38,09,40,200,36,16,25,250,33,22,50,170,37,0",
    "BDGSV,2,2,06,30,12,030,15,35,03,090,0,0",
];
const FIRST: &[&str] = &["GNGGA,143210.000,,,,,0,00,25.5,,,,,,", "GNGSA,A,1,,,,,,,,,,,,,25.5,25.5,25.5,1", "GPGSV,1,1,03,02,45,080,22,12,70,020,25,25,55,110,0,0", "GNRMC,143210.000,V,,,,,,,071026,,,N,V"];

fn sentence(body: &str) -> Vec<u8> {
    let sum = body.bytes().fold(0u8, |a, b| a ^ b);
    [&b"$"[..], body.as_bytes(), format!("*{sum:02X}\r\n").as_bytes()].concat()
}

/// `secs` seconds of what the receiver says.
fn hear(sim: &mut Sim, lines: &[&str], secs: u32, line: &mut Line) {
    for _ in 0..secs {
        for l in lines {
            let b = sentence(l);
            line.bytes += b.len() as u32;
            sim.app.gps_rx(&b, *line);
        }
        sim.run(1_000);
    }
}

/// A fix `n` ten-thousandths of a minute north of the place, going `course`.
fn fix(n: u32, course: &str) -> Vec<String> {
    let at = format!("4525.{:04},N,07541.8600,W", 2950 + n);
    let mut v = vec![format!("GNGGA,143210.000,{at},1,09,0.9,71.2,M,-34.0,M,,"), "GNGSA,A,3,02,05,12,25,29,,,,,,,,1.6,0.9,1.3,1".into(), "GNGSA,A,3,06,09,16,22,,,,,,,,,1.6,0.9,1.3,4".into()];
    v.extend(SKY.iter().map(|s| s.to_string()));
    v.push(format!("GNRMC,143210.000,A,{at},12.6,{course},071026,,,A,V"));
    v
}

/// MENU 0 6 3 and 0 6 4, as Console writes them.
fn units(sim: &mut Sim, fmt: u8, units: u8, theme: u8) {
    let mut s = ferrite_app::settings::Settings::DEFAULT;
    (s.coord_fmt, s.units, s.gps) = (fmt, units, ferrite_app::settings::GPS_ON);
    sim.app.set_all(&s);
    sim.app.set_value(Item::Theme, theme);
}

pub fn gps_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let home = |sim: &mut Sim| {
        sim.tap(Key::Exit);
        while sim.app.screen() != Screen::Home {
            sim.hold(Key::Exit);
        }
    };
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(Item::Theme, t as u8);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(600);
            let p = dir.join(format!("gps-{theme}-{name}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let go = |sim: &mut Sim, keys: &str| {
            home(sim);
            sim.tap(Key::Menu);
            sim.digits(keys);
        };
        // a standard RT-880: as it was
        sim.run(12_000);
        go(&mut sim, "0");
        for _ in 0..5 {
            sim.tap(Key::Down);
        }
        shot(&mut sim, "01-none-menu-0");
        go(&mut sim, "06");
        shot(&mut sim, "02-none-menu-06");
        sim.hold(Key::Menu);
        shot(&mut sim, "03-none-receiver");
        go(&mut sim, "056");
        for _ in 0..3 {
            sim.tap(Key::Down);
        }
        shot(&mut sim, "03-none-menu-056");
        home(&mut sim);
        // the receiver talks
        sim.app.set_value(Item::Gps, 2);
        let mut line = Line::default();
        hear(&mut sim, FIRST, 2, &mut line);
        go(&mut sim, "062");
        shot(&mut sim, "04-searching");
        hear(&mut sim, FIRST, 1, &mut line);
        home(&mut sim);
        shot(&mut sim, "05-home-searching");
        let say = |v: Vec<String>, sim: &mut Sim, secs, line: &mut Line| hear(sim, &v.iter().map(|s| s.as_str()).collect::<Vec<_>>(), secs, line);
        say(fix(0, "87.3"), &mut sim, 2, &mut line);
        shot(&mut sim, "06-home-fix");
        go(&mut sim, "062");
        say(fix(0, "87.3"), &mut sim, 1, &mut line);
        shot(&mut sim, "07-position");
        sim.tap(Key::Hash);
        shot(&mut sim, "08-marked");
        say(fix(2_000, "87.3"), &mut sim, 4, &mut line);
        sim.tap(Key::Hash);
        say(fix(5_600, "200.0"), &mut sim, 4, &mut line);
        sim.tap(Key::Hash);
        say(fix(5_900, "200.0"), &mut sim, 4, &mut line);
        shot(&mut sim, "09-position-nearest");
        for (k, f) in ["degrees", "minutes", "seconds", "grid"].iter().enumerate() {
            units(&mut sim, k as u8, k as u8 % 3, t as u8);
            say(fix(5_900, "200.0"), &mut sim, 1, &mut line);
            shot(&mut sim, &format!("10-position-{f}"));
        }
        units(&mut sim, 1, 0, t as u8);
        sim.tap(Key::Menu);
        say(fix(5_900, "200.0"), &mut sim, 1, &mut line);
        shot(&mut sim, "11-satellites");
        go(&mut sim, "067");
        say(fix(5_900, "200.0"), &mut sim, 1, &mut line);
        shot(&mut sim, "12-waypoints");
        sim.tap(Key::Down);
        sim.tap(Key::Down);
        sim.tap(Key::Menu);
        say(fix(5_900, "200.0"), &mut sim, 1, &mut line);
        shot(&mut sim, "13-go-to");
        sim.hold(Key::Menu);
        shot(&mut sim, "14-waypoint-options");
        for (name, keys) in [("15-menu-06", "06"), ("16-gps-setting", "061"), ("17-off-during", "068"), ("18-clock", "066"), ("19-arrival-tone", "0754"), ("20-radio-status", "092")] {
            go(&mut sim, keys);
            say(fix(5_900, "200.0"), &mut sim, 1, &mut line);
            shot(&mut sim, name);
        }
        go(&mut sim, "062");
        sim.hold(Key::Menu);
        shot(&mut sim, "21-gps-options");
        sim.digits("4");
        sim.tap(Key::Menu);
        (line.framing, line.noise) = (3, 1);
        say(fix(5_900, "200.0"), &mut sim, 3, &mut line);
        shot(&mut sim, "22-receiver");
        go(&mut sim, "062");
        sim.run(14_000);
        shot(&mut sim, "23-position-old");
        go(&mut sim, "036");
        shot(&mut sim, "24-satellites-place");
        // Smart beacons, with a receiver there
        go(&mut sim, "0561");
        sim.tap(Key::Down);
        shot(&mut sim, "25-beacon-modes");
        go(&mut sim, "056");
        for _ in 0..3 {
            sim.tap(Key::Down);
        }
        shot(&mut sim, "26-menu-056");
        go(&mut sim, "0566");
        shot(&mut sim, "27-smart-beacons");
        sim.digits("4");
        sim.tap(Key::Hash);
        shot(&mut sim, "28-smart-custom");
    }
}
