//! The questions other stations' programs ask over APRS (rt880-app's ask.rs), the whole radio against Ferrite's own engine: the same
//! packets into both, the clock run a second at a time, what they send compared.
mod rig;
use ferrite_app_c::aprs::AprsCfg;
use ferrite_app_c::aprs_live::uaprs::ax25::Frame;
use ferrite_app_c::aprs_live::{AprsLive, Sending, FRAME_MAX};
use ferrite_app_c::data::{Fix, Pos};
use ferrite_app_c::gpsdata::FIXED_AGE;
use rig::{frame, Rig};
use rt880_app::model::Item;
use rt880_app::{Key, Screen};

const ME: &str = "Q0AAA-7";

struct Two {
    r: Rig,
    theirs: AprsLive,
    cfg: AprsCfg,
    at: Option<(i32, i32)>,
    s: u32,
}

fn info(f: &[u8]) -> String {
    String::from_utf8_lossy(Frame::parse(f).unwrap().info).into_owned()
}

impl Two {
    /// With hourly beacons, and a place; the first beacon gone.
    fn new() -> Two {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::Ssid, 7);
        r.run(30_000); // (it has looked for a GPS receiver)
        let mut t = Two { r, theirs: AprsLive::new(), cfg: AprsCfg { fx25: 0, ..AprsCfg::DEFAULT }, at: None, s: 0 };
        t.beacon(9);
        t.place(Some((454_215_833, -756_976_667)));
        assert_eq!(t.run(60).len(), 1, "the beacon");
        t
    }

    fn beacon(&mut self, v: u8) {
        self.r.app.set_value(Item::Beacon, v);
        self.cfg.beacon = v;
    }

    fn place(&mut self, at: Option<(i32, i32)>) {
        let mut s = *self.r.app.settings();
        s.fixed_on = at.is_some();
        (s.fixed.lat, s.fixed.lon) = at.unwrap_or_default();
        self.r.app.set_all(&s);
        self.at = at;
    }

    fn hear(&mut self, from: &str, via: &[&str], i: &[u8]) {
        let f = frame(from, "APDR16", via, i);
        let had = self.r.app.held_messages();
        self.r.app.packet(&f);
        let rx = self.theirs.receive(&f, self.s, ME.as_bytes(), &self.cfg);
        assert_eq!((self.r.app.held_messages() - had) as usize, rx.inbound.is_some() as usize, "{}", String::from_utf8_lossy(i));
    }

    /// Each second's, ours and theirs; the names of the two programs made one.
    fn seconds(&mut self, n: u32) -> Vec<(u32, Option<String>, Option<String>)> {
        let fix = self.at.map(|(lat, lon)| Fix { pos: Pos { lat, lon }, three_d: false, alt_m: 0, speed_kmh: 0, heading: 0, hdop_x10: 0, used: 0, age_s: FIXED_AGE, utc_s: 0, phone: false, phone_send: false });
        let ours = rt880_app::link::VERSION;
        let name = format!("Ferrite {}", ferrite_core_c::VERSION);
        (0..n)
            .map(|_| {
                let a = self.r.due().map(|f| info(&f));
                if a.is_some() {
                    self.r.app.packet_sent(Ok(700));
                }
                let mut b = [0u8; FRAME_MAX];
                let t = self.theirs.tick(self.s, Sending::All, true, ME.as_bytes(), fix, &self.cfg, &mut b);
                if t.what == "Beacon" && t.len > 0 {
                    self.theirs.beacon_sent(self.s);
                }
                let s = self.s;
                self.s += 1;
                self.r.run(1000);
                (s, a, (t.len > 0).then(|| info(&b[..t.len]).replace(&name, ours)))
            })
            .collect()
    }

    /// What was sent in `n` seconds, the same from both at the same second.
    fn run(&mut self, n: u32) -> Vec<(u32, String)> {
        let l = self.seconds(n);
        l.iter().for_each(|(s, a, b)| assert_eq!(a, b, "at {s}"));
        l.into_iter().filter_map(|(s, a, _)| a.map(|a| (s, a))).collect()
    }

    /// A question to us, and what is sent in the minute after it.
    fn ask(&mut self, q: &str, via: &[&str]) -> Vec<String> {
        self.hear("Q1BBB-9", via, format!(":{ME:9}:{q}").as_bytes());
        let l = self.run(60).into_iter().map(|a| a.1).collect();
        self.run(240);
        l
    }
}

