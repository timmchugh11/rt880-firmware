//! Power lost in the middle of a write, as a chip has it: a program with some of its bytes in, an erase that stopped anywhere: not
//! begun, some of the sector done, or all of it noise. What was, or what was to be: never something between.
use ferrite_app_c::chan::{Channel, FLAG_APRS};
use ferrite_app_c::data::ZoneCfg;
use ferrite_app_c::settings::Settings;
use ferrite_app_c::slot::{SlotCfg, STEP_833};
use ferrite_core_c::link::{build, msg, parse, what, MAX_WIRE, ADD};
use rt880_app::events::Digits;
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::store::{Done, Flash, Mounted, DC, DC_REC, DECODED, FAULT, MESSAGES, SECTOR};
use rt880_app::{App, Live};
use std::cell::RefCell;
use std::rc::Rc;

const START: u32 = 0x0D_2000;
const END: u32 = 0x10_0000;

/// The channels' positions, the range presets and their skips; the waypoints; the store's sectors and the logs; what APRS keeps and what
/// the decoders heard. (Between the last two the name fonts.)
fn ours(a: u32) -> bool {
    (START..0x0D_6000).contains(&a) || (0x0D_8000..0x0F_4000).contains(&a) || (0x0F_C000..END).contains(&a)
}

/// How far an erase came when the power went.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Erase {
    Not,
    /// The sector's start is as it was, the rest erased; and the other way round.
    Tail,
    Head,
    /// A chip programs every cell to 0 before it erases them: that far, and somewhere on the way back.
    Zero,
    Noise,
}
const ERASES: [Erase; 5] = [Erase::Not, Erase::Tail, Erase::Head, Erase::Zero, Erase::Noise];

struct Chip {
    mem: Vec<u8>,
    ops: u32,
    cut: Option<u32>,
    how: Erase,
    /// Reads of what APRS keeps, and the one of them the bus slips in: one bit of it wrong.
    kept: u32,
    slip: Option<u32>,
    /// How many bytes a program got in when the power went (None: half of them).
    part: Option<usize>,
}

#[derive(Clone)]
struct Spi(Rc<RefCell<Chip>>);

impl Spi {
    fn new() -> Spi {
        Spi(Rc::new(RefCell::new(Chip { mem: vec![0xFF; (END - START) as usize], ops: 0, cut: None, how: Erase::Not, part: None, kept: 0, slip: None })))
    }

    fn copy(&self) -> Spi {
        let c = self.0.borrow();
        Spi(Rc::new(RefCell::new(Chip { mem: c.mem.clone(), ops: 0, cut: None, how: Erase::Not, part: None, kept: 0, slip: None })))
    }

    /// The power goes in the write after the next `n`.
    fn cut(&self, n: u32, how: Erase) {
        let mut c = self.0.borrow_mut();
        (c.cut, c.how) = (Some(c.ops + n), how);
    }

    /// Power again; whether it had gone.
    fn on(&self) -> bool {
        let mut c = self.0.borrow_mut();
        let was = c.cut.is_some_and(|n| c.ops > n);
        c.cut = None;
        was
    }

    /// One more write: Some(true) it is done, None it is the one the power goes in, Some(false) after that.
    fn op(&self) -> Option<bool> {
        let mut c = self.0.borrow_mut();
        c.ops += 1;
        match c.cut {
            Some(n) if c.ops == n + 1 => None,
            Some(n) => Some(c.ops <= n),
            None => Some(true),
        }
    }
}

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        let mut c = self.0.borrow_mut();
        for (k, d) in b.iter_mut().enumerate() {
            *d = (a + k as u32).checked_sub(START).and_then(|o| c.mem.get(o as usize)).map_or(0x5A, |x| *x);
        }
        if (0x0F_C000..END).contains(&a) {
            if c.slip == Some(c.kept) {
                let k = c.kept as usize;
                b[k % b.len()] ^= 1 << (k % 8);
            }
            c.kept += 1;
        }
    }

    fn erase(&mut self, a: u32) -> Done {
        assert!(a % SECTOR == 0 && ours(a));
        let done = self.op();
        let mut c = self.0.borrow_mut();
        let (o, how) = ((a - START) as usize, c.how);
        let s = &mut c.mem[o..o + SECTOR as usize];
        match (done, how) {
            (Some(true), _) => s.fill(0xFF),
            (None, Erase::Tail) => s[64..].fill(0xFF),
            (None, Erase::Head) => s[..64].fill(0xFF),
            (None, Erase::Zero) => s.fill(0),
            (None, Erase::Noise) => s.iter_mut().enumerate().for_each(|(k, x)| *x = ((k as u32 + 1).wrapping_mul(0x9E37_79B9) >> 13) as u8),
            _ => {}
        }
        if done == Some(true) { Ok(()) } else { Err(FAULT) }
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert!(ours(a) && a / 256 == (a + d.len() as u32 - 1) / 256);
        let done = self.op();
        let mut c = self.0.borrow_mut();
        let n = match done {
            Some(true) => d.len(),
            None => c.part.map_or(d.len() / 2, |p| p.min(d.len())),
            _ => 0,
        };
        let o = (a - START) as usize;
        c.mem[o..o + n].iter_mut().zip(d).for_each(|(m, x)| *m &= x);
        if done == Some(true) && c.mem[o..o + n] == *d { Ok(()) } else { Err(FAULT) }
    }
}

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn start(spi: &Spi) -> (App, Mounted) {
    let mut app = App::new();
    let how = app.mount(Box::leak(Box::new(spi.clone())));
    app.tick(5_000, &Live::new());
    a_receiver(&mut app);
    (app, how)
}

