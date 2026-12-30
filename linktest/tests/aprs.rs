//! The message rules (rt880-app's aprs.rs) against Ferrite's own engine, the same packets into both.
use ferrite_app_c::aprs::AprsCfg;
use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
use ferrite_app_c::aprs_live::{AprsLive, Sending, FRAME_MAX};
use ferrite_app_c::aprs::SMART;
use ferrite_app_c::data::{Data, Fix, MsgState, Pos};
use ferrite_app_c::gpsdata::FIXED_AGE;
use rt880_app::aprs::{self, Aprs, Got, State, BEACON_MAX};

fn frame(src: &str, path: &[&str], info: &[u8]) -> Vec<u8> {
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let p: Vec<Address> = path.iter().map(|t| a(t)).collect();
    let mut o = [0u8; FRAME_MAX];
    let n = Frame::new(a(src), a("APRS"), &p, info).unwrap().write(&mut o).unwrap();
    o[..n].to_vec()
}

/// A position typed in, as a fix.
fn typed_in(lat: i32, lon: i32) -> Fix {
    Fix { pos: Pos { lat, lon }, three_d: false, alt_m: 0, speed_kmh: 0, heading: 0, hdop_x10: 0, used: 0, age_s: FIXED_AGE, utc_s: 0, phone: false, phone_send: false }
}

fn info(f: &[u8]) -> String {
    String::from_utf8_lossy(Frame::parse(f).unwrap().info).into_owned()
}

/// Both engines with one callsign: every packet into both, the clock run a second at a time, what they send compared.
struct Two {
    ours: Aprs,
    theirs: AprsLive,
    me: &'static str,
    now: u32,
    cfg: AprsCfg,
    /// The fixed position, 1e-7 degrees; and how many beacons went.
    at: Option<(i32, i32)>,
    beacons: usize,
    /// Instead of it a receiver's fix, each second (docs/GPS.md).
    gps: Option<fn(u32) -> Option<Fix>>,
    /// The battery's millivolts, for 0 5 6 4.
    mv: u16,
}

/// What theirs says of the power, which ours leaves out (it was never measured here), taken out of a report.
fn no_watts(s: String, cfg: &AprsCfg) -> String {
    match s.strip_suffix("0.5W") {
        Some(t) if cfg.telemetry => t.strip_suffix(' ').unwrap_or(t).to_string(),
        _ => s,
    }
}

impl Two {
    fn new(me: &'static str) -> Two {
        Two { ours: Aprs::new(), theirs: AprsLive::new(), me, now: 1000, cfg: AprsCfg::DEFAULT, at: None, beacons: 0, gps: None, mv: 0 }
    }

    fn hear(&mut self, f: &[u8]) -> Got {
        let ours = self.ours.receive(f, self.me.as_bytes(), self.now);
        let rx = self.theirs.receive(f, self.now, self.me.as_bytes(), &self.cfg);
        let Some(o) = ours else {
            assert!(rx.inbound.is_none() && rx.state.is_none() && rx.notice.is_none());
            assert_eq!(self.ours.echoed().map(|c| c.as_bytes().to_vec()), rx.echo.map(|c| c.as_bytes().to_vec()));
            return Got::Heard;
        };
        if o.got == Got::Message {
            self.ours.auto_reply(&o.from, self.me.as_bytes(), self.now, &self.cfg);
        }
        let what = String::from_utf8_lossy(f);
        assert_eq!(o.got == Got::Message, rx.inbound.is_some(), "{what}");
        assert_eq!(o.got == Got::Notice, rx.notice.is_some(), "{what}");
        if let Some((from, text)) = rx.inbound {
            assert_eq!((o.from.as_bytes(), o.text.as_bytes()), (from.as_bytes(), text.as_bytes()));
        }
        if let Got::Ours(st) = o.got {
            let (peer, text, s) = rx.state.expect("theirs ended too");
            assert_eq!((o.from.as_bytes(), o.text.as_bytes()), (peer.as_bytes(), text.as_bytes()));
            assert_eq!(s, match st { State::Acked => MsgState::Acked, State::Rejected => MsgState::Rejected, State::Failed => MsgState::Failed });
        } else if o.got != Got::Message {
            assert!(rx.state.is_none(), "{what}");
        }
        o.got
    }

