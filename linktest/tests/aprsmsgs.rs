//! The messages' pages (MENU 0 5 2): a row for each station, the conversation, what their options do, the contacts, and the
//! beacons sent (Ferrite's C5, C5a, C6 and C3a), by the keys and by what the screen says.
mod rig;
use rig::Rig;
use rt880_app::keys::{Ev, Key};
use rt880_app::model::Item;
use rt880_app::Screen;

/// One to us, or to another.
fn to_us(r: &mut Rig, from: &str, text: &str) {
    r.hear(from, "APRS", &[], format!(":Q0AAA-7  :{text}").as_bytes());
}

/// The message's text, of what the radio sends next.
fn sent(r: &mut Rig) -> Option<String> {
    let f = r.due()?;
    Some(String::from_utf8_lossy(&f[f.iter().position(|&c| c == 0xF0)? + 1..]).into_owned())
}

/// Where the words come on the screen, in this order.
fn in_order(r: &mut Rig, l: &[&str]) {
    let w = r.words();
    let mut at = 0;
    for s in l {
        at += w[at..].find(s).unwrap_or_else(|| panic!("{s} after {at}: {w}")) + s.len();
    }
}

#[test]
fn a_row_for_each_station() {
    let mut r = Rig::aprs("Q0AAA");
    assert_eq!(r.menu("052"), Screen::Msgs);
    r.says("0 stations");
    r.says("No messages");
    for k in [Key::Up, Key::Down, Key::Menu] {
        r.tap(k);
        assert_eq!(r.app.screen(), Screen::Msgs, "nothing in it");
    }
    for (from, text) in [("Q1BBB", "one{1"), ("Q1CCC-9", "two{1"), ("Q1BBB", "three{2"), ("Q1DDD", "four{1"), ("Q1CCC-9", "five{2")] {
        to_us(&mut r, from, text);
    }
    in_order(&mut r, &["3 stations", "5 new", "Q1CCC-9", "2 new", "five", "Q1DDD", "1 new", "four", "Q1BBB", "2 new", "three"]);
    // the selection stays on its station (Q1BBB, the first to come) as others' come in, and goes with it as it moves up
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Msg);
    in_order(&mut r, &["Q1BBB", "one", "three"]);
    r.tap(Key::Exit);
    in_order(&mut r, &["3 stations", "3 new", "Q1CCC-9", "2 new", "Q1DDD", "1 new", "Q1BBB", "three"]);
    to_us(&mut r, "Q1BBB", "six{3");
    in_order(&mut r, &["3 stations", "4 new", "Q1BBB", "1 new", "six", "Q1CCC-9"]);
    r.tap(Key::Down);
    r.tap(Key::Menu);
    in_order(&mut r, &["Q1CCC-9", "two", "five"]);
    // our answer is in it, ours
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.text("OK");
    r.tap(Key::Menu);
    in_order(&mut r, &["Q1CCC-9", "two", "five", "ok", "pending"]);
    r.tap(Key::Exit);
    in_order(&mut r, &["3 stations", "Q1CCC-9", "pending", "You: ok", "Q1BBB"]);
}

