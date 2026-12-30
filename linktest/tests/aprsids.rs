//! The numbers of our own messages over a restart: they go on, so that no station takes a new message for one it has had, and
//! an acknowledgement that comes late isn't taken for the new one's. By the keys and the frames of two radios.
mod rig;
use rig::Rig;
use rt880_app::keys::Key;
use rt880_app::Screen;

/// What the radio sends next, if anything: the text after the header, and the frame.
fn sent(r: &mut Rig) -> Option<(String, Vec<u8>)> {
    let f = r.due()?;
    r.app.packet_sent(Ok(900));
    r.run(2500);
    let at = f.iter().position(|&c| c == 0xF0)? + 1;
    Some((String::from_utf8_lossy(&f[at..]).into_owned(), f))
}

/// The number after the brace of a message.
fn number(s: &str) -> u32 {
    s.rsplit_once('{').unwrap_or_else(|| panic!("no number: {s}")).1.parse().unwrap()
}

/// In the conversation at the top of the list, this text written and sent.
fn write(r: &mut Rig, text: &str) {
    r.run(3000);
    assert_eq!(r.menu("052"), Screen::Msgs);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.text(text);
    r.tap(Key::Menu);
    r.run(3000);
}

/// The message with this text, off `r` (what goes out before it is dropped: acknowledgements).
fn ours(r: &mut Rig, text: &str) -> (String, Vec<u8>) {
    for _ in 0..12 {
        match sent(r) {
            Some(s) if s.0.contains(&format!(":{text}{{")) => return s,
            _ => r.run(1000),
        }
    }
    panic!("{text} never went out");
}

fn ack(r: &mut Rig, n: u32) {
    r.hear("Q1BBB-7", "APRS", &[], format!(":Q0AAA-7  :ack{n}").as_bytes());
}

/// A radio that has had a word from Q1BBB-7, its acknowledgement sent.
fn radio() -> Rig {
    let mut r = Rig::aprs("Q0AAA");
    r.hear("Q1BBB-7", "APRS", &[], b":Q0AAA-7  :hello{77");
    r.run(3000);
    while sent(&mut r).is_some() {}
    r
}

/// The same words before a restart and after it are two messages to the station that gets them; one try after another of the
/// same message is still one.
#[test]
fn the_same_words_after_a_restart_are_a_new_message() {
    let (mut a, mut b) = (radio(), Rig::aprs("Q1BBB"));
    write(&mut a, "OK");
    let (first, f) = ours(&mut a, "ok");
    b.app.packet(&f);
    b.run(100);
    assert_eq!(b.app.new_messages(), 1);
    // its acknowledgement is lost: the next try is the same message, acknowledged again, shown once
    a.run(60_000);
    let (again, f) = ours(&mut a, "ok");
    assert_eq!(number(&again), number(&first));
    b.app.packet(&f);
    b.run(100);
    assert_eq!(b.app.new_messages(), 1, "a retry is the same message");
    let mut a = a.restart();
    write(&mut a, "OK");
    let (second, f) = ours(&mut a, "ok");
    b.app.packet(&f);
    b.run(100);
    assert_ne!(number(&second), number(&first));
    assert_eq!(b.app.new_messages(), 2, "{first} and {second}: the second is a new one");
}

/// An acknowledgement of a message from before the restart isn't the new one's.
#[test]
fn a_late_acknowledgement_is_not_the_new_messages() {
    let mut a = radio();
    write(&mut a, "ONE");
    let old = number(&ours(&mut a, "one").0);
    let mut a = a.restart();
    write(&mut a, "TWO");
    let new = number(&ours(&mut a, "two").0);
    ack(&mut a, old);
    let w = a.words();
    assert!(!w.contains("acked"), "ack{old} is not of message {new}: {w}");
    ack(&mut a, new);
    a.says("acked");
}

/// Round from 99 to 1, over restarts, with messages that come in between: no number again among the last 24 (what a radio like
/// ours remembers), and never one APRS can't carry.
#[test]
fn the_numbers_go_round() {
    let mut a = radio();
    let mut all: Vec<u32> = vec![];
    for i in 0..130 {
        if i % 7 == 6 {
            a = a.restart();
        }
        if i % 5 == 0 {
            a.hear("Q1BBB-7", "APRS", &[], format!(":Q0AAA-7  :word {i}{{{i}").as_bytes());
        }
        rig::cable::message(&mut a, "Q1BBB-7", "same").unwrap();
        a.run(3000);
        let n = number(&ours(&mut a, "same").0);
        ack(&mut a, n);
        assert!((1..=99).contains(&n));
        assert!(!all.iter().rev().take(24).any(|&m| m == n), "{n} after {all:?}");
        all.push(n);
    }
    assert!(all.iter().any(|&n| n > 90) && all.windows(2).any(|w| w[1] < w[0]), "round once: {all:?}");
}

/// The power gone at any write of a message, then one more: not the number of any that went out.
#[test]
fn a_power_cut_at_any_write() {
    for n in 0..6 {
        let mut a = radio();
        write(&mut a, "ONE");
        let mut out = vec![number(&ours(&mut a, "one").0)];
        a.chip.cut_after(n);
        write(&mut a, "TWO");
        // (the store has what it could write; while it still could, the message may have gone out)
        let whole = a.chip.0.borrow().cut.is_some_and(|c| a.chip.0.borrow().ops <= c);
        if whole {
            out.push(number(&ours(&mut a, "two").0));
        }
        let mut a = a.restart();
        write(&mut a, "THREE");
        let new = number(&ours(&mut a, "three").0);
        assert!(!out.contains(&new), "cut after {n}: {new} again, {out:?} went out");
    }
}

/// It costs the flash nothing: the first message after a start is written as any other is.
#[test]
fn no_more_writes_for_it() {
    let mut a = radio();
    write(&mut a, "ONE");
    ours(&mut a, "one");
    let mut a = a.restart();
    a.run(5000);
    let mut cost = |t: &str| {
        let was = (a.chip.0.borrow().ops, a.chip.0.borrow().erases);
        write(&mut a, t);
        ours(&mut a, &t.to_lowercase());
        (a.chip.0.borrow().ops - was.0, a.chip.0.borrow().erases - was.1)
    };
    let (first, second) = (cost("TWO"), cost("THREE"));
    assert_eq!(first, second);
}
