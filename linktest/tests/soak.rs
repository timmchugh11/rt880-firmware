//! Long random use, for what no single test asks: the app and the link driven for hours of the radio's time by random keys,
//! calls, readings and messages from the cable, through the ms clock's wrap at 49.7 days, with restarts and power cuts. It
//! runs with overflow checks, which the radio's build hasn't (there a panic is a restart, and a sum just wraps).
//!
//! What has to hold on every pass:
//! - keyed only while PTT is held, always on the TX screen, never past a time limit; released, the transmitter is off;
//! - nothing written to the flash while keyed, and never anything outside the store's sectors (the calibration above all);
//! - the link answers after any rubbish, and home can be reached;
//! - what was stored is there after a restart, and a power cut loses at most the change it cut.
//!
//! SOAK=N runs N times as long as usual: "SOAK=50 cargo test --release --test soak".
use ferrite_app_c::persist::{Persist, Sink};
use ferrite_core_c::link::{msg, what, Status, MAX_PAYLOAD};
use ferrite_console_core::session::{Session, CTRL_C};
use rt880_app::overlay::TX_ARMED;
use rt880_app::decoders::Kind;
use rt880_app::link::{Link, Port};
use rt880_app::model::{Cmd, Item, DEMO};
use rt880_app::store::{channel_save, Done, Flash, Mounted, FAULT, SECTOR};
use rt880_app::{App, Ev, Key, Live, Screen, SLOTS_SAVE_MS};
use std::sync::atomic::Ordering::Relaxed;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The theme is one for the whole process, as on the radio: one test at a time.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn times() -> u32 {
    std::env::var("SOAK").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// The seeds of a test that has `n` of them: SOAK times as many, or (SOAK_PART=2/8) the second eighth of those, to run side by side.
fn seeds(n: u64) -> Vec<u64> {
    let all = 0..n * times() as u64;
    let part = std::env::var("SOAK_PART").ok().and_then(|v| v.split_once('/').and_then(|(k, n)| Some((k.parse::<u64>().ok()?, n.parse::<u64>().ok()?))));
    all.filter(|s| part.is_none_or(|(k, n)| s % n == k - 1)).collect()
}

struct Rnd(u64);

impl Rnd {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ z >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ z >> 31
    }

    fn n(&mut self, n: u32) -> u32 {
        (self.next() >> 32) as u32 % n
    }

    fn one_in(&mut self, n: u32) -> bool {
        self.n(n) == 0
    }

    fn of<T: Copy>(&mut self, l: &[T]) -> T {
        l[self.n(l.len() as u32) as usize]
    }
}

/// The SPI flash: it stops the test on a write outside the store's and the fonts' sectors, or while keyed, and can lose
/// power after a number of erases and programs, in the middle of one.
#[derive(Default)]
struct Chip {
    sectors: BTreeMap<u32, Vec<u8>>,
    ops: u32,
    cut_after: Option<u32>,
    keyed: bool,
}

#[derive(Clone, Default)]
struct Spi(Rc<RefCell<Chip>>);

/// The channels' positions and the lists, the store, the APRS messages, the satellites, the logs, what APRS keeps and what the decoders
/// heard.
fn ours(a: u32) -> bool {
    (0x0D_2000..0x0D_5000).contains(&a) || (0x0D_8000..0x0F_4000).contains(&a) || (0x3A_3000..0x3A_B000).contains(&a) || (0x0F_C000..0x10_0000).contains(&a)
}

impl Spi {
    fn new() -> Spi {
        let s = Spi::default();
        for a in [0x0000u32, 0x1000] {
            s.0.borrow_mut().sectors.insert(a, (0..SECTOR).map(|k| (k as u8).wrapping_mul(7) ^ 0x5A).collect());
        }
        s
    }

    fn mount(&self, app: &mut App) -> Mounted {
        app.mount(Box::leak(Box::new(self.clone())))
    }

    /// How much of the next change happens: all of it, none, or (as power goes) a part.
    fn op(&self, n: usize) -> usize {
        let mut c = self.0.borrow_mut();
        assert!(!c.keyed, "the flash written while keyed");
        c.ops += 1;
        match c.cut_after {
            Some(k) if c.ops > k => 0,
            Some(k) if c.ops == k => n / 2,
            _ => n,
        }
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
        assert!(a % SECTOR == 0 && ours(a), "erase at {a:#08x}");
        let n = self.op(SECTOR as usize);
        self.0.borrow_mut().sectors.entry(a).or_insert_with(|| vec![0xFF; SECTOR as usize])[..n].fill(0xFF);
        if n == SECTOR as usize { Ok(()) } else { Err(FAULT) }
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert!(ours(a) && ours(a + d.len() as u32 - 1), "program at {a:#08x}");
        assert_eq!(a / 256, (a + d.len() as u32 - 1) / 256, "a program across a page");
        let n = self.op(d.len());
        let mut c = self.0.borrow_mut();
        let s = c.sectors.entry(a & !(SECTOR - 1)).or_insert_with(|| vec![0xFF; SECTOR as usize]);
        for (k, &x) in d[..n].iter().enumerate() {
            s[(a % SECTOR) as usize + k] &= x;
        }
        if n == d.len() { Ok(()) } else { Err(FAULT) }
    }
}

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

