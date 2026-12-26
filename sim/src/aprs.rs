//! The pictures of MENU 0 5 and 0 6 9's pages, in Dark and Daylight (made-up callsigns and places).
use crate::{save_png, spi_memory, Sim};
use rt880_app::{Item, Key};
use std::path::{Path, PathBuf};

/// A radio in this theme, and what takes its picture.
fn on(theme: u8) -> Sim {
    let mut sim = Sim::new(spi_memory());
    let mut set = ferrite_app::settings::Settings::DEFAULT;
    (set.theme, set.region) = (theme, 3);
    set.set_callsign(b"Q0TEST");
    sim.app.set_all(&set);
    sim.app.set_value(Item::Theme, theme);
    sim.run(1500);
    sim
}

fn shot(sim: &mut Sim, dir: &Path, name: &str) {
    sim.run(200);
    let p = dir.join(format!("{name}-{}.png", ["dark", "daylight"][(sim.app.settings().theme != 0) as usize]));
    save_png(&sim.fb, &p);
    println!("{}", p.display());
}

fn menu(sim: &mut Sim, keys: &str) {
    while sim.app.screen() != rt880_app::Screen::Home {
        sim.tap(Key::Exit);
    }
    sim.tap(Key::Menu);
    sim.digits(keys);
}

/// MENU 0 6 9: none set, half typed, every format, the square typed.
pub fn position_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    for t in 0..2 {
        let mut sim = on(t);
        menu(&mut sim, "069");
        shot(&mut sim, &dir, "position-01-none");
        sim.digits("45252");
        shot(&mut sim, &dir, "position-02-typing");
        sim.digits("90");
        sim.tap(Key::Down);
        sim.digits("07541832");
        sim.tap(Key::Star);
        sim.tap(Key::Down);
        sim.digits("70");
        shot(&mut sim, &dir, "position-03-altitude");
        sim.tap(Key::Down);
        shot(&mut sim, &dir, "position-04-set");
        sim.tap(Key::Menu);
        (0..6).for_each(|_| sim.tap(Key::Exit));
        for (d, wait) in [("333", 1200), ("66", 1200), ("2222", 1200)] {
            sim.digits(d);
            sim.run(wait);
        }
        shot(&mut sim, &dir, "position-05-grid");
        menu(&mut sim, "06");
        for (k, name) in ["decimal", "ddm", "dms", "grid"].iter().enumerate() {
            sim.app.set_value(Item::CoordFmt, k as u8);
            shot(&mut sim, &dir, &format!("position-06-menu-{name}"));
            if k == 2 {
                sim.digits("9");
                shot(&mut sim, &dir, "position-07-dms");
                sim.tap(Key::Menu);
            }
        }
        menu(&mut sim, "055");
        shot(&mut sim, &dir, "position-08-my-station");
    }
}