/// A receiver's word (the RT-880G): a radio that never heard one has no waypoints.
fn a_receiver(app: &mut App) {
    let t = "GPTXT,01,01,01,ANTENNA OK";
    app.gps_rx(format!("${t}*{:02X}\r\n", t.bytes().fold(0, |a, b| a ^ b)).as_bytes(), rt880_app::gps::Line::default());
}

fn ask(app: &mut App, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
    let (mut l, mut w, mut out) = (Link::new(), [0u8; MAX_WIRE], Wire(vec![]));
    l.feed(0);
    l.poll(app, &mut out);
    let n = build(ty, 1, p, &mut w).unwrap();
    for &b in &w[..n] {
        l.feed(b);
    }
    l.poll(app, &mut out);
    let n = out.0.iter().position(|&b| b == 0).expect("an answer");
    let f = parse(&mut out.0[..n]).unwrap();
    (f.payload[0], f.payload[1..].to_vec())
}

fn sat(k: u16) -> Vec<u8> {
    const FILE: &str = include_str!("../../../console/tests/e2e/fixtures/satellites/sats.json");
    thread_local!(static SATS: Vec<Vec<u8>> = ferrite_console_core::sats::parse(FILE).unwrap().sats.iter().map(|s| s.record.clone()).collect());
    SATS.with(|s| [&[what::SAT][..], &k.to_le_bytes(), &[s[k as usize].len() as u8], &s[k as usize]].concat())
}

/// Ten seconds: what waits for the flash is written.
fn later(app: &mut App) {
    for _ in 0..100 {
        app.tick(app.now() + 100, &Live::new());
    }
}

/// How many of the first satellites the radio holds.
fn sats(app: &mut App) -> usize {
    (0..4).filter(|&k| {
        let (st, r) = ask(app, msg::READ_MANY, &[what::SAT, k, 0, 1, 0]);
        assert_eq!(st, 0);
        r.len() > 5
    }).count()
}

/// A contact of APRS's, as Console writes one.
fn contact(call: &[u8]) -> Vec<u8> {
    let mut r = [0u8; 23];
    r[..call.len()].copy_from_slice(call);
    r[10..14].copy_from_slice(b"Name");
    [&[what::CONTACT, 0, 0, r.len() as u8][..], &r].concat()
}

/// The second quick message, one's own.
fn quick(t: &[u8]) -> Vec<u8> {
    [&[what::QUICK, 1, 0, 1 + t.len() as u8, 1][..], t].concat()
}

fn contacts(app: &mut App) -> u8 {
    ask(app, msg::USED, &[what::CONTACT]).1[0]
}

/// A waypoint as Console writes one: at `idx` of the list, or one more.
fn waypoint(idx: u16, name: &str) -> Vec<u8> {
    let w = ferrite_console_core::lists::Waypoint { name: name.into(), lat: 10_000_000, lon: 20_000_000, source: "link".into() };
    let r = ferrite_console_core::lists::waypoint_record(Some(&w));
    [&[what::WAYPOINT][..], &idx.to_le_bytes(), &[r.len() as u8], &r].concat()
}

/// Their names, the newest first.
fn waypoints(app: &App) -> Vec<Vec<u8>> {
    let mut l = [0; rt880_app::wps::MANY];
    let n = app.store().waypoints(&mut l);
    l[..n].iter().map(|&i| app.store().waypoint(i).unwrap().name.as_bytes().to_vec()).collect()
}

/// A channel's position (0 east: none), a range preset, a preset's skipped frequencies: as Console writes them.
fn place(num: u16, lon: i32) -> Vec<u8> {
    let r = if lon == 0 { vec![] } else { [454_000_000i32.to_le_bytes(), lon.to_le_bytes()].concat() };
    [&[what::POSITION][..], &num.to_le_bytes(), &[r.len() as u8], &r].concat()
}

fn preset(k: u8, name: &[u8]) -> Vec<u8> {
    let mut r = [0u8; 24];
    r[..name.len()].copy_from_slice(name);
    r[12..16].copy_from_slice(&14_400_000u32.to_le_bytes());
    r[16..20].copy_from_slice(&14_800_000u32.to_le_bytes());
    (r[20], r[21], r[22]) = (10, 1, 1);
    [&[what::PRESET, k, 0, 24][..], &r].concat()
}

fn skips(k: u8, l: &[u32]) -> Vec<u8> {
    let r: Vec<u8> = l.iter().flat_map(|f| f.to_le_bytes()).collect();
    [&[what::PRESET_SKIPS, k, 0, r.len() as u8][..], &r].concat()
}

/// All of these, as Console reads them.
fn places(app: &mut App) -> Vec<Vec<u8>> {
    [(what::POSITION, 24), (what::PRESET, 16), (what::PRESET_SKIPS, 16)].map(|(w, n)| ask(app, msg::READ_MANY, &[w, 0, 0, n, 0]).1).to_vec()
}

