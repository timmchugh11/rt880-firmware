//! What a packet says of its station (rt880-app's report.rs) against Ferrite's own parser (uaprs) and heard list.
use ferrite_app_c::aprs::{mic_e_code, AprsCfg};
use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
use ferrite_app_c::aprs_live::uaprs::parse::{parse, Packet};
use ferrite_app_c::aprs_live::{AprsLive, FRAME_MAX};
use rt880_app::report::{read, Place, Text};

/// Ferrite's: the same fields as its heard list takes from a packet. The last: it has weather.
fn theirs(dest: &[u8], info: &[u8]) -> Option<(Option<Place>, Vec<u8>, bool)> {
    Some(match parse(dest, info).ok()? {
        Packet::Position { pos, comment, weather, mic_e, .. } => (Some(Place { mic_e: mic_e.map_or(0, |m| mic_e_code(m.bits, m.custom)), device: mic_e.and_then(|m| m.device).map_or(0, |d| d + 1), ..place(&pos) }), comment.bytes().take(40).collect(), weather.is_some() || pos.code == b'_'),
        Packet::Object { pos, comment, .. } | Packet::Item { pos, comment, .. } => (Some(place(&pos)), comment.bytes().take(40).collect(), pos.code == b'_'),
        Packet::Status { text, .. } => (None, text[..text.len().min(40)].to_vec(), false),
        _ => (None, vec![], false),
    })
}

fn place(p: &ferrite_app_c::aprs_live::uaprs::parse::Position) -> Place {
    Place {
        lat: p.lat,
        lon: p.lon,
        sym: ferrite_app_c::data::Sym::new(p.table, p.code),
        course: p.course.map(|c| (c, (p.speed.unwrap_or(0) as u32 * 1852 / 1000) as u16)),
        alt: p.altitude.map(|ft| (ft as i64 * 3048 / 10_000) as i32),
        mic_e: 0,
        device: 0,
    }
}

fn ours(dest: &[u8], info: &[u8]) -> (Option<Place>, Vec<u8>) {
    let mut t = Text::new();
    (read(dest, info, &mut t), t.as_bytes().to_vec())
}

/// Ours says what theirs does: a place to `near` millionths of a degree, the rest the same (an altitude to a metre or a
/// thousandth: theirs goes through feet).
fn same(dest: &[u8], info: &[u8], near: i32) {
    let what = format!("{}:{}", String::from_utf8_lossy(dest), String::from_utf8_lossy(info));
    let (o, text) = ours(dest, info);
    let Some((t, theirs, weather)) = theirs(dest, info) else {
        assert_eq!((o, text.as_slice()), (None, &b""[..]), "theirs reads nothing: {what}");
        return;
    };
    assert_eq!(o.is_some(), t.is_some(), "{what}: {o:?} {t:?}");
    if let (Some(o), Some(t)) = (o, t) {
        assert!((o.lat - t.lat).abs() <= near && (o.lon - t.lon).abs() <= near, "{what}: {o:?} {t:?}");
        assert_eq!((o.sym, o.course, o.mic_e, o.device), (t.sym, t.course, t.mic_e, t.device), "{what}");
        match (o.alt, t.alt) {
            (Some(a), Some(b)) => assert!((a - b).abs() <= 1 + b.abs() / 1000, "{what}: {a} {b}"),
            (a, b) => assert_eq!(a, b, "{what}"),
        }
    }
    if !weather {
        assert_eq!(String::from_utf8_lossy(&text), String::from_utf8_lossy(&theirs), "{what}");
    }
}

