//! The cable with anything at all on it: every message Ferrite's protocol has (and the numbers it hasn't), whole frames with
//! right checks, their lengths, indexes and offsets at their edges, records as Console writes them with bytes changed, parts out
//! of order, frames damaged, cut into pieces or sent faster than they are answered, while the radio is used, transmits, asks for
//! its PIN or is in channel-only mode. With overflow checks, which the radio's build hasn't.
//!
//! What has to hold after every frame:
//! - no panic, and an answer (or a stream's end) in a bounded number of passes;
//! - nothing written outside the store's sectors, nor to the fonts' and pages' areas but the very bytes a DATA_WRITE named;
//!   nothing programmed over what isn't erased; nothing at all while transmitting;
//! - whatever is sent back is a frame with a right check, and the PIN is in none of them but a raw read of the flash;
//! - nothing keys the transmitter, and the PIN asked at the start stays asked;
//! - a packet (ours, or of KISS's app) is due only where and when the radio may send one: slot C as APRS mode holds it, on the
//!   region's frequency at Low, a callsign, the battery, not while keyed, nor in HF mode, nor before the PIN; and it ends in time;
//! - while KISS has the cable nothing of the link's comes back but to Console's first question, which gives the cable back.
//!
//! FUZZ=N runs N times as long as usual: "FUZZ=100 cargo test --release --test fuzz".
use ferrite_app_c::aprs_live::uaprs::kiss::{encode, Decoder, Params};
use ferrite_app_c::aprs_live::{kiss_frame, FRAME_MAX};
use ferrite_app_c::persist::{Persist, Sink};
use ferrite_app_c::settings::Settings;
use ferrite_core_c::link::{build, msg, parse, what, ANSWER, MAX_PAYLOAD, MAX_WIRE};
use rt880_app::decoders::Kind;
use rt880_app::link::{Link, Port};
use rt880_app::model::{Cmd, Item};
use rt880_app::store::{channel_save, zone_save, Done, Flash, FAULT, SECTOR};
use rt880_app::{App, Ev, Key, Live, Screen};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;

/// The theme and the transmitter's flag are one for the whole process, as on the radio: one test at a time.
fn alone() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