struct Bytes(Vec<u8>);

impl Sink for Bytes {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

const KEYS: [Key; 20] = [
    Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5), Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9),
    Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Star, Key::Hash, Key::Ptt, Key::Side1, Key::Side2, Key::Alarm,
];
const PTT: usize = 16;

/// The radio side as its main loop has it, as far as the app can tell: the keys' timing, PTT's commands, the readings.
struct Radio {
    app: App,
    link: Link,
    spi: Spi,
    fb: ferrite_ui_c::fb::FrameBuffer,
    t: u32,
    live: Live,
    /// Each key held: since when, its long press sent, its last repeat.
    held: [Option<(u32, bool, u32)>; 20],
    /// Since when it transmits.
    tx: Option<u32>,
    ptt_up: u32,
    overs: u32,
    /// The zone watch's last look.
    zone: Option<(u8, u16)>,
}

impl Radio {
    fn on(spi: Spi, t: u32) -> Radio {
        let mut app = App::new();
        spi.mount(&mut app);
        app.hello(t);
        let mut live = Live::new();
        live.heard = None;
        Radio { app, link: Link::new(), spi, fb: ferrite_ui_c::fb::FrameBuffer::new(), t, live, held: [None; 20], tx: None, ptt_up: 0, overs: 0, zone: None }
    }

    fn down(&mut self, k: usize) {
        if self.held[k].is_none() {
            self.held[k] = Some((self.t, false, self.t));
            self.app.key(Ev::Down(KEYS[k]));
        }
    }

    fn up(&mut self, k: usize) {
        if let Some((_, long, _)) = self.held[k].take() {
            if !long {
                self.app.key(Ev::Short(KEYS[k]));
            }
            self.app.key(Ev::Up(KEYS[k]));
        }
    }

    fn off(&mut self) {
        self.tx = None;
        self.spi.0.borrow_mut().keyed = false;
        TX_ARMED.store(false, Relaxed);
    }