/// APRS-33: each question's answer, Ferrite's to the byte but for our own name; the ones nobody answers; and none of them a message.
#[test]
fn each_questions_answer() {
    let mut t = Two::new();
    t.hear("Q2CAR-7", &[], b"!4525.51N/07554.20W>Mobile");
    t.run(10);
    t.hear("Q3ABC", &["Q9DIG*"], b">by a digipeater");
    t.run(120);
    let here = "=4525.29N/07541.86W[";
    let to = |a: &str| format!(":Q1BBB-9  :{a}");
    let name = rt880_app::link::VERSION;
    for (q, want) in [
        ("?APRSP", here.to_string()),
        ("?APRS?", here.to_string()),
        ("?aprsp  ", here.to_string()),
        ("?APRSS", format!(">{name}")),
        ("?APRSD", to("Directs= Q1BBB-9 Q2CAR-7")),
        ("?APRSH q2car-7", to("Q2CAR-7 heard 1x, last 27 min ago")),
        ("?APRSH Q8NONE", to("Q8NONE not heard")),
        ("?PING?", to("Q1BBB-9>APDR16")),
        ("?VER", to(name)),
        ("?ver?", to(name)),
    ] {
        assert_eq!(t.ask(q, &[]), [want], "{q}");
    }
    assert_eq!(t.ask("?APRST", &["Q9DIG*", "WIDE2-1"]), [to("Q1BBB-9>APDR16,Q9DIG*,WIDE2-1")]);
    assert_eq!(t.ask("?APRST", &["Q9ONE*", "Q9TWO*", "Q9THR-3*", "Q9FOUR-4*", "Q9FIVE-15*", "Q9SIX-12", "Q9SEVE-13", "Q9EIGH-14"]).len(), 1, "cut where it is full");
    for q in ["?APRSM", "?APRSO", "?APRSH", "?APRSH  ", "?APRSX", "?WX?", "?IGATE?"] {
        assert_eq!(t.ask(q, &[]), Vec::<String>::new(), "{q}");
    }
    // numbered: acknowledged first; and every time its sender tries again, answered then too
    assert_eq!(t.ask("?APRSP{5", &[]), [to("ack5"), here.to_string()]);
    assert_eq!(t.ask("?APRSP{5", &[]), [to("ack5"), here.to_string()]);
    assert_eq!(t.r.app.held_messages(), 0);
    // a message that starts with one
    for (k, q) in ["?? where are you", "?", "?PING", "? APRSP"].iter().enumerate() {
        assert_eq!(t.ask(q, &[]), Vec::<String>::new(), "{q}");
        assert_eq!(t.r.app.held_messages(), k as u16 + 1);
    }
    // through a gateway: the one who asked gets it
    t.hear("Q5GATE", &[], format!("}}Q4NET>APRS,TCPIP,Q5GATE*::{ME:9}:?VER").as_bytes());
    assert_eq!(t.run(60).into_iter().map(|a| a.1).collect::<Vec<_>>(), [format!(":Q4NET    :{name}")]);
}

/// APRS-9: 30 s from anything else that goes by itself, one at a time, a digipeater's copy and an old one not at all; nothing without a
/// place where that is asked for.
#[test]
fn when_they_go() {
    let mut t = Two::new();
    let q = |t: &mut Two, via: &[&str], q: &str| t.hear("Q1BBB-9", via, format!(":{ME:9}:{q}").as_bytes());
    q(&mut t, &[], "?VER");
    let a = t.run(5);
    assert_eq!((a.len(), a[0].0), (1, 60), "at once");
    q(&mut t, &[], "?APRSS");
    t.run(2);
    q(&mut t, &["Q9DIG*"], "?APRSS");
    t.run(1);
    q(&mut t, &[], "?APRSD");
    let a = t.run(120);
    assert_eq!((a.len(), a[0].0), (1, 90), "{a:?}");
    // the channel busy for longer than an answer is good for (theirs isn't asked either)
    q(&mut t, &[], "?VER");
    t.r.run(121_000);
    t.s += 121;
    assert_eq!(t.run(30), []);
    t.place(None);
    q(&mut t, &[], "?APRSP");
    assert_eq!(t.run(200), []);
}

