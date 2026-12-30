//! The GPS receiver of the RT-880G (rt880_app's gps.rs, gpsread.rs, gpsui.rs, wps.rs, place.rs) with canned NMEA: Ferrite's own
//! test sentences, and made-up ones. Against Ferrite's reader, its link's rules for waypoints and records, and its
//! SmartBeaconing. No RT-880G has run any of this: what only one can show is in docs/GPS.md. The positions are Ferrite's own test
//! position and places made up around it.
use ferrite_app_c::aprs_live::uaprs::beacon::{Beaconer, SmartBeacon};
use ferrite_app_c::data::Pos;
use ferrite_app_c::persist::{Persist, Source};
use ferrite_app_c::settings::{Settings, GPS_OFF, GPS_ON};
use ferrite_console_core::answers::TextChunk;
use ferrite_console_core::lists::{waypoint_from_record, waypoint_record, waypoint_writes, Waypoint};
use ferrite_console_core::radioside::RadioSide;
use ferrite_console_core::ui;
use ferrite_core_c::gps::Nmea;
use ferrite_core_c::link::{build, msg, parse, state as sm, what, Status, ADD, MAX_WIRE, WAYPOINT_LEN};
use ferrite_core_c::msg::GpsState;
use rt880_app::gps::{Found, Line, BAUDS};
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::place::From;
use rt880_app::store::{Done, Flash, FAULT, SECTOR};
use rt880_app::{App, Cmd, Ev, Key, Live, Screen};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The waypoints' sector, and all the app may write.
const WPS: u32 = 0x0D_5000;
fn ours(a: u32) -> bool {
    (0x0D_2000..WPS + SECTOR).contains(&a) || (0x0D_8000..0x0F_4000).contains(&a) || (0x0F_C000..0x0F_E000).contains(&a)
}

// ---- The radio ----

#[derive(Default)]
struct Chip {
    sectors: BTreeMap<u32, Vec<u8>>,
    ops: u32,
    cut: Option<u32>,
    wp_ops: u32,
}

#[derive(Clone, Default)]
struct Spi(Rc<RefCell<Chip>>);

impl Spi {
    fn write(&self, a: u32, f: impl FnOnce(&mut [u8])) -> Done {
        let mut c = self.0.borrow_mut();
        assert!(ours(a), "{a:#x}");
        c.ops += 1;
        c.wp_ops += (WPS..WPS + SECTOR).contains(&a) as u32;
        if c.cut.is_some_and(|n| c.ops > n) {
            return Err(FAULT);
        }
        f(c.sectors.entry(a & !(SECTOR - 1)).or_insert_with(|| vec![0xFF; SECTOR as usize]));
        Ok(())
    }

    /// Power lost n writes from now.
    fn cut_in(&self, n: Option<u32>) {
        let mut c = self.0.borrow_mut();
        c.cut = n.map(|n| c.ops + n);
    }

    fn copy(&self) -> Spi {
        Spi(Rc::new(RefCell::new(Chip { sectors: self.0.borrow().sectors.clone(), ..Chip::default() })))
    }
}

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        let c = self.0.borrow();
        for (k, d) in b.iter_mut().enumerate() {
            let x = a + k as u32;
            *d = c.sectors.get(&(x & !(SECTOR - 1))).map_or(0xFF, |s| s[(x % SECTOR) as usize]);
        }
    }

    fn erase(&mut self, a: u32) -> Done {
        assert_eq!(a % SECTOR, 0);
        self.write(a, |s| s.fill(0xFF))
    }

    /// (with the power gone in the middle of it, half of it is there)
    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert_eq!(a / 256, (a + d.len() as u32 - 1) / 256, "a program across a page");
        let last = { let c = self.0.borrow(); c.cut == Some(c.ops) };
        if last {
            let mut c = self.0.borrow_mut();
            let s = c.sectors.entry(a & !(SECTOR - 1)).or_insert_with(|| vec![0xFF; SECTOR as usize]);
            d[..d.len() / 2].iter().enumerate().for_each(|(k, x)| s[(a % SECTOR) as usize + k] &= x);
        }
        self.write(a, |s| d.iter().enumerate().for_each(|(k, x)| s[(a % SECTOR) as usize + k] &= x))
    }
}

struct Out(Vec<u8>);

impl Port for Out {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn frame(ty: u8, p: &[u8]) -> Vec<u8> {
    let mut w = [0u8; MAX_WIRE];
    let n = build(ty, 1, p, &mut w).unwrap();
    w[..n].to_vec()
}

fn answer(mut out: Vec<u8>) -> (u8, Vec<u8>) {
    let k = out.iter().position(|&b| b == 0).expect("an answer");
    assert_eq!(k + 1, out.len(), "one answer");
    let f = parse(&mut out[..k]).unwrap();
    (f.payload[0], f.payload[1..].to_vec())
}

/// What is on J507: nothing, a receiver at a rate, or noise.
#[derive(Clone, Copy, PartialEq)]
enum Wire {
    Empty,
    At(u32),
    Noise,
}

struct Radio {
    app: App,
    link: Link,
    spi: Spi,
    now: u32,
    live: Live,
    cmds: Vec<Cmd>,
    wire: Wire,
    /// What it says each second.
    says: Vec<u8>,
    line: Line,
    /// How long the port has been on, ms.
    on: u32,
    seed: u32,
}

impl Radio {
    fn on(spi: Spi, wire: Wire, set: impl FnOnce(&mut Settings)) -> Radio {
        let mut app = App::new();
        app.mount(Box::leak(Box::new(spi.clone())));
        let mut s = rt880_app::model::FRESH;
        set(&mut s);
        app.set_all(&s);
        Radio { app, link: Link::new(), spi, now: 0, live: Live::new(), cmds: vec![], wire, says: second(FIX), line: Line::default(), on: 0, seed: 7 }
    }

    fn new(wire: Wire) -> Radio {
        Radio::on(Spi::default(), wire, |_| {})
    }

    /// With a receiver, always on, its first fix in.
    fn fixed() -> Radio {
        Radio::fixed_on(Spi::default())
    }

    fn fixed_on(spi: Spi) -> Radio {
        let mut r = Radio::on(spi, Wire::At(9600), |s| s.gps = GPS_ON);
        r.run(2_000);
        assert!(r.app.fix().is_some());
        r
    }

    /// The port hears these bytes in pieces as the radio's side hands them over; at another rate it hears framing errors and a
    /// few wrong bytes.
    fn hear(&mut self, b: &[u8]) {
        let Some((baud, _)) = self.app.gps_line() else { return };
        let right = match self.wire {
            Wire::Empty => return,
            Wire::At(r) => r == baud,
            Wire::Noise => false,
        };
        for piece in b.chunks(137) {
            if right {
                self.line.bytes += piece.len() as u32;
                self.app.gps_rx(piece, self.line);
                continue;
            }
            let mut junk = vec![];
            for &c in piece {
                self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                if self.seed >> 16 & 3 == 0 {
                    self.line.framing = self.line.framing.saturating_add(1);
                } else {
                    junk.push(c ^ (self.seed >> 20) as u8);
                }
            }
            self.line.bytes += piece.len() as u32;
            self.app.gps_rx(&junk, self.line);
        }
    }

    fn tick(&mut self, ms: u32) {
        self.now += ms;
        if self.now / 1000 != (self.now - ms) / 1000 {
            let b = self.says.clone();
            self.hear(&b);
        }
        self.app.tick(self.now, &self.live);
        self.on += if self.app.gps_line().is_some() { ms } else { 0 };
        self.cmds.extend(std::iter::from_fn(|| self.app.pop_cmd()));
    }

    fn run(&mut self, ms: u32) {
        (0..ms / 20).for_each(|_| self.tick(20));
    }

    fn say(&mut self, lines: &[&str]) {
        self.says = second(lines);
    }

    fn tap(&mut self, k: Key) {
        self.app.key(Ev::Down(k));
        self.app.key(Ev::Short(k));
        self.app.key(Ev::Up(k));
        self.tick(20);
    }

    fn hold(&mut self, k: Key) {
        self.app.key(Ev::Down(k));
        self.app.key(Ev::Long(k));
        self.app.key(Ev::Up(k));
        self.tick(20);
    }

    /// MENU and these digits, from home.
    fn menu(&mut self, digits: &[u8]) {
        // (the key that wakes a dark screen does nothing else)
        self.tap(Key::Exit);
        if self.app.screen() != Screen::Home {
            self.hold(Key::Exit);
        }
        assert_eq!(self.app.screen(), Screen::Home);
        self.jump(digits);
    }

    fn jump(&mut self, digits: &[u8]) {
        self.tap(Key::Menu);
        digits.iter().for_each(|&d| self.tap(Key::Digit(d)));
    }

    fn ask(&mut self, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        let mut out = Out(vec![]);
        for b in [vec![0], frame(ty, p)].concat() {
            while !self.link.ready() {
                self.link.poll(&mut self.app, &mut out);
            }
            self.link.feed(b);
        }
        for _ in 0..8 {
            self.link.poll(&mut self.app, &mut out);
        }
        answer(out.0)
    }

    /// The screen as Console's Live View has it (as drawn), its words.
    fn words(&mut self) -> String {
        let mut out = Out(vec![]);
        for b in [vec![0], frame(msg::STREAM, &[msg::UI, 3])].concat() {
            self.link.feed(b);
        }
        let mut quiet = 0;
        while quiet < 4 {
            let n = out.0.len();
            self.link.poll(&mut self.app, &mut out);
            quiet = if out.0.len() == n { quiet + 1 } else { 0 };
        }
        let text: String = out.0.split_inclusive(|&b| b == 0).map(|f| TextChunk::parse(&answer(f.to_vec()).1).unwrap().text).collect();
        format!("{:?}", ui::parse(&text))
    }