    /// Once round the main loop, dt ms after the last.
    fn pass(&mut self, dt: u32, r: &mut Rnd) {
        self.t = self.t.wrapping_add(dt);
        let t = self.t;
        for k in 0..KEYS.len() {
            let Some((at, long, rep)) = self.held[k] else { continue };
            let ms = t.wrapping_sub(at);
            if !long && ms >= 500 {
                self.held[k] = Some((at, true, rep));
                self.app.key(Ev::Long(KEYS[k]));
            }
            if matches!(KEYS[k], Key::Up | Key::Down) && ms >= 400 && t.wrapping_sub(rep) >= 120 {
                self.held[k] = Some((at, long || ms >= 500, t));
                self.app.key(Ev::Repeat(KEYS[k]));
            }
        }
        // what the main loop asks of the app each time round
        let ex = self.app.tx_extras();
        let _ = (self.app.watch_mask(), self.app.monitor(), self.app.muted(), self.app.off(), self.app.last_input(), self.app.seeking(), self.app.fm_gain(), self.app.antenna(), ex);
        let look = self.app.scan_look();
        for s in 0..3 {
            let f = self.app.slot(s).f; // (reversed, a channel's transmit side can be anywhere: the receivers don't go there)
            assert!(rt880_app::model::any_range(f), "slot {s} on {f}: {:?}, its channel {:?}", self.app.slot(s), self.app.slot(s).chan.and_then(|n| self.app.store().get(n)).map(|c| (c.rx, c.cfg)));
        }
        self.live.zone_heard = None;
        if self.app.zones_on() && r.one_in(3) {
            // a look at the next channel, and now and then a call there
            self.zone = self.app.zone_next(r.one_in(9)).and_then(|(s, sl)| Some((s as u8, sl.chan?)));
            self.live.zone_heard = self.zone.filter(|_| r.one_in(20));
        }
        if let Some(q) = self.app.scoping().or(self.app.strip()) {
            if (self.live.scope.centre, self.live.scope.n) != (q.centre, q.n) {
                (self.live.scope.centre, self.live.scope.n, self.live.scope.bars) = (q.centre, q.n, [0; 240]);
            }
            self.live.scope.bars[r.n((q.n as u32).max(1)) as usize] = r.n(256) as u8;
            self.live.scope.sweeps = self.live.scope.sweeps.wrapping_add(1);
        }
        self.live.counted = self.app.counting().filter(|_| r.one_in(4)).map(|_| (r.of(&[14_550_000, 43_350_000, 44_600_625, 86_900_000, 3_000_000, 129_999_999]), -(r.n(127) as i16)));
        let sl = look.unwrap_or(self.app.slot(self.app.active()).air());
        self.live.heard = (!r.one_in(3)).then(|| (sl.f, sl.rx_tone, r.one_in(6)));
        self.live.tx_state = if self.tx.is_some() { 1 } else { self.live.tx_state };
        let checked = self.app.slot(self.app.active()).air().tx_f();
        self.app.tick(t, &self.live);
        while let Some(c) = self.app.pop_cmd() {
            if matches!(c, Cmd::Tx(true) | Cmd::TxEmergency | Cmd::Dtmf(_)) {
                assert_eq!(self.app.slot(self.app.active()).air().tx_f(), checked, "keyed on another frequency than was checked");
            }
            match c {
                Cmd::Tx(true) | Cmd::TxEmergency => {
                    assert!(self.held[PTT].is_some(), "keyed with PTT up");
                    assert!(self.tx.is_none(), "keyed twice");
                    if r.one_in(12) {
                        (self.live.tx_state, self.live.tx_why) = (2, "not calibrated here");
                    } else {
                        (self.tx, self.live.tx_state, self.overs) = (Some(t), 1, self.overs + 1);
                        self.spi.0.borrow_mut().keyed = true;
                        TX_ARMED.store(true, Relaxed); // (as `Rx::tx_on`: at once, not at the next tick)
                    }
                }
                Cmd::Tx(false) | Cmd::TxCut => {
                    if c != Cmd::TxCut && self.tx.is_some() {
                        let id = self.app.cw_id();
                        // the over's end takes its time, the cable answered meanwhile
                        self.t = self.t.wrapping_add(r.n(6000));
                        self.app.cw_id_done(!id.is_empty() && r.one_in(2));
                    } else if c != Cmd::TxCut {
                        self.app.cw_id_done(false);
                    }
                    self.off();
                    self.live.tx_state = 0;
                }
                Cmd::Dtmf(_) if self.tx.is_none() => {
                    self.live.dtmf_seq = self.live.dtmf_seq.wrapping_add(1);
                    (self.live.dtmf_ok, self.live.dtmf_why) = (r.one_in(2), "stopped with EXIT");
                }
                _ => {}
            }
        }
        // what the decoder that is on reads: as the radio's main loop, none of it to the app while keyed
        // (with none on nothing is drawn: the other tests' random walks stay as they are)
        let k = self.app.decoder();
        let on = matches!(k, Kind::Cw | Kind::Pages | Kind::Acars);
        if on && self.tx.is_none() && !self.app.on_air() && r.one_in(12) {
            let any = |r: &mut Rnd, n: u32| (0..r.n(n)).map(|_| if r.one_in(9) { r.n(256) as u8 } else { r.n(95) as u8 + 32 }).collect::<Vec<u8>>();
            match k {
                Kind::Cw => self.app.decoded(k, &[r.of(b" EISH50TMO?ABCDEGQ1")]),
                Kind::Pages => {
                    let mut b = (r.n(4) * 100).to_le_bytes().to_vec();
                    b.extend([r.n(4) as u8, r.n(3) as u8]);
                    b.extend(any(r, 241));
                    self.app.decoded(k, &b);
                }
                Kind::Acars => self.app.decoded(k, &any(r, 230)),
                _ => {}
            }
        }
        if !self.app.dark() || r.one_in(8) {
            self.app.render(&mut self.fb);
        }
        // the radio side's own watch over PTT's line (150 ms) must never be what ends an over
        self.ptt_up = if self.held[PTT].is_some() { 0 } else { self.ptt_up + 1 };
        if let Some(at) = self.tx {
            assert_eq!(self.ptt_up, 0, "still keyed with PTT up");
            assert_eq!(self.app.screen(), Screen::Tx, "keyed, and the screen says otherwise");
            assert!(t.wrapping_sub(at) <= 181_000 + dt, "keyed for {} ms", t.wrapping_sub(at));
            if r.one_in(4000) {
                // cut by the radio side
                self.off();
                (self.live.tx_state, self.live.tx_why) = (2, "the radio was too busy");
            }
        } else if self.held[PTT].is_none() && self.live.tx_state == 2 {
            self.live.tx_state = 0;
        }
        self.poll(1);
    }