/// A pager name's record (DEC-24).
fn pager(k: u8, cap: u32, name: &[u8]) -> Vec<u8> {
    let mut b = [&[what::PAGER_NAME, k, 0, 16][..], &cap.to_le_bytes(), name].concat();
    b.resize(20, 0);
    b
}

fn event(app: &mut App) -> bool {
    let mut d = Digits::new();
    d.digit(0, 5, 43_300_000, app.now());
    app.log_event(d.ended(app.now().wrapping_add(60_000)).unwrap());
    app.tick(app.now() + 10, &Live::new());
    app.store().events_top().1 > 0
}

const PAGE: &[u8] = b"A PAGE THAT IS LONGER THAN THE EVENT IT HAS IN THE LOG: ITS TEXT IS IN THE DECODERS' OWN";

/// A long page heard: its text into the decoders' log, the event into the event log.
fn page(app: &mut App) -> bool {
    let mut d = Digits::new();
    d.digit(2, 5, 43_998_750, app.now());
    let e = d.ended(app.now().wrapping_add(60_000)).unwrap();
    app.store_mut().log_page(&e, 1_234_567, 3, 1, PAGE).is_ok() && page_held(app)
}

fn page_held(app: &App) -> bool {
    let s = app.store();
    let whole = s.events().any(|e| {
        let mut b = Default::default();
        s.page_text(&e, &mut b);
        e.long() && b.as_bytes() == PAGE
    });
    whole
}

/// An aircraft's message as it is kept: a record of the decoders' log.
fn block(app: &mut App) -> bool {
    let mut b = [0x20u8; DC_REC];
    (b[1], b[8]) = (0, 2);
    app.store_mut().log_add(DECODED, &mut b).is_ok()
}

fn message(app: &mut App) -> bool {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let mut o = [0u8; ferrite_app_c::aprs_live::FRAME_MAX];
    let id = app.now();
    let n = Frame::new(a("Q1TST"), a("APRS"), &[], format!(":Q0TEST   :hello{{{id}").as_bytes()).unwrap().write(&mut o).unwrap();
    let was = app.held_messages();
    app.packet(&o[..n]);
    app.tick(app.now() + 10, &Live::new());
    app.held_messages() > was
}

fn cfg(c: ZoneCfg) -> String {
    format!("{:?}", (c.scan_all, c.shown, c.by_distance, c.resume, c.dwell, c.pri))
}

/// What a radio has: its settings (the PIN with them), its channels and zones.
fn all(app: &App) -> (u16, u16, Vec<Vec<u8>>) {
    let s = app.store();
    let mut set = Settings::DEFAULT;
    let mut vals = [0u8; 40];
    s.load_settings(&mut set, &mut vals);
    let mut v = vec![vals.to_vec(), set.callsign.as_bytes().to_vec(), set.pin.to_le_bytes().to_vec(), vec![set.pin_len, set.pin_mode, set.region]];
    v.extend(s.nums().filter_map(|n| s.get(n)).map(|c| format!("{c:?}").into_bytes()));
    v.extend((0..s.zones()).map(|z| [&s.zone_name(z)[..], cfg(s.zone_cfg(z)).as_bytes()].concat()));
    (s.count(), s.zones(), v)
}

/// A radio in use: a callsign, a PIN, channels of its own, a message, an event, satellites, a contact, positions, range presets.
fn used() -> Spi {
    let spi = Spi::new();
    let (mut app, how) = start(&spi);
    assert_eq!(how, Mounted::Made);
    let mut s = Settings::DEFAULT;
    s.set_callsign(b"Q0TEST");
    (s.pin, s.pin_len, s.pin_mode, s.region, s.aprs_mode) = (864_209, 6, 1, 3, true);
    app.set_all(&s);
    app.set_value(Item::Bright, 3);
    app.save_now();
    app.store_mut().delete(0).unwrap();
    app.store_mut().delete(40).unwrap_or(());
    assert!(event(&mut app) && message(&mut app) && page(&mut app) && block(&mut app));
    for k in 0..3 {
        assert_eq!(ask(&mut app, msg::WRITE_MANY, &sat(k)).0, 0);
    }
    assert_eq!(ask(&mut app, msg::WRITE_MANY, &contact(b"Q1TST")).0, 0);
    assert_eq!(ask(&mut app, msg::WRITE_MANY, &quick(b"One's own")).0, 0);
    for k in ["One", "Two", "Three"] {
        assert_eq!(ask(&mut app, msg::WRITE_MANY, &waypoint(ADD, k)).0, 0);
    }
    for p in [place(1, 10_000_000), place(5, 20_000_000), preset(0, b"One"), preset(1, b"Two"), skips(0, &[14_450_000]), skips(1, &[14_500_000, 14_600_000]), pager(0, 1_000, b"One"), pager(1, 1_001, b"Two")] {
        assert_eq!(ask(&mut app, msg::WRITE_MANY, &p).0, 0);
    }
    let c = app.store().get(1).unwrap();
    app.store_mut().put(marked(c)).unwrap();
    let z = app.store().zone_cfg(0);
    app.store_mut().put_zone(0, b"Hidden", ZoneCfg { shown: false, ..z }).unwrap();
    for (it, v) in REPEATS {
        app.set_value(it, v);
    }
    later(&mut app);
    app.save_now();
    assert_eq!((sats(&mut app), contacts(&mut app)), (3, 1));
    spi
}

