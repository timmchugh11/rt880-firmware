//! What APRS keeps over a power-off (rt880-app's keep.rs): its settings, the contacts, the stations heard. The power cut at
//! every write, the wear on a busy day, somebody else's data left alone; and that no beacon goes which nobody switched on.
mod rig;
use ferrite_console_core::aprs::parse_heard;
use rig::{Chip, Rig};
use rt880_app::model::Item;
use rt880_app::{Ev, Key, Screen, APRS_SLOT};

const AREA: std::ops::Range<usize> = 0x0F_C000..0x0F_E000;

fn call(k: usize) -> String {
    let c = format!("Q{}{}{}", k / 260 % 10, (b'A' + (k / 10 % 26) as u8) as char, (b'A' + (k % 10) as u8) as char);
    if k % 16 == 0 { c } else { format!("{c}-{}", k % 16) }
}

/// How often our sectors were erased.
fn erases(r: &Rig) -> usize {
    r.chip.0.borrow().erased.iter().filter(|&&a| AREA.contains(&(a as usize))).count()
}

fn station(r: &mut Rig, k: usize) {
    r.hear(&call(k), "APRS", &["Q9DIG*"], format!("!0230.{:02}N/00130.{:02}E>station {k}", k % 100, k / 100 % 100).as_bytes());
}

/// The list as Console reads it: the callsign, how often, how long ago, the comment, the place.
fn list(r: &Rig) -> Vec<(String, u16, u32, String, String)> {
    let mut b = vec![r.app.heard() as u8];
    (0..r.app.heard()).for_each(|i| b.extend(r.app.heard_record(i).unwrap().as_bytes()));
    let h = parse_heard(&b).expect("Console reads it");
    h.stations.into_iter().map(|s| (s.call.clone(), s.times, s.ago_s, s.comment.clone(), format!("{:?} {:?}", s.lat, s.lon))).collect()
}

/// But for how long ago.
fn who(r: &Rig) -> Vec<(String, u16, String, String)> {
    list(r).into_iter().map(|s| (s.0, s.1, s.3, s.4)).collect()
}

#[test]
fn the_settings_are_kept() {
    let mut r = Rig::aprs("Q0AAA");
    let ssid = r.app.value(Item::Ssid);
    for (it, v) in [(Item::Symbol, 4), (Item::Ambiguity, 2), (Item::MicE, 3), (Item::Beacon, 6), (Item::AfterVoice, 1), (Item::Telemetry, 1), (Item::TextEvery, 2), (Item::AprsPath, 1), (Item::TxDelay, 7), (Item::Deviation, 2), (Item::Retries, 2), (Item::AutoReply, 1), (Item::ReplyDelay, 3)] {
        r.app.set_value(it, v);
        r.run(200);
        assert_eq!(r.app.value(it), v);
        let e = erases(&r);
        r.run(5_000);
        assert_eq!(erases(&r), e, "saved once");
        r = r.restart();
        assert_eq!(r.app.value(it), v, "{it:?}");
        assert_eq!(r.app.value(Item::Ssid), ssid, "the SSID is the settings' own");
    }
}