    fn poll(&mut self, times: u32) -> Vec<u8> {
        let mut out = Wire(Vec::new());
        for _ in 0..times {
            self.link.poll(&mut self.app, &mut out);
        }
        // nothing over the cable transmits
        while let Some(c) = self.app.pop_cmd() {
            assert!(!matches!(c, Cmd::Tx(true) | Cmd::TxEmergency | Cmd::Dtmf(_)), "{c:?} from the cable");
            if matches!(c, Cmd::Tx(false) | Cmd::TxCut) {
                self.app.cw_id_done(false);
                self.off();
                self.live.tx_state = 0;
            }
        }
        out.0
    }

    fn send(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for &b in bytes {
            for _ in 0..200 {
                if self.link.ready() {
                    break;
                }
                out.extend(self.poll(1));
            }
            self.link.feed(b);
        }
        out.extend(self.poll(4));
        out
    }

    /// The readings changed a little.
    fn world(&mut self, r: &mut Rnd) {
        let l = &mut self.live;
        match r.n(15) {
            0 | 1 => l.rx = [false; 3],
            k @ 2..=4 => l.rx = [k == 2, k == 3, k == 4],
            5 | 6 => l.rssi[r.n(3) as usize] = -(r.n(140) as i16),
            7 => l.dtmf[r.n(3) as usize].push(r.n(16) as u8),
            8 => l.dtmf = Live::new().dtmf,
            9 => {
                for b in l.rt.iter_mut().chain(l.ps.iter_mut().flatten()) {
                    *b = r.n(256) as u8;
                }
                (l.stereo, l.snr) = (r.one_in(2), r.n(256) as u8);
            }
            10 => (l.rt, l.ps, l.loading) = ([0; 64], [[0; 8]; 3], r.n(101) as u8),
            11 => (l.battery_pct, l.battery_low, l.battery_cutoff, l.battery_settling) = (r.n(101) as u8, r.one_in(9), r.one_in(20), r.one_in(9)),
            12 => l.sought = (r.n(256) as u8, r.of(&[0, 8750, 9850, 10800])),
            13 => l.tone_found = r.of(&[0, 885, 2503, 0x8013, 0xC04C]),
            _ => l.listening = r.one_in(4),
        }
    }

    /// Every key up, and time for what waits to be saved.
    fn settle(&mut self, r: &mut Rnd) {
        for k in 0..KEYS.len() {
            self.up(k);
        }
        for _ in 0..4 {
            self.pass(SLOTS_SAVE_MS / 2 + 100, r);
        }
        assert!(self.tx.is_none());
    }

    fn home(&mut self, r: &mut Rnd) {
        self.settle(r);
        // (in a text each EXIT takes a letter)
        for _ in 0..200 {
            if self.app.screen() == Screen::Home {
                return;
            }
            if self.app.locked() {
                // (the first on a dark screen only lights it)
                self.down(15);
                self.pass(600, r);
                self.up(15);
            }
            if self.app.screen() == Screen::Text {
                // (at the start of a text EXIT does nothing, as in Ferrite: the cursor on first)
                self.down(12);
                self.up(12);
            }
            self.down(11);
            // (a key test goes by a long press alone)
            self.pass(if self.app.screen() == Screen::KeyTest { 600 } else { 30 }, r);
            self.up(11);
            self.pass(1100, r);
        }
        panic!("EXIT doesn't lead home from {:?} (dark {}, locked {}, off {}, battery {} {} {}, save {}, light {})", self.app.screen(), self.app.dark(), self.app.locked(), self.app.off(), self.live.battery_pct, self.live.battery_low, self.live.battery_cutoff, self.app.value(Item::BattSave), self.app.backlight_duty());
    }

    /// Everything Console can read, from the flash.
    fn stored(&self) -> (Vec<Vec<u8>>, Vec<([u8; 16], bool)>) {
        let s = self.app.store();
        let rec = |n: u16| {
            let mut b = Bytes(Vec::new());
            channel_save(&s.get(n)?, &mut b);
            Some(b.0)
        };
        ((0..1000).filter_map(rec).collect(), (0..s.zones()).map(|z| (s.zone_name(z), s.zone_cfg(z).shown)).collect())
    }
}

/// The ms clock's start: at power-on, or shortly before it wraps or its sign turns.
const STARTS: [u32; 3] = [5_000, u32::MAX - 400_000, 0x7FFF_FFFF - 400_000];