/// Telemetry and the digipeater as nobody has them delivered.
const REPEATS: [(Item, u8); 4] = [(Item::Telemetry, 1), (Item::Digi, 1), (Item::DigiAlias, 1), (Item::DigiWait, 3)];

/// A channel with a step of its own and the APRS mark.
fn marked(c: Channel) -> Channel {
    Channel { cfg: SlotCfg { step: STEP_833, ..c.cfg }, flags: c.flags | FLAG_APRS, ..c }
}

/// Whether it can be used: a setting, a channel, an event, a message, a satellite, a contact, a waypoint, a position, a range preset and
/// its skip are stored, over a restart.
fn works(spi: &Spi) -> Result<(), String> {
    let (mut app, how) = start(spi);
    if how != Mounted::Found {
        return Err(format!("{how:?}"));
    }
    let mut s = Settings::DEFAULT;
    s.set_callsign(b"Q0TEST");
    s.aprs_mode = true;
    app.set_all(&s);
    app.save_now();
    app.store_mut().delete(3).map_err(|e| format!("a channel: {e}"))?;
    let n = app.store().count();
    if !event(&mut app) {
        return Err("an event isn't kept".into());
    }
    if !message(&mut app) {
        return Err("a message isn't kept".into());
    }
    if !page(&mut app) || !block(&mut app) {
        return Err("a page isn't kept".into());
    }
    let (st, why) = ask(&mut app, msg::WRITE_MANY, &sat(1));
    if st != 0 {
        return Err(format!("a satellite: {st} {}", String::from_utf8_lossy(&why)));
    }
    let (st, why) = ask(&mut app, msg::WRITE_MANY, &contact(b"Q3TST"));
    if st != 0 {
        return Err(format!("a contact: {st} {}", String::from_utf8_lossy(&why)));
    }
    let (st, why) = ask(&mut app, msg::WRITE_MANY, &waypoint(ADD, "After"));
    if st != 0 {
        return Err(format!("a waypoint: {st} {}", String::from_utf8_lossy(&why)));
    }
    for (name, p) in [("a position", place(6, 33_000_000)), ("a range preset", preset(0, b"Again")), ("its skip", skips(0, &[14_700_000]))] {
        let (st, why) = ask(&mut app, msg::WRITE_MANY, &p);
        if st != 0 {
            return Err(format!("{name}: {st} {}", String::from_utf8_lossy(&why)));
        }
    }
    let put = places(&mut app);
    // (each answer: where the next begins, then the records: the index, the length, the bytes)
    let has = |k: u16, l: &[u8]| {
        let mut b = &l[2..];
        while b.len() > 3 && b[..2] != k.to_le_bytes() {
            b = &b[3 + b[2] as usize..];
        }
        b.len() > 3
    };
    if !(has(6, &put[0]) && has(0, &put[1]) && has(0, &put[2])) {
        return Err(format!("a position, a range preset or its skip isn't there: {put:?}"));
    }
    later(&mut app);
    app.save_now();
    app.unmount();
    let (mut app, how) = start(spi);
    let (e, m) = (app.store().events_top().1, app.held_messages());
    let sats = sats(&mut app);
    let c = contacts(&mut app);
    if places(&mut app) != put {
        return Err("the positions or the range presets not kept over a restart".into());
    }
    let p = page_held(&app);
    if how != Mounted::Found || app.store().count() != n || e == 0 || m == 0 || sats == 0 || c == 0 || !p || waypoints(&app).first().is_none_or(|w| w != b"After") {
        return Err(format!("not kept over a restart: {how:?}, {e} events, {m} messages, {sats} satellites, {c} contacts, the page {p}"));
    }
    Ok(())
}

fn nothing_of_the_user(spi: &Spi) {
    let (mut app, _) = start(spi);
    assert_eq!((app.store().events_top().1, app.held_messages()), (0, 0));
    assert_eq!((sats(&mut app), contacts(&mut app)), (0, 0), "satellites or contacts left");
    assert!(waypoints(&app).is_empty(), "waypoints left");
    assert!(spi.0.borrow().mem[(DC - START) as usize..].iter().all(|&b| b == 0xFF), "pages or aircraft's messages left");
    let mut new = start(&Spi::new()).0;
    assert_eq!(places(&mut app), places(&mut new), "positions or range presets left");
    for (w, n) in [(what::PAGER_NAME, 16), (what::QUICK, 9)] {
        assert_eq!(every(&mut app, w, n), every(&mut new, w, n), "pager names or quick messages left");
    }
    let p = [what::APRS, 0, 0, 0, 0, 200];
    assert_eq!(ask(&mut app, msg::READ, &p), ask(&mut new, msg::READ, &p), "telemetry or the digipeater left");
}