/// Nothing is answered that nobody switched on: with the beacons off or manual, APRS mode off, KISS, no callsign, or a battery
/// too low; and an answer that waits when the beacons go off isn't sent once they are on again.
#[test]
fn only_with_automatic_beacons() {
    for v in [0, 1] {
        let mut t = Two::new();
        t.beacon(v);
        for q in ["?APRSP", "?VER", "?APRSD"] {
            assert_eq!(t.ask(q, &[]), Vec::<String>::new());
        }
        t.hear("Q1BBB", &[], b"?APRS?");
        t.run(200);
    }
    let mut t = Two::new();
    t.ask("?VER", &[]);
    t.hear("Q1BBB-9", &[], format!(":{ME:9}:?VER").as_bytes());
    t.hear("Q1BBB-9", &[], b"?APRS?");
    t.beacon(0);
    t.run(3);
    t.beacon(9);
    assert_eq!(t.run(300), []);
    // (our own radio alone: what the engine isn't asked)
    let heard = |r: &mut Rig| {
        for q in [&b":Q0AAA-7  :?APRSP"[..], b":Q0AAA-7  :?VER{4", b"?APRS?"] {
            r.hear("Q1BBB-9", "APRS", &[], q);
            for _ in 0..120 {
                r.run(1000);
                assert_eq!(r.due(), None);
            }
        }
    };
    let mut t = Two::new();
    t.r.app.set_value(Item::AprsMode, 0);
    heard(&mut t.r);
    let mut t = Two::new();
    t.r.app.set_value(Item::AprsMode, 2);
    heard(&mut t.r);
    let mut t = Two::new();
    let mut s = *t.r.app.settings();
    s.set_callsign(b"");
    t.r.app.set_all(&s);
    heard(&mut t.r);
    let mut t = Two::new();
    t.r.live.battery_cutoff = true;
    heard(&mut t.r);
    // nor while a position is being typed
    let mut t = Two::new();
    t.r.tap(Key::Exit); // (it wakes the screen)
    assert_eq!(t.r.menu("069"), Screen::PosEntry);
    t.r.hear("Q1BBB-9", "APRS", &[], b":Q0AAA-7  :?APRSP");
    t.r.run(500);
    assert_eq!(t.r.due(), None);
}

/// APRS-35: one to everyone is answered after 5 to 60 s, once in 5 minutes, and only inside the place it is for. (Our seconds aren't
/// Ferrite's here: the wait is drawn from the clock.)
#[test]
fn one_to_everyone() {
    let mut t = Two::new();
    let (mut ours, mut theirs) = (vec![], vec![]);
    for (at, from, q) in [
        (100, "Q2OCB", "?APRS?"),
        (200, "Q2OCB", "?APRS?"),
        (380, "Q2OCB", "?APRS?"),
        (700, "Q6XYZ", "?APRS? 34.02,-117.15,0200"),
        (800, "Q3ABC", "?APRS? 45.42,-75.69,0010"),
        (1300, "Q3ABC", "?APRS? 45.42,-75.69"),
        (1400, "Q3ABC", "?WX?"),
        (1500, "Q3ABC", "?APRS? 45.42 , -75.11 , 25"),
        (1600, "Q3ABC", "?APRS? 45.42 , -75.11 , 30"),
        (2100, "Q3ABC", "?APRS? 45.42,-75.69,123456"),
        (2200, "Q3ABC", "?APRSP"),
        (2300, "Q3ABC", "?APRS?\r"),
    ] {
        let l = t.seconds(at - t.s);
        ours.extend(l.iter().filter_map(|a| a.1.clone().map(|i| (a.0, i))));
        theirs.extend(l.iter().filter_map(|a| a.2.clone().map(|i| (a.0, i))));
        t.hear(from, &["WIDE1-1"], q.as_bytes());
    }
    let l = t.seconds(300);
    ours.extend(l.iter().filter_map(|a| a.1.clone().map(|i| (a.0, i))));
    theirs.extend(l.iter().filter_map(|a| a.2.clone().map(|i| (a.0, i))));
    let after = |l: &[(u32, String)]| l.iter().map(|a| (a.0 / 100 * 100, a.1.clone())).collect::<Vec<_>>();
    assert_eq!(after(&ours), after(&theirs));
    assert_eq!(ours.iter().map(|a| a.0 / 100).collect::<Vec<_>>(), [1, 8, 16, 23], "{ours:?}");
    assert!(ours.iter().all(|a| (5..=60).contains(&(a.0 % 100)) && a.1 == "=4525.29N/07541.86W["), "{ours:?}");
}

