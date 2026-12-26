//! Satellite mode (rt880_app's sats.rs, satcalc.rs, satui.rs, satstore.rs) against Ferrite's own code: its link's rules for the
//! records, its Plan for the passes, and its tests' oracle, the f64 `sgp4` crate, for where a satellite is. The observers are
//! made up.
use ferrite_app_c::chan::{Channel, ChannelStore, Name, ZoneId};
use ferrite_app_c::data::{Data, Op, Pos};
use ferrite_app_c::link::Session;
use ferrite_app_c::screens::alert::AlertInfo;
use ferrite_app_c::settings::Settings;
use ferrite_console_core::answers::TextChunk;
use ferrite_console_core::radioside::MemStore;
use ferrite_console_core::{sats as console, ui};
use ferrite_core_c::link::{build, msg, parse, what, Status, ADD, MAX_PAYLOAD, MAX_WIRE};
use ferrite_core_c::msg::{Device, LiveAll};
use ferrite_core_c::sat::look::{Observer, Tracker};
use ferrite_core_c::sat::pass::{Pass, Plan};
use ferrite_core_c::sat::wire::{self, Info};
use ferrite_core_c::sat::{Elements, Kind, List, Sat, Transponder, F32, Y2000};
use rt880_app::link::{Link, Port};
use rt880_app::store::{Done, Flash, FAULT, SECTOR};
use rt880_app::{App, Cmd, Ev, Key, Live, Screen};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

const OMM: &str = include_str!("../../../ferrite/crates/ferrite-core/src/sat/testdata/celestrak.json");
const FILE: &str = include_str!("../../../console/tests/e2e/fixtures/satellites/sats.json");
/// The satellites' sectors, and all the app may write.
const AREA: std::ops::Range<u32> = 0x0E_E000..0x0F_0000;
const OURS: std::ops::Range<u32> = 0x0D_8000..0x0F_4000;

// ---- The radio ----

/// The SPI flash, sparse; it can lose power after a number of writes. A write outside the app's areas stops the test.
#[derive(Default)]
struct Chip {
    sectors: BTreeMap<u32, Vec<u8>>,
    ops: u32,
    cut: Option<u32>,
    /// Writes in the satellites' area.
    sat_ops: u32,
}

#[derive(Clone, Default)]
struct Spi(Rc<RefCell<Chip>>);

impl Spi {
    fn write(&self, a: u32, f: impl FnOnce(&mut [u8])) -> Done {
        let mut c = self.0.borrow_mut();
        assert!(OURS.contains(&a), "{a:#x}");
        c.ops += 1;
        c.sat_ops += AREA.contains(&a) as u32;
        if c.cut.is_some_and(|n| c.ops > n) {
            return Err(FAULT);
        }
        f(c.sectors.entry(a & !(SECTOR - 1)).or_insert_with(|| vec![0xFF; SECTOR as usize]));
        Ok(())
    }

    /// Power lost `n` writes from now.
    fn cut_in(&self, n: Option<u32>) {
        let mut c = self.0.borrow_mut();
        c.cut = n.map(|n| c.ops + n);
    }

    fn copy(&self) -> Spi {
        Spi(Rc::new(RefCell::new(Chip { sectors: self.0.borrow().sectors.clone(), ..Chip::default() })))
    }