    /// `s` seconds; what was sent, the same from both, and the failed.
    fn run(&mut self, s: u32) -> Vec<(u32, String)> {
        let mut sent = Vec::new();
        let gps = ferrite_app_c::gpsdata::GpsData::new();
        gps.set_fixed(self.at.map(|(lat, lon)| ferrite_app_c::data::Pos { lat, lon }));
        self.theirs.readings(self.mv, None, 14_480_000);
        for _ in 0..s {
            let (mut a, mut b) = ([0u8; FRAME_MAX], [0u8; FRAME_MAX]);
            let (r, q) = (self.ours.reply_now(self.now), self.theirs.reply_now(self.now));
            assert_eq!(r.map(|c| c.as_bytes().to_vec()), q.map(|c| c.as_bytes().to_vec()), "an auto reply at {}", self.now);
            if let Some(to) = r {
                let text = self.cfg.reply_text().to_vec();
                self.send(std::str::from_utf8(to.as_bytes()).unwrap(), std::str::from_utf8(&text).unwrap());
            }
            let failed = self.ours.failed(self.me.as_bytes(), self.now, &self.cfg);
            let fix = self.gps.map_or(gps.fix(), |f| f(self.now));
            if self.cfg.smart() {
                self.ours.smart(self.now, &self.cfg, fix);
            }
            let mut n = self.ours.next(self.me.as_bytes(), self.now, &self.cfg, &mut a);
            if n.is_none() {
                // (Some(0): skipped, after Ferrite's wait for a fix)
                let mut made = [0u8; BEACON_MAX];
                n = self.ours.next_beacon(self.me.as_bytes(), self.now, &self.cfg, fix, true, self.mv, &mut made).filter(|&n| n > 0);
                n = n.map(|n| aprs::frame(self.me.as_bytes(), &made[..n], &self.cfg, &mut a).unwrap());
                self.beacons += n.is_some() as usize;
            }
            let t = self.theirs.tick(self.now, Sending::All, true, self.me.as_bytes(), fix, &self.cfg, &mut b);
            if n.is_some() {
                self.ours.went(self.now);
            }
            if t.what == "Beacon" && t.len > 0 {
                self.theirs.beacon_sent(self.now);
            }
            let theirs = t.states.iter().flatten().find(|s| s.2 == MsgState::Failed).map(|s| s.1);
            assert_eq!(failed.map(|f| f.1.as_bytes().to_vec()), theirs.map(|t| t.as_bytes().to_vec()), "failed at {}", self.now);
            assert_eq!(n.map(|n| info(&a[..n])), (t.len > 0).then(|| no_watts(info(&b[..t.len]), &self.cfg)), "at {}", self.now);
            if let Some(n) = n {
                let f = Frame::parse(&a[..n]).unwrap();
                assert_eq!((f.src.call(), f.src.ssid), (self.me.split('-').next().unwrap().as_bytes(), self.me.split('-').nth(1).map_or(0, |s| s.parse().unwrap())));
                let g = Frame::parse(&b[..t.len]).unwrap();
                // (our own name on the air; a Mic-E report has its latitude there)
                assert!(f.dest.call() == b"APZ880" || t.what == "Beacon" && self.cfg.mic_e != 0 && f.dest.call() == g.dest.call());
                assert!(f.digis().iter().map(|d| (d.call(), d.ssid)).eq(g.digis().iter().map(|d| (d.call(), d.ssid))));
                sent.push((self.now, info(&a[..n])));
            }
            self.now += 1;
        }
        sent
    }

    fn send(&mut self, to: &str, text: &str) {
        assert!(self.ours.send(to.as_bytes(), text.as_bytes(), self.now));
        assert!(self.theirs.send(to.as_bytes(), text.as_bytes()));
    }
}