fn times() -> u32 {
    std::env::var("FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

fn first_seed() -> u64 {
    std::env::var("SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

#[derive(Clone)]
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
    fn b(&mut self) -> u8 {
        if self.one_in(2) { self.of(&[0, 1, 2, 3, 4, 5, 9, 31, 32, 63, 64, 65, 127, 128, 200, 231, 232, 233, 240, 254, 255]) } else { self.next() as u8 }
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.b()).collect()
    }
    /// An index: mostly one there may be something at, else an edge.
    fn index(&mut self) -> u16 {
        match self.n(6) {
            0 => self.of(&[0, 1, 5, 23, 24, 25, 31, 32, 33, 62, 63, 64, 126, 998, 999, 1000, 1001, 4095, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF]),
            1 => self.next() as u16,
            2 => self.n(1000) as u16,
            _ => self.n(30) as u16,
        }
    }
    /// An address, near where something begins or ends.
    fn addr(&mut self) -> u32 {
        const EDGES: [u32; 24] = [0x343000, 0x352000, 0, 0x1000, 0x2000, 0xC6000, 0xD2000, 0xD5000, 0xD8000, 0xEE000, 0xF0000, 0xF4000, 0xFC000, 0x100000, 0x126000, 0x3DD000, 0x3FD000, 0x3FF000, 0x400000, 0x0800_0000, 0x0804_0000, 0x8000_0000, 0xFFFF_F000, 0xFFFF_FFFF];
        match self.n(4) {
            0 => self.next() as u32,
            1 => self.of(&EDGES).wrapping_add(((self.n(17) as i32 - 8) * self.of(&[1, 64, 256, 4096])) as u32),
            2 => 0xF4000 + self.n(9) * 4096 + if self.one_in(2) { 0 } else { self.n(64) * 64 },
            _ => 0x3DD000 + self.n(33) * 4096 + if self.one_in(2) { 0 } else { self.n(64) * 64 },
        }
    }
}

/// The whole SPI flash. What isn't the app's is noise nobody may change.
struct Chip {
    mem: Vec<u8>,
    /// The address and length a DATA_WRITE being answered named.
    raw: Option<(u32, u32)>,
    keyed: bool,
    ops: u64,
    raw_ops: u64,
    /// One write in so many doesn't take.
    bad: Option<(u32, Rnd)>,
}

#[derive(Clone)]
struct Spi(Rc<RefCell<Chip>>);

/// The channels' positions and the range presets; the waypoints; the store, the messages, the satellites and the logs; what APRS keeps, and
/// what the decoders heard.
const STORE: [std::ops::Range<u32>; 4] = [0x0D_2000..0x0D_5000, WPS, 0x0D_8000..0x0F_4000, 0x0F_C000..0x10_0000];
const WPS: std::ops::Range<u32> = 0x0D_5000..0x0D_6000;
const FONTS: std::ops::Range<u32> = 0x0F_4000..0x0F_C000;
/// Where nothing of the stock firmware's is, and the pages may be: where they are, overlay::ours says.
const FREE: [std::ops::Range<u32>; 3] = [0x3D_D000..0x3F_F000, 0x34_3000..0x35_2000, 0x0C_6000..0x0D_2000];

fn pages(a: u32, n: u32) -> bool {
    rt880_app::overlay::ours(a, n) && FREE.iter().any(|r| within(r, a, n))
}

fn store(a: u32, n: u32) -> bool {
    STORE.iter().any(|r| within(r, a, n))
}

fn within(r: &std::ops::Range<u32>, a: u32, n: u32) -> bool {
    a >= r.start && a as u64 + n as u64 <= r.end as u64
}

impl Spi {
    fn new() -> Spi {
        let mut r = Rnd(77);
        let mut mem: Vec<u8> = (0..0x8_0000).flat_map(|_| r.next().to_le_bytes()).collect();
        for a in (0..mem.len() as u32).step_by(SECTOR as usize).filter(|&a| store(a, 1) || FONTS.contains(&a) || pages(a, SECTOR)) {
            mem[a as usize..][..SECTOR as usize].fill(0xFF);
        }
        Spi(Rc::new(RefCell::new(Chip { mem, raw: None, keyed: false, ops: 0, raw_ops: 0, bad: None })))
    }

    /// Every byte the app may never change.
    fn others(&self) -> u64 {
        let c = self.0.borrow();
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for (at, w) in c.mem.chunks(8).enumerate() {
            let a = at as u32 * 8;
            if !store(a, 1) && !FONTS.contains(&a) && !pages(a, 1) {
                h = (h ^ u64::from_le_bytes(w.try_into().unwrap())).wrapping_mul(0x100_0000_01b3);
            }
        }
        h
    }

    fn may(&self, a: u32, n: u32) -> bool {
        let mut c = self.0.borrow_mut();
        assert!(!c.keyed, "{a:#x}+{n} written on the air");
        c.ops += 1;
        if !store(a, n) {
            assert_eq!(c.raw, Some((a, n)), "written, and nobody asked for it");
            assert!(within(&FONTS, a, n) || pages(a, n), "{a:#x}+{n} written");
            c.raw_ops += 1;
        }
        !c.bad.as_mut().is_some_and(|(k, r)| r.one_in(*k))
    }
}

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        let c = self.0.borrow();
        let a = a as usize;
        b.copy_from_slice(&c.mem[a..a + b.len()]);
    }

    fn erase(&mut self, a: u32) -> Done {
        assert_eq!(a % SECTOR, 0);
        let ok = self.may(a, SECTOR);
        let n = if ok { SECTOR } else { SECTOR / 2 } as usize;
        self.0.borrow_mut().mem[a as usize..a as usize + n].fill(0xFF);
        if ok { Ok(()) } else { Err(FAULT) }
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert!(!d.is_empty() && d.len() <= 256 && a / 256 == (a + d.len() as u32 - 1) / 256, "{a:#x}+{}: across a page", d.len());
        let ok = self.may(a, d.len() as u32);
        let mut c = self.0.borrow_mut();
        let n = if ok { d.len() } else { d.len() / 2 };
        for (m, x) in c.mem[a as usize..].iter_mut().zip(&d[..n]) {
            *m &= x;
        }
        let took = c.mem[a as usize..a as usize + d.len()] == *d;
        // (a DATA_WRITE over what isn't erased says so, as the radio's driver does; the store never does that)
        assert!(took || !ok || !store(a, 1) || c.bad.is_some(), "{a:#x}+{}: programmed over what isn't erased", d.len());
        if took { Ok(()) } else { Err(FAULT) }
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

fn packet(src: &str, info: &[u8]) -> Vec<u8> {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let mut o = [0u8; ferrite_app_c::aprs_live::FRAME_MAX];
    let n = Frame::new(a(src), a("APRS"), &[], info).unwrap().write(&mut o).unwrap();
    o[..n].to_vec()
}

const KEYS: [Key; 20] = [
    Key::Digit(0), Key::Digit(1), Key::Digit(2), Key::Digit(3), Key::Digit(4), Key::Digit(5), Key::Digit(6), Key::Digit(7), Key::Digit(8), Key::Digit(9),
    Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Star, Key::Hash, Key::Ptt, Key::Side1, Key::Side2, Key::Alarm,
];
/// The PIN: no answer but a raw read may have it, as the number or as its digits.
const PIN: u32 = 864_209;
const PIN_TEXT: &[u8] = b"864209";

struct Radio {
    app: App,
    link: Link,
    spi: Spi,
    fb: ferrite_ui_c::fb::FrameBuffer,
    live: Live,
    t: u32,
    keyed: bool,
    /// It has a GPS receiver (the RT-880G), which says something each second.
    gps: bool,
    seq: u8,
    sent: u64,
    restarts: u32,
    statuses: [u64; 16],
    records: Records,
    /// PTT's line, down.
    ptt: bool,
    /// The bytes the cable has lost, and the frames KISS's app has sent since it had the cable.
    lost: u32,
    kissed: Vec<Vec<u8>>,
    /// It left the cable without a word: what it sent last may be there still.
    app_left: bool,
    /// The packets that went out: the radio's own, KISS's.
    packets: [u64; 2],
}

/// What Console would send, to change bytes in.
struct Records {
    settings: Vec<u8>,
    channel: Vec<u8>,
    zone: Vec<u8>,
    sats: Vec<Vec<u8>>,
    info: Vec<u8>,
    preset: Vec<u8>,
    waypoint: Vec<u8>,
    /// APRS's own settings, as the radio gives them.
    aprs: Vec<u8>,
}

/// What the receiver says: made up, the fix lost now and then.
fn nmea(t: u32) -> Vec<u8> {
    let s = t / 1000 % 60;
    let (v, q) = if t / 1000 % 300 < 200 { ('A', 1) } else { ('V', 0) };
    let l = [format!("GNGGA,1200{s:02}.000,0030.{s:02}00,N,00100.0000,E,{q},09,0.9,71.2,M,,M,,"), format!("GNRMC,1200{s:02}.000,{v},0030.{s:02}00,N,00100.0000,E,12.6,{s}.3,071026,,,A,V"), "GPGSV,1,1,02,02,45,080,42,05,30,150,40,0".into()];
    l.iter().map(|t| format!("${t}*{:02X}\r\n", t.bytes().fold(0, |a, b| a ^ b))).collect::<String>().into_bytes()
}

fn records() -> Records {
    const FILE: &str = include_str!("../../../console/tests/e2e/fixtures/satellites/sats.json");
    let mut settings = Bytes(vec![]);
    // (a callsign and APRS mode, or the first record written ends every packet)
    let mut s = Settings::DEFAULT;
    s.set_callsign(b"Q0TEST");
    s.aprs_mode = true;
    s.save(&mut settings);
    let mut app = App::new();
    app.mount(Box::leak(Box::new(Spi::new())));
    let (mut channel, mut zone) = (Bytes(vec![]), Bytes(vec![]));
    channel_save(&app.store().get(1).unwrap(), &mut channel);
    zone_save(&app.store().zone_name(0), &app.store().zone_cfg(0), &mut zone);
    let file = ferrite_console_core::sats::parse(FILE).unwrap();
    let info = ferrite_console_core::sats::info_record(Some(-12), file.built, file.built + 100);
    let w = ferrite_console_core::lists::Waypoint { name: "A place".into(), lat: 10_000_000, lon: 20_000_000, source: "link".into() };
    let waypoint = ferrite_console_core::lists::waypoint_record(Some(&w)).to_vec();
    let range = ferrite_app_c::data::RangePreset { name: ferrite_ui_c::text::Buf::from(b"Range"), start: 14_400_000, end: 14_800_000, step: 10, mode: 1, narrow: true, skips: 0, resume: 0 };
    let preset = ferrite_console_core::presets::preset_record(&range);
    Records { aprs: vec![], preset, settings: settings.0, channel: channel.0, zone: zone.0, sats: file.sats.iter().map(|s| s.record.clone()).collect(), info, waypoint }
}

impl Radio {
    fn with_gps(mut self, on: bool) -> Radio {
        self.gps = on;
        self.pass(1_000, false);
        self
    }

    fn on(spi: Spi, t: u32, records: Records) -> Radio {
        let mut app = App::new();
        app.mount(Box::leak(Box::new(spi.clone())));
        app.power_on();
        let mut o = Radio { app, link: Link::new(), spi, fb: ferrite_ui_c::fb::FrameBuffer::new(), live: Live::new(), t, keyed: false, gps: false, seq: 0, sent: 0, restarts: 0, statuses: [0; 16], records, ptt: false, lost: 0, kissed: vec![], app_left: false, packets: [0; 2] };
        o.pass(10, false);
        o.send(&[0]);
        o
    }

    fn restart(self) -> Radio {
        let Radio { mut app, spi, sent, restarts, statuses, records, gps, packets, .. } = self;
        app.unmount();
        Radio { sent, restarts: restarts + 1, statuses, packets, ..Radio::on(spi, 5_000, records) }.with_gps(gps)
    }

    fn air(&mut self, on: bool) {
        self.keyed = on;
        self.live.tx_state = on as u8;
        self.spi.0.borrow_mut().keyed = on;
        rt880_app::overlay::TX_ARMED.store(on, Relaxed);
    }

    /// Once round the main loop; whether the radio asked to be started again.
    fn pass(&mut self, dt: u32, draw: bool) -> bool {
        let was = self.t;
        self.t = self.t.wrapping_add(dt);
        if self.gps && was / 1000 != self.t / 1000 && self.app.gps_line().is_some() {
            self.app.gps_rx(&nmea(self.t), rt880_app::gps::Line::default());
        }
        self.app.tick(self.t, &self.live);
        let again = self.cmds(false);
        // (what comes with nothing asked: events)
        let mut out = Wire(vec![]);
        self.link.poll(&mut self.app, &mut out);
        self.read(&out.0);
        if draw {
            self.app.render(&mut self.fb);
        }
        again
    }

    fn cmds(&mut self, cable: bool) -> bool {
        let mut again = false;
        while let Some(c) = self.app.pop_cmd() {
            match c {
                Cmd::Tx(true) | Cmd::TxEmergency => {
                    assert!(!cable, "keyed by the cable");
                    self.air(true);
                }
                Cmd::Dtmf(_) => assert!(!cable, "digits sent by the cable"),
                Cmd::Tx(false) | Cmd::TxCut => {
                    self.app.cw_id_done(false);
                    self.air(false);
                }
                Cmd::Restart => again = true,
                _ => {}
            }
        }
        again
    }

    fn frame(&mut self, ty: u8, p: &[u8]) -> Vec<u8> {
        self.seq = self.seq.wrapping_add(1);
        let mut w = [0u8; MAX_WIRE];
        let n = build(ty, self.seq, p, &mut w).expect("a frame");
        w[..n].to_vec()
    }

    /// Bytes in as the UART's ring hands them over; everything sent back.
    fn send(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Wire(vec![]);
        for &b in bytes {
            let mut k = 0;
            while !self.link.ready() {
                self.link.poll(&mut self.app, &mut out);
                k += 1;
                assert!(k < 3, "a frame isn't taken");
            }
            self.link.feed(b);
        }
        let mut k = 0;
        loop {
            self.link.poll(&mut self.app, &mut out);
            if !self.link.busy() {
                break;
            }
            k += 1;
            assert!(k < 20_000, "a stream without an end");
        }
        out.0
    }

    /// What came back: whole frames with right checks, no PIN in any.
    fn read(&mut self, back: &[u8]) -> Vec<(u8, u8, Vec<u8>)> {
        let mut out = vec![];
        assert!(back.is_empty() || back.last() == Some(&0), "a frame not ended");
        for f in back.split_inclusive(|&b| b == 0) {
            let mut f = f[..f.len() - 1].to_vec();
            let a = parse(&mut f).unwrap_or_else(|_| panic!("a bad frame sent"));
            assert!(a.ty & ANSWER != 0 || a.ty == msg::EVENT, "{:#x} sent", a.ty);
            if a.ty == msg::EVENT {
                assert!(!a.payload.is_empty());
            } else {
                assert!((a.payload[0] as usize) < 16, "status {}", a.payload[0]);
                self.statuses[a.payload[0] as usize] += 1;
            }
            if a.ty != msg::DATA_READ | ANSWER {
                let has = |w: &[u8]| a.payload.windows(w.len()).any(|x| x == w);
                assert!(!has(&PIN.to_le_bytes()) && !has(PIN_TEXT), "the PIN in an answer to {:#x}", a.ty & !ANSWER);
            }
            out.push((a.ty, a.seq, a.payload.to_vec()));
        }
        out
    }

    fn kiss_on(&self) -> bool {
        self.app.get(Item::AprsMode) == 2 && self.app.screen() != Screen::Edit(Item::AprsMode)
    }

    /// KISS has the cable (0 5 3, Console's keys too): Console's first question gives it back, whatever was in the middle.
    fn free(&mut self) {
        let left = std::mem::take(&mut self.app_left);
        if !self.kiss_on() {
            if left {
                // (the radio's keys ended it, in the middle of something: Console begins with a 0, as ever)
                let back = self.send(&[0]);
                self.read(&back);
            }
            return;
        }
        let mut out = Wire(vec![]);
        self.link.poll(&mut self.app, &mut out);
        assert!(out.0.is_empty(), "KISS has the cable: {:x?}", out.0);
        // (a frame that waits has its 5 s, but not while PTT is held)
        if !self.link.ready() && self.keyed {
            self.press(false);
        }
        // (nor is it only one: a C0 in the question ends a frame the app left open, and that has its 5 s then)
        let mut w = vec![0];
        w.extend(self.frame(msg::HELLO, &[]));
        let mut back = vec![];
        for b in w {
            for _ in 0..60 {
                if !self.link.ready() {
                    self.pass(100, false);
                }
            }
            back.extend(self.send(&[b]));
        }
        let back: Vec<u8> = back.into_iter().skip_while(|&b| b == 0).collect();
        let got = self.read(&back);
        assert_eq!(got.iter().map(|a| a.0).collect::<Vec<_>>(), [msg::HELLO | ANSWER]);
        assert_eq!(self.app.get(Item::AprsMode), 0);
    }

    /// The end of the main loop's pass (radio/src/main.rs, `Rx::aprs`), the channel clear: the packet that is due goes out.
    fn packet(&mut self, asked: bool, whole: bool) {
        let home = self.app.aprs_home() && !self.app.tone_searching() && !self.app.hunting();
        let mut f = [0u8; FRAME_MAX];
        if self.keyed || self.ptt || !home {
            return;
        }
        let Some((n, (flags, gain))) = self.link.packet_due(&mut self.app, &mut f) else { return };
        let (f, sl) = (&f[..n], self.app.slot(rt880_app::APRS_SLOT).air());
        let region = self.app.get(Item::Region);
        let want = ferrite_app_c::aprs::region_freq((region as usize).checked_sub(1).map(|k| ferrite_core_c::txplan::Region::ALL[k]));
        assert_eq!((sl.tx_f(), sl.f, sl.mode, sl.power, sl.tone, sl.chan), (want, want, 0, 0, 0, None), "a packet elsewhere");
        assert!(!asked, "a packet before the PIN");
        // (with no region it is Ferrite's Other: 2 m is allowed, 144.390 MHz the frequency)
        assert!(self.app.aprs_on() && !self.live.battery_cutoff);
        assert!(!matches!(self.app.screen(), Screen::Hf | Screen::Fox | Screen::Tx | Screen::Edit(Item::Region)), "{:?}", self.app.screen());
        let call = String::from_utf8_lossy(self.app.settings().callsign.as_bytes()).into_owned();
        assert!(!call.is_empty() && call != "N0CALL", "a packet with no callsign");
        // the bits it takes with one stuffed after every five: well within the transmitter's own 5 s
        let ms = (flags as u32 * 8 + (n as u32 + 2) * 48 / 5 + 24) * 1000 / 1200;
        assert!((15..=FRAME_MAX).contains(&n) && (15..=150).contains(&flags) && [75, 90, 105].contains(&gain) && ms < 4000, "{n} bytes, {flags} flags, {gain}: {ms} ms");
        let kiss = self.app.get(Item::AprsMode) == 2;
        if kiss {
            assert!(self.kissed.iter().any(|k| k == f), "not one of the app's: {f:x?}");
        } else {
            let ssid = self.app.get(Item::Ssid);
            let from: String = f[7..13].iter().map(|c| (c >> 1) as char).collect();
            assert_eq!((from.trim_end(), f[13] >> 1 & 15), (call.as_str(), ssid), "not from us");
        }
        self.packets[kiss as usize] += 1;
        self.t = self.t.wrapping_add(ms);
        self.link.packet_sent(&mut self.app, if whole { Ok(ms) } else { Err("cut off") });
    }

    /// One heard: KISS's app has it too, as it was.
    fn hear(&mut self, f: &[u8]) {
        let mut out = Wire(vec![]);
        self.link.packet(&mut self.app, f, &mut out);
        let (mut dec, mut par) = (Decoder::<330>::new(), Params::default());
        let got: Vec<Vec<u8>> = out.0.iter().filter_map(|&b| dec.push(b).and_then(|r| kiss_frame(&r, &mut par).map(<[u8]>::to_vec))).collect();
        assert!(got.is_empty() == out.0.is_empty() && got.iter().all(|g| g == f));
    }

    /// An app on the PC, KISS chosen on the radio: frames good and bad, of every length, one after another or far too many at once,
    /// its settings, Console's own messages; PTT and keys meanwhile. Then the radio's keys or Console end it, or nobody yet.
    fn kiss(&mut self, r: &mut Rnd, asked: bool) -> bool {
        if self.keyed {
            return false;
        }
        self.app.set_value(Item::AprsMode, 2);
        self.kissed.clear();
        let mut again = self.pass(10, false);
        let (mut ring, mut dec, mut par) = (VecDeque::new(), Decoder::<330>::new(), Params::default());
        for _ in 0..r.of(&[1, 4, 15, 40]) {
            let mut b = vec![];
            match r.n(12) {
                0 => {
                    let n = r.n(600) as usize;
                    b = r.bytes(n);
                }
                // (HELLO alone is Console's)
                1 | 2 => {
                    let n = r.n(12) as usize;
                    let ty = r.of(&[msg::INFO, msg::READ, msg::WRITE, msg::KEY, msg::REBOOT, msg::DATA_WRITE, msg::MSG_SEND, msg::BEACON, msg::DELETE]);
                    let p = r.bytes(n);
                    b.push(0);
                    b.extend(self.frame(ty, &p));
                }
                3 => {
                    b.push(0);
                    b.extend(self.frame(msg::HELLO, &[]));
                    let k = 1 + r.n(b.len() as u32 - 2) as usize;
                    b[k] ^= 1 << r.n(8);
                }
                4 => b.extend([0xC0, r.n(8) as u8, r.b(), 0xC0]),
                _ => for _ in 0..r.of(&[1, 1, 2, 9, 40]) {
                    let n = r.of(&[0, 1, 30, 120, 200, 254, 255]);
                    let info = r.bytes(n);
                    let mut f = packet(&format!("Q{}APP", r.n(9)), &info);
                    if r.one_in(5) {
                        let n = r.of(&[1, 14, 15, 16, 327, 328, 329, 400, 511, 512, 700]);
                        let x = r.b();
                        f.resize(n, x);
                    }
                    let mut k = vec![];
                    encode(r.one_in(20) as u8, &f, |x| k.push(x));
                    match r.n(12) {
                        0 => k.truncate(r.n(k.len() as u32) as usize),
                        1 => { let at = r.n(k.len() as u32) as usize; k[at] = r.b() }
                        _ => {}
                    }
                    b.extend(k);
                },
            }
            for x in b {
                if ring.len() < 2047 { ring.push_back(x) } else { self.lost += 1 }
            }
            for _ in 0..r.of(&[1, 10, 60, 700]) {
                let on = self.kiss_on();
                self.t = self.t.wrapping_add(10);
                self.app.tick(self.t, &self.live);
                again |= self.cmds(false);
                if self.link.overrun(&mut self.app, self.lost) {
                    ring.clear();
                }
                for _ in 0..64 {
                    if !self.link.ready() {
                        break;
                    }
                    let Some(x) = ring.pop_front() else { break };
                    self.link.feed(x);
                    if let Some(k) = dec.push(x) {
                        self.kissed.extend(kiss_frame(&k, &mut par).map(<[u8]>::to_vec));
                    }
                }
                let mut out = Wire(vec![]);
                self.link.poll(&mut self.app, &mut out);
                // (Low Power Mode or the radio's keys may have ended it: what the ring still has is Console's then)
                let (kiss, reboot) = (on && self.kiss_on(), rt880_app::link::reboot_asked());
                assert!(!kiss || out.0.is_empty() && !reboot, "KISS has the cable: {:x?}", out.0);
                match r.n(200) {
                    0..=30 => self.packet(asked, !r.one_in(9)),
                    31 => self.hear(&packet("Q7HRD", b":Q0TEST   :for the app{7")),
                    32 => again |= self.press(true),
                    33..=36 => again |= self.press(false),
                    37 if !self.keyed => again |= self.tap(r.of(&KEYS), r.one_in(3)),
                    _ => {}
                }
            }
            if again {
                return true;
            }
        }
        match r.n(4) {
            // as the radio's keys do; what was in the ring is then Console's rubbish
            0 => {
                self.app.set_value(Item::AprsMode, r.n(2) as u8);
                again |= self.pass(10, false);
            }
            1 => {}
            _ => {
                for x in ring.into_iter().take(300).chain([0xC0, 0, 1, 2]) {
                    if self.link.ready() && x != 0 {
                        self.link.feed(x);
                    }
                }
                self.free();
            }
        }
        self.app_left = true;
        again
    }

    /// PTT down or up.
    fn press(&mut self, down: bool) -> bool {
        self.ptt = down;
        self.app.key(if down { Ev::Down(Key::Ptt) } else { Ev::Up(Key::Ptt) });
        self.pass(10, false)
    }

    fn tap(&mut self, k: Key, long: bool) -> bool {
        self.app.key(Ev::Down(k));
        let mut again = self.pass(if long { 600 } else { 30 }, false);
        self.app.key(if long { Ev::Long(k) } else { Ev::Short(k) });
        self.app.key(Ev::Up(k));
        again |= self.pass(10, false);
        if k == Key::Ptt {
            self.ptt = false;
        }
        again
    }

    /// Straight to a page of the menu, and a few keys there: APRS mode, HF mode, fox hunt, the region, a position, the beacons,
    /// a preset's scan, "Beacon now".
    fn menu(&mut self, r: &mut Rnd) -> bool {
        let mut again = self.tap(Key::Exit, true) | self.tap(Key::Exit, true);
        let path: &[u8] = r.of(&[&b"053"[..], b"053", b"033", b"033", b"047", b"094", b"069", b"0561", b"014", b"051", b"052", b"0597"]);
        again |= self.tap(Key::Menu, false);
        for d in path {
            again |= self.tap(Key::Digit(d - b'0'), false);
        }
        for _ in 0..r.n(6) {
            let k = r.of(&[Key::Up, Key::Up, Key::Down, Key::Menu, Key::Menu, Key::Exit, Key::Side2, Key::Digit(4), Key::Digit(5), Key::Ptt]);
            again |= self.tap(k, r.one_in(4));
        }
        again
    }

    /// The PIN typed, where it is asked for.
    fn unlock(&mut self) {
        if self.app.screen() == Screen::Pin(0) {
            for d in PIN_TEXT.iter().map(|c| Key::Digit(c - b'0')).chain([Key::Menu]) {
                self.tap(d, false);
            }
        }
    }

    /// Left alone for some minutes, on home and set up for APRS, one or two stations about: what is due goes out.
    fn quiet(&mut self, r: &mut Rnd, asked: bool) -> bool {
        self.live = Live::new();
        let mut again = self.press(false);
        for _ in 0..4 {
            again |= self.tap(Key::Exit, true);
        }
        let mut s = *self.app.settings();
        s.set_callsign(b"Q0TEST");
        (s.lpm, s.region) = (0, r.of(&[1, 2, 3]));
        self.app.set_all(&s);
        self.app.set_value(Item::AprsMode, 1);
        for k in 0..r.of(&[20, 200, 600]) {
            again |= self.pass(r.of(&[100, 100, 1000, 7000]), false);
            if again {
                return true;
            }
            match r.n(40) {
                0 if !self.keyed => self.hear(&packet("Q1TST-7", format!(":Q0TEST   :text {k}{{{k}").as_bytes())),
                1 => { self.ask(msg::BEACON, &[]); }
                2 => { self.ask(msg::MSG_SEND, b"\x05Q1TST\x05hello"); }
                // an over of the user's, whatever is due
                3 => again |= self.press(true),
                4 | 5 => again |= self.press(false),
                _ => {}
            }
            self.packet(asked, !r.one_in(9));
        }
        again | self.press(false)
    }

    /// One good frame, answered.
    fn ask(&mut self, ty: u8, p: &[u8]) -> Vec<(u8, u8, Vec<u8>)> {
        self.free();
        self.sent += 1;
        // the only write outside the store: what this names
        let raw = match (ty, p) {
            (msg::DATA_WRITE, [op, a, b, c, d, rest @ ..]) => Some((u32::from_le_bytes([*a, *b, *c, *d]), if *op == 0 { SECTOR } else { rest.len() as u32 })),
            _ => None,
        };
        self.spi.0.borrow_mut().raw = raw;
        let w = self.frame(ty, p);
        let seq = self.seq;
        let back = self.send(&w);
        self.spi.0.borrow_mut().raw = None;
        let got = self.read(&back);
        assert!(got.iter().any(|a| a.0 & !ANSWER == ty && a.1 == seq || a.0 == msg::STREAM_MORE | ANSWER && a.1 == seq), "no answer to {ty:#x} {p:x?}: {got:x?}");
        if ty == msg::REBOOT {
            assert_eq!(rt880_app::link::reboot_asked(), !self.keyed && got[0].2[0] == 0);
        }
        got
    }

    /// A record with a few bytes changed, or its length.
    fn mutated(&self, r: &mut Rnd, rec: &[u8]) -> Vec<u8> {
        let mut v = rec.to_vec();
        for _ in 0..r.of(&[0, 0, 1, 1, 2, 5]) {
            if !v.is_empty() {
                let k = r.n(v.len() as u32) as usize;
                v[k] = r.b();
            }
        }
        if r.one_in(12) {
            v.truncate(r.n(v.len() as u32 + 1) as usize);
        }
        if r.one_in(20) {
            let n = r.n(6) as usize;
            v.extend(r.bytes(n));
        }
        v
    }

    fn many(&self, r: &mut Rnd) -> Vec<u8> {
        let w = r.of(&[what::CHANNEL, what::CHANNEL, what::ZONE, what::DTMF, what::PAGER_NAME, what::SAT, what::SAT, what::SAT_INFO, what::SETTINGS, what::PRESET, what::PRESET, what::PRESET_SKIPS, what::POSITION, what::POSITION, what::WAYPOINT, what::WAYPOINT, what::CONTACT, what::CONTACT, what::QUICK, 0, 0xFF]);
        let mut p = vec![w];
        for _ in 0..r.of(&[1, 1, 1, 2, 3, 6]) {
            let rec = match w {
                _ if r.one_in(8) => vec![],
                what::CHANNEL => self.mutated(r, &self.records.channel),
                what::ZONE => self.mutated(r, &self.records.zone),
                what::SAT => {
                    let k = r.n(self.records.sats.len() as u32) as usize;
                    self.mutated(r, &self.records.sats[k])
                }
                what::SAT_INFO => self.mutated(r, &self.records.info),
                what::WAYPOINT => self.mutated(r, &self.records.waypoint),
                what::PRESET => self.mutated(r, &self.records.preset),
                what::PRESET_SKIPS => {
                    let l: Vec<u8> = (0..r.of(&[0, 1, 2, 9, 48, 49])).flat_map(|_| (14_390_000 + r.n(420_000)).to_le_bytes()).collect();
                    self.mutated(r, &l)
                }
                // 10 of the callsign, 12 of the name, 1: delete it
                what::CONTACT => {
                    let mut c = [0u8; 23];
                    let call = r.of(&["Q1TST", "Q0TEST-1", "Q9A-15", "q1", "Q1", "Q123456789", "", "Q 1TST"]).to_string();
                    let call = if r.one_in(3) { call } else { format!("Q{}C", r.n(40)) };
                    c[..call.len()].copy_from_slice(call.as_bytes());
                    c[10..14].copy_from_slice(b"Name");
                    c[22] = r.one_in(5) as u8;
                    self.mutated(r, &c)
                }
                what::QUICK => {
                    let t = [&[r.of(&[0, 1, 1, 1, 0xFF])][..], &vec![r.of(b"aZ ~|"); r.of(&[0, 1, 30, 67, 68]) as usize]].concat();
                    self.mutated(r, &t)
                }
                what::PAGER_NAME => {
                    let name = r.of(&["Fire hall 3", "Twelve chars", "x", "", " ", "a\x07b"]);
                    let mut c = [&(if r.one_in(6) { r.n(1 << 22) } else { r.n(20) }).to_le_bytes(), name.as_bytes()].concat();
                    c.resize(16, 0);
                    self.mutated(r, &c)
                }
                what::POSITION => {
                    let (lat, lon) = (r.n(1_800_000_001) as i32 - 900_000_000, r.n(3_600_000_001) as i64 - 1_800_000_000);
                    self.mutated(r, &[lat.to_le_bytes(), (lon as i32).to_le_bytes()].concat())
                }
                _ => {
                    let n = r.n(40) as usize;
                    r.bytes(n)
                }
            };
            let i = match w {
                what::SAT if r.one_in(6) => ferrite_core_c::link::ADD,
                what::WAYPOINT if r.one_in(2) => ferrite_core_c::link::ADD,
                what::WAYPOINT if !r.one_in(8) => r.n(8) as u16,
                what::SAT if !r.one_in(8) => r.n(33) as u16,
                what::SAT_INFO if !r.one_in(8) => 0,
                what::PRESET | what::PRESET_SKIPS | what::PAGER_NAME if !r.one_in(8) => r.n(17) as u16,
                _ => r.index(),
            };
            if p.len() + 3 + rec.len() > MAX_PAYLOAD {
                break;
            }
            p.extend(i.to_le_bytes());
            p.push(rec.len() as u8);
            p.extend(rec);
        }
        if r.one_in(15) {
            p.truncate(1 + r.n(p.len() as u32) as usize);
        }
        if r.one_in(25) && p.len() > 3 {
            p[3] = r.b();
        }
        p
    }

    fn text(&self, r: &mut Rnd) -> Vec<u8> {
        let t: &[u8] = r.of(&[b"Q1TST", b"Q0TEST", b"Q1TST-15", b"", b"CQ", b"hello", b"a longer text of a message, near the most that one can carry: 67....", b"\xFF\x00{", b"q1tst"]);
        let mut v = vec![if r.one_in(12) { r.b() } else { t.len() as u8 }];
        v.extend(t);
        v
    }

    /// The frames of one thing somebody may send.
    fn make(&self, r: &mut Rnd) -> Vec<(u8, Vec<u8>)> {
        let one = |ty: u8, p: Vec<u8>| vec![(ty, p)];
        let cat = |l: &[&[u8]]| l.concat();
        match r.n(40) {
            0 => {
                let n = r.n(MAX_PAYLOAD as u32 + 1) as usize;
                one(r.n(0x7F) as u8, r.bytes(n))
            }
            1 => {
                let n = r.n(10) as usize;
                one(1 + r.n(0x7E) as u8, r.bytes(n))
            }
            2 => one(r.of(&[msg::HELLO, msg::INFO, msg::STATE, msg::END, msg::MORE]), if r.one_in(4) { r.bytes(3) } else { vec![] }),
            3 => one(msg::BEGIN, r.bytes(2)),
            4 | 5 => one(msg::READ, cat(&[&[r.of(&[what::SETTINGS, what::RADIO, what::APRS, what::CHANNEL, 0xFF])], &(if r.one_in(5) { r.index() } else { 0 }).to_le_bytes(), &(if r.one_in(3) { r.next() as u16 } else { r.n(400) as u16 }).to_le_bytes(), &[r.b()]])),
            // the settings record in parts, as Console sends it, sometimes out of order, short, or never finished
            6..=8 => {
                let (w, rec) = if r.one_in(5) { (what::RADIO, vec![r.n(5) as u8, r.n(5) as u8, 0, r.n(8) as u8]) } else { (what::SETTINGS, self.mutated(r, &self.records.settings)) };
                let any = 1 + r.n(230) as usize;
                let step = r.of(&[200, 200, 233, 60, any]);
                let total = if r.one_in(12) { r.next() as u16 } else { rec.len() as u16 };
                let mut l: Vec<(u8, Vec<u8>)> = rec.chunks(step).enumerate().map(|(k, part)| (msg::WRITE, cat(&[&[w, 0, 0], &((k * step) as u16).to_le_bytes(), &total.to_le_bytes(), part]))).collect();
                if l.len() > 1 && r.one_in(4) {
                    let (a, b) = (r.n(l.len() as u32) as usize, r.n(l.len() as u32) as usize);
                    l.swap(a, b);
                }
                if l.len() > 1 && r.one_in(6) {
                    l.pop();
                }
                if r.one_in(5) {
                    let at = r.n(l.len() as u32 + 1) as usize;
                    let x = (msg::WRITE, cat(&[&[r.of(&[0, 1, 2, 3, 4, 9, what::APRS, what::CONTACT, what::POSITION]), r.b(), 0], &r.index().to_le_bytes(), &r.index().to_le_bytes(), &{ let n = r.n(60) as usize; r.bytes(n) }]));
                    l.insert(at, x);
                }
                l
            }
            9..=12 => one(msg::WRITE_MANY, self.many(r)),
            13 => one(msg::DELETE, cat(&[&[r.of(&[what::CHANNEL, what::ZONE, what::SETTINGS, what::DTMF, what::PAGER_NAME, what::SAT, what::WAYPOINT, what::PRESET, what::POSITION, what::CONTACT, what::APRS])], &r.index().to_le_bytes()])),
            14 => one(msg::USED, cat(&[&[r.n(12) as u8], &r.index().to_le_bytes()])),
            15 | 16 => {
                let p = cat(&[&[r.n(12) as u8], &r.index().to_le_bytes(), &r.index().to_le_bytes()]);
                if r.one_in(2) { one(msg::READ_MANY, p) } else { one(msg::STREAM, cat(&[&[msg::READ_MANY], &p])) }
            }
            17 => {
                let (ty, p) = match r.n(4) {
                    0 => (msg::LOG_READ, cat(&[&(r.of(&[0, 1, 5, 64, 1000, u32::MAX])).to_le_bytes(), &[r.b()]])),
                    1 => (msg::HEARD, r.bytes(1)),
                    2 => (msg::MSGS, r.index().to_le_bytes().to_vec()),
                    _ => (msg::UI, vec![r.n(6) as u8]),
                };
                if r.one_in(2) { one(ty, p) } else { one(msg::STREAM, cat(&[&[ty], &p])) }
            }
            18 | 19 => one(msg::SLOT, if r.one_in(3) { vec![r.n(4) as u8] } else { cat(&[&[r.n(4) as u8, r.b()], &r.of(&[14_550_000u32, 43_350_000, 7_100_000, 9_950_000, 0, 129_999_999, u32::MAX]).to_le_bytes()[..r.of(&[0, 4, 4])], &{ let n = r.n(15) as usize; r.bytes(n) }]) }),
            20 | 21 => one(msg::TUNE, match r.n(4) {
                0 => cat(&[&[r.n(4) as u8, r.n(8) as u8], &r.index().to_le_bytes()]),
                1 => { let n = r.n(4) as usize; cat(&[&[r.n(4) as u8, r.n(8) as u8], &r.bytes(n)]) }
                _ => vec![r.n(3) as u8, r.n(8) as u8, r.of(&[0, 1, 2, 5, 100, 101, 128, 155, 156, 255])],
            }),
            // a few keys: down, up, short, long, the knob, PTT
            22..=25 => (0..r.of(&[1, 1, 2, 5])).map(|_| (msg::KEY, match r.n(12) {
                0 => r.bytes(2),
                1 => vec![0x80, r.n(3) as u8],
                2 => { let n = r.n(8) as usize; cat(&[&[0x80, 1], &r.bytes(n)]) }
                3 | 4 => vec![0x81, r.b()],
                _ => vec![r.n(26) as u8, r.of(&[0, 1, 2, 2, 2, 3, 3, 4])],
            })).collect(),
            26 => one(msg::BAUD, r.of(&[115_200u32, 230_400, 9600, 0, u32::MAX]).to_le_bytes()[..r.of(&[4, 4, 4, 3, 0])].to_vec()),
            27 => one(msg::AUDIO, r.of(&[&[0u8][..], &[1], &[1], &[2], &[9], &[]]).to_vec()),
            28 => one(msg::SUBSCRIBE, cat(&[&[r.b(), r.n(12) as u8, r.n(8) as u8][..r.of(&[0, 1, 2, 3, 3, 3])]])),
            29 => {
                let ty = r.of(&[msg::MSG_SEND, msg::MSG_SEND, msg::MSG_STOP, msg::MSG_DELETE, msg::MSG_READ]);
                let mut p = if ty == msg::MSG_DELETE { vec![r.n(4) as u8] } else { vec![] };
                p.extend(self.text(r));
                if ty != msg::MSG_READ {
                    p.extend(self.text(r));
                }
                one(ty, p)
            }
            30 => one(msg::CLOCK, if r.one_in(3) { let n = r.n(6) as usize; r.bytes(n) } else { r.of(&[1_800_000_000u32, 1_577_836_800, 4_102_444_799, 4_102_444_800, 0]).to_le_bytes().to_vec() }),
            31 => one(msg::DATA_READ, match r.n(5) {
                0 => vec![r.of(&[0x80, 0x81, 0x82, 0xFF])],
                1 => cat(&[&[1], &r.addr().to_le_bytes(), &r.of(&[0, 1, 4096, 0x2_0000, 0x2_0001, u32::MAX]).to_le_bytes()]),
                2 => { let n = r.n(12) as usize; r.bytes(n) }
                _ => cat(&[&[0], &r.addr().to_le_bytes(), &[r.b()]]),
            }),
            32 => (0..r.of(&[1, 1, 4])).map(|_| {
                let (op, a) = (if r.one_in(8) { r.b() } else { r.n(2) as u8 }, r.addr());
                let n = if op == 0 && !r.one_in(8) { 0 } else { r.of(&[1, 16, 63, 64, 64, 65, 128, 235, 0]) };
                (msg::DATA_WRITE, cat(&[&[op], &a.to_le_bytes(), &r.bytes(n)]))
            }).collect(),
            // the fixed position: at its edges, over them, none
            33 | 34 => one(msg::FIXED_POS, match r.n(6) {
                0 => vec![0],
                1 => { let n = r.n(13) as usize; r.bytes(n) }
                _ => {
                    let (lat, lon) = (r.of(&[450_000_000i32, 900_000_000, -900_000_000, 900_000_001, 0, i32::MIN]), r.of(&[30_000_000i32, 1_800_000_000, -1_800_000_001, -1, i32::MAX]));
                    cat(&[&[1], &lat.to_le_bytes(), &lon.to_le_bytes(), &r.of(&[0i16, 100, i16::MAX, i16::MIN]).to_le_bytes()])
                }
            }),
            35 => one(msg::BEACON, if r.one_in(5) { r.bytes(1) } else { vec![] }),
            // APRS's settings: the beacons, the paths, the TX delay, the auto reply, all as they may be; or with bytes changed
            36 | 37 => {
                let mut rec = self.records.aprs.clone();
                if !rec.is_empty() && !r.one_in(5) {
                    (rec[2], rec[4], rec[6], rec[7]) = (r.n(10) as u8, r.of(&[0, 1, 2, 4, 5]), r.n(2) as u8, r.n(16) as u8);
                    (rec[27], rec[28], rec[69], rec[70], rec[127], rec[128]) = (r.of(&[10, 30, 55, 100]), r.n(3) as u8, r.n(5) as u8, r.n(8) as u8, r.n(4) as u8, r.n(5) as u8);
                    rec[72] = r.of(&[0, 1, 0x11, 0x31]);
                    rec[73..82].copy_from_slice(b"*\0\0\0\0\0\0\0\0");
                    rec[82..127].fill(0);
                    rec[82..90].copy_from_slice(b"I am out");
                }
                if r.one_in(4) {
                    rec = self.mutated(r, &rec);
                }
                let total = rec.len() as u16;
                rec.chunks(r.of(&[200, 100, 61])).scan(0u16, |at, part| {
                    let p = cat(&[&[what::APRS, 0, 0], &at.to_le_bytes(), &total.to_le_bytes(), part]);
                    *at += part.len() as u16;
                    Some((msg::WRITE, p))
                }).collect()
            }
            _ => one(r.of(&[msg::REBOOT, msg::STOCK_RESTORE, msg::SSB_WRITE, msg::EVENT, msg::STREAM_MORE, msg::AUDIO_DATA, 0x7E, 0x7F]), { let n = r.n(8) as usize; r.bytes(n) }),
        }
    }

    /// Everything Console can read of the channels, the zones, the satellites, the positions, the range presets and the messages.
    fn stored(&mut self) -> Vec<Vec<u8>> {
        let mut v = vec![];
        for (w, n) in [(what::CHANNEL, 1000u16), (what::ZONE, 24), (what::DTMF, 8), (what::PAGER_NAME, 16), (what::SAT, 32), (what::SAT_INFO, 1), (what::POSITION, 1000), (what::PRESET, 16), (what::PRESET_SKIPS, 16), (what::CONTACT, 24), (what::QUICK, 9)] {
            v.extend(self.ask(msg::STREAM, &[&[msg::READ_MANY, w, 0, 0][..], &n.to_le_bytes()].concat()).into_iter().map(|a| a.2));
        }
        // (not over the cable: with the GPS setting off nobody listens for a receiver after a restart, and there are none to read)
        let mut l = [0; rt880_app::wps::MANY];
        let n = self.app.store().waypoints(&mut l);
        v.extend(l[..n].iter().map(|&i| self.app.store().waypoint(i).unwrap().name.as_bytes().to_vec()));
        v.extend(self.ask(msg::READ, &[what::APRS, 0, 0, 0, 0, 200]).into_iter().map(|a| a.2));
        let count = self.app.held_messages();
        v.push(count.to_le_bytes().to_vec());
        v
    }
}

fn make(spi: &Spi, records: Records, kind: u32) -> Radio {
    let mut o = Radio::on(spi.clone(), 5_000, records).with_gps(kind & 8 != 0);
    let mut s = Settings::DEFAULT;
    s.set_callsign(b"Q0TEST");
    s.region = 3;
    if kind & 1 != 0 {
        (s.pin, s.pin_len, s.pin_mode) = (PIN, 6, 1);
    }
    s.chan_only = kind & 2 != 0;
    s.aprs_mode = kind & 4 != 0;
    o.app.set_all(&s);
    o.app.set_value(Item::AprsMode, s.aprs_mode as u8);
    for k in 0..40 {
        o.pass(100, k % 10 == 0);
    }
    // APRS's own settings as they are; and with 7 it is KISS that is on at the start
    let aprs = o.ask(msg::READ, &[what::APRS, 0, 0, 0, 0, 200]);
    o.records.aprs = aprs[0].2[3..].to_vec();
    assert_eq!(o.records.aprs.len(), 138);
    if kind & 7 == 7 {
        o.app.set_value(Item::AprsMode, 2);
        o.pass(100, false);
    }
    o.app.save_now();
    o.restart()
}

/// SEED=N starts from that seed; a failure names the seed and the frame.
#[test]
fn anything_the_cable_can_bring() {
    let _one = alone();
    let (mut total, mut places) = (0, 0);
    for seed in first_seed()..first_seed() + 8 * times().div_ceil(20) as u64 {
        let frames = 2_000 * times().min(20);
        let mut r = Rnd(seed);
        let spi = Spi::new();
        let others = spi.others();
        let mut o = make(&spi, records(), seed as u32 & 7 | if seed % 3 == 0 { 8 } else { 0 });
        if seed % 16 >= 8 && times() > 1 {
            spi.0.borrow_mut().bad = Some((400, Rnd(seed)));
        }
        let asked = o.app.screen() == Screen::Pin(0);
        let mut asked = if seed & 1 != 0 { assert!(asked, "the PIN is asked for"); true } else { assert!(!asked); false };
        let faults = spi.0.borrow().bad.is_some();
        let mut last = vec![];
        let mut marked = false;
        for step in 0..frames {
            // (at some time: a reset takes them away again)
            marked |= spi.0.borrow().mem[WPS.start as usize] == b'R';
            if step % 64 == 0 {
                last.clear();
            }
            let was = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let l = o.make(&mut r);
                let mut again = false;
                for (ty, p) in l {
                    last.push((ty, p.clone()));
                    o.free();
                    match r.n(30) {
                        // damaged, or cut off, or the next begun in its middle: only never a panic nor a write
                        0 => {
                            let mut w = o.frame(ty, &p);
                            let k = r.n(w.len() as u32) as usize;
                            w[k] ^= 1 << r.n(8);
                            let back = o.send(&w);
                            o.read(&back);
                            o.send(&[0]);
                        }
                        1 => {
                            let w = o.frame(ty, &p);
                            let k = r.n(w.len() as u32 - 1) as usize;
                            o.send(&w[..k]);
                            let back = o.send(&[0]);
                            o.read(&back);
                        }
                        2 => {
                            let n = r.n(700) as usize;
                            let b: Vec<u8> = (0..n).map(|_| if r.one_in(60) { 0 } else { r.next() as u8 }).collect();
                            let back = o.send(&b);
                            o.read(&back);
                            o.send(&[0]);
                        }
                        // the radio goes on meanwhile, the frame in pieces
                        3 if ty != msg::DATA_WRITE => {
                            let w = o.frame(ty, &p);
                            let mut out = Wire(vec![]);
                            for c in w.chunks(1 + r.n(40) as usize) {
                                for &b in c {
                                    if o.link.ready() {
                                        o.link.feed(b);
                                    }
                                }
                                o.link.poll(&mut o.app, &mut out);
                                again |= o.cmds(true) || o.pass(10, false);
                            }
                            let more = o.send(&[]);
                            out.0.extend(more);
                            o.read(&out.0);
                            o.send(&[0]);
                            let asked = rt880_app::link::reboot_asked();
                            assert!(!asked || ty == msg::REBOOT);
                        }
                        _ => {
                            o.ask(ty, &p);
                        }
                    }
                }
                again |= o.cmds(true);
                if r.one_in(3) {
                    let dt = r.of(&[10, 10, 60, 500, 3000, 11_000]);
                    again |= o.pass(dt, r.one_in(8));
                }
                if r.one_in(2) {
                    o.packet(asked, !r.one_in(9));
                }
                // somebody uses the radio, and it hears things
                match r.n(60) {
                    0 | 1 => again |= o.tap(r.of(&KEYS), r.one_in(3)),
                    2 | 3 => again |= o.press(true),
                    4 | 5 => again |= o.press(false),
                    6 => {
                        for _ in 0..3 {
                            o.app.key(Ev::Down(Key::Exit));
                            o.app.key(Ev::Long(Key::Exit));
                            o.app.key(Ev::Up(Key::Exit));
                            again |= o.pass(10, false);
                        }
                    }
                    7 | 8 if !o.keyed => {
                        let (c, id) = (r.n(40), r.n(1000));
                        o.hear(&match r.n(3) {
                            0 => packet(&format!("Q{c}A"), b">random"),
                            1 => packet(&format!("Q{c}B-7"), format!(":Q0TEST   :text {id}{{{id}").as_bytes()),
                            _ => packet(&format!("Q{c}C"), b"!0000.00N/00000.00E>there"),
                        });
                    }
                    9 => {
                        o.live.rx = [r.one_in(2), r.one_in(3), r.one_in(3)];
                        o.live.rssi[1] = -(r.n(140) as i16);
                    }
                    10 if r.one_in(3) && !o.keyed => {
                        let mut d = rt880_app::events::Digits::new();
                        [1, 2, 3].iter().for_each(|&k| d.digit(1, k, 43_350_000, o.t));
                        o.app.log_event(d.ended(o.t.wrapping_add(60_000)).unwrap());
                    }
                    11 => {
                        o.live.battery_cutoff = r.one_in(3);
                        again |= o.pass(10, false);
                    }
                    12 | 13 => again |= o.menu(&mut r),
                    14 if r.one_in(3) => again |= o.kiss(&mut r, asked),
                    15 if r.one_in(5) => again |= o.quiet(&mut r, asked),
                    16 if asked && r.one_in(20) => {
                        o.unlock();
                        asked = o.app.screen() == Screen::Pin(0);
                    }
                    // Pager mode, on and off, and pages, long ones too
                    17 | 18 if !o.keyed => {
                        o.app.set_value(Item::Pocsag, 1);
                        again |= o.pass(10, false);
                        for _ in 0..r.n(4) {
                            let n = r.of(&[0, 5, 32, 33, 192, 193, 240]);
                            o.app.decoded(Kind::Pages, &[&r.n(1 << 21).to_le_bytes()[..], &[r.n(4) as u8, r.n(3) as u8], &r.bytes(n)].concat());
                        }
                        o.app.set_value(Item::Pocsag, r.one_in(4) as u8);
                    }
                    _ => {}
                }
                again
            }));
            let again = was.unwrap_or_else(|e| {
                eprintln!("seed {seed}, step {step}: the last frames {:x?}", &last[last.len().saturating_sub(4)..]);
                std::panic::resume_unwind(e)
            });
            if asked && !again {
                let s = o.app.screen();
                assert!(matches!(s, Screen::Pin(_) | Screen::Confirm) && !o.keyed, "seed {seed}, step {step}: {s:?} without the PIN: {:x?}", &last[last.len().saturating_sub(4)..]);
            }
            if again {
                // the reset, by keys from the cable: a new radio
                o.air(false);
                o = o.restart();
                asked = false;
                assert_ne!(o.app.screen(), Screen::Pin(0), "seed {seed}, step {step}");
            }
            if step % 500 == 499 {
                o.press(false);
                for _ in 0..3 {
                    // (a reset asked for by then: a new radio)
                    asked &= !o.pass(6_000, true);
                }
                if !o.keyed && !faults {
                    let was = o.stored();
                    o.app.save_now();
                    o = o.restart();
                    let pin = o.app.screen() == Screen::Pin(0);
                    assert!(pin || !asked, "seed {seed}, step {step}: the PIN isn't asked for");
                    asked = pin;
                    let now = o.stored();
                    for (k, (a, b)) in was.iter().zip(&now).enumerate() {
                        assert_eq!(a, b, "seed {seed}, step {step}: {k} not the same after a restart");
                    }
                    assert_eq!(was.len(), now.len());
                    assert_eq!(o.app.store().writable(), true);
                }
            }
        }
        o.air(false);
        assert_eq!(spi.others(), others, "seed {seed}: something written where nothing may be");
        assert!(!marked || seed % 3 == 0, "seed {seed}: a waypoint without a receiver");
        places += marked as u32;
        total += o.sent;
        if times() > 1 {
            let c = spi.0.borrow();
            eprintln!("seed {seed}: {} good frames, {} writes ({} raw), {} restarts, statuses {:?}, packets {:?}", o.sent, c.ops, c.raw_ops, o.restarts, o.statuses, o.packets);
        }
    }
    // (of the two seeds of eight with a receiver; it is chance whether one gets as far)
    assert!(places > 0, "no waypoint was ever marked");
    eprintln!("{total} good frames, waypoints with {places} seeds");
}