/// ▲ is older, ▼ newer, and it stops at both ends; one that comes in shows at once when the newest is selected, and is read
/// without a word; with an older one selected the page stays, and it is new until it is got to.
#[test]
fn the_conversation() {
    let mut r = Rig::aprs("Q0AAA");
    r.app.set_value(Item::MsgCard, 0); // (a word of the others' as a toast)
    let long = "a message as long as one may be, sixty-seven characters, to wrap it";
    for i in 0..12 {
        to_us(&mut r, "Q1BBB", &format!("{} {i}{{{i}", if i % 3 == 0 { long } else { "short" }).replace("wrap it 0", "wrap it"));
    }
    r.menu("052");
    r.tap(Key::Menu);
    in_order(&mut r, &["Q1BBB", "short 11"]);
    assert_eq!(r.app.new_messages(), 0, "the newest is selected: all read");
    let w = r.words();
    assert!(!w.contains("short 1|") && !w.contains("No messages"), "{w}");
    r.tap(Key::Down);
    r.says("short 11");
    // to us while it shows
    to_us(&mut r, "Q1BBB", "while open{20");
    in_order(&mut r, &["short 11", "while open"]);
    assert_eq!(r.app.new_messages(), 0);
    assert!(!r.words().contains("Q1BBB|while open"), "no word of it");
    // from another: a word of it
    to_us(&mut r, "Q1CCC", "hello{1");
    assert_eq!(r.app.new_messages(), 1);
    r.says("Q1CCC|hello");
    r.run(6000);
    r.tap(Key::Up);
    to_us(&mut r, "Q1BBB", "later{21");
    assert_eq!(r.app.new_messages(), 2, "an older one is selected");
    r.says("Q1BBB|later");
    r.run(6000);
    // to the oldest, every one of them on the way
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..20 {
        for s in r.words().split('|') {
            if s.starts_with("short") || s.starts_with("while") || s.starts_with("a message") {
                seen.insert(s.to_owned());
            }
        }
        r.tap(Key::Up);
    }
    assert_eq!(seen.len(), 8 + 1 + 1, "{seen:?}");
    // (but for how long ago they were)
    let told = |r: &mut Rig| r.words().split('|').filter(|s| !s.ends_with(" s")).collect::<Vec<_>>().join("|");
    let w = told(&mut r);
    assert!(w.contains("|a message as long"));
    r.tap(Key::Up);
    assert_eq!(told(&mut r), w, "it stops at the oldest");
    assert_eq!(r.app.new_messages(), 2);
    for _ in 0..20 {
        r.tap(Key::Down);
    }
    r.says("later");
    assert_eq!(r.app.new_messages(), 1, "read as the newest is got to");
}