    /// The waypoints as Console reads them.
    fn waypoints(&mut self) -> Vec<Waypoint> {
        waypoints(&mut |ty, p| self.ask(ty, p)).expect("a receiver")
    }

    fn names(&mut self) -> Vec<String> {
        self.waypoints().into_iter().map(|w| w.name).collect()
    }

    fn put(&mut self, idx: u16, rec: &[u8]) -> (u8, Vec<u8>) {
        self.ask(msg::WRITE_MANY, &[&[what::WAYPOINT][..], &idx.to_le_bytes(), &[rec.len() as u8], rec].concat())
    }
}

/// READ_MANY from the first to the last, None when the radio says it has no such records.
fn waypoints(ask: &mut dyn FnMut(u8, &[u8]) -> (u8, Vec<u8>)) -> Option<Vec<Waypoint>> {
    let (mut out, mut at) = (vec![], 0u16);
    loop {
        let (s, rest) = ask(msg::READ_MANY, &[&[what::WAYPOINT][..], &at.to_le_bytes(), &999u16.to_le_bytes()].concat());
        if s != 0 {
            assert_eq!(s, Status::BadArg as u8);
            return None;
        }
        let (next, mut r) = (u16::from_le_bytes([rest[0], rest[1]]), &rest[2..]);
        while !r.is_empty() {
            assert_eq!((u16::from_le_bytes([r[0], r[1]]) as usize, r[2] as usize), (out.len(), WAYPOINT_LEN));
            out.push(waypoint_from_record(&r[3..3 + WAYPOINT_LEN]).unwrap());
            r = &r[3 + WAYPOINT_LEN..];
        }
        if next == at {
            return Some(out);
        }
        at = next;
    }
}

// ---- What a receiver says ----

/// The ATGM336H's second of ferrite_core::gps's tests: 7 Oct 2026, 14:32:10 UTC, 12.6 kn on 87.3 degrees, nine of fifteen satellites.
const FIX: &[&str] = &[
    "GNGGA,143210.000,4525.2950,N,07541.8600,W,1,09,0.9,71.2,M,-34.0,M,,",
    "GNGLL,4525.2950,N,07541.8600,W,143210.000,A,A",
    "GNGSA,A,3,02,05,12,25,29,,,,,,,,1.6,0.9,1.3,1",
    "GNGSA,A,3,06,09,16,22,,,,,,,,,1.6,0.9,1.3,4",
    "GPGSV,3,1,09,02,45,080,42,05,30,150,40,06,10,300,22,12,70,020,45,0",
    "GPGSV,3,2,09,15,05,210,0,19,15,260,18,24,08,330,20,25,55,110,44,0",
    "GPGSV,3,3,09,29,35,060,41,0",
    "BDGSV,2,1,06,06,62,120,38,09,40,200,36,16,25,250,33,22,50,170,37,0",
    "BDGSV,2,2,06,30,12,030,15,35,03,090,0,0",
    "GNRMC,143210.000,A,4525.2950,N,07541.8600,W,12.6,87.3,071026,,,A,V",
    "GNVTG,87.3,T,,M,12.6,N,23.3,K,A",
    "GNZDA,143210.000,07,10,2026,00,00",
    "GPTXT,01,01,01,ANTENNA OK",
];
const T0: u32 = 1_791_383_530;
const HERE: Pos = Pos { lat: 454_215_833, lon: -756_976_667 };
/// The same receiver before its first fix.
const SEARCHING: &[&str] = &[
    "GNGGA,143000.000,,,,,0,00,25.5,,,,,,",
    "GNGSA,A,1,,,,,,,,,,,,,25.5,25.5,25.5,1",
    "GPGSV,1,1,03,02,45,080,22,12,70,020,25,25,55,110,0,0",
    "GNRMC,143000.000,V,,,,,,,071026,,,N,V",
];

fn sentence(body: &str) -> Vec<u8> {
    let sum = body.bytes().fold(0u8, |a, b| a ^ b);
    [&b"$"[..], body.as_bytes(), format!("*{sum:02X}\r\n").as_bytes()].concat()
}

fn second(lines: &[&str]) -> Vec<u8> {
    lines.iter().flat_map(|l| sentence(l)).collect()
}

/// GGA and RMC alone (what nicFW reads), at a place, a speed (0.1 kn) and a course (0.1 degree).
fn at(p: Pos, kn10: u32, course10: u32, hms: u32) -> Vec<u8> {
    let f = |v: i32, w: usize| {
        let (d, m) = (v.unsigned_abs() / 10_000_000, (v.unsigned_abs() % 10_000_000) as u64 * 60);
        format!("{d:0w$}{:02}.{:05}", m / 10_000_000, m % 10_000_000 / 100)
    };
    let pos = format!("{},{},{},{}", f(p.lat, 2), if p.lat < 0 { "S" } else { "N" }, f(p.lon, 3), if p.lon < 0 { "W" } else { "E" });
    [
        sentence(&format!("GNGGA,{hms:06}.000,{pos},1,08,1.1,50.0,M,0.0,M,,")),
        sentence(&format!("GNRMC,{hms:06}.000,A,{pos},{}.{},{}.{},071026,,,A", kn10 / 10, kn10 % 10, course10 / 10, course10 % 10)),
    ]
    .concat()
}

/// Metres north of the test position.
fn north(m: i32) -> Pos {
    Pos { lat: HERE.lat + (m as i64 * 10_000_000 / 111_195) as i32, lon: HERE.lon }
}

fn wp(name: &str, p: Pos, source: &str) -> Waypoint {
    Waypoint { name: name.into(), lat: p.lat, lon: p.lon, source: source.into() }
}

// ---- Is there a receiver? ----

#[test]
fn a_receiver_is_found_and_read() {
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| s.gps = GPS_ON);
    r.run(300);
    assert_eq!(r.app.gps_line(), Some((9600, true)), "listened for from the start, its power line high");
    assert_eq!((r.app.gps_state().0 as u8, r.app.gps().found, r.app.place()), (GpsState::Off as u8, Found::Looking, None), "nothing said of it yet");
    r.run(1_500);
    // as Ferrite's own reader has the same bytes
    let mut n = Nmea::new();
    r.says.iter().for_each(|&b| _ = n.feed(b));
    let want = n.fix(0);
    let f = *r.app.fix().expect("a fix");
    assert_eq!((f.lat, f.lon, f.alt_dm, f.speed_kn10, f.course10, f.hdop10, f.used, f.fix, f.unix), (want.lat, want.lon, want.alt_dm, want.speed_kn10, want.course10, want.hdop10, want.used, want.fix, want.unix));
    assert_eq!((HERE.lat, HERE.lon, 3, T0), (f.lat, f.lon, f.fix, f.unix));
    assert_eq!((r.app.gps_state().0 as u8, r.app.gps_state().1), (GpsState::Fix as u8, 9));
    assert_eq!(r.app.place().map(|p| (p.0.lat, p.0.lon, p.1)), Some((HERE.lat, HERE.lon, From::Gps(0))));
    let g = r.app.gps();
    assert_eq!((g.found, g.seen, g.nmea.sentences, g.nmea.checksum_errors, g.nmea.overlong, g.nmea.sky().n, g.dropped), (Found::There, true, 13, 0, 0, 15, 0));
}

/// The rows of a radio without one, as Ferrite has them: grey, their reason, no value, nothing opened.
const ROWS: [(&[u8], &str); 5] = [(&[0, 6, 1], "GPS"), (&[0, 6, 2], "Position"), (&[0, 6, 7], "Waypoints"), (&[0, 6, 8], "GPS off during"), (&[0, 7, 5, 4], "Arrival tone")];

/// A standard RT-880: ten seconds of listening after the start, then the port is off for good, and nothing shows it was ever there.
#[test]
fn a_radio_without_one() {
    let mut r = Radio::new(Wire::Empty);
    r.run(9_900);
    assert!(r.app.gps_line().is_some());
    assert_eq!((r.app.gps_state().0 as u8, r.app.gps().seen), (0, false));
    r.run(3_600_000);
    assert!(r.on < 10_600, "{} ms on in an hour", r.on);
    assert_eq!((r.app.gps_line(), r.app.gps().found), (None, Found::Nothing));
    for (path, name) in ROWS {
        r.menu(path);
        assert!(!matches!(r.app.screen(), Screen::Edit(_) | Screen::GpsPos | Screen::Waypoints), "{path:?} opens nothing");
        let w = r.words();
        assert!(w.contains(name) && w.contains("no GPS here") && !w.contains("Auto"), "{name}: {w}");
    }
    r.menu(&[0]);
    (0..5).for_each(|_| r.tap(Key::Down));
    let w = r.words();
    assert!(w.contains("No GPS here.") && !w.contains("receiver"), "{w}");
    // the clock's choices without the receiver's
    r.menu(&[0, 6, 6]);
    let w = r.words();
    assert!(w.contains("24 h") && !w.contains("h GPS"), "{w}");
    for v in [1, 0, 1] {
        r.tap(Key::Up);
        assert_eq!(r.app.get(Item::Clock), v);
    }
    // nor over the cable: no records, no state, no fix
    assert_eq!(waypoints(&mut |ty, p| r.ask(ty, p)), None);
    assert_ne!(r.put(ADD, &waypoint_record(Some(&wp("Here", HERE, "link")))).0, 0);
    let s = r.ask(msg::STATE, &[]).1;
    assert_eq!((s[6], s[7], &s[8..12], &s[12..16]), (0, 0, &sm::NO_POS.to_le_bytes()[..], &sm::NO_POS.to_le_bytes()[..]));
    assert!(!r.words().contains(" gps="), "the status line as it was: Console goes by it");
    assert_eq!(r.spi.0.borrow().wp_ops, 0, "and nothing written");
}