/// Its footprint, as Ferrite reads and measures it: many places and distances, the date line and the poles among them.
#[test]
fn the_places_they_are_for() {
    let (mut in_, mut n) = (0, 0x2545_F491u32);
    let mut rnd = |k: u32| {
        (n ^= n << 13, n ^= n >> 17, n ^= n << 5);
        n % k
    };
    for _ in 0..400 {
        let mut t = Two::new();
        let (lat, lon) = (rnd(1_800_000_000) as i32 - 900_000_000, rnd(3_600_000_000) as i64 - 1_800_000_000);
        t.place(Some((lat, lon as i32)));
        let r = [1, 5, 30, 300, 3_000, 20_000][rnd(6) as usize];
        // (around the distance itself: 1 mile is 0.0145 degrees of latitude)
        let by = |k: u32| (k % 2001) as f64 / 1000.0 - 1.0;
        let (a, b) = (lat as f64 / 1e7 + by(rnd(1 << 30)) * r as f64 * 0.0145, lon as f64 / 1e7 + by(rnd(1 << 30)) * r as f64 * 0.02);
        let b = if b > 180.0 { b - 360.0 } else if b < -180.0 { b + 360.0 } else { b };
        t.hear("Q2OCB", &[], format!("?APRS? {a:.4},{b:.*},{r:04}", rnd(7) as usize).as_bytes());
        let l = t.seconds(70);
        let (o, f) = (l.iter().find_map(|a| a.1.clone()), l.iter().find_map(|a| a.2.clone()));
        assert_eq!(o, f, "{lat} {lon}: {a} {b} {r}");
        in_ += o.is_some() as usize;
    }
    assert!((60..=340).contains(&in_), "{in_}");
}

/// As delivered, a callsign typed and APRS mode on: whatever is heard, what goes out is an acknowledgement of a message to us that has a number,
/// and nothing else.
#[test]
fn as_delivered_acks_alone() {
    let mut k = 0x0880_0001u32;
    let mut rnd = |n: u32| {
        (k ^= k << 13, k ^= k >> 17, k ^= k << 5);
        k % n
    };
    let (mut link, mut out) = (rt880_app::link::Link::new(), Wire);
    let mut r = Rig::aprs("Q0AAA");
    r.app.set_value(Item::Ssid, 7);
    let mut s = *r.app.settings();
    (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 454_215_833, -756_976_667);
    r.app.set_all(&s);
    r.run(30_000);
    let (mut acks, mut owed) = (0, vec![]);
    for n in 0..20_000 {
        let to = ["Q0AAA-7", "Q0AAA", "Q0AAA-9", "Q1BBB", "CQ", "ALL", "QST", "BLN1"][rnd(8) as usize];
        let q = ["?APRSP", "?APRSS", "?APRSD", "?APRSH Q1BBB", "?APRST", "?PING?", "?VER", "?APRS?", "?WX?", "?APRSM", "hello", "?"][rnd(12) as usize];
        let id = [String::new(), format!("{{{}", rnd(99))][rnd(2) as usize].clone();
        let from = ["Q1BBB-9", "Q2CAR", "Q3ABC-1"][rnd(3) as usize];
        let via: &[&str] = [&["WIDE1-1", "WIDE2-1"][..], &["Q0AAA-7"], &["Q9DIG*", "WIDE1-1"], &[]][rnd(4) as usize];
        let i = match rnd(6) {
            0 => ["?APRS?", "?APRS? 45.42,-75.69,0100", "?WX?", "?IGATE?"][rnd(4) as usize].to_string(),
            1 => format!("}}{from}>APRS,TCPIP,Q5GATE*::{to:9}:{q}{id}"),
            2 => "!4525.51N/07554.20W>Mobile".to_string(),
            _ => format!(":{to:9}:{q}{id}"),
        };
        if i.contains(":Q0AAA    :") || i.contains(":Q0AAA-7  :") {
            owed.extend(i.rsplit_once('{').map(|(_, id)| format!(":{from:9}:ack{id}")));
        }
        link.packet(&mut r.app, &frame(if i.starts_with('}') { "Q5GATE" } else { from }, "APRS", via, i.as_bytes()), &mut out);
        r.run(rnd(4) * 700);
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        if let Some((k, _)) = link.packet_due(&mut r.app, &mut f) {
            link.packet_sent(&mut r.app, Ok(700));
            let i = info(&f[..k]);
            assert!(owed.contains(&i), "{n}: {i}");
            acks += 1;
        }
    }
    println!("{acks} acknowledgements, {} asked for", owed.len());
    assert!(acks > 1000);
}