#[test]
fn hours_of_random_keys_and_calls() {
    let _one = alone();
    let mut overs = 0;
    for (i, seed) in seeds(6).into_iter().map(|s| (s as usize, s)) {
        let mut r = Rnd(seed + 1);
        let mut o = Radio::on(Spi::new(), STARTS[i % 3]);
        o.pass(10, &mut r);
        // what an owner has who transmits: a region (the UK, or Ferrite's "Other"), and the channels let transmit (a new radio
        // has no region and receive-only channels)
        o.app.set_value(Item::Region, if seed % 2 == 0 { 3 } else { 8 });
        for n in o.app.store().nums().collect::<Vec<_>>() {
            let mut c = o.app.store().get(n).unwrap();
            c.flags &= !ferrite_app_c::chan::FLAG_RX_ONLY;
            o.app.store_mut().put(c).unwrap();
        }
        // a decoder on, in turn: none, CW, the pager
        match seed % 3 {
            1 => o.app.set_value(Item::CwRx, 1),
            2 => o.app.set_value(Item::Pocsag, 1),
            _ => {}
        }
        let calib = o.spi.0.borrow().sectors[&0].clone();
        for step in 0..6000 {
            let k = r.n(KEYS.len() as u32) as usize;
            match r.n(10) {
                0..=4 => {
                    o.down(k);
                    let ms = r.of(&[10, 30, 30, 30, 450, 700, 1500]);
                    o.pass(ms, &mut r);
                    o.up(k);
                }
                5 => o.down(k),
                6 => o.up(k),
                7 => {
                    // back towards home, or random keys spend their life in one menu
                    o.down(11);
                    o.pass(30, &mut r);
                    o.up(11);
                }
                _ => o.world(&mut r),
            }
            let ms = r.of(&[10, 10, 10, 60, 300, 1000, 3000]);
            o.pass(ms, &mut r);
            if r.one_in(400) {
                o.home(&mut r);
            }
            if r.one_in(700) {
                o.settle(&mut r);
                let (was, slots) = (o.stored(), [0, 1, 2].map(|s| (o.app.slot(s).f, o.app.slot(s).mode, o.app.slot(s).chan)));
                // (where a slot is for now, a scan's or a call's place, isn't kept: its own is)
                let zones = o.app.value(Item::Watch) == rt880_app::model::WATCH_ZONES || o.app.scanning();
                let t = o.t;
                let spi = o.spi.clone();
                o.app.unmount();
                o = Radio { overs: o.overs, ..Radio::on(spi, t) };
                assert!(o.stored() == was, "seed {seed}, step {step}: the channels and zones after a restart");
                // (slot C is the owner's own as stored; APRS mode or the pager takes it on the first pass)
                if o.app.value(Item::Pocsag) == 1 || o.app.value(Item::AprsMode) == 1 {
                    o.pass(10, &mut r);
                }
                let now = [0, 1, 2].map(|s| (o.app.slot(s).f, o.app.slot(s).mode, o.app.slot(s).chan));
                // (with Watch on Zones a slot may be on a channel it heard: what is kept is its own)
                assert!(zones || now == slots, "seed {seed}, step {step}: the slots after a restart: {now:?}, not {slots:?}");
            }
        }
        o.home(&mut r);
        assert_eq!(o.spi.0.borrow().sectors[&0], calib);
        overs += o.overs;
    }
    assert!(overs > 10 * seeds(6).len() as u32, "{overs} overs");
}

fn session(o: &mut Radio) -> Session {
    let mut s = Session::new();
    o.send(&[CTRL_C]);
    let sync = s.take_cable(0.0);
    o.send(&sync);
    s
}

fn ask(o: &mut Radio, s: &mut Session, at: &mut f64, ty: u8, p: &[u8]) -> Option<(u8, Vec<u8>)> {
    *at += 60_000.0;
    let q = s.request(ty, p, *at).ok()?;
    let back = o.send(&q.wire);
    s.feed(&back).into_iter().find(|a| a.answers(ty, q.seq)).map(|a| (a.status, a.rest))
}