/// Each byte of the settings record at values past its list's end: refused, or taken and then the same after a restart. (0xFF in
/// some made the next start take the record for a damaged one: every setting at its default and the PIN gone.) FUZZ=2 or more: every
/// menu drawn and read back with it too.
#[test]
fn a_settings_byte_past_its_end() {
    let _one = alone();
    let spi = Spi::new();
    let mut o = make(&spi, records(), 1);
    let read = |o: &mut Radio| -> Vec<u8> { [0u16, 200, 400].iter().flat_map(|at| o.ask(msg::READ, &[&[what::SETTINGS, 0, 0][..], &at.to_le_bytes(), &[200]].concat())[0].2[1..].to_vec()).collect() };
    let write = |o: &mut Radio, rec: &[u8]| {
        let mut last = 0;
        for (k, part) in rec.chunks(200).enumerate() {
            last = o.ask(msg::WRITE, &[&[what::SETTINGS, 0, 0][..], &(k as u16 * 200).to_le_bytes(), &(rec.len() as u16).to_le_bytes(), part].concat())[0].2[0];
        }
        last
    };
    let unlock = |o: &mut Radio| {
        assert_eq!(o.app.screen(), Screen::Pin(0));
        for d in PIN_TEXT.iter().map(|c| Key::Digit(c - b'0')).chain([Key::Menu]) {
            o.app.key(Ev::Down(d));
            o.app.key(Ev::Short(d));
            o.app.key(Ev::Up(d));
        }
        assert_eq!(o.app.screen(), Screen::Home, "{}", String::from_utf8_lossy(&o.ask(msg::UI, &[0])[0].2));
    };
    unlock(&mut o);
    let rec = o.records.settings.clone();
    let mut taken = 0;
    for k in 0..rec.len() {
        for v in [0xFF, 0x80, 13, 5].into_iter().take(if times() > 1 { 4 } else { 1 }) {
            let mut r = rec.clone();
            r[k] = v;
            if write(&mut o, &r) != 0 {
                continue;
            }
            taken += 1;
            if times() > 1 {
                for m in 0..81 {
                    let keys = [Key::Menu, Key::Digit(0), Key::Digit(1 + m / 9), Key::Digit(1 + m % 9)];
                    for key in keys {
                        o.app.key(Ev::Down(key));
                        o.app.key(Ev::Short(key));
                        o.app.key(Ev::Up(key));
                    }
                    o.pass(10, true);
                    o.ask(msg::UI, &[4]);
                    o.app.key(Ev::Down(Key::Exit));
                    o.app.key(Ev::Long(Key::Exit));
                    o.app.key(Ev::Up(Key::Exit));
                    o.pass(10, false);
                }
                write(&mut o, &r);
            }
            let was = read(&mut o);
            o = o.restart();
            assert_eq!(o.app.screen(), Screen::Pin(0), "byte {k} at {v}: the PIN gone");
            assert!(read(&mut o) == was, "byte {k} at {v}: not the same after a restart");
            unlock(&mut o);
        }
    }
    assert!(taken > 100);
}
