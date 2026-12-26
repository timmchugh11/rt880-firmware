//! The digipeater (MENU 0 5 7; rt880-app's digi.rs), the whole radio with its cable against Ferrite's own engine: the same packets into
//! both, the clock run a second at a time, what they send compared to the byte.
mod rig;
use ferrite_app_c::aprs::AprsCfg;
use ferrite_app_c::aprs_live::uaprs::ax25::Frame;
use ferrite_app_c::aprs_live::{AprsLive, Sending, FRAME_MAX};
use ferrite_core_c::link::{build, msg, parse, what, MAX_WIRE};
use rig::{frame, Rig};
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::{Ev, Key, Screen, APRS_SLOT};

const ME: &str = "Q0AAA-7";

struct Wire(Vec<u8>);
impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

struct Two {
    r: Rig,
    link: Link,
    out: Wire,
    theirs: AprsLive,
    cfg: AprsCfg,
    s: u32,
}

impl Two {
    /// The digipeater on, so many seconds' wait, our callsign one of its names or not.
    fn new(wait: u8, alias: bool) -> Two {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::Ssid, 7);
        assert_eq!([Item::Digi, Item::DigiAlias, Item::DigiWait].map(|i| r.app.get(i)), [0; 3], "as delivered");
        r.app.set_value(Item::Digi, 1);
        r.app.set_value(Item::DigiAlias, alias as u8);
        r.app.set_value(Item::DigiWait, wait);
        r.run(1000);
        let cfg = AprsCfg { fx25: 0, digi: 1 | (alias as u8) << 1 | wait << 4, ..AprsCfg::DEFAULT };
        let mut t = Two { r, link: Link::new(), out: Wire(vec![]), theirs: AprsLive::new(), cfg, s: 0 };
        assert_eq!(t.run(3), []);
        t
    }

    fn hear(&mut self, from: &str, via: &[&str], i: &[u8]) {
        let f = frame(from, "APRS", via, i);
        self.link.packet(&mut self.r.app, &f, &mut self.out);
        self.theirs.receive(&f, self.s, ME.as_bytes(), &self.cfg);
    }

    /// The channel is clear: what the radio sends.
    fn due(&mut self) -> Option<Vec<u8>> {
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        let n = self.link.packet_due(&mut self.r.app, &mut f)?.0;
        self.link.packet_sent(&mut self.r.app, Ok(700));
        Some(f[..n].to_vec())
    }

    /// What was repeated in `n` seconds, the same from both at the same second: "FROM>TO,PATH:text", as TNC2 text. What we send
    /// of our own is the same too, but for who made the software.
    fn run(&mut self, n: u32) -> Vec<(u32, String)> {
        let mut l = vec![];
        for _ in 0..n {
            let a = self.due();
            let mut b = [0u8; FRAME_MAX];
            let t = self.theirs.tick(self.s, Sending::All, true, ME.as_bytes(), None, &self.cfg, &mut b);
            let b = (t.len > 0).then(|| b[..t.len].to_vec());
            let (Some(x), Some(y)) = (&a, &b) else {
                assert_eq!(a, b, "at {}", self.s);
                (self.s, _) = (self.s + 1, self.r.run(1000));
                continue;
            };
            let (p, q) = (Frame::parse(x).unwrap(), Frame::parse(y).unwrap());
            if t.what == "Digipeat" {
                assert_eq!(x, y, "at {}", self.s);
                let path: String = p.digis().iter().map(|d| format!(",{d}{}", if d.repeated { "*" } else { "" })).collect();
                l.push((self.s, format!("{}>{}{path}:{}", p.src, p.dest, String::from_utf8_lossy(p.info))));
            } else {
                assert_eq!((p.src, p.info), (q.src, q.info), "at {}", self.s);
            }
            (self.s, _) = (self.s + 1, self.r.run(1000));
        }
        l
    }
}