/// Rubbish, damaged frames, and good frames with damaged or random records in them.
#[test]
fn anything_at_all_over_the_cable() {
    let _one = alone();
    let kinds: Vec<u8> = (0x01..0x7F).filter(|&t| t != msg::REBOOT).collect();
    let usual = [msg::HELLO, msg::INFO, msg::READ, msg::WRITE, msg::DELETE, msg::USED, msg::READ_MANY, msg::WRITE_MANY, msg::STREAM, msg::LOG_READ, msg::SLOT, msg::BAUD, msg::KEY, msg::UI, msg::MORE, msg::STATE, msg::TUNE, msg::AUDIO, msg::DATA_READ, msg::DATA_WRITE, msg::CLOCK];
    for (i, seed) in seeds(6).into_iter().map(|s| (s as usize, s)) {
        let mut r = Rnd(seed + 101);
        let mut o = Radio::on(Spi::new(), STARTS[i % 3]);
        o.pass(10, &mut r);
        let (mut s, mut at) = (session(&mut o), 0.0);
        let mut settings = Bytes(Vec::new());
        ferrite_app_c::settings::Settings::DEFAULT.save(&mut settings);
        for step in 0..2500 {
            match r.n(8) {
                // rubbish, and a good frame damaged
                0 => {
                    let n = r.n(400);
                    let b: Vec<u8> = (0..n).map(|_| if r.one_in(12) { 0 } else { r.n(256) as u8 }).collect();
                    o.send(&b);
                    s = session(&mut o);
                }
                1 => {
                    at += 60_000.0;
                    let p: Vec<u8> = (0..r.n(60)).map(|_| r.n(256) as u8).collect();
                    if let Ok(q) = s.request(r.of(&usual), &p, at) {
                        let mut w = q.wire;
                        let k = r.n(w.len() as u32) as usize;
                        w[k] ^= 1 << r.n(8);
                        o.send(&w);
                    }
                    s = session(&mut o);
                }
                // any message with anything in it
                2 | 3 => {
                    let n = if r.one_in(4) { r.n(MAX_PAYLOAD as u32 + 1) } else { r.n(12) };
                    let mut p: Vec<u8> = (0..n).map(|_| if r.one_in(2) { r.n(8) as u8 } else { r.n(256) as u8 }).collect();
                    let ty = if r.one_in(3) { r.of(&kinds) } else { r.of(&usual) };
                    if ty == msg::WRITE && p.len() > 6 && r.one_in(2) {
                        // one part that is all of its record
                        let len = (p.len() - 7) as u16;
                        p[3..5].fill(0);
                        p[5..7].copy_from_slice(&len.to_le_bytes());
                    }
                    ask(&mut o, &mut s, &mut at, ty, &p);
                }
                // the settings record with a few bytes anything
                4 => {
                    let mut rec = settings.0.clone();
                    for _ in 0..r.of(&[1, 1, 3, 40]) {
                        let k = r.n(rec.len() as u32) as usize;
                        rec[k] = if r.one_in(2) { r.n(16) as u8 } else { r.n(256) as u8 };
                    }
                    for (k, part) in rec.chunks(200).enumerate() {
                        let mut p = vec![what::SETTINGS, 0, 0];
                        p.extend(((k * 200) as u16).to_le_bytes());
                        p.extend((rec.len() as u16).to_le_bytes());
                        p.extend_from_slice(part);
                        ask(&mut o, &mut s, &mut at, msg::WRITE, &p);
                    }
                }
                // a channel or a zone as it is, with a few bytes anything
                5 | 6 => {
                    let w = if r.one_in(4) { what::ZONE } else { what::CHANNEL };
                    let n = r.n(28) as u16;
                    let mut p = vec![w];
                    p.extend(n.to_le_bytes());
                    p.extend(1u16.to_le_bytes());
                    if let Some((0, a)) = ask(&mut o, &mut s, &mut at, msg::READ_MANY, &p) {
                        if a.len() > 5 {
                            let mut rec = a[5..].to_vec();
                            for _ in 0..r.n(4) {
                                let k = r.n(rec.len() as u32) as usize;
                                rec[k] = if r.one_in(2) { r.n(16) as u8 } else { r.n(256) as u8 };
                            }
                            let to = if r.one_in(3) { r.n(1010) as u16 } else { n };
                            let mut p = vec![w];
                            p.extend(to.to_le_bytes());
                            p.push(rec.len() as u8);
                            p.extend(rec);
                            ask(&mut o, &mut s, &mut at, msg::WRITE_MANY, &p);
                        }
                    }
                }
                // the radio in use meanwhile
                _ => {
                    let k = r.n(KEYS.len() as u32) as usize;
                    o.down(k);
                    let ms = r.of(&[30, 30, 700]);
                    o.pass(ms, &mut r);
                    o.up(k);
                    o.world(&mut r);
                }
            }
            let ms = r.of(&[10, 60, 1000, 6000]);
            o.pass(ms, &mut r);
            if step % 100 == 99 {
                s = session(&mut o);
                let a = ask(&mut o, &mut s, &mut at, msg::INFO, &[]);
                assert_eq!(a.map(|a| a.0), Some(Status::Ok as u8), "seed {seed}, step {step}: the link still answers");
            }
            if r.one_in(300) {
                o.settle(&mut r);
                let (was, t, spi) = (o.stored(), o.t, o.spi.clone());
                o.app.unmount();
                o = Radio::on(spi, t);
                assert!(o.stored() == was, "seed {seed}, step {step}: the channels and zones after a restart");
                s = session(&mut o);
            }
        }
        assert!(!rt880_app::link::reboot_asked(), "never asked for");
        o.home(&mut r);
    }
}