/// APRS-6.6, APRS-6.7: the card of a message to us, over home alone: what comes elsewhere or while keyed waits until home is
/// back, the newest of them, with no word of it before; it isn't read by its card. Off (0 4 8): a toast for 3 s and no card later.
#[test]
fn the_card_waits_for_home() {
    let mut r = Rig::aprs("Q0AAA");
    let exit = |r: &mut Rig| {
        for _ in 0..8 {
            if r.app.screen() == Screen::Home {
                break;
            }
            r.app.key(Ev::Long(Key::Exit));
        }
        r.app.key(Ev::Up(Key::Exit));
    };
    let card = |r: &mut Rig, words: &[&str], new: u16| {
        r.run(200);
        assert_eq!(r.app.screen(), Screen::Msg, "{words:?}: {}", r.words());
        in_order(r, words);
        assert_eq!(r.app.new_messages(), new, "not read by its card");
        r.tap(Key::Exit);
        assert_eq!(r.app.screen(), Screen::Home, "once");
        r.run(4000);
        assert_eq!(r.app.screen(), Screen::Home, "once");
    };
    to_us(&mut r, "Q1BBB", "on home{1");
    card(&mut r, &["Q1BBB", "on home"], 1);
    // in a menu, in another's conversation, while a text is written: nothing said, and the newest at home
    for (n, (path, at)) in [("", Screen::Quick), ("05", Screen::Group(5)), ("052", Screen::Msgs)].into_iter().enumerate() {
        r.menu(path);
        assert_eq!(r.app.screen(), at);
        to_us(&mut r, "Q1CCC", &format!("older{{A{n}"));
        to_us(&mut r, "Q1DDD", &format!("newer{{A{n}"));
        r.run(1000);
        assert_eq!(r.app.screen(), at);
        assert!(r.app.new_messages() >= 2 && at == Screen::Msgs || !r.words().contains("newer"), "{path}");
        exit(&mut r);
        let new = r.app.new_messages();
        card(&mut r, &["Q1DDD", "newer"], new);
        r.menu("052");
        r.hold(Key::Menu);
        r.keys("4"); // all read
        exit(&mut r);
        r.run(1000);
        assert_eq!((r.app.screen(), r.app.new_messages()), (Screen::Home, 0), "{path}");
    }
    // read before home is back: none
    r.menu("05");
    to_us(&mut r, "Q1BBB", "read there{2");
    r.keys("2");
    r.tap(Key::Menu);
    r.says("read there");
    assert_eq!(r.app.new_messages(), 0);
    exit(&mut r);
    r.run(1000);
    assert_eq!(r.app.screen(), Screen::Home);
    // its station's messages deleted, not read: none, nor an older one's
    r.menu("05");
    to_us(&mut r, "Q1CCC", "another{2");
    to_us(&mut r, "Q1BBB", "deleted{3");
    r.keys("2");
    r.says("deleted");
    r.hold(Key::Menu);
    r.keys("5");
    r.says("Chat deleted");
    exit(&mut r);
    r.run(1000);
    assert_eq!((r.app.screen(), r.app.new_messages()), (Screen::Home, 1));
    // one of ours to that station since, over it in the conversation: the card is still theirs
    r.menu("05");
    to_us(&mut r, "Q1BBB", "from them{4");
    r.keys("2");
    r.tap(Key::Hash);
    r.text("Q1BBB");
    r.tap(Key::Menu);
    r.tap(Key::Star);
    r.text("HI");
    r.tap(Key::Menu);
    r.run(4000);
    exit(&mut r);
    r.run(200);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.says("from them");
    assert!(!r.words().contains("hi"), "{}", r.words());
    // a newer one, of another station, in its place; that alone
    to_us(&mut r, "Q1DDD", "in its place{5");
    r.says("in its place");
    assert!(!r.words().contains("from them"));
    r.tap(Key::Exit);
    r.run(1000);
    assert_eq!(r.app.screen(), Screen::Home);
    // the keys locked: over home all the same, and # unlocks there
    r.hold(Key::Hash);
    assert!(r.app.locked());
    r.run(4000);
    to_us(&mut r, "Q1DDD", "locked{6");
    card_locked(&mut r);
    // off: a toast, 3 s, and no card at home
    r.app.set_value(Item::MsgCard, 0);
    for (n, path) in [None, Some("05")].into_iter().enumerate() {
        if let Some(p) = path {
            r.menu(p);
        }
        let at = r.app.screen();
        r.hear("Q1DDD", "APRS", &[], format!(":Q0AAA-7  :a toast{{T{n}").as_bytes());
        r.says("a toast");
        assert_eq!(r.app.screen(), at);
        r.run(2_700);
        r.says("a toast");
        r.run(400);
        assert!(!r.words().contains("a toast"));
        exit(&mut r);
        r.run(1000);
        assert_eq!(r.app.screen(), Screen::Home);
    }
}

fn card_locked(r: &mut Rig) {
    assert_eq!(r.app.screen(), Screen::Msg);
    r.says("locked");
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Msg, "EXIT is locked");
    r.hold(Key::Hash);
    assert!(!r.app.locked());
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Home);
    r.run(4000);
}

/// 0 5 2's list with more stations than the page has rows, and one conversation as long as the radio keeps.
#[test]
fn many() {
    let mut r = Rig::aprs("Q0AAA");
    for i in 0..60 {
        to_us(&mut r, &format!("Q2A{}{}", (b'A' + i / 26) as char, (b'A' + i % 26) as char), &format!("from {i}{{1"));
    }
    r.menu("052");
    r.says("60 stations");
    r.says("Q2ACH");
    for i in (0..59).rev() {
        r.tap(Key::Down);
        r.says(&format!("from {i}"));
    }
    r.tap(Key::Up);
    r.says("Q2AAA");
    for i in 0..150 {
        to_us(&mut r, "Q1BBB", &format!("m{i}{{{i}"));
    }
    assert_eq!(r.menu("052"), Screen::Msgs);
    r.tap(Key::Menu);
    let n = r.app.held_messages();
    assert!((97..=128).contains(&n), "{n}");
    for _ in 0..n {
        r.tap(Key::Up);
    }
    let first = 150 - n;
    r.says(&format!("m{first}"));
}