#[test]
fn off_is_off_from_the_start() {
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| s.gps = GPS_OFF);
    r.run(60_000);
    assert_eq!(r.on, 0);
    // 0 6 1 is there to bring it back
    r.menu(&[0, 6, 1]);
    assert_eq!(r.app.screen(), Screen::Edit(Item::Gps));
    r.tap(Key::Down);
    r.tap(Key::Menu);
    assert_eq!(r.app.get(Item::Gps), 2);
    r.run(2_000);
    assert!(r.app.gps().seen && r.app.fix().is_some());
    r.menu(&[0, 6, 1]);
    r.tap(Key::Up);
    r.tap(Key::Menu);
    r.run(300);
    assert_eq!((r.app.gps_line(), r.app.fix().is_none(), r.app.gps_state().0 as u8), (None, true, 0), "Off: no fix is kept");
    assert!(r.app.gps().seen, "but the rows stay");
}

/// PWR-24.4: Low Power Mode has the receiver off, whatever 0 6 1 says and whatever is open, as Ferrite's (`gps_cfg`: "On: off in the
/// mode too"); it is on again, by itself, as the mode ends, and no setting has changed.
#[test]
fn low_power_mode_has_it_off() {
    // for how many of the next five seconds it is on (ms)
    let on = |r: &mut Radio| {
        let was = r.on;
        r.run(5_000);
        r.on - was
    };
    for gps in [GPS_ON, 2] {
        let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| (s.gps, s.clock_gps) = (gps, true));
        r.run(20_000);
        assert!(r.app.gps().seen);
        if gps == GPS_ON {
            assert!(r.app.fix().is_some());
            assert_eq!(on(&mut r), 5_000);
        }
        let was = *r.app.settings();
        r.app.set_value(Item::Lpm, 1);
        r.run(1_000);
        assert!(r.app.low_power());
        assert_eq!((on(&mut r), r.app.gps_line(), r.app.gps_state().0 as u8), (0, None, GpsState::Off as u8), "0 6 1 at {gps}");
        // its pages don't turn it on
        r.menu(&[0, 6, 2]);
        assert_eq!(on(&mut r), 0, "0 6 1 at {gps}, {:?}", r.app.screen());
        r.app.set_value(Item::Lpm, 0);
        r.run(1_000);
        assert_eq!(*r.app.settings(), was);
        assert_eq!(on(&mut r), 5_000, "0 6 1 at {gps}: the page needs it");
        r.run(20_000);
        assert!(r.app.fix().is_some(), "and there it is again");
    }
    // the search of the first seconds is over in ten: with the mode on from the start a receiver is still found, then switched off
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| (s.gps, s.lpm) = (GPS_ON, 1));
    r.run(15_000);
    assert!(r.app.low_power() && r.app.gps().seen);
    assert_eq!(on(&mut r), 0);
}

/// 0 6 1 looked at, past Off: the receiver stays on and the fix with it. Off is at MENU.
#[test]
fn the_fix_stays_when_the_setting_is_looked_at() {
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| s.gps = GPS_ON);
    r.run(20_000);
    assert!(r.app.fix().is_some());
    r.menu(&[0, 6, 1]);
    for _ in 0..4 {
        r.tap(Key::Up);
        r.run(1_000);
        assert!(r.app.fix().is_some() && r.on != 0, "at {}", r.app.get(Item::Gps));
    }
    r.tap(Key::Exit);
    r.run(1_000);
    assert!(r.app.fix().is_some());
}

/// A receiver at another rate is found by trying them; one that changes its rate while running, too.
#[test]
fn the_rate_is_found() {
    for (k, &b) in BAUDS.iter().enumerate() {
        let mut r = Radio::on(Spi::default(), Wire::At(b), |s| s.gps = GPS_ON);
        r.run(2_800 * k as u32 + 3_500);
        assert_eq!((r.app.gps().seen, r.app.gps().baud()), (true, b), "{b}");
        assert!(r.app.fix().is_some());
    }
    let mut r = Radio::fixed();
    r.wire = Wire::At(38400);
    r.run(20_000);
    assert_eq!(r.app.gps().baud(), 38400);
    assert!(r.app.fix().is_some());
}

/// Noise on the line: every rate tried once, then the port is off, for good on a radio that never had a receiver.
#[test]
fn noise_is_given_up() {
    let mut r = Radio::new(Wire::Noise);
    r.run(60_000);
    assert_eq!((r.app.gps_line(), r.app.gps().found, r.app.gps().seen), (None, Found::Noise, false));
    assert!(r.on < 2_800 * BAUDS.len() as u32, "{} ms", r.on);
    r.run(600_000);
    assert!(r.on < 2_800 * BAUDS.len() as u32, "not tried again");
    // its page says so, and listens again while it is open: whoever opens it wants to know
    r.menu(&[0, 6]);
    r.hold(Key::Menu);
    assert_eq!(r.app.screen(), Screen::GpsRx);
    r.run(3_000);
    let w = r.words();
    assert!(w.contains("no sentence") || w.contains("noise"), "{w}");
    assert!(r.app.gps_line().is_some());
    r.hold(Key::Exit);
    r.run(20_000);
    assert_eq!(r.app.gps_line(), None);
    // a receiver that is known is tried again each minute
    let mut r = Radio::fixed();
    r.wire = Wire::Noise;
    r.run(200_000);
    let on = r.on;
    r.wire = Wire::At(9600);
    r.run(90_000);
    assert!(r.on > on && r.app.fix().is_some(), "back once its line is good");
}

/// The receiver unplugged: the fix grows old, is no fix after three minutes, and a fixed position takes its place.
#[test]
fn a_fix_grows_old_and_goes() {
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| (s.gps, s.fixed_on, s.fixed) = (GPS_ON, true, Pos { lat: 10_000_000, lon: 20_000_000 }));
    r.tick(20);
    assert_eq!(r.app.place().map(|p| p.1), Some(From::Fixed));
    r.run(1_980);
    let p = r.app.place().unwrap();
    assert_eq!((p.0.lat, p.0.lon, p.1), (HERE.lat, HERE.lon, From::Gps(0)));
    r.wire = Wire::Empty;
    r.run(60_000);
    let m = r.app.motion().unwrap();
    assert!((59..=61).contains(&m.age_s), "{m:?}");
    assert_eq!(r.app.place().map(|p| p.1), Some(From::Gps(m.age_s)));
    r.run(115_000);
    assert!(r.app.fix().is_some());
    r.run(10_000);
    assert!(r.app.fix().is_none() && r.app.motion().is_none());
    assert_eq!(r.app.gps_state().0 as u8, GpsState::Searching as u8);
    assert_eq!(r.app.place().map(|p| (p.0.lat, p.1)), Some((10_000_000, From::Fixed)));
    // back, but without a fix: still the fixed one
    r.wire = Wire::At(9600);
    r.say(SEARCHING);
    r.run(5_000);
    assert_eq!((r.app.place().map(|p| p.1), r.app.gps_state().0 as u8, r.app.gps_state().1), (Some(From::Fixed), 1, 0));
}

/// A receiver that loses its fix: the last one is kept, its age growing, as Ferrite's.
#[test]
fn losing_the_fix() {
    let mut r = Radio::fixed();
    r.say(SEARCHING);
    r.run(20_000);
    let f = *r.app.fix().unwrap();
    assert_eq!((f.lat, f.lon), (HERE.lat, HERE.lon));
    let a = r.app.motion().unwrap().age_s;
    assert_eq!(a, 20, "since the last RMC that said so");
    r.run(170_000);
    assert_eq!((r.app.fix().is_none(), r.app.gps_state().0 as u8), (true, GpsState::Searching as u8));
}

// ---- What comes is not always a sentence ----

#[test]
fn malformed_sentences() {
    let mut r = Radio::fixed();
    let good = r.app.gps().nmea.sentences;
    let ok = r.app.fix().unwrap().at_ms;
    // a wrong sum, too long, cut short and run into the next, no address, a sum that isn't one, binary
    r.says = [&b"$GNRMC,143211.000,A,1000.0000,N,02000.0000,E,0.0,0.0,071026,,,A*00\r\n"[..], b"$", &[b'A'; 300], b"\r\n$GNGGA,143211.000,1000.00", b"$,,,*2C\r\n$*\r\n$GNGGA*ZZ\r\n", &[0, 255, 13, 10, 36, 36, 36, 0]].concat();
    r.run(3_000);
    let g = &r.app.gps().nmea;
    assert_eq!(g.sentences, good + 3, "only $,,,*2C has a sum that is right, once a second");
    assert!(g.checksum_errors >= 9 && g.overlong >= 3, "{} {}", g.checksum_errors, g.overlong);
    assert_eq!((r.app.fix().unwrap().at_ms, r.app.fix().unwrap().lat), (ok, HERE.lat), "nothing of it became a position");
    // fields that make no sense, their sum right
    r.say(&["GNGGA,1432,4525,N,,W,1,99,,,M,,M,,", "GNRMC,,A", "GNGSA,A,9", "GPGSV,9,9,99,999,999,999,999", "GNRMC,250000.000,A,9959.9999,N,19959.9999,W,-1,999,320126,,,A"]);
    r.run(3_000);
    let p = r.app.place().unwrap().0;
    assert!(p.lat.abs() <= 900_000_000 && p.lon.abs() <= 1_800_000_000, "on the globe: {} {}", p.lat, p.lon);
    for path in [&[0u8, 6, 2][..], &[0, 6, 7]] {
        r.menu(path);
        r.run(1_000);
        r.words();
    }
}

