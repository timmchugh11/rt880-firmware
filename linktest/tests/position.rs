//! MENU 0 6 9 and what is worked out from a position (rt880-app's posentry.rs, geo.rs, place.rs): Ferrite's own expectations
//! (its screens/lists.rs and posentry.rs tests), and the editor by its keys.
mod rig;
use rig::Rig;
use rt880_app::geo::*;
use rt880_app::place::{From, Pos};
use rt880_app::{Key, Screen};

/// Ferrite's sample place.
const HERE: Pos = Pos { lat: 454_215_000, lon: -756_972_000 };
const DEG: f64 = 1e7;

fn s<const N: usize>(b: ferrite_ui_c::text::Buf<N>) -> String {
    String::from_utf8(b.as_bytes().to_vec()).unwrap()
}

#[test]
fn grid_squares() {
    let g = |lat: i32, lon: i32| String::from_utf8(grid(Pos { lat, lon }).to_vec()).unwrap();
    assert_eq!(g(HERE.lat, HERE.lon), "FN25dk");
    assert_eq!(g(900_000_000, 1_800_000_000), "RR99xx", "the north pole on the date line");
    assert_eq!(g(-900_000_000, -1_800_000_000), "AA00aa", "the south pole, the other side");
    assert_eq!(g(i32::MAX, i32::MAX), "RR99xx");
    assert_eq!(g(i32::MIN, i32::MIN), "AA00aa");
    // a square's centre is in the square, to a unit of its width; every 7th of them
    for k in (0..18 * 18 * 100 * 576u32).step_by(7) {
        let (a, b, c, d) = (k % 18, k / 18 % 18, k / 324 % 10, k / 3240 % 10);
        let (e, f) = (k / 32_400 % 24, k / 777_600 % 24);
        let t = [b'A' + a as u8, b'A' + b as u8, b'0' + c as u8, b'0' + d as u8, b'a' + e as u8, b'a' + f as u8];
        let p = grid_pos(&t).unwrap();
        assert_eq!(grid(p), t);
        let lon = (a * 20 + c * 2) as f64 + (e as f64 + 0.5) / 12.0 - 180.0;
        let lat = (b * 10 + d) as f64 + (f as f64 + 0.5) / 24.0 - 90.0;
        assert!((p.lon as f64 / DEG - lon).abs() < 1e-6 && (p.lat as f64 / DEG - lat).abs() < 1e-6, "{p:?} {lat} {lon}");
    }
    let p = grid_pos(b"FN25").unwrap();
    assert_eq!((p.lat, p.lon), (455_000_000, -750_000_000), "a square of four: its middle");
    assert_eq!(grid_pos(b"fn25DK").map(|p| grid(p)), Some(*b"FN25dk"));
    for bad in [&b""[..], b"FN2", b"FN25d", b"SN25", b"FS25", b"F225", b"FNA5", b"FN25yk", b"FN25dkk", b"25FN"] {
        assert!(grid_pos(bad).is_none(), "{bad:?}");
    }
}