/// Console's keys, messages and settings on a radio that may transmit (its region set, a callsign): never a key-up by PTT, an
/// emergency frequency's or the dialler's. All it can have sent is an APRS packet, and only from slot C as APRS mode holds it.
#[test]
fn the_cable_keys_nothing() {
    let _one = alone();
    let (mut packets, mut pages) = (0, std::collections::BTreeSet::new());
    for seed in seeds(3) {
        let mut r = Rnd(seed + 301);
        let mut o = Radio::on(Spi::new(), 5_000);
        o.app.set_value(Item::Region, 3);
        o.pass(10, &mut r);
        let (mut s, mut at) = (session(&mut o), 0.0);
        let mut set = ferrite_app_c::settings::Settings::DEFAULT;
        set.set_callsign(b"Q0AAA");
        for _ in 0..2500 {
            match r.n(12) {
                0 => {
                    set.aprs_mode = r.one_in(2);
                    (set.permit_on, set.dtmf_sidetone, set.tone_level) = (r.one_in(2), r.one_in(2), r.n(3) as u8);
                    let mut rec = Bytes(Vec::new());
                    set.save(&mut rec);
                    for (k, part) in rec.0.chunks(200).enumerate() {
                        let mut p = vec![what::SETTINGS, 0, 0];
                        p.extend(((k * 200) as u16).to_le_bytes());
                        p.extend((rec.0.len() as u16).to_le_bytes());
                        p.extend_from_slice(part);
                        ask(&mut o, &mut s, &mut at, msg::WRITE, &p);
                    }
                }
                1 => {
                    let p = [&[7u8][..], b"Q0BBB-7", &[2], b"hi"].concat();
                    ask(&mut o, &mut s, &mut at, msg::MSG_SEND, &p);
                }
                2 => {
                    // (half of them a channel onto slot C, which APRS mode may have)
                    let p = if r.one_in(2) { [2, 1, r.n(28) as u8, 0] } else { [r.n(3) as u8, 1 + r.n(6) as u8, r.n(30) as u8, 0] };
                    ask(&mut o, &mut s, &mut at, msg::TUNE, &p[..if p[1] == 1 { 4 } else { 3 }]);
                }
                3 => {
                    let f = r.of(&[14_550_000u32, 14_552_500, 43_350_000, 12_150_000, 15_680_000]);
                    let p = [&[r.n(3) as u8, 1][..], &f.to_le_bytes()].concat();
                    ask(&mut o, &mut s, &mut at, msg::SLOT, &p);
                }
                // remote PTT, and the other PTT's codes
                4 => {
                    let p = [r.of(&[0x80, 24, 25, 26, 0x81]), r.n(5) as u8, r.n(256) as u8, 0];
                    ask(&mut o, &mut s, &mut at, msg::KEY, &p[..2 + r.n(3) as usize]);
                }
                // the dialler (MENU 0 8 5 1): 1 2 3 and MENU, which is what sends them; and a message's callsign (MENU 0 5 2, #)
                5 if r.one_in(4) => {
                    let dial = [9, 9, 6, 17, 19, 15, 10, 10, 11, 12, 6];
                    let text = [9, 9, 6, 17, 15, 11, 21, 10, 11, 12, 6];
                    for code in r.of(&[dial, text]) {
                        ask(&mut o, &mut s, &mut at, msg::KEY, &[code, 2]);
                        pages.insert(format!("{:?}", o.app.screen()));
                    }
                    ask(&mut o, &mut s, &mut at, msg::KEY, &[9, 3]);
                }
                _ => {
                    let p = [r.n(24) as u8, r.n(5) as u8];
                    ask(&mut o, &mut s, &mut at, msg::KEY, &p);
                }
            }
            pages.insert(format!("{:?}", o.app.screen()).chars().take_while(|c| c.is_alphanumeric()).collect::<String>());
            let ms = r.of(&[10, 10, 60, 1000]);
            // (as the main loop: the cable, then what is due on the air if the channel is clear, before the app's next pass)
            for between in [true, false] {
                if !between {
                    o.pass(ms, &mut r);
                }
                if r.one_in(4) && o.app.packet_due(&mut [0; rt880_app::aprs::FRAME_MAX]).is_some() {
                    let c = o.app.slot(rt880_app::APRS_SLOT);
                    assert_eq!((c.f, c.mode, c.power, c.tone, c.offset, c.split), (14_480_000, 0, 0, 0, 0, false), "a packet, but slot C elsewhere");
                    assert!(o.app.aprs_on() && o.app.value(Item::Region) == 3 && o.tx.is_none());
                    packets += 1;
                }
            }
        }
        assert_eq!(o.overs, 0, "keyed with nobody at the radio");
        // and the radio could have: by its own PTT it does
        o.home(&mut r);
        if o.app.scanning() {
            // (a slot isn't set under a scan: SIDE2 stops it)
            o.down(18);
            o.pass(30, &mut r);
            o.up(18);
            o.pass(1100, &mut r);
        }
        (set.aprs_mode, o.live) = (false, Live::new());
        o.app.set_all(&set);
        o.app.set_value(Item::Region, 3);
        o.pass(10, &mut r);
        // (145.500 FM, no tones, no shift, on the VFO)
        let p = [&[o.app.active() as u8, 0xBB][..], &14_550_000u32.to_le_bytes(), &[0; 10]].concat();
        let a = ask(&mut o, &mut s, &mut at, msg::SLOT, &p);
        assert_eq!(a.as_ref().map(|a| a.0), Some(0), "{:?} on {:?}, scanning {}", a.as_ref().map(|a| String::from_utf8_lossy(&a.1).into_owned()), o.app.screen(), o.app.scanning());
        for _ in 0..20 {
            // (a page or a prompt closed first; one key-up in twelve is refused by this side)
            o.down(PTT);
            o.pass(30, &mut r);
            o.up(PTT);
            o.pass(30, &mut r);
            o.live.tx_state = 0;
        }
        assert!(o.overs > 0, "seed {seed}: {:?}, {:?}", o.app.screen(), o.app.slot(o.app.active()));
    }
    assert!(packets as usize > 6 * seeds(3).len(), "{packets} packets");
    // (a part has three seeds: too few to have been on each)
    assert!(std::env::var("SOAK_PART").is_ok() || ["Home", "Dtmf", "Text", "Edit", "Scan"].iter().all(|p| pages.contains(*p)), "{pages:?}");
}