/// Whatever comes, in whatever pieces, the page's reader is Ferrite's reader fed the same bytes.
#[test]
fn the_same_as_ferrites_reader_on_damaged_bytes() {
    let clean = [second(FIX), second(SEARCHING), at(north(500), 101, 3500, 143_211)].concat();
    let mut seed = 1u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let (mut good, mut bad) = (0, 0);
    for round in 0..60 {
        let mut r = Radio::on(Spi::default(), Wire::Empty, |s| (s.gps, s.clock_gps) = (GPS_ON, false));
        r.tick(20);
        let mut n = Nmea::new();
        for k in 0..12 {
            let mut b = clean.clone();
            for _ in 0..rnd() % 40 {
                let (i, c) = (rnd() as usize % b.len(), rnd());
                match c >> 8 & 3 {
                    0 => b[i] = c as u8,
                    1 => _ = b.remove(i),
                    2 => b.insert(i, c as u8),
                    _ => b[i] ^= 1 << (c & 7),
                }
            }
            if k == 0 {
                b.insert(0, b'$');
            }
            b.iter().for_each(|&c| _ = n.feed(c));
            let mut rest = &b[..];
            while !rest.is_empty() {
                let k = (rnd() as usize % 200 + 1).min(rest.len());
                r.app.gps_rx(&rest[..k], Line::default());
                rest = &rest[k..];
            }
        }
        let g = &r.app.gps().nmea;
        assert_eq!((g.sentences, g.checksum_errors, g.overlong, g.lat_e7, g.lon_e7, g.speed_kn10, g.course10, g.utc_hms, g.date_dmy), (n.sentences, n.checksum_errors, n.overlong, n.lat_e7, n.lon_e7, n.speed_kn10, n.course10, n.utc_hms, n.date_dmy), "round {round}");
        assert_eq!(format!("{:?}", g.sky()), format!("{:?}", n.sky()));
        (good, bad) = (good + g.sentences, bad + g.checksum_errors);
    }
    assert!(good > 5_000 && bad > 1_000, "{good} good, {bad} bad");
}

/// On the air no page runs: what comes is dropped, counted, and the reading goes on with the next whole sentence.
#[test]
fn dropped_on_the_air() {
    let mut r = Radio::fixed();
    let (n, f) = (r.app.gps().nmea.sentences, r.app.fix().unwrap().at_ms);
    // cut in the middle of a sentence as PTT goes down
    let all = second(FIX);
    r.app.gps_rx(&all[..100], r.line);
    r.live.tx_state = 1;
    r.app.tick(r.now, &r.live);
    r.app.gps_rx(&all[100..], r.line);
    r.run(5_000);
    assert_eq!(r.app.gps().nmea.sentences, n + 1, "the one before PTT alone");
    assert_eq!(r.app.gps().dropped as usize, all.len() - 100 + 5 * all.len());
    assert!(r.app.fix().unwrap().at_ms.wrapping_sub(f) <= 20, "the fix from before it stays, its age growing");
    assert!(r.app.gps_line().is_some(), "the receiver itself goes on");
    r.live.tx_state = 0;
    r.app.tick(r.now, &r.live);
    r.app.gps_rx(&all[40..], r.line);
    assert_eq!((r.app.gps().nmea.sentences, r.app.gps().nmea.checksum_errors), (n + 13, 0), "the rest of a sentence isn't one");
    // a long over is no reason to look for another rate
    let mut r = Radio::on(Spi::default(), Wire::At(38_400), |s| s.gps = GPS_ON);
    r.run(8_000);
    assert!(r.app.fix().is_some());
    for quiet in [0, 2] {
        r.app.set_value(Item::GpsRxTx, quiet);
        r.live.tx_state = 1;
        r.run(60_000);
        r.live.tx_state = 0;
        r.run(1_100);
        assert_eq!((r.app.gps().baud(), r.app.gps().found, r.app.motion().map(|m| m.age_s <= 1)), (38_400, Found::There, Some(true)));
    }
    // no waypoint is written on the air either
    r.menu(&[0, 6, 2]);
    r.live.tx_state = 1;
    r.run(100);
    let ops = r.spi.0.borrow().ops;
    r.tap(Key::Hash);
    r.run(1_000);
    assert_eq!(r.spi.0.borrow().ops, ops);
}

/// GPS-4: off while a signal is received, or while transmitting.
#[test]
fn off_during_rx_or_tx() {
    for (v, rx, tx) in [(0, true, true), (1, false, true), (2, true, false), (3, false, false)] {
        let mut r = Radio::fixed();
        r.app.set_value(Item::GpsRxTx, v);
        r.run(100);
        assert!(r.app.gps_line().is_some());
        r.live.rx[0] = true;
        r.run(100);
        assert_eq!(r.app.gps_line().is_some(), rx, "{v}: receiving");
        r.live.rx[0] = false;
        r.live.tx_state = 1;
        r.run(100);
        assert_eq!(r.app.gps_line().is_some(), tx, "{v}: transmitting");
        r.live.tx_state = 0;
        r.run(2_000);
        assert!(r.app.gps_line().is_some() && r.app.fix().is_some());
    }
}

/// GPS-1.5: Auto is on while something needs a position and a minute after.
#[test]
fn auto() {
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| s.clock_gps = false);
    assert_eq!(r.app.get(Item::Gps), 1, "Auto is the default");
    r.run(2_000);
    assert!(r.app.gps().seen);
    r.run(61_000);
    assert_eq!((r.app.gps_line(), r.app.gps_state().0 as u8), (None, 0), "nothing needs it");
    for path in [&[0u8, 6, 2][..], &[0, 6, 7], &[0, 3, 6]] {
        r.menu(path);
        r.run(300);
        assert!(r.app.gps_line().is_some(), "{path:?}");
        r.run(1_500);
        assert_eq!(r.app.gps_state().0 as u8, 2);
        r.hold(Key::Exit);
        r.run(58_000);
        assert!(r.app.gps_line().is_some(), "a minute after");
        r.run(4_000);
        assert_eq!(r.app.gps_line(), None);
        assert!(r.app.fix().is_some(), "the last fix is kept for three minutes");
    }
    // the clock: one fix after the start
    let mut r = Radio::new(Wire::At(9600));
    r.say(SEARCHING);
    r.run(300_000);
    assert!(r.app.gps_line().is_some(), "still waiting for it");
    r.say(FIX);
    r.run(70_000);
    assert_eq!(r.app.gps_line(), None);
}

// ---- The clock (GPS-7, GPS-23) ----

#[test]
fn the_clock_from_the_receiver() {
    let clock = |r: &mut Radio| {
        let c = r.ask(msg::CLOCK, &[]).1;
        (u32::from_le_bytes(c[..4].try_into().unwrap()), c[4])
    };
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| s.gps = GPS_ON);
    r.say(SEARCHING);
    r.run(3_000);
    assert_eq!(clock(&mut r), (0, 0), "a time without its fix isn't taken: a cold receiver makes one up");
    r.say(FIX);
    r.run(1_000);
    assert_eq!(clock(&mut r), (T0, 1));
    // Console's holds until the next sentence
    r.wire = Wire::Empty;
    r.ask(msg::CLOCK, &1_800_000_000u32.to_le_bytes());
    assert_eq!(clock(&mut r), (1_800_000_000, 2));
    r.wire = Wire::At(9600);
    r.run(1_000);
    assert_eq!(clock(&mut r).1, 1);
    // not from the receiver (0 6 6): Console's stays
    r.app.set_value(Item::Clock, 0);
    assert_eq!(r.app.get(Item::Clock), 0);
    r.ask(msg::CLOCK, &1_800_000_000u32.to_le_bytes());
    r.run(5_000);
    assert_eq!(clock(&mut r), (1_800_000_005, 2));
    // across the new year
    r.app.set_value(Item::Clock, 2);
    for (hms, dmy, unix) in [(235_959, "311226", 1_798_761_599u32), (0, "010127", 1_798_761_600)] {
        r.says = sentence(&format!("GNRMC,{hms:06}.000,A,4525.2950,N,07541.8600,W,0.0,0.0,{dmy},,,A"));
        r.run(1_000);
        assert_eq!(clock(&mut r), (unix, 1));
    }
    // a date from before this firmware was made is wrong, however good the fix: a receiver whose week count began again (1024 weeks, 19.6
    // years) says so for good, and Console's time would be gone every second
    r.wire = Wire::Empty;
    r.ask(msg::CLOCK, &1_800_000_000u32.to_le_bytes());
    r.wire = Wire::At(9600);
    for dmy in ["200507", "311225"] {
        r.says = sentence(&format!("GNRMC,120000.000,A,4525.2950,N,07541.8600,W,0.0,0.0,{dmy},,,A"));
        r.run(1_000);
        assert_eq!(clock(&mut r).1, 2, "{dmy}");
        assert!(r.app.fix().is_some(), "the position is taken");
    }
    // its editor has Ferrite's four choices, in its order
    r.menu(&[0, 6, 6]);
    let mut seen = vec![r.app.get(Item::Clock)];
    for _ in 0..4 {
        r.tap(Key::Up);
        seen.push(r.app.get(Item::Clock));
    }
    assert_eq!(seen, [2, 0, 3, 1, 2], "24 h GPS, 24 h, 12 h GPS, 12 h");
}