/// APRS-12, APRS-26: WIDE1-1 when it is the next, our own callsign only where it is chosen, once in 30 s, after the wait.
#[test]
fn it_fills_in() {
    let mut t = Two::new(0, false);
    t.hear("Q2OCB-7", &["WIDE1-1", "WIDE2-1"], b">Walking");
    assert_eq!(t.run(1), [(3, "Q2OCB-7>APRS,Q0AAA-7*,WIDE2-1:>Walking".to_string())]);
    t.run(10);
    let no = |t: &mut Two, via: &[&str], i: &[u8]| {
        t.hear("Q2OCB-7", via, i);
        assert_eq!(t.run(10), [], "{via:?}");
    };
    no(&mut t, &["WIDE1-1", "WIDE2-1"], b">Walking"); // a copy
    no(&mut t, &["WIDE1-1*", "WIDE2-1"], b">Later"); // used
    no(&mut t, &["WIDE2-1"], b">Two");
    no(&mut t, &["WIDE2-1", "WIDE1-1"], b">Out of its turn");
    no(&mut t, &[], b">Direct");
    no(&mut t, &["Q0AAA-7"], b">To us, not chosen");
    no(&mut t, &["WIDE1"], b">Not that one");
    t.hear("Q2OCB-7", &["Q9DIG*", "WIDE1-1"], b">Second");
    assert_eq!(t.run(1).len(), 1);
    // our own come back
    let f = frame(ME, "APRS", &["Q9DIG*", "WIDE1-1"], b">ours");
    t.link.packet(&mut t.r.app, &f, &mut t.out);
    assert_eq!(t.run(10), []);
    // our own callsign, and a wait
    let mut t = Two::new(3, true);
    t.hear("Q2OCB-7", &["Q0AAA-7", "WIDE2-1"], b">To us");
    assert_eq!(t.run(20), [(6, "Q2OCB-7>APRS,Q0AAA-7*,WIDE2-1:>To us".to_string())]);
    t.hear("Q2OCB-7", &["Q0AAA", "WIDE2-1"], b">To another of ours");
    assert_eq!(t.run(20), []);
    // the message card and "Digipeated" are for our own: one repeated for another isn't waited for
    t.hear("Q2OCB-7", &["WIDE1-1"], b">Again");
    t.run(5);
    t.r.run(6000);
    let f = frame(ME, "APRS", &["Q9DIG*"], b">ours");
    t.r.app.packet(&f);
    assert!(!t.r.words().contains("Digipeated"));
}

/// One waits, the newest; one in 5 s, what is over that is dropped; acks go before it.
#[test]
fn one_at_a_time() {
    let mut t = Two::new(2, false);
    t.hear("Q2OCB-7", &["WIDE1-1"], b">one");
    t.run(1);
    t.hear("Q3ABC", &["WIDE1-1"], b">two");
    assert_eq!(t.run(10), [(6, "Q3ABC>APRS,Q0AAA-7*:>two".to_string())]);
    let mut t = Two::new(0, false);
    t.hear("Q2OCB-7", &["WIDE1-1"], b">one");
    assert_eq!(t.run(2).len(), 1);
    t.hear("Q3ABC", &["WIDE1-1"], b">two");
    assert_eq!(t.run(20), []);
    t.hear("Q3ABC", &["WIDE1-1"], format!(":{ME:9}:hello{{12").as_bytes());
    let l = t.run(20);
    assert_eq!((l.len(), l[0].0), (1, 26), "the ack first: {l:?}");
}

/// xorshift: the same every time.
fn rnd(s: &mut u32) -> u32 {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    *s
}

