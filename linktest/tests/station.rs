//! The stations' pages (rt880-app's heard.rs) by what they say, from packets off the air: Ferrite's rows and words (its C3 and C4
//! and their tests).
mod rig;
use rig::Rig;
use rt880_app::model::Item;
use rt880_app::place::Pos;
use rt880_app::{Key, Screen};

/// Somewhere to be: Ferrite's sample place.
fn at_home(r: &mut Rig) {
    let mut s = *r.app.settings();
    (s.fixed, s.fixed_on) = (Pos { lat: 454_215_000, lon: -756_972_000 }, true);
    r.app.set_all(&s);
    r.run(20);
}

/// The page of the only station heard.
fn page(info: &[u8]) -> String {
    let mut r = Rig::aprs("Q0AAA");
    at_home(&mut r);
    r.hear("Q1WX-9", "APRS", &[], info);
    r.menu("051");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Station);
    r.words()
}

/// APRS-3, APRS-5, GPS-16: how far, which way (its arrow is no word), and by whom; a dash without a position.
#[test]
fn how_far_off() {
    let mut r = Rig::aprs("Q0AAA");
    r.hear("Q1CAR-9", "APRS", &[], b"!4526.81N/07539.42W>092/029/A=000285Mobile");
    r.menu("051");
    r.says("|Car|Q1CAR-9|0 s · direct|");
    at_home(&mut r);
    r.hear("Q1DIG", "APRS", &["Q1HILL*"], b">Only a status");
    r.hear("Q1DIG-1", "APRS", &["Q1HILL*", "WIDE2-1"], b"!4513.66N/07627.34W#Far");
    r.says("3 heard");
    r.says("|Car|4.2 km|Q1CAR-9|0 s · direct|");
    r.says("|Digi|63 km|Q1DIG-1|0 s · via Q1HILL|");
    r.says("|HT|Q1DIG|0 s · no position|");
    r.app.set_value(Item::Units, 1);
    r.says("|2.6 mi|");
    r.app.set_value(Item::Units, 2);
    r.says("|2.27 nmi|");
}

/// C4's rows for a car, and each unit and format; nothing known shows dashes.
#[test]
fn a_car() {
    let w = page(b"!4526.81N/07539.42W>092/029/A=000285Mobile, on 146.520");
    for s in ["|Q1WX-9|Car · moving|4.2|km|NE 48°|", "|Position|45°26.809'N 75°39.420'W|", "|Course|92° · 53 km/h|", "|Weather|-|", "|Altitude|86 m|", "|Path|direct|", "|Heard|0 s ago · 1 time|", "|Comment|Mobile, on 146.520"] {
        assert!(w.contains(s), "{s}: {w}");
    }
    let mut r = Rig::aprs("Q0AAA");
    r.hear("Q1HT", "APRS", &[], b">Here");
    r.menu("051");
    r.tap(Key::Menu);
    let w = r.words();
    for s in ["|HT · fixed|-|No position|", "|Position|none|", "|Course|-|", "|Altitude|-|", "|Comment|Here"] {
        assert!(w.contains(s), "{s}: {w}");
    }
    // where it is, but not where we are
    r.hear("Q1HT", "APRS", &[], b"!4526.81N/07539.42W[000/000Stood still");
    r.says("0 6 9: where are you");
}

/// APRS-23: a weather station's screen reads its weather fields: wind on the course row, the rest on Weather.
#[test]
fn a_weather_station() {
    let w = page(b"!4526.81N/07539.42W_270/007g012t072r005p000P000h65b10123 Tower");
    for s in ["|WX · fixed|", "|Course|gust 19 km/h|wind 270° · 11 km/h, |", "|Weather|· rain 1 mm|22°C · 65% · 1012 hPa |", "|Comment|Tow|"] {
        assert!(w.contains(s), "{s}: {w}");
    }
}

/// APRS-5.2, APRS-5.3: a Mic-E station's status and the radio it says it is.
#[test]
fn a_mic_e_station() {
    let mut r = Rig::aprs("Q0AAA");
    at_home(&mut r);
    r.hear("Q2HT-7", "U0TVYP", &[], b"`w+0l?z[/`\"5/}Walking the dog_%");
    r.menu("051");
    r.tap(Key::Menu);
    let theirs = ferrite_app_c::aprs_live::uaprs::parse::mic_e_device(b"`Walking_%").1.and_then(ferrite_app_c::aprs_live::uaprs::parse::mic_e_name).unwrap();
    assert!(theirs.starts_with("Yaesu"));
    let w = r.words();
    for s in ["|HT · moving|", "|Status|In service|", "Walking the dog", theirs] {
        assert!(w.contains(s), "{s}: {w}");
    }
    // Emergency; and a position that takes two lines leaves the comment its room
    r.hear("Q2HT-7", "000VYP", &[], b"`w+0l?z[/`\"5/}Walking the dog and a long word_%");
    let w = r.words();
    for s in ["|Status|Emergency|", "Walking the dog"] {
        assert!(w.contains(s), "{s}: {w}");
    }
}