/// The stations: written two minutes after the first, and all there after a restart; how long ago is known with the time of
/// day, else they were heard before the restart.
#[test]
fn the_stations_are_kept() {
    let mut r = Rig::aprs("Q0AAA");
    (0..5).for_each(|k| station(&mut r, k));
    assert!(r.chip.0.borrow().b[AREA].iter().all(|&b| b == 0xFF), "not at once");
    r.app.set_clock(1_800_000_000);
    r.run(130_000);
    let was = who(&r);
    assert_eq!(was.len(), 5);
    let mut r = r.restart();
    assert_eq!(who(&r), was);
    assert!(list(&r).iter().all(|s| s.2 == u32::MAX), "no clock: not known");
    r.menu("051");
    r.says("before restart");
    r.app.set_clock(1_800_000_000 + 130 + 600);
    assert!(list(&r).iter().all(|s| (720..=732).contains(&s.2)), "{:?}", list(&r));
    r.says("12 min \u{b7} via Q9DIG");
    // one heard again comes back out of it, its count going on
    station(&mut r, 2);
    let now = list(&r);
    assert_eq!((now.len(), now[0].0.as_str(), now[0].1), (5, call(2).as_str(), 2));
    assert!(now[0].2 < 5);
    // cleared, it is so after the next restart too
    r.menu("051");
    r.hold(Key::Menu);
    let w = r.words();
    let row = w.split('|').collect::<Vec<_>>().windows(2).find(|p| p[1] == "Clear the heard list").expect("in the options")[0].to_string();
    r.keys(&row);
    r.says("Clear the heard list?");
    r.tap(Key::Menu);
    r.run(1_000);
    assert_eq!(r.app.heard(), 0);
    let r = r.restart();
    assert_eq!(r.app.heard(), 0);
}

/// More than the RAM holds: the newest 36 at the least, in order, none twice; a page open stays on its station; and after a
/// restart they are what was last saved.
#[test]
fn more_than_the_ram() {
    let mut r = Rig::aprs("Q0AAA");
    r.menu("051");
    let mut order: Vec<usize> = Vec::new();
    let mut s = 0x1234_5678u32;
    let mut at = None;
    for _ in 0..3_000 {
        (s ^= s << 13, s ^= s >> 17, s ^= s << 5);
        let k = s as usize % 60;
        station(&mut r, k);
        r.run(if s % 100 < 5 { 1_500_000 } else { 1_000 * (s % 90) });
        order.retain(|&o| o != k);
        order.insert(0, k);
        let l = list(&r);
        assert!(l.len() >= order.len().min(36) && l.len() <= 48, "{} of {}", l.len(), order.len());
        let mut names: Vec<_> = l.iter().map(|s| s.0.clone()).collect();
        assert_eq!(names[..12.min(order.len())], order.iter().take(12).map(|&k| call(k)).collect::<Vec<_>>()[..], "the newest in order");
        names.sort();
        names.dedup();
        assert_eq!(names.len(), l.len(), "none twice");
        // (the page stays on its station until that one has gone from the end)
        let on = String::from_utf8(r.app.heard_at().unwrap().as_bytes().to_vec()).unwrap();
        if at.as_ref().is_some_and(|a| names.contains(a)) {
            assert_eq!(Some(on.clone()), at);
        }
        if s % 7 == 0 {
            r.tap(Key::Down);
        }
        at = Some(String::from_utf8(r.app.heard_at().unwrap().as_bytes().to_vec()).unwrap());
    }
    r.run(1_900_000);
    let was = who(&r);
    let r = r.restart();
    assert_eq!(who(&r), was[..was.len().min(36)]);
}

/// The wear on the busiest channel, a day of packets one a second from 200 stations: no more than a hundred saves; and one on
/// the air or being received waits.
#[test]
fn the_wear() {
    let mut r = Rig::aprs("Q0AAA");
    let e = erases(&r);
    for t in 0..86_400usize / 4 {
        station(&mut r, t * 7 % 200);
        r.run(4_000);
    }
    let n = erases(&r) - e;
    assert!(n <= 88_600 / 900 + 9, "{n} in 24.6 hours");
    assert!(n >= 40, "{n}: as it can");
    // (not with something being received; the very first save needs no erase, so one has been made)
    let mut r = Rig::aprs("Q0AAA");
    r.app.set_value(Item::Symbol, 3);
    r.run(500);
    let mut r = r.restart();
    station(&mut r, 1);
    r.live.rx[0] = true;
    let e = erases(&r);
    r.run(300_000);
    assert_eq!(erases(&r), e);
    r.live.rx[0] = false;
    r.run(1_000);
    assert_eq!(erases(&r), e + 1);
}