/// Ferrite's own sample packets, and more of what is on the air.
#[test]
fn as_ferrites_parser_reads_them() {
    let spec = include_str!("../../../ferrite/digimodes/uaprs/tests/spec_packets.txt");
    let mut n = 0;
    for l in spec.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (head, info) = l.split_once(':').unwrap();
        let dest = head.split_once('>').unwrap().1;
        // (its last few are broken on purpose, or a GPS's own sentences, which stay unread here)
        if info.starts_with('$') || ["Bad timestamp", "Killed item"].iter().any(|b| info.contains(b)) || info.starts_with(";OBJ*") {
            continue;
        }
        same(dest.split(',').next().unwrap().as_bytes(), info.as_bytes(), 2);
        n += 1;
    }
    assert!(n > 45, "{n}");
    for info in [
        &b"!5130.12N/00007.51W>123/045/A=000361 On the road"[..],
        b"!5130.12N/00007.51W>123/045 144.800MHz /A=000361 On the road",
        b"!5130.12N/00007.51W>000/000",
        b"!5130.12N/00007.51W>.../...Parked",
        b"!5130.12N/00007.51W[",
        b"!5130.12n/00007.51w[lower case",
        b"=5130.12NIPA0007.51W&not a position",
        b"!5130.12NL00007.51Wa   spaces   ",
        b"!5130.12N/00007.51W>/A=99999x no altitude",
        b"!5130.12N/00007.51W-PHG2360/W2 digi",
        b">no time, 2 words",
        b">",
        b"!",
        b"/",
        b";",
        b"@161532z",
        b"?APRS?",
        b"'",
        b"`",
    ] {
        same(b"APRS", info, 2);
        same(b"APRS", &[info, b"\r\n"].concat(), 2);
    }
    // the DAO's metres aren't added, and it isn't shown
    same(b"APRS", b"!5130.12N/00007.51W>123/045 hello!w8R!", 170);
}

/// Mic-E, from the first principles of the format: every kind of digit, sign and offset, and the radios' marks.
#[test]
fn mic_e_as_ferrites() {
    let mut n = 0;
    for dest in ["S32U6T", "T2SP0W", "SUQTYV", "332560", "P90P0Z", "TQ4R20", "U1PPSX"] {
        for lon in [[28u8, 28, 28], [40, 70, 90], [38, 88, 127], [120, 86, 33], [118, 33, 100], [108, 60, 30]] {
            for go in [[28u8, 28, 28], [38, 60, 100], [108, 97, 79], [127, 37, 28]] {
                for tail in [&b""[..], b"`\"4T}_1", b"`On my way_%", b"]\"4T}hello=", b">hello^", b"'hi there|3", b"no mark at all", b" \"3u}", b"`\"3u}144.800MHz_0"] {
                    let info = [&b"`"[..], &lon, &go, b">/", tail].concat();
                    let ours = ours(dest.as_bytes(), &info).0;
                    if theirs(dest.as_bytes(), &info).is_none() {
                        assert!(ours.is_none() || dest.contains('Z'), "{dest} {lon:?}");
                        continue;
                    }
                    // (a Z is a digit left out: theirs blurs the longitude as much)
                    same(dest.as_bytes(), &info, if dest.contains('Z') { 850 } else { 0 });
                    n += 1;
                }
            }
        }
    }
    assert!(n > 700, "{n}");
}