/// Its time from Ferrite's own numbers, every date of the century: as Ferrite works it out.
#[test]
fn every_day_of_the_century() {
    let mut r = Radio::on(Spi::default(), Wire::Empty, |s| s.gps = GPS_ON);
    r.run(300);
    let mut n = Nmea::new();
    for y in 0..100 {
        for m in 0..=13 {
            for d in [0, 1, 2, 28, 29, 30, 31, 32] {
                let hms = [0, 235_959, 120_000, 60, 240_000, 6_000, 1, 235_960][(y + m + d) % 8];
                let b = sentence(&format!("GNRMC,{hms:06}.000,A,4525.2950,N,07541.8600,W,0.0,0.0,{d:02}{m:02}{y:02},,,A"));
                b.iter().for_each(|&c| _ = n.feed(c));
                r.app.gps_rx(&b, Line::default());
                assert_eq!(r.app.fix().unwrap().unix, n.fix(0).unix, "{d}.{m}.{y} {hms}");
            }
        }
    }
}

// ---- Movement, for beacons ----

/// place.rs gives Ferrite's SmartBeaconing what it wants: straight on, a turn, a stop.
#[test]
fn smart_beaconing_gets_its_speed_and_course() {
    let mut r = Radio::fixed();
    assert_eq!(r.app.motion().map(|m| (m.kmh, m.knots, m.course, m.three_d, m.alt_m, m.age_s)), Some((23, 12, 87, true, 71, 0)));
    // Ferrite's driving values (its AprsCfg's), km/h, seconds, degrees
    let mut b = Beaconer::new(SmartBeacon { fast_speed: 90, fast_rate: 60, slow_speed: 5, slow_rate: 1800, min_turn_angle: 28, turn_slope: 26, min_turn_time: 15 });
    let (mut sent, mut p, mut hms) = (vec![], HERE, 143_211);
    for s in 0..900u32 {
        // 60 km/h north, east from 300 s, standing from 450 s
        let (kn10, course) = match s {
            0..=299 => (324, 0),
            300..=449 => (324, 900),
            _ => (0, 900),
        };
        match (kn10, course) {
            (0, _) => {}
            (_, 0) => p.lat += 1499,
            _ => p.lon += 2135,
        }
        r.says = at(p, kn10, course, hms);
        hms += if hms % 10_000 == 5959 { 4041 } else if hms % 100 == 59 { 41 } else { 1 };
        r.run(1_000);
        let m = r.app.motion().unwrap();
        assert!(m.age_s <= 1 && r.app.place().unwrap().0.lat.abs_diff(p.lat) < 20);
        if b.due(s, m.kmh, m.course) {
            b.sent(s, m.course);
            sent.push(s);
        }
    }
    assert!(sent.iter().any(|s| (300..=302).contains(s)), "the turn is told at once: {sent:?}");
    assert!(sent.iter().filter(|&&s| s < 300).count() >= 3, "{sent:?}");
    assert!(sent.iter().filter(|&&s| s >= 455).count() == 0, "standing: {sent:?}");
}

/// An APRS packet due from the radio, sent; its information field.
fn packet(r: &mut Radio) -> Option<String> {
    let mut f = [0u8; rt880_app::aprs::FRAME_MAX];
    let n = r.app.packet_due(&mut f)?;
    r.app.packet_sent(Ok(700));
    Some(String::from_utf8_lossy(ferrite_app_c::aprs_live::uaprs::ax25::Frame::parse(&f[..n]).unwrap().info).into_owned())
}

/// APRS on, beacons in a mode (0 5 6 1's number on the keypad's list), a callsign that is nobody's.
fn beacons(spi: Spi, wire: Wire, gps: u8, set: impl FnOnce(&mut Settings)) -> Radio {
    let mut r = Radio::on(spi, wire, |s| {
        (s.gps, s.clock_gps) = (gps, false);
        s.set_callsign(b"Q0AAA");
        set(s);
    });
    r.app.set_value(Item::Region, 3);
    r.app.set_value(Item::AprsMode, 1);
    r
}

/// SmartBeaconing (0 5 6 1, 0 5 6 6) is there with a receiver alone: chosen on the keys, kept over a power-off, on the air by the way the radio moves.
#[test]
fn smart_beacons() {
    let spi = Spi::default();
    let mut r = beacons(spi.clone(), Wire::At(9600), GPS_ON, |_| {});
    r.run(2_000);
    r.menu(&[0, 5, 6]);
    let w = r.words();
    assert!(w.contains("Smart beacon") && w.contains("Walking") && !w.contains("no GPS here"), "{w}");
    // the page: the preset round its four, a value makes it Custom, and back
    r.tap(Key::Digit(6));
    assert_eq!(r.app.screen(), Screen::Smart);
    let w = r.words();
    for t in ["Preset", "Walking", "Slow speed", "3 km/h", "30 min", "10 km/h", "3 min", "28\u{b0}", "255", "30 s"] {
        assert!(w.contains(t), "{t}: {w}");
    }
    r.tap(Key::Menu);
    r.tap(Key::Menu);
    let w = r.words();
    assert!(w.contains("Driving") && w.contains("100 km/h") && w.contains("410"), "{w}");
    r.tap(Key::Down);
    r.tap(Key::Star);
    let w = r.words();
    assert!(w.contains("Custom") && w.contains("7 km/h"), "{w}");
    r.tap(Key::Digit(1));
    r.tap(Key::Hash); // Custom, round to Walking
    assert!(r.words().contains("Walking"));
    r.tap(Key::Exit);
    // the mode
    r.tap(Key::Digit(1));
    for _ in 0..12 {
        if r.words().contains("Smart") && r.app.get(Item::Beacon) == 10 {
            break;
        }
        r.tap(Key::Up);
    }
    r.tap(Key::Menu);
    assert_eq!(r.app.get(Item::Beacon), 10);
    r.hold(Key::Exit);
    r.run(2_000);
    let first = packet(&mut r).expect("the first at once");
    assert!(first.starts_with("=4525.29N/07541.86W") && first.contains("087/01"), "{first}");
    // 23 km/h, the test receiver's: every three minutes
    let mut at = vec![];
    for s in 0..600 {
        r.run(1_000);
        at.extend(packet(&mut r).map(|_| s));
    }
    assert!(at.len() == 3 && at.windows(2).all(|w| (180..=182).contains(&(w[1] - w[0]))), "{at:?}");
    // the same radio after a power-off, before its receiver has said a word: Smart still
    r.run(10_000);
    let mut r = beacons(spi.copy(), Wire::At(9600), GPS_ON, |_| {});
    r.run(300);
    assert_eq!((r.app.gps().seen, r.app.get(Item::Beacon)), (false, 10));
    r.run(3_000);
    assert!(packet(&mut r).is_some());
    // and in a radio without one: no beacon, a grey row, and the mode not offered
    let mut r = beacons(spi.copy(), Wire::Empty, GPS_ON, |s| (s.fixed, s.fixed_on) = (HERE, true));
    for _ in 0..4_000 {
        r.run(1_000);
        assert_eq!(packet(&mut r), None);
    }
    r.menu(&[0, 5, 6]);
    assert!(r.words().contains("no GPS here") || r.app.get(Item::Beacon) == 10);
    r.tap(Key::Digit(1));
    for _ in 0..12 {
        r.tap(Key::Up);
        assert!(r.app.get(Item::Beacon) < 10);
    }
}

/// APRS-31, GPS-33: with a receiver on a beacon waits for its fix, two minutes at the most, whatever fixed position there is; the source Fixed
/// sends that one; with the receiver off, or none there, it stands in.
#[test]
fn where_a_beacon_is_from() {
    let fixed = |s: &mut Settings| (s.fixed, s.fixed_on) = (north(50_000), true);
    let two_min = |r: &mut Radio| {
        r.app.set_value(Item::Beacon, 3); // every two minutes
        r.run(20);
    };
    // on, its fix there: that, with the course and the height
    let mut r = beacons(Spi::default(), Wire::At(9600), GPS_ON, fixed);
    r.run(3_000);
    two_min(&mut r);
    let b = packet(&mut r).unwrap();
    assert!(b.starts_with("=4525.29N/07541.86W") && b.contains("087/01") && b.contains("/A=000232"), "{b}");
    // searching: a wait, then it is skipped; the next is due two minutes on
    r.say(SEARCHING);
    r.run(200_000);
    assert!(r.app.fix().is_none());
    let mut got = vec![];
    for _ in 0..200 {
        got.extend(packet(&mut r));
        r.run(1_000);
    }
    assert!(got.is_empty(), "{got:?}");
    // a fix comes while one waits: it goes at once
    r.say(FIX);
    for _ in 0..300 {
        got.extend(packet(&mut r));
        r.run(1_000);
    }
    assert!((2..=3).contains(&got.len()) && got.iter().all(|b| b.starts_with("=4525.29N/07541.86W")), "{got:?}");
    // the source Fixed
    r.app.set_value(Item::PosSource, 1);
    r.run(121_000);
    let b = packet(&mut r).unwrap();
    assert!(b.starts_with("=4552.27N/07541.86W") && !b.contains("/A="), "{b}");
    // Off, and a radio without one: the fixed position
    for (wire, gps) in [(Wire::At(9600), GPS_OFF), (Wire::Empty, GPS_ON)] {
        let mut r = beacons(Spi::default(), wire, gps, fixed);
        r.run(20_000);
        two_min(&mut r);
        assert!(packet(&mut r).unwrap().starts_with("=4552.27N/07541.86W"));
    }
}