/// The power cut at every write of a save, and of the one after it: what was there before or what is there now, all of it.
#[test]
fn the_power_cut_at_every_write() {
    let start = || {
        let mut r = Rig::aprs("Q0AAA");
        (0..20).for_each(|k| station(&mut r, k));
        r.run(130_000);
        r.app.set_value(Item::Symbol, 3);
        r.run(500);
        r.restart()
    };
    let r = start();
    let (old, new) = (who(&r), 5);
    assert_eq!(old.len(), 20);
    let mut seen = [0; 2];
    for n in 0..30 {
        let mut r = start();
        assert_eq!((who(&r), r.app.value(Item::Symbol)), (old.clone(), 3));
        station(&mut r, 100);
        let now = who(&r);
        r.chip.cut_after(n);
        r.app.set_value(Item::Symbol, new);
        r.run(500);
        let mut r = r.restart();
        let is = (who(&r), r.app.value(Item::Symbol));
        assert!(is == (old.clone(), 3) || is == (now.clone(), new), "cut after {n}: {is:?}");
        seen[(is.1 == new) as usize] += 1;
        // and it goes on from there
        r.app.set_value(Item::Symbol, 7);
        r.run(500);
        let r = r.restart();
        assert_eq!((who(&r), r.app.value(Item::Symbol)), (is.0, 7));
    }
    assert!(seen[0] > 10 && seen[1] > 3, "{seen:?}");
}

/// What the cable writes: a frame in, whatever comes back.
fn write(r: &mut Rig, w: u8, i: u8, rec: &[u8]) {
    use ferrite_core_c::link::{build, msg, MAX_WIRE};
    struct Wire(Vec<u8>);
    impl rt880_app::link::Port for Wire {
        fn write(&mut self, b: &[u8]) {
            self.0.extend_from_slice(b);
        }
    }
    let (mut l, mut f, mut out) = (rt880_app::link::Link::new(), [0u8; MAX_WIRE], Wire(vec![]));
    let n = build(msg::WRITE_MANY, 1, &[&[w, i, 0, rec.len() as u8][..], rec].concat(), &mut f).unwrap();
    [0].iter().chain(&f[..n]).for_each(|&b| l.feed(b));
    l.poll(&mut r.app, &mut out);
    assert!(!out.0.is_empty());
}

/// A full list of contacts and nine long quick messages of one's own: the stations have the room that is left, 29 at the least,
/// and the 36 again without the messages.
#[test]
fn the_room_beside_quick_messages() {
    use ferrite_core_c::link::what;
    let mut r = Rig::aprs("Q0AAA");
    for k in 0..24u8 {
        let mut c = [0u8; 23];
        c[..4].copy_from_slice(&[b'Q', b'7', b'A' + k, b'A']);
        write(&mut r, what::CONTACT, 0, &c);
    }
    (0..9).for_each(|k| write(&mut r, what::QUICK, k, &[&[1], &[b'a' + k; 67][..]].concat()));
    let many = |mut r: Rig, n: usize| {
        for k in 0..80 {
            station(&mut r, k);
            r.run(60_000);
        }
        r.run(1_900_000);
        let was = who(&r);
        let mut r = r.restart();
        assert_eq!(who(&r), was[..n]);
        r.menu("0528");
        r.menu("052");
        r.hold(Key::Menu);
        r.keys("3");
        r.says("24 saved");
        r
    };
    let mut r = many(r, 29);
    r.menu("052");
    r.hold(Key::Menu);
    r.keys("2");
    r.says("yours");
    r.says("aaaaaaaa");
    (0..9).for_each(|k| write(&mut r, what::QUICK, k, &[0]));
    many(r, 36);
}