#[test]
fn heard() {
    let mut t = Two::new("N0CALL-7");
    for (src, i, want) in [
        ("AB1CDE-9", &b":N0CALL-7 :On my way{12"[..], Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :On my way{12", Got::Copy),
        ("AB1CDE-9", b":N0CALL-7 :On my way{13", Got::Message),
        ("AB1CDE-9", b":N0CALL   :to the plain call{5", Got::Message),
        ("AB1CDE-9", b":N0CALL-9 :another of ours{6", Got::Heard),
        ("AB1CDE-9", b":N0CALL-0 :said to be 0{6", Got::Heard),
        ("AB1CDE-9", b":N0CALL-7:not padded{6", Got::Heard),
        ("AB1CDE-9", b":N0CALL-7 :no number", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :no number", Got::Copy),
        ("AB1CDE-9", b":N0CALL-7 :a reply-ack one{AB}12", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :a reply-ack one{AB}", Got::Copy),
        ("AB1CDE-9", b":N0CALL-7 :a brace { in the middle", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :too long a number{123456", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :ack", Got::Message),
        ("AB1CDE-9", b":N0CALL-7 :acknowledged, thanks", Got::Message),
        ("AB1CDE-9", b":CQ       :anyone about?", Got::Notice),
        ("AB1CDE-9", b":QST      :net tonight{4", Got::Notice),
        ("AB1CDE-9", b"!5130.00N/00010.00W>a position", Got::Heard),
        ("AB1CDE-9", b"", Got::Heard),
        ("AB1CDE-9", b":", Got::Heard),
        ("AB1CDE-9", b">status", Got::Heard),
        ("GATE-10", b"}XY9ZZ-5>APRS,TCPIP,GATE-10*::N0CALL-7 :from the internet{77", Got::Message),
        ("GATE-10", b"}SMSGTE>APRS,TCPIP,GATE-10*::N0CALL-7 :@5551234 hi{78", Got::Message),
        ("GATE-10", b"}-BAD>APRS::N0CALL-7 :broken{79", Got::Heard),
        ("GATE-10", b"}XY9ZZ-5 no header", Got::Heard),
        ("N0CALL-7", b":AB1CDE-9 :our own come back{1", Got::Heard),
    ] {
        assert_eq!(t.hear(&frame(src, &["WIDE1-1"], i)), want, "{}", String::from_utf8_lossy(i));
        t.run(3);
    }
}

/// The beacons against Ferrite's, second by second: every mode there is without movement, the comment's rate, the symbol,
/// ambiguity, Mic-E and the path; "Beacon now", the one after voice, and with messages waiting too.
#[test]
fn beacons() {
    let base = AprsCfg { fx25: 0, ..AprsCfg::DEFAULT };
    let mut with = Vec::new();
    for beacon in 0..9u8 {
        with.push(AprsCfg { beacon, ..base });
    }
    for k in 0..4u8 {
        with.push(AprsCfg { beacon: 2, text_every: k, ambiguity: k + 1, ..base });
        with.push(AprsCfg { beacon: 2, mic_e: k + 1, symbol: k * 2, path: k.min(2), ..base });
        with.push(AprsCfg { beacon: 2, mic_e: k + 4, symbol: 9, ambiguity: k, ..base });
    }
    let (mut own, mut comment) = (base, [0u8; 40]);
    own.custom[..15].copy_from_slice(b"WIDE1-1,WIDE2-2");
    comment[..22].copy_from_slice(b"on a hill, 145.500 too");
    with.push(AprsCfg { beacon: 2, path: 3, comment, ..own });
    with.push(AprsCfg { beacon: 2, mic_e: 3, comment, text_every: 1, after_voice: true, ..base });
    with.push(AprsCfg { beacon: 1, after_voice: true, ..base });
    with.push(AprsCfg { after_voice: true, ..base });
    for (i, cfg) in with.into_iter().enumerate() {
        let mut t = Two { cfg, at: Some([(454_215_833, -756_976_667), (-338_567_844, 1_512_152_967), (12_345, -54_321)][i % 3]), ..Two::new("N0CALL-7") };
        let every = cfg.every_min().map(|m| m as u32 * 60);
        let s = t.run(4000);
        assert_eq!(t.beacons, every.map_or(0, |e| 4000usize.div_ceil(e as usize)), "{i}");
        assert_eq!(s.len(), t.beacons);
        t.ours.ask_beacon();
        t.theirs.beacon_now();
        assert_eq!(t.run(3).len(), 1, "{i}: asked for");
        t.ours.after_voice(&t.cfg);
        if cfg.after_voice {
            t.theirs.after_voice();
        }
        let n = t.beacons;
        t.run(60);
        if every.is_none() {
            assert_eq!(t.beacons - n, (cfg.after_voice && cfg.beacon != 0) as usize, "{i}: after voice, when it is on and there is a mode");
        }
        t.send("AB1CDE-9", "on the way");
        t.run(900);
    }
}

/// A drive with a receiver, made up: into town, stop and go, a turn every so often, a tunnel with no fix, out along a main road, a walk, parked.
fn drive(now: u32) -> Option<Fix> {
    let t = now - 1000;
    let (kmh, heading) = match t % 7200 {
        0..=599 => (48 + (t / 7 % 9) as u16, (t / 45 * 90 % 360) as u16),
        600..=899 => (if t / 40 % 2 == 0 { 0 } else { 31 }, 270),
        900..=1199 => return None,
        1200..=2999 => (96 + (t % 11) as u16, (t / 6 % 360) as u16),
        3000..=4799 => (5, (t / 90 * 47 % 360) as u16),
        _ => (0, 0),
    };
    // (no new sentence for a while now and then)
    let age_s = if t % 500 > 400 { (t % 500 - 400) as u16 } else { 0 };
    Some(Fix { three_d: t % 300 < 250, alt_m: 55 - (t % 80) as i32, speed_kmh: kmh, heading, hdop_x10: 9, used: 8, age_s, ..typed_in(437_000_000 + t as i32 * 900, -794_000_000 + t as i32 * 700) })
}

/// APRS-24, GPS-33: SmartBeaconing with its presets and with values of one's own, and the timed beacons, on the move against Ferrite's
/// engine, second by second: when each goes and what is in it (course, speed, height), a fix grown old, none for a while, none at all.
#[test]
fn beacons_on_the_move() {
    let base = AprsCfg { fx25: 0, ..AprsCfg::DEFAULT };
    let smart = AprsCfg { beacon: SMART as u8, ..base };
    let mut with = vec![(base, 0..=0)];
    for (sb_preset, sent) in [(0, 40..=90), (1, 40..=110), (2, 25..=80)] {
        with.push((AprsCfg { sb_preset, ..smart }, sent));
    }
    with.push((AprsCfg { sb_preset: 3, sb: [1, 60, 5, 3, 5, 0, 5], ..smart }, 90..=240));
    with.push((AprsCfg { mic_e: 3, text_every: 2, ambiguity: 1, after_voice: true, ..smart }, 40..=90));
    with.push((AprsCfg { beacon: 13, ..smart }, 40..=90)); // (a distance mode of old: smart)
    for beacon in 2..10 {
        with.push((AprsCfg { beacon, ..base }, 1..=170));
    }
    for (cfg, sent) in with {
        let mut t = Two { cfg, gps: Some(drive), ..Two::new("Q0AAA-9") };
        let s = t.run(10_000);
        assert!(sent.contains(&t.beacons), "{} of {sent:?} with mode {}, preset {}", t.beacons, cfg.beacon, cfg.sb_preset);
        assert_eq!(s.len(), t.beacons);
        if cfg.smart() && cfg.mic_e == 0 && cfg.sb_preset < 3 {
            // with a height and without one (a 2D fix), moving and standing
            let some = |p: fn(&str) -> bool| s.iter().any(|s| p(&s.1)) && s.iter().any(|s| !p(&s.1));
            assert!(some(|s| s.contains("/A=")) && some(|s| s.get(23..24) == Some("/")), "preset {}: {s:?}", cfg.sb_preset);
        }
        t.ours.ask_beacon();
        t.theirs.beacon_now();
        t.send("Q0ZZZ-5", "on the way");
        t.run(900);
    }
    // no fix ever: every one waits two minutes, and is skipped
    let mut t = Two { cfg: smart, gps: Some(|_| None), ..Two::new("Q0AAA-9") };
    t.run(8_000);
    assert_eq!(t.beacons, 0);
}

/// APRS-54: the battery's voltage after the comment, in every beacon with 0 5 6 4 on, as Ferrite writes it and left out where
/// Ferrite leaves it out: with comments of every length, standing and on the move, by hand, by time, plain and Mic-E; none before the
/// first reading, and none at all with it off.
#[test]
fn telemetry_in_beacons() {
    let mut with = 0;
    for n in 0..=40usize {
        let mut comment = [0u8; 40];
        comment[..n].iter_mut().zip(b"Comment of our own, as long as it may be".iter()).for_each(|(c, t)| *c = *t);
        for (k, mv) in [(0u8, 0u16), (1, 7_840), (2, 8_350), (3, 6_949), (0, 12_600)] {
            let cfg = AprsCfg { beacon: 2, telemetry: true, comment, mic_e: k, text_every: k, fx25: 0, ..AprsCfg::DEFAULT };
            let gps: Option<fn(u32) -> Option<Fix>> = if n % 2 == 0 { None } else { Some(drive) };
            let mut t = Two { cfg, at: Some((454_215_833, -756_976_667)), gps, mv, ..Two::new("Q0AAA-9") };
            let s = t.run(600);
            let v = format!("{}.{}V", (mv as u32 + 50) / 1000, (mv as u32 + 50) / 100 % 10);
            assert!(s.len() >= 8);
            for b in &s {
                assert!(!b.1.contains("0.5W") && (mv > 0 || !b.1.contains("0.0V")), "{b:?}");
                with += b.1.ends_with(&v) as usize;
            }
            if mv > 0 && n < 25 && gps.is_none() {
                assert!(s.iter().all(|b| b.1.ends_with(&v)), "{n}: {s:?}");
            }
            let mut t = Two { cfg: AprsCfg { telemetry: false, ..cfg }, at: t.at, gps, mv, ..Two::new("Q0AAA-9") };
            assert!(t.run(600).iter().all(|b| !b.1.ends_with(&v)));
        }
    }
    assert!(with > 1_000);
}

/// With no callsign, or none that fits, nothing goes, whatever is on; with no position a beacon is skipped.
#[test]
fn no_beacon_without() {
    let cfg = AprsCfg { beacon: 2, after_voice: true, ..AprsCfg::DEFAULT };
    let at = Some(typed_in(10_000_000, 20_000_000));
    let (mut a, mut out) = (Aprs::new(), [0u8; BEACON_MAX]);
    for me in [&b""[..], b"TOOLONG-7", b"-7", b"Q0AAA-77"] {
        for s in 0..200 {
            a.ask_beacon();
            a.after_voice(&cfg);
            assert_eq!(a.next_beacon(me, s, &cfg, at, false, 0, &mut out), None);
        }
    }
    let mut a = Aprs::new();
    a.ask_beacon();
    assert_eq!(a.next_beacon(b"Q0AAA", 5, &cfg, None, false, 0, &mut out), Some(0));
    assert_eq!(a.next_beacon(b"Q0AAA", 6, &cfg, at, false, 0, &mut out), None, "not before its time again");
}

/// Our own beacon back from the digipeaters: the first is said (APRS-36), the first two are kept with it (APRS-53).
#[test]
fn heard_back() {
    let mut t = Two { cfg: AprsCfg { beacon: 2, fx25: 0, ..AprsCfg::DEFAULT }, at: Some((454_215_833, -756_976_667)), ..Two::new("N0CALL-7") };
    let own = |digis: &[(&str, bool)], i: &str| {
        let mut p: Vec<Address> = digis.iter().map(|d| Address::from_text(d.0.as_bytes()).unwrap()).collect();
        p.iter_mut().zip(digis).for_each(|(a, d)| a.repeated = d.1);
        let mut o = [0u8; FRAME_MAX];
        let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
        let n = Frame::new(a("N0CALL-7"), a("APZ880"), &p, i.as_bytes()).unwrap().write(&mut o).unwrap();
        o[..n].to_vec()
    };
    for turn in 0..11 {
        let s = t.run(60);
        let i = &s[0].1;
        for (digis, _) in [(&[("Q1DIG", true), ("WIDE1", true)][..], 0), (&[("Q1DIG", true), ("Q2DIG-3", true), ("WIDE2-1", false)], 0), (&[("Q3DIG", true)], 0)].iter().take(turn % 4) {
            t.hear(&own(digis, i));
        }
        let ours: Vec<_> = (0..t.ours.beacons_sent()).map(|k| t.ours.sent_beacon(k, t.now).unwrap()).collect();
        let theirs: Vec<_> = (0..t.theirs.beacons_sent()).map(|k| t.theirs.sent_beacon(k).unwrap()).collect();
        let theirs: Vec<_> = theirs.iter().map(|b| (b.ago_s, b.by.map(|c| c.as_bytes().to_vec()))).collect();
        // (theirs keeps more of them)
        assert_eq!(ours.len(), (turn + 1).min(8));
        assert_eq!(ours.iter().map(|b| b.1.map(|c| c.as_bytes().to_vec())).collect::<Vec<_>>(), theirs.iter().take(ours.len()).map(|b| b.1.clone()).collect::<Vec<_>>());
    }
}

/// The auto reply against Ferrite's: who gets one, when, and once in half an hour.
#[test]
fn auto_reply() {
    let mut on = AprsCfg { reply: 1, ..AprsCfg::DEFAULT };
    on.reply_text[..9].copy_from_slice(b"back at 6");
    for (delay, to) in [(0u8, &b"*"[..]), (1, b"AB1CDE*"), (2, b"AB1CDE-9"), (3, b""), (1, b"XY9ZZ-5")] {
        let mut cfg = on;
        cfg.reply = 1 | delay << 4;
        cfg.reply_to = [0; 9];
        cfg.reply_to[..to.len()].copy_from_slice(to);
        let mut t = Two { cfg, ..Two::new("N0CALL-7") };
        let mut n = 0;
        for (k, from) in ["AB1CDE-9", "AB1CDE", "XY9ZZ-5", "N0CALL-1", "WXBOT", "AB1CDE-9"].iter().cycle().take(18).enumerate() {
            t.hear(&frame(from, &[], format!(":N0CALL-7 :hello {k}{{{k}").as_bytes()));
            n += t.run(400).iter().filter(|s| s.1.contains("back at 6")).count();
        }
        assert!(n > 0, "{}", String::from_utf8_lossy(to));
    }
    // off, or with nothing to say: none
    for cfg in [AprsCfg { reply: 0, ..on }, AprsCfg { reply_text: [0; 45], ..on }] {
        let mut t = Two { cfg, ..Two::new("N0CALL-7") };
        t.hear(&frame("AB1CDE-9", &[], b":N0CALL-7 :hello{1"));
        assert_eq!(t.run(900).len(), 1, "the ack alone");
    }
}

/// How often a message is tried (0 5 2 0 7), and when: Ferrite's.
#[test]
fn retries() {
    for retries in 0..=9 {
        let mut t = Two { cfg: AprsCfg { retries, ..AprsCfg::DEFAULT }, ..Two::new("N0CALL-7") };
        t.send("AB1CDE-9", "are you there");
        assert_eq!(t.run(3000).len(), t.cfg.tries() as usize, "{retries}");
    }
}

#[test]
fn without_a_callsign_nothing_is_ours() {
    let mut a = Aprs::new();
    let rx = a.receive(&frame("AB1CDE-9", &[], b":N0CALL-7 :hello{1"), b"", 5).unwrap();
    assert_eq!((rx.got, rx.from.as_bytes()), (Got::Heard, &b"AB1CDE-9"[..]));
    let mut out = [0u8; FRAME_MAX];
    assert!(a.send(b"AB1CDE-9", b"hi", 5));
    assert_eq!(a.next(b"", 6, &AprsCfg::DEFAULT, &mut out), None);
    assert_eq!(a.next(b"TOOLONG-7", 6, &AprsCfg::DEFAULT, &mut out), None);
}

/// Tried five times, then failed; ended by an ack or a rejection.
#[test]
fn ours() {
    let mut t = Two::new("N0CALL-7");
    t.send("AB1CDE-9", "are you there");
    let s = t.run(1000);
    assert_eq!(s.iter().map(|s| s.0 - 1000).collect::<Vec<_>>(), [0, 30, 90, 210, 450]);
    assert!(s.iter().all(|s| s.1 == ":AB1CDE-9 :are you there{1"));
    for (reply, got) in [("ack2", Got::Ours(State::Acked)), ("rej3", Got::Ours(State::Rejected)), ("yes{9}4", Got::Message)] {
        t.send("AB1CDE-9", "again");
        t.run(40);
        assert_eq!(t.hear(&frame("AB1CDE-9", &[], format!(":N0CALL-7 :{reply}").as_bytes())), got);
        assert!(t.run(600).iter().all(|s| s.1.contains(":ack")), "{reply}");
    }
    // to a callsign with no SSID, any of its stations' ack counts; to one with, only that one's
    t.send("AB1CDE", "x");
    t.run(2);
    assert_eq!(t.hear(&frame("AB1CDE-5", &[], b":N0CALL-7 :ack5")), Got::Ours(State::Acked));
    t.send("AB1CDE-9", "x");
    t.run(2);
    assert_eq!(t.hear(&frame("AB1CDE-5", &[], b":N0CALL-7 :ack6")), Got::Heard);
}

/// Four at once and no more; their retries 30 s apart; acks go first.
#[test]
fn four_at_once() {
    let mut t = Two::new("N0CALL-7");
    (1..=4).for_each(|i| t.send("AB1CDE-9", &format!("message {i}")));
    assert!(!t.ours.send(b"AB1CDE-9", b"a fifth", t.now) && !t.theirs.send(b"AB1CDE-9", b"a fifth"));
    t.hear(&frame("AB1CDE-9", &[], b":N0CALL-7 :hello{50"));
    let s = t.run(1500);
    assert_eq!(s[0].1, ":AB1CDE-9 :ack50");
    assert_eq!(s.len(), 21);
    assert!(!t.ours.send(b"AB1CDE-9", b"not | carried", t.now));
    assert!(!t.ours.send(b"", b"to nobody", t.now));
    assert!(!t.ours.send(b"AB1CDE-9", &[b'x'; 68], t.now));
}

/// Anything at all, cut short or changed: the same from both, and no panic.
#[test]
fn rubbish() {
    let mut t = Two::new("N0CALL-7");
    let mut s = 0x1234_5678u32;
    let mut r = move |n: usize| { s ^= s << 13; s ^= s >> 17; s ^= s << 5; s as usize % n };
    // (no notices: each engine remembers those its own way, so they'd push out other messages at other times)
    let seeds: [&[u8]; 4] = [b":N0CALL-7 :hello there{12", b":N0CALL-7 :ack12}34", b"}XY9ZZ-5>APRS,TCPIP*::N0CALL-7 :hi{7}8", b":N0CALL   :rej1"];
    for _ in 0..60_000 {
        let mut i = seeds[r(4)].to_vec();
        for _ in 0..r(4) {
            let k = r(i.len());
            i[k] = b"{}:-| \r0A>*~"[r(12)];
        }
        i.truncate(i.len() - r(3).min(i.len() - 1));
        t.hear(&frame("AB1CDE-9", &[], &i));
        t.run(1);
        t.now += r(20) as u32;
    }
    for n in 0..40 {
        t.hear(&vec![0x82; n]);
    }
}

// ---- the App: slot C, the screens, two radios ----

use rt880_app::keys::{Ev, Key};
use rt880_app::model::{Item, Live};
use rt880_app::{App, Screen, APRS_SLOT};

/// A blank SPI flash.
struct Spi(Vec<u8>);

impl rt880_app::store::Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        b.copy_from_slice(&self.0[a as usize..a as usize + b.len()]);
    }
    fn erase(&mut self, a: u32) -> rt880_app::store::Done {
        self.0[a as usize..a as usize + 4096].fill(0xFF);
        Ok(())
    }
    fn program(&mut self, a: u32, d: &[u8]) -> rt880_app::store::Done {
        self.0[a as usize..].iter_mut().zip(d).for_each(|(x, y)| *x &= y);
        Ok(())
    }
}

struct Radio {
    app: Box<App>,
    now: u32,
}

impl Radio {
    /// On, with a callsign and APRS mode, in the UK.
    fn new(call: &str) -> Radio {
        let mut app = Box::new(App::new());
        app.mount(Box::leak(Box::new(Spi(vec![0xFF; 4 << 20]))));
        let mut s = ferrite_app_c::settings::Settings::DEFAULT;
        s.set_callsign(call.as_bytes());
        app.set_all(&s);
        app.set_value(Item::Region, 1 + ferrite_core_c::txplan::Region::ALL.iter().position(|r| *r == ferrite_core_c::txplan::Region::Uk).unwrap() as u8);
        let mut r = Radio { app, now: 5000 };
        r.run(20);
        r
    }

    fn aprs(call: &str) -> Radio {
        let mut r = Radio::new(call);
        r.app.set_value(Item::AprsMode, 1);
        r.run(20);
        r
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.now += 10;
            self.app.tick(self.now, &Live::new());
            while self.app.pop_cmd().is_some() {}
        }
    }

    fn tap(&mut self, k: Key) {
        for e in [Ev::Down(k), Ev::Short(k), Ev::Up(k)] {
            self.app.key(e);
        }
        self.run(20);
    }

    /// Typed on the keypad as letters: (key, taps).
    fn typed(&mut self, t: &[(u8, u8)]) {
        for &(k, n) in t {
            for _ in 0..n {
                self.tap(Key::Digit(k));
            }
            self.run(1100);
        }
    }

    fn menu(&mut self, path: &[u8]) {
        for _ in 0..8 {
            self.tap(Key::Exit);
            if self.app.screen() == Screen::Home {
                break;
            }
        }
        self.tap(Key::Menu);
        path.iter().for_each(|&d| self.tap(Key::Digit(d)));
    }

    fn due(&mut self) -> Option<Vec<u8>> {
        let mut f = [0u8; FRAME_MAX];
        self.app.packet_due(&mut f).map(|n| f[..n].to_vec())
    }
}

/// APRS-15, APRS-19: slot C on the region's frequency, held there, and back as it was.
#[test]
fn slot_c() {
    let mut r = Radio::new("N0CALL");
    r.app.set_freq(APRS_SLOT, 43_350_000);
    r.run(50);
    let was = r.app.slot(APRS_SLOT);
    assert!(!r.app.aprs_home());
    r.app.set_value(Item::AprsMode, 1);
    r.run(20);
    let c = r.app.slot(APRS_SLOT);
    assert_eq!((c.f, c.mode, c.tone, c.rx_tone, c.offset, c.power, c.chan), (14_480_000, 0, 0, 0, 0, 0, None));
    assert!(r.app.aprs_home() && r.app.muted() & 4 != 0);
    r.app.set_freq(APRS_SLOT, 14_550_000);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_480_000, "held");
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT), was);
    assert!(!r.app.aprs_home() && r.app.muted() == 0);
}

