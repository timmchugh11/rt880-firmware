//! `system-shots DIR`: the screens of what is around the radio (sounds, lights, the PIN, the reset, the clock), for looking at
//! beside Ferrite's own pictures.
use super::*;
use rt880_app::{model::Item, Screen};

pub fn system_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        sim.run(200);
        let p = dir.join(format!("system-{name}.png"));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    let go = |sim: &mut Sim, keys: &str| {
        for _ in 0..20 {
            if sim.app.screen() != Screen::Home {
                sim.hold(Key::Exit);
            }
            if sim.app.screen() == Screen::Text {
                sim.tap(Key::Exit); // (held it only empties the line)
            }
        }
        sim.run(3_000);
        sim.tap(Key::Menu);
        sim.digits(keys);
    };
    sim.run(1500);
    for (name, keys) in [
        ("01-sounds", "075"), ("02-permit", "0757"), ("03-beep-volume", "0752"), ("04-message-sound", "0755"), ("05-permit-volume", "0758"),
        ("06-leds", "076"), ("07-key-light", "0745"), ("08-time-zone", "065"), ("09-clock", "066"), ("10-subtone-level", "0881"),
        ("11-pin-group", "093"), ("12-pin-lock", "0931"), ("13-setup", "097"), ("14-reset", "0972"),
    ] {
        go(&mut sim, keys);
        shot(&mut sim, name);
    }
    sim.tap(Key::Menu);
    shot(&mut sim, "15-reset-armed");
    go(&mut sim, "066");
    sim.tap(Key::Hash);
    sim.digits("20261008");
    shot(&mut sim, "16-clock-by-hand");
    go(&mut sim, "0931");
    sim.tap(Key::Up);
    sim.tap(Key::Menu);
    sim.digits("25");
    shot(&mut sim, "17-pin-new");
    sim.digits("80");
    sim.tap(Key::Menu);
    shot(&mut sim, "18-pin-again");
    sim.digits("2580");
    sim.tap(Key::Menu);
    sim.run(3_000);
    for (name, keys) in [("21-power-saving", "077"), ("22-low-power-mode", "0772"), ("23-auto-power-off", "078")] {
        go(&mut sim, keys);
        shot(&mut sim, name);
    }
    sim.app.set_value(Item::Lpm, 1);
    while sim.app.screen() != Screen::Home {
        sim.hold(Key::Exit);
    }
    sim.run(3_000);
    shot(&mut sim, "24-low-power-on");
    sim.app.set_value(Item::Light, 0);
    // its own home: a call, the time since it, the two keys held
    sim.app.set_clock(1_800_009_600);
    sim.script = Some(|_, l| (l.rx[0], l.rssi[0]) = (true, -91));
    sim.run(1_000);
    shot(&mut sim, "27-low-power-rx");
    sim.script = Some(|_, l| l.rx = [false; 3]);
    sim.run(245_000);
    shot(&mut sim, "28-low-power-quiet");
    sim.ev(Ev::Down(Key::Side1));
    sim.ev(Ev::Down(Key::Side2));
    sim.run(400);
    shot(&mut sim, "29-low-power-leaving");
    sim.ev(Ev::Up(Key::Side1));
    sim.ev(Ev::Up(Key::Side2));
    sim.script = None;
    sim.run(3_000);
    sim.app.set_value(Item::Lpm, 0);
    sim.run(3_000);
    let mut a = rt880_app::alert::Alert { kind: Default::default(), head: Default::default(), rows: Default::default() };
    a.kind.set(b"WEATHER ALERT");
    a.head.set(b"Severe Thunderstorm Warning");
    for (r, t) in a.rows.iter_mut().zip(["14:30", "15:15 (45 min)", "Q1WX", "Slot B \u{b7} 162.550"]) {
        r.set(t.as_bytes());
    }
    sim.app.alert(a);
    shot(&mut sim, "25-alert");
    sim.tap(Key::Menu);
    shot(&mut sim, "26-alert-silenced");
    sim.tap(Key::Exit);
    // the next start
    let mut s = ferrite_app::settings::Settings::DEFAULT;
    s.owner[0].set(b"A. Nother");
    s.owner[1].set(b"000 0000 0000");
    s.set_callsign(b"Q0TEST");
    (s.pin, s.pin_len, s.pin_mode) = (2580, 4, 1);
    sim.app.set_all(&s);
    if sim.app.screen() != Screen::Home {
        sim.hold(Key::Exit);
    }
    sim.app.power_on();
    sim.digits("258");
    shot(&mut sim, "19-pin-power-on");
    sim.digits("1");
    sim.tap(Key::Menu);
    sim.run(3_000);
    shot(&mut sim, "20-pin-wrong");
}