/// Three thousand packets of ten stations, by every kind of path, close together and far apart: the same as Ferrite's.
#[test]
fn as_ferrites() {
    let (mut k, mut n) = (0x0880_0057u32, 0);
    for (wait, alias) in [(0, false), (0, true), (1, true), (3, false), (5, true)] {
        let mut t = Two::new(wait, alias);
        for _ in 0..600 {
            let from = format!("Q{}XYZ-{}", rnd(&mut k) % 5, rnd(&mut k) % 2 * 9);
            let mut via: Vec<&str> = (0..rnd(&mut k) % 4).map(|_| ["WIDE1-1", "WIDE1-1", "WIDE2-1", "WIDE2-2", "Q0AAA-7", "Q0AAA", "Q9DIG"][rnd(&mut k) as usize % 7]).collect();
            if rnd(&mut k) % 4 == 0 && !via.is_empty() {
                via[0] = "Q9DIG*";
            }
            let text = match rnd(&mut k) % 8 {
                0 => format!(":{ME:9}:message {}{{{}", rnd(&mut k) % 9, rnd(&mut k) % 9),
                1 => "x".repeat(200 + rnd(&mut k) as usize % 57),
                _ => format!(">status {}", rnd(&mut k) % 6),
            };
            t.hear(&from, &via, text.as_bytes());
            n += t.run(rnd(&mut k) % 4 * (rnd(&mut k) % 5)).len();
        }
    }
    assert!((300..1500).contains(&n), "{n}");
}

/// Nothing goes that may not: the digipeater off, off while one waits or being chosen, APRS mode off, KISS, no callsign, no region's
/// frequency, a battery too low, a call kept waiting for longer than 5 s.
#[test]
fn only_when_it_may() {
    let one = |t: &mut Two| {
        let f = frame("Q2OCB-7", "APRS", &["WIDE1-1"], b">Walking");
        t.link.packet(&mut t.r.app, &f, &mut t.out);
    };
    let none = |t: &mut Two| {
        for _ in 0..12 {
            assert_eq!(t.due(), None);
            t.r.run(1000);
        }
    };
    let mut t = Two::new(0, false);
    one(&mut t);
    assert!(t.due().is_some());
    type Off = fn(&mut Two);
    let offs: [Off; 7] = [
        |t| t.r.app.set_value(Item::Digi, 0),
        |t| t.r.app.set_value(Item::AprsMode, 0),
        |t| t.r.app.set_value(Item::AprsMode, 2),
        |t| {
            let mut s = *t.r.app.settings();
            s.set_callsign(b"");
            t.r.app.set_all(&s);
        },
        |t| t.r.live.battery_cutoff = true,
        |t| {
            t.r.tap(Key::Exit); // (it wakes the screen)
            assert_eq!(t.r.menu("0571"), Screen::Edit(Item::Digi));
        },
        // (the channel wasn't clear until now)
        |t| t.r.run(9_000),
    ];
    for (i, off) in offs.iter().enumerate() {
        // before it was heard, and while it waits
        if i < 5 {
            let mut t = Two::new(3, false);
            off(&mut t);
            t.r.run(1000);
            one(&mut t);
            none(&mut t);
        }
        let mut t = Two::new(3, false);
        one(&mut t);
        off(&mut t);
        none(&mut t);
        if i == 1 {
            t.r.app.set_value(Item::AprsMode, 1);
            t.r.run(1000);
            none(&mut t);
        }
    }
    // as delivered: nothing is even remembered
    let mut t = Two::new(0, false);
    t.r.app.set_value(Item::Digi, 0);
    one(&mut t);
    none(&mut t);
    t.r.app.set_value(Item::Digi, 1);
    none(&mut t);
    assert_eq!(t.r.app.slot(APRS_SLOT).f, 14_480_000);
}

/// A frame from Console, and its answer.
fn ask(t: &mut Two, ty: u8, p: &[u8]) -> Vec<u8> {
    let mut w = [0u8; MAX_WIRE];
    let n = build(ty, 7, p, &mut w).unwrap();
    t.out.0.clear();
    [0].iter().chain(&w[..n]).for_each(|&b| t.link.feed(b));
    t.link.poll(&mut t.r.app, &mut t.out);
    t.out.0.split_mut(|&b| b == 0).filter(|f| !f.is_empty()).find_map(|f| parse(f).ok().map(|f| f.payload.to_vec())).unwrap()
}

