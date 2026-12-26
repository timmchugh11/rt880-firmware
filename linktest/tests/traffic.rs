//! Traffic (rt880-app's traffic.rs): each packet's kind and texts as Ferrite's own parser has them, and its page.
mod rig;
use ferrite_app_c::aprs::AprsCfg;
use ferrite_app_c::aprs_live::uaprs::parse::parse;
use ferrite_app_c::aprs_live::AprsLive;
use rig::Rig;
use rt880_app::traffic::kind_of;
use rt880_app::{Ev, Key, Screen};

/// Ferrite's sample packets, and one of each kind: the kind, to whom and the text its Traffic would keep.
#[test]
fn kinds_as_ferrites() {
    let spec = include_str!("../../../ferrite/digimodes/uaprs/tests/spec_packets.txt");
    let lines = spec.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(|l| l.split_once(':').unwrap());
    // (its last few are broken on purpose, or a GPS's own sentences)
    let lines = lines.filter(|(_, i)| !i.starts_with('$') && !["Bad timestamp", "Killed item"].iter().any(|b| i.contains(b)) && !i.starts_with(";OBJ*"));
    let mut all: Vec<(String, Vec<u8>)> = lines.map(|(h, i)| (h.split_once('>').unwrap().1.split(',').next().unwrap().to_string(), i.as_bytes().to_vec())).collect();
    for i in [
        &b":TEST     :6{2"[..],
        b":Q2XYZ    :ack5",
        b":Q2XYZ    :rej6",
        b":Q0AAA-7  :?APRSP",
        b"!4903.50N/07201.75W-Home",
        b"!4903.50N/07201.75W_090/005g010t050",
        b"/092345z4903.50N/07201.75W_090/005g010t050",
        b"!/5L!!<*e7_7P[",
        b"!/5L!!<*e7>7P[",
        b">status",
        b";LEADER   *092345z4903.50N/07201.75W>",
        b")AID #2!4903.50N/07201.75WA",
        b"T#005,199,000,255,073,123,01101001",
        b"?APRS?",
        b"}Q3ZZZ-9>APRS,TCPIP,Q1GT-10*::Q0AAA-7  :hi",
        b"<IGATE,MSG_CNT=1",
        b"_10090556c220s004g005t077r000p000P000h50b09900",
    ] {
        all.push(("APRS".into(), i.to_vec()));
    }
    let theirs = AprsLive::new();
    let mut n = 0;
    // (one broken on purpose is no kind of Ferrite's; ours, which reads less, may still say what it set out to be)
    all.retain(|(dest, info)| parse(dest.as_bytes(), info).is_ok());
    for (k, (dest, info)) in all.iter().enumerate() {
        // (told apart: the same one twice in a row would be one)
        let f = rig::frame(&format!("Q{}T{}", k % 10, k / 10), dest, &[], info);
        theirs.receive(&f, 100 + k as u32, b"Q0AAA-7", &AprsCfg::DEFAULT);
        let t = theirs.traffic().get(0).unwrap();
        let (kind, to, text) = kind_of(info);
        assert_eq!((kind.name(), to, &text[..text.len().min(32)]), (t.kind.name(), t.to.as_bytes(), t.text.as_bytes()), "{}", String::from_utf8_lossy(info));
        n += 1;
    }
    assert!(n > 55, "{n}");
}

/// C3b: who, to whom, what, how far; the count of the same one again; the page stays on its packet; MENU opens the station.
#[test]
fn its_page() {
    let mut r = Rig::aprs("Q0AAA");
    r.menu("051");
    r.hold(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Group(101));
    r.tap(Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::Traffic);
    r.says("Nothing heard yet");
    r.hear("Q1CAR-9", "APRS", &[], b":Q2XYZ    :See you at 6{2");
    r.hear("Q2XYZ", "APRS", &["Q1HILL*"], b":Q1CAR-9  :ack2");
    for _ in 0..3 {
        r.hear("Q1WX", "APRS", &[], b"!4903.50N/07201.75W_090/005g010t050");
    }
    r.says("3 heard");
    for s in ["|0 s|Q1WX|weather \u{b7} x3|", "|Q2XYZ > Q1CAR-9|ack 2|", "|Q1CAR-9 > Q2XYZ|\"See you at 6\"|"] {
        r.says(s);
    }
    // the second, with a new one above it
    r.app.key(Ev::Down(Key::Down));
    r.hear("Q3NEW", "APRS", &[], b">Hello");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Station);
    r.says("|Q2XYZ|");
    // another heard meanwhile: still its page
    r.hear("Q1CAR-9", "APRS", &[], b">Moving on");
    r.says("|Q2XYZ|");
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Traffic);
    // the car's page names the message it was heard sending
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Down(Key::Up));
    r.tap(Key::Menu);
    r.says("|Q1CAR-9|");
    r.says("|to Q2XYZ: \"See you at ");
    // the heard list cleared, after a question
    r.hold(Key::Exit);
    r.menu("051");
    r.says("4 heard");
    r.hold(Key::Menu);
    r.tap(Key::Digit(6));
    r.says("Clear the heard list?");
    r.tap(Key::Menu);
    r.says("0 heard");
    r.says("No stations heard yet");
}