/// Beacons left on, the source GPS, and a fixed position from another place: at a start nothing goes from there while it isn't known yet
/// whether there is a receiver. A radio without one sends the fixed position as soon as that is known.
#[test]
fn no_fixed_position_while_a_receiver_is_looked_for() {
    let fixed = |s: &mut Settings| (s.fixed, s.fixed_on) = (north(50_000), true);
    let spi = Spi::default();
    let mut r = beacons(spi.clone(), Wire::At(9600), GPS_ON, fixed);
    r.run(3_000);
    r.menu(&[0, 5, 6, 1]);
    while r.app.get(Item::Beacon) != 3 {
        r.tap(Key::Up); // to every two minutes
    }
    r.tap(Key::Menu);
    r.hold(Key::Exit);
    r.run(20_000);
    for (wire, quiet, place) in [(Wire::At(9600), 0, "=4525.29N/07541.86W"), (Wire::At(9600), 7_000, "=4525.29N/07541.86W"), (Wire::Empty, 0, "=4552.27N/07541.86W")] {
        let mut r = beacons(spi.copy(), Wire::Empty, GPS_ON, fixed);
        let mut got = vec![];
        for ms in (0..30_000).step_by(100) {
            if ms == quiet {
                r.wire = wire; // (a receiver takes a while to say its first word)
            }
            got.extend(packet(&mut r).map(|b| (ms, b)));
            r.run(100);
        }
        assert_eq!(r.app.get(Item::Beacon), 3);
        assert!(got.len() == 1 && got[0].1.starts_with(place) && got[0].0 < 15_000, "{got:?}");
    }
}

/// However the receiver behaves, 30 seconds between two Smart beacons at the least: its position, speed and course jumping every second, its fix
/// coming and going, its clock years off and set back; with the fastest values there are. Standing still, its speed and course a noise's: seldom.
#[test]
fn smart_beacons_from_a_mad_receiver() {
    let mut rnd = 7u32;
    let mut any = move |n: u32| {
        rnd = rnd.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (rnd >> 8) % n
    };
    for (standing, fastest) in [(false, true), (false, false), (true, false)] {
        let mut r = beacons(Spi::default(), Wire::At(9600), GPS_ON, |s| s.clock_gps = true);
        r.run(2_000);
        r.app.set_value(Item::Beacon, 10);
        assert_eq!(r.app.get(Item::Beacon), 10);
        if fastest {
            // (the page's rows: slow speed and rate, fast speed and rate, the turn's angle, slope and time)
            r.menu(&[0, 5, 6, 6]);
            for _ in 0..7 {
                r.tap(Key::Down);
                (0..210).for_each(|_| r.tap(Key::Star));
            }
            r.hold(Key::Exit);
        }
        let (mut at, hours) = (vec![], 3);
        for s in 0..hours * 3_600 {
            let (kn10, p) = if standing { (any(16), north(any(9) as i32)) } else { (any(2_000), north(any(3_000_000) as i32)) };
            let (hms, dmy) = (any(24) * 10_000 + any(60) * 100 + any(60), [71_026, 10_126, 311_299][any(3) as usize]);
            r.says = self::at(p, kn10, any(3_600), hms);
            let c = String::from_utf8(r.says.clone()).unwrap().replace("071026", &format!("{dmy:06}"));
            r.says = c.lines().map(|l| sentence(l[1..].split('*').next().unwrap())).collect::<Vec<_>>().concat();
            if !standing && any(10) == 0 {
                r.say(SEARCHING);
            }
            r.run(1_000);
            at.extend(packet(&mut r).map(|_| s));
        }
        let least = at.windows(2).map(|w| w[1] - w[0]).min().unwrap();
        println!("standing {standing}, the fastest values {fastest}: {} beacons in {hours} h, {least} s apart at the least", at.len());
        assert!(least >= 29, "{least}"); // (30 by the radio's own seconds)
        assert!(!standing || at.len() < 12 * hours as usize, "{}", at.len());
    }
}

/// GPS-1.5 a, GPS-33.1: in Auto the receiver is on for beacons, but not with a fixed position; "Beacon now" wakes it, waits, and sends.
#[test]
fn auto_for_beacons() {
    let mut r = beacons(Spi::default(), Wire::At(9600), 2, |_| {});
    r.run(80_000);
    assert_eq!(r.app.gps_line(), None, "beacons off");
    r.app.set_value(Item::Beacon, 5);
    r.run(200_000);
    assert!(r.app.gps_line().is_some() && packet(&mut r).is_some());
    r.app.set_value(Item::Beacon, 1);
    r.app.set_value(Item::AprsMode, 0);
    r.run(70_000);
    assert_eq!(r.app.gps_line(), None, "APRS off");
    // by hand, with an old fixed position there and the source GPS
    let mut r = beacons(Spi::default(), Wire::At(9600), 2, |s| (s.fixed, s.fixed_on) = (north(50_000), true));
    r.app.set_value(Item::Beacon, 1);
    r.run(80_000);
    assert_eq!(r.app.gps_line(), None, "the fixed position stands in for the needs");
    r.run(180_000);
    assert!(r.app.fix().is_none());
    assert_eq!(r.ask(msg::BEACON, &[]).0, Status::Ok as u8);
    assert_eq!(packet(&mut r), None, "waits");
    let mut got = None;
    for _ in 0..20 {
        r.run(500);
        got = got.or(packet(&mut r));
    }
    assert!(got.is_some_and(|b| b.starts_with("=4525.29N/07541.86W")));
    r.run(70_000);
    assert_eq!(r.app.gps_line(), None, "and off again");
}

// ---- Waypoints (GPS-10) ----

/// Console's own writes for a run of changes, on this radio and on Ferrite's radio side: the same answers, the same list after each.
#[test]
fn waypoints_over_the_link_as_ferrites() {
    let mut r = Radio::fixed();
    let mut f = RadioSide::new();
    // (its sample has some)
    for k in (0..waypoints(&mut |ty, p| f.ask(ty, p)).unwrap().len()).rev() {
        assert_eq!(f.write_one(what::WAYPOINT, k as u16, &[]).0, 0);
    }
    let list = |v: &[(&str, i32, &str)]| v.iter().map(|&(n, m, s)| wp(n, north(m), s)).collect::<Vec<_>>();
    let steps = [
        list(&[("Camp", 100, "marked")]),
        list(&[("Repeater", 5_000, "link"), ("Camp", 100, "marked")]),
        list(&[("FN25DK", -2_000, "grid"), ("Q9TST-7", 900, "aprs"), ("Repeater", 5_000, "link"), ("Camp", 100, "marked")]),
        list(&[("FN25DK", -2_000, "grid"), ("Q9TST-7", 900, "aprs"), ("Repeater two", 5_100, "link"), ("Camp", 100, "marked")]),
        list(&[("FN25DK", -2_000, "grid"), ("Repeater two", 5_100, "link")]),
        list(&[("Sixteen letters!", 20_000_000 / 10, "marked"), ("FN25DK", -2_000, "grid"), ("Repeater two", 5_100, "link")]),
        list(&[]),
        list(&[("Again", 1, "marked"), ("Two", 2, "marked")]),
    ];
    let mut now = vec![];
    for (k, want) in steps.iter().enumerate() {
        for (i, rec) in waypoint_writes(&now, want) {
            assert_eq!((r.put(i, &rec).0, f.write_one(what::WAYPOINT, i, &rec).0), (0, 0), "step {k}");
        }
        assert_eq!(&r.waypoints(), want, "step {k}");
        assert_eq!(&waypoints(&mut |ty, p| f.ask(ty, p)).unwrap(), want, "step {k}: Ferrite's");
        now = want.clone();
    }
    // what is refused, and why, as Ferrite's
    let good = waypoint_record(Some(&wp("Good", HERE, "link")));
    let with = |at: usize, b: &[u8]| {
        let mut r = good.clone();
        r[at..at + b.len()].copy_from_slice(b);
        r
    };
    let bad = [
        (ADD, with(0, &[0; 4])),
        (ADD, with(1, &[7])),
        (ADD, with(16, &900_000_001i32.to_le_bytes())),
        (ADD, with(20, &(-1_800_000_001i32).to_le_bytes())),
        (ADD, with(20, &i32::MIN.to_le_bytes())),
        (ADD, with(24, &[4])),
        (ADD, vec![]),
        (ADD, good[..24].to_vec()),
        (2, good.clone()),
        (99, vec![]),
    ];
    for (i, rec) in bad {
        let (us, them) = (r.put(i, &rec), f.write_one(what::WAYPOINT, i, &rec));
        assert_eq!((us.0, String::from_utf8_lossy(us.1.get(1..).unwrap_or(&[]))), (them.0, String::from_utf8_lossy(&them.1)), "{i} {rec:02X?}");
        assert_ne!(us.0, 0);
    }
    assert_eq!(r.names(), ["Again", "Two"]);
    // the same record again writes nothing
    let ops = r.spi.0.borrow().ops;
    assert_eq!(r.put(0, &waypoint_record(Some(&now[0]))).0, 0);
    assert_eq!(r.spi.0.borrow().ops, ops);
}