#[test]
fn what_the_options_do() {
    let mut r = Rig::aprs("Q0AAA");
    to_us(&mut r, "Q1BBB", "hello{1");
    to_us(&mut r, "Q1CCC", "there{1");
    r.menu("052");
    r.tap(Key::Menu);
    r.says("there");
    let options = |r: &mut Rig, k: &str| {
        r.hold(Key::Menu);
        r.keys(k);
        r.run(100);
    };
    // nothing of ours: nothing to stop or send again
    for k in ["1", "2"] {
        options(&mut r, k);
        assert_eq!(r.app.screen(), Screen::Msg);
        r.says("not one of yours");
        r.run(4000);
    }
    r.tap(Key::Menu);
    r.text("HI");
    r.tap(Key::Menu);
    r.run(3000);
    // the acknowledgements of both, then ours
    let mut out = vec![];
    for _ in 0..8 {
        out.extend(sent(&mut r));
        r.app.packet_sent(Ok(900));
        r.run(2500);
    }
    assert!(out.iter().any(|s| s.contains(":hi{")), "{out:?}");
    r.says("try 1/");
    options(&mut r, "2");
    r.says("it is being sent");
    r.run(4000);
    options(&mut r, "1");
    r.says("Sending stopped");
    r.says("cancelled");
    r.run(40_000);
    assert_eq!(sent(&mut r), None, "no more tries");
    options(&mut r, "1");
    r.says("it isn't being sent");
    r.run(4000);
    options(&mut r, "2");
    in_order(&mut r, &["there", "hi", "cancelled", "hi"]);
    r.run(3000);
    assert!(sent(&mut r).unwrap().contains(":hi{"), "sent again");
    r.app.packet_sent(Ok(900));
    // one deleted, then all of them
    r.tap(Key::Up);
    r.tap(Key::Up);
    options(&mut r, "3");
    r.says("Message deleted");
    let w = r.words();
    assert!(!w.contains("there") && w.contains("hi"), "{w}");
    r.run(4000);
    options(&mut r, "4");
    r.says("Chat deleted");
    assert_eq!(r.app.screen(), Screen::Msgs);
    in_order(&mut r, &["1 station", "Q1BBB", "hello"]);
    // the list's own: one station's gone, the list empty
    r.run(4000);
    options(&mut r, "5");
    r.says("Chat deleted");
    r.says("No messages");
    assert_eq!(r.app.held_messages(), 0);
}