/// Its room is Console's: a record written while one waits is taken whole and the packet isn't sent; one heard in the middle of a record
/// isn't repeated, and the record is whole.
#[test]
fn consoles_records_come_first() {
    let mut t = Two::new(5, false);
    let read = |t: &mut Two| ask(t, msg::READ, &[what::APRS, 0, 0, 0, 0, 200])[3..].to_vec();
    let write = |t: &mut Two, p: &[u8]| assert_eq!(ask(t, msg::WRITE, p)[0], 0);
    assert_eq!(ask(&mut t, msg::BEGIN, &[1, 0])[0], 0);
    let mut rec = read(&mut t);
    assert_eq!(rec.len(), 138);
    rec[29..34].copy_from_slice(b"Hello");
    let part = |off: usize, end: usize| {
        let mut p = vec![what::APRS, 0, 0];
        [off, rec.len()].iter().for_each(|n| p.extend((*n as u16).to_le_bytes()));
        p.extend(&rec[off..end]);
        p
    };
    let f = frame("Q2OCB-7", "APRS", &["WIDE1-1"], b">Walking");
    t.link.packet(&mut t.r.app, &f, &mut t.out);
    write(&mut t, &part(0, 90));
    t.link.packet(&mut t.r.app, &frame("Q3ABC", "APRS", &["WIDE1-1"], b">Two"), &mut t.out);
    write(&mut t, &part(90, rec.len()));
    assert_eq!(read(&mut t), rec);
    for _ in 0..12 {
        assert_eq!(t.due(), None);
        t.r.run(1000);
    }
    // and with the record done there is room again
    t.link.packet(&mut t.r.app, &frame("Q3ABC", "APRS", &["WIDE1-1"], b">Three"), &mut t.out);
    t.r.run(6000);
    assert!(t.due().is_some());
}

/// The room it waits in is where Console's records are put together, and a record goes to the flash from there: thousands of parts of
/// records, whole, left off, repeated and out of their turn, with packets heard and pauses between any two. What the radio holds is
/// always the last record that was written whole, over a restart too, and what it repeats a packet that was heard, whole.
#[test]
fn never_part_of_a_record() {
    let mut t = Two::new(3, false);
    let read = |t: &mut Two| ask(t, msg::READ, &[what::APRS, 0, 0, 0, 0, 200])[3..].to_vec();
    ask(&mut t, msg::BEGIN, &[1, 0]);
    let mut held = read(&mut t);
    let (mut k, mut heard, mut rec, mut off) = (0x0880_0A55u32, Vec::new(), held.clone(), 0);
    let (mut whole, mut torn, mut sent) = (0, 0, 0);
    for i in 0..30_000u32 {
        match rnd(&mut k) % 8 {
            0 | 1 => {
                let info = format!(">{i} {}", "~".repeat(rnd(&mut k) as usize % 200));
                let f = frame(&format!("Q2X{}", (b'A' + (i % 26) as u8) as char), "APRS", &["WIDE1-1"], info.as_bytes());
                t.link.packet(&mut t.r.app, &f, &mut t.out);
                heard.push(info);
            }
            2 => {
                // (over ten seconds the record begun is given up)
                t.r.run([100, 1_000, 3_000, 11_000][rnd(&mut k) as usize % 4]);
            }
            3 => {
                if let Some(f) = t.due() {
                    let p = Frame::parse(&f).unwrap();
                    assert!(p.digis()[0].to_string() == ME && heard.iter().any(|h| h.as_bytes() == p.info), "{:?}", String::from_utf8_lossy(&f));
                    sent += 1;
                }
            }
            n => {
                // a new record, the part before once more, or the next
                if off == 0 || rnd(&mut k) % 12 == 0 {
                    off = 0;
                    rec[29..69].iter_mut().for_each(|b| *b = b'A' + (rnd(&mut k) % 26) as u8);
                    rec[5] = (rnd(&mut k) % 6 << 4 | 1) as u8;
                } else if n == 4 && rnd(&mut k) % 4 == 0 {
                    off = rnd(&mut k) as usize % off;
                }
                let end = (off + 1 + rnd(&mut k) as usize % 80).min(rec.len());
                let mut p = vec![what::APRS, 0, 0];
                [off, rec.len()].iter().for_each(|n| p.extend((*n as u16).to_le_bytes()));
                p.extend(&rec[off..end]);
                match (ask(&mut t, msg::WRITE, &p)[0], end == rec.len()) {
                    (0, false) => off = end,
                    (0, true) => (held, off, whole) = (rec.clone(), 0, whole + 1),
                    _ => (off, torn) = (0, torn + 1),
                }
            }
        }
        assert_eq!(read(&mut t), held, "{i}");
        heard = heard.split_off(heard.len().saturating_sub(40));
    }
    assert!(whole > 1_000 && torn > 100 && sent > 20, "{whole} {torn} {sent}");
    t.r.run(5_000);
    let mut t = Two { r: t.r.restart(), ..t };
    assert_eq!(read(&mut t), held, "over a restart");
}