/// One radio writes to another, on the keypad: it arrives, is acknowledged, the reply too.
#[test]
fn two_radios() {
    let (mut a, mut b) = (Radio::aprs("Q0AAA"), Radio::aprs("Q0BBB"));
    a.menu(&[0, 5, 2]);
    assert_eq!(a.app.screen(), Screen::Msgs);
    a.tap(Key::Hash);
    a.typed(&[(7, 2), (0, 1), (2, 2), (2, 2), (2, 2), (1, 1), (7, 5)]); // Q0BBB-7
    a.tap(Key::Menu);
    a.typed(&[(4, 2), (4, 3)]); // "hi"
    a.tap(Key::Menu);
    assert_eq!(a.app.screen(), Screen::Msgs);
    a.run(1000);
    let f = a.due().expect("sent");
    assert_eq!(info(&f), ":Q0BBB-7  :hi{1");
    assert_eq!(a.due(), None);
    b.app.packet(&f);
    b.run(20);
    assert_eq!(b.app.screen(), Screen::Msg, "over home");
    let ack = b.due().expect("an ack");
    assert_eq!(info(&ack), ":Q0AAA-7  :ack1");
    // the ack is lost: tried again, acknowledged again, shown once
    a.run(31_000);
    let again = a.due().expect("tried again");
    assert_eq!(info(&again), info(&f));
    b.app.packet(&again);
    let ack = b.due().expect("acknowledged again");
    a.app.packet(&ack);
    a.run(900_000);
    assert_eq!(a.due(), None, "delivered");
    // MENU replies
    b.tap(Key::Menu);
    assert_eq!(b.app.screen(), Screen::Text);
    b.typed(&[(6, 3), (5, 2)]); // "ok"
    b.app.key(Ev::Down(Key::Ptt));
    b.app.key(Ev::Up(Key::Ptt));
    b.run(1000);
    assert!(b.app.pop_cmd().is_none(), "PTT keys nothing");
    // (its log had one message before this one: the numbers go by the log)
    let f = b.due().expect("the reply");
    assert_eq!(info(&f), ":Q0AAA-7  :ok{2");
    a.app.packet(&f);
    assert_eq!(info(&a.due().unwrap()), ":Q0BBB-7  :ack2");
}