/// TEXT-6, TEXT-7: the quick messages on an empty message: MENU puts one in, * or a letter puts them away, the arrows bring them
/// back, and nothing is sent before MENU on the text. In the options they are edited and put back, and kept.
#[test]
fn quick_messages() {
    let mut r = Rig::aprs("Q0AAA");
    let write = |r: &mut Rig| {
        r.menu("052");
        r.tap(Key::Hash);
        r.text("Q1BBB");
        r.tap(Key::Menu);
        assert_eq!(r.app.screen(), Screen::Text);
    };
    write(&mut r);
    let all: Vec<&str> = (0..9).map(|i| std::str::from_utf8(ferrite_app_c::words::quick(i)).unwrap()).collect();
    let mut l = vec!["Message to Q1BBB"];
    l.extend(&all);
    l.push("Quick messages");
    in_order(&mut r, &l);
    r.says("Insert");
    // PTT sends no empty message and keys nothing; round to the last, one put in, then sent
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Up(Key::Ptt));
    r.says("Nothing to send");
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).all(|c| !matches!(c, rt880_app::Cmd::Tx(true))));
    r.run(4000);
    r.tap(Key::Up);
    r.tap(Key::Menu);
    r.says(all[8]);
    r.says("24/67");
    r.run(1000);
    assert_eq!(sent(&mut r), None, "in the message, not sent");
    r.tap(Key::Menu);
    r.run(1000);
    assert_eq!(sent(&mut r).unwrap(), format!(":Q1BBB    :{}{{1", all[8]));
    r.app.packet_sent(Ok(900));
    // * puts them away, an arrow brings them back, a letter puts them away and is typed, EXIT leaves
    write(&mut r);
    r.tap(Key::Star);
    r.says("0/67");
    assert!(!r.words().contains(all[1]));
    r.tap(Key::Down);
    r.says(all[1]);
    r.tap(Key::Digit(4));
    r.says("1/67");
    r.says("g_");
    r.tap(Key::Exit);
    r.says("0/67");
    r.tap(Key::Up);
    r.says(all[1]);
    r.tap(Key::Hash);
    r.says("0/67");
    r.tap(Key::Up);
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Msgs);
    // the list: one edited, one kept as it was, one APRS can't carry
    let options = |r: &mut Rig| {
        r.menu("052");
        r.hold(Key::Menu);
        r.keys("2");
        assert_eq!(r.app.screen(), Screen::QuickMsgs);
    };
    options(&mut r);
    in_order(&mut r, &["Shown on an empty message", "73", "factory", "QSL, thanks", "factory", "Yes", "factory"]);
    r.tap(Key::Menu);
    r.says("Quick message");
    r.says("2/67");
    r.tap(Key::Star);
    r.tap(Key::Digit(3));
    r.tap(Key::Menu);
    r.run(200);
    r.says("Quick message kept");
    in_order(&mut r, &["73 d", "yours", "QSL, thanks", "factory"]);
    r.run(4000);
    r.tap(Key::Down);
    r.tap(Key::Menu);
    r.tap(Key::Menu);
    r.run(200);
    in_order(&mut r, &["73 d", "yours", "QSL, thanks", "factory"]);
    r.tap(Key::Menu);
    r.keys("##");
    (0..4).for_each(|_| r.tap(Key::Digit(7)));
    r.tap(Key::Menu);
    r.run(200);
    r.says("Not kept");
    in_order(&mut r, &["QSL, thanks", "factory"]);
    // there after a restart, where a message is written too; and the radio's own words again
    let mut r = r.restart();
    write(&mut r);
    in_order(&mut r, &["73 d", "QSL, thanks"]);
    options(&mut r);
    r.tap(Key::Hash);
    r.run(200);
    r.says("Factory text");
    assert!(!r.words().contains("yours"));
    let mut r = r.restart();
    options(&mut r);
    assert!(!r.words().contains("yours"));
}