/// GPS-11, CHAN-28: against the great circle worked out in floating point, and Ferrite's own examples.
#[test]
fn distances_and_bearings() {
    let near = |a: Pos, b: Pos, m: std::ops::Range<u32>, deg: std::ops::RangeInclusive<u16>| {
        let (d, t) = dist_bearing(a, b);
        assert!(m.contains(&d) && deg.contains(&t), "{a:?} {b:?}: {d} m {t}");
    };
    near(HERE, Pos { lat: 454_467_741, lon: -756_572_082 }, 4150..4250, 47..=49);
    near(HERE, Pos { lat: 452_277_209, lon: -764_557_333 }, 62_500..63_500, 249..=251);
    assert_eq!(dist_bearing(HERE, HERE), (0, 0));
    let (e, w) = (Pos { lat: 0, lon: 1_799_000_000 }, Pos { lat: 0, lon: -1_799_000_000 });
    near(e, w, 22_100..22_400, 90..=90);
    near(w, e, 22_100..22_400, 270..=270);
    near(Pos { lat: -168_000_000, lon: 1_799_900_000 }, Pos { lat: -168_000_000, lon: -1_799_900_000 }, 2_100..2_160, 90..=90);
    assert_eq!(dist_bearing(Pos { lat: 0, lon: 1_800_000_000 }, Pos { lat: 0, lon: -1_800_000_000 }).0, 0);
    near(Pos { lat: 0, lon: 0 }, e, 19_000_000..21_000_000, 90..=90);
    // the ends of the globe, and past them, never stop it
    for a in [i32::MIN, -900_000_000, 0, 900_000_000, i32::MAX] {
        for b in [i32::MIN, -1_800_000_000, 0, 1_800_000_000, i32::MAX] {
            let p = Pos { lat: a, lon: b };
            for q in [HERE, p, Pos { lat: b, lon: a }] {
                assert!(dist_bearing(p, q).1 < 360 && dist_bearing(q, p).1 < 360);
            }
        }
    }
    let mut x = 0x02F6_E2B1_u32;
    for k in 0..200_000 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        // up to 200 km off, from places up to 65 degrees north and south
        let a = Pos { lat: (x % 1_300_000_000) as i32 - 650_000_000, lon: (x.rotate_left(9) % 3_600_000_000) as i64 as i32 };
        let a = Pos { lat: a.lat, lon: (a.lon as i64).clamp(-1_790_000_000, 1_790_000_000) as i32 };
        let span = [20_000, 200_000, 2_000_000, 9_000_000][k % 4];
        let b = Pos { lat: a.lat + (x.rotate_left(3) % (2 * span)) as i32 - span as i32, lon: a.lon + (x.rotate_left(17) % (2 * span)) as i32 - span as i32 };
        let r = |v: i32| (v as f64 / DEG).to_radians();
        let h = ((r(b.lat) - r(a.lat)) / 2.0).sin().powi(2) + r(a.lat).cos() * r(b.lat).cos() * ((r(b.lon) - r(a.lon)) / 2.0).sin().powi(2);
        let want = 2.0 * 6_371_000.0 * h.sqrt().asin();
        let (m, deg) = dist_bearing(a, b);
        assert!((m as f64 - want).abs() <= want * 0.006 + 1.0, "{a:?} {b:?}: {m} for {want}");
        let (dx, dy) = ((r(b.lon) - r(a.lon)) * ((r(a.lat) + r(b.lat)) / 2.0).cos(), r(b.lat) - r(a.lat));
        let t = dx.atan2(dy).to_degrees().rem_euclid(360.0);
        let off = (deg as f64 - t).abs();
        assert!(off.min(360.0 - off) < 1.5 || want < 50.0, "{a:?} {b:?}: {deg} for {t}");
    }
    let names: Vec<_> = (0..360).step_by(45).map(compass_name).collect();
    assert_eq!(names, ["N", "NE", "E", "SE", "S", "SW", "W", "NW"]);
    assert_eq!((compass_name(48), compass_name(350), compass_name(22), compass_name(23)), ("NE", "N", "N", "NE"));
}

/// GPS-15.5, GPS-16: 0 6 3's four formats and 0 6 4's three units.
#[test]
fn texts() {
    let f: Vec<_> = (0..4).map(|f| s(pos_text(HERE, f))).collect();
    assert_eq!(f, ["45.42150°N 75.69720°W", "45°25.290'N 75°41.832'W", "45°25'17\"N 75°41'49\"W", "FN25dk"]);
    assert_eq!(s(pos_text(Pos { lat: -5_000, lon: 1_000_000_050 }, 0)), "0.00050°S 100.00000°E");
    for (m, u, want) in [
        (4200, 0, "4.2 km"), (23_400, 0, "23 km"), (850, 0, "850 m"), (4200, 1, "2.6 mi"), (100, 1, "328 ft"), (32_000, 1, "20 mi"),
        (4200, 2, "2.26 nmi"), (1_234_000, 2, "666 nmi"), (20_100_000, 0, "20100 km"), (20_100_000, 1, "12492 mi"), (0, 0, "0 m"),
    ] {
        assert_eq!(s(dist_text(m, u)), want);
    }
    let speed = |k, u| {
        let mut b = ferrite_ui_c::text::Buf::<12>::new();
        speed_text(&mut b, k, u);
        s(b)
    };
    assert_eq!([speed(100, 0), speed(100, 1), speed(100, 2)], ["100 km/h", "62 mph", "54 kn"]);
    let alt = |m, u| {
        let mut b = ferrite_ui_c::text::Buf::<12>::new();
        alt_text(&mut b, m, u);
        s(b)
    };
    assert_eq!([alt(-30, 0), alt(100, 1), alt(100, 2)], ["-30 m", "328 ft", "100 m"]);
}