/// The card of a message that came while home showed (APRS-6.6): ▲▼ leave it, hold MENU goes to the list, where EXIT is home.
#[test]
fn the_card_over_home() {
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&frame("Q0BBB-7", &[], b":Q0AAA-7  :first{1"));
    r.app.packet(&frame("Q0CCC-7", &[], b":Q0AAA-7  :second{2"));
    r.run(20);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.tap(Key::Down);
    r.tap(Key::Up);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.app.key(Ev::Down(Key::Menu));
    r.app.key(Ev::Long(Key::Menu));
    r.app.key(Ev::Up(Key::Menu));
    assert_eq!(r.app.screen(), Screen::Msgs);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Msg);
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Msgs, "opened from the list");
    r.tap(Key::Exit);
    assert_eq!(r.app.screen(), Screen::Home);
}

/// APRS-10: a packet of ours goes by Ferrite's dice: never while the channel is busy, tried at once when it is clear and then
/// each 100 ms, 64 times in 256. Two radios that waited for the same transmission to end start together one time in seven, where
/// they always did before v0.97.
#[test]
fn the_dice_on_a_clear_channel() {
    use ferrite_app_c::aprs_live::{Clear, ClearWait};
    use rt880_app::packet::Turn;
    // (the radio's own: its core's clock, and what its receiver hears)
    struct Noise(u64);
    impl Noise {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as u32
        }
    }
    // how long after the channel is clear, asked every 7 ms
    let wait = |t: &mut Turn, n: &mut Noise, at: u32| {
        for k in 0..70 {
            assert!(!t.may(at.wrapping_add(k * 7), true, n.next()), "busy");
        }
        (0u32..).map(|k| k * 7).find(|k| t.may(at.wrapping_add(490 + k), false, n.next())).unwrap()
    };
    let (mut a, mut b, mut na, mut nb) = (Turn::new(), Turn::new(), Noise(1), Noise(2));
    let (mut together, mut slots, mut sum) = (0, [0u32; 8], 0);
    const N: u32 = 20_000;
    for k in 0..N {
        let at = k.wrapping_mul(3_000_017); // (the ms clock wrapping on the way)
        let (x, y) = (wait(&mut a, &mut na, at), wait(&mut b, &mut nb, at));
        assert!(x / 7 * 7 == x && x % 100 <= 7 * (x / 100 + 1), "each 100 ms: {x}");
        slots[(x as usize / 100).min(7)] += 1;
        sum += x;
        together += (x / 100 == y / 100) as u32;
    }
    let of = |n: u32| n as f64 / N as f64;
    assert!((0.24..0.26).contains(&of(slots[0])) && (0.177..0.198).contains(&of(slots[1])), "{slots:?}");
    assert!((0.13..0.156).contains(&of(together)), "{}", of(together));
    assert!((290..330).contains(&(sum / N)), "{} ms on average", sum / N);
    // Ferrite's own, with the same dice: the first and the later tries alike
    let mut theirs = [0u32; 8];
    let mut n = Noise(3);
    for k in 0..N {
        let mut w = ClearWait::default();
        w.start(k * 10_000);
        let x = (0..).map(|j| j * 7).find(|j| w.poll(k * 10_000 + j, false, (n.next() >> 20) as u8) == Clear::Send).unwrap();
        theirs[(x as usize / 100).min(7)] += 1;
    }
    for (x, y) in slots.iter().zip(&theirs) {
        assert!((of(*x) - of(*y)).abs() < 0.015, "{slots:?} {theirs:?}");
    }
    // the same noise in both, as a dead receiver's would be, but asked at other moments: not in step for long
    let (mut a, mut b) = (Turn::new(), Turn::new());
    let same = (0..2000u32).filter(|k| wait(&mut a, &mut Noise(9), k * 5000) == wait(&mut b, &mut Noise(9), k * 5000)).count();
    assert_eq!(same, 2000, "(nothing but the noise tells two of them apart)");
}