/// Full at 63; deleted places are used again, and the list outlives a start.
#[test]
fn sixty_three_waypoints() {
    let spi = Spi::default();
    let mut r = Radio::fixed_on(spi.clone());
    for k in 0..63 {
        assert_eq!(r.put(ADD, &waypoint_record(Some(&wp(&format!("P{k}"), north(k), "link")))).0, 0);
    }
    let (s, why) = r.put(ADD, &waypoint_record(Some(&wp("One more", HERE, "link"))));
    assert_eq!((s, String::from_utf8_lossy(&why[1..]).into_owned()), (Status::Invalid as u8, "63 waypoints: delete one".into()));
    assert_eq!(r.names()[0], "P62");
    assert_eq!(r.put(62, &[]).0, 0, "the oldest");
    assert_eq!(r.put(10, &[]).0, 0);
    for n in ["New", "Newer"] {
        assert_eq!(r.put(ADD, &waypoint_record(Some(&wp(n, HERE, "link")))).0, 0, "{n}");
    }
    let n = r.names();
    assert_eq!((n.len(), &n[..3], n[62].as_str()), (63, &["Newer".to_string(), "New".into(), "P62".into()][..], "P1"));
    assert!(!n.contains(&"P52".to_string()));
    assert_eq!(Radio::fixed_on(spi.copy()).names(), n);
    // the whole list again and again: no write but where it differs
    r.menu(&[0, 6, 7]);
    let w = r.words();
    assert!(w.contains("63 waypoints") && w.contains("Newer"), "{w}");
}

/// The power gone at every single write of adding, changing, deleting and adding into a full sector: the old list or the new one.
#[test]
fn a_power_cut_at_any_write() {
    let mut r = Radio::fixed();
    let mut cases: Vec<(&str, Spi, u16, Vec<u8>)> = vec![];
    let new = waypoint_record(Some(&wp("New", north(77), "link")));
    cases.push(("the first of all", r.spi.copy(), ADD, new.clone()));
    for k in 0..5 {
        r.put(ADD, &waypoint_record(Some(&wp(&format!("P{k}"), north(k), "link"))));
    }
    cases.push(("one more", r.spi.copy(), ADD, new.clone()));
    cases.push(("one changed", r.spi.copy(), 2, new.clone()));
    cases.push(("one deleted", r.spi.copy(), 2, vec![]));
    for k in 5..63 {
        r.put(ADD, &waypoint_record(Some(&wp(&format!("P{k}"), north(k), "link"))));
    }
    r.put(30, &[]);
    cases.push(("one more, only a deleted place left", r.spi.copy(), ADD, new.clone()));
    for (what, spi, idx, rec) in cases {
        let old = Radio::fixed_on(spi.copy()).names();
        let whole = spi.copy();
        let mut r = Radio::fixed_on(whole.clone());
        let before = whole.0.borrow().ops;
        assert_eq!(r.put(idx, &rec).0, 0, "{what}");
        let ops = whole.0.borrow().ops - before;
        let done = r.names();
        assert_ne!(old, done);
        let (mut olds, mut news) = (0, 0);
        for n in 0..ops {
            let c = spi.copy();
            let mut r = Radio::fixed_on(c.clone());
            c.cut_in(Some(n));
            r.put(idx, &rec);
            // a start on what is left, all of it written that was waiting
            let left = c.copy();
            let mut r = Radio::fixed_on(left.clone());
            let now = r.names();
            assert!(now == old || now == done, "{what}, cut at {n} of {ops}: {now:?}");
            (olds, news) = (olds + (now == old) as u32, news + (now == done) as u32);
            // and the radio works on from there
            assert_eq!(r.put(ADD, &waypoint_record(Some(&wp("After", HERE, "link")))).0, if now.len() == 63 { Status::Invalid as u8 } else { 0 }, "{what}, cut at {n}");
            if now.len() < 63 {
                assert_eq!(r.names()[0], "After");
            }
        }
        println!("{what}: {ops} writes, {olds} old, {news} new");
        assert!(olds > 0);
    }
}

/// Something else in the sector (another firmware's): read as nothing, never written.
#[test]
fn a_foreign_sector_is_left_alone() {
    for what in ["text", "one byte", "ours, another version"] {
        let spi = Spi::default();
        let mut s = vec![0xFF; SECTOR as usize];
        match what {
            "text" => s[..9].copy_from_slice(b"SOMETHING"),
            "one byte" => s[4000] = 0,
            _ => s[..8].copy_from_slice(b"RT880WP\x02"),
        }
        spi.0.borrow_mut().sectors.insert(WPS, s.clone());
        let mut r = Radio::fixed_on(spi.clone());
        assert_eq!(r.names().len(), 0);
        let (st, why) = r.put(ADD, &waypoint_record(Some(&wp("New", HERE, "link"))));
        assert_eq!((st, String::from_utf8_lossy(&why[1..]).into_owned()), (Status::Invalid as u8, "0x0D5000 holds something else".into()), "{what}");
        r.menu(&[0, 6, 2]);
        r.tap(Key::Hash);
        r.run(100);
        let w = r.words();
        assert!(w.contains("Not done"), "{w}");
        assert_eq!((r.spi.0.borrow().wp_ops, &r.spi.0.borrow().sectors[&WPS]), (0, &s), "{what}");
    }
}

/// On the radio: # marks one at the fix, the list shows it, its page the way, the options change and delete it.
#[test]
fn marked_gone_to_and_deleted_with_the_keys() {
    let mut r = Radio::fixed();
    r.menu(&[0, 6, 7]);
    assert_eq!(r.app.screen(), Screen::Waypoints);
    assert!(r.words().contains("No waypoints"));
    r.tap(Key::Hash);
    r.run(100);
    let w = r.words();
    assert!(w.contains("Marked 1") && w.contains("Waypoint marked"), "{w}");
    assert_eq!(r.waypoints(), [wp("Marked 1", HERE, "marked")]);
    // two kilometres on, another; the first is due south
    r.says = at(north(2_000), 0, 0, 143_300);
    r.run(2_000);
    r.tap(Key::Hash);
    r.run(3_000);
    assert_eq!(r.names(), ["Marked 2", "Marked 1"]);
    r.tap(Key::Down);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::GoTo);
    let w = r.words();
    assert!(w.contains("Marked 1") && w.contains("S 180") && w.contains("2.0") && w.contains("North up"), "{w}");
    // round the list
    r.tap(Key::Down);
    assert!(r.words().contains("Marked 2"));
    r.tap(Key::Up);
    // the options: used as the fixed position, then deleted with MENU twice
    r.hold(Key::Menu);
    assert_eq!(r.app.screen(), Screen::WpOpts);
    r.tap(Key::Digit(4));
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::GoTo);
    r.hold(Key::Menu);
    r.tap(Key::Digit(6));
    r.tap(Key::Menu);
    assert_eq!(r.names().len(), 2, "asked once more");
    r.tap(Key::Menu);
    r.run(100);
    assert_eq!((r.names(), r.app.screen()), (vec!["Marked 2".to_string()], Screen::Waypoints));
    // without a fix there is nothing to mark, the fixed position doesn't stand in (GPS-10)
    r.wire = Wire::Empty;
    r.run(200_000);
    assert_eq!(r.app.place().map(|p| (p.0.lat, p.1)), Some((HERE.lat, From::Fixed)), "the waypoint's");
    r.tap(Key::Hash);
    r.run(100);
    assert!(r.words().contains("no GPS fix"));
    assert_eq!(r.names().len(), 1);
}

/// GPS-12: said once within the radius, with its beep, and again only after leaving twice of it.
#[test]
fn arriving() {
    let mut r = Radio::fixed();
    r.app.set_value(Item::Beep, 0);
    r.put(ADD, &waypoint_record(Some(&wp("Camp", HERE, "link"))));
    let mut s = Settings::DEFAULT;
    (s.gps, s.arrival, s.key_beep) = (GPS_ON, 2, false);
    let radius = ferrite_app_c::settings::ARRIVAL_M[2] as i32;
    r.app.set_all(&s);
    r.says = at(north(5 * radius), 100, 1800, 143_300);
    r.run(2_000);
    r.menu(&[0, 6, 7]);
    r.tap(Key::Menu);
    r.hold(Key::Exit); // (the alarm stays set: GPS-12)
    let step = |r: &mut Radio, m: i32| {
        r.cmds.clear();
        r.says = at(north(m), 100, 1800, 143_300);
        r.run(1_000);
        r.cmds.contains(&Cmd::Beep)
    };
    assert!(!step(&mut r, radius + 20));
    assert!(step(&mut r, radius - 20));
    let w = r.words();
    assert!(w.contains("Arrived") && w.contains("Camp"), "{w}");
    assert!(!step(&mut r, 0));
    assert!(!step(&mut r, radius + 20));
    assert!(!step(&mut r, radius - 20), "not left yet");
    assert!(!step(&mut r, 2 * radius + 50));
    assert!(step(&mut r, radius - 20), "left, and back");
    // off: nothing
    s.arrival = 0;
    r.app.set_all(&s);
    step(&mut r, 3 * radius);
    assert!(!step(&mut r, 0));
}

// ---- What Console is told ----

/// The state message (LINK-67) and the radio record (LINK-66): searching, a fix, the fixed position, as Ferrite's.
#[test]
fn the_state_message_and_the_radio_record() {
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| (s.gps, s.fixed_on, s.fixed) = (GPS_ON, true, Pos { lat: 10_000_000, lon: 20_000_000 }));
    let look = |r: &mut Radio| {
        let s = r.ask(msg::STATE, &[]).1;
        let i = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap());
        let mut p = vec![what::RADIO, 0, 0, 0, 0, 200];
        p.truncate(6);
        let q = r.ask(msg::READ, &p).1[2..].to_vec();
        ((s[6], s[7], i(&s[8..12]), i(&s[12..16])), (q[2], i(&q[4..8]), i(&q[8..12]), u16::from_le_bytes([q[12], q[13]])))
    };
    r.tick(20);
    assert_eq!(look(&mut r), ((0, 0, 10_000_000, 20_000_000), (0, 10_000_000, 20_000_000, 0xFFFF)));
    r.say(SEARCHING);
    r.run(2_000);
    assert_eq!(look(&mut r).0 .0, 1);
    assert!(r.words().contains(" gps=searching "));
    r.say(FIX);
    r.run(1_000);
    let (s, q) = look(&mut r);
    assert_eq!((s, (q.0, q.1, q.2)), ((2, 9, HERE.lat, HERE.lon), (3, HERE.lat, HERE.lon)));
    assert!(q.3 <= 1, "its age");
    r.wire = Wire::Empty;
    r.run(30_000);
    assert!((29..=31).contains(&look(&mut r).1 .3));
    assert!(r.words().contains(" gps=fix "));
    r.app.set_value(Item::Gps, 0);
    r.run(500);
    assert!(r.words().contains(" gps=off "), "there, and off");
}