/// KISS has that room too: a packet that waits when KISS is chosen is gone, and never goes out later as what a PC's program sent.
#[test]
fn not_after_kiss() {
    let mut t = Two::new(5, false);
    t.link.packet(&mut t.r.app, &frame("Q2OCB-7", "APRS", &["WIDE1-1"], b">Walking"), &mut t.out);
    t.r.app.set_value(Item::AprsMode, 2);
    t.link.poll(&mut t.r.app, &mut t.out);
    // (KISS's bytes, a frame begun)
    [&[0xC0, 0][..], &[b'?'; 60]].concat().iter().for_each(|&b| t.link.feed(b));
    t.link.poll(&mut t.r.app, &mut t.out);
    t.r.app.set_value(Item::AprsMode, 1);
    t.link.poll(&mut t.r.app, &mut t.out);
    for _ in 0..20 {
        assert_eq!(t.due().map(|f| String::from_utf8_lossy(&f).into_owned()), None);
        t.r.run(1000);
    }
}

/// The same text from a station by a path; what the radio sends within so many seconds, as TNC2 text.
fn sends(t: &mut Two, n: u32) -> Vec<String> {
    let mut l = vec![];
    for _ in 0..n {
        l.extend(t.due().map(|f| {
            let p = Frame::parse(&f).unwrap();
            let path: String = p.digis().iter().map(|d| format!(",{d}{}", if d.repeated { "*" } else { "" })).collect();
            format!("{}{path}:{}", p.src, String::from_utf8_lossy(p.info))
        }));
        t.r.run(1000);
    }
    l
}

/// One that waits is gone when its time is over, whether or not the channel was ever clear, or the radio's receiver elsewhere: its clock goes
/// round in 18.2 hours, and it would have gone out then.
#[test]
fn nothing_of_yesterdays() {
    let mut t = Two::new(0, false);
    let f = frame("Q2OCB-7", "APRS", &["WIDE1-1"], b">Walking");
    t.link.packet(&mut t.r.app, &f, &mut t.out);
    // (nobody asks what is due: HF mode, a scan, an open squelch)
    (0..65_536).for_each(|_| {
        t.r.now += 1000;
        t.r.app.tick(t.r.now, &t.r.live)
    });
    assert_eq!(sends(&mut t, 10), Vec::<String>::new());
}