/// Anything at all as a packet: never a panic, and never a place where Ferrite's parser finds another.
#[test]
fn any_bytes() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) as usize % n
    };
    let starts: [&[u8]; 9] = [
        b"!5130.12N/00007.51W>123/045/A=000361 On the road!w8R!", b"=/5L!!<*e7>7P[ comment/A=001234", b"`(_fn\"Oj/\"4T}hello_%", b"@092345z4903.5 N/07201.7 W_220/004g005t077",
        b";LEADER   *092345z4903.50N/07201.75W>088/036", b")AID #2!4903.50N/07201.75WA", b">092345zNet", b"/A=", b"",
    ];
    let mut both = 0;
    for _ in 0..400_000 {
        let mut p = starts[rnd(9)].to_vec();
        for _ in 0..rnd(5) {
            let (at, b) = (rnd(p.len() + 1), [rnd(256) as u8, b"/!=`'}{|_ 0123456789ANSEWZ"[rnd(26)]][rnd(2)]);
            match rnd(3) {
                0 if at < p.len() => p[at] = b,
                1 if at < p.len() => drop(p.remove(at)),
                _ => p.insert(at, b),
            }
        }
        let dest: Vec<u8> = (0..rnd(8)).map(|_| b"0123456789ABJKLMPQSTUYZ"[rnd(23)]).collect();
        let (o, _) = ours(&dest, &p);
        if let (Some(o), Some((Some(t), _, _))) = (o, theirs(&dest, &p)) {
            // (a Mic-E report's blanks, and the DAO, are the few things ours leaves)
            if !matches!(p[0], b'`' | b'\'' | 28 | 29) {
                assert!((o.lat - t.lat).abs() <= 170 && (o.lon - t.lon).abs() <= 170, "{} {o:?} {t:?}", String::from_utf8_lossy(&p));
            }
            assert_eq!(o.sym, t.sym);
            both += 1;
        }
    }
    assert!(both > 100_000, "{both}");
}

/// The list itself beside Ferrite's: who, by whom, how often, in which order, with what; gateways' packets count for both.
#[test]
fn the_list_as_ferrites() {
    use rt880_app::{App, Live};
    let mut app = Box::new(App::new());
    app.set_value(rt880_app::model::Item::AprsMode, 1);
    let (them, cfg) = (AprsLive::new(), AprsCfg::DEFAULT);
    let mut now = 0u32;
    for (from, path, info) in [
        ("Q1AAA-9", &["Q2DIG*", "WIDE2-1"][..], &b"!5130.12N/00007.51W>123/045/A=000361On the road"[..]),
        ("Q1BBB", &[], b">Status only"),
        ("Q1CCC-7", &["WIDE1-1"], b"=4030.12N/03007.51W[Walking"),
        ("Q1AAA-9", &["Q2DIG*", "Q3DIG-2*"], b"!5131.12N/00007.51W>"),
        ("Q1CCC-7", &[], b":Q1AAA    :a message to someone{1"),
        ("Q4GATE-10", &[], b"}Q5FAR-1>APRS,TCPIP,Q4GATE-10*:!4903.50N/07201.75W-Far away"),
        ("Q1AAA-9", &[], b">now a status"),
        ("Q1DDD", &["Q2DIG*"], b"T#005,199,000,255,073,123,01101001"),
    ] {
        now += 7_000;
        let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
        let p: Vec<Address> = path.iter().map(|t| a(t)).collect();
        let mut o = [0u8; FRAME_MAX];
        let n = Frame::new(a(from), a("APRS"), &p, info).unwrap().write(&mut o).unwrap();
        for t in (now - 6_990..=now).step_by(10) {
            app.tick(t, &Live::new());
            while app.pop_cmd().is_some() {}
        }
        app.packet(&o[..n]);
        them.receive(&o[..n], now / 1000, b"Q0AAA", &cfg);
        assert_eq!(app.heard(), them.stations());
        for i in 0..them.stations() {
            let (o, t) = (app.heard_record(i).unwrap(), them.station(i).unwrap());
            let s = &ferrite_console_core::aprs::parse_heard(&[&[1], o.as_bytes()].concat()).expect("Console reads it").stations[0];
            assert_eq!((s.call.as_bytes(), s.path.as_bytes(), s.times, s.symbol), (t.call.as_bytes(), t.via.as_bytes(), t.times, t.sym.kind() as u8), "{from}");
            assert_eq!((s.course.zip(s.speed), s.alt_m, s.comment.as_bytes()), (t.course, t.alt_m, t.comment.as_bytes()), "{from}: {}", s.call);
            assert_eq!(s.lat.map(|l| (l * 1e7).round() as i32), t.pos.map(|p| p.lat));
            assert!(s.ago_s.abs_diff(t.ago_s) <= 1);
        }
    }
    assert_eq!(app.heard(), 6);
}