/// Somebody else's data there (another firmware's, a stock radio's): left as it is, and the radio works without.
#[test]
fn not_over_anothers() {
    let chip = Chip::new();
    chip.0.borrow_mut().b[AREA].iter_mut().enumerate().for_each(|(k, b)| *b = (k * 31 >> 3) as u8);
    let was = chip.0.borrow().b[AREA].to_vec();
    let mut r = Rig::on(chip);
    r.app.set_value(Item::Region, 3);
    r.app.set_value(Item::AprsMode, 1);
    (0..30).for_each(|k| station(&mut r, k));
    r.app.set_value(Item::Symbol, 3);
    r.run(4_000_000);
    assert_eq!(r.chip.0.borrow().b[AREA], was[..]);
    assert_eq!((r.app.heard(), r.app.value(Item::Symbol)), (12, 3), "in RAM alone");
}

/// No beacon goes that nobody switched on: a callsign, APRS mode, a position and a whole day; nor without a callsign, a
/// region or a battery, whatever is on.
#[test]
fn no_beacon_by_itself() {
    let fixed = |r: &mut Rig| {
        let mut s = *r.app.settings();
        (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 450_000_000, 30_000_000);
        r.app.set_all(&s);
    };
    let sent = |r: &mut Rig, s: usize| {
        let mut n = 0;
        for _ in 0..s {
            r.run(1_000);
            if r.due().is_some() {
                n += 1;
                r.app.packet_sent(Ok(600));
            }
        }
        n
    };
    let mut r = Rig::aprs("Q0AAA");
    fixed(&mut r);
    assert_eq!(sent(&mut r, 86_400), 0);
    // on: at once, then every ten minutes; off again: none
    r.app.set_value(Item::Beacon, 5);
    assert_eq!(sent(&mut r, 3_601), 7);
    r.app.set_value(Item::Beacon, 0);
    assert_eq!(sent(&mut r, 7_200), 0);
    // manual: only when asked for
    r.app.set_value(Item::Beacon, 1);
    assert_eq!(sent(&mut r, 7_200), 0);
    // with the mode on and one thing missing: none
    for k in 0..4 {
        let mut r = Rig::aprs("Q0AAA");
        fixed(&mut r);
        r.app.set_value(Item::Beacon, 2);
        r.app.set_value(Item::AfterVoice, 1);
        let mut s = *r.app.settings();
        match k {
            0 => s.set_callsign(b""),
            1 => s.fixed_on = false,
            2 => r.live.battery_cutoff = true,
            _ => {}
        }
        r.app.set_all(&s);
        if k == 3 {
            r.app.set_value(Item::AprsMode, 0);
        }
        assert_eq!(sent(&mut r, 3_600), 0, "{k}");
    }
}

/// 0 5 6 4: Off as delivered; On, the battery's voltage as the radio reads it is after the comment.
#[test]
fn the_battery_in_a_beacon() {
    let mut r = Rig::aprs("Q0AAA");
    let mut s = *r.app.settings();
    (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 450_000_000, 30_000_000);
    r.app.set_all(&s);
    r.live.battery_mv = 7_780;
    let beacon = |r: &mut Rig| {
        r.menu("051");
        r.hold(Key::Menu);
        r.keys("4");
        let f = (0..20).find_map(|_| {
            r.run(1_000);
            r.due()
        });
        r.app.packet_sent(Ok(600));
        String::from_utf8_lossy(&f.expect("a beacon")[16..]).into_owned()
    };
    assert_eq!(r.app.get(Item::Telemetry), 0);
    let b = beacon(&mut r);
    assert!(!b.contains('V'), "{b}");
    r.menu("056");
    r.says("Telemetry|Off");
    r.keys("4");
    r.tap(Key::Up);
    r.tap(Key::Menu);
    r.says("Telemetry|On");
    let b = beacon(&mut r);
    assert!(b.ends_with("7.8V"), "{b}");
}