/// Nothing goes out with the mode off, no callsign, one too long, no region, or from the cable's keys.
#[test]
fn nothing_sent() {
    let msg = frame("AB1CDE-9", &[], b":Q0AAA-7  :hello{1");
    let mut r = Radio::new("Q0AAA");
    r.app.packet(&msg);
    assert_eq!((r.due(), r.app.screen()), (None, Screen::Home), "off");
    for call in ["", "Q0AAAAA", "N0CALL", "Q0/A"] {
        let mut r = Radio::aprs(call);
        r.app.packet(&msg);
        r.run(20);
        assert_eq!((r.due(), r.app.screen()), (None, Screen::Home), "{call}");
    }
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    let mut low = Live::new();
    low.battery_cutoff = true;
    r.now += 10;
    r.app.tick(r.now, &low);
    assert_eq!(r.due(), None, "battery below the transmit cut-off");
    // no region chosen: Ferrite's own 144.390
    let mut r = Radio::aprs("Q0AAA");
    r.app.set_value(Item::Region, 0);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_439_000);
    // the mode off drops what waited
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    r.app.set_value(Item::AprsMode, 1);
    r.run(2000);
    assert_eq!(r.due(), None);
    // keyed by hand: not over it
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.due(), None);
    r.app.key(Ev::Up(Key::Ptt));
    assert!(r.due().is_some());
}