/// The editor in each format (GPS-3): a south-west position before anything is saved, then the grid square, then none.
#[test]
fn typed_in() {
    let mut r = Rig::new();
    assert_eq!(r.menu("063"), Screen::Edit(rt880_app::Item::CoordFmt));
    r.tap(Key::Exit);
    for (fmt, lat, lon, shown) in [
        (1, "4525291", "07541832", ["45°25.291' N", "075°41.832' W"]),
        (0, "4542150", "07569720", ["45.42150° N", "075.69720° W"]),
        (2, "4525174", "07541499", ["45°25'17.4\" N", "075°41'49.9\" W"]),
        (3, "4525290", "07541832", ["45°25.290' N", "075°41.832' W"]),
    ] {
        r.app.set_value(rt880_app::Item::CoordFmt, fmt);
        assert!(r.app.place().is_none());
        assert_eq!(r.menu("069"), Screen::PosEntry);
        r.says("|Latitude|-|Longitude|-|Altitude|-|Grid square|-|From GPS|No fix|");
        r.keys(&lat[..3]);
        r.says("_");
        r.tap(Key::Menu);
        r.says("type every digit");
        r.tap(Key::Exit);
        r.keys(&lat[2..]);
        r.tap(Key::Down);
        r.keys(lon);
        r.tap(Key::Star); // west
        r.tap(Key::Down);
        r.keys("70");
        r.says("|70 m|");
        r.tap(Key::Down);
        r.says(&format!("|{}|", shown[0]));
        r.says(&format!("|{}|", shown[1]));
        r.says("|FN25dk|");
        let (p, from) = r.app.place().unwrap();
        assert!((p.lat - HERE.lat).abs() < 300 && (p.lon - HERE.lon).abs() < 300 && from == From::Fixed, "{fmt}: {p:?}");
        assert_eq!(r.app.settings().fixed_alt, 70);
        r.tap(Key::Up);
        r.tap(Key::Menu);
        assert_eq!(r.app.screen(), Screen::Group(6));
        r.says("FN25dk");
        // stored: there after the power is off
        r = r.restart();
        assert_eq!(r.app.place().map(|p| (p.0.lat, p.0.lon)), Some((p.lat, p.lon)));
        // kept in every format as it is: shown again, it reads the same
        for f in 0..4 {
            r.app.set_value(rt880_app::Item::CoordFmt, f);
            r.menu("0555");
            r.says("|FN25dk|");
            r.tap(Key::Menu);
        }
        assert_eq!(r.app.place().map(|q| (q.0.lat, q.0.lon)), Some((p.lat, p.lon)));
        r.menu("069");
        r.tap(Key::Hash);
        r.says("none");
        assert!(r.app.place().is_none());
        r.app.set_value(rt880_app::Item::CoordFmt, 1);
        r.tap(Key::Star); // (the sign back to north for the next)
        let mut c = *r.app.settings();
        (c.fixed, c.fixed_alt) = (Pos { lat: 0, lon: 0 }, 0);
        r.app.set_all(&c);
        r.tap(Key::Exit);
    }
}

#[test]
fn out_of_range() {
    let mut r = Rig::new();
    r.menu("069");
    for (fmt, bad) in [(0, "9000001"), (1, "4560000"), (1, "9000001"), (2, "4560000"), (2, "4500600"), (2, "9000001"), (0, "9900000")] {
        r.app.set_value(rt880_app::Item::CoordFmt, fmt);
        r.keys(bad);
        r.tap(Key::Down);
        r.says("out of range");
        assert!(!r.app.settings().fixed_on, "{fmt} {bad}");
        bad.chars().for_each(|_| r.tap(Key::Exit));
        assert_eq!(r.app.screen(), Screen::PosEntry);
    }
    r.app.set_value(rt880_app::Item::CoordFmt, 0);
    r.keys("9000000"); // the pole itself
    r.tap(Key::Down);
    r.keys("18000000");
    r.tap(Key::Menu);
    assert_eq!(r.app.place().map(|p| (p.0.lat, p.0.lon)), Some((900_000_000, 1_800_000_000)));
}

/// GPS-21: the grid square typed; one that isn't stays to be put right.
#[test]
fn a_square_typed() {
    let mut r = Rig::new();
    r.menu("069");
    (0..3).for_each(|_| r.tap(Key::Down));
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.text("FN25D");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.says("like FN31 or FN31PR");
    r.text("K");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::PosEntry);
    r.says("FN25dk");
    assert_eq!(r.app.place().map(|p| p.0.lat), grid_pos(b"FN25dk").map(|p| p.lat));
    // no receiver here to take one from
    r.tap(Key::Down);
    r.tap(Key::Menu);
    r.says("no GPS here");
}