struct Wire;
impl rt880_app::link::Port for Wire {
    fn write(&mut self, _: &[u8]) {}
}

/// Asked without end by one station or by many: an answer every 30 seconds, no more.
#[test]
fn asked_without_end() {
    for many in [false, true] {
        let mut t = Two::new();
        let mut l = vec![];
        let from_ms = t.r.now;
        for s in 0..3000 {
            let from = if many { format!("Q{}ABC-{}", s % 7, s % 16) } else { "Q1BBB-9".to_string() };
            t.r.hear(&from, "APRS", &[], format!(":{ME:9}:{}", ["?VER", "?APRSP", "?APRSS", "?PING?"][s % 4]).as_bytes());
            t.r.hear(&from, "APRS", &[], format!("?APRS?{}", " ".repeat(s % 9)).as_bytes());
            if t.r.due().is_some() {
                t.r.app.packet_sent(Ok(700));
                l.push((t.r.now - from_ms) / 1000);
            }
            t.r.run(1000); // (1.2 s in all)
        }
        println!("many {many}: {} answers in an hour", l.len());
        assert!(l.len() > 100 && l.len() <= 121 && l.windows(2).all(|w| w[1] - w[0] >= 29), "{l:?}");
    }
}

/// Two such radios that ask each other: an answer is never answered, not even one that has a question's words in it.
#[test]
fn no_answer_to_an_answer() {
    let ask = |q: &str| {
        let (mut a, mut b) = (Two::new(), Two::new());
        let mut s = *b.r.app.settings();
        s.set_callsign(b"Q0BBB");
        b.r.app.set_all(&s);
        b.r.run(1000);
        // from the one, as it was typed there
        a.r.app.packet(&frame("Q0BBB-7", "APRS", &[], format!(":{ME:9}:{q}").as_bytes()));
        let mut n = vec![];
        for _ in 0..1200 {
            let (x, y) = (a.r.due(), b.r.due());
            for (k, f) in [x, y].into_iter().enumerate() {
                let (from, to) = if k == 0 { (&mut a.r, &mut b.r) } else { (&mut b.r, &mut a.r) };
                if let Some(f) = f {
                    from.app.packet_sent(Ok(700));
                    to.app.packet(&f);
                    n.push(info(&f));
                }
                from.run(1000);
            }
        }
        n
    };
    for q in ["?APRSP", "?APRSS", "?APRSD", "?APRST", "?PING?", "?VER", "?APRSH Q1BBB", "?APRSH ?VER", "?APRSH ?PING?", "?APRSH ?APRSP", "?APRSH ?APRSHAB"] {
        let n = ask(q);
        println!("{q}: {n:?}");
        assert!(n.len() <= 2, "{q}: {n:?}");
    }
}

/// Smart beacons kept in a radio whose GPS receiver isn't heard send nothing: nor do its answers, the fixed position least of all.
#[test]
fn smart_without_a_receiver() {
    let mut t = Two::new();
    let mut s = *t.r.app.settings();
    s.aprs_fixed = false;
    t.r.app.set_all(&s);
    t.r.app.set_value(Item::Beacon, 10);
    assert_eq!(t.r.app.get(Item::Beacon), 10);
    for q in ["?APRSP", "?VER"] {
        t.r.hear("Q1BBB-9", "APRS", &[], format!(":{ME:9}:{q}").as_bytes());
        t.r.hear("Q1BBB-9", "APRS", &[], b"?APRS?");
        for _ in 0..200 {
            assert_eq!(t.r.due().map(|f| info(&f)), None, "{q}");
            t.r.run(1000);
        }
    }
}