/// Slot C changed since the last pass (a channel tuned over the cable): the packet due waits until APRS mode has the slot back,
/// and never goes out where it was tuned to; nor before the mode has taken the slot.
#[test]
fn only_as_the_mode_holds_slot_c() {
    let msg = frame("AB1CDE-9", &[], b":Q0AAA-7  :hello{1");
    let mut r = Radio::aprs("Q0AAA");
    r.app.packet(&msg);
    r.app.set_freq(APRS_SLOT, 14_550_000);
    assert_eq!((r.app.slot(APRS_SLOT).f, r.due()), (14_550_000, None));
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_480_000);
    assert!(r.due().is_some());
    let mut r = Radio::new("Q0AAA");
    r.app.set_value(Item::AprsMode, 1);
    r.app.packet(&msg);
    assert_eq!(r.due(), None, "slot C is still ours");
    r.run(20);
    assert!(r.due().is_some());
}

/// The same from Pager mode to APRS mode: no packet on the pagers' frequency.
#[test]
fn no_packet_while_slot_c_is_the_pagers() {
    let mut r = Radio::new("Q0AAA");
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 43_998_750);
    r.app.set_value(Item::AprsMode, 1);
    r.app.packet(&frame("AB1CDE-9", &[], b":Q0AAA-7  :hello{1"));
    assert_eq!(r.due(), None, "slot C is still the pagers'");
    r.run(20);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_480_000);
    assert!(r.due().is_some());
}