/// What begins while one waits, and is over again before its time: Pager mode, HF mode, the region being chosen, PTT, the power gone.
#[test]
fn what_begins_meanwhile() {
    type Do = fn(&mut Two);
    let both: [(&str, Do, Do); 5] = [
        ("Pager mode", |t| t.r.app.set_value(Item::Pocsag, 1), |t| t.r.app.set_value(Item::Pocsag, 0)),
        ("HF mode", |t| assert_eq!(t.r.menu("033"), Screen::Hf), |t| t.r.hold(Key::Exit)),
        ("the region", |t| assert_eq!(t.r.menu("094"), Screen::Edit(Item::Region)), |t| (0..3).for_each(|_| t.r.tap(Key::Exit))),
        ("PTT", |t| t.r.app.key(Ev::Down(Key::Ptt)), |t| t.r.app.key(Ev::Up(Key::Ptt))),
        ("a restart", |_| (), |_| ()),
    ];
    for (name, on, off) in both {
        let mut t = Two::new(5, false);
        let f = frame("Q2OCB-7", "APRS", &["WIDE1-1"], b">Walking");
        t.link.packet(&mut t.r.app, &f, &mut t.out);
        if name == "a restart" {
            t.r.run(3000);
            let Two { r, out, theirs, cfg, s, .. } = t;
            t = Two { r: r.restart(), link: Link::new(), out, theirs, cfg, s };
            t.r.run(1000);
            assert_eq!(t.r.app.get(Item::Digi), 1);
        }
        on(&mut t);
        assert_eq!(t.due(), None, "{name}");
        t.r.run(6000);
        assert_eq!(t.due(), None, "{name}");
        off(&mut t);
        assert_eq!(sends(&mut t, 12), Vec::<String>::new(), "{name}");
    }
}

/// Whatever comes, an hour of it: five seconds between two at the least, and every one what was heard, with our callsign in its place.
#[test]
fn a_flood() {
    for wait in [0, 5] {
        let mut t = Two::new(wait, true);
        let (mut l, mut n) = (vec![], 0);
        for s in 0..3600u32 {
            // three a second, all different, as long as they can be
            for _ in 0..3 {
                n += 1;
                let f = frame(&format!("Q{}ABC-{}", n % 7, n % 16), "APRS", &["WIDE1-1", "WIDE2-1"], format!(">{n:05}{}", "x".repeat(240)).as_bytes());
                t.link.packet(&mut t.r.app, &f, &mut t.out);
            }
            l.extend(sends(&mut t, 1).into_iter().map(|x| (s, x)));
        }
        assert!(l.windows(2).all(|w| w[1].0 - w[0].0 >= 5) && l.len() <= 720, "{}", l.len());
        assert!(l.iter().all(|(_, x)| x.contains(",Q0AAA-7*,WIDE2-1:>")));
        println!("wait {wait}: {} of {n} in an hour", l.len());
    }
}

/// Two such radios beside each other, each hearing all that the other sends: every packet goes round no more often than its path asks, and
/// then there is silence.
#[test]
fn two_of_them() {
    let mut k = 0x0880_1225u32;
    let (mut asked, mut sent) = (0, 0);
    for _ in 0..60 {
        let mut a = Two::new((rnd(&mut k) % 6) as u8, true);
        let mut b = Two::new((rnd(&mut k) % 6) as u8, true);
        let mut s = *b.r.app.settings();
        s.set_callsign(b"Q0BBB");
        b.r.app.set_all(&s);
        b.r.run(1000);
        for turn in 0..90 {
            let mut air: Vec<Vec<u8>> = vec![];
            if turn < 30 && rnd(&mut k) % 3 == 0 {
                let via: Vec<&str> = (0..rnd(&mut k) % 9).map(|_| ["WIDE1-1", "WIDE1-1", "Q0AAA-7", "Q0BBB-7", "WIDE2-1"][rnd(&mut k) as usize % 5]).collect();
                asked += via.iter().filter(|v| **v != "WIDE2-1").count();
                air.push(frame("Q2OCB-7", "APRS", &via, format!(">{turn}").as_bytes()));
            }
            // (each hears the station and the other radio, now one first, now the other)
            let (x, y) = (a.due(), b.due());
            sent += x.is_some() as usize + y.is_some() as usize;
            assert!(turn < 60 || x.is_none() && y.is_none(), "still going round at {turn}");
            for (t, other) in [(&mut a, &y), (&mut b, &x)] {
                air.iter().chain(other).for_each(|f| t.link.packet(&mut t.r.app, f, &mut t.out));
                t.r.run(1000);
            }
        }
    }
    println!("{sent} sent of {asked} places in their paths");
    assert!(sent > 100 && sent <= asked);
}