/// Power cut in the middle of any erase or program, again and again on the same flash: everything but the channel being
/// changed is as it was, and that one is as before or as asked.
#[test]
fn power_cuts_lose_only_the_change_they_cut() {
    let _one = alone();
    for seed in seeds(4) {
        let mut r = Rnd(seed + 201);
        let spi = Spi::new();
        let mut app = App::new();
        assert_eq!(spi.mount(&mut app), Mounted::Made);
        let first = DEMO.iter().map(|z| z.chans.len()).sum::<usize>();
        let any = app.store().get(0).unwrap();
        let mut model: Vec<Option<(u32, [u8; 16], u16)>> = (0..1000).map(|n| app.store().get(n).map(|c| (c.rx, c.name, c.zone))).collect();
        assert_eq!(model.iter().flatten().count(), first);
        for round in 0..400 {
            let (most, far) = (r.of(&[1000, 130, 30]), r.of(&[4, 70, 140]));
            let n = r.n(most) as u16;
            let cut = spi.0.borrow().ops + 1 + r.n(far);
            spi.0.borrow_mut().cut_after = (!r.one_in(4)).then_some(cut);
            let old = model[n as usize];
            let (new, done) = if r.one_in(4) {
                (None, app.store_mut().delete(n))
            } else {
                let mut c = any;
                c.num = n;
                c.rx = 14_400_000 + r.n(80) * 1250;
                c.name[0] = b'A' + r.n(26) as u8;
                c.zone = r.n(6) as u16;
                (Some((c.rx, c.name, c.zone)), app.store_mut().put(c))
            };
            spi.0.borrow_mut().cut_after = None;
            app.unmount();
            app = App::new();
            let how = spi.mount(&mut app);
            assert!(matches!(how, Mounted::Found | Mounted::Recovered), "seed {seed}, round {round}: {how:?}");
            for m in 0..1000u16 {
                let is = app.store().get(m).map(|c| (c.rx, c.name, c.zone));
                if m == n {
                    assert!(is == new || done.is_err() && is == old, "seed {seed}, round {round}: channel {m} is neither");
                    model[m as usize] = is;
                } else {
                    assert!(is == model[m as usize], "seed {seed}, round {round}: channel {m} changed with {n}");
                }
            }
        }
    }
}