/// APRS mode switched off (over the cable) and PTT pressed on slot C before the app's next pass: the over is on the frequency
/// that was checked, and the slot is as it was once PTT is let go.
#[test]
fn slot_c_stays_put_under_an_over() {
    let mut r = Radio::new("Q0AAA");
    r.app.set_freq(APRS_SLOT, 13_855_000);
    r.app.set_value(Item::AprsMode, 1);
    r.run(20);
    while r.app.active() != APRS_SLOT {
        r.run(1500);
        r.tap(Key::Exit);
    }
    r.app.set_value(Item::AprsMode, 0);
    r.app.key(Ev::Down(Key::Ptt));
    r.now += 10;
    r.app.tick(r.now, &Live::new());
    let keyed = std::iter::from_fn(|| r.app.pop_cmd()).any(|c| c == rt880_app::Cmd::Tx(true));
    assert_eq!((keyed, r.app.slot(APRS_SLOT).air().tx_f()), (true, 14_480_000), "not 138.55 MHz, which nobody asked about");
    r.run(500);
    assert_eq!(r.app.slot(APRS_SLOT).f, 14_480_000);
    r.app.key(Ev::Up(Key::Ptt));
    r.run(50);
    assert_eq!(r.app.slot(APRS_SLOT).f, 13_855_000);
    r.app.key(Ev::Down(Key::Ptt));
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).all(|c| c != rt880_app::Cmd::Tx(true)), "outside the UK's bands");
}

/// PTT on the APRS slot writes a message; the voice transmitter and the dialler are refused there.
#[test]
fn no_voice_on_the_aprs_slot() {
    let mut r = Radio::aprs("Q0AAA");
    while r.app.active() != APRS_SLOT {
        r.run(1500);
        r.tap(Key::Exit);
    }
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Text);
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).all(|c| !matches!(c, rt880_app::Cmd::Tx(true))));
    r.app.key(Ev::Up(Key::Ptt));
}

/// APRS-3, APRS-3.1, APRS-5: the stations heard on MENU 0 5 1: the row stays on its station as others come in above it, MENU
/// opens it, MENU there writes it a message, and the ages count on.
#[test]
fn the_heard_pages() {
    let mut r = Radio::aprs("Q0AAA");
    r.menu(&[0, 5, 1]);
    assert_eq!(r.app.screen(), Screen::Heard);
    for k in [Key::Menu, Key::Up, Key::Down] {
        r.tap(k);
        assert_eq!((r.app.screen(), r.app.heard_at()), (Screen::Heard, None), "nothing in it");
    }
    let hear = |r: &mut Radio, from: &str| {
        r.app.packet(&frame(from, &[], b"!5130.12N/00007.51W>on the road"));
        r.run(20);
    };
    let on = |r: &Radio| r.app.heard_at().unwrap().as_bytes().to_vec();
    ["Q1AAA", "Q1BBB", "Q1CCC"].iter().for_each(|c| hear(&mut r, c));
    assert_eq!(on(&r), b"Q1AAA", "where it was, now the third");
    r.tap(Key::Down);
    assert_eq!(on(&r), b"Q1CCC", "round to the newest");
    r.tap(Key::Down);
    assert_eq!(on(&r), b"Q1BBB");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Station);
    for c in ["Q1DDD-9", "Q1BBB", "Q1AAA"] {
        hear(&mut r, c);
        assert_eq!((r.app.screen(), on(&r)), (Screen::Station, b"Q1BBB".to_vec()), "its page stays too");
    }
    r.tap(Key::Up);
    assert_eq!(on(&r), b"Q1AAA", "the next from its page");
    // a message to it
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    r.typed(&[(4, 2), (4, 3)]);
    r.tap(Key::Menu);
    r.run(1000);
    assert_eq!(info(&r.due().expect("sent")), ":Q1AAA    :hi{1");
    // more than it holds: the oldest goes, and the row's station with it once it is the one
    r.menu(&[0, 5, 1]);
    for i in 0..80 {
        hear(&mut r, &format!("Q3A{}{}", (b'A' + i / 10) as char, (b'A' + i % 10) as char));
        assert!(r.app.heard_at().is_some());
        assert!(r.app.heard() as usize >= (4 + 1 + i as usize).min(36), "{} of {i}", r.app.heard());
    }
    assert!((36..=48).contains(&r.app.heard()));
    let last = r.app.heard_record(r.app.heard() - 1).unwrap();
    assert_eq!(on(&r), last.as_bytes()[2..7], "the last there is");
    r.tap(Key::Exit);
    assert_ne!(r.app.screen(), Screen::Heard);
    // off: nothing is heard, and what was stays
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    let n = r.app.heard();
    hear(&mut r, "Q9ZZZ");
    assert_eq!(r.app.heard(), n);
}