/// The reset, the power lost anywhere in it: the radio as it was (perhaps without its logs), or new.
#[test]
fn the_reset() {
    let from = used();
    let was = all(&start(&from).0);
    let fresh = all(&start(&Spi::new()).0);
    assert_ne!(was, fresh);
    for how in ERASES {
        for n in 0.. {
            let spi = from.copy();
            let mut app = start(&spi).0;
            spi.cut(n, how);
            let done = app.store_mut().wipe().is_ok();
            let cut = spi.on();
            assert_eq!(cut, !done);
            let now = all(&start(&spi).0);
            assert!(now == fresh || now == was && cut, "cut in write {n}, the erase {how:?}: neither as it was nor new");
            // asked for again, it is all gone and the radio can be used
            if now != fresh {
                start(&spi).0.store_mut().wipe().unwrap();
            }
            nothing_of_the_user(&spi);
            assert_eq!(works(&spi), Ok(()), "cut in write {n}, the erase {how:?}");
            if !cut {
                break;
            }
        }
    }
}

/// And in what the next start does, the store made new; the same on a blank flash.
#[test]
fn made_new() {
    let reset = used();
    start(&reset).0.store_mut().wipe().unwrap();
    let fresh = all(&start(&Spi::new()).0);
    for from in [reset, Spi::new()] {
        for how in ERASES {
            for n in 0.. {
                let spi = from.copy();
                spi.cut(n, how);
                start(&spi);
                let cut = spi.on();
                let (app, again) = start(&spi);
                assert!(all(&app) == fresh, "cut in write {n}, the erase {how:?}: {again:?}, not new");
                assert_eq!(works(&spi), Ok(()), "cut in write {n}, the erase {how:?}");
                if !cut {
                    break;
                }
            }
        }
    }
}

/// The satellites' first list, the power lost anywhere in it: it can be sent again.
#[test]
fn the_first_satellites() {
    for how in ERASES {
        for n in 0.. {
            let spi = Spi::new();
            let mut app = start(&spi).0;
            spi.cut(n, how);
            ask(&mut app, msg::WRITE_MANY, &sat(0));
            later(&mut app);
            let cut = spi.on();
            assert_eq!(works(&spi), Ok(()), "cut in write {n}, the erase {how:?}");
            if !cut {
                break;
            }
        }
    }
}

/// What APRS keeps, the power lost anywhere in its first save: it can be saved again.
#[test]
fn the_first_contact() {
    for how in ERASES {
        for n in 0.. {
            let spi = Spi::new();
            let mut app = start(&spi).0;
            spi.cut(n, how);
            ask(&mut app, msg::WRITE_MANY, &contact(b"Q1TST"));
            let cut = spi.on();
            assert_eq!(works(&spi), Ok(()), "cut in write {n}, the erase {how:?}");
            if !cut {
                break;
            }
        }
    }
}

/// The first waypoint, the power lost anywhere in it: it can be marked again.
#[test]
fn the_first_waypoint() {
    for how in ERASES {
        for n in 0.. {
            let spi = Spi::new();
            let mut app = start(&spi).0;
            spi.cut(n, how);
            ask(&mut app, msg::WRITE_MANY, &waypoint(ADD, "First"));
            let cut = spi.on();
            assert_eq!(works(&spi), Ok(()), "cut in write {n}, the erase {how:?}");
            if !cut {
                break;
            }
        }
    }
}

/// The first record of each log, the power lost after any number of its first bytes: the log is still the store's.
#[test]
fn the_first_record() {
    type Do = fn(&mut App) -> bool;
    let kinds: [(&str, Do); 4] = [("an event", event), ("a message", message), ("a page", page), ("an aircraft's message", block)];
    for (name, write) in kinds {
        for part in 0..16 {
            // its first program, or the last (the byte that makes it count)
            for n in 0..2 {
                let spi = Spi::new();
                let mut app = start(&spi).0;
                let mut s = Settings::DEFAULT;
                s.set_callsign(b"Q0TEST");
                s.aprs_mode = true;
                app.set_all(&s);
                app.save_now();
                spi.cut(n, Erase::Not);
                spi.0.borrow_mut().part = Some(part);
                write(&mut app);
                assert!(spi.on(), "{name}: nothing was written");
                assert_eq!(works(&spi), Ok(()), "{name}: write {n} cut after {part} bytes");
            }
        }
    }
}

/// The first position, range preset and skip, the power lost anywhere in them: they can be written again.
#[test]
fn the_first_position_and_range_preset() {
    for how in ERASES {
        for n in 0.. {
            let spi = Spi::new();
            let mut app = start(&spi).0;
            spi.cut(n, how);
            for p in [place(600, 10_000_000), preset(0, b"One"), skips(0, &[14_450_000])] {
                ask(&mut app, msg::WRITE_MANY, &p);
            }
            let cut = spi.on();
            start(&spi); // (a sector's new copy half made is finished by the next start, which says so)
            assert_eq!(works(&spi), Ok(()), "cut in write {n}, the erase {how:?}");
            if !cut {
                break;
            }
        }
    }
}

/// The messages and events held, a text for each, and what the decoders heard; the DTMF memories and the slots' record.
fn logs(app: &mut App) -> Vec<Vec<u8>> {
    let s = app.store();
    let mut v = vec![];
    for k in [MESSAGES, DECODED] {
        let (mut back, mut b) = (0, [0u8; DC_REC]);
        while s.log_next(k, &mut back, &mut b).is_some() {
            v.push(b[1..].to_vec());
        }
    }
    v.extend(s.events().map(|e| [&e.at.to_le_bytes(), e.text.as_bytes()].concat()));
    v
}