/// A beacon, timed or asked for, goes only while slot C is as APRS mode holds it: tuned over the cable, it waits until the mode
/// has the slot back, and never goes out where it was tuned to; nor once the mode is off, before the slot is put back.
#[test]
fn a_beacon_only_on_aprs_frequency() {
    let on = |beacon: u8| {
        let mut r = Rig::aprs("Q0AAA");
        let mut s = *r.app.settings();
        (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 450_000_000, 30_000_000);
        r.app.set_all(&s);
        r.app.set_value(Item::Beacon, beacon);
        if beacon == 1 {
            r.menu("051");
            r.hold(Key::Menu);
            r.keys("4");
        }
        r.run(12_000); // (until it is known that there is no GPS receiver to wait for)
        r
    };
    for beacon in [1, 5] {
        let mut r = on(beacon);
        let f = r.app.slot(APRS_SLOT).f;
        r.app.set_freq(APRS_SLOT, 14_550_000);
        assert_eq!((r.app.slot(APRS_SLOT).f, r.due()), (14_550_000, None), "{beacon}");
        r.run(100);
        assert_eq!(r.app.slot(APRS_SLOT).f, f);
        assert!(r.due().is_some(), "{beacon}");
        let mut r = on(beacon);
        r.app.set_value(Item::AprsMode, 0);
        assert_eq!(r.due(), None, "{beacon}");
        r.app.set_value(Item::AprsMode, 1);
        assert!(r.due().is_some(), "{beacon}: nothing had changed yet");
        // Pager mode on: nothing before the next pass, nor on the pagers' frequency after it; and off again, back on APRS's first
        r.app.set_value(Item::Pocsag, 1);
        assert_eq!((r.app.slot(APRS_SLOT).f, r.due()), (f, None), "{beacon}");
        for _ in 0..70 {
            r.run(1_000);
            assert_eq!((r.app.slot(APRS_SLOT).f, r.due()), (43_998_750, None), "{beacon}");
        }
        r.app.set_value(Item::Pocsag, 0);
        assert_eq!((r.app.value(Item::AprsMode), r.app.slot(APRS_SLOT).f, r.due()), (1, 43_998_750, None), "{beacon}: APRS mode is back, slot C not yet");
        r.run(100);
        assert_eq!(r.app.slot(APRS_SLOT).f, f);
    }
}

/// The region passed on the way to another in its list takes the APRS slot with it: nothing is sent there; and no beacon goes with a
/// position half typed.
#[test]
fn nothing_from_a_value_not_chosen() {
    let mut r = Rig::aprs("Q0AAA");
    r.menu("094");
    assert_eq!(r.app.screen(), Screen::Edit(Item::Region));
    let mut seen = vec![];
    for _ in 0..12 {
        r.tap(Key::Up);
        r.run(500);
        r.hear("Q1BBB", "APRS", &[], b":Q0AAA-7  :hello{1");
        seen.push(r.app.slot(APRS_SLOT).f);
        assert_eq!(r.due(), None, "{}", r.app.slot(APRS_SLOT).f);
    }
    seen.sort();
    seen.dedup();
    assert!(seen.len() > 3, "{seen:?}");
    r.tap(Key::Exit);
    r.run(500);
    assert_eq!((r.app.get(Item::Region), r.app.slot(APRS_SLOT).f), (3, 14_480_000));
    assert!(r.due().is_some(), "it waited");
    r.app.packet_sent(Ok(600));
    // the latitude alone, with the longitude to come
    r.app.set_value(Item::Beacon, 5);
    r.run(3_000);
    assert_eq!(r.due(), None, "no position");
    r.menu("069");
    assert_eq!(r.app.screen(), Screen::PosEntry);
    r.keys("4500000");
    r.tap(Key::Down);
    r.keys("00300");
    for _ in 0..70 {
        // (a key now and then: the page would close by itself)
        r.keys("0");
        r.tap(Key::Exit);
        for _ in 0..10 {
            r.run(1_000);
            assert_eq!((r.app.screen(), r.due()), (Screen::PosEntry, None));
        }
    }
    r.keys("000");
    r.tap(Key::Menu);
    r.run(1_000);
    let f = r.due().expect("the beacon");
    assert!(String::from_utf8_lossy(&f).contains("4500.00N/00300.00E"), "{}", String::from_utf8_lossy(&f));
}