/// Ferrite's settings record brings the GPS's own fields to and fro.
#[test]
fn console_sets_the_gps_settings() {
    let mut r = Radio::fixed();
    let mut s = Settings::DEFAULT;
    (s.gps, s.gps_rxtx, s.arrival, s.arrival_tone, s.clock_gps) = (GPS_OFF, 3, 1, false, false);
    r.app.set_all(&s);
    r.run(300);
    assert_eq!((r.app.get(Item::Gps), r.app.get(Item::GpsRxTx), r.app.get(Item::ArrivalTone), r.app.get(Item::Clock)), (0, 3, 0, 0));
    assert_eq!(r.app.gps_line(), None);
    for (it, v) in [(Item::Gps, 2), (Item::GpsRxTx, 1), (Item::ArrivalTone, 1), (Item::Clock, 3)] {
        r.app.set_value(it, v);
        assert_eq!(r.app.get(it), v, "{it:?}");
    }
    let mut rec = vec![];
    while rec.len() < 1024 {
        let (st, a) = r.ask(msg::READ, &[&[what::SETTINGS, 0, 0][..], &(rec.len() as u16).to_le_bytes(), &[200]].concat());
        if st != 0 || a.len() <= 2 {
            break;
        }
        rec.extend(&a[2..]);
    }
    struct Rd(Vec<u8>, usize);
    impl Source for Rd {
        fn take(&mut self, b: &mut [u8]) -> bool {
            let Some(s) = self.0.get(self.1..self.1 + b.len()) else { return false };
            b.copy_from_slice(s);
            self.1 += b.len();
            true
        }
    }
    let mut s = Settings::DEFAULT;
    s.load(&mut Rd(rec, 0));
    assert_eq!((s.gps, s.gps_rxtx, s.arrival, s.arrival_tone, s.clock, s.clock_gps), (GPS_ON, 1, 1, true, 1, true));
}

// ---- The screens ----

/// The position's page in every format and unit, the satellites', the receiver's: what they say of the test second.
#[test]
fn what_the_pages_say() {
    let mut r = Radio::fixed();
    r.menu(&[0, 6, 2]);
    assert_eq!(r.app.screen(), Screen::GpsPos);
    let w = r.words();
    for t in ["3D fix", "9/15 sats", "45°25.294'N", "75°41.860'W", "FN25dk", "71 m", "23 km/h", "E 87", "None: # marks one here"] {
        assert!(w.contains(t), "{t}: {w}");
    }
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::GpsSky);
    let w = r.words();
    assert!(w.contains("in view") && w.contains("9 used"), "{w}");
    // GPS-18.1: the colours are dots, never named (a theme has its own)
    assert!(w.contains("Used:") && w.contains("BeiDou") && !w.contains("blue") && !w.contains("violet"), "{w}");
    r.hold(Key::Menu);
    r.tap(Key::Digit(4));
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::GpsRx);
    r.run(500);
    let w = r.words();
    for t in ["The receiver talks", "9600 baud", "Sentences", "Bad sum", "Framing", "Overrun", "GPTXT"] {
        assert!(w.contains(t), "{t}: {w}");
    }
    assert!(!w.contains("4525") && !w.contains("45.4"), "not where the radio is: the page is for a photo");
    // its power line let go, and the next rate, by hand
    r.tap(Key::Star);
    assert_eq!(r.app.gps_line(), Some((9600, false)));
    r.tap(Key::Star);
    r.tap(Key::Hash);
    assert_eq!(r.app.gps_line(), Some((38400, true)));
    // off
    r.app.set_value(Item::Gps, 0);
    r.run(300);
    r.menu(&[0, 6, 2]);
    let w = r.words();
    assert!(w.contains("GPS is off"), "{w}");
}

/// Ferrite's distances (its lists.rs, through its gpsdata) and ours agree.
#[test]
fn distances_as_ferrites() {
    for (a, b) in [(HERE, north(1_234)), (HERE, Pos { lat: 100_000_000, lon: -200_000_000 }), (Pos { lat: -338_688_000, lon: 1_512_093_000 }, Pos { lat: -300_000_000, lon: 1_490_000_000 })] {
        let (us, them) = (rt880_app::geo::dist_bearing(a, b).0, ferrite_app_c::gpsdata::metres(a, b));
        assert!(us.abs_diff(them) <= them / 200, "{us} {them}");
    }
}

/// Where else it shows: Status's row and its clock, the satellites' head and what they wait for.
#[test]
fn on_the_other_pages() {
    let mut r = Radio::fixed();
    r.menu(&[0, 0]);
    let w = r.words();
    assert!(w.contains("14:32, from the GPS") && w.contains("Fix \u{b7} 9 sats"), "{w}");
    r.menu(&[0, 3, 6]);
    assert!(r.words().contains("No satellites"));
}

/// The channels' positions and the Local zone (CHAN-34) go by the fix: the nearest first, and found again when the radio has moved.
#[test]
fn the_local_zone_goes_by_the_fix() {
    const LOCAL: u8 = 0xFE;
    let mut r = Radio::on(Spi::default(), Wire::At(9600), |s| (s.gps, s.local) = (GPS_ON, 4));
    let mut p = vec![what::POSITION];
    for (n, m) in [(0u16, 11_000), (1, -2_200)] {
        let g = north(m);
        p.extend([&n.to_le_bytes()[..], &[8], &g.lat.to_le_bytes(), &g.lon.to_le_bytes()].concat());
    }
    assert_eq!(r.ask(msg::WRITE_MANY, &p).0, 0);
    let list = |r: &mut Radio| {
        r.run(3_000);
        r.tap(Key::Exit); // (awake)
        r.hold(Key::Exit);
        assert_eq!(r.app.screen(), Screen::Zones);
        for _ in 0..12 {
            r.tap(Key::Menu);
            if r.app.screen() == Screen::Channels(LOCAL) {
                break;
            }
            r.tap(Key::Exit);
            r.tap(Key::Up);
        }
        let w = r.words();
        while r.app.screen() != Screen::Home {
            r.tap(Key::Exit);
        }
        w
    };
    let first = |w: &str, a: &str, b: &str| assert!(w.find(a).is_some_and(|k| w.find(b).is_some_and(|m| k < m)), "{a}, {b}: {w}");
    // nothing known of where it is yet
    r.wire = Wire::Empty;
    assert!(!list(&mut r).contains("2.2km"));
    r.wire = Wire::At(9600);
    first(&list(&mut r), "S 2.2km", "N 11.0km");
    r.says = at(north(9_000), 300, 0, 143_300);
    first(&list(&mut r), "N 2.0km", "S 11.2km");
}

/// Hours of random keys, calls and cable, with a receiver that comes, goes, changes its rate and talks rubbish.
#[test]
fn hours_with_a_receiver() {
    const KEYS: [Key; 19] = [Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Star, Key::Hash, Key::Side1, Key::Side2, Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5), Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9), Key::Menu];
    let mut seed = 0x1234_5678u32;
    let mut rnd = move |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    let mut r = Radio::fixed();
    let mut n = 0;
    for round in 0..4_000u32 {
        match rnd(12) {
            0 => r.wire = [Wire::At(9600), Wire::At(9600), Wire::Empty, Wire::Noise, Wire::At(115_200)][rnd(5) as usize],
            1 => r.says = [second(FIX), second(SEARCHING), at(north(rnd(4_000) as i32), rnd(900), rnd(3600), 143_300)][rnd(3) as usize].clone(),
            2 => r.live.rx[0] = rnd(2) == 0,
            3 => r.live.tx_state = (rnd(5) == 0) as u8,
            4 => r.jump(&[&[0, 6, 2][..], &[0, 6, 7], &[0, 6, 1], &[0, 6, 8], &[0, 6, 6], &[0, 3, 6]][rnd(6) as usize]),
            5 => _ = r.put(rnd(4) as u16, &[]),
            _ => (0..rnd(6)).for_each(|_| if rnd(6) == 0 { r.hold(KEYS[rnd(19) as usize]) } else { r.tap(KEYS[rnd(19) as usize]) }),
        }
        r.live.tx_state = if round % 9 == 0 { 0 } else { r.live.tx_state };
        r.run(rnd(4_000));
        if rnd(3) == 0 {
            r.words();
        }
        if round % 200 == 0 {
            r.app.set_value(Item::Gps, 1 + rnd(2) as u8);
        }
        if let Some(m) = r.app.motion() {
            assert!(m.age_s <= 180 && m.course < 360);
        }
        n = n.max(r.app.gps().nmea.sentences);
        // (the counts of a line that is off stand still)
        let before = r.app.gps().line;
        if r.app.gps_line().is_none() {
            r.hear(b"$GPTXT");
            assert_eq!(r.app.gps().line, before);
        }
    }
    assert!(n > 1_000, "{n} sentences");
}