/// All the `n` records of a kind, over as many answers as they need.
fn every(app: &mut App, w: u8, n: u8) -> Vec<u8> {
    let (mut v, mut i) = (vec![], 0);
    while i < n {
        let r = ask(app, msg::READ_MANY, &[w, i, 0, n - i, 0]).1;
        v.extend(&r[2..]);
        if r[0] <= i {
            break; // (no more contacts)
        }
        i = r[0];
    }
    v
}

fn others(app: &mut App) -> Vec<Vec<u8>> {
    let mut b = [0u8; 256];
    let n = app.store().load_slots(&mut b);
    let mut v = vec![b[..n].to_vec()];
    v.extend((0..16).filter_map(|k| app.store().dtmf(k)).map(|(d, n)| [d.as_bytes(), n.as_bytes()].concat()));
    v.extend((0..4u8).map(|k| ask(app, msg::READ_MANY, &[what::SAT, k, 0, 1, 0]).1));
    v.extend([(what::PAGER_NAME, 16), (what::CONTACT, 24), (what::QUICK, 9)].map(|(w, n)| every(app, w, n)));
    v.push(ask(app, msg::READ, &[what::APRS, 0, 0, 0, 0, 200]).1);
    v.push(waypoints(app).join(&b'/'));
    v.extend(places(app));
    v
}