/// Console at work while the digipeater is: records in pieces, whole, left half way, begun again, wrong; for hours. What goes out is a packet that
/// was heard, whole; and what the radio has is what Console wrote.
#[test]
fn console_beside_it() {
    let mut k = 0x0880_5a5au32;
    let mut t = Two::new(1, false);
    let ask = |t: &mut Two, ty: u8, p: &[u8]| -> Vec<u8> {
        let mut w = [0u8; MAX_WIRE];
        let n = build(ty, 7, p, &mut w).unwrap();
        t.out.0.clear();
        [0].iter().chain(&w[..n]).for_each(|&b| t.link.feed(b));
        t.link.poll(&mut t.r.app, &mut t.out);
        t.out.0.split_mut(|&b| b == 0).filter(|f| !f.is_empty()).find_map(|f| parse(f).ok().map(|f| f.payload.to_vec())).unwrap()
    };
    let read = |t: &mut Two| ask(t, msg::READ, &[what::APRS, 0, 0, 0, 0, 200])[3..].to_vec();
    ask(&mut t, msg::BEGIN, &[1, 0]);
    let mut has = read(&mut t);
    let (mut heard, mut sent, mut written) = (vec![], 0, 0);
    // the record being written, and how much of it has gone
    let mut rec: Option<(Vec<u8>, usize)> = None;
    for n in 0..20_000u32 {
        match rnd(&mut k) % 8 {
            0 | 1 => {
                let i = format!(">{n} {}", "y".repeat(rnd(&mut k) as usize % 200));
                t.link.packet(&mut t.r.app, &frame("Q2OCB-7", "APRS", &["WIDE1-1", "WIDE2-1"], i.as_bytes()), &mut t.out);
                heard.push(frame("Q2OCB-7", "APRS", &["Q0AAA-7*", "WIDE2-1"], i.as_bytes()));
            }
            2 => {
                let mut r = has.clone();
                r[29..35].copy_from_slice(format!("{n:06}").as_bytes());
                rec = Some((r, 0));
            }
            3..=5 => {
                if let Some((r, at)) = &mut rec {
                    let end = (*at + rnd(&mut k) as usize % 90).min(r.len());
                    let mut p = vec![what::APRS, 0, 0];
                    [*at, r.len()].iter().for_each(|n| p.extend((*n as u16).to_le_bytes()));
                    p.extend(&r[*at..end]);
                    let ok = ask(&mut t, msg::WRITE, &p)[0] == 0;
                    *at = end;
                    if ok && end == r.len() {
                        (has, written) = (r.clone(), written + 1);
                    }
                    if !ok || end == r.len() {
                        rec = None;
                    }
                    assert_eq!(read(&mut t), has, "{n}");
                }
            }
            6 => t.r.run([100, 1000, 3000, 12_000][rnd(&mut k) as usize % 4]),
            _ => {
                if let Some(f) = t.due() {
                    assert!(heard.contains(&f), "{n}: {}", String::from_utf8_lossy(&f));
                    sent += 1;
                }
            }
        }
        heard.drain(..heard.len().saturating_sub(4));
    }
    println!("{sent} repeated, {written} records written");
    assert!(sent > 50 && written > 500);
}

