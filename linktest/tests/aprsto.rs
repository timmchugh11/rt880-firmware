//! Who a message can be for (APRS 1.0.1, chapter 14: a field of nine characters, padded with spaces): callsigns and the services
//! that aren't one, as WHO-IS; what is said of an address that can't be, and of a queue that is full. By the keys and the cable.
mod rig;
use ferrite_core_c::link::{msg, what};
use rig::{cable::message, Rig};
use rt880_app::keys::Key;
use rt880_app::model::Item;
use rt880_app::Screen;

/// What the radio sends next, if anything.
fn sent(r: &mut Rig) -> Option<String> {
    r.run(3000);
    let f = r.due()?;
    r.app.packet_sent(Ok(900));
    Some(String::from_utf8_lossy(&f[f.iter().position(|&c| c == 0xF0)? + 1..]).into_owned())
}

/// The number a message went out with.
fn number(s: &str) -> &str {
    s.rsplit_once('{').unwrap_or_else(|| panic!("no number: {s}")).1
}

/// Typed to a station of its own on the messages' list, and written: what went out.
fn typed(r: &mut Rig, to: &str, text: &str) -> Option<String> {
    r.run(3000);
    assert_eq!(r.menu("052"), Screen::Msgs);
    r.tap(Key::Hash);
    assert_eq!(r.app.screen(), Screen::Text);
    r.text(to);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text, "{to}: {}", r.words());
    r.text(text);
    r.tap(Key::Menu);
    sent(r)
}

/// The services Ferrite lists (APRS-39), and callsigns as people have them: all go out, each with its own number, and end with
/// their acknowledgement.
#[test]
fn services_and_callsigns() {
    let mut r = Rig::aprs("Q0AAA");
    for to in ["WHO-IS", "SMSGTE", "EMAIL-2", "WXBOT", "ANSRVR", "GWALL", "Q1B", "Q1BBB", "Q1BBB-7", "Q1BBBB-15", "2Q0ABC", "Q1BBB-A"] {
        let s = typed(&mut r, to, "HI").unwrap_or_else(|| panic!("{to}: {}", r.words()));
        assert!(s.starts_with(&format!(":{to:9}:hi{{")), "{s}");
        // the services answer over a gateway, in a packet of its own
        let ack = format!("}}{to}>APRS,TCPIP,Q0GATE*::Q0AAA-7  :ack{}", number(&s));
        r.hear("Q0GATE", "APRS", &[], ack.as_bytes());
        r.says("acked");
        r.run(400_000);
        assert_eq!(sent(&mut r), None, "{to}: acknowledged, not tried again");
    }
}

/// A service's answer comes in over a gateway: it is acknowledged, and MENU in its conversation replies to it.
#[test]
fn a_reply_to_a_service() {
    let mut r = Rig::aprs("Q0AAA");
    r.hear("Q0GATE", "APRS", &[], b"}WHO-IS>APRS,TCPIP,Q0GATE*::Q0AAA-7  :Q1BBB Somebody{AB");
    assert_eq!(sent(&mut r).as_deref(), Some(":WHO-IS   :ackAB"));
    r.menu("052");
    r.tap(Key::Menu);
    r.tap(Key::Menu);
    r.text("QA");
    r.tap(Key::Menu);
    let w = r.words();
    assert!(!w.contains("4 messages sending"), "none is: {w}");
    assert!(sent(&mut r).is_some_and(|s| s.starts_with(":WHO-IS   :qa{")), "{w}");
}

/// Console's: Ferrite's rule and its words, and a full queue is said as one, for a callsign or a service.
#[test]
fn an_address_that_cannot_be_and_a_queue_that_is_full() {
    let mut r = Rig::aprs("Q0AAA");
    for to in ["", "Q0 ABC", "Q0ABC/P", "Q0ABC-1234", "Q0ABC*", "Q0:ABC"] {
        let why = message(&mut r, to, "hello").unwrap_err();
        assert_eq!(why, "to: 1-9 capitals, digits and -", "{to:?}");
    }
    assert_eq!(sent(&mut r), None);
    for (i, to) in ["who-is", "Q1BBB", "EMAIL-2", "Q1BBB-7"].iter().enumerate() {
        assert_eq!(message(&mut r, to, &format!("hello {i}")), Ok(()), "{to}");
    }
    for to in ["Q1CCC", "WHO-IS"] {
        assert_eq!(message(&mut r, to, "one more").unwrap_err(), "Not sent: 4 messages sending", "{to}");
    }
    let mut out: Vec<String> = (0..12).filter_map(|_| sent(&mut r)).collect();
    out.dedup();
    assert!(out.len() >= 4 && out.iter().any(|s| s.starts_with(":WHO-IS   :hello 0{")), "{out:?}");
}

/// A service saved as a contact, as Console or # there does it: MENU on it writes to it.
#[test]
fn a_service_as_a_contact() {
    let mut r = Rig::aprs("Q0AAA");
    let mut c = [0u8; 23];
    (c[..6].copy_from_slice(b"WHO-IS"), c[10..16].copy_from_slice(b"Lookup"));
    assert_eq!(rig::cable::ask(&mut r, msg::WRITE_MANY, &[&[what::CONTACT, 0xFF, 0xFF, c.len() as u8][..], &c].concat()).0, 0);
    r.menu("052");
    r.hold(Key::Menu);
    r.keys("3");
    assert_eq!(r.app.screen(), Screen::Contacts);
    r.says("Lookup");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.text("QA");
    r.tap(Key::Menu);
    assert!(sent(&mut r).is_some_and(|s| s.starts_with(":WHO-IS   :qa{")), "{}", r.words());
}

/// A service gets nothing that a callsign wouldn't: the same checks before it, in the same words.
#[test]
fn the_same_checks_for_all() {
    let no = |r: &mut Rig| {
        let (a, b) = (message(r, "Q1BBB", "hello").unwrap_err(), message(r, "WHO-IS", "hello").unwrap_err());
        assert_eq!(a, b);
        assert_eq!(sent(r), None);
        a
    };
    let mut r = Rig::aprs("Q0AAA");
    r.app.set_value(Item::AprsMode, 0);
    r.run(100);
    assert_eq!(no(&mut r), "APRS mode is off: MENU 0 5 3");
    let mut r = Rig::aprs("");
    assert!(no(&mut r).starts_with("No callsign"));
    let mut r = Rig::aprs("Q0AAA");
    r.app.set_value(Item::Lpm, 1);
    r.run(100);
    no(&mut r);
}