/// Every kind of write, the power lost anywhere in it: what was, or what was to be; the logs lose nothing that is to stay, and
/// all of it can still be written.
#[test]
fn every_write() {
    type Do = fn(&mut App);
    let kinds: [(&str, Do); 35] = [
        ("settings", |a| {
            let mut s = Settings::DEFAULT;
            a.store().load_settings(&mut s, &mut [0u8; 40]);
            s.set_callsign(b"Q1NEW");
            (s.pin, s.region) = (1234, 1);
            s.pin_len = 4;
            a.set_all(&s);
            a.save_now();
        }),
        ("a channel", |a| {
            let mut c = a.store().get(1).unwrap();
            c.name = *b"another name\0\0\0\0";
            c.rx += 1250;
            let _ = a.store_mut().put(c);
        }),
        ("a channel more", |a| {
            let c = a.store().get(1).unwrap();
            let _ = a.store_mut().put(ferrite_app_c::chan::Channel { num: 900, ..c });
        }),
        ("a channel deleted", |a| {
            let _ = a.store_mut().delete(2);
        }),
        ("a channel's own step and APRS mark", |a| {
            let c = a.store().get(5).unwrap();
            let _ = a.store_mut().put(marked(c));
        }),
        ("a zone shown on home again", |a| {
            let c = a.store().zone_cfg(0);
            let _ = a.store_mut().put_zone(0, b"Hidden", ZoneCfg { shown: true, ..c });
        }),
        ("a zone", |a| {
            let c = a.store().zone_cfg(0);
            let _ = a.store_mut().put_zone(0, b"Renamed", c);
        }),
        ("a zone deleted", |a| {
            let _ = a.store_mut().delete_zone(1);
        }),
        ("DTMF", |a| {
            let _ = a.store_mut().put_dtmf(2, b"123#", b"Gate");
        }),
        ("a pager name beside others", |a| {
            ask(a, msg::WRITE_MANY, &pager(2, 1_002, b"Three"));
        }),
        ("a pager name, the first of its four", |a| {
            ask(a, msg::WRITE_MANY, &pager(9, 1_009, b"Ten"));
        }),
        ("a pager name changed", |a| {
            ask(a, msg::WRITE_MANY, &pager(1, 2_097_151, b"Twelve chars"));
        }),
        ("a pager name cleared", |a| {
            ask(a, msg::WRITE_MANY, &[what::PAGER_NAME, 0, 0, 0]);
        }),
        ("the slots", |a| {
            let mut b = [0u8; 256];
            let n = a.store().load_slots(&mut b);
            b[3] ^= 1;
            let _ = a.store_mut().save_slots(&b[..n.max(16)]);
        }),
        ("an event", |a| {
            let _ = event(a);
        }),
        ("the events cleared", |a| {
            let _ = a.clear_events();
        }),
        ("a message", |a| {
            let _ = message(a);
        }),
        ("a page", |a| {
            let _ = page(a);
        }),
        ("an aircraft's message", |a| {
            let _ = block(a);
        }),
        ("a contact", |a| {
            ask(a, msg::WRITE_MANY, &contact(b"Q5TST"));
        }),
        ("a quick message", |a| {
            ask(a, msg::WRITE_MANY, &quick(b"In between"));
        }),
        ("a quick message the factory's again", |a| {
            ask(a, msg::WRITE_MANY, &[what::QUICK, 1, 0, 1, 0]);
        }),
        ("telemetry and the digipeater", |a| {
            for ((it, _), v) in REPEATS.into_iter().zip([0, 0, 0, 5]) {
                a.set_value(it, v);
            }
            later(a);
        }),
        ("a waypoint", |a| {
            ask(a, msg::WRITE_MANY, &waypoint(ADD, "Four"));
        }),
        ("a waypoint changed", |a| {
            ask(a, msg::WRITE_MANY, &waypoint(1, "Changed"));
        }),
        ("a waypoint deleted", |a| {
            ask(a, msg::WRITE_MANY, &[what::WAYPOINT, 1, 0, 0]);
        }),
        ("a satellite", |a| {
            ask(a, msg::WRITE_MANY, &sat(3));
            later(a);
        }),
        ("a satellite deleted", |a| {
            ask(a, msg::WRITE_MANY, &[what::SAT, 1, 0, 0]);
            later(a);
        }),
        ("the satellites replaced", |a| {
            ask(a, msg::WRITE_MANY, &[&[what::SAT, 0xFF, 0xFF, 0][..], &sat(3)[1..]].concat());
            later(a);
        }),
        ("a position", |a| {
            ask(a, msg::WRITE_MANY, &place(7, 30_000_000));
        }),
        ("a position changed", |a| {
            ask(a, msg::WRITE_MANY, &place(5, 40_000_000));
        }),
        ("a position taken away", |a| {
            ask(a, msg::WRITE_MANY, &place(5, 0));
        }),
        ("a range preset", |a| {
            ask(a, msg::WRITE_MANY, &preset(0, b"Other"));
        }),
        ("a range preset deleted, its skip with it", |a| {
            ask(a, msg::DELETE, &[what::PRESET, 0, 0]);
        }),
        ("a preset's skips", |a| {
            ask(a, msg::WRITE_MANY, &skips(1, &[14_700_000]));
        }),
    ];
    // as used, and with each sector near its end
    let (first, full) = (used(), used());
    {
        let mut app = start(&full).0;
        for k in 0..127 {
            app.tick(app.now() + 1_000, &Live::new());
            assert!(k > 124 || message(&mut app), "{k}");
        }
        for _ in 0..60 {
            let c = app.store().get(1).unwrap();
            app.store_mut().put(c).unwrap();
            let c = app.store().zone_cfg(0);
            app.store_mut().put_zone(0, b"Again", c).unwrap();
            event(&mut app);
            // (added and deleted: no empty slot is left)
            assert_eq!(ask(&mut app, msg::WRITE_MANY, &waypoint(ADD, "Again")).0, 0);
            assert_eq!(ask(&mut app, msg::WRITE_MANY, &[what::WAYPOINT, 0, 0, 0]).0, 0);
        }
        // (the decoders' two of 16 full: the next one's erases the older)
        assert!((0..30).all(|_| block(&mut app)));
        app.save_now();
    }
    let mut bad = vec![];
    for (from, fill) in [(&first, "first"), (&full, "full")] {
        for (name, write) in &kinds {
            let mut app = start(from).0;
            let old = (all(&app), others(&mut app), logs(&mut app));
            let to = from.copy();
            let mut app = start(&to).0;
            write(&mut app);
            app.unmount();
            let mut app = start(&to).0;
            let new = (all(&app), others(&mut app), logs(&mut app));
            for how in ERASES {
                for n in 0.. {
                    let spi = from.copy();
                    let mut app = start(&spi).0;
                    spi.cut(n, how);
                    write(&mut app);
                    app.unmount();
                    let cut = spi.on();
                    let mut app = start(&spi).0;
                    let now = (all(&app), others(&mut app), logs(&mut app));
                    if now.0 != old.0 && now.0 != new.0 {
                        bad.push(format!("{name} ({fill}), write {n}, {how:?}: channels, zones or settings in between"));
                    }
                    if now.1 != old.1 && now.1 != new.1 {
                        bad.push(format!("{name} ({fill}), write {n}, {how:?}: slots, DTMF, pager names, satellites, contacts, waypoints, positions or range presets in between"));
                    }
                    if new.2.iter().any(|m| old.2.contains(m) && !now.2.contains(m)) || now.2.iter().any(|m| !old.2.contains(m) && !new.2.contains(m)) {
                        bad.push(format!("{name} ({fill}), write {n}, {how:?}: a log's record lost, or a made up one"));
                    }
                    if let Err(e) = works(&spi) {
                        bad.push(format!("{name} ({fill}), write {n}, {how:?}: {e}"));
                    }
                    if !cut {
                        break;
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} cases\n{}", bad.len(), bad.join("\n"));
}

/// With all of them there can be: 24 zones, 16 DTMF memories and 16 pager names in one sector, 24 contacts and nine quick messages of
/// 67 characters in the other, the rest of it stations heard. One changed, the power lost anywhere in it: that one as it was or as it
/// was to be, all the others as they were, and it can be written again.
#[test]
fn with_every_place_taken() {
    let from = used();
    let mut app = start(&from).0;
    for k in 0..23u8 {
        assert_eq!(ask(&mut app, msg::WRITE_MANY, &contact(&[b'Q', b'7', b'A' + k, b'A'])).0, 0);
    }
    assert_ne!(ask(&mut app, msg::WRITE_MANY, &contact(b"Q7ZZ")).0, 0, "full");
    let own = |k: u8, c: u8| [&[what::QUICK, k, 0, 68, 1][..], &[c; 67]].concat();
    (0..9).for_each(|k| assert_eq!(ask(&mut app, msg::WRITE_MANY, &own(k, b'a' + k)).0, 0));
    (0..16).for_each(|k| assert_eq!(ask(&mut app, msg::WRITE_MANY, &pager(k, 2_097_151 - k as u32, b"Twelve chars")).0, 0));
    (0..16).for_each(|k| app.store_mut().put_dtmf(k, b"0123456789ABCD*#", b"Sixteen of these").unwrap());
    let z = app.store().zone_cfg(0);
    for k in app.store().zones()..24 {
        app.store_mut().put_zone(k, b"Sixteen of these", z).unwrap();
    }
    assert!(app.store_mut().put_zone(24, b"One more", z).is_err());
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    for k in 0..40u8 {
        let mut o = [0u8; ferrite_app_c::aprs_live::FRAME_MAX];
        let n = Frame::new(a(&format!("Q8A{}{}", (b'A' + k / 26) as char, (b'A' + k % 26) as char)), a("APRS"), &[], b"!4500.00N/00300.00E-here").unwrap().write(&mut o).unwrap();
        app.packet(&o[..n]);
        app.tick(app.now() + 1_000, &Live::new());
    }
    for _ in 0..40 {
        app.tick(app.now() + 60_000, &Live::new());
    }
    later(&mut app);
    app.save_now();
    app.unmount();
    let stations = |app: &mut App| ask(app, msg::HEARD, &[]).1;
    let see = |app: &mut App| (all(app), others(app), contacts(app), stations(app).iter().filter(|&&b| b == b'Q').count());
    let old = see(&mut start(&from).0);
    assert_eq!((old.0.1, old.2), (24, 24));
    assert!(old.3 > 3, "{}", old.3);
    let kinds: [(&str, Vec<u8>); 6] = [
        ("a quick message", own(4, b'Z')),
        ("a quick message the factory's again", vec![what::QUICK, 8, 0, 1, 0]),
        ("a contact deleted", {
            let mut c = contact(b"Q7CA");
            c[4 + 22] = 1;
            c
        }),
        ("a pager name", pager(7, 1, b"Other")),
        ("a pager name cleared", vec![what::PAGER_NAME, 15, 0, 0]),
        ("a zone deleted", vec![]),
    ];
    let mut cuts = 0;
    for (name, p) in kinds {
        let write = |a: &mut App| if p.is_empty() { a.store_mut().delete_zone(23).is_ok() } else { ask(a, msg::WRITE_MANY, &p).0 == 0 };
        let to = from.copy();
        assert!(write(&mut start(&to).0), "{name}");
        let new = see(&mut start(&to).0);
        assert!(old != new, "{name}");
        for how in ERASES {
            for n in 0.. {
                let spi = from.copy();
                let mut app = start(&spi).0;
                spi.cut(n, how);
                write(&mut app);
                let cut = spi.on();
                let mut app = start(&spi).0;
                let now = see(&mut app);
                assert!(now == new || now == old && cut, "{name}: cut in write {n}, the erase {how:?}");
                assert!(now == new || write(&mut app), "{name}: not again, cut in write {n}, the erase {how:?}");
                assert!(see(&mut start(&spi).0) == new, "{name}: not again, cut in write {n}, the erase {how:?}");
                if !cut {
                    break;
                }
                cuts += 1;
            }
        }
    }
    assert!(cuts > 500, "{cuts}");
}

/// APRS's settings and contacts, as the cable has them.
fn kept(app: &mut App) -> Vec<(u8, Vec<u8>)> {
    let n = contacts(app);
    let mut v = vec![ask(app, msg::READ, &[what::APRS, 0, 0, 0, 0, 200])];
    v.extend((0..n).map(|k| ask(app, msg::READ_MANY, &[what::CONTACT, k, 0, 1, 0])));
    v.push(ask(app, msg::READ_MANY, &[what::QUICK, 0, 0, 9, 0]));
    v
}

/// One bit of one read wrong, at the start or as a save goes into the other sector: the newest save is still the one that counts,
/// and nothing that is wrong gets into the next.
#[test]
fn a_slip_of_the_bus_in_what_aprs_keeps() {
    let from = used();
    let mut app = start(&from).0;
    ask(&mut app, msg::WRITE_MANY, &contact(b"Q2TST"));
    let was = kept(&mut app);
    app.unmount();
    let spi = from.copy();
    let mut app = start(&spi).0;
    let reads = spi.0.borrow().kept;
    ask(&mut app, msg::WRITE_MANY, &contact(b"Q5TST"));
    let (new, all) = (kept(&mut app), spi.0.borrow().kept);
    assert!(contacts(&mut app) == 3 && reads > 4 && all > reads + 8, "{reads} {all}");
    for n in 0..all {
        let spi = from.copy();
        spi.0.borrow_mut().slip = Some(n);
        let mut app = start(&spi).0;
        if n < reads {
            assert_eq!(kept(&mut app), was, "read {n} of the start");
        }
        ask(&mut app, msg::WRITE_MANY, &contact(b"Q5TST"));
        app.unmount();
        spi.0.borrow_mut().slip = None;
        let now = kept(&mut start(&spi).0);
        assert!(now == new || n >= reads && now == was, "read {n} of {all}: {now:?}");
    }
}