/// What the user changed is kept at once, with something being received too (a repeater, the monitor held open) and before a
/// restart asked for: beacons switched off don't come back with the next start.
#[test]
fn switched_off_stays_off() {
    let start = || {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::Beacon, 5);
        r.app.set_value(Item::AutoReply, 1);
        r.run(1_000);
        let mut r = r.restart();
        r.run(1_000);
        assert_eq!((r.app.get(Item::Beacon), r.app.get(Item::AutoReply)), (5, 1));
        r
    };
    for now in [false, true] {
        let mut r = start();
        r.live.rx = [true, false, false];
        r.run(1_000);
        r.app.set_value(Item::Beacon, 0);
        r.app.set_value(Item::AutoReply, 0);
        if now { r.app.save_now() } else { r.run(1_000) }
        let r = r.restart();
        assert_eq!((r.app.get(Item::Beacon), r.app.get(Item::AutoReply)), (0, 0), "{now}");
    }
}

/// The auto reply falls due in an over, or in HF mode: it goes after it, and nothing is written to the flash on the air. APRS mode
/// off and on again: no reply to what came before.
#[test]
fn the_auto_reply_waits() {
    let start = || {
        let mut r = Rig::aprs("Q0AAA");
        r.app.set_value(Item::AutoReply, 1);
        r.app.set_value(Item::ReplyDelay, 0);
        r.menu("05994");
        r.text("BACK");
        r.tap(Key::Menu);
        r.menu("");
        r.tap(Key::Exit);
        assert_eq!(r.app.screen(), Screen::Home);
        r.run(3_000);
        r.hear("Q1BBB", "APRS", &[], b":Q0AAA-7  :hello{1");
        assert!(r.due().is_some(), "the ack");
        r.app.packet_sent(Ok(600));
        assert_eq!(r.due(), None);
        r
    };
    let reply = |r: &mut Rig| (0..100).find_map(|_| {
        r.run(1_000);
        r.due().map(|f| String::from_utf8_lossy(&f[16..]).into_owned())
    });
    let told = |s: Option<String>| s.is_some_and(|s| s.contains(":Q1BBB    :BACK{"));
    assert!(told(reply(&mut start())));
    let mut r = start();
    r.app.key(Ev::Down(Key::Ptt));
    r.run(100);
    assert_eq!(r.app.screen(), Screen::Tx);
    r.live.tx_state = 1;
    let (ops, held) = (r.chip.0.borrow().ops, r.app.held_messages());
    for _ in 0..50 {
        r.run(1_000);
        assert_eq!((r.app.screen(), r.chip.0.borrow().ops), (Screen::Tx, ops), "written on the air");
    }
    r.app.key(Ev::Up(Key::Ptt));
    r.live.tx_state = 0;
    r.run(100);
    assert_eq!(r.app.held_messages(), held);
    assert!(told(reply(&mut r)), "after the over");
    assert_eq!(r.app.held_messages(), held + 1);
    let mut r = start();
    r.menu("033");
    assert_eq!(r.app.screen(), Screen::Hf);
    assert_eq!(reply(&mut r), None);
    // (the first for the light)
    r.tap(Key::Exit);
    r.hold(Key::Exit);
    r.run(100);
    assert_eq!(r.app.screen(), Screen::Home);
    assert!(told(reply(&mut r)), "after HF mode");
    let mut r = start();
    r.app.set_value(Item::AprsMode, 0);
    r.run(500);
    r.app.set_value(Item::AprsMode, 1);
    assert_eq!(reply(&mut r), None);
}