    fn sat_ops(&self) -> u32 {
        self.0.borrow().sat_ops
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

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert_eq!(a / 256, (a + d.len() as u32 - 1) / 256, "a program across a page");
        // (the last byte half written when the power goes with it)
        let cut = { let c = self.0.borrow(); c.cut.is_some_and(|n| c.ops + 1 == n + 1) };
        if cut {
            let mut c = self.0.borrow_mut();
            let s = c.sectors.entry(a & !(SECTOR - 1)).or_insert_with(|| vec![0xFF; SECTOR as usize]);
            for (k, x) in d[..d.len() / 2].iter().enumerate() {
                s[(a % SECTOR) as usize + k] &= x;
            }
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

impl ferrite_app_c::term::Sink for Out {
    fn room(&self) -> usize {
        4096
    }
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn frame(ty: u8, p: &[u8]) -> Vec<u8> {
    let mut w = [0u8; MAX_WIRE];
    let n = build(ty, 1, p, &mut w).unwrap();
    w[..n].to_vec()
}

/// An answer's status and the rest of it.
fn answer(mut out: Vec<u8>) -> (u8, Vec<u8>) {
    let k = out.iter().position(|&b| b == 0).expect("an answer");
    assert_eq!(k + 1, out.len(), "one answer");
    let f = parse(&mut out[..k]).unwrap();
    (f.payload[0], f.payload[1..].to_vec())
}

struct Radio {
    app: App,
    link: Link,
    spi: Spi,
    now: u32,
    live: Live,
    cmds: Vec<Cmd>,
}

impl Radio {
    fn on(spi: Spi) -> Radio {
        let mut app = App::new();
        app.mount(Box::leak(Box::new(spi.clone())));
        let mut r = Radio { app, link: Link::new(), spi, now: 0, live: Live::new(), cmds: vec![] };
        r.run(2_000);
        r
    }

    fn new() -> Radio {
        Radio::on(Spi::default())
    }

    /// With this list, at this place and time.
    fn with(sats: &[Sat], at: (f64, f64, i16), t: u32) -> Radio {
        let mut r = Radio::new();
        r.load(sats);
        r.place(at);
        r.clock(t);
        r
    }

    fn clock(&mut self, t: u32) {
        assert_eq!(self.ask(msg::CLOCK, &t.to_le_bytes()).0, 0);
    }

    fn utc(&mut self) -> u32 {
        u32::from_le_bytes(self.ask(msg::CLOCK, &[]).1[..4].try_into().unwrap())
    }

    fn place(&mut self, (lat, lon, alt): (f64, f64, i16)) {
        let mut s = Settings::DEFAULT;
        (s.fixed_on, s.fixed, s.fixed_alt) = (true, Pos { lat: (lat * 1e7) as i32, lon: (lon * 1e7) as i32 }, alt);
        s.region = 3;
        self.app.set_all(&s);
    }

    fn tick(&mut self, ms: u32) {
        self.now += ms;
        self.app.tick(self.now, &self.live);
        self.cmds.extend(std::iter::from_fn(|| self.app.pop_cmd()));
    }

    fn run(&mut self, ms: u32) {
        (0..ms / 20).for_each(|_| self.tick(20));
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

    fn open(&mut self) {
        if self.app.screen() != Screen::Home {
            self.hold(Key::Exit);
        }
        self.tap(Key::Menu);
        for d in [0, 3, 6] {
            self.tap(Key::Digit(d));
        }
        assert_eq!(self.app.screen(), Screen::Sats);
    }

    /// The list open and every pass found.
    fn predict(&mut self) -> Vec<Pass> {
        self.open();
        self.finish();
        self.app.sat_passes().to_vec()
    }

    fn finish(&mut self) {
        for _ in 0..20_000 {
            if self.app.sat_done() {
                return;
            }
            self.tick(1);
        }
        panic!("never done");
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

    /// The screen as Console's Live View has it (as drawn).
    fn view(&mut self) -> ui::Ui {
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
        ui::parse(&text)
    }

    /// Its words, a line each.
    fn words(&mut self) -> String {
        format!("{:?}", self.view())
    }

    /// The toast's two lines, or the refusal's; "" with none.
    fn toast(&mut self) -> (String, String) {
        let v = self.view();
        v.popup.map(|t| (t.head, t.body)).or(v.toast.map(|t| (t.head, t.body))).unwrap_or_default()
    }

    fn ptt(&mut self) -> bool {
        self.cmds.clear();
        self.app.key(Ev::Down(Key::Ptt));
        self.cmds.extend(std::iter::from_fn(|| self.app.pop_cmd()));
        self.cmds.contains(&Cmd::Tx(true))
    }

    /// Console's write of a list: all cleared and the records, then the info.
    fn load(&mut self, sats: &[Sat]) {
        for f in sync(&sats.iter().map(enc).collect::<Vec<_>>(), &INFO.encode()) {
            assert_eq!(self.ask(msg::WRITE_MANY, &f).0, Status::Ok as u8);
        }
    }

    /// What Console reads back: the places and records, and the info.
    fn read(&mut self) -> (Vec<(u16, Vec<u8>)>, Vec<(u16, Vec<u8>)>) {
        let mut ask = |w, p: &[u8]| self.ask(w, p);
        (records(&mut ask, what::SAT, 32), records(&mut ask, what::SAT_INFO, 1))
    }
}

const INFO: Info = Info { decl: Some(35), stamp: 1_793_000_000, written: 1_793_100_000 };

fn enc(s: &Sat) -> Vec<u8> {
    wire::encode(s).to_vec()
}

fn rec(idx: u16, r: &[u8]) -> Vec<u8> {
    [&idx.to_le_bytes()[..], &[r.len() as u8], r].concat()
}

/// Console's writeRecords (its link's WRITE_MANY frames, as many whole records in each as fit) for a sync.
fn sync(recs: &[Vec<u8>], info: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![vec![what::SAT]];
    for r in std::iter::once(rec(ADD, &[])).chain(recs.iter().enumerate().map(|(k, r)| rec(k as u16, r))) {
        if out.last().unwrap().len() + r.len() > MAX_PAYLOAD {
            out.push(vec![what::SAT]);
        }
        out.last_mut().unwrap().extend(r);
    }
    out.push([vec![what::SAT_INFO], rec(0, info)].concat());
    out
}

/// Everything READ_MANY gives of a kind.
fn records(ask: &mut dyn FnMut(u8, &[u8]) -> (u8, Vec<u8>), w: u8, n: u16) -> Vec<(u16, Vec<u8>)> {
    let (mut out, mut at) = (vec![], 0u16);
    while at < n {
        let (s, rest) = ask(msg::READ_MANY, &[&[w][..], &at.to_le_bytes(), &(n - at).to_le_bytes()].concat());
        assert_eq!(s, 0);
        let (next, mut r) = (u16::from_le_bytes([rest[0], rest[1]]), &rest[2..]);
        while !r.is_empty() {
            let l = r[2] as usize;
            out.push((u16::from_le_bytes([r[0], r[1]]), r[3..3 + l].to_vec()));
            r = &r[3 + l..];
        }
        assert!(next > at);
        at = next;
    }
    out
}

// ---- Ferrite's radio ----

/// Console's RadioSide holds no satellites: its session and its store, with a place for them.
#[derive(Default)]
struct SatStore {
    mem: MemStore,
    recs: RefCell<BTreeMap<u8, Sat>>,
    info: Cell<Option<Info>>,
    staged: Cell<Option<Sat>>,
}

impl ChannelStore for SatStore {
    fn zones(&self) -> ZoneId {
        self.mem.zones()
    }
    fn zone_name(&self, z: ZoneId) -> Option<Name> {
        self.mem.zone_name(z)
    }
    fn zone_len(&self, z: ZoneId) -> u16 {
        self.mem.zone_len(z)
    }
    fn zone_at(&self, z: ZoneId, i: u16) -> Option<Channel> {
        self.mem.zone_at(z, i)
    }
    fn count(&self) -> u16 {
        self.mem.count()
    }
    fn data(&self) -> &dyn Data {
        self
    }
}

impl Data for SatStore {
    fn sat_places(&self) -> u32 {
        self.recs.borrow().keys().fold(0, |m, k| m | 1 << k)
    }
    fn sat_rec(&self, i: u8) -> Option<Sat> {
        self.recs.borrow().get(&i).copied()
    }
    fn sat_info(&self) -> Option<Info> {
        self.info.get()
    }
    fn sat_stage(&self, s: &Sat) -> bool {
        self.staged.set(Some(*s));
        true
    }
    fn request(&self, op: Op) -> bool {
        match op {
            Op::PutSat(k) => {
                self.recs.borrow_mut().insert(k, self.staged.take().unwrap());
            }
            Op::DeleteSat(k) => {
                self.recs.borrow_mut().remove(&k);
            }
            Op::ClearSats => self.recs.borrow_mut().clear(),
            Op::SatInfo(i) => self.info.set(i),
            _ => return false,
        }
        true
    }
}

struct Ferrite {
    app: ferrite_app_c::App,
    link: Session,
    st: SatStore,
    now: u32,
}

impl Ferrite {
    fn new() -> Ferrite {
        let app = ferrite_app_c::App::new(Box::leak(Box::new(Settings::DEFAULT)), Box::leak(Box::new(AlertInfo::NONE)));
        Ferrite { app, link: Session::new(true), st: SatStore::default(), now: 1000 }
    }

    fn ask(&mut self, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        let mut out = Out(vec![]);
        for b in [vec![0], frame(ty, p)].concat() {
            self.link.feed(b, self.now);
            for _ in 0..8 {
                self.now += 5;
                self.link.poll(&mut self.app, &self.st, &Device::default(), &LiveAll::default(), self.now, &mut out);
            }
        }
        answer(out.0)
    }
}

// ---- The satellites ----

/// CelesTrak's six of Ferrite's own tests: as the oracle's elements, and as Ferrite's.
fn six() -> Vec<(sgp4::Elements, Sat)> {
    let list: Vec<sgp4::Elements> = serde_json::from_str(OMM).unwrap();
    list.into_iter()
        .enumerate()
        .map(|(k, g)| {
            let ts = g.datetime.and_utc();
            let a = |d: f64| (d * 1e7).round() as u32;
            let el = Elements {
                epoch: ts.timestamp() as u32 - Y2000,
                epoch_ms: ts.timestamp_subsec_millis() as u16,
                incl: a(g.inclination),
                raan: a(g.right_ascension),
                argp: a(g.argument_of_perigee),
                ma: a(g.mean_anomaly),
                ecc: (g.eccentricity * 1e7).round() as u32,
                n: (g.mean_motion * 1e8).round() as u32,
                bstar: F32::new(g.drag_term as f32),
            };
            let mut s = Sat { id: g.norad_id as u32, el, ntp: 2, ..Sat::default() };
            let n = format!("SAT-{}", k + 1);
            s.name[..n.len()].copy_from_slice(n.as_bytes());
            s.tps[0] = Transponder { up: 14_585_000, down: 43_780_000, tone: 670, arm: 744, kind: Kind::Voice };
            s.tps[1] = Transponder { up: 0, down: 43_510_000, tone: 0, arm: 0, kind: Kind::Beacon };
            (g, s)
        })
        .collect()
}

fn sats() -> Vec<Sat> {
    six().into_iter().map(|x| x.1).collect()
}

/// The latest epoch.
fn t0() -> u32 {
    sats().iter().map(|s| s.el.epoch_unix()).max().unwrap()
}

/// Made-up places: both hemispheres, either side of the date line, near both poles, on the equator.
const PLACES: [(f64, f64, i16); 8] = [
    (45.0, -100.0, 400),
    (-33.0, 20.0, 50),
    (12.5, 179.98, 0),
    (-17.0, -179.97, 20),
    (88.5, 60.0, 0),
    (-84.0, -120.0, 2800),
    (0.0, 0.0, 0),
    (62.0, 140.0, 900),
];
const DAYS: [u32; 5] = [0, 1, 4, 8, 13];

/// The f64 reference (Ferrite's oracle.rs).
struct Oracle {
    c: sgp4::Constants,
    epoch: f64,
    lat: f64,
    lon: f64,
    obs: [f64; 3],
}

impl Oracle {
    fn new(g: &sgp4::Elements, (lat, lon, alt): (f64, f64, i16)) -> Oracle {
        let ts = g.datetime.and_utc();
        let epoch = ts.timestamp() as f64 + ts.timestamp_subsec_nanos() as f64 * 1e-9;
        let (a, e2) = (6378.137, 6.69437999014e-3);
        let (la, lo) = (lat.to_radians(), lon.to_radians());
        let n = a / (1.0 - e2 * la.sin().powi(2)).sqrt();
        let h = alt as f64 / 1000.0;
        let obs = [(n + h) * la.cos() * lo.cos(), (n + h) * la.cos() * lo.sin(), (n * (1.0 - e2) + h) * la.sin()];
        Oracle { c: sgp4::Constants::from_elements(g).unwrap(), epoch, lat: la, lon: lo, obs }
    }

    /// Azimuth, elevation (degrees), range rate (km/s).
    fn look(&self, unix: u32) -> (f64, f64, f64) {
        let p = self.c.propagate(sgp4::MinutesSinceEpoch((unix as f64 - self.epoch) / 60.0)).unwrap();
        let th = sgp4::iau_epoch_to_sidereal_time((unix as f64 - 946_728_000.0) / 86_400.0 / 365.25);
        let (st, ct) = th.sin_cos();
        let (w, r, v) = (7.2921159e-5, p.position, p.velocity);
        let (x, y) = (ct * r[0] + st * r[1], -st * r[0] + ct * r[1]);
        let (vx, vy) = (ct * v[0] + st * v[1] + w * y, -st * v[0] + ct * v[1] - w * x);
        let d = [x - self.obs[0], y - self.obs[1], r[2] - self.obs[2]];
        let range = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        let rate = (d[0] * vx + d[1] * vy + d[2] * v[2]) / range;
        let (sl, cl, so, co) = (self.lat.sin(), self.lat.cos(), self.lon.sin(), self.lon.cos());
        let s = sl * co * d[0] + sl * so * d[1] - cl * d[2];
        let e = -so * d[0] + co * d[1];
        let z = cl * co * d[0] + cl * so * d[1] + sl * d[2];
        (e.atan2(-s).to_degrees().rem_euclid(360.0), z.atan2((s * s + e * e).sqrt()).to_degrees(), rate)
    }

    /// The second it passes the horizon, near `t`.
    fn edge(&self, t: u32, rising: bool) -> u32 {
        (t - 240..t + 240).filter(|&t| (self.look(t).1 >= 0.0) == rising && (self.look(t - 1).1 >= 0.0) != rising).min_by_key(|x| x.abs_diff(t)).unwrap_or(0)
    }
}

/// The angle between two directions.
fn apart(a: (f64, f64), b: (f64, f64)) -> f64 {
    let v = |(az, el): (f64, f64)| {
        let (az, el) = (az.to_radians(), el.to_radians());
        [el.cos() * az.cos(), el.cos() * az.sin(), el.sin()]
    };
    let (p, q) = (v(a), v(b));
    (p[0] * q[0] + p[1] * q[1] + p[2] * q[2]).clamp(-1.0, 1.0).acos().to_degrees()
}

const C_KM_S: f64 = 299_792.458;

// ---- The records ----

/// The link's rules for the records and the info are Ferrite's: anything written to both, the same answers, the same list.
#[test]
fn the_records_as_ferrites() {
    let (mut r, mut f) = (Radio::new(), Ferrite::new());
    let list: Vec<Vec<u8>> = sats().iter().map(enc).collect();
    let mut s = 0x2545_F491u32;
    let mut rnd = move |n: usize| {
        (s ^= s << 13, s ^= s >> 17, s ^= s << 5);
        s as usize % n
    };
    assert_eq!(r.read(), (vec![], vec![]));
    for k in 0..4_000 {
        let mut p = vec![if rnd(6) == 0 { what::SAT_INFO } else { what::SAT }];
        for _ in 0..1 + rnd(4) {
            let idx = [rnd(32), rnd(4), 31, 32, ADD as usize, 0][rnd(6)] as u16;
            let mut b = if p[0] == what::SAT { list[rnd(6)].clone() } else { INFO.encode().to_vec() };
            match rnd(8) {
                0 => b.clear(),
                1 => b.truncate(rnd(b.len())),
                2 | 3 => {
                    let i = rnd(b.len());
                    b[i] = rnd(256) as u8;
                }
                4 => b[rnd(16)] = 0,
                _ => {}
            }
            if idx == ADD && rnd(3) > 0 {
                b.clear();
            }
            p.extend(rec(idx, &b));
        }
        p.truncate(p.len().min(MAX_PAYLOAD));
        if rnd(40) == 0 {
            p.truncate(1 + rnd(p.len()));
        }
        assert_eq!(r.ask(msg::WRITE_MANY, &p), f.ask(msg::WRITE_MANY, &p), "write {k}: {p:02x?}");
        if rnd(3) == 0 {
            r.run(rnd(4) as u32 * 900);
        }
        for (w, n) in [(what::SAT, 32), (what::SAT_INFO, 1)] {
            if rnd(3) == 0 {
                assert_eq!(records(&mut |t, p| r.ask(t, p), w, n), records(&mut |t, p| f.ask(t, p), w, n), "after write {k}");
            }
        }
    }
    // and after a restart
    r.run(3_000);
    r.app.unmount();
    let mut r = Radio::on(r.spi.copy());
    assert_eq!(r.read(), (records(&mut |t, p| f.ask(t, p), what::SAT, 32), records(&mut |t, p| f.ask(t, p), what::SAT_INFO, 1)));
}

/// Console's own file, made into records by its own code, written as it writes them, and read back.
#[test]
fn consoles_list() {
    let file = console::parse(FILE).unwrap();
    assert!(file.sats.len() >= 5, "{:?}", file.skipped);
    let recs: Vec<Vec<u8>> = file.sats.iter().map(|s| s.record.clone()).collect();
    let info = console::info_record(Some(-12), file.built, file.built + 100);
    let mut r = Radio::new();
    for f in sync(&recs, &info) {
        assert_eq!(r.ask(msg::WRITE_MANY, &f).0, 0);
    }
    let (got, i) = r.read();
    assert_eq!(got, recs.iter().cloned().enumerate().map(|(k, r)| (k as u16, r)).collect::<Vec<_>>());
    assert_eq!(i, [(0, info.clone())]);
    // the place its declination is for (LINK-66): the one set by hand, none without one
    let at = |r: &mut Radio| {
        let (s, b) = r.ask(msg::READ, &[what::RADIO, 0, 0, 0, 0, 64]);
        assert_eq!((s, b[4]), (0, 0), "no fix");
        [6, 10].map(|k| i32::from_le_bytes(b[k..k + 4].try_into().unwrap()))
    };
    assert_eq!(at(&mut r), [0, 0]);
    r.place((-17.0, -179.97, 20));
    assert_eq!(at(&mut r), [-170_000_000, -1_799_700_000]);
    let i = console::info_of(&i[0].1).unwrap();
    assert!(!console::sync_due(file.built, true, Some(i), file.built + 200), "nothing more to write");
    // written again, nothing is written
    let n = r.spi.sat_ops();
    assert_eq!(console::refresh(FILE, &recs).unwrap(), recs);
    for (k, x) in recs.iter().enumerate() {
        r.ask(msg::WRITE_MANY, &[vec![what::SAT], rec(k as u16, x)].concat());
    }
    r.ask(msg::WRITE_MANY, &[vec![what::SAT_INFO], rec(0, &info)].concat());
    assert_eq!(r.spi.sat_ops(), n);
}

/// A full list: 32 satellites with four transponders each go in; a list too big is refused with its reason, and the old one
/// stays when it wasn't finished.
#[test]
fn a_full_list() {
    let mut list = vec![];
    for k in 0..32u32 {
        let mut s = sats()[k as usize % 6];
        (s.id, s.ntp) = (1000 + k, 4);
        (s.tps[2], s.tps[3]) = (s.tps[0], s.tps[0]);
        list.push(s);
    }
    let mut r = Radio::new();
    r.load(&list);
    assert_eq!(r.read().0.len(), 32);
    let small = r.read();
    list.iter_mut().for_each(|s| (s.ntp, s.tps[4]) = (5, s.tps[0]));
    let mut last = (0, vec![]);
    for f in sync(&list.iter().map(enc).collect::<Vec<_>>(), &INFO.encode()) {
        last = r.ask(msg::WRITE_MANY, &f);
        if last.0 != 0 {
            break;
        }
    }
    assert_eq!((last.0, String::from_utf8_lossy(&last.1[1..]).as_ref()), (Status::Invalid as u8, "no room: fewer satellites or transponders"));
    // the power off before anything else: the list before
    let mut r = Radio::on(r.spi.copy());
    assert_eq!(r.read(), small);
}

/// A power cut at any write of a sync: the old list with its info, or the new one with its.
#[test]
fn a_power_cut() {
    let all = sats();
    let (a, b): (Vec<Vec<u8>>, Vec<Vec<u8>>) = (all[..4].iter().map(enc).collect(), all[2..].iter().rev().map(enc).collect());
    let (ia, ib) = (INFO.encode(), Info { stamp: INFO.stamp + 9, ..INFO }.encode());
    let mut r = Radio::new();
    let state = |r: &mut Radio, l: &[Vec<u8>], i: &[u8]| {
        sync(l, i).iter().for_each(|f| assert_eq!(r.ask(msg::WRITE_MANY, f).0, 0));
        r.read()
    };
    let blank = r.spi.copy();
    let (sa, first) = { let n = r.spi.0.borrow().ops; let s = state(&mut r, &a, &ia); let k = r.spi.0.borrow().ops - n; (s, k) };
    let old = r.spi.copy();
    let mut two = Radio::on(old.copy());
    let n = two.spi.0.borrow().ops;
    let sb = state(&mut two, &b, &ib);
    let second = two.spi.0.borrow().ops - n;
    assert!(first >= 6 && second >= 6 && sa != sb);
    let mut seen = [0; 3];
    for (from, before, l, i, n) in [(&blank, &(vec![], vec![]), &a, &ia, first), (&old, &sa, &b, &ib, second)] {
        for cut in 0..=n {
            let mut r = Radio::on(from.copy());
            r.spi.cut_in(Some(cut));
            sync(l, i).iter().for_each(|f| drop(r.ask(msg::WRITE_MANY, f)));
            r.spi.cut_in(None);
            let mut r = Radio::on(r.spi.copy());
            let got = r.read();
            let new = if std::ptr::eq(from, &blank) { &sa } else { &sb };
            assert!(got == *before || got == *new, "cut at {cut} of {n}");
            seen[if got == *new { 1 } else { 0 }] += 1;
            assert!(cut < n || got == *new);
            // and it can be written again
            sync(l, i).iter().for_each(|f| assert_eq!(r.ask(msg::WRITE_MANY, f).0, 0));
            assert_eq!(r.read(), *new);
            seen[2] += 1;
        }
    }
    assert!(seen[0] > 10 && seen[1] >= 2, "{seen:?}");
}

/// Something else in the satellites' place: never written over.
#[test]
fn a_place_that_isnt_free() {
    let spi = Spi::default();
    spi.0.borrow_mut().sectors.insert(0x0E_F000, { let mut s = vec![0xFF; 4096]; s[2000] = 0x55; s });
    let mut r = Radio::on(spi);
    let (s, why) = r.ask(msg::WRITE_MANY, &sync(&[enc(&sats()[0])], &INFO.encode())[0]);
    assert_eq!((s, String::from_utf8_lossy(&why[1..]).as_ref()), (Status::Invalid as u8, "the satellites' place in the flash isn't free"));
    r.open();
    r.run(5_000);
    assert_eq!(r.spi.sat_ops(), 0);
}

// ---- The passes ----

fn plan(list: &[Sat], obs: Observer, t: u32, min_el: u8) -> Vec<Pass> {
    let mut p = Plan::new();
    p.restart(t, 1, Some(obs));
    p.min_el = min_el;
    while !p.step(&List(list), 500) {}
    p.list().to_vec()
}

fn observer((lat, lon, alt): (f64, f64, i16)) -> Observer {
    Observer::new((lat * 1e7) as i32, (lon * 1e7) as i32, alt as i32)
}

/// Every pass of the day is the one Ferrite's Plan has, to the second; against the f64 reference: the rise, the set, the
/// highest point and the two azimuths.
#[test]
fn the_passes() {
    let all = six();
    let list = sats();
    let (mut n, mut rise, mut set, mut top, mut az) = (0, 0, 0, 0f64, 0f64);
    for at in PLACES {
        let o: Vec<Oracle> = all.iter().map(|(g, _)| Oracle::new(g, at)).collect();
        for day in DAYS {
            let t = t0() + day * 86_400;
            let mut r = Radio::with(&list, at, t);
            let got = r.predict();
            let from = r.utc();
            // (the scan starts at the second the list was opened: within two of ours now)
            let same = (from - 60..=from).any(|t| plan(&list, observer(at), t, 10) == got);
            assert!(same, "{at:?} day {day}");
            for p in &got {
                let o = &o[p.sat as usize];
                rise = rise.max(o.edge(p.aos, true).abs_diff(p.aos));
                set = set.max(o.edge(p.los(), false).abs_diff(p.los()));
                let t = p.aos + p.tmax as u32;
                let best = (t - 30..=t + 30).map(|t| o.look(t).1).fold(0.0, f64::max);
                top = top.max((best - p.max_el as f64).abs());
                for (t, a) in [(p.aos, p.aos_az), (p.los(), p.los_az)] {
                    let d = (o.look(t).0 - a as f64 * 2.0).rem_euclid(360.0);
                    az = az.max(d.min(360.0 - d));
                }
                n += 1;
            }
        }
    }
    println!("{n} passes: rise within {rise} s, set within {set} s, highest point within {top:.2} degrees (whole degrees shown), azimuths within {az:.2} (kept in steps of 2)");
    assert!(n > 500 && rise <= 10 && set <= 10 && top <= 0.75 && az <= 1.6);
}

/// Where it is and its Doppler, over two weeks for every observer, with the radio's own code (Ferrite's Tracker).
#[test]
fn the_places() {
    let (mut deg, mut hz, mut n) = (0f64, 0f64, 0);
    for (g, s) in six() {
        for at in PLACES {
            let (o, tr) = (Oracle::new(&g, at), Tracker::new(&s.el, observer(at)).unwrap());
            for t in (s.el.epoch_unix()..s.el.epoch_unix() + 14 * 86_400).step_by(10) {
                let l = tr.look(t).unwrap();
                if l.el > -1.0 {
                    let (a, e, rate) = o.look(t);
                    if e > 0.0 {
                        deg = deg.max(apart((a, e), (l.az as f64, l.el as f64)));
                        hz = hz.max((l.rate as f64 - rate).abs() / C_KM_S * 437.8e6);
                        n += 1;
                    }
                }
            }
        }
    }
    println!("{n} places above the horizon: within {deg:.3} degrees and {hz:.1} Hz at 437.8 MHz");
    assert!(n > 100_000 && deg < 0.5 && hz < 100.0);
}
// ---- A pass ----

/// One satellite of the six, a place and a time `before` seconds before its highest pass of a day; the pass.
fn near(k: usize, at: (f64, f64, i16), day: u32, before: u32) -> (Vec<Sat>, u32, Pass) {
    let one = vec![sats()[k]];
    let p = *plan(&one, observer(at), t0() + day * 86_400, 10).iter().max_by_key(|p| p.max_el).expect("a pass");
    (one, p.aos - before, p)
}

/// The pass's page from before the rise to after the set, each second: where it is, and the slot on the downlink as Doppler has
/// it (never more than a kilohertz off), against the f64 reference. Then the next pass; and EXIT gives the slot back.
#[test]
fn a_pass_from_rise_to_set() {
    let (mut worst, mut off, mut deg, mut tunes) = (0f64, 0u32, 0f64, 0);
    for k in 0..6 {
        // (not every one of them comes over the poles)
        let at = *PLACES.iter().cycle().skip(k + 2).find(|&&at| !plan(&[sats()[k]], observer(at), t0() + 3 * 86_400, 10).is_empty()).unwrap();
        let (one, t, p) = near(k, at, 3, 90);
        let o = Oracle::new(&six()[k].0, at);
        let mut r = Radio::with(&one, at, t);
        let (own, other) = (r.app.slot(0), r.app.slot(1));
        r.predict();
        assert_eq!(r.app.slot(0), own, "the list leaves the slot");
        r.tap(Key::Menu);
        r.run(200);
        assert_eq!(r.app.screen(), Screen::SatPass);
        assert!(r.app.sat_on());
        let s = r.view().screen.unwrap();
        assert_eq!((s.id.as_str(), s.title.as_bytes()), ("SatPass", one[0].name()), "the satellite's name in the bar");
        let mut was = r.app.slot(0).f;
        let mut last = r.utc();
        while r.utc() < p.los() {
            r.tick(100);
            let now = r.utc();
            if now == last {
                continue;
            }
            last = now;
            r.run(60);
            let (az, el, down, up) = r.app.sat_seen();
            let (a, e, rate) = o.look(now.max(p.aos));
            if now > p.aos {
                deg = deg.max((el as f64 - e).abs()); // (whole degrees, cut)
                if e < 80.0 {
                    let d = (az as f64 - a).rem_euclid(360.0);
                    assert!(d.min(360.0 - d) < 0.5 + 0.25 / e.to_radians().cos(), "azimuth {az} for {a:.2} at {e:.1}");
                }
            }
            // in 10 Hz
            let (d, u) = (43_780_000.0 * (1.0 - rate / C_KM_S), 14_585_000.0 * (1.0 + rate / C_KM_S));
            worst = worst.max((down as f64 - d).abs()).max((up as f64 - u).abs());
            let s = r.app.slot(0);
            off = off.max(s.f.abs_diff(down));
            assert_eq!((s.split, s.offset, s.mode, s.rx_tone, s.power), (true, up as i32, 0, 0, 0));
            tunes += (s.f != was) as u32;
            was = s.f;
            assert_eq!(r.app.slot(1), other);
        }
        // the satellite's next pass, once it has set for a while
        r.clock(p.los() + 40);
        r.finish();
        r.run(2_000);
        assert!(r.app.sat_on());
        let next = plan(&one, observer(at), p.los() + 40, 10)[0];
        assert!(r.words().contains("Rises in"), "{:?} {next:?}", r.words());
        r.tap(Key::Exit);
        r.tick(20);
        assert_eq!((r.app.screen(), r.app.sat_on(), r.app.slot(0)), (Screen::Sats, false, own));
    }
    println!("tracking: the frequencies within {:.0} Hz of the reference, the receiver within {:.0} Hz of them, {tunes} retunes in 6 passes; the elevation within {deg:.2} degrees (whole degrees shown)", worst * 10.0, off as f64 * 10.0);
    assert!(worst <= 10.0 && off < 100 && deg < 1.25);
}

/// The slot is only lent: what is stored meanwhile is the slot as it was, with its mute and off.
#[test]
fn the_slot_is_as_it_was() {
    let (one, t, _) = near(0, PLACES[0], 1, 60);
    let mut r = Radio::with(&one, PLACES[0], t);
    r.app.set_freq(0, 14_512_500);
    r.run(30_000);
    let own = r.app.slot(0);
    r.predict();
    r.tap(Key::Menu);
    r.run(60_000);
    assert_ne!(r.app.slot(0).f, own.f);
    // the power off here
    r.app.unmount();
    let s = Radio::on(r.spi.copy());
    assert_eq!(s.app.slot(0).f, own.f);
    assert!(!s.app.sat_on());
}

/// The trim, the transponder, the power and Doppler's side: used at once, kept by the satellite's number, there after a restart
/// and after Console writes the list again.
#[test]
fn the_choices() {
    let (one, t, _) = near(0, PLACES[0], 1, 60);
    let mut r = Radio::with(&one, PLACES[0], t);
    r.predict();
    r.tap(Key::Menu);
    r.run(200);
    let (_, _, down, up) = r.app.sat_seen();
    for _ in 0..3 {
        r.tap(Key::Up);
    }
    r.run(100);
    let s = r.app.sat_seen();
    assert_eq!((s.2 - down, s.3), (30, up), "300 Hz up, the uplink as it was");
    assert_eq!(r.app.slot(0).f, s.2, "tuned at once");
    r.hold(Key::Digit(2));
    r.tap(Key::Digit(2));
    r.run(200);
    let s = r.app.slot(0);
    assert!(s.f.abs_diff(43_510_030) < 1_100, "{}", s.f);
    assert_eq!((s.offset, s.power), (0, 1));
    r.tap(Key::Digit(5));
    r.hold(Key::Menu);
    assert_eq!(r.app.screen(), Screen::SatOpts);
    r.tap(Key::Menu); // the 70 cm side only
    let n = r.spi.sat_ops();
    r.run(1_500);
    assert_eq!(r.spi.sat_ops(), n, "not written while it is being turned");
    r.run(1_500);
    assert_eq!(r.spi.sat_ops(), n + 1);
    let v = r.words();
    for w in ["70 cm only", "Mid", "Half", "2 Beacon", "+0.3kHz", "10°"] {
        assert!(v.contains(w), "{w}: {v}");
    }
    r.app.unmount();
    let mut again = Radio::on(r.spi.copy());
    again.load(&[sats()[3], one[0]]);
    again.app.unmount();
    let mut r = Radio::on(again.spi.copy());
    r.place(PLACES[0]);
    r.clock(t);
    r.predict();
    // (its page: the list has two now)
    r.tap(Key::Star);
    while !r.words().contains("SAT-1") {
        r.tap(Key::Star);
    }
    r.tap(Key::Menu);
    r.run(200);
    r.hold(Key::Menu);
    let v = r.words();
    assert!(v.contains("70 cm only") && v.contains("2 Beacon") && v.contains("+0.3kHz") && v.contains("Mid"), "{v}");
}

/// PTT on a pass: off as this version is. As if it had been tried: the uplink worked out before the key-up, the arming tone on a
/// pass's first, nothing retuned while keyed, the same band checks as anywhere, and a receive-only transponder says so.
#[test]
fn transmitting() {
    let at = PLACES[0];
    let (mut one, t, p) = near(0, at, 1, 30);
    one[0].tps[2] = Transponder { up: 14_790_000, down: 43_780_000, tone: 0, arm: 0, kind: Kind::Voice };
    one[0].ntp = 3;
    let mut r = Radio::with(&one, at, t);
    r.predict();
    // the page just opened, the slot still its own: PTT keys nothing
    r.app.key(Ev::Down(Key::Menu));
    r.app.key(Ev::Short(Key::Menu));
    r.app.key(Ev::Up(Key::Menu));
    assert!(r.app.screen() == Screen::SatPass && !r.app.sat_on());
    assert!(!r.ptt());
    assert_eq!(r.toast(), ("Disabled".into(), "the slot isn't on it yet".into()));
    r.app.key(Ev::Up(Key::Ptt));
    r.run(60_000);
    assert!(!r.ptt(), "off");
    assert_eq!(r.toast(), ("Disabled".into(), "uplinks: not tried yet".into()));
    r.app.key(Ev::Up(Key::Ptt));
    r.run(9_000);
    // so on every page over a pass
    for (k, hold, s) in [(Key::Digit(0), false, Screen::SatPoint), (Key::Hash, false, Screen::SatAlarm), (Key::Menu, true, Screen::SatOpts)] {
        if hold { r.hold(k) } else { r.tap(k) }
        r.run(200);
        assert_eq!(r.app.screen(), s);
        assert!(!r.ptt(), "{s:?}");
        r.app.key(Ev::Up(Key::Ptt));
        r.run(9_000);
        r.tap(if s == Screen::SatPoint { Key::Digit(0) } else { Key::Exit });
        r.run(200);
        assert_eq!(r.app.screen(), Screen::SatPass, "{s:?}");
    }
    r.app.set_sat_tx(true);
    let (_, _, _, up) = r.app.sat_seen();
    assert_eq!(r.app.slot(0).tone, 744, "the arming tone first");
    assert!(r.ptt());
    assert_eq!(r.app.screen(), Screen::Tx);
    let s = r.app.slot(0);
    assert_eq!((s.tx_f(), s.tone, s.power), (up, 744, 0));
    assert!(up.abs_diff(14_585_000) < 400 && up != 14_585_000);
    let x = r.app.tx_extras();
    assert!(x.end_tone == 0 && !x.tail_tx);
    r.live.tx_state = 1;
    for _ in 0..100 {
        r.run(100);
        assert_eq!(r.app.slot(0), s, "nothing moves while keyed");
    }
    r.app.key(Ev::Up(Key::Ptt));
    r.live.tx_state = 0;
    r.run(1_500);
    let after = r.app.slot(0);
    assert_eq!(after.tone, 670, "armed: the access tone");
    assert_eq!(after.tx_f(), r.app.sat_seen().3);
    // a transponder with its uplink outside the region's band (the UK's 2 m ends at 146): refused as any slot is
    r.tap(Key::Digit(3));
    r.run(300);
    assert_eq!(r.app.slot(0).tx_f(), r.app.sat_seen().3);
    assert!(!r.ptt());
    assert_eq!(r.toast().0, "Out of band", "{:?}", r.words());
    r.app.key(Ev::Up(Key::Ptt));
    r.run(9_000);
    // receive only
    r.tap(Key::Digit(2));
    r.run(300);
    assert!(!r.ptt());
    assert_eq!(r.toast(), ("Receive only".into(), "this transponder".into()));
    r.app.key(Ev::Up(Key::Ptt));
    // in the list nothing is a satellite's: PTT is the slot's own
    r.tap(Key::Exit);
    r.run(300);
    assert!(r.app.sat_passes().iter().any(|q| q.aos == p.aos) && !r.app.sat_on());
}

/// The alarm: its box, its toast at the lead before the rise with the light on, MENU on that opens the pass, gone at the set. A
/// clock put right moves it to where the pass is.
#[test]
fn the_alarm() {
    let at = PLACES[1];
    let (one, t, p) = near(1, at, 2, 3_000);
    let mut r = Radio::with(&one, at, t);
    r.predict();
    r.tap(Key::Hash);
    assert_eq!(r.app.screen(), Screen::SatAlarm);
    assert!(r.words().contains("5 min"), "{}", r.words());
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Sats);
    assert_eq!(r.app.sat_alarm().unwrap().aos, p.aos);
    r.tap(Key::Exit);
    r.hold(Key::Exit);
    r.clock(p.aos - 302);
    r.run(1_500);
    assert_eq!(r.app.sat_alarm().unwrap().aos, p.aos, "looked for again: the clock was set");
    assert_eq!(r.toast().0, "");
    r.run(2_000);
    let (head, body) = r.toast();
    assert_eq!(head, "SAT-2 5 min");
    assert!(body.starts_with(&format!("{}°, rises ", p.max_el)), "{body}");
    r.tap(Key::Menu);
    r.run(300);
    assert_eq!(r.app.screen(), Screen::SatPass);
    assert!(r.app.sat_on());
    r.clock(p.los() + 1);
    r.run(1_500);
    assert!(r.app.sat_alarm().is_none());
    // Off in the box takes one away
    r.tap(Key::Exit);
    r.finish();
    r.tap(Key::Hash);
    r.tap(Key::Menu);
    assert!(r.app.sat_alarm().is_some());
    r.tap(Key::Hash);
    r.tap(Key::Digit(5));
    r.tap(Key::Menu);
    assert!(r.app.sat_alarm().is_none());
}

/// Nothing to show, each for its reason, as Ferrite says it; and what the list shows once there is.
#[test]
fn what_the_list_says() {
    let mut r = Radio::new();
    r.open();
    r.run(100);
    let v = r.words();
    assert!(v.contains("No satellites") && v.contains("Load them from Console"), "{v}");
    r.load(&sats());
    r.run(100);
    assert!(r.words().contains("No clock yet"), "{}", r.words());
    r.clock(t0() + 40 * 86_400);
    r.run(1_100);
    assert!(r.words().contains("No position"), "{}", r.words());
    r.place(PLACES[0]);
    r.run(1_100);
    assert!(r.words().contains("Predicting"), "{}", r.words());
    r.finish();
    r.run(100);
    let v = r.words();
    assert!(v.contains(&format!("{} passes in 24 h", r.app.sat_passes().len())), "{v}");
    assert!(v.contains("Elements 40 d") || v.contains("Elements 41 d"), "{v}");
    // * lists the selected one's alone, then each in turn, then all
    let n = r.app.sat_passes().len();
    r.tap(Key::Star);
    assert!(r.words().contains("passes") && !r.words().contains(&format!("{n} passes in 24 h")));
    r.tap(Key::Exit);
    assert!(r.words().contains(&format!("{n} passes in 24 h")));
    // slot C while APRS mode has it stays APRS mode's
    r.tap(Key::Exit);
    assert_ne!(r.app.screen(), Screen::Sats);
}

/// Pages pressed at random from the list on: nothing breaks, and the slot is as it was when they are closed.
#[test]
fn any_keys() {
    let mut s = 0x9E37_79B9u32;
    let mut rnd = move |n: u32| {
        (s ^= s << 13, s ^= s >> 17, s ^= s << 5);
        s % n
    };
    let mut r = Radio::with(&sats(), PLACES[2], t0() + 86_400);
    r.run(20_000);
    let own = r.app.slot(0);
    for round in 0..40 {
        r.predict();
        for _ in 0..60 {
            let k = [Key::Up, Key::Down, Key::Menu, Key::Exit, Key::Star, Key::Hash, Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(5), Key::Digit(9)][rnd(12) as usize];
            if !matches!(r.app.screen(), Screen::Sats | Screen::SatPass | Screen::SatPoint | Screen::SatOpts | Screen::SatAlarm) || r.app.screen() == Screen::Sats && k == Key::Exit {
                r.open();
            }
            // (# held is the keys' lock)
            if rnd(6) == 0 && k != Key::Hash { r.hold(k) } else { r.tap(k) }
            r.run(rnd(1_500));
            if rnd(30) == 0 {
                let t = r.utc() + rnd(20_000);
                r.clock(t);
            }
            if rnd(10) == 0 {
                r.words();
            }
        }
        r.hold(Key::Exit);
        r.run(3_000);
        assert_eq!(r.app.slot(0), own, "round {round}, {:?}", r.app.screen());
    }
}