/// APRS-22: heard on a channel with the APRS mark nothing is ever sent for a packet, with the digipeater, the answers and the auto reply on and APRS
/// mode off; nor when APRS mode comes on: not for what was heard before, nor for what the decoder still had from that channel in the pass that
/// turned it on (by the cable or by a key) and the one after, nor when it had to wait there for the end of an over.
#[test]
fn a_channel_with_the_mark() {
    use ferrite_app_c::chan::FLAG_APRS;
    let heard = |t: &mut Two, n: u32| {
        for f in [
            frame("Q2OCB-7", "APRS", &["WIDE1-1"], format!(">Walking {n}").as_bytes()),
            frame("Q1BBB-9", "APRS", &["WIDE1-1"], format!(":{ME:9}:a message {n}{{{n}").as_bytes()),
            frame("Q1BBB-9", "APRS", &[], format!(":{ME:9}:no number {n}").as_bytes()),
            frame("Q3ABC-1", "APRS", &[], format!(":{ME:9}:?VER").as_bytes()),
            frame("Q3ABC-1", "APRS", &[], b"?APRS?"),
        ] {
            t.link.packet(&mut t.r.app, &f, &mut t.out);
        }
    };
    let mut t = Two::new(0, true);
    let mut s = *t.r.app.settings();
    (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 454_215_833, -756_976_667);
    t.r.app.set_all(&s);
    for (it, v) in [(Item::Beacon, 9), (Item::AutoReply, 1)] {
        t.r.app.set_value(it, v);
    }
    let mut c = t.r.app.store().get(0).unwrap();
    (c.flags, c.rx, c.cfg.mode) = (FLAG_APRS, 14_500_000, 0);
    t.r.app.store_mut().put(c).unwrap();
    // (what goes by itself in the mode first: the beacon that is due when it comes on)
    let beacon = |x: &String| x.contains(":=") || x.contains(":!");
    assert_eq!(sends(&mut t, 60).iter().filter(|x| beacon(x)).count(), 1);
    let (mut w, p) = ([0u8; MAX_WIRE], [0, ferrite_core_c::link::tune::CHANNEL, 0, 0]);
    for (by_key, over) in [(false, false), (true, false), (true, true)] {
        t.r.app.set_value(Item::AprsMode, 0);
        t.r.run(1000);
        let n = build(msg::TUNE, 7, &p, &mut w).unwrap();
        [0].iter().chain(&w[..n]).for_each(|&b| t.link.feed(b));
        t.link.poll(&mut t.r.app, &mut t.out);
        t.r.run(1000);
        assert!(t.r.app.aprs_mark() && t.r.app.slot(0).chan == Some(0));
        let n = t.r.app.held_messages();
        heard(&mut t, 1 + by_key as u32);
        assert!(t.r.app.held_messages() > n, "decoded");
        assert_eq!(sends(&mut t, 200), Vec::<String>::new());
        heard(&mut t, 3 + by_key as u32);
        t.r.app.set_value(Item::AprsMode, 1);
        if by_key {
            // (the key's pass goes on to the app's own before the decoder's packets are taken)
            t.r.app.tick(t.r.now + 5, &t.r.live);
        }
        if over {
            t.r.app.key(Ev::Down(Key::Ptt));
            assert_eq!(t.r.app.screen(), Screen::Tx);
            t.r.live.tx_state = 1;
            t.r.run(3000);
            t.r.app.key(Ev::Up(Key::Ptt));
            t.r.live.tx_state = 0;
            t.r.app.tick(t.r.now + 5, &t.r.live);
        }
        heard(&mut t, 5 + by_key as u32);
        t.r.app.tick(t.r.now + 10, &t.r.live);
        heard(&mut t, 7 + by_key as u32);
        t.r.run(100);
        let l = sends(&mut t, 200);
        assert!(l.iter().all(beacon) && l.len() <= 1, "by a key: {by_key}, an over: {over}: {l:?}");
        // and what is heard in the mode is answered
        heard(&mut t, 9 + by_key as u32);
        assert!(sends(&mut t, 200).len() >= 4);
    }
}