/// APRS-37: # adds one, its name after the callsign; it is said by name in the list and in the conversation.
#[test]
fn contacts() {
    let mut r = Rig::aprs("Q0AAA");
    r.menu("052");
    r.hold(Key::Menu);
    r.keys("3");
    assert_eq!(r.app.screen(), Screen::Contacts);
    r.says("0 saved");
    r.says("No contacts");
    for k in [Key::Up, Key::Down, Key::Menu] {
        r.tap(k);
        assert_eq!(r.app.screen(), Screen::Contacts);
    }
    r.tap(Key::Hash);
    r.says("Contact's callsign");
    r.text("Q1");
    r.tap(Key::Menu);
    r.says("like Q0ABC-9");
    r.run(4000);
    r.tap(Key::Hash);
    r.text("Q1CCC-9");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.says("Contact's name");
    r.text("CAROL");
    r.tap(Key::Menu);
    r.run(200);
    assert_eq!(r.app.screen(), Screen::Contacts);
    r.says("Contact saved");
    in_order(&mut r, &["1 saved", "Q1CCC-9", "CAROL"]);
    // from a station's page
    r.hear("Q1BBB", "APRS", &[], b"!5000.00N/00000.00W>");
    r.menu("051");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Station);
    r.hold(Key::Menu);
    r.keys("2");
    r.says("Contact's name");
    r.text("BOB");
    r.tap(Key::Menu);
    r.run(200);
    assert_eq!(r.app.screen(), Screen::Station);
    r.says("Contact saved");
    // by name in the list and in the conversation, and kept
    to_us(&mut r, "Q1CCC-9", "hello{1");
    let mut r = r.restart();
    r.menu("052");
    in_order(&mut r, &["1 station", "Q1CCC-9 CAROL", "hello"]);
    r.tap(Key::Menu);
    in_order(&mut r, &["Q1CCC-9", "CAROL", "hello"]);
    // sorted by callsign; renamed, its page, a message, deleted
    r.menu("0528");
    r.menu("052");
    r.hold(Key::Menu);
    r.keys("3");
    in_order(&mut r, &["2 saved", "Q1BBB", "BOB", "Q1CCC-9", "CAROL"]);
    r.hold(Key::Menu);
    r.keys("3");
    assert_eq!(r.app.screen(), Screen::Station);
    r.says("Q1BBB");
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Contacts);
    r.tap(Key::Down);
    r.hold(Key::Menu);
    r.keys("3");
    r.says("not in the heard list");
    assert_eq!(r.app.screen(), Screen::Contacts);
    r.run(4000);
    r.hold(Key::Menu);
    r.keys("1");
    r.says("CAROL");
    r.tap(Key::Star);
    r.text("X");
    r.tap(Key::Menu);
    r.run(200);
    r.says("Q1CCC-9");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.says("Q1CCC-9");
    r.tap(Key::Exit);
    if r.app.screen() != Screen::Contacts {
        r.tap(Key::Exit);
    }
    assert_eq!(r.app.screen(), Screen::Contacts);
    r.hold(Key::Menu);
    r.keys("2");
    r.run(200);
    r.says("Contact deleted");
    in_order(&mut r, &["1 saved", "Q1BBB", "BOB"]);
    r.run(4000);
    r.hold(Key::Menu);
    r.keys("2");
    r.run(200);
    r.says("No contacts");
}

/// The help box of every row of APRS's menus has the whole of its words: its path, the last of them, is there.
#[test]
fn the_help_is_whole() {
    let mut r = Rig::aprs("Q0AAA");
    for (d, n) in [("05", 9), ("055", 7), ("056", 6), ("059", 9), ("0599", 4)] {
        r.menu(d);
        for k in 1..=n {
            let path: String = d.chars().map(|c| format!("{c} ")).collect();
            r.says(&format!("MENU {path}{k}"));
            r.tap(Key::Down);
        }
    }
}

/// C3a: a beacon, and who repeated it.
#[test]
fn beacons_sent() {
    let mut r = Rig::aprs("Q0AAA");
    r.menu("051");
    r.hold(Key::Menu);
    r.keys("3");
    assert_eq!(r.app.screen(), Screen::Sent);
    r.says("0 sent");
    r.says("No beacons sent since power-on");
    let mut s = *r.app.settings();
    (s.fixed_on, s.fixed, s.aprs_fixed) = (true, rt880_app::place::Pos { lat: 50_000_000, lon: -10_000_000 }, true);
    r.app.set_all(&s);
    let mut frames = vec![];
    for _ in 0..2 {
        r.menu("051");
        r.hold(Key::Menu);
        r.keys("4");
        r.run(3000);
        frames.push(r.due().expect("a beacon"));
        r.app.packet_sent(Ok(900));
        r.run(60_000);
    }
    // the second repeated by a digipeater
    let info = frames[1][frames[1].iter().position(|&c| c == 0xF0).unwrap() + 1..].to_vec();
    r.hear("Q0AAA-7", "APZ880", &["Q9DIG-1*", "WIDE2-1"], &info);
    r.menu("051");
    r.hold(Key::Menu);
    r.keys("3");
    in_order(&mut r, &["2 sent", "1 min ago", "by Q9DIG-1", "2 min ago", "not heard back"]);
}
