//! The RT-880's link against Ferrite Console's own code, in memory (no cable, no radio):
//!
//! - Console's client session (`ferrite_console_core::session`) frames the requests and reads the answers, and its
//!   parsers (`answers::Hello`, `answers::Info`) read them as Console does.
//! - Ferrite's own radio side (Console's `RadioSide`: ferrite-app's real link session over a memory store), seeded
//!   with the same channels and zones, answers the same requests: the records and streams must match byte for byte.
use ferrite_app_c::chan::{Channel, Name};
use ferrite_app_c::data::ZoneCfg;
use ferrite_app_c::persist::{Persist, Source};
use ferrite_console_core::answers::{Hello, Info, TextChunk};
use ferrite_console_core::radioside::RadioSide;
use ferrite_console_core::session::{Answer, Session, CTRL_C};
use ferrite_core_c::link::{build, msg, what, Status, MAX_PAYLOAD};
use rt880_app::link::{Link, Port, MODEL_ID, VERSION};
use rt880_app::model::{Chan, DEMO};
use rt880_app::store::{Done, Flash, Mounted, CHANS, FAULT, META, SCRATCH, SECTOR, STORE_END};
use rt880_app::{App, Ev, Key, Live, Screen, SLOTS_SAVE_MS};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// The RT-880's SPI flash in memory, sparse (sectors as they are written; the rest reads 0xFF), with stand-in
/// calibration at 0x000000 and 0x001000. It stops the test on any erase or program outside the store's sectors,
/// so every test checks that. It counts erases and programs, and can lose power after a number of them.
#[derive(Default)]
struct Chip {
    sectors: BTreeMap<u32, Vec<u8>>,
    erases: u32,
    ops: u32,
    cut_after: Option<u32>,
    /// Bytes read, to see what a screen costs.
    read: std::cell::Cell<u32>,
}

#[derive(Clone)]
struct Spi(Rc<RefCell<Chip>>);

impl Spi {
    fn new() -> Spi {
        let mut c = Chip::default();
        for (a, second) in [(0x0000u32, 0x00u8), (0x1000, 0x01)] {
            let mut s: Vec<u8> = (0..SECTOR).map(|k| (k as u8).wrapping_mul(7) ^ 0x5A).collect();
            (s[0], s[1]) = (0x9A, second);
            c.sectors.insert(a, s);
        }
        Spi(Rc::new(RefCell::new(c)))
    }

    /// This chip as the app's flash (a new start on it).
    fn mount(&self, app: &mut App) -> rt880_app::store::Mounted {
        app.mount(Box::leak(Box::new(self.clone())))
    }

    fn erases(&self) -> u32 {
        self.0.borrow().erases
    }

    fn ops(&self) -> u32 {
        self.0.borrow().ops
    }

    /// Power lost after `n` more erases and programs: the rest don't happen.
    fn cut_after(&self, n: Option<u32>) {
        let mut c = self.0.borrow_mut();
        c.cut_after = n.map(|n| c.ops + n);
    }

    /// Every sector outside the store's, as it is now.
    fn outside(&self) -> BTreeMap<u32, Vec<u8>> {
        self.0.borrow().sectors.iter().filter(|(&a, _)| !ours(a)).map(|(&a, s)| (a, s.clone())).collect()
    }

    fn sector(&self, a: u32) -> std::cell::RefMut<'_, Vec<u8>> {
        std::cell::RefMut::map(self.0.borrow_mut(), |c| c.sectors.entry(a).or_insert_with(|| vec![0xFF; SECTOR as usize]))
    }

    /// One more erase or program: false once the power is cut.
    fn op(&self) -> bool {
        let mut c = self.0.borrow_mut();
        c.ops += 1;
        !c.cut_after.is_some_and(|n| c.ops > n)
    }
}

/// The channels' places and the range presets, the store's sectors, the APRS messages, the satellites, the event log and the slots' log, written
/// out here on their own.
fn ours(a: u32) -> bool {
    (0x0D_2000..0x0D_5000).contains(&a) || (0x0D_8000..0x0F_4000).contains(&a) || (0x0F_C000..0x10_0000).contains(&a)
}

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        let c = self.0.borrow();
        c.read.set(c.read.get() + b.len() as u32 + 4);
        for (k, d) in b.iter_mut().enumerate() {
            let x = a + k as u32;
            *d = c.sectors.get(&(x & !(SECTOR - 1))).map_or(0xFF, |s| s[(x % SECTOR) as usize]);
        }
    }

    fn erase(&mut self, a: u32) -> Done {
        assert!(a % SECTOR == 0 && ours(a), "erase outside the store's sectors: {a:#08x}");
        if self.op() {
            self.sector(a).fill(0xFF);
            self.0.borrow_mut().erases += 1;
            return Ok(());
        }
        Err(FAULT)
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert!(ours(a) && ours(a + d.len() as u32 - 1), "program outside the store's sectors: {a:#08x}");
        assert_eq!(a / 256, (a + d.len() as u32 - 1) / 256, "a program across a page");
        if self.op() {
            let mut s = self.sector(a & !(SECTOR - 1));
            for (k, &x) in d.iter().enumerate() {
                s[(a % SECTOR) as usize + k] &= x;
            }
            return Ok(());
        }
        Err(FAULT)
    }
}

/// The demo channel numbered `num` (in order from 0) and its zone.
fn demo(num: u16) -> Option<(u16, &'static Chan)> {
    DEMO.iter().enumerate().flat_map(|(z, zone)| zone.chans.iter().map(move |c| (z as u16, c))).nth(num as usize)
}

fn total_chans() -> u16 {
    DEMO.iter().map(|z| z.chans.len() as u16).sum()
}

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// The prototype's radio side: its App and link, polled as its main loop would, on its SPI flash.
struct Rt880 {
    app: App,
    link: Link,
    spi: Spi,
}

impl Rt880 {
    fn new() -> Self {
        Rt880::on(Spi::new())
    }

    fn on(spi: Spi) -> Self {
        let mut app = App::new();
        spi.mount(&mut app);
        app.store_mut().more_find(); // (the radio's first pass)
        Rt880 { app, link: Link::new(), spi }
    }

    /// Power off and on: a new app and link on the same flash.
    fn restart(&mut self) {
        self.app.unmount();
        *self = Rt880::on(self.spi.clone());
    }

    /// Bytes in; every byte the link sends back, polled until it is quiet.
    fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Wire(Vec::new());
        for &b in bytes {
            while !self.link.ready() {
                self.link.poll(&mut self.app, &mut out);
            }
            self.link.feed(b);
        }
        let mut quiet = 0;
        while quiet < 4 {
            let n = out.0.len();
            self.link.poll(&mut self.app, &mut out);
            quiet = if out.0.len() == n { quiet + 1 } else { 0 };
        }
        out.0
    }
}

/// Console's end, opened as Console opens a cable: Ctrl-C, then the 0x00 that gives the port to the link.
struct Console {
    s: Session,
    now: f64,
}

impl Console {
    fn open(r: &mut Rt880) -> Self {
        let mut s = Session::new();
        assert!(r.feed(&[CTRL_C]).is_empty(), "Ctrl-C before the link has the port is the terminal's");
        let sync = s.take_cable(0.0);
        assert!(r.feed(&sync).is_empty(), "a lone 0x00 is only a sync");
        Console { s, now: 0.0 }
    }

    /// A request's wire bytes, as Console writes them.
    fn wire(&mut self, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        self.now += 10.0;
        let req = self.s.request(ty, p, self.now).expect("request");
        (req.seq, req.wire)
    }

    /// Every answer to one request, as Console's session reads them.
    fn all(&mut self, r: &mut Rt880, ty: u8, p: &[u8]) -> (u8, Vec<Answer>) {
        let (seq, wire) = self.wire(ty, p);
        let back = r.feed(&wire);
        (seq, self.s.feed(&back))
    }

    fn one(&mut self, r: &mut Rt880, ty: u8, p: &[u8]) -> Answer {
        let (seq, answers) = self.all(r, ty, p);
        let mut mine: Vec<Answer> = answers.into_iter().filter(|a| a.answers(ty, seq)).collect();
        assert_eq!(mine.len(), 1, "one answer to {ty:#04x}");
        mine.remove(0)
    }
}

fn read_many_p(w: u8, first: u16, count: u16) -> Vec<u8> {
    let mut p = vec![w];
    p.extend(first.to_le_bytes());
    p.extend(count.to_le_bytes());
    p
}

/// The records in a `READ_MANY` answer (after its status): (index, bytes) each, and the index to go on from.
fn records(rest: &[u8]) -> (u16, Vec<(u16, Vec<u8>)>) {
    let next = u16::from_le_bytes([rest[0], rest[1]]);
    let mut out = Vec::new();
    let mut r = &rest[2..];
    while r.len() >= 3 {
        let (i, k) = (u16::from_le_bytes([r[0], r[1]]), r[2] as usize);
        out.push((i, r[3..3 + k].to_vec()));
        r = &r[3 + k..];
    }
    (next, out)
}

struct Rd<'a>(&'a [u8], usize);

impl Source for Rd<'_> {
    fn take(&mut self, out: &mut [u8]) -> bool {
        match self.0.get(self.1..self.1 + out.len()) {
            Some(s) => {
                out.copy_from_slice(s);
                self.1 += out.len();
                true
            }
            None => false,
        }
    }
}

/// A channel record read back with Ferrite's own field decoders, in its link session's order.
fn decode_channel(b: &[u8]) -> Channel {
    let mut c = ferrite_app_c::chan::channel(0, 0, 0, "", ferrite_app_c::slot::DEFAULT_CFG);
    let mut r = Rd(b, 0);
    c.num.load(&mut r);
    c.zone.load(&mut r);
    c.rx.load(&mut r);
    assert!(r.take(&mut c.name));
    c.cfg.load(&mut r);
    c.flags.load(&mut r);
    c.tones.load(&mut r);
    assert_eq!(r.1, b.len(), "every byte of the channel record read");
    c
}

fn decode_zone(b: &[u8]) -> (Name, ZoneCfg) {
    let n = b[..16].iter().position(|&c| c == 0).unwrap_or(16);
    let name = Name::from(&b[..n]);
    let mut c = ZoneCfg::default();
    let mut r = Rd(&b[16..], 0);
    c.scan_all.load(&mut r);
    c.shown.load(&mut r);
    c.by_distance.load(&mut r);
    c.resume.load(&mut r);
    c.dwell.load(&mut r);
    let mut reserved = 0u8;
    reserved.load(&mut r);
    c.pri.load(&mut r);
    assert_eq!(16 + r.1, b.len(), "every byte of the zone record read");
    (name, c)
}

fn all_records(c: &mut Console, r: &mut Rt880, w: u8, n: u16) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    let mut first = 0;
    while first < n {
        let a = c.one(r, msg::READ_MANY, &read_many_p(w, first, n - first));
        assert_eq!(a.status, Status::Ok as u8);
        let (next, recs) = records(&a.rest);
        out.extend(recs);
        assert!(next > first, "READ_MANY moves on");
        first = next;
    }
    out
}

/// Ferrite's own radio side holding what our records say: decoded with Ferrite's decoders, seeded straight in.
fn ferrite_radio_with(c: &mut Console, r: &mut Rt880) -> RadioSide {
    let chans: Vec<Channel> = all_records(c, r, what::CHANNEL, 4000).iter().map(|(_, b)| decode_channel(b)).collect();
    let zones: Vec<(Name, ZoneCfg)> = all_records(c, r, what::ZONE, DEMO.len() as u16).iter().map(|(_, b)| decode_zone(b)).collect();
    let mut f = RadioSide::new();
    f.seed(&zones, &chans);
    f
}

#[test]
fn console_builds_against_the_ferrite_the_prototype_pins() {
    assert_eq!(ferrite_core_c::VERSION, "v0.9.20", "the Ferrite clone beside Console is at the pinned commit's release");
}

#[test]
fn hello_reads_as_consoles_parser_reads_it() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let a = c.one(&mut r, msg::HELLO, &ferrite_console_core::answers::hello_payload("Ferrite Console"));
    assert_eq!(a.status, Status::Ok as u8);
    let h = Hello::parse(&a.rest).expect("Console parses HELLO");
    assert!(h.current(), "protocol 1: Console can use it");
    assert_eq!(h.max_payload as usize, MAX_PAYLOAD);
    assert!(h.may_go_on);
    assert_eq!(h.firmware, VERSION);
    assert_eq!(h.caps, ferrite_core_c::link::caps::AUDIO, "audio (v0.59); no compression or line commands");
    assert!(h.layouts.is_some_and(|l| !l.pending()), "no update waiting");
    assert!(h.lists_gen.is_some());
    assert_eq!(h.model, MODEL_ID, "never taken for an RT-950 Pro");
    assert_eq!(h.flavour, "");
    let b = a.rest[3 + 1 + VERSION.len()];
    assert!(!build::official(b), "the unofficial bit is set");
    assert_eq!(b & 0x03, build::TX, "a build that transmits");
}

#[test]
fn info_reads_as_consoles_parser_reads_it_with_ferrites_settings_length() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let a = c.one(&mut r, msg::INFO, &[]);
    assert_eq!(a.status, Status::Ok as u8);
    let i = Info::parse(&a.rest).expect("Console parses INFO");
    assert_eq!(i.firmware, VERSION);
    assert_eq!(i.channels, total_chans());
    assert_eq!(i.zones, DEMO.len() as u16);
    assert_eq!(i.presets, 0);
    let mut f = RadioSide::new();
    let (s, rest) = f.ask(msg::INFO, &[]);
    assert_eq!(s, 0);
    let theirs = Info::parse(&rest).expect("Ferrite's INFO");
    assert_eq!(i.settings_len, theirs.settings_len, "Ferrite's settings record, the length Console's build expects");
    assert_eq!(i.region, theirs.region);
    assert_eq!(i.callsign, theirs.callsign);
    assert!(i.layouts.is_some());
    assert_eq!(i.uid_text, None, "no unique ID read yet");
}

#[test]
fn channel_records_are_ferrites_bytes_for_the_demo_channels() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let ours = all_records(&mut c, &mut r, what::CHANNEL, 4000);
    assert_eq!(ours.len(), total_chans() as usize);
    for (num, bytes) in &ours {
        let ch = decode_channel(bytes);
        assert_eq!(ch.num, *num);
        let (z, d) = demo(*num).unwrap();
        assert_eq!(ch.zone, z);
        assert_eq!(ch.rx, d.f);
        let n = ch.name.iter().position(|&b| b == 0).unwrap_or(16);
        assert_eq!(&ch.name[..n], d.name.as_bytes());
        assert_eq!(ch.cfg.mode, d.mode);
        assert_eq!(ch.cfg.tx_tone, d.tone);
        assert_eq!(ch.cfg.offset, d.offset);
    }
    // Ferrite's own radio side, holding those channels, writes the very same bytes for each
    let mut f = ferrite_radio_with(&mut c, &mut r);
    for (num, bytes) in &ours {
        assert_eq!(f.read_one(what::CHANNEL, *num).as_ref(), Ok(bytes), "channel {num}");
    }
    for z in 0..DEMO.len() as u16 {
        let a = c.one(&mut r, msg::READ_MANY, &read_many_p(what::ZONE, z, 1));
        let (_, recs) = records(&a.rest);
        assert_eq!(f.read_one(what::ZONE, z).as_ref(), Ok(&recs[0].1), "zone {z}");
        assert_eq!(decode_zone(&recs[0].1).0.as_bytes(), DEMO[z as usize].name.as_bytes());
    }
}

#[test]
fn a_stream_of_all_channels_is_byte_identical_to_ferrites() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    let mut p = vec![msg::READ_MANY];
    p.extend(read_many_p(what::CHANNEL, 0, 4000));
    let (seq, wire) = c.wire(msg::STREAM, &p[..]);
    let ours = r.feed(&wire);
    let theirs = f.stream(&wire);
    assert!(!ours.is_empty());
    assert_eq!(ours, theirs, "the stream's frames, byte for byte");
    let answers = c.s.feed(&ours);
    assert!(answers.len() >= 2, "several frames");
    assert_eq!(answers.last().unwrap().ty, msg::STREAM | 0x80, "the last is STREAM");
    assert!(answers.iter().enumerate().all(|(k, a)| a.seq == seq.wrapping_add(k as u8) && a.status == 0));
}

#[test]
fn used_answers_match_ferrites() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    for w in [what::CHANNEL, what::ZONE, what::PRESET] {
        let ours = c.one(&mut r, msg::USED, &[w]);
        let theirs = f.ask(msg::USED, &[w]);
        assert_eq!((ours.status, ours.rest), theirs, "USED {w}");
    }
}

#[test]
fn the_settings_record_is_ferrites_default_record() {
    let mut r = Rt880::new();
    r.app.set_value(rt880_app::model::Item::Tot, 3); // Ferrite's 2 min; this radio starts at 1
    // and what it starts without, or at another value (tests/system.rs has those)
    for (it, v) in [(rt880_app::model::Item::Lpm, 2), (rt880_app::model::Item::KeyLight, 1), (rt880_app::model::Item::Leds, 2), (rt880_app::model::Item::Sidetone, 1), (rt880_app::model::Item::BeepVol, 1)] {
        r.app.set_value(it, v);
    }
    let mut c = Console::open(&mut r);
    let mut f = RadioSide::new();
    let mut off = 0u16;
    loop {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend(off.to_le_bytes());
        p.push(200);
        let ours = c.one(&mut r, msg::READ, &p);
        let theirs = f.ask(msg::READ, &p);
        assert_eq!((ours.status, ours.rest.clone()), theirs, "settings window from {off}");
        let total = u16::from_le_bytes([ours.rest[0], ours.rest[1]]);
        off += (ours.rest.len() - 2) as u16;
        if off >= total {
            break;
        }
    }
}

#[test]
fn what_isnt_there_yet_is_refused_or_unknown_as_console_expects() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::BEGIN, &[]).status, Status::BadArg as u8, "BEGIN without its count, as Ferrite");
    assert_eq!(c.one(&mut r, msg::DATA_WRITE, &[0, 0, 0x80, 0x0D, 0]).status, Status::Refused as u8, "no raw flash writes but the fonts' (fonts.rs)");
    // v0.45, LINK-24: REBOOT is answered (the radio side then goes into the stock bootloader); busy while keyed
    assert_eq!(c.one(&mut r, msg::REBOOT, &[]).status, Status::Ok as u8, "REBOOT: into the bootloader");
    assert!(rt880_app::link::reboot_asked(), "asked once");
    assert!(!rt880_app::link::reboot_asked(), "and only once");
    let a = c.one(&mut r, msg::SUBSCRIBE, &[ferrite_core_c::link::event::SUB_UI, 0, 0, 0]);
    assert_eq!((a.status, a.rest), (0, vec![0, 0]), "no Live View pushed: Console polls it (the other events: system.rs)");
    let (seq, answers) = c.all(&mut r, msg::STREAM, &[msg::ACARS, 0, 0, 0, 0]);
    let a = answers.iter().find(|a| a.answers(msg::STREAM, seq)).expect("an answer");
    assert_eq!(a.status, Status::UnknownType as u8, "no such list on this firmware");
    assert_eq!(c.one(&mut r, msg::BAUD, &460_800u32.to_le_bytes()).status, Status::Refused as u8, "Console never asks for it");
    assert_eq!(c.one(&mut r, msg::BAUD, &115_200u32.to_le_bytes()).status, Status::Ok as u8);
    assert_eq!(r.link.rate_asked(), None, "the rate it has already");
}

/// v0.59, LINK-11 and LINK-13: Console's High speed, then Listen, and every way either of them ends.
#[test]
fn high_speed_and_listen() {
    let at = |r: &mut Rt880, ms: u32| r.app.tick(ms, &Live::new());
    let mut r = Rt880::new();
    at(&mut r, 1_000);
    let mut c = Console::open(&mut r);
    let fast = 230_400u32.to_le_bytes();
    let hello = |c: &mut Console, r: &mut Rt880| c.one(r, msg::HELLO, &ferrite_console_core::answers::hello_payload("Ferrite Console")).status;
    // no audio at the resting rate: it would leave the answers no room
    assert_eq!(c.one(&mut r, msg::AUDIO, &[1]).status, Status::Refused as u8);
    assert!(!r.link.listening());
    // raised, and proved by a HELLO
    assert_eq!(c.one(&mut r, msg::BAUD, &fast).status, Status::Ok as u8);
    assert_eq!((r.link.rate_asked(), r.link.rate_asked()), (Some(230_400), None), "once");
    at(&mut r, 1_500);
    assert_eq!(hello(&mut c, &mut r), Status::Ok as u8);
    at(&mut r, 9_000);
    r.feed(&[]);
    assert_eq!(r.link.rate_asked(), None, "proved: it stays");
    // the answer Console's Listen reads: the rate, the block
    let a = c.one(&mut r, msg::AUDIO, &[1]);
    assert_eq!((a.status, &a.rest[..]), (Status::Ok as u8, &[0xE0, 0x2E, 192, 0][..]), "12000 a second, 192 a block");
    assert!(r.link.listening());
    // Console asks again every 3 s; quiet for 10, it ends
    at(&mut r, 18_000);
    r.feed(&[]);
    assert!(r.link.listening());
    at(&mut r, 19_100);
    r.feed(&[]);
    assert!(!r.link.listening(), "the session went quiet");
    // it ends with a HELLO, with AUDIO 0, and with the rate
    for how in 0..3 {
        assert_eq!(c.one(&mut r, msg::AUDIO, &[1]).status, Status::Ok as u8);
        assert!(r.link.listening());
        match how {
            0 => assert_eq!(hello(&mut c, &mut r), Status::Ok as u8),
            1 => assert_eq!(c.one(&mut r, msg::AUDIO, &[0]).status, Status::Ok as u8),
            _ => assert_eq!(c.one(&mut r, msg::BAUD, &115_200u32.to_le_bytes()).status, Status::Ok as u8),
        }
        assert!(!r.link.listening(), "way {how}");
    }
    assert_eq!(r.link.rate_asked(), Some(115_200));
    // raised with no HELLO after it: back after 3 s
    assert_eq!(c.one(&mut r, msg::BAUD, &fast).status, Status::Ok as u8);
    assert_eq!(r.link.rate_asked(), Some(230_400));
    at(&mut r, 22_000);
    r.feed(&[]);
    assert_eq!(r.link.rate_asked(), None);
    at(&mut r, 22_200);
    r.feed(&[]);
    assert_eq!(r.link.rate_asked(), Some(115_200));
    // another program opens the cable at 115200: bytes that don't fit, and back too; at 115200 they mean nothing
    r.link.framing_error();
    assert_eq!(r.link.rate_asked(), None);
    assert_eq!(c.one(&mut r, msg::BAUD, &fast).status, Status::Ok as u8);
    assert_eq!(hello(&mut c, &mut r), Status::Ok as u8);
    assert_eq!(c.one(&mut r, msg::AUDIO, &[1]).status, Status::Ok as u8);
    let _ = r.link.rate_asked();
    r.link.framing_error();
    assert_eq!((r.link.rate_asked(), r.link.listening()), (Some(115_200), false));
    assert_eq!(hello(&mut c, &mut r), Status::Ok as u8, "and it answers there");
}

/// The readback (LINK-19) as Console's Live View reads it: a STREAM of UI, its pages joined, parsed by Console's own
/// `ui::parse`.
fn readback(c: &mut Console, r: &mut Rt880) -> ferrite_console_core::ui::Ui {
    readback_what(c, r, 0)
}

/// what 3: the screen as drawn (LINK-19.5), as Console's Live View asks for it.
fn readback_what(c: &mut Console, r: &mut Rt880, what: u8) -> ferrite_console_core::ui::Ui {
    let (seq, answers) = c.all(r, msg::STREAM, &[msg::UI, what]);
    assert!(!answers.is_empty());
    assert!(answers.iter().enumerate().all(|(k, a)| a.seq == seq.wrapping_add(k as u8) && a.status == 0));
    assert_eq!(answers.last().unwrap().ty, msg::STREAM | 0x80);
    let text: String = answers.iter().map(|a| TextChunk::parse(&a.rest).expect("a text chunk").text).collect();
    ferrite_console_core::ui::parse(&text)
}

/// Every line a kind Live View knows, but the `audio` one (v0.59), which its Listen looks up by name.
fn audio_alone(ui: &ferrite_console_core::ui::Ui) {
    assert_eq!(ui.other.len(), 1, "{:?}", ui.other);
    assert_eq!(ui.other[0].kind, "audio");
    for k in ["made", "dropped", "waits", "clips", "peak", "gain"] {
        assert!(ui.other[0].kv.contains_key(k), "{k}");
    }
}

#[test]
fn the_home_readback_reads_as_consoles_live_view_reads_it() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let ui = readback(&mut c, &mut r);
    assert_eq!(ui.screen.as_ref().unwrap().id, "Home");
    assert_eq!(ui.state.get("active").and_then(|v| v.as_str()), Some("A"));
    assert_eq!(ui.cards.len(), 3);
    for (s, card) in ui.cards.iter().enumerate() {
        let sl = r.app.slot(s);
        assert_eq!(card["slot"], ["A", "B", "C"][s]);
        assert_eq!(card["freq"], format!("{}.{:05}", sl.f / 100_000, sl.f % 100_000), "slot {s}");
        assert_eq!(card["active"], (s == 0) as i64);
    }
    assert_eq!(ui.cards[1]["name"], "Club repeater");
    assert_eq!(ui.cards[2]["kind"], "broadcast");
    assert!(ui.hints.iter().any(|(k, v)| k == "MENU" && v == "Quick"));
    assert!(ui.bar.contains_key("clock"));
    audio_alone(&ui);
}

/// v0.93: Morse read is in the readback as it is on the card, or a tool that looks for it finds nothing (2026-12-25).
#[test]
fn the_readback_has_the_morse_the_card_shows() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    for b in b"DE Q0ABC" {
        r.app.decoded(rt880_app::decoders::Kind::Cw, &[*b]);
    }
    let ui = readback(&mut c, &mut r);
    assert_eq!(ui.cards[0].get("state").and_then(|v| v.as_str()), Some("CW DE Q0ABC"));
}

#[test]
fn a_menu_readback_has_its_rows_selection_and_help() {
    let mut r = Rt880::new();
    r.app.key(rt880_app::Ev::Short(rt880_app::Key::Menu)); // Quick
    r.app.key(rt880_app::Ev::Down(rt880_app::Key::Down));
    let mut c = Console::open(&mut r);
    let ui = readback(&mut c, &mut r);
    assert_eq!(ui.screen.as_ref().unwrap().id, "Quick");
    assert_eq!(ui.rows.len(), 10);
    assert_eq!(ui.sel, Some(1));
    assert_eq!((ui.rows[1].num, ui.rows[1].name.as_str()), (Some(2), "TX power"));
    assert_eq!(ui.rows[9].num, Some(0), "More is 0");
    assert_eq!(ui.help.as_ref().unwrap().head, "TX power");
}

#[test]
fn ui_with_more_pages_gives_the_same_readback() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let streamed = readback(&mut c, &mut r);
    let mut text = String::new();
    let mut a = c.one(&mut r, msg::UI, &[3]);
    loop {
        assert_eq!(a.status, 0);
        let t = TextChunk::parse(&a.rest).unwrap();
        text += &t.text;
        if !t.more {
            break;
        }
        a = c.one(&mut r, msg::MORE, &[]);
    }
    let paged = ferrite_console_core::ui::parse(&text);
    assert_eq!(paged.cards, streamed.cards);
    assert_eq!(paged.hints, streamed.hints);
}

/// Console's keypad (`keys::payload`, its own encoding) drives the RT-880's screens; the readback follows.
#[test]
fn consoles_keys_drive_the_rt880() {
    use ferrite_console_core::keys::{knob_payloads, payload, Action};
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let press = |c: &mut Console, r: &mut Rt880, name: &str, how: Action| {
        let a = c.one(r, msg::KEY, &payload(name, how).expect("a key Console knows"));
        assert_eq!(a.status, Status::Ok as u8, "{name}");
    };
    press(&mut c, &mut r, "MENU", Action::Short);
    assert_eq!(readback(&mut c, &mut r).screen.unwrap().id, "Quick");
    press(&mut c, &mut r, "DOWN", Action::Short);
    assert_eq!(readback(&mut c, &mut r).sel, Some(1));
    press(&mut c, &mut r, "BACK", Action::Short);
    press(&mut c, &mut r, "SLOT", Action::Short);
    assert_eq!(readback(&mut c, &mut r).state.get("active").and_then(|v| v.as_str()), Some("B"), "A/B/C: the next slot");
    press(&mut c, &mut r, "SLOT", Action::Short);
    press(&mut c, &mut r, "SLOT", Action::Short);
    let f0 = r.app.slot(0).f;
    for p in knob_payloads(3) {
        assert_eq!(c.one(&mut r, msg::KEY, &p).status, Status::Ok as u8);
    }
    assert_eq!(r.app.slot(0).f, f0 + 3 * 1250, "three knob clicks: three 12.5 kHz steps");
    for d in ["1", "4", "6", "5", "2"] {
        press(&mut c, &mut r, d, Action::Short);
    }
    press(&mut c, &mut r, "MENU", Action::Short);
    assert_eq!(r.app.slot(0).f, 14_652_000, "direct entry from Console's keypad: 146.52");
    press(&mut c, &mut r, "#", Action::Long);
    assert_eq!(readback(&mut c, &mut r).bar.get("lock").and_then(|v| v.as_i64()), Some(1), "hold #: locked");
    let ptt = c.one(&mut r, msg::KEY, &[0x80, 1, 0xFF]);
    assert_eq!(ptt.status, Status::Invalid as u8, "remote PTT refused, with a reason");
}

/// LINK-20 for the crossband repeater (its real start allowed here only, with the made-up second chip): Console can open
/// its page and set it, not start it; while it sends, nothing is written and the radio isn't restarted; any key of
/// Console's stops it.
#[test]
fn console_cant_start_the_repeater_and_can_stop_it() {
    use ferrite_console_core::keys::{payload, Action};
    use rt880_app::model::Item;
    use rt880_app::xbfake::{Pair, Signal};
    fn run(r: &mut Rt880, p: &mut Pair, t: &mut u32, ms: u32) {
        let live = Live { minutes: 0xFFFF, battery_pct: 80, ..Live::new() };
        for _ in 0..ms / 10 {
            *t += 10;
            p.at(*t);
            r.app.xb_step(*t, p);
            r.app.tick(*t, &live);
            while r.app.pop_cmd().is_some() {}
        }
    }
    let press = |c: &mut Console, r: &mut Rt880, name: &str| {
        assert_eq!(c.one(r, msg::KEY, &payload(name, Action::Short).unwrap()).status, Status::Ok as u8, "{name}");
    };
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let (mut p, mut t) = (Pair::new(), 0);
    r.app.xb_allow();
    run(&mut r, &mut p, &mut t, 2_000);
    r.app.set_value(Item::Region, 3);
    for (s, f) in [(0, 14_550_000), (1, 43_350_000)] {
        while r.app.active() != s {
            press(&mut c, &mut r, "SLOT");
        }
        r.app.set_freq(s, f);
        for it in [Item::Mode, Item::Tones, Item::Offset] {
            r.app.set_value(it, 0);
        }
    }
    for k in ["MENU", "0", "3", "4"] {
        press(&mut c, &mut r, k);
    }
    assert_eq!(r.app.screen(), Screen::Crossband);
    let ui = readback(&mut c, &mut r);
    assert_eq!(ui.screen.unwrap().id, "Crossband");
    press(&mut c, &mut r, "#");
    run(&mut r, &mut p, &mut t, 500);
    assert!(!r.app.xb_on() && !p.started && r.app.screen() == Screen::Crossband, "not from Console");
    for e in [Ev::Down(Key::Hash), Ev::Short(Key::Hash), Ev::Up(Key::Hash)] {
        r.app.key(e);
    }
    run(&mut r, &mut p, &mut t, 500);
    assert!(r.app.xb_on() && p.quiet(), "from its own keypad");
    let (n, chan) = records(&c.one(&mut r, msg::READ_MANY, &read_many_p(what::CHANNEL, 0, 1)).rest).1.remove(0);
    let write = many(what::CHANNEL, &[(n, chan)]);
    p.world[0] = Some(Signal { f: 14_550_000, tone: 0, dbm: -80 });
    run(&mut r, &mut p, &mut t, 800);
    assert!(p.air().is_some(), "sending");
    for (ty, b) in [(msg::WRITE_MANY, &write[..]), (msg::REBOOT, &[][..]), (msg::DELETE, &[what::ZONE, 5, 0][..])] {
        assert_eq!(c.one(&mut r, ty, b).status, Status::Busy as u8, "{ty:#04x} while it sends");
    }
    assert!(p.air().is_some(), "reading and refusing leave it be");
    press(&mut c, &mut r, "BACK");
    run(&mut r, &mut p, &mut t, 20);
    assert!(!r.app.xb_on() && p.quiet() && p.bad.is_none(), "stopped by Console's key");
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &write).status, Status::Ok as u8, "and then it is written");
}

/// LINK-19.5: a screen other than home comes as drawn: the texts Console's Live View redraws, from the same drawing
/// the radio's panel gets; home stays structured.
#[test]
fn live_view_gets_the_screen_as_drawn() {
    use ferrite_console_core::ui::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let home = readback_what(&mut c, &mut r, 3);
    assert_eq!(home.cards.len(), 3, "home: its cards");
    assert!(home.items.is_empty());
    r.app.key(rt880_app::Ev::Short(rt880_app::Key::Menu)); // Quick
    let ui = readback_what(&mut c, &mut r, 3);
    assert_eq!(ui.screen.as_ref().unwrap().id, "Quick");
    assert!(ui.rows.is_empty(), "as drawn: no rows of its own");
    let texts: Vec<&str> = ui.items.iter().filter_map(|i| match i { Item::Text { s, .. } => Some(s.as_str()), _ => None }).collect();
    // nine rows fit above the help box: the tenth (0 More) is below the fold, as on the radio's screen
    assert!(!texts.contains(&"More"));
    for want in ["Squelch", "TX power", "Battery Save", "145.500", "Audio opens above this level.", "MENU 1"] {
        assert!(texts.iter().any(|t| *t == want), "{want} drawn: {texts:?}");
    }
    // the selected row in Ferrite's BLUE (its pieces: the number, the name, the gap and the value on it)
    assert!(ui.items.iter().any(|i| matches!(i, Item::Rect { c: 0x4d1f, .. } | Item::Text { bg: Some(0x4d1f), .. })), "the selected row's fill");
    audio_alone(&ui);
    assert!(ui.lines.iter().filter(|l| l.starts_with("t ")).all(|l| l.len() <= 240), "each t line fits an answer");
}

// ---- Writes: the same requests to the RT-880 and to Ferrite's own radio side, the same results ----

struct VecSink(Vec<u8>);

impl ferrite_app_c::persist::Sink for VecSink {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// One request to both: (ours, Ferrite's), each the status and the rest.
fn both(c: &mut Console, r: &mut Rt880, f: &mut RadioSide, ty: u8, p: &[u8]) -> ((u8, Vec<u8>), (u8, Vec<u8>)) {
    let a = c.one(r, ty, p);
    ((a.status, a.rest), f.ask(ty, p))
}

/// A WRITE_MANY payload: what, then each (index, record).
fn many(w: u8, recs: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut p = vec![w];
    for (i, b) in recs {
        p.extend(i.to_le_bytes());
        p.push(b.len() as u8);
        p.extend_from_slice(b);
    }
    p
}

/// A channel record with another name and frequency (the record's own layout: num, zone, rx, name...).
fn edited(rec: &[u8], name: &str, rx: u32) -> Vec<u8> {
    let mut b = rec.to_vec();
    b[4..8].copy_from_slice(&rx.to_le_bytes());
    b[8..24].fill(0);
    b[8..8 + name.len()].copy_from_slice(name.as_bytes());
    b
}

fn all_bytes(c: &mut Console, r: &mut Rt880, w: u8, n: u16) -> Vec<(u16, Vec<u8>)> {
    all_records(c, r, w, n)
}

#[test]
fn channel_and_zone_writes_match_ferrites() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    let (o, t) = both(&mut c, &mut r, &mut f, msg::BEGIN, &[3, 0]);
    assert_eq!((o.0, t.0), (0, 0));
    let ch0 = f.read_one(what::CHANNEL, 0).unwrap();
    let ch4 = f.read_one(what::CHANNEL, 4).unwrap();
    // channel 0 renamed and retuned; a new channel 40, a copy of channel 4 under another name
    let mut new40 = edited(&ch4, "New repeater", 14_572_500);
    new40[0..2].copy_from_slice(&40u16.to_le_bytes());
    let p = many(what::CHANNEL, &[(0, edited(&ch0, "Calling 2m", 14_552_500)), (40, new40)]);
    let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &p);
    assert_eq!(o, t, "WRITE_MANY's answer: ok, 2 applied");
    assert_eq!(o, (0, vec![2]));
    // channel 4 (slot B is on it) renamed: the slot follows
    let p = many(what::CHANNEL, &[(4, edited(&ch4, "Club rpt 2", 14_575_000))]);
    assert_eq!(both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &p), ((0, vec![1]), (0, vec![1])));
    let ui = readback(&mut c, &mut r);
    assert_eq!(ui.cards[1]["name"], "Club rpt 2", "slot B shows its channel's new name");
    assert_eq!(r.app.slot(1).f, 14_575_000, "and is retuned to its new frequency");
    // a channel deleted under a slot: the slot is back on VFO
    let p = many(what::CHANNEL, &[(4, vec![])]);
    assert_eq!(both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &p), ((0, vec![1]), (0, vec![1])));
    assert_eq!(r.app.slot(1).chan, None, "slot B left on VFO");
    let p = many(what::CHANNEL, &[(4, edited(&ch4, "Club rpt 2", 14_575_000))]);
    assert_eq!(both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &p), ((0, vec![1]), (0, vec![1])));
    // a refused record: the same status and count; the rest of the frame isn't applied
    let p = many(what::CHANNEL, &[(5, edited(&ch4, "ok", 14_575_000)), (6, edited(&ch4, "bad\u{1}", 14_575_000))]);
    let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &p);
    assert_eq!((o.0, o.1[0]), (t.0, t.1[0]), "refused at the same record");
    assert_eq!(o.0, Status::Invalid as u8);
    assert!(String::from_utf8_lossy(&o.1[1..]).contains("printable"), "with its reason");
    // deletes: by DELETE, and by an empty record
    let (o, t) = both(&mut c, &mut r, &mut f, msg::DELETE, &[what::CHANNEL, 40, 0]);
    assert_eq!((o.0, t.0), (0, 0));
    let p = many(what::CHANNEL, &[(1, vec![])]);
    assert_eq!(both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &p), ((0, vec![1]), (0, vec![1])));
    // a zone renamed
    let z2 = f.read_one(what::ZONE, 2).unwrap();
    let mut z = z2.clone();
    z[..16].fill(0);
    z[..7].copy_from_slice(b"Airband");
    let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &many(what::ZONE, &[(2, z)]));
    assert_eq!(o, t);
    assert_eq!(both(&mut c, &mut r, &mut f, msg::END, &[]), ((0, vec![]), (0, vec![])));
    // every channel and zone now, byte for byte
    let ours = all_bytes(&mut c, &mut r, what::CHANNEL, 4000);
    for (num, bytes) in &ours {
        assert_eq!(f.read_one(what::CHANNEL, *num).as_ref(), Ok(bytes), "channel {num}");
    }
    assert!(!ours.iter().any(|(n, _)| *n == 1 || *n == 40), "the deleted ones are gone");
    for (z, bytes) in all_bytes(&mut c, &mut r, what::ZONE, DEMO.len() as u16) {
        assert_eq!(f.read_one(what::ZONE, z).as_ref(), Ok(&bytes), "zone {z}");
    }
}

#[test]
fn a_frequency_the_rt880_cant_tune_is_refused() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let rec = all_records(&mut c, &mut r, what::CHANNEL, 1)[0].1.clone();
    let a = c.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, &[(9, edited(&rec, "2.4 GHz", 240_000_000))]));
    assert_eq!((a.status, a.rest[0]), (Status::Invalid as u8, 0));
    assert!(String::from_utf8_lossy(&a.rest[1..]).contains("RT-880"));
}

#[test]
fn the_settings_record_written_in_parts_matches_ferrites() {
    use ferrite_app_c::persist::Persist;
    use ferrite_app_c::settings::Settings;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = RadioSide::new();
    let mut s = Settings::DEFAULT;
    s.theme = 1; // Daylight
    let mut rec = VecSink(Vec::new());
    s.save(&mut rec);
    let rec = rec.0;
    let total = rec.len() as u16;
    for (k, part) in rec.chunks(200).enumerate() {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend(((k * 200) as u16).to_le_bytes());
        p.extend(total.to_le_bytes());
        p.extend_from_slice(part);
        let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE, &p);
        assert_eq!((o.0, t.0), (0, 0), "part {k}");
    }
    let mut off = 0u16;
    while off < total {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend(off.to_le_bytes());
        p.push(200);
        let (o, t) = both(&mut c, &mut r, &mut f, msg::READ, &p);
        assert_eq!(o, t, "the settings as read back, from {off}");
        off += (o.1.len() - 2) as u16;
    }
    assert_eq!(readback(&mut c, &mut r).state.get("theme").and_then(|v| v.as_i64()), Some(1), "the RT-880 draws in Daylight now");
    ferrite_ui_c::theme::set(0); // the theme is one for the whole process: back to Dark for the other tests
}

/// The tests that draw, or change the theme (a process-wide setting, as on the radio), one at a time.
fn theme_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

/// LINK-67/68: Console stops any scan before it writes: `STATE` read with its own parser, a scan started and
/// stopped with its own `TUNE` payloads.
#[test]
fn state_and_tune_as_consoles_write_uses_them() {
    use ferrite_console_core::state::{parse, tune_payload};
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let st = |c: &mut Console, r: &mut Rt880| {
        let a = c.one(r, msg::STATE, &[]);
        assert_eq!(a.status, 0);
        parse(&a.rest).expect("a STATE record Console reads")
    };
    let s = st(&mut c, &mut r);
    assert_eq!(s.slots.len(), 3);
    let b = &s.slots[1];
    assert_eq!((b.on_channel, b.channel, b.zone, b.hz, b.mode, b.name.as_str()), (true, Some(5), Some(1), 145_700_000, "NFM", "Club repeater"));
    assert!(s.slots.iter().all(|x| !x.scanning));
    assert_eq!(s.slots[2].broadcast, true, "slot C on FM broadcast");
    let a = c.one(&mut r, msg::TUNE, &tune_payload(0, "scan", 1).unwrap());
    assert_eq!(a.status, 0);
    assert_eq!(st(&mut c, &mut r).slots.iter().map(|x| x.scanning).collect::<Vec<_>>(), [true, false, false], "A scanning");
    let a = c.one(&mut r, msg::TUNE, &tune_payload(0, "scan", 0).unwrap());
    assert_eq!(a.status, 0);
    assert!(st(&mut c, &mut r).slots.iter().all(|x| !x.scanning), "stopped");
    // a channel by number (Console's 1-based), then a step: slot A follows
    assert_eq!(c.one(&mut r, msg::TUNE, &tune_payload(0, "channel", 3).unwrap()).status, 0);
    assert_eq!(st(&mut c, &mut r).slots[0].name, "70 cm calling");
    assert_eq!(c.one(&mut r, msg::TUNE, &tune_payload(0, "step", 1).unwrap()).status, 0);
    assert_eq!(st(&mut c, &mut r).slots[0].name, "70 cm simplex");
    assert_eq!(r.app.slot(0).f, 43_345_000);
}

// ---- The store on the SPI flash ----

/// Everything Console reads: every channel and zone record and the settings record, as bytes.
fn everything(c: &mut Console, r: &mut Rt880) -> (Vec<(u16, Vec<u8>)>, Vec<(u16, Vec<u8>)>, Vec<u8>) {
    let chans = all_records(c, r, what::CHANNEL, 4000);
    let n = c.one(r, msg::USED, &[what::ZONE]).rest.len();
    let _ = n;
    let zones = all_records(c, r, what::ZONE, r.app.store().zones());
    let mut set = Vec::new();
    loop {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend((set.len() as u16).to_le_bytes());
        p.push(200);
        let a = c.one(r, msg::READ, &p);
        assert_eq!(a.status, 0);
        let total = u16::from_le_bytes([a.rest[0], a.rest[1]]) as usize;
        set.extend_from_slice(&a.rest[2..]);
        if set.len() >= total {
            break;
        }
    }
    (chans, zones, set)
}

#[test]
fn what_console_writes_survives_a_restart() {
    use ferrite_app_c::settings::Settings;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let ch0 = all_records(&mut c, &mut r, what::CHANNEL, 1)[0].1.clone();
    let mut new40 = edited(&ch0, "New one", 14_572_500);
    new40[0..2].copy_from_slice(&40u16.to_le_bytes());
    let p = many(what::CHANNEL, &[(0, edited(&ch0, "Calling 2m", 14_552_500)), (40, new40), (1, vec![])]);
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &p).status, 0);
    let mut z = all_records(&mut c, &mut r, what::ZONE, 6)[2].1.clone();
    z[..16].fill(0);
    z[..7].copy_from_slice(b"Airband");
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::ZONE, &[(2, z)])).status, 0);
    let mut s = Settings::DEFAULT;
    s.theme = 1;
    let mut rec = VecSink(Vec::new());
    s.save(&mut rec);
    let mut wp = vec![what::SETTINGS, 0, 0, 0, 0];
    wp.extend((rec.0.len() as u16).to_le_bytes());
    wp.extend_from_slice(&rec.0);
    for (k, part) in rec.0.chunks(200).enumerate() {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend(((k * 200) as u16).to_le_bytes());
        p.extend((rec.0.len() as u16).to_le_bytes());
        p.extend_from_slice(part);
        assert_eq!(c.one(&mut r, msg::WRITE, &p).status, 0);
    }
    let before = everything(&mut c, &mut r);
    r.restart();
    let mut c = Console::open(&mut r);
    let after = everything(&mut c, &mut r);
    assert!(before.0 == after.0, "the channels, byte for byte");
    assert!(before.1 == after.1, "the zones");
    assert!(before.2 == after.2, "the settings record");
    assert!(after.0.iter().any(|(n, _)| *n == 40) && !after.0.iter().any(|(n, _)| *n == 1));
    assert_eq!(readback(&mut c, &mut r).state.get("theme").and_then(|v| v.as_i64()), Some(1), "still Daylight");
    ferrite_ui_c::theme::set(0);
}

/// DELETE of a zone, on both (Ferrite's CHAN-12): its channels go to no zone, an earlier zone stays as an empty one,
/// the last one goes; every channel and zone reads back the same.
#[test]
fn deleting_a_zone_matches_ferrites() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    let (o, t) = both(&mut c, &mut r, &mut f, msg::DELETE, &[what::ZONE, 1, 0]);
    assert_eq!((o.0, t.0), (0, 0));
    assert_eq!((r.app.store().zones(), r.app.store().zone_len(1)), (6, 0), "Repeaters stays, empty");
    let (o, t) = both(&mut c, &mut r, &mut f, msg::DELETE, &[what::ZONE, 5, 0]);
    assert_eq!((o.0, t.0), (0, 0));
    assert_eq!(r.app.store().zones(), 5, "the last zone goes");
    for (num, bytes) in all_records(&mut c, &mut r, what::CHANNEL, 4000) {
        assert_eq!(f.read_one(what::CHANNEL, num).as_ref(), Ok(&bytes), "channel {num}");
    }
    for (z, bytes) in all_records(&mut c, &mut r, what::ZONE, 5) {
        assert_eq!(f.read_one(what::ZONE, z).as_ref(), Ok(&bytes), "zone {z}");
    }
    assert_eq!(f.ask(msg::USED, &[what::ZONE]), { let a = c.one(&mut r, msg::USED, &[what::ZONE]); (a.status, a.rest) }, "the same zones in use");
    r.restart();
    assert_eq!((r.app.store().zones(), r.app.store().zone_len(1), r.app.store().count()), (5, 0, 26), "the same after a restart");
}

/// What writes cost on the chip: a new channel into an empty number is programmed (no erase); changing one rewrites
/// its sector (2 erases: the scratch and the sector).
#[test]
fn what_writes_cost_in_erases() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let recs = all_records(&mut c, &mut r, what::CHANNEL, 4000);
    let e0 = r.spi.erases();
    let new: Vec<(u16, Vec<u8>)> = recs
        .iter()
        .map(|(n, b)| {
            let mut b = b.clone();
            b[0..2].copy_from_slice(&(n + 100).to_le_bytes());
            (n + 100, b)
        })
        .collect();
    for part in new.chunks(4) {
        assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, part)).status, 0);
    }
    assert_eq!(r.spi.erases() - e0, 0, "26 new channels: no erase");
    let e1 = r.spi.erases();
    let renamed: Vec<(u16, Vec<u8>)> = recs.iter().map(|(n, b)| (*n, edited(b, "Renamed", u32::from_le_bytes([b[4], b[5], b[6], b[7]])))).collect();
    for part in renamed.chunks(4) {
        assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, part)).status, 0);
    }
    assert_eq!(r.spi.erases() - e1, 2 * 26, "26 changed: one rewrite each");
    let e2 = r.spi.erases();
    assert_eq!(c.one(&mut r, msg::DELETE, &[what::CHANNEL, 100, 0]).status, 0);
    assert_eq!(r.spi.erases() - e2, 0, "a delete clears a byte");
    assert_eq!(r.app.store().count(), 51);
}

/// Power lost at every point of a sector rewrite: at the next start each channel is whole, the changed one either
/// as it was or as written, and the store's sectors stay good.
#[test]
fn a_rewrite_cut_short_is_finished_at_the_next_start() {
    let probe = Spi::new();
    let mut app = App::new();
    probe.mount(&mut app);
    let old = app.store().get(4).unwrap();
    let mut new = old;
    new.name = [0; 16];
    new.name[..9].copy_from_slice(b"Cut short");
    new.rx = 14_575_000;
    let ops0 = probe.ops();
    app.store_mut().put(new).unwrap();
    let total = probe.ops() - ops0;
    assert!(total > 50, "a rewrite: {total} erases and programs");
    let mut finished = 0;
    for cut in 0..=total {
        let spi = Spi::new();
        let mut app = App::new();
        spi.mount(&mut app);
        let before: Vec<_> = (0..30).map(|n| app.store().get(n)).collect();
        spi.cut_after(Some(cut));
        let _ = app.store_mut().put(new);
        spi.cut_after(None);
        let mut again = App::new();
        let how = spi.mount(&mut again);
        let got = again.store().get(4);
        assert!(got == Some(old) || got == Some(new), "cut after {cut} of {total}: channel 5 whole");
        for n in (0..30).filter(|&n| n != 4) {
            assert!(again.store().get(n) == before[n as usize], "cut after {cut}: channel {} untouched", n + 1);
        }
        assert_eq!(again.store().count(), 26, "cut after {cut}");
        if how == rt880_app::store::Mounted::Recovered {
            finished += 1;
            assert!(got == Some(new), "a recovered rewrite is the new one");
        }
    }
    assert!(finished > 0, "some cuts left a rewrite to finish");
}

/// The store keeps to its own sectors: the calibration and data around it, filled as a used chip, stay as they were
/// through a format, writes, a zone deletion and a restart.
#[test]
fn nothing_outside_the_store_changes() {
    let spi = Spi::new();
    for a in [0x0C_6000u32, 0x0D_6000, 0x0D_7000, STORE_END, 0x0E_F000, 0x0F_4000, 0x0F_D000, 0x10_0000, 0x3E_0000] {
        let mut s = spi.sector(a);
        for (k, b) in s.iter_mut().enumerate() {
            *b = (k as u32 ^ a >> 12) as u8;
        }
    }
    let before = spi.outside();
    let mut r = Rt880::on(spi.clone());
    let mut c = Console::open(&mut r);
    let ch0 = all_records(&mut c, &mut r, what::CHANNEL, 1)[0].1.clone();
    let p = many(what::CHANNEL, &[(0, edited(&ch0, "x", 14_552_500)), (999, { let mut b = ch0.clone(); b[0..2].copy_from_slice(&999u16.to_le_bytes()); b })]);
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &p).status, 0);
    assert_eq!(c.one(&mut r, msg::DELETE, &[what::ZONE, 0, 0]).status, 0);
    r.restart();
    assert!(spi.outside() == before, "every sector outside the store's as it was");
    assert_eq!(r.app.store().count(), 27);
    let _ = (CHANS, SCRATCH);
}

/// The slots and which one is active survive a restart (a report on v0.18: a slot put on a channel came back
/// on its default after a reboot), saved only once they have stayed the same SLOTS_SAVE_MS: a restart before that
/// brings the earlier state back, and scrolling writes nothing until it settles.
#[test]
fn the_slots_survive_a_restart_once_settled() {
    let _t = theme_lock();
    let live = Live::new();
    let mut r = Rt880::new();
    let first = [r.app.slot(0), r.app.slot(1), r.app.slot(2)];
    // A two steps up, then B active and a step down: as on the keys
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Short(Key::Exit)); // v0.31: EXIT is the slot key
    r.app.key(Ev::Down(Key::Down));
    let changed = [r.app.slot(0), r.app.slot(1), r.app.slot(2)];
    assert_ne!(changed, first, "the keys changed the slots");
    assert_eq!(r.app.active(), 1, "B active");
    // not yet settled long enough: a restart brings the earlier slots back
    r.app.tick(1_000, &live);
    r.app.tick(1_000 + SLOTS_SAVE_MS - 1, &live);
    r.restart();
    assert_eq!([r.app.slot(0), r.app.slot(1), r.app.slot(2)], first);
    assert_eq!(r.app.active(), 0);
    // again, and this time settled: saved, and back after the restart
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Short(Key::Exit)); // v0.31: EXIT is the slot key
    r.app.key(Ev::Down(Key::Down));
    let want = [r.app.slot(0), r.app.slot(1), r.app.slot(2)];
    r.app.tick(1_000, &live);
    r.app.tick(1_000 + SLOTS_SAVE_MS, &live);
    let erases = r.spi.erases();
    r.restart();
    assert_eq!([r.app.slot(0), r.app.slot(1), r.app.slot(2)], want);
    assert_eq!(r.app.active(), 1);
    // a second save of the same slots writes nothing
    r.app.tick(20_000, &live);
    r.app.tick(20_000 + SLOTS_SAVE_MS, &live);
    assert_eq!(r.spi.erases(), erases, "nothing changed: no erase");
}

/// v0.31: Ferrite's keys on the RT-880's. EXIT is the slot key once home has shown a second (the RM-08's rule); \*
/// mutes, \* \* turns off, \* on; SIDE1 a tap latches the monitor, held alone opens it until let go, + ▲ the squelch
/// (its release then nothing); # pauses the watch while a watched slot receives, else the keys; hold \* V/M; SIDE2 a
/// scan the radio's verdicts pace, a hit stops it and SIDE2 there leaves the slot on it.
#[test]
fn ferrites_keys_on_the_rt880() {
    let mut r = Rt880::new();
    let mut live = Live::new();
    let tap = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Short(k));
        r.app.key(Ev::Up(k));
    };
    r.app.tick(2_000, &live);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 1, "EXIT: the next slot");
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Exit);
    r.app.tick(2_500, &live);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 1, "EXIT backing out of a menu doesn't move the slot");
    r.app.tick(3_600, &live);
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 0);
    // HOME-15
    tap(&mut r, Key::Star);
    assert_eq!((r.app.muted(), r.app.off()), (1, 0), "* mutes");
    r.app.tick(3_900, &live);
    tap(&mut r, Key::Star);
    assert_eq!((r.app.muted(), r.app.off()), (0, 1), "* * off");
    assert_eq!(r.app.watch_mask() & 1, 0);
    tap(&mut r, Key::Star);
    assert_eq!((r.app.muted(), r.app.off()), (0, 0), "* on");
    // SQL-9, SQL-10
    tap(&mut r, Key::Side1);
    assert_eq!(r.app.monitor(), 1, "SIDE1 tap: monitor latched");
    tap(&mut r, Key::Side1);
    assert_eq!(r.app.monitor(), 0);
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Long(Key::Side1));
    assert_eq!(r.app.monitor(), 1, "SIDE1 held: open");
    r.app.key(Ev::Up(Key::Side1));
    assert_eq!(r.app.monitor(), 0, "let go: closed");
    let sq = r.app.slot(0).sq;
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    r.app.key(Ev::Short(Key::Side1));
    r.app.key(Ev::Up(Key::Side1));
    assert_eq!((r.app.slot(0).sq, r.app.monitor()), (sq + 1, 0), "SIDE1 + UP: the squelch, no monitor");
    // WATCH-6, HOME-10
    live.rx[1] = true;
    r.app.tick(4_000, &live);
    assert_ne!(r.app.watch_mask(), 0);
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.watch_mask(), 0, "# paused the watch");
    tap(&mut r, Key::Hash);
    assert_ne!(r.app.watch_mask(), 0, "# again: on");
    live.rx[1] = false;
    r.app.tick(4_100, &live);
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::Help, "# with nothing to pause: the keys");
    tap(&mut r, Key::Exit);
    // V/M
    r.app.tick(6_000, &live);
    r.app.key(Ev::Down(Key::Star));
    r.app.key(Ev::Long(Key::Star));
    r.app.key(Ev::Up(Key::Star));
    assert!(r.app.slot(0).chan.is_some(), "hold *: the VFO to a channel");
    r.app.key(Ev::Down(Key::Star));
    r.app.key(Ev::Long(Key::Star));
    r.app.key(Ev::Up(Key::Star));
    assert!(r.app.slot(0).chan.is_none(), "hold * again: the VFO");
    // SCAN-1: a VFO scan paced by the radio's verdicts
    let f0 = r.app.slot(0).f;
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    let f1 = r.app.slot(0).f;
    assert_ne!(f1, f0, "the first step at once");
    live.heard = None;
    r.app.tick(6_100, &live);
    assert_eq!(r.app.slot(0).f, f1, "no verdict yet: it waits");
    live.heard = Some((f1, r.app.slot(0).rx_tone, false));
    r.app.tick(6_200, &live);
    let f2 = r.app.slot(0).f;
    assert_ne!(f2, f1, "nothing heard: on");
    live.heard = Some((f2, r.app.slot(0).rx_tone, true));
    r.app.tick(6_300, &live);
    r.app.tick(6_400, &live);
    assert_eq!(r.app.slot(0).f, f2, "a hit: it stays");
    tap(&mut r, Key::Side2);
    assert_ne!(r.app.screen(), Screen::Scan);
    assert_eq!(r.app.slot(0).f, f2, "SIDE2 on a hit: the slot stays on it");
}

/// v0.33: Ferrite's tone picker on the RT-880's keys (MENU 4): RX and TX apart; * the mode, digits a DCS code in
/// octal; EXIT puts both back; MENU keeps, on a channel into its record.
#[test]
fn the_tone_picker_sets_rx_and_tx_apart() {
    let mut r = Rt880::new();
    let tap = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Short(k));
        r.app.key(Ev::Up(k));
    };
    r.app.tick(2_000, &Live::new());
    assert_eq!((r.app.slot(0).tone, r.app.slot(0).rx_tone), (0, 0));
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(4));
    assert_eq!(r.app.screen(), Screen::Tones);
    tap(&mut r, Key::Up); // TX to RX
    tap(&mut r, Key::Star); // Off to CTCSS
    tap(&mut r, Key::Star); // to DCS-N: D023N
    assert_eq!(r.app.slot(0).rx_tone, 0x8000 | 0o23);
    tap(&mut r, Key::Digit(2));
    tap(&mut r, Key::Digit(5));
    assert_eq!((r.app.slot(0).rx_tone, r.app.slot(0).tone), (0x8000 | 0o25, 0), "RX only: D025N typed");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Quick, "MENU keeps");
    // again, and EXIT puts it back
    tap(&mut r, Key::Digit(4));
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.slot(0).rx_tone, 0);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.slot(0).rx_tone, 0x8000 | 0o25, "EXIT: as it was");
    // SIDE2 + UP: the next code in the mode
    tap(&mut r, Key::Digit(4));
    tap(&mut r, Key::Up);
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!(r.app.slot(0).rx_tone, 0x8000 | 0o26, "SIDE2 + UP: D026N");
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    // a channel slot: B, on channel 5 (both tones 88.5); TX off and kept into its record
    r.app.tick(4_000, &Live::new());
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 1);
    let num = r.app.slot(1).chan.expect("B on a channel");
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(4));
    tap(&mut r, Key::Hash); // TX off
    tap(&mut r, Key::Up); // RX
    tap(&mut r, Key::Star); // CTCSS: 67.0
    tap(&mut r, Key::Digit(8));
    tap(&mut r, Key::Digit(8));
    tap(&mut r, Key::Digit(5)); // 88.5
    tap(&mut r, Key::Menu);
    let c = r.app.store().get(num).unwrap();
    assert_eq!((c.cfg.tx_tone, c.cfg.rx_tone), (0, 885), "RX 88.5 only, kept into the channel");
    assert_eq!((r.app.slot(1).tone, r.app.slot(1).rx_tone), (0, 885));
}

/// v0.34: SIDE2 held alone opens the counter (not after SIDE2 + UP); its readings fill the list, one signal one row;
/// # holds; MENU puts the active slot's VFO on it. A key beeps (not PTT) while Key beep is on; the brightness is
/// Ferrite's curve, 7 of 10 at first.
#[test]
fn the_counter_the_beep_and_the_light() {
    let mut r = Rt880::new();
    let mut live = Live::new();
    r.app.tick(2_000, &live);
    assert_eq!(r.app.backlight_duty(), 355, "level 7: Ferrite's 35.5 %");
    while r.app.pop_cmd().is_some() {}
    r.app.key(Ev::Down(Key::Digit(5)));
    assert!(matches!(r.app.pop_cmd(), Some(rt880_app::Cmd::Beep)), "a key beeps");
    r.app.key(Ev::Short(Key::Digit(5)));
    r.app.key(Ev::Up(Key::Digit(5)));
    r.app.key(Ev::Short(Key::Exit));
    r.app.key(Ev::Long(Key::Exit));
    while r.app.pop_cmd().is_some() {}
    r.app.key(Ev::Down(Key::Ptt));
    assert!(r.app.pop_cmd().map_or(true, |c| !matches!(c, rt880_app::Cmd::Beep)), "PTT doesn't");
    r.app.key(Ev::Up(Key::Ptt));
    // SIDE2 + UP, held long: big steps, no counter
    r.app.tick(5_000, &live);
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Long(Key::Side2));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!(r.app.screen(), Screen::Home);
    // held alone: the counter
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Long(Key::Side2));
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!(r.app.screen(), Screen::Counter);
    assert!(r.app.counting().is_some());
    live.counted = Some((44_600_625, -60));
    r.app.tick(5_100, &live);
    live.counted = Some((44_600_700, -58));
    r.app.tick(5_200, &live);
    live.counted = None;
    r.app.tick(5_300, &live);
    r.app.key(Ev::Short(Key::Menu));
    assert_eq!(r.app.screen(), Screen::Home);
    assert_eq!((r.app.slot(0).f, r.app.slot(0).chan), (44_600_625, None), "MENU: the VFO on the newest reading's channel (TSRCH-17)");
    assert!(r.app.counting().is_none());
}

/// v0.36: Ferrite's checks at PTT (TX-1, TX-20) on the RT-880, with one difference: until the region is set nothing is sent
/// (Ferrite allows 144-146 and 430-440 MHz); in the UK 2 m
/// keys (the dry-run screen), 449.0 MHz is out of band (the 70 cm band named) unless Extend
/// TX is on; AM is receive only.
#[test]
fn ferrites_transmit_checks() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let ptt = |r: &mut Rt880| {
        r.app.key(Ev::Down(Key::Ptt));
        let s = r.app.screen();
        r.app.key(Ev::Up(Key::Ptt));
        s
    };
    let a = r.app.active();
    assert_eq!(r.app.slot(a).f, 14_550_000);
    assert_eq!(ptt(&mut r), Screen::Home, "no region: nothing is sent");
    assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Region isn't set");
    r.app.tick(2_500, &Live::new());
    r.app.set_freq(a, 44_900_000);
    assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Region isn't set");
    r.app.set_freq(a, 14_550_000);
    r.app.set_value(Item::Region, 3); // the UK
    assert_eq!(ptt(&mut r), Screen::Tx, "2 m in the UK: the dry run");
    r.app.tick(3_000, &Live::new());
    r.app.set_freq(a, 44_900_000);
    assert_eq!(ptt(&mut r), Screen::Home, "449.0 out of band");
    let (h, b) = rt880_app::tx_refusal(&r.app).expect("refused");
    assert_eq!((h, std::str::from_utf8(b.as_bytes()).unwrap()), ("Out of band", "70 cm: 430-440"));
    r.app.set_value(Item::ExtendTx, 1);
    assert!(rt880_app::tx_refusal(&r.app).is_none(), "Extend TX: calibrated there");
    r.app.set_freq(a, 2_850_000);
    assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Disabled", "10 m: A2's transmit is built and off");
    r.app.set_freq(a, 92_000_000);
    assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Disabled", "920 MHz: A2's transmit is built and off");
    r.app.set_freq(a, 40_600_000);
    assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Emergency frequency", "TX-3: 406 MHz");
    r.app.set_freq(a, 44_900_000);
    r.app.set_mode(a, 2);
    assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Receive only", "AM");
}

/// v0.39: TX-3, an emergency frequency: PTT prompts, a second PTT within 5 s keys (TxEmergency), the prompt times
/// out; the key-up extras follow Ferrite's settings (end tone, tail, DTMF timing); while keyed a digit sends its
/// DTMF and its release goes back to the microphone.
#[test]
fn emergency_prompt_extras_and_keyed_dtmf() {
    use rt880_app::model::Item;
    use rt880_app::Cmd;
    let mut r = Rt880::new();
    let live = Live::new();
    r.app.tick(2_000, &live);
    let a = r.app.active();
    r.app.set_value(Item::Region, 3);
    r.app.set_value(Item::ExtendTx, 1);
    r.app.set_freq(a, 40_605_000);
    while r.app.pop_cmd().is_some() {}
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Emergency, "the prompt");
    assert!(!std::iter::from_fn(|| r.app.pop_cmd()).any(|c| matches!(c, Cmd::Tx(true) | Cmd::TxEmergency)), "nothing keyed yet");
    r.app.tick(4_000, &live);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx, "the second PTT keys");
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).any(|c| matches!(c, Cmd::TxEmergency)), "confirmed");
    // keyed: a digit's DTMF while held
    r.app.key(Ev::Down(Key::Digit(5)));
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).any(|c| matches!(c, Cmd::Keyed(b'5'))));
    r.app.key(Ev::Up(Key::Digit(5)));
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).any(|c| matches!(c, Cmd::Keyed(0))));
    r.app.key(Ev::Up(Key::Ptt));
    // the prompt times out
    r.app.tick(5_000, &live);
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Emergency);
    r.app.tick(10_500, &live);
    assert_eq!(r.app.screen(), Screen::Home, "timed out");
    // extras
    let x = r.app.tx_extras();
    assert_eq!((x.end_tone, x.tail_tx, x.tail_rx, x.dtmf_ms, x.dtmf_delay_ms), (0, false, false, 100, 300), "Ferrite's defaults");
    r.app.set_value(Item::EndTone, 2);
    r.app.set_value(Item::TailMode, 3);
    let x = r.app.tx_extras();
    assert_eq!((x.end_tone, x.tail_tx, x.tail_rx), (2, true, true));
}

/// v0.41: Ferrite's band scope on the RT-880's keys: hold 1 opens it around the active slot; the radio side's sweep
/// (Live::scope) gives the strongest; # centres on it; SIDE1 listens at the marker, PTT then transmits there; 1 steps
/// Bars; MENU tunes the VFO to the marker.
#[test]
fn the_band_scope() {
    use rt880_app::model::{Item, SCOPE_BARS};
    use rt880_app::Cmd;
    let mut r = Rt880::new();
    let mut live = Live::new();
    r.app.tick(2_000, &live);
    let a = r.app.active();
    let f0 = r.app.slot(a).f;
    r.app.key(Ev::Down(Key::Digit(1)));
    r.app.key(Ev::Long(Key::Digit(1)));
    r.app.key(Ev::Up(Key::Digit(1)));
    assert_eq!(r.app.screen(), Screen::Scope);
    let q = r.app.scoping().expect("sweeping");
    assert_eq!((q.centre, q.n, q.step, q.listen), (f0, 60, 2500, None), "Ferrite's defaults: 60 bars, 25 kHz");
    // a sweep with a signal at bar 40
    live.scope.centre = f0;
    live.scope.n = 60;
    live.scope.bars = [0; SCOPE_BARS];
    for b in live.scope.bars[..60].iter_mut() {
        *b = 40;
    }
    live.scope.bars[40] = 90;
    live.scope.sweeps = 1;
    r.app.tick(2_100, &live);
    r.app.key(Ev::Short(Key::Hash));
    let c = r.app.scoping().unwrap().centre;
    assert_eq!(c, f0 + 10 * 2500, "# centres on the strongest");
    // SIDE1: listen at the marker (the centre)
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Short(Key::Side1));
    r.app.key(Ev::Up(Key::Side1));
    assert_eq!(r.app.scoping().unwrap().listen, Some((c, r.app.slot(a).mode)), "listening at the marker");
    // PTT while listening: the VFO there, home, keyed
    r.app.set_value(Item::Region, 3);
    while r.app.pop_cmd().is_some() {}
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    assert_eq!(r.app.slot(a).f, c);
    assert!(std::iter::from_fn(|| r.app.pop_cmd()).any(|x| matches!(x, Cmd::Tx(true))));
    r.app.key(Ev::Up(Key::Ptt));
    // back on the scope: 1 steps Bars, MENU tunes to the marker
    r.app.key(Ev::Down(Key::Digit(1)));
    r.app.key(Ev::Long(Key::Digit(1)));
    r.app.key(Ev::Up(Key::Digit(1)));
    assert_eq!(r.app.screen(), Screen::Scope);
    r.app.key(Ev::Short(Key::Digit(1)));
    assert_eq!(r.app.scoping().unwrap().n, 120, "1: the next Bars");
    let steps = [(); 8].map(|_| {
        r.app.key(Ev::Short(Key::Digit(3)));
        r.app.scoping().unwrap().step
    });
    assert_eq!(steps, [5_000, 10_000, 500, 625, 833, 1_000, 1_250, 2_500], "3: the next Step, round from the smallest");
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Short(Key::Menu));
    assert_eq!(r.app.screen(), Screen::Home);
    assert_eq!(r.app.slot(a).f, c + 2500, "MENU: the VFO on the marker, a bar up");
}

/// v0.42: Ferrite's tone search (TSRCH-1 to TSRCH-9): MENU 0 3 5 opens it searching; the radio side's finding
/// shows; MENU sets the RX tone and asks about TX, MENU again sets TX too; EXIT before leaves the tones; on a
/// channel # saves the found tone into its record.
#[test]
fn tone_search() {
    let mut r = Rt880::new();
    let mut live = Live::new();
    r.app.tick(2_000, &live);
    let tap = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Short(k));
        r.app.key(Ev::Up(k));
    };
    let a = r.app.active();
    let (rx0, tx0) = (r.app.slot(a).rx_tone, r.app.slot(a).tone);
    for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(5)] {
        tap(&mut r, k);
    }
    assert_eq!(r.app.screen(), Screen::ToneSearch);
    assert!(r.app.tone_searching());
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.slot(a).rx_tone, r.app.slot(a).tone), (rx0, tx0), "EXIT: unchanged");
    // again, and a tone found: 88.5 Hz
    for k in [Key::Digit(5)] {
        tap(&mut r, k);
    }
    assert_eq!(r.app.screen(), Screen::ToneSearch);
    live.tone_found = 885;
    r.app.tick(2_100, &live);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(a).rx_tone, 885, "MENU: the RX tone");
    assert!(!r.app.tone_searching(), "asking about TX");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.slot(a).rx_tone, r.app.slot(a).tone), (885, 885), "MENU again: TX too");
    // on a channel: # saves it into the record (applied goes back one level, to Tools: hold EXIT home)
    assert_eq!(r.app.screen(), Screen::Group(3));
    r.app.key(Ev::Long(Key::Exit));
    r.app.tick(7_000, &live);
    tap(&mut r, Key::Exit); // B, on a channel
    let b = r.app.active();
    let num = r.app.slot(b).chan.expect("B on a channel");
    for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(5)] {
        tap(&mut r, k);
    }
    live.tone_found = 0x8000 | 0o23;
    r.app.tick(7_100, &live);
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.store().get(num).unwrap().cfg.rx_tone, 0x8000 | 0o23, "# saved D023N into the channel");
}

/// v0.43: MENU 8 on a channel opens Ferrite's channel editor: SIDE2 + UP changes a value, saved at once, the slot
/// following; MENU on the name types it with multi-tap; * undoes; on a VFO MENU 8 saves it as a new channel.
#[test]
fn channel_editor_and_save_as_channel() {
    let mut r = Rt880::new();
    let live = Live::new();
    r.app.tick(2_000, &live);
    let tap = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Short(k));
        r.app.key(Ev::Up(k));
    };
    tap(&mut r, Key::Exit); // B, on a channel
    let b = r.app.active();
    let num = r.app.slot(b).chan.expect("B on a channel");
    may_send(&mut r, num);
    let before = r.app.store().get(num).unwrap();
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::ChEdit);
    // down to the grid's Power (zone, name, freq, mode, rx, tx, offset, power: 7 steps)
    for _ in 0..7 {
        r.app.key(Ev::Down(Key::Down));
    }
    tap(&mut r, Key::Menu); // the next value
    r.app.tick(3_600, &live); // settled: saved
    let p1 = r.app.store().get(num).unwrap().cfg.power;
    assert_eq!(p1, (before.cfg.power + 1) % 3, "MENU: the next power, saved");
    assert_eq!(r.app.slot(b).power, p1, "the slot follows");
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Side2));
    r.app.tick(5_200, &live);
    assert_eq!(r.app.store().get(num).unwrap().cfg.power, (p1 + 1) % 3, "SIDE2 + UP: the next again");
    tap(&mut r, Key::Star);
    r.app.tick(6_800, &live);
    assert_eq!(r.app.store().get(num).unwrap().cfg.power, p1, "*: undone");
    // the name: up to it, MENU, type "AB 1" with multi-tap, keep
    for _ in 0..6 {
        r.app.key(Ev::Down(Key::Up));
    }
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    let len = before.name.iter().position(|&c| c == 0).unwrap_or(16);
    for _ in 0..len {
        tap(&mut r, Key::Exit); // clear the old name (EXIT on an empty name would leave)
    }
    let mut now = 7_000;
    let mut press = |r: &mut Rt880, k: Key, dt: u32| {
        now += dt;
        r.app.tick(now, &live);
        tap(r, k);
    };
    press(&mut r, Key::Digit(2), 0); // A
    press(&mut r, Key::Digit(2), 2_000); // A (a new letter: more than a second)
    press(&mut r, Key::Digit(2), 200); // B (the same key again within a second)
    press(&mut r, Key::Star, 200); // space
    press(&mut r, Key::Hash, 200); // abc
    press(&mut r, Key::Hash, 200); // 123
    press(&mut r, Key::Digit(1), 200);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::ChEdit);
    let name = r.app.store().get(num).unwrap().name;
    assert_eq!(&name[..5], b"AB 1\0", "the name typed and saved");
    tap(&mut r, Key::Exit);
    // save the VFO (slot A) as a channel
    r.app.key(Ev::Long(Key::Exit));
    r.app.tick(20_000, &live);
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit); // back to A
    let a = r.app.active();
    assert!(r.app.slot(a).chan.is_none(), "A on its VFO");
    let n0 = r.app.store().count();
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::Save);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.store().count(), n0 + 1, "saved");
    let new = r.app.store().get(r.app.slot(a).f as u16).is_none();
    let _ = new;
    assert!(r.app.slot(a).chan.is_none(), "the slot stays on its VFO (Ferrite's VFO-9)");
}


/// v0.45, LINK-24: REBOOT refused while transmitting (Busy), as Ferrite's; answered once PTT is let go.
#[test]
fn reboot_is_refused_while_transmitting() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    r.app.set_value(Item::Region, 3);
    r.app.key(Ev::Down(Key::Ptt));
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::REBOOT, &[]).status, Status::Busy as u8, "keyed: busy");
    assert!(!rt880_app::link::reboot_asked());
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(c.one(&mut r, msg::REBOOT, &[]).status, Status::Ok as u8);
    let _ = rt880_app::link::reboot_asked();
}

// ---- The audit of 2026-12-21: each test failed on v0.45 ----

fn tap(r: &mut Rt880, k: Key) {
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Short(k));
    r.app.key(Ev::Up(k));
}

fn typed(r: &mut Rt880, digits: &str) {
    for c in digits.chars() {
        tap(r, Key::Digit(c as u8 - b'0'));
    }
}

fn cmds(r: &mut Rt880) -> Vec<rt880_app::Cmd> {
    std::iter::from_fn(|| r.app.pop_cmd()).collect()
}

/// Channel `num` as its owner has it who lets it transmit (the starter channels are receive only).
fn may_send(r: &mut Rt880, num: u16) {
    let mut c = r.app.store().get(num).unwrap();
    c.flags &= !ferrite_app_c::chan::FLAG_RX_ONLY;
    r.app.store_mut().put(c).unwrap();
}

/// What a new radio starts with can't send by accident: every starter channel is receive only, every slot on Low, and no
/// region is set.
#[test]
fn a_new_radio_sends_nothing_by_accident() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let nums: Vec<u16> = r.app.store().nums().collect();
    assert_eq!(nums.len(), total_chans() as usize);
    for n in nums {
        assert_ne!(r.app.store().get(n).unwrap().flags & ferrite_app_c::chan::FLAG_RX_ONLY, 0, "channel {n}");
    }
    for s in 0..3 {
        assert_eq!(r.app.slot(s).power, 0, "slot {s} on Low");
    }
    // in every slot that has a transmitter, Extend TX or not
    for extend in [0, 1] {
        r.app.set_value(rt880_app::model::Item::ExtendTx, extend);
        assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Region isn't set"));
        r.app.key(Ev::Down(Key::Ptt));
        r.app.key(Ev::Up(Key::Ptt));
        assert!(!cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)));
    }
}

/// A radio with another bootloader than the one this was tried beside: receive only, whatever is set.
#[test]
fn an_untried_radio_is_receive_only() {
    let mut r = ready_to_talk();
    assert!(rt880_app::tx_refusal(&r.app).is_none());
    let mut live = Live::new();
    live.known = false;
    r.app.tick(2_100, &live);
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Receive only"));
    r.app.key(Ev::Down(Key::Ptt));
    assert!(!cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)));
}

/// A radio that may transmit: the region the UK, two seconds in.
fn ready_to_talk() -> Rt880 {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    r.app.set_value(Item::Region, 3);
    r
}

/// SCAN-19, TX-1: PTT during a scan is checked on the frequency it would key. Between hits the slot goes back to
/// where the scan started: 449.000, outside the UK's 70 cm band, stays refused whatever step the scan was on.
#[test]
fn ptt_in_a_scan_is_checked_where_it_keys() {
    use rt880_app::Cmd;
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 44_900_000);
    r.app.key(Ev::Down(Key::Ptt));
    assert!(!cmds(&mut r).contains(&Cmd::Tx(true)), "refused on its own");
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(5_000, &Live::new());
    // the scan's own piece of the band plan, stepped into the amateur band by hand: wherever it is, the same answer
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    let mut live = Live::new();
    for k in 0..40u32 {
        let s = r.app.slot(a);
        live.heard = Some((s.f, s.rx_tone, false));
        r.app.tick(6_000 + k * 120, &live);
        if r.app.slot(a).f != 44_900_000 {
            cmds(&mut r);
            r.app.key(Ev::Down(Key::Ptt));
            let sent = cmds(&mut r);
            assert_eq!(r.app.slot(a).f, 44_900_000, "back where the scan started");
            assert!(!sent.contains(&Cmd::Tx(true)), "nothing keyed: {sent:?}");
            assert_ne!(r.app.screen(), Screen::Tx);
            r.app.key(Ev::Up(Key::Ptt));
            return;
        }
    }
    panic!("the scan never moved");
}

/// The other way round: a scan started on a frequency that may transmit, PTT keys there.
#[test]
fn ptt_in_a_scan_keys_where_it_started() {
    use rt880_app::Cmd;
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 14_550_000);
    tap(&mut r, Key::Side2);
    let mut live = Live::new();
    for k in 0..5u32 {
        let s = r.app.slot(a);
        live.heard = Some((s.f, s.rx_tone, false));
        r.app.tick(3_000 + k * 120, &live);
    }
    assert_ne!(r.app.slot(a).f, 14_550_000, "scanning");
    cmds(&mut r);
    r.app.key(Ev::Down(Key::Ptt));
    assert!(cmds(&mut r).contains(&Cmd::Tx(true)), "keyed");
    assert_eq!((r.app.slot(a).f, r.app.screen()), (14_550_000, Screen::Tx));
}

/// SCAN-1.1 (Ferrite 0.9.18): EXIT on home opens a running scan's screen again and leaves the scan as it is; with none
/// running it is the next slot.
#[test]
fn exit_on_home_goes_back_to_a_running_scan() {
    use rt880_app::Cmd;
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 14_550_000);
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.scanning()), (Screen::Home, true), "EXIT there leaves it running");
    r.app.tick(20_000, &Live::new());
    cmds(&mut r);
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.scanning(), r.app.active()), (Screen::Scan, true, a), "its screen, on the same slot");
    assert!(!cmds(&mut r).iter().any(|c| matches!(c, Cmd::Scan(_))), "not stopped, not started again");
    tap(&mut r, Key::Side2);
    assert!(!r.app.scanning());
    r.app.tick(40_000, &Live::new());
    r.app.tick(42_000, &Live::new());
    tap(&mut r, Key::Exit);
    assert_ne!(r.app.active(), a, "none running: the next slot");
}

/// DTMF-11, KEY-9: # held while keyed is a DTMF symbol for as long as it is held, not the key lock.
#[test]
fn hash_held_while_keyed_stops_at_its_release() {
    use rt880_app::Cmd;
    let mut r = ready_to_talk();
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    cmds(&mut r);
    r.app.key(Ev::Down(Key::Hash));
    r.app.key(Ev::Long(Key::Hash));
    r.app.key(Ev::Up(Key::Hash));
    assert_eq!(cmds(&mut r), [Cmd::Keyed(b'#'), Cmd::Keyed(0)], "the tone on, then off");
    r.app.key(Ev::Up(Key::Ptt));
    cmds(&mut r);
    // the keys aren't locked: MENU still opens
    r.app.tick(5_000, &Live::new());
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Quick);
    // and on home # held still locks them
    r.app.key(Ev::Long(Key::Exit));
    r.app.key(Ev::Long(Key::Hash));
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Home, "locked");
}

/// VFO-11: a frequency typed on a channel leaves the channel's shift and tones behind: PTT transmits on what was
/// typed. V/M goes back to the channel, everything of it.
#[test]
fn a_typed_frequency_leaves_the_channels_shift_and_tones() {
    let mut r = ready_to_talk();
    tap(&mut r, Key::Exit); // B, on a repeater channel
    let b = r.app.active();
    let on = r.app.slot(b);
    assert!(on.chan.is_some() && on.offset == -60_000 && on.tone != 0, "a repeater channel: {on:?}");
    typed(&mut r, "145500");
    tap(&mut r, Key::Menu);
    let s = r.app.slot(b);
    assert_eq!((s.f, s.chan, s.offset, s.tone, s.rx_tone), (14_550_000, None, 0, 0, 0));
    assert_eq!(s.tx_f(), 14_550_000, "it transmits on what was typed");
    // a VFO's own shift stays, as on any radio
    r.app.set_value(rt880_app::model::Item::Offset, 1);
    r.app.tick(10_000, &Live::new());
    typed(&mut r, "145600");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.slot(b).f, r.app.slot(b).offset), (14_560_000, 60_000));
    r.app.key(Ev::Long(Key::Star)); // V/M
    assert_eq!(r.app.slot(b), on, "V/M: the channel again");
}

/// Ferrite's split (MENU 5's fourth choice): `offset` is the transmit frequency itself. The same frequency as
/// Ferrite's own tx_of, on the slot, over the cable and after a restart.
#[test]
fn a_split_channel_transmits_on_its_own_frequency() {
    let mut r = ready_to_talk();
    let mut c = r.app.store().get(0).unwrap();
    c.rx = 14_560_000;
    (c.cfg.offset, c.cfg.split) = (43_350_000, true);
    let want = c.cfg.tx_of(c.rx);
    assert_eq!(want, 43_350_000);
    r.app.store_mut().put(c).unwrap();
    let a = r.app.active();
    let mut con = Console::open(&mut r);
    let tune = [a as u8, ferrite_core_c::link::tune::CHANNEL, 0, 0];
    let ans = con.one(&mut r, msg::TUNE, &tune);
    assert_eq!(ans.status, Status::Ok as u8);
    let s = r.app.slot(a);
    assert_eq!((s.f, s.tx_f()), (14_560_000, want), "{s:?}");
    assert_eq!(s.shift_text().as_bytes(), b"TX 433.500");
    // SLOT's answer: the split's frequency and its flag (LINK-33)
    let p = &ans.rest;
    let off = i32::from_le_bytes(p[14..18].try_into().unwrap());
    assert_eq!((off, p[18] & ferrite_core_c::link::slot::SPLIT), (43_350_000, ferrite_core_c::link::slot::SPLIT));
    // V/M: a copy on the VFO, stored with the slots and back after a restart
    r.app.key(Ev::Long(Key::Star));
    assert_eq!((r.app.slot(a).chan, r.app.slot(a).tx_f()), (None, want));
    r.app.save_now();
    r.restart();
    assert_eq!((r.app.slot(a).chan, r.app.slot(a).tx_f()), (None, want));
    // MENU 5's shifts are plain again
    r.app.set_value(rt880_app::model::Item::Offset, 1);
    assert_eq!((r.app.slot(a).split, r.app.slot(a).tx_f()), (false, 14_560_000 + 60_000));
}

/// While keyed nothing is written to the SPI flash and no slot moves: PTT's release waits for neither. Console gets
/// Ferrite's Busy and can try again; the slots are saved once PTT is up.
#[test]
fn nothing_is_written_while_keyed() {
    let mut r = ready_to_talk();
    let mut con = Console::open(&mut r);
    let a = r.app.active();
    r.app.tick(20_000, &Live::new());
    r.app.set_freq(a, 14_520_000); // to be saved once it has settled
    r.app.tick(20_100, &Live::new());
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    let ops = r.spi.ops();
    let ch = |n: u16| {
        let mut p = vec![what::CHANNEL];
        p.extend(n.to_le_bytes());
        p
    };
    let mut del_many = ch(3);
    del_many.push(0);
    let tune = vec![a as u8, ferrite_core_c::link::tune::CHANNEL, 0, 0];
    let write = vec![what::RADIO, 0, 0, 0, 0, 4, 0, 1, 0, 0, 0];
    for (ty, p) in [(msg::DELETE, ch(3)), (msg::WRITE_MANY, del_many), (msg::TUNE, tune), (msg::WRITE, write)] {
        assert_eq!(con.one(&mut r, ty, &p).status, Status::Busy as u8, "{ty:#04x} while keyed");
    }
    r.app.tick(20_100 + SLOTS_SAVE_MS + 1000, &Live { tx_state: 1, ..Live::new() });
    assert_eq!(r.spi.ops(), ops, "the flash untouched while keyed");
    assert!(r.app.store().get(3).is_some());
    // reading goes on
    assert_eq!(con.one(&mut r, msg::STATE, &[]).status, Status::Ok as u8);
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(con.one(&mut r, msg::DELETE, &ch(3)).status, Status::Busy as u8, "until the transmitter is off");
    r.app.tick(20_100 + SLOTS_SAVE_MS + 1010, &Live::new());
    r.app.tick(20_100 + 2 * SLOTS_SAVE_MS + 1010, &Live::new());
    assert!(r.spi.ops() > ops, "the slots saved after");
    assert_eq!(con.one(&mut r, msg::DELETE, &ch(3)).status, Status::Ok as u8);
    assert!(r.app.store().get(3).is_none());
    r.restart();
    assert_eq!(r.app.slot(a).f, 14_520_000);
}

/// The settings record carries on through slots 3-17, where a first byte of 0 is data, not a deleted slot.
#[test]
fn a_slots_save_leaves_the_settings_whole() {
    let mut r = Rt880::new();
    let dump = |r: &Rt880| -> Vec<Vec<u8>> { r.spi.sector(META).chunks(64).skip(2).take(16).map(|s| s.to_vec()).collect() };
    let fresh = dump(&r);
    for f in [14_500_000, 14_510_000, 14_520_000] {
        let a = r.app.active();
        r.app.set_freq(a, f);
        r.app.save_now();
    }
    let after = dump(&r);
    for (k, (a, b)) in fresh.iter().zip(&after).enumerate() {
        assert_eq!(a, b, "settings slot {} changed by a slots save", k + 2);
    }
}

/// What firmware before v0.48 left of the settings: Ferrite's record blanked from its second slot on, which read
/// Extend TX as on. At the next start it is made good, once, with the choices that survived, and it says so.
#[test]
fn a_damaged_settings_record_is_repaired_with_extend_tx_off() {
    use rt880_app::model::Item;
    let spi = Spi::new();
    let mut app = App::new();
    spi.mount(&mut app);
    for (it, v) in [(Item::Region, 3), (Item::Tot, 2), (Item::Bright, 7)] {
        app.set_value(it, v);
    }
    app.save_now();
    app.unmount();
    {
        let mut m = spi.sector(META);
        m[3 * 64..10 * 64].fill(0xFF);
        // (the values' own slot as those had it: no version, and 2 is 2 min)
        (m[64 + 2 + Item::Tot as usize], m[64 + 63]) = (2, 0xFF);
    }
    let mut app = App::new();
    assert_eq!(spi.mount(&mut app), Mounted::Found);
    assert_eq!(app.get(Item::ExtendTx), 0, "a blanked byte isn't a yes");
    assert_eq!((app.get(Item::Region), app.get(Item::Tot), app.get(Item::Bright)), (3, 3, 7), "UK, 120 s, 7");
    let a = app.active();
    app.set_freq(a, 15_600_000);
    assert_eq!(rt880_app::tx_refusal(&app).map(|r| r.0), Some("Out of band"), "156 MHz in the UK");
    app.save_now();
    let good = spi.sector(META).clone();
    assert!(good[3 * 64..9 * 64].iter().filter(|&&b| b == 0xFF).count() < 20, "stored whole again");
    // chosen again, it stays
    app.set_value(Item::ExtendTx, 1);
    app.save_now();
    app.unmount();
    let mut app = App::new();
    spi.mount(&mut app);
    assert_eq!(app.get(Item::ExtendTx), 1);
}

/// A flash that misreads or won't write, wrapped round the good one: `misread` counts down to a wrong bit in a read of
/// the store's header, `stuck` is a range that takes no program, `fail` counts down to one erase or program that
/// doesn't take.
#[derive(Clone)]
struct Bad {
    spi: Spi,
    misreads: Rc<RefCell<u32>>,
    stuck: Rc<RefCell<std::ops::Range<u32>>>,
    fail: Rc<RefCell<Option<u32>>>,
}

impl Bad {
    fn new(spi: &Spi) -> Bad {
        Bad { spi: spi.clone(), misreads: Default::default(), stuck: Rc::new(RefCell::new(0..0)), fail: Default::default() }
    }

    fn mount(&self, app: &mut App) -> Mounted {
        app.mount(Box::leak(Box::new(self.clone())))
    }

    /// Whether this erase or program is the one that fails.
    fn trips(&self) -> bool {
        let mut f = self.fail.borrow_mut();
        let now = *f == Some(0);
        *f = f.and_then(|n| n.checked_sub(1));
        now
    }
}

impl Flash for Bad {
    fn read(&self, a: u32, b: &mut [u8]) {
        self.spi.read(a, b);
        let mut m = self.misreads.borrow_mut();
        if a == META && *m > 0 {
            *m -= 1;
            b[3] ^= 0x10;
        }
    }

    fn erase(&mut self, a: u32) -> Done {
        if self.trips() { Err(FAULT) } else { self.spi.erase(a) }
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        if self.trips() || self.stuck.borrow().contains(&a) { Err(FAULT) } else { self.spi.program(a, d) }
    }
}

/// The header misread at a start: read again, never taken for an empty flash. A flash that isn't blank and isn't this
/// store is left alone; a header lost with the channels there is put back.
#[test]
fn a_start_never_wipes_what_it_cannot_read() {
    let spi = Spi::new();
    let mut app = App::new();
    assert_eq!(spi.mount(&mut app), Mounted::Made);
    let mut c = app.store().get(4).unwrap();
    c.num = 500;
    app.store_mut().put(c).unwrap();
    for misreads in 1..=4 {
        let bad = Bad::new(&spi);
        *bad.misreads.borrow_mut() = misreads;
        let mut app = App::new();
        assert_eq!(bad.mount(&mut app), Mounted::Found, "{misreads} misreads");
        assert!(app.store().has(500) && app.store().count() == 27);
    }
    // read wrong every time: nothing blank there, so nothing made new
    let bad = Bad::new(&spi);
    *bad.misreads.borrow_mut() = u32::MAX;
    let erases = spi.erases();
    let mut app = App::new();
    let how = bad.mount(&mut app);
    assert!(matches!(how, Mounted::Rebuilt | Mounted::Failed), "{how:?}");
    assert!(bad.spi.sector(SCRATCH)[..4] != *b"R8FM", "a finished format leaves no mark");
    let mut app = App::new();
    assert_eq!(spi.mount(&mut app), Mounted::Found);
    assert!(app.store().has(500) && app.store().count() == 27, "every channel still there");
    assert!(spi.erases() - erases <= 2);
    // the header alone gone
    spi.sector(META)[..8].fill(0);
    let mut app = App::new();
    assert_eq!(spi.mount(&mut app), Mounted::Rebuilt);
    assert!(app.store().has(500) && app.store().count() == 27 && app.store().zones() > 0);
    assert_eq!(spi.mount(&mut App::new()), Mounted::Found);
    // someone else's data
    let other = Spi::new();
    other.sector(CHANS + 2 * SECTOR)[100..200].fill(0x42);
    let mut app = App::new();
    assert_eq!(other.mount(&mut app), Mounted::Foreign);
    assert!(!app.store().writable() && app.store().count() == 0);
    assert!(app.store_mut().put(c).is_err());
    app.save_now();
    assert_eq!(other.ops(), 0, "not a byte written");
}

/// A format cut short at any point is done again, whole.
#[test]
fn a_format_cut_short_is_done_again() {
    let probe = Spi::new();
    probe.mount(&mut App::new());
    let (total, want) = (probe.ops(), total_chans());
    for cut in 0..total {
        let spi = Spi::new();
        spi.cut_after(Some(cut));
        spi.mount(&mut App::new());
        spi.cut_after(None);
        let mut app = App::new();
        let how = spi.mount(&mut app);
        assert!(matches!(how, Mounted::Made | Mounted::Found), "cut after {cut}: {how:?}");
        assert_eq!((app.store().count(), app.store().writable()), (want, true), "cut after {cut}");
    }
}

/// Any one erase or program that doesn't take, and a scratch sector that takes none: every other channel stays, the
/// changed one is as it was or as written, and a change reported as made is made.
#[test]
fn a_write_that_does_not_take_loses_nothing() {
    let probe = Spi::new();
    let mut app = App::new();
    probe.mount(&mut app);
    let old = app.store().get(4).unwrap();
    let mut new = old;
    new.rx = 14_575_000;
    let ops0 = probe.ops();
    app.store_mut().put(new).unwrap();
    let total = probe.ops() - ops0;
    let whole = |app: &App, what: &str| {
        for n in (0..total_chans()).filter(|&n| n != 4) {
            assert!(app.store().get(n).is_some(), "{what}: channel {} lost", n + 1);
        }
    };
    let mut failed = 0;
    for n in 0..=total {
        let spi = Spi::new();
        let bad = Bad::new(&spi);
        let mut app = App::new();
        bad.mount(&mut app);
        *bad.fail.borrow_mut() = Some(n);
        let r = app.store_mut().put(new);
        failed += r.is_err() as u32;
        *bad.fail.borrow_mut() = None;
        let what = format!("write {n} of {total} failed ({r:?})");
        whole(&app, &what);
        let got = app.store().get(4);
        assert_eq!(got, Some(if r.is_ok() { new } else { got.filter(|g| *g == new).unwrap_or(old) }), "{what}");
        app.unmount();
        let mut app = App::new();
        bad.mount(&mut app);
        whole(&app, &what);
        app.store_mut().put(new).unwrap();
        assert_eq!(app.store().get(4), Some(new), "{what}: and it can be written again");
    }
    assert!(failed > 0);
    // the scratch sector worn out: no change, and nothing lost
    let spi = Spi::new();
    let bad = Bad::new(&spi);
    let mut app = App::new();
    bad.mount(&mut app);
    *bad.stuck.borrow_mut() = SCRATCH + 64..SCRATCH + SECTOR;
    assert!(app.store_mut().put(new).is_err());
    assert_eq!(app.store().get(4), Some(old));
    whole(&app, "scratch worn out");
    // the channels' own sector worn out: said, the copy waits in the scratch, and nothing else overwrites it
    *bad.stuck.borrow_mut() = CHANS + 640..CHANS + SECTOR;
    assert!(app.store_mut().put(new).is_err());
    let a = app.active();
    app.set_freq(a, 14_510_000);
    app.save_now();
    app.unmount();
    *bad.stuck.borrow_mut() = 0..0;
    let mut app = App::new();
    assert_eq!(bad.mount(&mut app), Mounted::Recovered);
    whole(&app, "after the sector came back");
    assert_eq!(app.store().get(4), Some(new));
}

/// Console's end tone, tail and DTMF timing used at once, not only after a restart.
#[test]
fn consoles_settings_apply_at_once() {
    let mut r = Rt880::new();
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    (s.end_tone, s.tail_mode, s.tail_phase, s.dtmf_ms, s.dtmf_delay) = (2, 3, 1, 150, 50);
    let mut rec = VecSink(Vec::new());
    s.save(&mut rec);
    let mut con = Console::open(&mut r);
    for (k, part) in rec.0.chunks(200).enumerate() {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend(((k * 200) as u16).to_le_bytes());
        p.extend((rec.0.len() as u16).to_le_bytes());
        p.extend(part);
        assert_eq!(con.one(&mut r, msg::WRITE, &p).status, Status::Ok as u8);
    }
    let x = r.app.tx_extras();
    assert_eq!((x.end_tone, x.tail_rx, x.tail_tx, x.tail_phase, x.dtmf_ms, x.dtmf_delay_ms), (2, true, true, 1, 150, 500));
}

/// A backup of a radio's store (tools/rt880_store.py), run through this code before the radio is: RT880_STORE names it.
#[test]
fn a_backup_of_a_radio_mounts_whole() {
    use rt880_app::model::Item;
    let Ok(path) = std::env::var("RT880_STORE") else { return };
    let d = std::fs::read(&path).unwrap();
    let spi = Spi::new();
    for (k, s) in d.chunks(SECTOR as usize).enumerate() {
        spi.sector(META + k as u32 * SECTOR).copy_from_slice(s);
    }
    let used = |b: &[u8]| (2..18).flat_map(|s| (1..64).map(move |i| s * 4096 + i * 64)).filter(|&a| b[a] == 0xFE).count();
    let mut app = App::new();
    let how = spi.mount(&mut app);
    println!("{how:?}: {} channels, {} zones; region {}, Extend TX {}", app.store().count(), app.store().zones(), app.get(Item::Region), app.get(Item::ExtendTx));
    println!("APRS mode {}, SSID {}, {} messages", app.get(Item::AprsMode), app.get(Item::Ssid), app.held_messages());
    println!("CW ID {}, audio filters {:#x}, {:?}", app.get(Item::CwId), app.tx_extras().tx_af, rt880_app::model::rx_af(&app.slot(0), false, app.tx_extras().rx_bass));
    assert!(matches!(how, Mounted::Found | Mounted::Recovered));
    assert_eq!(app.store().count() as usize, used(&d));
    let all: Vec<_> = (0..1000).map(|n| app.store().get(n)).collect();
    assert_eq!(all.iter().flatten().count(), used(&d), "each reads as a channel");
    app.save_now();
    app.unmount();
    // as this version leaves it, for an older one's own run of this test: can the radio go back to it?
    if let Ok(out) = std::env::var("RT880_STORE_OUT") {
        std::fs::write(out, (0..d.len() as u32 / SECTOR).flat_map(|k| spi.sector(META + k * SECTOR).to_vec()).collect::<Vec<u8>>()).unwrap();
    }
    let mut app = App::new();
    assert_eq!(spi.mount(&mut app), Mounted::Found);
    assert!((0..1000).map(|n| app.store().get(n)).eq(all), "the same after its first saves");
    for k in 2..18u32 {
        assert_eq!(*spi.sector(META + k * SECTOR), d[(k * SECTOR) as usize..][..4096], "channel sector {k} untouched");
    }
}

// ---- v0.49: lists, keys, entry, scans and the slots' log ----

fn hold(r: &mut Rt880, k: Key) {
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Long(k));
    r.app.key(Ev::Up(k));
}

struct NullPanel;

impl ferrite_ui_c::panel::Panel for NullPanel {
    fn window(&mut self, _: i32, _: i32, _: i32, _: i32) {}
    fn push(&mut self, _: u16, _: u32) {}
    fn push_buf(&mut self, _: &[u16]) {}
}

/// A large codeplug, 642 channels in 18 zones: row 301 of All tunes channel 301, and a list or a scan step reads
/// the rows it shows, not every channel before them.
#[test]
fn a_long_list_tunes_what_it_shows_and_reads_only_that() {
    let mut r = Rt880::new();
    let base = r.app.store().get(0).unwrap();
    for z in r.app.store().zones()..18 {
        r.app.store_mut().put_zone(z, b"Zone", rt880_app::store::ZONE_CFG).unwrap();
    }
    for k in 0..642u16 {
        r.app.store_mut().put(Channel { num: k, zone: k * 18 / 642, rx: 14_400_000 + k as u32 * 250, ..base }).unwrap();
    }
    let live = Live::new();
    r.app.tick(2_000, &live);
    r.app.render(&mut NullPanel);
    let cost = |r: &mut Rt880| {
        r.spi.0.borrow().read.set(0);
        r.app.render(&mut NullPanel);
        r.spi.0.borrow().read.get()
    };
    hold(&mut r, Key::Exit);
    for _ in 0..7 {
        r.app.key(Ev::Down(Key::Up)); // up from the first zone, past Recent and the five bands: All
        r.app.key(Ev::Up(Key::Up));
    }
    cost(&mut r);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Channels(0xFF));
    for _ in 0..300 {
        r.app.key(Ev::Down(Key::Down));
        r.app.key(Ev::Up(Key::Down));
    }
    let bytes = cost(&mut r);
    assert!(bytes < 1500, "a page of a list: {bytes} bytes of flash");
    let a = r.app.active();
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(a).chan, Some(300));
    // a zone scan's step reads one channel or so
    r.app.tick(9_000, &live);
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    cost(&mut r);
    let (mut t, mut seen) = (9_100, vec![]);
    r.spi.0.borrow().read.set(0);
    for _ in 0..20 {
        let s = r.app.slot(a);
        seen.push(s.chan.unwrap());
        r.app.tick(t, &Live { heard: Some((s.f, s.rx_tone, false)), ..Live::new() });
        cmds(&mut r);
        t += 150;
    }
    let bytes = r.spi.0.borrow().read.get() / 20;
    assert!(bytes < 200, "a scan step: {bytes} bytes of flash");
    assert!(seen.iter().all(|&n| n * 18 / 642 == 300 * 18 / 642), "all in its zone: {seen:?}");
}

/// The RAM's zones follow every change: the lists after puts, moves, deletes and a zone's end are the flash's own.
#[test]
fn the_zones_in_ram_are_the_flashs() {
    let mut r = Rt880::new();
    let base = r.app.store().get(0).unwrap();
    let mut x = 12345u32;
    for round in 0..400 {
        x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let (num, z) = ((x >> 8) as u16 % 90, (x >> 20) as u16 % 6);
        let st = r.app.store_mut();
        match x >> 28 {
            0..=3 => st.delete(num).unwrap(),
            4 if round % 40 == 0 => st.delete_zone(z.min(st.zones() - 1)).unwrap(),
            5 => st.put(Channel { num, zone: ferrite_app_c::chan::NO_ZONE, ..base }).unwrap(),
            _ => st.put(Channel { num, zone: z.min(st.zones() - 1), ..base }).unwrap(),
        }
    }
    let lists = |st: &rt880_app::store::Store| (0..=st.zones()).map(|z| (st.zone_len(z), st.zone_nums(z).collect::<Vec<_>>())).collect::<Vec<_>>();
    let now = lists(r.app.store());
    assert!(now.iter().all(|(n, l)| *n == l.len()), "{now:?}");
    r.restart();
    assert_eq!(now, lists(r.app.store()));
}

/// A frequency typed for a channel or the scope and given up doesn't leave the next one typed on home going there; one
/// out of range can be corrected.
#[test]
fn a_typed_frequency_goes_where_it_was_asked_for() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    tap(&mut r, Key::Exit); // B, on a channel
    let b = r.app.active();
    let num = r.app.slot(b).chan.unwrap();
    let rx = r.app.store().get(num).unwrap().rx;
    let to_frequency = |r: &mut Rt880| {
        tap(r, Key::Menu);
        tap(r, Key::Digit(8));
        assert_eq!(r.app.screen(), Screen::ChEdit);
        for _ in 0..2 {
            r.app.key(Ev::Down(Key::Down));
            r.app.key(Ev::Up(Key::Down));
        }
        tap(r, Key::Menu);
        assert_eq!(r.app.screen(), Screen::Entry);
    };
    to_frequency(&mut r);
    tap(&mut r, Key::Exit);
    hold(&mut r, Key::Exit);
    r.app.tick(10_000, &Live::new());
    typed(&mut r, "145500");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.store().get(num).unwrap().rx, rx, "the stored channel isn't home's to change");
    assert_eq!((r.app.slot(b).f, r.app.slot(b).chan), (14_550_000, None));
    // out of range, then right
    hold(&mut r, Key::Star); // V/M: back on the channel
    assert_eq!(r.app.slot(b).chan, Some(num));
    to_frequency(&mut r);
    typed(&mut r, "000");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Entry, "out of range: still there");
    for _ in 0..4 {
        tap(&mut r, Key::Exit);
    }
    typed(&mut r, "146");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.store().get(num).unwrap().rx), (Screen::ChEdit, 14_600_000));
}

/// 1000 MHz and up: \* after the fourth digit moves the point that came after the third.
#[test]
fn a_frequency_over_1000_mhz_can_be_typed() {
    let mut r = Rt880::new();
    let a = r.app.active();
    r.app.tick(2_000, &Live::new());
    typed(&mut r, "1296");
    tap(&mut r, Key::Star);
    typed(&mut r, "2");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(a).f, 129_620_000);
    typed(&mut r, "1185"); // the airband stays as it was
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(a).f, 11_850_000);
}

/// EXIT in an editor puts back what was there, in the list or not.
#[test]
fn exit_in_an_editor_changes_nothing() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let mut c = r.app.store().get(0).unwrap();
    (c.rx, c.cfg.offset, c.cfg.tx_tone, c.cfg.rx_tone, c.cfg.mode) = (14_555_000, -145_000, 0x8013, 0, 7);
    r.app.store_mut().put(c).unwrap();
    hold(&mut r, Key::Exit);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    let a = r.app.active();
    let was = format!("{:?}", (r.app.slot(a).f, r.app.slot(a).offset, r.app.slot(a).tone, r.app.slot(a).rx_tone, r.app.slot(a).mode, r.app.slot(a).split));
    for d in 1..=9 {
        for moved in [false, true] {
            tap(&mut r, Key::Menu);
            tap(&mut r, Key::Digit(d));
            if let Screen::Edit(_) = r.app.screen() {
                if moved {
                    r.app.key(Ev::Down(Key::Up));
                    r.app.key(Ev::Up(Key::Up));
                }
                tap(&mut r, Key::Exit);
            }
            hold(&mut r, Key::Exit);
            if r.app.screen() != Screen::Home {
                hold(&mut r, Key::Exit);
            }
            let s = r.app.slot(a);
            if s.chan == Some(0) {
                assert_eq!(format!("{:?}", (s.f, s.offset, s.tone, s.rx_tone, s.mode, s.split)), was, "MENU {d}, moved {moved}");
            }
            assert_eq!(r.app.screen(), Screen::Home);
        }
    }
}

/// A digit held as PTT is let go does nothing on home.
#[test]
fn a_key_belongs_to_the_screen_it_went_down_on() {
    let mut r = ready_to_talk();
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Down(Key::Digit(5)));
    r.app.key(Ev::Up(Key::Ptt));
    r.app.key(Ev::Short(Key::Digit(5)));
    r.app.key(Ev::Up(Key::Digit(5)));
    assert_eq!(r.app.screen(), Screen::Home);
    // and the next press is its own
    tap(&mut r, Key::Digit(5));
    assert_eq!(r.app.screen(), Screen::Entry);
}

/// WATCH-16: after a transmission the watch waits for 30 s of quiet on the slot; a reply there renews it, a key ends it.
#[test]
fn the_watch_waits_for_the_reply() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    r.app.set_value(Item::Watch, 2);
    let a = r.app.active();
    let on = r.app.watch_mask();
    assert_ne!(on, 0);
    let talk = |r: &mut Rt880, t: u32| {
        r.app.tick(t, &Live::new());
        r.app.key(Ev::Down(Key::Ptt));
        assert_eq!(r.app.screen(), Screen::Tx);
        r.app.key(Ev::Up(Key::Ptt));
    };
    talk(&mut r, 5_000);
    assert_eq!(r.app.watch_mask(), 0, "just let go");
    r.app.tick(34_000, &Live::new());
    assert_eq!(r.app.watch_mask(), 0);
    let mut reply = Live::new();
    reply.rx[a] = true;
    r.app.tick(34_500, &reply);
    r.app.tick(60_000, &Live::new());
    assert_eq!(r.app.watch_mask(), 0, "30 s from the reply");
    r.app.tick(65_000, &Live::new());
    assert_eq!(r.app.watch_mask(), on);
    talk(&mut r, 70_000);
    assert_eq!(r.app.watch_mask(), 0);
    tap(&mut r, Key::Side1);
    assert_eq!(r.app.watch_mask(), on, "a key ends it");
}

/// A scan writes nothing, whatever it stops on; a save meanwhile keeps where it started; what is set during it stays;
/// typing a frequency or choosing a channel ends it; MENU 8 shows the one running.
#[test]
fn a_scan_keeps_to_itself() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    let a = r.app.active();
    r.app.tick(2_000, &Live::new());
    r.app.set_freq(a, 14_500_000);
    r.app.tick(3_000, &Live::new());
    r.app.tick(3_000 + SLOTS_SAVE_MS, &Live::new());
    let ops = r.spi.ops();
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    let mut t = 10_000;
    while t < 70_000 {
        let s = r.app.slot(a);
        r.app.tick(t, &Live { heard: Some((s.f, s.rx_tone, true)), ..Live::new() });
        cmds(&mut r);
        t += 20;
    }
    assert_eq!(r.spi.ops(), ops, "a minute of stops, nothing written");
    let at = r.app.slot(a).f;
    assert_ne!(at, 14_500_000);
    r.app.save_now();
    let mut again = App::new();
    r.spi.mount(&mut again);
    assert_eq!(again.slot(a).f, 14_500_000, "stored as where the scan started");
    // MENU 8 while it runs
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!(r.app.screen(), Screen::Home);
    // the squelch set during it, then stopped between hits
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    r.app.key(Ev::Up(Key::Side1));
    let sq = r.app.get(Item::Squelch);
    tap(&mut r, Key::Star); // the hit skipped
    r.app.set_value(Item::ReturnTo, 0);
    tap(&mut r, Key::Side2);
    assert_eq!((r.app.slot(a).f, r.app.slot(a).sq), (14_500_000, sq));
    // typed while it runs
    tap(&mut r, Key::Side2);
    r.app.key(Ev::Long(Key::Exit));
    typed(&mut r, "145600");
    tap(&mut r, Key::Menu);
    for k in 0..20 {
        r.app.tick(t + 1000 * k, &Live::new());
    }
    assert_eq!(r.app.slot(a).f, 14_560_000, "and it stays there");
}

/// The slots' saves go round a log: hardly any erase, the first sector never rewritten, and power lost at any point of
/// one leaves the last save or the new one.
#[test]
fn the_slots_log_wears_little_and_loses_nothing() {
    let mut r = Rt880::new();
    let a = r.app.active();
    let (erases, meta) = (r.spi.erases(), r.spi.sector(META).clone());
    for k in 0..1000u32 {
        r.app.set_freq(a, 14_400_000 + k * 125);
        r.app.save_now();
        if k % 97 == 0 {
            r.restart();
            assert_eq!(r.app.slot(a).f, 14_400_000 + k * 125, "save {k}");
        }
    }
    assert!(r.spi.erases() - erases <= 1000 / 32 + 1, "{} erases", r.spi.erases() - erases);
    assert!(*r.spi.sector(META) == meta, "the settings' sector as it was");
    // nothing changed: nothing written
    let ops = r.spi.ops();
    r.app.save_now();
    assert_eq!(r.spi.ops(), ops);
    for n in 0..70 {
        for cut in 0..4 {
            let was = r.app.slot(a).f;
            r.app.set_freq(a, 43_000_000 + n * 2500 + cut * 1250);
            r.spi.cut_after(Some(cut));
            r.app.save_now();
            r.spi.cut_after(None);
            let want = r.app.slot(a).f;
            r.restart();
            assert!([was, want].contains(&r.app.slot(a).f), "save {n}, cut after {cut}: {} (was {was}, new {want})", r.app.slot(a).f);
        }
    }
    // the newest record gone bad: the one before it
    r.app.set_freq(a, 14_430_000);
    r.app.save_now();
    r.app.set_freq(a, 14_440_000);
    r.app.save_now();
    let (mut at, mut newest) = (0, 0);
    for s in [0x0F_2000u32, 0x0F_3000] {
        for (k, rec) in r.spi.sector(s).chunks(128).enumerate().filter(|(_, x)| x[0] == 0xFE) {
            let seq = u32::from_le_bytes(rec[4..8].try_into().unwrap());
            if seq > newest {
                (newest, at) = (seq, s + k as u32 * 128);
            }
        }
    }
    r.spi.sector(at & !0xFFF)[(at & 0xFFF) as usize + 12] &= 0x0F;
    r.restart();
    assert_eq!(r.app.slot(a).f, 14_430_000);
    // from a version that kept them in the meta sector, and with something else in the log's place
    let spi = Spi::new();
    spi.mount(&mut App::new());
    spi.sector(0x0F_2000)[500..600].fill(0x33);
    let other = spi.sector(0x0F_2000).clone();
    let mut app = App::new();
    spi.mount(&mut app);
    app.set_freq(a, 14_512_500);
    app.save_now();
    assert!(*spi.sector(0x0F_2000) == other, "not ours: left alone");
    let mut app = App::new();
    spi.mount(&mut app);
    assert_eq!(app.slot(a).f, 14_512_500);
    spi.sector(0x0F_2000).fill(0xFF);
    let mut app = App::new();
    spi.mount(&mut app);
    assert_eq!(app.slot(a).f, 14_512_500, "read from where the older version left it");
    app.set_freq(a, 14_525_000);
    app.save_now();
    let mut app = App::new();
    spi.mount(&mut app);
    assert_eq!(app.slot(a).f, 14_525_000);
}

// ---- v0.50: the screen, the keys and the menus ----

fn write_settings(r: &mut Rt880, con: &mut Console, s: &ferrite_app_c::settings::Settings) {
    let mut rec = VecSink(Vec::new());
    s.save(&mut rec);
    for (k, part) in rec.0.chunks(200).enumerate() {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend(((k * 200) as u16).to_le_bytes());
        p.extend((rec.0.len() as u16).to_le_bytes());
        p.extend(part);
        assert_eq!(con.one(r, msg::WRITE, &p).status, Status::Ok as u8);
    }
}

/// The settings record as Console reads it.
fn read_settings(r: &mut Rt880, con: &mut Console) -> ferrite_app_c::settings::Settings {
    let mut b = vec![];
    loop {
        let mut p = vec![what::SETTINGS, 0, 0];
        p.extend((b.len() as u16).to_le_bytes());
        p.push(200);
        let a = con.one(r, msg::READ, &p);
        assert_eq!(a.status, 0);
        b.extend_from_slice(&a.rest[2..]);
        if b.len() >= u16::from_le_bytes([a.rest[0], a.rest[1]]) as usize {
            break;
        }
    }
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    s.load(&mut Rd(&b, 0));
    s
}

/// The screen goes dark after its time; the key that wakes it does nothing else, PTT acts at once, and so does a
/// signal (with Keys and RX) and a key from Console.
#[test]
fn the_screen_goes_dark_and_a_key_only_wakes_it() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    let quiet = Live::new();
    let rx = Live { rx: [true, false, false], ..Live::new() };
    assert_eq!(r.app.value(Item::Light), 5, "a minute from the start, as Ferrite's");
    r.app.set_value(Item::Light, 1); // 5 s
    tap(&mut r, Key::Digit(1));
    hold(&mut r, Key::Exit);
    r.app.tick(6_900, &quiet);
    assert!(!r.app.dark());
    r.app.tick(7_100, &quiet);
    assert!(r.app.dark());
    assert_eq!(r.app.backlight_duty(), 0);
    // the waking key, whole: down, short, up
    let s = r.app.screen();
    cmds(&mut r);
    tap(&mut r, Key::Menu);
    assert!(!r.app.dark());
    assert_ne!(r.app.backlight_duty(), 0);
    assert_eq!(r.app.screen(), s, "it only woke the screen");
    assert!(cmds(&mut r).is_empty(), "not even a beep");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Quick, "the next one acts");
    hold(&mut r, Key::Exit);
    // held long: not Zones either
    r.app.tick(13_000, &quiet);
    assert!(r.app.dark());
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Home);
    // a signal, and as long as it lasts
    r.app.tick(19_000, &quiet);
    assert!(r.app.dark());
    r.app.tick(19_100, &rx);
    assert!(!r.app.dark());
    r.app.tick(40_000, &rx);
    assert!(!r.app.dark());
    r.app.tick(45_100, &quiet);
    assert!(r.app.dark());
    r.app.set_value(Item::Wake, 0); // keys alone
    r.app.tick(45_200, &rx);
    assert!(r.app.dark());
    // PTT at once, lit while keyed however long
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx, "PTT transmits from the dark");
    r.app.tick(60_000, &Live { tx_state: 1, ..Live::new() });
    assert!(!r.app.dark());
    r.app.key(Ev::Up(Key::Ptt));
    // Always on
    r.app.set_value(Item::Light, 0);
    r.app.tick(4_000_000, &quiet);
    assert!(!r.app.dark());
}

/// KEY-20 and MENU-28: the keys lock and an idle menu goes home after their times; never while keyed, and not a screen
/// with something typed.
#[test]
fn the_keys_lock_and_menus_go_home_when_left() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    let quiet = Live::new();
    r.app.set_value(Item::Light, 0);
    r.app.set_value(Item::AutoLock, 1); // 30 s
    r.app.set_value(Item::MenuTime, 1); // 10 s
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Quick);
    r.app.tick(11_900, &quiet);
    assert_eq!(r.app.screen(), Screen::Quick);
    r.app.tick(12_100, &quiet);
    assert_eq!(r.app.screen(), Screen::Home);
    assert!(!r.app.locked());
    r.app.key(Ev::Down(Key::Ptt));
    r.app.tick(45_000, &Live { tx_state: 1, ..Live::new() });
    assert!(!r.app.locked(), "not while keyed");
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(45_010, &quiet); // (the transmitter off: until then the keys do nothing)
    typed(&mut r, "145");
    r.app.tick(70_000, &quiet);
    assert_eq!(r.app.screen(), Screen::Entry, "what is typed stays");
    r.app.tick(76_000, &quiet);
    assert!(r.app.locked());
    // off: never
    r.app.set_value(Item::AutoLock, 0);
    hold(&mut r, Key::Hash);
    assert!(!r.app.locked(), "hold # unlocks");
    r.app.tick(900_000, &quiet);
    assert!(!r.app.locked());
}

/// LINK-65: no time until Console sets it, then it runs, in the zone the settings name; anything outside 2020-2099 is
/// refused.
#[test]
fn the_clock_is_what_console_sets() {
    let mut r = Rt880::new();
    let quiet = Live { minutes: 0xFFFF, ..Live::new() };
    r.app.tick(5_000, &quiet);
    let mut con = Console::open(&mut r);
    assert_eq!(r.app.clock(), None);
    let a = con.one(&mut r, msg::CLOCK, &[]);
    assert_eq!((a.status, a.rest), (0, vec![0, 0, 0, 0, 0]));
    assert_eq!(con.one(&mut r, msg::CLOCK, &1_000u32.to_le_bytes()).status, Status::BadArg as u8);
    assert_eq!(con.one(&mut r, msg::CLOCK, &[1]).status, Status::BadArg as u8);
    let t = 1_797_811_200u32 + 20 * 3600 + 15 * 60; // 2026-12-21 20:15:00 UTC
    let a = con.one(&mut r, msg::CLOCK, &t.to_le_bytes());
    assert_eq!((a.status, &a.rest[..4], a.rest[4]), (0, &t.to_le_bytes()[..], 2));
    assert_eq!(r.app.clock(), Some(20 * 60 + 15));
    r.app.tick(5_000 + 61_000, &quiet);
    assert_eq!(r.app.clock(), Some(20 * 60 + 16));
    let a = con.one(&mut r, msg::CLOCK, &[]);
    assert_eq!(a.rest[..4], (t + 61).to_le_bytes());
    assert_eq!(readback(&mut con, &mut r).bar["clock"], "20:16");
}

/// CHAN-21: digits on a channel are a channel's number; an empty one says so; all of a frequency, or \* for its point,
/// is still a frequency; on a VFO it always is.
#[test]
fn digits_on_a_channel_are_a_channels_number() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    tap(&mut r, Key::Exit); // B, on a channel
    let b = r.app.active();
    assert!(r.app.slot(b).chan.is_some());
    typed(&mut r, "1");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(b).chan), (Screen::Home, Some(0)), "1 is the first");
    typed(&mut r, "3999");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(b).chan), (Screen::Entry, Some(0)), "empty: still there");
    for _ in 0..4 {
        tap(&mut r, Key::Exit);
    }
    typed(&mut r, "0");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Entry, "there is no channel 0");
    tap(&mut r, Key::Exit);
    typed(&mut r, "145");
    tap(&mut r, Key::Star);
    typed(&mut r, "5");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.slot(b).chan, r.app.slot(b).f), (None, 14_550_000), "145*5");
    typed(&mut r, "146");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(b).f, 14_600_000, "a VFO: a frequency");
}

/// The settings are at Ferrite's numbers (its Appendix A), typed straight through.
#[test]
fn the_settings_are_at_ferrites_numbers() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let go = |r: &mut Rt880, keys: &[u8]| {
        while r.app.screen() != Screen::Home {
            hold(r, Key::Exit);
        }
        tap(r, Key::Menu);
        for &d in keys {
            tap(r, Key::Digit(d));
        }
        r.app.screen()
    };
    for (keys, it) in [
        (&[0, 1, 1][..], Item::Watch),
        (&[0, 4, 3], Item::DtmfRx),
        (&[0, 4, 8], Item::MsgCard),
        (&[0, 6, 6], Item::Clock),
        (&[0, 7, 1, 1], Item::Theme),
        (&[0, 7, 2], Item::Layout),
        (&[0, 7, 4, 1], Item::Light),
        (&[0, 7, 4, 3], Item::TxLight),
        (&[0, 7, 4, 4], Item::Wake),
        (&[0, 7, 4, 6], Item::Dim),
        (&[0, 7, 5, 1], Item::Beep),
        (&[0, 7, 7, 1], Item::BattSave),
        (&[0, 7, 9], Item::MenuTime),
        (&[0, 8, 1], Item::Tot),
        (&[0, 8, 3, 1], Item::MicGain),
        (&[0, 8, 4], Item::EndTone),
        (&[0, 8, 5, 3], Item::DtmfMs),
        (&[0, 8, 5, 5], Item::DtmfDelay),
        (&[0, 8, 7], Item::BusyLock),
        (&[0, 8, 8, 2], Item::TailMode),
        (&[0, 8, 8, 3], Item::TailPhase),
        (&[0, 8, 8, 4], Item::ExtendTx),
        (&[0, 8, 8, 6], Item::TxHpf),
        (&[0, 9, 1, 1], Item::AutoLock),
        (&[0, 9, 4], Item::Region),
    ] {
        assert_eq!(go(&mut r, keys), Screen::Edit(it), "{keys:?}");
    }
    for (keys, s) in [
        (&[0, 0][..], Screen::Status),
        (&[0, 3, 5], Screen::ToneSearch),
        (&[0, 8, 5, 1], Screen::Dtmf),
        (&[0, 8, 5, 2], Screen::DtmfMems),
        (&[0, 9, 1, 3], Screen::Help),
        (&[0, 9, 6], Screen::Status),
        (&[0, 9, 8], Screen::About),
        // a missing feature keeps its number, and opens nothing
        (&[0, 3, 7], Screen::Group(3)),
        (&[0, 8, 2], Screen::Group(8)),
        (&[0, 8, 9], Screen::Group(8)),
        (&[0, 8, 0], Screen::Group(8)),
    ] {
        assert_eq!(go(&mut r, keys), s, "{keys:?}");
    }
    assert_eq!(go(&mut r, &[0, 8, 6, 1]), Screen::Text);
}

/// UI-RULES 2, 11 and 13: every menu row has Ferrite's number and Ferrite's name, read from its own lists (groups.rs in
/// the clone beside this one); a third-level list this radio hasn't is a greyed row, and it has none that Ferrite hasn't.
#[test]
fn the_menus_are_ferrites() {
    use rt880_app::menu_rows;
    let src = include_str!("../../../ferrite/crates/ferrite-app/src/screens/groups.rs");
    // a list's rows: each line's string "name|value|", its name (not the RM-08's own, which come by a macro)
    let names = |from: usize| -> Vec<&str> {
        let body = &src[from..];
        let body = &body[..body.find("\n);").unwrap_or(body.len()).min(body.find("\n    ))").unwrap_or(body.len()))];
        body.lines().skip(1).filter_map(|l| l.trim().strip_prefix('"')?.split_once('|')).map(|x| x.0).collect()
    };
    let ours = |g: u8| menu_rows(g).map(|r| r.0).collect::<Vec<_>>();
    let quick: Vec<_> = ferrite_app_c::slot::QUICK.iter().map(|i| i.name()).collect();
    assert_eq!(ours(0), quick);
    let mut known = vec![0];
    for g in 1..=9u8 {
        let theirs = names(src.find(&format!("const G{g}: Items = items!(")).expect("Ferrite's group"));
        assert!(theirs.len() >= 6, "{g}: read {theirs:?}");
        assert_eq!(ours(g), theirs, "MENU 0 {g}");
        known.push(g);
        for s in 1..=9u8 {
            let Some(at) = src.find(&format!("(({g}, {s}), items!(")) else { continue };
            let sub = g * 10 + s;
            if ours(sub).is_empty() {
                assert!(g == 5 || menu_rows(g).nth(s as usize - 1).unwrap().1, "MENU 0 {g} {s} is a list there");
            } else {
                assert_eq!(ours(sub), names(at), "MENU 0 {g} {s}");
            }
            known.push(sub);
        }
    }
    assert!((0..=99).all(|g| known.contains(&g) || ours(g).is_empty()), "a list Ferrite hasn't");
}

/// BCR-28: Quick on a broadcast's slot is the broadcast's own four settings, then Saved stations and 0 More.
#[test]
fn quick_on_a_broadcast_is_ferrites() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let (mut r, _) = on_broadcast();
    let mut c = Console::open(&mut r);
    tap(&mut r, Key::Menu);
    let ui = readback(&mut c, &mut r);
    let rows: Vec<_> = ui.rows.iter().map(|x| (x.num, x.name.as_str(), x.grey)).collect();
    assert_eq!(rows, [(Some(1), "Step", false), (Some(2), "AGC", false), (Some(3), "Radio monitor", false), (Some(4), "Sleep timer", false), (Some(5), "Saved stations", false), (Some(0), "More", false)]);
    assert_eq!(ui.rows.iter().map(|x| x.value.as_str()).collect::<Vec<_>>()[4..], [">", ">"]);
    for (d, s) in [(1, Screen::Edit(Item::FmStep)), (2, Screen::Edit(Item::FmAgc)), (3, Screen::Edit(Item::FmMonitor)), (4, Screen::Edit(Item::FmSleep)), (6, Screen::Quick), (9, Screen::Quick), (0, Screen::More)] {
        r.app.key(Ev::Long(Key::Exit));
        tap(&mut r, Key::Menu);
        tap(&mut r, Key::Digit(d));
        assert_eq!(r.app.screen(), s, "MENU {d}");
    }
    // the next slot's own again
    r.app.key(Ev::Long(Key::Exit));
    r.app.tick(r.app.last_input() + 3_000, &quiet());
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Menu);
    assert_eq!(readback(&mut c, &mut r).rows.len(), 10);
}

/// Stepping through a channel's values is one save, not one a step; what Console reads meanwhile is what the screen
/// shows, a cut in between loses only what wasn't settled, and the other slots on that channel follow.
#[test]
fn the_channel_editor_saves_once_it_settles() {
    let mut r = Rt880::new();
    let live = Live::new();
    r.app.tick(2_000, &live);
    tap(&mut r, Key::Exit); // B, on a channel
    let b = r.app.active();
    let num = r.app.slot(b).chan.unwrap();
    let was = r.app.store().get(num).unwrap();
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    for _ in 0..4 {
        r.app.key(Ev::Down(Key::Down)); // RX tone
        r.app.key(Ev::Up(Key::Down));
    }
    let ops = r.spi.ops();
    r.app.key(Ev::Down(Key::Side2));
    for k in 0..30 {
        r.app.tick(3_000 + k * 100, &live);
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
    }
    r.app.key(Ev::Up(Key::Side2));
    let tone = r.app.slot(b).rx_tone;
    assert_ne!(tone, was.cfg.rx_tone, "the slot follows each step");
    assert_eq!(r.spi.ops(), ops, "nothing written yet");
    r.app.tick(9_000, &live);
    assert_eq!(r.app.store().get(num).unwrap().cfg.rx_tone, tone);
    assert!(r.spi.ops() > ops);
    // left before it settled: saved as it goes
    let step = |r: &mut Rt880| {
        r.app.key(Ev::Down(Key::Side2));
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
        r.app.key(Ev::Up(Key::Side2));
    };
    step(&mut r);
    let tone = r.app.slot(b).rx_tone;
    // Console reads it whole
    let mut con = Console::open(&mut r);
    let (_, rec) = all_records(&mut con, &mut r, what::CHANNEL, 4000).into_iter().find(|(n, _)| *n == num).unwrap();
    assert_eq!(decode_channel(&rec).cfg.rx_tone, tone);
    step(&mut r);
    let tone = r.app.slot(b).rx_tone;
    tap(&mut r, Key::Exit);
    r.app.save_now();
    r.restart();
    assert_eq!(r.app.store().get(num).unwrap().cfg.rx_tone, tone);
    assert_eq!(r.app.slot(b).rx_tone, tone);
}

/// EDIT-4: a setting changed with MENU 1-9 on a channel goes into the channel; EXIT leaves both as they were.
#[test]
fn a_setting_kept_on_a_channel_is_the_channels() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    tap(&mut r, Key::Exit);
    let b = r.app.active();
    let num = r.app.slot(b).chan.unwrap();
    may_send(&mut r, num);
    let was = r.app.store().get(num).unwrap().cfg.power;
    let to_power = |r: &mut Rt880| {
        tap(r, Key::Menu);
        for d in 1..=9 {
            tap(r, Key::Digit(d));
            if r.app.screen() == Screen::Edit(rt880_app::model::Item::Power) {
                return;
            }
            hold(r, Key::Exit);
            while r.app.screen() != Screen::Home {
                hold(r, Key::Exit);
            }
            tap(r, Key::Menu);
        }
        panic!("no Power in the quick menu");
    };
    to_power(&mut r);
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.store().get(num).unwrap().cfg.power, r.app.slot(b).power), (was, was));
    hold(&mut r, Key::Exit);
    to_power(&mut r);
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    tap(&mut r, Key::Menu);
    let now = r.app.store().get(num).unwrap().cfg.power;
    assert_ne!(now, was);
    assert_eq!((r.app.slot(b).power, r.app.slot(b).chan), (now, Some(num)));
}

/// CHAN-14: a channel with a squelch of its own only borrows the slot: the next one, and the VFO, have the slot's.
#[test]
fn a_channels_squelch_stays_with_the_channel() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    tap(&mut r, Key::Exit);
    let b = r.app.active();
    let own = 3; // B's, not what its channel has
    for (num, sq) in [(0, 9), (1, 10)] {
        let mut c = r.app.store().get(num).unwrap();
        c.cfg.squelch = sq; // 10: the slot's
        r.app.store_mut().put(c).unwrap();
    }
    typed(&mut r, "1");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(b).sq, 9);
    r.app.save_now();
    r.restart();
    assert_eq!(r.app.slot(b).sq, 9);
    typed(&mut r, "2");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(b).sq, own);
    // SIDE1 + UP or DOWN: the slot's here, the channel's own on the other, kept
    let side = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(Key::Side1));
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Up(k));
        r.app.key(Ev::Up(Key::Side1));
    };
    r.app.tick(2_000, &Live::new());
    side(&mut r, Key::Up);
    typed(&mut r, "1");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(b).sq, 9);
    side(&mut r, Key::Down);
    side(&mut r, Key::Down);
    let ops = r.spi.ops();
    r.app.tick(4_000, &Live::new());
    assert!(r.spi.ops() > ops);
    r.app.save_now();
    r.restart();
    assert_eq!((r.app.slot(b).sq, r.app.store().get(0).unwrap().cfg.squelch), (7, 7));
    typed(&mut r, "2");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.slot(b).sq, r.app.store().get(1).unwrap().cfg.squelch), (own + 1, 10));
}

/// A channel written over the cable where the open save form means to save is not overwritten.
#[test]
fn saving_never_overwrites_a_channel() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let a = r.app.active();
    assert!(r.app.slot(a).chan.is_none());
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::Save);
    let base = r.app.store().get(0).unwrap();
    let free: Vec<u16> = (0..60).filter(|&n| r.app.store().get(n).is_none()).collect();
    for &num in &free {
        r.app.store_mut().put(Channel { num, rx: 14_412_500, ..base }).unwrap();
    }
    let n = r.app.store().count();
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.store().count(), n, "not saved: the number was taken");
    assert!(free.iter().all(|&k| r.app.store().get(k).unwrap().rx == 14_412_500));
    assert_eq!(r.app.screen(), Screen::Save, "still there, on a free number");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.store().count(), n + 1);
}

/// A key Console held down when its cable was pulled is let go: no monitor open for ever.
#[test]
fn a_key_held_by_console_ends_with_the_link() {
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let mut con = Console::open(&mut r);
    use ferrite_core_c::link::key::{DOWN, UP};
    let mut now = 2_000;
    let side1 = (0..22u8)
        .find(|&k| {
            r.app.set_value(rt880_app::model::Item::Light, 0);
            if con.one(&mut r, msg::KEY, &[k, DOWN]).status != Status::Ok as u8 {
                return false;
            }
            now += 600;
            r.app.tick(now, &Live::new());
            r.feed(&[]);
            let open = r.app.monitor() != 0;
            con.one(&mut r, msg::KEY, &[k, UP]);
            hold(&mut r, Key::Exit);
            while r.app.screen() != Screen::Home {
                hold(&mut r, Key::Exit);
            }
            open
        })
        .expect("SIDE1 held over the link opens the squelch while it is held");
    assert_eq!(r.app.monitor(), 0, "and closes it when let go");
    r.app.tick(50_000, &Live::new());
    con.one(&mut r, msg::KEY, &[side1, DOWN]);
    r.app.tick(51_000, &Live::new());
    r.feed(&[]);
    assert_ne!(r.app.monitor(), 0);
    r.app.tick(54_000, &Live::new());
    r.feed(&[]);
    assert_ne!(r.app.monitor(), 0, "still held");
    r.app.tick(55_100, &Live::new());
    r.feed(&[]);
    assert_eq!(r.app.monitor(), 0, "gone quiet: let go");
}

/// Console's Settings page sets what this radio used to keep for itself, shows it, and it survives a restart.
#[test]
fn consoles_settings_reach_the_radios_own() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    let mut con = Console::open(&mut r);
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    (s.brightness, s.key_beep, s.tx_timeout, s.scan_resume, s.busy_default) = (3, false, 5, 12, true);
    s.scan_prio = 4;
    (s.auto_lock, s.backlight, s.wake_on, s.menu_timeout) = (2, 3, 0, 5);
    write_settings(&mut r, &mut con, &s);
    let want = [(Item::Bright, 3), (Item::Beep, 0), (Item::Tot, 4), (Item::Resume, 11), (Item::Priority, 4), (Item::BusyLock, 1), (Item::AutoLock, 2), (Item::Light, 3), (Item::Wake, 0), (Item::MenuTime, 5)];
    for (it, v) in want {
        assert_eq!(r.app.value(it), v, "{it:?}");
    }
    r.app.save_now();
    r.restart();
    for (it, v) in want {
        assert_eq!(r.app.value(it), v, "{it:?} after a restart");
    }
    // set on the radio: in the record, which is what counts at a start
    r.app.set_value(Item::Priority, 1);
    r.app.save_now();
    r.restart();
    assert_eq!(r.app.value(Item::Priority), 1);
}

// ---- v0.51: Battery Save ----

/// The receive loop's part of naps.rs, as the radio has it: home, looks of 130 ms, and a signal on a slot from a time on.
fn listen(level: u8, others: usize, from: u32, ms: u32, signal: Option<(usize, u32)>) -> (u32, Vec<(u32, usize)>, Option<u32>) {
    use ferrite_core_c::rxsleep::Action;
    use rt880_app::naps::{Naps, Seen};
    let mut n = Naps::new();
    let (mut look, mut tuned_at, mut quiet, mut looked) = (0usize, 0u32, 0u32, 0usize);
    let (mut asleep, mut looks, mut heard) = (0u32, vec![], None);
    let (mut open, mut t) = (false, 0u32);
    while t < from + ms {
        let listened = t.wrapping_sub(tuned_at) >= 120;
        match n.step(t, Seen { level, changed: t == 0, open, busy: false, looking: look != 0, listened, others: others as u8 }) {
            Action::Wake => (tuned_at, quiet) = (t, t),
            Action::Sleep => assert!(look == 0 && !open, "asleep in the middle of something"),
            Action::None => {}
        }
        if n.asleep() {
            asleep += (t >= from) as u32;
        } else {
            // the squelch opens 100 ms after a retune or a wake, or once the signal comes
            open = signal.is_some_and(|(s, at)| s == look && t >= at && t.wrapping_sub(tuned_at) >= 100);
            if open {
                heard = heard.or(Some(t));
            } else if look == 0 && n.may_look(t.wrapping_sub(quiet), 300) {
                n.looked();
                if others > 0 {
                    looked = looked % others + 1;
                    (look, tuned_at) = (looked, t);
                    looks.push((t, looked));
                }
            } else if look != 0 && listened {
                (look, tuned_at, quiet) = (0, t, t);
            }
        }
        t += 1;
    }
    (asleep, looks, heard)
}

/// Fully on for 10 s, then asleep half the time, then the level's cycle; each wake hears home and looks at every
/// watched slot, and nothing sleeps with Battery Save off.
#[test]
fn battery_save_sleeps_and_misses_no_slot() {
    let min = 60_000;
    let (a, ..) = listen(0, 2, 0, 5 * min, None);
    assert_eq!(a, 0, "off");
    let (a, ..) = listen(1, 0, 0, 10_000, None);
    assert_eq!(a, 0, "the hold");
    let (a, ..) = listen(1, 0, min, min, None);
    assert!((29_000..=31_000).contains(&a), "half the time: {a}");
    let (a, ..) = listen(3, 0, 41 * min, min, None);
    assert!((48_000..=50_000).contains(&a), "level 3: {a}");
    for (level, longest) in [(1, 1000), (3, 1300)] {
        let (a, looks, _) = listen(level, 2, 41 * min, min, None);
        assert!(a > 30_000, "asleep with two watched: {a}");
        for s in 1..=2 {
            let at: Vec<u32> = looks.iter().filter(|l| l.1 == s && l.0 > 41 * min).map(|l| l.0).collect();
            let gap = at.windows(2).map(|w| w[1] - w[0]).max().unwrap();
            assert!(gap <= longest, "slot {s} looked at every {gap} ms at the most");
        }
    }
}

/// A signal on any slot, whenever it starts, is heard within a cycle and wakes the receiver for as long as it lasts.
#[test]
fn battery_save_hears_a_signal_within_a_cycle() {
    for (level, latest) in [(1, 1_100), (2, 1_300), (3, 1_400)] {
        for slot in 0..3 {
            for k in 0..40 {
                let at = 41 * 60_000 + k * 37;
                let (_, _, heard) = listen(level, 2, at, 3_000, Some((slot, at)));
                let late = heard.expect("heard") - at;
                assert!(late <= latest, "level {level}, slot {slot}: {late} ms late");
            }
        }
    }
}

/// v0.52: a scan's steps are drawn a few times a second, the frequency and the position alone, and only once the
/// receiver is listening there; a hit is drawn whole at once. (Each step drawn whole, twice, made a lit screen's scan
/// three times slower than a dark one's.)
#[test]
fn a_scan_does_not_wait_for_the_screen() {
    struct Count(u32);
    impl ferrite_ui_c::panel::Panel for Count {
        fn window(&mut self, _: i32, _: i32, _: i32, _: i32) {}
        fn push(&mut self, _: u16, n: u32) {
            self.0 += n;
        }
        fn push_buf(&mut self, b: &[u16]) {
            self.0 += b.len() as u32;
        }
    }
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    tap(&mut r, Key::Exit); // B, on a channel: its zone
    r.app.render(&mut Count(0));
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    r.app.render(&mut Count(0));
    let b = r.app.active();
    let (mut t, mut drawn, mut most, mut steps) = (3_000, 0, 0, 0);
    let mut step = |r: &mut Rt880, hit: bool| {
        // the pass that retunes and moves on, then those that listen
        let s = r.app.slot(b);
        let mut px = [0u32; 2];
        r.app.tick(t, &Live { heard: Some((s.f, s.rx_tone, hit)), ..Live::new() });
        let mut c = Count(0);
        r.app.render(&mut c);
        px[0] = c.0;
        for k in 1..7 {
            r.app.tick(t + k * 10, &Live::new());
            let mut c = Count(0);
            r.app.render(&mut c);
            px[1] += c.0;
        }
        t += 75;
        px
    };
    for _ in 0..40 {
        let [before, during] = step(&mut r, false);
        assert_eq!(before, 0, "nothing drawn before the retune");
        steps += 1;
        drawn += (during > 0) as u32;
        most = most.max(during);
    }
    assert!((8..=13).contains(&drawn), "{drawn} of {steps} steps drawn, 3 s");
    assert!(most < 20_000, "{most} pixels a drawing");
    let [hit, _] = step(&mut r, true);
    assert!(hit > most, "a hit: all of it at once");
}

/// v0.55: tone search on a slot the SI4732 plays (broadcast FM, AM below 30 MHz) says it can't: it had searched for
/// ever, on a receiver without sub-tone detectors.
#[test]
fn tone_search_is_refused_on_a_broadcast_slot() {
    use rt880_app::model::{bk_receives, si_receives};
    let mut r = Rt880::new();
    let live = Live::new();
    let mut t = 2_000;
    r.app.tick(t, &live);
    while r.app.slot(r.app.active()).mode != 6 {
        tap(&mut r, Key::Exit); // the next slot, to C: broadcast FM
        t += 5_000;
        assert!(t < 30_000, "a demo slot on broadcast FM");
        r.app.tick(t, &live);
    }
    for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(5)] {
        tap(&mut r, k);
    }
    assert_eq!(r.app.screen(), Screen::Group(3), "still on Tools");
    assert!(!r.app.tone_searching());
    assert!(si_receives(9_850_000, 6) && si_receives(90_900, 2) && !si_receives(12_660_000, 2) && !si_receives(14_550_000, 1));
    assert!(bk_receives(14_550_000, 1) && !bk_receives(9_850_000, 6) && !bk_receives(70_000_000, 1));
}

/// The texts a drawing puts on the panel.
struct Words(Vec<String>);

impl ferrite_ui_c::panel::Panel for Words {
    fn window(&mut self, _: i32, _: i32, _: i32, _: i32) {}
    fn push(&mut self, _: u16, _: u32) {}
    fn push_buf(&mut self, _: &[u16]) {}
    fn text_hint(&mut self, _: i32, _: i32, _: i32, _: i32, s: &[u8]) {
        self.0.push(String::from_utf8_lossy(s).into_owned());
    }
    fn offscreen(&self) -> bool {
        true
    }
    fn text_only(&self) -> bool {
        true
    }
}

fn drawn(r: &mut Rt880) -> Vec<String> {
    let mut w = Words(Vec::new());
    r.app.render(&mut w);
    w.0.retain(|s| !s.is_empty());
    w.0
}

/// A radio with slot C, broadcast FM on 98.500, active and home settled; and the time.
fn on_broadcast() -> (Rt880, u32) {
    let mut r = Rt880::new();
    for t in [2_000, 4_000] {
        r.app.tick(t, &quiet());
        tap(&mut r, Key::Exit);
    }
    r.app.tick(6_000, &quiet());
    assert_eq!((r.app.active(), r.app.slot(2).f, r.app.slot(2).mode), (2, 9_850_000, 6));
    (r, 6_000)
}

/// Slot C playing a station with this name and text.
fn station(ps: &str, rt: &str) -> Live {
    let mut l = Live { stereo: true, snr: 24, rssi: [-127, -127, -59], ..quiet() };
    l.ps[2][..ps.len()].copy_from_slice(ps.as_bytes());
    l.rt[..rt.len()].copy_from_slice(rt.as_bytes());
    l
}

/// BCR-26, BCR-30: the station name once all of it is in; the radio text once all of it is in, the last one kept until
/// the next is whole; what the chip couldn't correct left out.
#[test]
fn radiotext_is_shown_whole_or_not_at_all() {
    use rt880_app::fm::Station;
    let two = |s: &[u8]| (s[0] as u16) << 8 | s[1] as u16;
    let name = |st: &mut Station, k: usize, s: &[u8], errors: u8| st.group(&si4732::Group { blocks: [0xC201, k as u16, 0, two(s)], errors });
    let text = |st: &mut Station, ab: u16, k: usize, s: &[u8; 4], errors: u8| {
        st.group(&si4732::Group { blocks: [0xC201, 0x2000 | ab << 4 | k as u16, two(s), two(&s[2..])], errors })
    };
    let mut st = Station::NEW;
    for (k, s) in [b"TA", b"LK", b" F"].iter().enumerate() {
        name(&mut st, k, *s, 0);
        assert_eq!(st.ps, [0; 8], "no half a name");
    }
    name(&mut st, 3, b"M ", 0);
    assert_eq!(&st.ps, b"TALK FM ");
    text(&mut st, 0, 0, b"One ", 0);
    text(&mut st, 0, 2, b"xx\r ", 0b0000_1100); // block C not corrected
    assert_eq!(st.rt, [0; 64], "no half a text");
    text(&mut st, 0, 2, b"or\r ", 0);
    assert_eq!(st.rt, [0; 64]);
    text(&mut st, 0, 1, b"two\x01", 0);
    assert_eq!(&st.rt[..11], b"One two or\0", "a character that can't be shown is a space");
    // the station changes it: the old text until the new one is whole
    text(&mut st, 1, 1, b"ext\r", 0);
    assert_eq!(&st.rt[..11], b"One two or\0");
    assert_eq!(&st.ps, b"TALK FM ", "the name stays");
    text(&mut st, 1, 0, b"Nu t", 0);
    assert_eq!(&st.rt[..8], b"Nu text\0");
}

/// The card of the broadcast playing: the name with the frequency beside it and the radio text under them (BCR-26.2);
/// "No RDS" while nothing is in. A new text is drawn when it comes, the same one isn't drawn again.
#[test]
fn radiotext_is_on_the_card() {
    let (mut r, mut t) = on_broadcast();
    let mut show = |r: &mut Rt880, l: Live| {
        t += 100;
        r.app.tick(t, &l);
        drawn(r)
    };
    let has = |w: &[String], s: &str| w.iter().any(|x| x.trim_end() == s);
    assert!(has(&show(&mut r, quiet()), "No RDS"));
    let w = show(&mut r, station("TALK FM ", ""));
    assert!(has(&w, "TALK FM") && has(&w, "98.500") && !has(&w, "No RDS"), "{w:?}");
    let w = show(&mut r, station("TALK FM ", "Now playing: Harvest Moon by Neil Young, live at Massey Hall 71"));
    for s in ["TALK FM", "98.500", "Now playing: Harvest Moon by", "Neil Young, live at Massey", "Hall 71"] {
        assert!(has(&w, s), "{s}: {w:?}");
    }
    let w = show(&mut r, station("TALK FM ", "Now playing: Harvest Moon by Neil Young, live at Massey Hall 71"));
    assert!(!w.iter().any(|s| s.contains("Harvest")), "drawn once: {w:?}");
    let w = show(&mut r, station("TALK FM ", "News at ten"));
    assert!(has(&w, "News at ten"), "{w:?}");
    // a saved station: its channel's name large, the station's own as the text until there is one
    hold(&mut r, Key::Star);
    typed(&mut r, "26");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(2).chan, Some(25));
    let w = show(&mut r, station("TALK 98 ", ""));
    assert!(has(&w, "Talk") && has(&w, "TALK 98"), "{w:?}");
}

/// An SI4732 on FM, its seek by AN332: from where it is by the spacing, round the band, 60 ms a channel, to the first
/// station; or back where it began (then valid only if that is one). It keeps what it was told, and notes anything sent
/// during a seek but the two status commands.
#[derive(Default)]
struct Tuner {
    f: u16,
    stations: Vec<u16>,
    ms: u32,
    /// Where it lands and when, while it seeks; how the last ended isn't fetched yet.
    seek: Option<(u16, u32)>,
    done: bool,
    props: BTreeMap<u16, u16>,
    seeks: Vec<u8>,
    cancels: u32,
    waited_us: u32,
    /// FM_AGC_OVERRIDE's arguments; one to be refused.
    agc: Vec<[u8; 2]>,
    refuse: bool,
    wrong: Vec<Vec<u8>>,
    reply: Vec<u8>,
}

#[derive(Clone)]
struct Tuned(Rc<RefCell<Tuner>>);

impl uradio_bus::I2c for Tuned {
    fn write(&mut self, _: u8, d: &[u8]) -> Result<(), uradio_bus::Nack> {
        let mut c = self.0.borrow_mut();
        let c = &mut *c;
        if let Some((to, _)) = c.seek.filter(|s| c.ms >= s.1) {
            (c.f, c.seek, c.done) = (to, None, true);
        }
        if c.seek.is_some() && !matches!(d[0], 0x14 | 0x22) {
            c.wrong.push(d.to_vec());
        }
        c.reply = vec![0x80];
        match d[0] {
            0x12 => {
                c.props.insert((d[2] as u16) << 8 | d[3] as u16, (d[4] as u16) << 8 | d[5] as u16);
            }
            0x14 => c.reply = vec![0x80 | c.done as u8],
            0x21 => {
                c.seeks.push(d[1]);
                let (lo, hi, by) = (c.props[&0x1400], c.props[&0x1401], c.props[&0x1402]);
                let (mut f, mut n) = (c.f, 0);
                loop {
                    f = if d[1] & 8 != 0 { if f + by > hi { lo } else { f + by } } else if f < lo + by { hi } else { f - by };
                    n += 1;
                    if f == c.f || c.stations.contains(&f) || n > 1000 {
                        break;
                    }
                }
                c.seek = Some((f, c.ms + 60 * n));
            }
            0x22 => {
                if d[1] & 2 != 0 {
                    c.cancels += 1;
                    if c.seek.take().is_some() {
                        c.f = 9_999; // somewhere on the way
                    }
                }
                c.done = false;
                c.reply = vec![0x80, c.stations.contains(&c.f) as u8, (c.f >> 8) as u8, c.f as u8, 48, 24, 0, 0];
            }
            0x28 if std::mem::take(&mut c.refuse) => c.reply = vec![0xC0], // its error bit
            0x28 => c.agc.push([d[1], d[2]]),
            _ => {}
        }
        Ok(())
    }

    fn read(&mut self, _: u8, b: &mut [u8]) -> Result<(), uradio_bus::Nack> {
        let r = self.0.borrow().reply.clone();
        for (k, x) in b.iter_mut().enumerate() {
            *x = r.get(k).copied().unwrap_or(0);
        }
        Ok(())
    }
}

impl uradio_bus::Delay for Tuned {
    fn delay_us(&mut self, us: u32) {
        self.0.borrow_mut().waited_us += us;
    }
}

/// The radio side around the seek, as its main loop has it: a pass each 5 ms.
struct Fm {
    chip: si4732::Si4732<Tuned>,
    bus: Tuned,
    seek: rt880_app::fm::Seek,
    ms: u32,
}

impl Fm {
    fn new(f: u16, stations: &[u16]) -> Fm {
        let bus = Tuned(Rc::new(RefCell::new(Tuner { f, stations: stations.to_vec(), ..Tuner::default() })));
        let mut chip = si4732::Si4732::new(bus.clone(), si4732::ADDR);
        chip.power_up_start(si4732::Mode::Fm).unwrap();
        Fm { chip, bus, seek: rt880_app::fm::Seek::NEW, ms: 10_000 }
    }

    fn step(&mut self, ask: Option<rt880_app::fm::Ask>) -> rt880_app::fm::At {
        self.ms += 5;
        self.bus.0.borrow_mut().ms = self.ms;
        self.seek.step(&mut self.chip, self.ms, ask, &mut self.bus.clone()).unwrap()
    }

    /// Until the seek is over; how long it took.
    fn over(&mut self, ask: rt880_app::fm::Ask) -> u32 {
        let t = self.ms;
        while matches!(self.step(Some(ask)), rt880_app::fm::At::Begun | rt880_app::fm::At::Running) {}
        self.ms - t
    }
}

/// BCR-25 on the chip: Ferrite's band and spacing, the chip's own thresholds; asked now and then, never waited for, and
/// nothing else sent meanwhile; round the band's ends; nothing found, stopped, another one.
#[test]
fn the_seek_is_the_chips_own_and_nothing_waits_for_it() {
    use rt880_app::fm::{Ask, At};
    let ask = Ask { n: 1, up: true, lo: 8750, hi: 10800, spacing: 10 };
    let mut fm = Fm::new(9850, &[8910, 9350, 9850, 10090]);
    assert!(matches!(fm.step(None), At::Rest));
    assert!(fm.over(ask) >= 24 * 60, "24 channels on");
    assert_eq!(fm.seek.done, (1, 10090));
    assert_eq!(fm.bus.0.borrow().props, BTreeMap::from([(0x1400, 8750), (0x1401, 10800), (0x1402, 10), (0x4000, 0)]), "quiet, the band; the thresholds the chip's own");
    assert!(matches!(fm.step(Some(ask)), At::Rest), "one asked for is run once");
    fm.over(Ask { n: 2, ..ask });
    assert_eq!(fm.seek.done, (2, 8910), "round the top end");
    fm.over(Ask { n: 3, up: false, ..ask });
    assert_eq!(fm.seek.done, (3, 10090), "and the bottom");
    assert_eq!(fm.bus.0.borrow().seeks, [0x0C, 0x0C, 0x04], "SEEKUP and WRAP");
    // stopped on the way, and another asked for instead
    fm.step(Some(Ask { n: 4, ..ask }));
    fm.step(Some(Ask { n: 4, ..ask }));
    assert!(fm.seek.running());
    assert!(matches!(fm.step(None), At::Lost), "to be tuned again");
    assert!(!fm.seek.running());
    fm.step(Some(Ask { n: 5, ..ask }));
    assert!(matches!(fm.step(Some(Ask { n: 6, up: false, ..ask })), At::Lost));
    assert!(matches!(fm.step(Some(Ask { n: 6, up: false, ..ask })), At::Begun));
    assert_eq!(fm.bus.0.borrow().cancels, 2);
    assert_eq!(fm.seek.done, (3, 10090));
    assert!(fm.bus.0.borrow().wrong.is_empty(), "{:?}", fm.bus.0.borrow().wrong);
    assert_eq!(fm.bus.0.borrow().waited_us, 0);
    // no other station: a whole round, back where it began; no station at all
    let mut fm = Fm::new(9850, &[9850]);
    assert!((12_000..13_000).contains(&fm.over(ask)));
    assert_eq!(fm.seek.done, (1, 9850));
    let mut fm = Fm::new(9850, &[]);
    fm.over(ask);
    assert_eq!(fm.seek.done, (1, 0));
    // by 50 kHz a round is 25 s, and still runs to its end
    assert!((24_000..26_000).contains(&fm.over(Ask { n: 2, spacing: 5, ..ask })));
    assert_eq!((fm.seek.done, fm.bus.0.borrow().cancels), ((2, 0), 0));
}

/// BCR-25 on the RT-880's keys: SIDE2 seeks on a broadcast's VFO; ▲▼ its direction while it runs and shortly after it has
/// landed, then they tune by the FM step again; SIDE2 or EXIT stops it where it began.
#[test]
fn side2_seeks_the_next_station() {
    use rt880_app::fm::Ask;
    use rt880_app::model::Item;
    let (mut r, mut t) = on_broadcast();
    let mut tick = |r: &mut Rt880, ms: u32, l: &Live| {
        t += ms;
        r.app.tick(t, l);
        drawn(r)
    };
    let has = |w: &[String], s: &str| w.iter().any(|x| x == s);
    let landed = |n: u8, f: u16| Live { sought: (n, f), ..quiet() };
    assert!(has(&tick(&mut r, 100, &quiet()), "Seek"), "the hint bar says so");
    tap(&mut r, Key::Side2);
    let up = Ask { n: 1, up: true, lo: 8750, hi: 10800, spacing: 10 };
    assert_eq!(r.app.seeking(), Some(up));
    let w = tick(&mut r, 100, &landed(0, 9350));
    assert!(has(&w, "seeking") && has(&w, "Direction") && has(&w, "Stop"), "{w:?}");
    assert_eq!(r.app.slot(2).f, 9_850_000, "another seek's landing isn't this one's");
    // ▼ turns it round, from where it began; ▼ again changes nothing
    tap(&mut r, Key::Down);
    assert_eq!(r.app.seeking(), Some(Ask { n: 2, up: false, ..up }));
    tap(&mut r, Key::Down);
    assert_eq!(r.app.seeking().unwrap().n, 2);
    let w = tick(&mut r, 100, &landed(2, 9350));
    assert_eq!((r.app.slot(2).f, r.app.seeking()), (9_350_000, None));
    assert!(has(&w, "93.500") && !has(&w, "seeking"), "{w:?}");
    // just landed: ▲▼ seek on, a held one doesn't run through them all
    tick(&mut r, 4_000, &landed(2, 9350));
    r.app.key(Ev::Repeat(Key::Up));
    assert_eq!((r.app.slot(2).f, r.app.seeking()), (9_350_000, None));
    tap(&mut r, Key::Up);
    assert_eq!(r.app.seeking(), Some(Ask { n: 3, ..up }));
    // EXIT stops it, and isn't the slot key
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.seeking(), r.app.slot(2).f, r.app.active()), (None, 9_350_000, 2));
    // stopped, they tune: by the FM step
    tick(&mut r, 100, &quiet());
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(2).f, 9_360_000);
    r.app.set_value(Item::FmStep, 0);
    tap(&mut r, Key::Down);
    assert_eq!(r.app.slot(2).f, 9_355_000);
    // SIDE2 stops it too; nothing found: said, and the station stays
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.seeking(), Some(Ask { n: 4, spacing: 5, ..up }));
    tap(&mut r, Key::Side2);
    assert_eq!((r.app.seeking(), r.app.screen()), (None, Screen::Home));
    for (n, f) in [(5, 0), (6, 9355)] {
        tap(&mut r, Key::Side2);
        let w = tick(&mut r, 100, &landed(n, f));
        assert!(has(&w, "No station found"), "{w:?}");
        assert_eq!((r.app.slot(2).f, r.app.seeking()), (9_355_000, None));
    }
    // 5 s after a landing they tune again
    tap(&mut r, Key::Side2);
    tick(&mut r, 100, &landed(7, 10090));
    tick(&mut r, 5_000, &landed(7, 10090));
    tap(&mut r, Key::Up);
    assert_eq!((r.app.slot(2).f, r.app.seeking()), (10_095_000, None));
    // the radio side silent (the chip gone): given up
    tap(&mut r, Key::Side2);
    tick(&mut r, 29_000, &quiet());
    assert!(r.app.seeking().is_some());
    tick(&mut r, 1_000, &quiet());
    assert!(r.app.seeking().is_none());
    // SIDE2 with ▲▼ is still the big step, and the seek there ends
    tap(&mut r, Key::Side2);
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Down));
    assert_eq!(r.app.slot(2).f, 9_995_000);
    tick(&mut r, 100, &landed(9, 8910));
    assert_eq!((r.app.slot(2).f, r.app.seeking()), (9_995_000, None));
}

/// Where a seek can't run it says so, and where another job has SIDE2 it keeps it; the band is the region's; a watched
/// slot's call doesn't end it; another slot, the counter or a channel does.
#[test]
fn a_seek_is_the_broadcasts_vfos_alone() {
    let (mut r, t) = on_broadcast();
    r.app.set_value(rt880_app::model::Item::Region, 7); // Japan
    tap(&mut r, Key::Side2);
    let a = r.app.seeking().unwrap();
    assert_eq!((a.lo, a.hi), (6400, 10800), "98.5 is outside Japan's band: all the chip's");
    tap(&mut r, Key::Side2);
    r.app.set_freq(2, 8_000_000);
    tap(&mut r, Key::Side2);
    let a = r.app.seeking().unwrap();
    assert_eq!((a.lo, a.hi), (7600, 9500));
    r.app.tick(t + 100, &Live { rx: [true, false, false], ..quiet() });
    assert!(r.app.seeking().is_some(), "a watched slot's call");
    tap(&mut r, Key::VfoMem);
    assert!(r.app.slot(2).chan.is_some());
    assert_eq!(r.app.seeking(), None, "a channel");
    r.app.tick(t + 200, &quiet());
    // on a channel: not there
    r.app.set_mode(2, 6);
    assert!(r.app.slot(2).chan.is_some());
    typed(&mut r, "26");
    tap(&mut r, Key::Menu);
    r.app.tick(t + 300, &quiet());
    drawn(&mut r);
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.seeking(), None);
    r.app.tick(t + 400, &quiet());
    let w = drawn(&mut r);
    assert!(w.iter().any(|s| s == "Seek is for the VFO"), "{w:?}");
    // the VFO again; the counter takes the receiver
    tap(&mut r, Key::VfoMem);
    r.app.tick(t + 500, &quiet());
    tap(&mut r, Key::Side2);
    assert!(r.app.seeking().is_some());
    hold(&mut r, Key::Side2);
    assert_eq!((r.app.screen(), r.app.seeking()), (Screen::Counter, None));
    r.app.tick(t + 600, &quiet());
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.seeking()), (Screen::Home, None), "and it doesn't come back with home");
    // off: refused
    r.app.tick(t + 2_000, &quiet());
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Star);
    assert_eq!(r.app.off(), 4);
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.seeking(), None);
    tap(&mut r, Key::Star);
    // the next slot: SIDE2 scans there
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 0);
    tap(&mut r, Key::Side2);
    assert_eq!((r.app.screen(), r.app.seeking()), (Screen::Scan, None));
}

/// Console's ◀▶ seek on a broadcast's VFO, as on Ferrite, and are UP and DOWN elsewhere; the FM step is Console's setting;
/// MENU 0 2 is Ferrite's, FM broadcast the sixth.
#[test]
fn console_seeks_and_sets_the_fm_step() {
    use ferrite_console_core::keys::{payload, Action};
    use rt880_app::model::Item;
    let (mut r, t) = on_broadcast();
    let mut c = Console::open(&mut r);
    let press = |c: &mut Console, r: &mut Rt880, name: &str, how: Action| {
        assert_eq!(c.one(r, msg::KEY, &payload(name, how).expect("a key Console knows")).status, Status::Ok as u8, "{name}");
    };
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    (s.fm_step, s.fm_sleep) = (2, 0);
    write_settings(&mut r, &mut c, &s);
    assert_eq!(r.app.value(Item::FmStep), 2);
    press(&mut c, &mut r, "LEFT", Action::Short);
    let a = r.app.seeking().unwrap();
    assert_eq!((a.up, a.spacing), (false, 20));
    press(&mut c, &mut r, "RIGHT", Action::Short);
    assert!(r.app.seeking().unwrap().up);
    r.app.tick(t + 100, &Live { sought: (2, 10090), ..quiet() });
    assert_eq!(readback(&mut c, &mut r).cards[2]["freq"], "100.90000");
    r.app.tick(t + 9_000, &quiet());
    press(&mut c, &mut r, "UP", Action::Short);
    assert_eq!(r.app.slot(2).f, 10_110_000, "UP tunes, by 200 kHz");
    r.app.tick(t + 10_000, &quiet());
    tap(&mut r, Key::Exit);
    let f = r.app.slot(0).f;
    press(&mut c, &mut r, "RIGHT", Action::Short);
    assert_eq!((r.app.slot(0).f, r.app.seeking()), (f + 1250, None));
    // the menu
    for k in [Key::Menu, Key::Digit(0), Key::Digit(2)] {
        tap(&mut r, k);
    }
    let ui = readback(&mut c, &mut r);
    assert_eq!(ui.rows.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Browse", "Add repeater", "Zones", "Channel shows", "Local zone", "FM broadcast"]);
    tap(&mut r, Key::Digit(6));
    tap(&mut r, Key::Digit(1));
    assert_eq!(r.app.screen(), Screen::Edit(Item::FmStep));
    let was = everything(&mut c, &mut r).2;
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    let now = everything(&mut c, &mut r).2;
    assert_eq!(was.iter().zip(&now).filter(|(a, b)| a != b).collect::<Vec<_>>(), [(&2, &1)], "Console reads it back");
}

/// BCR-5: its time up, the broadcast's slot is muted and nothing else; \* plays it for the whole time again. The time counts
/// while it plays, from when it was set. The last minute is said, and a key in it starts the time again and does nothing
/// else.
#[test]
fn the_sleep_timer_mutes_the_broadcast() {
    use rt880_app::model::Item;
    const MIN: u32 = 60_000;
    let (mut r, t0) = on_broadcast();
    r.app.set_value(Item::Light, 0);
    let at = |r: &mut Rt880, ms: u32| {
        r.app.tick(ms, &quiet());
        drawn(r)
    };
    let has = |w: &[String], s: &str| w.iter().any(|x| x == s);
    // off: it plays all night
    at(&mut r, t0 + 600 * MIN);
    assert_eq!(r.app.muted(), 0);
    let t = t0 + 600 * MIN;
    r.app.set_value(Item::FmSleep, 1); // 15 min, from now
    at(&mut r, t);
    assert!(!has(&at(&mut r, t + 14 * MIN - 1), "Sleep in 1 min"));
    assert!(has(&at(&mut r, t + 14 * MIN), "Sleep in 1 min"));
    assert!(!has(&at(&mut r, t + 15 * MIN - 1), "Sleep in 1 min"), "said once, and still there");
    assert_eq!(r.app.muted(), 0);
    let w = at(&mut r, t + 15 * MIN);
    assert_eq!((r.app.muted(), r.app.off(), r.app.slot(2).f), (4, 0, 9_850_000));
    assert!(has(&w, "Sleep timer") && has(&w, "broadcast muted") && has(&w, "Muted"), "{w:?}");
    // \* later: the whole time again, not what was left of another round
    at(&mut r, t + 25 * MIN);
    assert_eq!(r.app.muted(), 4);
    tap(&mut r, Key::Star);
    assert_eq!(r.app.muted(), 0);
    let t = t + 25 * MIN;
    at(&mut r, t + 10);
    at(&mut r, t + 14 * MIN + 30_000);
    assert_eq!(r.app.muted(), 0);
    // a key in the last minute, the keys locked too
    let f = r.app.slot(2).f;
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(2).f, f, "it does nothing else");
    let w = at(&mut r, t + 14 * MIN + 30_100);
    assert!(has(&w, "starts again"), "{w:?}");
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(2).f, f + 10_000, "the next key is itself again");
    let t = t + 14 * MIN + 30_000;
    at(&mut r, t + 14 * MIN - 1);
    assert_eq!(r.app.muted(), 0);
    at(&mut r, t + 14 * MIN + 30_000);
    hold(&mut r, Key::Hash);
    assert!(!r.app.locked());
    at(&mut r, t + 15 * MIN + 100);
    assert_eq!(r.app.muted(), 0);
    // set to another time: that time from now; off: never
    let t = t + 20 * MIN;
    at(&mut r, t);
    r.app.set_value(Item::FmSleep, 2);
    at(&mut r, t + 10);
    at(&mut r, t + 29 * MIN - 100);
    assert_eq!(r.app.muted(), 0);
    let w = at(&mut r, t + 29 * MIN + 100);
    assert!(has(&w, "Sleep in 1 min"), "{w:?}");
    r.app.set_value(Item::FmSleep, 0);
    let w = at(&mut r, t + 29 * MIN + 200);
    assert!(has(&w, "Quick"), "not said any longer: {w:?}");
    tap(&mut r, Key::Exit);
    let w = at(&mut r, t + 29 * MIN + 300);
    assert!(!has(&w, "Sleep in 1 min"), "nor with the screen drawn again: {w:?}");
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    at(&mut r, t + 300 * MIN);
    assert_eq!(r.app.muted(), 0);
}

/// The timer is the broadcast's: nothing happens on another slot, nor while keyed, and back on the broadcast it starts
/// again. Its last minute lights a dark screen only if receiving may (0 7 7); a key in the dark starts it again too.
#[test]
fn the_sleep_timer_leaves_the_rest_alone() {
    use rt880_app::model::Item;
    const MIN: u32 = 60_000;
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 0);
    r.app.set_value(Item::Tot, 5);
    r.app.set_value(Item::FmSleep, 1);
    // never while keyed, even were the slot a broadcast (it can't be: receive only) whose time is up just then
    let put = |r: &mut Rt880, f: u32, mode: u8| {
        r.app.set_freq(0, f);
        r.app.set_mode(0, mode);
    };
    put(&mut r, 9_850_000, 6);
    r.app.tick(3_000, &quiet());
    let t = 3_000 + 13 * MIN + 30_000;
    r.app.tick(t, &quiet());
    put(&mut r, 14_550_000, 0);
    r.app.key(Ev::Down(Key::Ptt));
    put(&mut r, 9_850_000, 6);
    let keyed = Live { tx_state: 1, ..quiet() };
    for k in 1..24 {
        r.app.tick(t + k * 5_000, &keyed);
        assert_eq!((r.app.screen(), r.app.muted()), (Screen::Tx, 0));
        assert!(!drawn(&mut r).iter().any(|s| s == "Sleep in 1 min"));
    }
    put(&mut r, 14_550_000, 0);
    r.app.key(Ev::Up(Key::Ptt));
    let t = 40 * MIN;
    for k in 0..3 {
        r.app.tick(t + k * 2_000, &quiet());
        if k < 2 {
            tap(&mut r, Key::Exit);
        }
    }
    assert_eq!((r.app.active(), r.app.muted()), (2, 0));
    let t = t + 2_010;
    r.app.tick(t + 13 * MIN, &quiet());
    assert_eq!(r.app.muted(), 0, "from when it plays");
    // dark, and lit for the last minute
    r.app.set_value(Item::Light, 1); // 5 s
    r.app.tick(t + 13 * MIN + 100, &quiet());
    assert!(r.app.dark());
    r.app.tick(t + 14 * MIN, &quiet());
    assert!(!r.app.dark());
    r.app.tick(t + 14 * MIN + 10_000, &quiet());
    assert!(r.app.dark(), "for its own time");
    tap(&mut r, Key::Down);
    assert!(!r.app.dark());
    r.app.tick(t + 15 * MIN + 100, &quiet());
    assert_eq!((r.app.muted(), r.app.slot(2).f), (0, 9_850_000), "a key in the dark kept it on");
    r.app.set_value(Item::Wake, 0);
    let t = t + 14 * MIN + 10_000;
    r.app.tick(t + 14 * MIN + 100, &quiet());
    assert!(r.app.dark(), "Wake on Keys: not lit");
    r.app.tick(t + 15 * MIN + 100, &quiet());
    assert_eq!(r.app.muted(), 4);
}

/// Console's sleep timer setting is the radio's, both ways, at Ferrite's place in the menu.
#[test]
fn the_sleep_timer_is_consoles_setting() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    s.fm_sleep = 3;
    write_settings(&mut r, &mut c, &s);
    assert_eq!(r.app.value(Item::FmSleep), 3);
    r.app.tick(2_000, &quiet());
    for k in [Key::Menu, Key::Digit(0), Key::Digit(2), Key::Digit(6)] {
        tap(&mut r, k);
    }
    let ui = readback(&mut c, &mut r);
    let rows: Vec<_> = ui.rows.iter().map(|x| (x.name.as_str(), x.value.as_str())).collect();
    assert_eq!(rows, [("Step", "100 kHz"), ("AGC", "Auto"), ("Radio monitor", "On"), ("Sleep timer", "45 min")]);
    tap(&mut r, Key::Digit(4));
    assert_eq!(r.app.screen(), Screen::Edit(Item::FmSleep));
    let was = everything(&mut c, &mut r).2;
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Menu);
    let now = everything(&mut c, &mut r).2;
    assert_eq!(was.iter().zip(&now).filter(|(a, b)| a != b).collect::<Vec<_>>(), [(&3, &4)]);
    assert_eq!(rt880_app::model::FM_SLEEP_LIST.len(), ferrite_app_c::settings::SLEEP_TIMES.len());
}

/// Console's Live View gets Ferrite's `bcast` line for the slot that plays the broadcast, by its own parser; the state
/// record keeps the station name.
#[test]
fn console_gets_the_radiotext() {
    let (mut r, _) = on_broadcast();
    let mut c = Console::open(&mut r);
    let mut rds = |r: &mut Rt880, l: &Live| {
        r.app.tick(7_000, l);
        let ui = readback_what(&mut c, r, 3);
        assert_eq!((ui.bcast.len(), ui.cards.len()), (1, 3), "one broadcast plays");
        audio_alone(&ui);
        let st = c.one(r, msg::STATE, &[]);
        let st = ferrite_console_core::state::parse(&st.rest).expect("STATE");
        (ui.bcast["C"].clone(), st.slots[2].name.clone())
    };
    assert_eq!(rds(&mut r, &quiet()).0["rds"], "");
    assert_eq!(rds(&mut r, &station("TALK FM ", "")).0["rds"], "TALK FM", "the name until there is a text");
    let (b, name) = rds(&mut r, &station("TALK FM ", "News \"at\" ten"));
    assert_eq!((&b["rds"], &b["stereo"], &b["dbuv"], &b["snr"]), (&"News \"at\" ten".into(), &1.into(), &48.into(), &24.into()));
    assert_eq!(name.trim_end(), "TALK FM");
    // no broadcast plays with another slot active
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 0);
    assert!(readback(&mut c, &mut r).bcast.is_empty());
}

/// The live readings on the home screen, nothing received.
fn quiet() -> Live {
    Live { minutes: 0xFFFF, ..Live::new() }
}

/// A DTMF string heard on `slot` at `f` from `at`, a digit every 100 ms, as the radio side puts it together.
fn heard(digits: &str, slot: usize, f: u32, at: u32) -> rt880_app::events::Event {
    let mut d = rt880_app::events::Digits::new();
    for (k, c) in digits.bytes().enumerate() {
        let code = b"0123456789ABCD*#".iter().position(|&x| x == c).unwrap() as u8;
        d.digit(slot, code, f, at + k as u32 * 100);
    }
    let last = at + (digits.len() as u32 - 1) * 100;
    assert!(d.ended(last + 2_999).is_none(), "still going");
    let e = d.ended(last + 3_000).expect("ended");
    assert!(d.ended(last + 9_000).is_none(), "once");
    e
}

/// The whole event log as Console's Event Log page reads it: a STREAM of LOG_READ from the newest, its pages through
/// Console's own parser. (The next number, how many are held, the records.)
fn event_log(c: &mut Console, r: &mut Rt880) -> (u32, u16, Vec<ferrite_console_core::log::Record>) {
    use ferrite_console_core::log::{parse_page, read_payload};
    let mut p = vec![msg::LOG_READ];
    p.extend(read_payload(u32::MAX, 0));
    let (seq, answers) = c.all(r, msg::STREAM, &p);
    let (mut head, mut out) = (None, Vec::new());
    for (k, a) in answers.iter().enumerate() {
        let ty = if k + 1 < answers.len() { msg::STREAM_MORE } else { msg::STREAM };
        assert!(a.answers(ty, seq.wrapping_add(k as u8)), "frame {k} in turn");
        assert_eq!(a.status, 0);
        let page = parse_page(&a.rest).expect("Console reads it");
        head.get_or_insert((page.next, page.held));
        out.extend(page.records);
    }
    let (next, held) = head.expect("an answer");
    (next, held, out)
}

/// DEC-6, the event log's strings: a gap or another frequency ends one, the same digits again are another, and slots are
/// apart.
#[test]
fn dtmf_strings_for_the_log() {
    let mut d = rt880_app::events::Digits::new();
    let f = 43_350_000;
    d.digit(0, 5, f, 1_000);
    d.digit(1, 9, 14_550_000, 1_050);
    d.digit(0, 15, f, 3_999);
    let e = d.ended(4_050).expect("slot B's");
    assert_eq!((e.slot, e.freq, e.at, e.text.as_bytes()), (1, 14_550_000, 1_050, &b"9"[..]));
    // the carrier still there, the same digits once more: Ferrite's card string can't tell them apart
    d.digit(0, 5, f, 7_000);
    d.digit(0, 15, f, 7_100);
    let e = d.ended(7_100).expect("the first");
    assert_eq!((e.at, e.text.as_bytes()), (1_000, &b"5#"[..]));
    // a scan moved on
    d.digit(0, 1, f + 1_250, 7_200);
    let e = d.ended(7_200).expect("the second");
    assert_eq!((e.at, e.freq, e.text.as_bytes()), (7_000, f, &b"5#"[..]));
    let e = d.ended(10_200).expect("the third");
    assert_eq!((e.freq, e.text.as_bytes()), (f + 1_250, &b"1"[..]));
    // a long one keeps its first digits
    let long = "0123456789ABCD*#".repeat(3);
    assert_eq!(heard(&long, 2, f, 50_000).text.as_bytes(), &long.as_bytes()[..32]);
}

/// LINK-42: `LOG_READ` answers byte for byte as Ferrite's own radio does over the same events, empty, whole, from a
/// number on, a few at a time and asked wrongly.
#[test]
fn the_event_log_reads_as_ferrites() {
    use ferrite_app_c::data::{Event, Src};
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    let same = |c: &mut Console, r: &mut Rt880, f: &mut RadioSide, p: &[u8]| {
        let (ours, theirs) = both(c, r, f, msg::LOG_READ, p);
        assert_eq!(ours, theirs, "LOG_READ {p:?}");
    };
    let from = |b: u32, most: Option<u8>| b.to_le_bytes().into_iter().chain(most).collect::<Vec<u8>>();
    same(&mut c, &mut r, &mut f, &from(u32::MAX, Some(0)));
    let texts = ["1", "101#", "*79#", "0123456789ABCD*#0123456789ABCD*#", "555"];
    for k in 0..20u32 {
        let (t, slot, freq) = (texts[k as usize % 5], k as usize % 3, 14_400_000 + k * 1_250);
        r.app.log_event(heard(t, slot, freq, k * 10_000));
        r.app.tick(k * 10_000 + 9_000, &quiet());
        let e = Event { src: Src::Dtmf, ago_s: (300_000 - k * 10_000) / 1000, freq, slot: slot as u8, unread: false, id: 0, x: 0, y: 0, pos: None, name: ferrite_ui_c::text::Buf::new(), text: ferrite_ui_c::text::Buf::from(t.as_bytes()), part: 0 };
        f.store.events.borrow_mut().insert(0, e);
        f.store.logged.set(k + 1);
    }
    r.app.tick(300_000, &quiet());
    for p in [from(u32::MAX, Some(0)), from(u32::MAX, None), from(15, Some(0)), from(15, Some(3)), from(1, Some(0)), from(0, Some(0)), from(20, Some(1)), vec![], vec![1, 2, 3]] {
        same(&mut c, &mut r, &mut f, &p);
    }
    // the stream, as Console asks for it
    let (next, held, recs) = event_log(&mut c, &mut r);
    assert_eq!((next, held, recs.len()), (20, 20, 20));
    assert!(recs.iter().zip((0..20).rev()).all(|(e, k)| e.seq == k && e.source == "DTMF" && e.text == texts[k as usize % 5] && !e.unread));
    assert_eq!((recs[0].slot_name.as_str(), recs[0].mhz.as_str(), recs[0].ago_s), ("B", "144.23750", 110));
    let (seq, a) = c.all(&mut r, msg::STREAM, &[msg::LOG_READ, 0, 0]);
    assert!(a.len() == 1 && a[0].answers(msg::STREAM, seq) && a[0].status == Status::BadArg as u8);
}

/// The same with pages and a repeater's ID in it (DEC-4, DEC-25.3), byte for byte; a page too long for one record is two, and
/// Console's own join makes one row of them.
#[test]
fn pages_and_morse_read_as_ferrites() {
    use ferrite_app_c::data::{Event, Src};
    use rt880_app::decoders::Kind;
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    r.app.set_value(Item::Pocsag, 1);
    r.app.tick(1_000, &quiet());
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    let page = |r: &mut Rt880, at: u32, cap: u32, func: u8, baud: u16, text: &str| {
        r.app.tick(at, &quiet());
        let n = rt880_app::store::BAUDS.iter().position(|&x| x == baud).unwrap() as u8;
        let b: Vec<u8> = cap.to_le_bytes().into_iter().chain([func, n]).chain(text.bytes()).collect();
        r.app.decoded(Kind::Pages, &b);
    };
    let pages = [(1_234_567, 3, 1200, "NET TONIGHT 1930 ON 146.520 ALL WELCOME"), (5, 0, 512, "555-1234"), (2_097_151, 2, 2400, "64 characters is as much as one of Ferrite's own records will hold")];
    for (k, (cap, func, baud, text)) in pages.into_iter().enumerate() {
        page(&mut r, 10_000 * (k as u32 + 1), cap, func, baud, &text[..text.len().min(64)]);
        let e = Event { part: 0, src: Src::Pocsag, ago_s: 300 - 10 * (k as u32 + 1), freq: 43_998_750, slot: 2, unread: true, id: cap, x: baud, y: func as u16, pos: None, name: ferrite_ui_c::text::Buf::new(), text: ferrite_ui_c::text::Buf::from(&text.as_bytes()[..text.len().min(64)]) };
        f.store.events.borrow_mut().insert(0, e);
    }
    r.app.set_value(Item::Pocsag, 0);
    r.app.set_value(Item::CwRx, 1);
    let mut on = quiet();
    on.rx[1] = true;
    r.app.tick(40_000, &on);
    b"DE Q0ABC/B".iter().for_each(|&x| r.app.decoded(Kind::Cw, &[x]));
    r.app.tick(40_100, &on);
    r.app.tick(50_000, &quiet());
    let e = Event { part: 0, src: Src::Cw, ago_s: 250, freq: r.app.slot(1).f, slot: 1, unread: false, id: 0, x: 0, y: 0, pos: None, name: ferrite_ui_c::text::Buf::from(b"Q0ABC/B"), text: ferrite_ui_c::text::Buf::from(b"DE Q0ABC/B") };
    f.store.events.borrow_mut().insert(0, e);
    f.store.logged.set(4);
    r.app.tick(300_000, &quiet());
    for p in [vec![255, 255, 255, 255, 0], vec![3, 0, 0, 0, 0], vec![2, 0, 0, 0, 1]] {
        let (ours, theirs) = both(&mut c, &mut r, &mut f, msg::LOG_READ, &p);
        assert_eq!(ours, theirs, "LOG_READ {p:?}");
    }
    // the longest page there is, another event after it, and one of 193
    r.app.set_value(Item::Pocsag, 1);
    let long: String = (0..240u32).map(|k| (b'A' + (k % 26) as u8) as char).collect();
    page(&mut r, 310_000, 42, 1, 1200, &long);
    page(&mut r, 311_000, 43, 1, 1200, &long[..193]);
    page(&mut r, 312_000, 43, 1, 1200, &long[..192]);
    let (next, held, recs) = event_log(&mut c, &mut r);
    assert_eq!((next, held, recs.len()), (4 + 2 + 2 + 1, 7, 9));
    assert!(recs.windows(2).all(|w| w[0].seq == w[1].seq + 1));
    let rows = ferrite_console_core::log::join(&recs);
    assert_eq!(rows.iter().map(|e| (e.id, e.text.len(), e.unread)).collect::<Vec<_>>()[..3], [(43, 192, true), (43, 193, true), (42, 240, true)]);
    assert!(rows[2].text == long && rows[2].detail == "capcode 42, 1200 baud, function 1");
    assert_eq!((rows[3].source.as_str(), rows[3].name.as_str()), ("CW", "Q0ABC/B"));
    // asked a few at a time: the same
    let (mut before, mut few) = (u32::MAX, Vec::new());
    loop {
        let a = c.one(&mut r, msg::LOG_READ, &ferrite_console_core::log::read_payload(before, 2));
        let p = ferrite_console_core::log::parse_page(&a.rest).unwrap().records;
        let Some(l) = p.last() else { break };
        before = l.seq;
        few.extend(p);
    }
    assert_eq!(few, recs);
}

/// INBOX-6.1: the log outlives a restart. How long ago is known then only for what came while the clock was set, once
/// it is set again.
#[test]
fn the_event_log_survives_a_restart() {
    use rt880_app::Cmd;
    let mut r = Rt880::new();
    let t = 1_797_811_200u32;
    r.app.log_event(heard("1", 0, 43_350_000, 1_000));
    r.app.tick(10_000, &quiet());
    let mut c = Console::open(&mut r);
    c.one(&mut r, msg::CLOCK, &t.to_le_bytes());
    r.app.log_event(heard("22", 1, 14_550_000, 20_000));
    r.app.tick(30_000, &quiet());
    let ages = |c: &mut Console, r: &mut Rt880| event_log(c, r).2.iter().map(|e| (e.seq, e.ago_s)).collect::<Vec<_>>();
    assert_eq!(ages(&mut c, &mut r), [(1, 10), (0, 29)]);
    r.restart();
    r.app.tick(5_000, &quiet());
    let mut c = Console::open(&mut r);
    assert_eq!(ages(&mut c, &mut r), [(1, u32::MAX), (0, u32::MAX)], "no clock: not known");
    c.one(&mut r, msg::CLOCK, &(t + 3_600).to_le_bytes());
    // heard 10 s after the clock was set
    assert_eq!(ages(&mut c, &mut r), [(1, 3_590), (0, u32::MAX)]);
    r.app.log_event(heard("333", 0, 43_350_000, 6_000));
    r.app.tick(12_000, &quiet());
    assert_eq!(ages(&mut c, &mut r)[0], (2, 6));
    // emptied: the numbers go on
    assert_eq!(r.app.clear_events(), Ok(()));
    assert_eq!((event_log(&mut c, &mut r).0, event_log(&mut c, &mut r).2.len()), (3, 0));
    r.app.log_event(heard("4", 0, 43_350_000, 13_000));
    r.app.tick(17_000, &quiet());
    assert_eq!(ages(&mut c, &mut r), [(3, 4)]);
    let _: Vec<Cmd> = cmds(&mut r);
}

/// The log wears the flash little, always holds the newest, loses none but the oldest sector's, whenever the power goes,
/// and keeps its hands off what isn't its own.
#[test]
fn the_event_log_wraps_and_survives_power_cuts() {
    let mut r = Rt880::new();
    let erases = r.spi.erases();
    let log = |r: &mut Rt880, k: u32| {
        r.app.log_event(heard(&k.to_string(), 0, 43_350_000, 1_000));
        r.app.tick(9_000, &quiet());
    };
    for k in 0..1_000u32 {
        log(&mut r, k);
        if k % 97 == 0 {
            r.restart();
        }
        let got: Vec<u32> = r.app.store().events().map(|e| std::str::from_utf8(e.text.as_bytes()).unwrap().parse().unwrap()).collect();
        assert!(got.iter().enumerate().all(|(i, &x)| x == k - i as u32), "after {k}: the newest first, none missing");
        assert_eq!(r.app.store().events_top(), (k + 1, got.len() as u16));
        assert!(got.len() as u32 == k + 1 || (65..=128).contains(&got.len()), "{} held", got.len());
    }
    assert!(r.spi.erases() - erases <= 1_000 / 64, "{} erases", r.spi.erases() - erases);
    let mut c = Console::open(&mut r);
    let (next, held, recs) = event_log(&mut c, &mut r);
    assert_eq!((next, held as usize), (1_000, recs.len()));
    assert!(recs.iter().enumerate().all(|(i, e)| e.seq == 999 - i as u32));
    // the power cut at each step of 140 writes: the one before it is always still there, and the next one goes in
    let mut k = 1_000;
    for n in 0..140 {
        r.spi.cut_after(Some(n % 4));
        log(&mut r, k);
        r.spi.cut_after(None);
        r.restart();
        let newest = |r: &Rt880| r.app.store().events().next().map(|e| e.text.as_bytes().to_vec());
        let now = newest(&r).expect("never empty");
        assert!(now == k.to_string().as_bytes() || now == (k - 1).to_string().as_bytes(), "cut {n}");
        assert!(r.app.store().events().count() >= 40, "cut {n}: the other sector's are there");
        log(&mut r, k + 1);
        assert_eq!(newest(&r).unwrap(), (k + 1).to_string().as_bytes(), "after cut {n}");
        assert_eq!(r.app.store().events_top().1 as usize, r.app.store().events().count());
        k += 2;
    }
    // something else in its place: left alone, and the log reads empty
    let spi = Spi::new();
    spi.sector(0x0F_0000)[500..600].fill(0x33);
    let other = spi.sector(0x0F_0000).clone();
    let mut r = Rt880::on(spi.clone());
    log(&mut r, 7);
    assert!(r.app.clear_events().is_err());
    assert!(*spi.sector(0x0F_0000) == other);
    let mut c = Console::open(&mut r);
    assert_eq!(event_log(&mut c, &mut r).2.len(), 0);
}

/// Nothing of the log is written while keyed: what ended meanwhile goes in once PTT is let go.
#[test]
fn an_event_waits_until_ptt_is_let_go() {
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 43_350_000);
    r.app.tick(3_000, &quiet());
    r.app.key(Ev::Down(Key::Ptt));
    r.app.tick(4_000, &quiet());
    assert!(cmds(&mut r).iter().any(|c| matches!(c, rt880_app::Cmd::Tx(_))), "keyed");
    let ops = r.spi.ops();
    for k in 0..3 {
        r.app.log_event(heard(&k.to_string(), 0, 43_350_000, 500));
    }
    for t in 0..20 {
        r.app.tick(4_100 + t * 100, &quiet());
    }
    assert_eq!((r.spi.ops(), r.app.store().events_top().1), (ops, 0));
    let mut c = Console::open(&mut r);
    assert_eq!(event_log(&mut c, &mut r).2.len(), 0, "read while keyed: empty, not wrong");
    r.app.key(Ev::Up(Key::Ptt));
    for t in 0..20 {
        r.app.tick(6_200 + t * 100, &quiet());
    }
    assert_eq!(event_log(&mut c, &mut r).2.iter().map(|e| e.text.clone()).collect::<Vec<_>>(), ["2", "1", "0"]);
}

// ---- v0.60: the zone watch ----

/// Slots on zones of this kind: Fairway (Radio untoned, Paging 233.6), PMR 1 (446.00625: Open and 38 tones),
/// PMR (the 16 channels, untoned); A on Radio, B on PMR 1's channel 05, C on PMR 8; Watch on Zones.
fn three_zones() -> Rt880 {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    let mut c = r.app.store().get(0).unwrap();
    let st = r.app.store_mut();
    for _ in 1..st.zones() {
        st.delete_zone(0).unwrap();
    }
    for n in st.nums().collect::<Vec<_>>() {
        st.delete(n).unwrap();
    }
    for (z, name) in ["Fairway", "PMR 1", "PMR"].iter().enumerate() {
        st.put_zone(z as u16, name.as_bytes(), rt880_app::store::ZONE_CFG).unwrap();
    }
    (c.flags, c.cfg.mode, c.cfg.offset, c.cfg.split, c.cfg.tx_tone, c.cfg.rx_tone) = (0, 1, 0, false, 0, 0);
    let mut num = 0;
    let mut add = |zone: u16, rx: u32, tone: u16| {
        (c.num, c.zone, c.rx, c.cfg.tx_tone, c.cfg.rx_tone) = (num, zone, rx, tone, tone);
        st.put(c).unwrap();
        num += 1;
    };
    add(0, 44_900_000, 0);
    add(0, 44_891_250, 2336);
    for t in 0..39u16 {
        add(1, 44_600_625, if t == 0 { 0 } else { 670 + 10 * t });
    }
    for k in 0..16 {
        add(2, 44_600_625 + 1250 * k, 0);
    }
    let mut t = 10_000;
    for (zone, ch) in [(1, 1), (2, 6), (3, 8)] {
        r.app.key(Ev::Long(Key::Exit));
        tap(&mut r, Key::Digit(zone));
        tap(&mut r, Key::Digit(ch));
        t += 2_000;
        r.app.tick(t, &Live::new());
        t += 2_000;
        r.app.tick(t, &Live::new());
        tap(&mut r, Key::Exit); // the next slot
    }
    assert_eq!([0, 1, 2].map(|s| r.app.slot(s).chan), [Some(0), Some(7), Some(48)]);
    assert_eq!(r.app.active(), 0);
    r.app.set_value(Item::Watch, 3);
    r.app.set_value(Item::Light, 0); // always on: no key is the one that wakes it
    r.app.tick(20_000, &Live::new());
    r
}

/// A round of looks (nothing heard): slot, channel.
fn round(r: &mut Rt880) -> Vec<(usize, Option<u16>)> {
    let first = r.app.zone_next(false).unwrap();
    let n = r.app.zone_total() as usize;
    let mut out = vec![(first.0, first.1.chan)];
    out.extend((1..n).map(|_| r.app.zone_next(false).unwrap()).map(|(s, sl)| (s, sl.chan)));
    out
}

/// Three slots in use: Radio on A and Paging on B, both of Fairway, PMR 8 on C (active): a call on Paging is B's, the
/// PMR channels C's, 18 looks a round. With B muted, Paging is A's to show.
#[test]
fn zone_watch_keeps_each_slots_own_channel_on_its_card() {
    let mut r = three_zones();
    tap(&mut r, Key::Exit);
    r.app.key(Ev::Long(Key::Exit));
    tap(&mut r, Key::Digit(1));
    tap(&mut r, Key::Digit(2));
    r.app.tick(22_000, &Live::new());
    r.app.tick(24_000, &Live::new());
    tap(&mut r, Key::Exit);
    assert_eq!(([0, 1, 2].map(|s| r.app.slot(s).chan), r.app.active()), ([Some(0), Some(1), Some(48)], 2));
    let got = round(&mut r);
    let mut want = vec![(2, Some(48))];
    want.extend((41..57).filter(|&n| n != 48).map(|n| (2, Some(n))));
    want.extend([(0, Some(0)), (1, Some(1))]);
    assert_eq!(got, want);
    assert_eq!(got.len(), 18);
    r.app.tick(26_000, &Live::new());
    tap(&mut r, Key::Exit);
    r.app.tick(28_000, &Live::new());
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 1);
    tap(&mut r, Key::Star);
    assert_ne!(r.app.muted() & 2, 0);
    let got = round(&mut r);
    assert!(got.contains(&(0, Some(1))) && got.iter().all(|g| g.0 != 1), "{got:?}");
}

/// Every channel of the three zones once a round, each frequency once: PMR 1's Open hears its 38 toned ones, and the
/// PMR zone's channel on that frequency.
#[test]
fn zone_watch_looks_at_every_channel_of_the_three_zones() {
    let mut r = three_zones();
    assert!(r.app.zones_on());
    let got = round(&mut r);
    let mut want = vec![(0, Some(0)), (0, Some(1)), (1, Some(2)), (2, Some(48))];
    want.extend((42..57).filter(|&n| n != 48).map(|n| (2, Some(n))));
    assert_eq!(got, want);
    assert_eq!(round(&mut r), want, "and round again");
    // as the channel has it: Paging's tone, the slot itself where it was
    let paging = (0..18).map(|_| r.app.zone_next(false).unwrap().1).find(|s| s.chan == Some(1)).unwrap();
    assert_eq!((paging.f, paging.rx_tone, paging.tone, paging.mode), (44_891_250, 2336, 2336, 1));
    assert_eq!(r.app.slot(0).chan, Some(0));
}

/// Marked Skip left out, a slot's own channel never; a muted slot's zone left out; two slots in one zone look at it
/// once, for the active one; a slot on a frequency of its own is looked at itself.
#[test]
fn zone_watch_leaves_out_what_it_should() {
    let mut r = three_zones();
    for n in [44, 48] {
        let mut c = r.app.store().get(n).unwrap();
        c.flags |= ferrite_app_c::chan::FLAG_SKIP;
        r.app.store_mut().put(c).unwrap();
    }
    let got = round(&mut r);
    assert!(!got.contains(&(2, Some(44))) && got.contains(&(2, Some(48))), "{got:?}");
    r.app.set_freq(1, 14_500_000);
    let got = round(&mut r);
    assert!(got.contains(&(1, None)), "{got:?}");
    assert!(got.contains(&(2, Some(41))), "nothing else hears PMR 1's frequency now: {got:?}");
    assert_eq!(got.len(), 2 + 1 + 15);
    tap(&mut r, Key::Star); // A muted
    let got = round(&mut r);
    assert!(got.iter().all(|g| g.0 != 0), "{got:?}");
}

/// A toned channel with another toned one on its frequency: the second only when the first look found a carrier.
#[test]
fn zone_watch_passes_an_empty_frequencys_other_tones() {
    let mut r = three_zones();
    r.app.store_mut().delete(2).unwrap(); // PMR 1 without its Open
    r.app.store_mut().delete(41).unwrap(); // and the PMR zone without that frequency
    let mut on_b = 0;
    for _ in 0..200 {
        on_b += (r.app.zone_next(false).unwrap().0 == 1) as u32;
    }
    assert!((10..=13).contains(&on_b), "one look a round: {on_b} of 200");
    while r.app.zone_next(false).unwrap().0 != 1 {}
    let (s, sl) = r.app.zone_next(true).unwrap();
    // the slot's own (05) is looked at first, then the zone's in order
    assert_eq!((s, sl.chan), (1, Some(3)), "a carrier without the first one's tone: the next tone");
}

/// The slot goes to the channel heard, PTT with it on the active slot only, and goes back to its own 10 s after it has
/// gone quiet. Nothing of it is written to the flash.
#[test]
fn zone_watch_shows_what_it_hears_and_goes_back() {
    use rt880_app::Cmd;
    let mut r = three_zones();
    r.app.tick(30_000, &Live::new());
    r.app.tick(30_000 + SLOTS_SAVE_MS, &Live::new());
    let ops = r.spi.ops();
    let hear = |slot: usize, n: u16| {
        let mut l = Live { zone_heard: Some((slot as u8, n)), ..Live::new() };
        l.rx[slot] = true;
        l
    };
    r.app.tick(40_000, &hear(2, 45));
    assert_eq!(r.app.slot(2).chan, Some(45));
    assert_eq!(r.app.slot(2).f, 44_605_625);
    assert_eq!([0, 1].map(|s| r.app.slot(s).chan), [Some(0), Some(7)]);
    // another in the same zone, before it has gone back
    r.app.tick(45_000, &hear(2, 50));
    assert_eq!(r.app.slot(2).chan, Some(50));
    r.app.tick(54_900, &Live::new());
    assert_eq!(r.app.slot(2).chan, Some(50), "time to answer");
    r.app.tick(55_100, &Live::new());
    assert_eq!(r.app.slot(2).chan, Some(48), "its own again");
    // PTT with C heard: A's channel, as with any Watch
    r.app.tick(60_000, &hear(2, 45));
    r.app.tick(60_500, &Live::new());
    assert_eq!(r.app.slot(r.app.active()).tx_f(), 44_900_000);
    // the active slot's: what its card shows
    let mut r2 = three_zones();
    tap(&mut r2, Key::Exit);
    r2.app.tick(22_000, &Live::new());
    tap(&mut r2, Key::Exit);
    assert_eq!(r2.app.active(), 2);
    r2.app.set_value(rt880_app::model::Item::ExtendTx, 1);
    r2.app.tick(30_000, &hear(2, 45));
    r2.app.tick(31_000, &Live::new());
    cmds(&mut r2);
    r2.app.key(Ev::Down(Key::Ptt));
    assert!(cmds(&mut r2).contains(&Cmd::Tx(true)));
    assert_eq!(r2.app.slot(2).tx_f(), 44_605_625);
    r2.app.tick(45_000, &Live::new());
    assert_eq!(r2.app.slot(2).chan, Some(45), "never moved while keyed");
    r2.app.key(Ev::Up(Key::Ptt));
    assert!(!r2.app.zones_on(), "waiting for the reply");
    r2.app.tick(70_000, &Live::new());
    assert_eq!(r2.app.slot(2).chan, Some(45));
    r2.app.tick(76_000, &Live::new());
    assert!(r2.app.zones_on());
    r2.app.tick(87_000, &Live::new());
    assert_eq!(r2.app.slot(2).chan, Some(48));
    // the flash
    for k in 0..600 {
        r.app.tick(61_000 + 100 * k, &hear(2, 45));
    }
    assert_eq!(r.spi.ops(), ops, "nothing written");
    r.app.save_now();
    let mut again = App::new();
    r.spi.mount(&mut again);
    assert_eq!(again.slot(2).chan, Some(48), "its own channel is what is kept");
}

/// ▲▼ on a slot that went to a channel heard: from there, and it stays where it was put. # pauses the watch on it.
#[test]
fn zone_watch_gives_way_to_a_hand() {
    let mut r = three_zones();
    let mut l = Live { zone_heard: Some((0, 1)), ..Live::new() };
    l.rx[0] = true;
    r.app.tick(30_000, &l);
    assert_eq!(r.app.slot(0).chan, Some(1), "the active slot goes too");
    tap(&mut r, Key::Hash);
    assert!(!r.app.zones_on(), "paused");
    r.app.tick(60_000, &Live::new());
    assert_eq!(r.app.slot(0).chan, Some(1), "and it stays there");
    tap(&mut r, Key::Hash);
    assert!(r.app.zones_on());
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(0).chan, Some(0));
    r.app.tick(90_000, &Live::new());
    assert_eq!(r.app.slot(0).chan, Some(0));
}

/// Console's Watch: Zones is 3, kept over a restart; 4 is refused.
#[test]
fn zone_watch_is_a_setting() {
    use rt880_app::model::Item;
    let mut r = three_zones();
    r.app.save_now();
    r.restart();
    assert_eq!(r.app.value(Item::Watch), 3);
}

// ---- v0.65: what Console could set and the radio ignored, and the airband's step ----

/// VFO-7: a channel's Reverse. It listens on the input and sends on the output, the tones the other way round, all as
/// Ferrite's own SlotCfg has it; for a shift and for a split; the card says "R"; Console reads the channel's own values.
#[test]
fn a_reversed_channel_listens_on_the_input() {
    use ferrite_core_c::link::tune;
    for (offset, split, chip) in [(-60_000, false, &b"R-600k"[..]), (43_350_000, true, &b"R SPLIT"[..])] {
        let mut r = ready_to_talk();
        let a = r.app.active();
        let mut c = r.app.store().get(0).unwrap();
        c.flags = 0;
        c.rx = 14_570_000;
        (c.cfg.offset, c.cfg.split, c.cfg.reverse) = (offset, split, true);
        (c.cfg.tx_tone, c.cfg.rx_tone) = (885, 1035);
        let mut con = Console::open(&mut r);
        r.app.store_mut().put(c).unwrap();
        let ours = all_records(&mut con, &mut r, what::CHANNEL, 1)[0].1.clone();
        let back = decode_channel(&ours);
        assert!(back.cfg.reverse && back.rx == 14_570_000 && back.cfg.offset == offset, "the record is the channel's own");
        assert_eq!(con.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, &[(0, ours.clone())])).status, 0, "and is taken back");
        assert_eq!(con.one(&mut r, msg::TUNE, &[a as u8, tune::CHANNEL, 0, 0]).status, 0);

        let s = r.app.slot(a);
        let on = s.air();
        assert_eq!((on.f, on.tx_f()), (back.cfg.rx_of(back.rx), back.cfg.tx_of(back.rx)), "as Ferrite's");
        assert_eq!((on.tone, on.rx_tone), (back.cfg.sent_tone(), back.cfg.heard_tone()), "as Ferrite's");
        assert_eq!((on.tx_f(), on.tone, on.rx_tone), (14_570_000, 1035, 885));
        assert_eq!(s.tx_f(), on.tx_f(), "what the checks and the screens go by is what is keyed");
        assert_eq!(s.shift_chip().as_bytes(), chip);
        assert_eq!(on.air(), on, "worked out once");
        // PTT is checked there: 145.700 is in the UK's 2 m whatever the other side is
        assert!(rt880_app::tx_refusal(&r.app).is_none());

        // V/M: a copy on the VFO hears and sends the same, also after a restart; a typed frequency is plain
        r.app.key(Ev::Long(Key::Star));
        let v = r.app.slot(a);
        assert_eq!((v.chan, v.reverse, v.shift_chip().as_bytes()), (None, true, chip), "and shows it");
        let v = v.air();
        assert_eq!((v.f, v.tx_f(), v.tone, v.rx_tone), (on.f, on.tx_f(), on.tone, on.rx_tone));
        r.app.save_now();
        r.restart();
        let v = r.app.slot(a).air();
        assert_eq!((v.f, v.tx_f(), v.tone, v.rx_tone), (on.f, on.tx_f(), on.tone, on.rx_tone));

        // on the channel again, kept over a restart
        let mut con = Console::open(&mut r);
        assert_eq!(con.one(&mut r, msg::TUNE, &[a as u8, tune::CHANNEL, 0, 0]).status, 0);
        r.app.save_now();
        r.restart();
        assert_eq!(r.app.slot(a).air(), rt880_app::Slot { sq: r.app.slot(a).sq, ..on });
        // deleted under the slot: it stays where it is, as the VFO
        let mut con = Console::open(&mut r);
        assert_eq!(con.one(&mut r, msg::DELETE, &[what::CHANNEL, 0, 0]).status, 0);
        let v = r.app.slot(a).air();
        assert_eq!((v.chan, v.f, v.tx_f(), v.tone, v.rx_tone), (None, on.f, on.tx_f(), on.tone, on.rx_tone));
    }
}

/// VFO-7 on the radio: hold ALARM reverses the VFO, for its shift and its tones as Ferrite's SlotCfg has them; kept over
/// a restart and a typed frequency; again puts it back. Not while it scans, not while the radio side is on the air, and
/// not to a side the radio can't tune. The antenna (ALARM tapped) stays where it was.
#[test]
fn hold_alarm_reverses_the_vfo() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 14_570_000);
    r.app.set_value(Item::Offset, 2); // -600k
    let plain = r.app.slot(a);
    hold(&mut r, Key::Alarm);
    let s = r.app.slot(a);
    let cfg = ferrite_app_c::slot::SlotCfg { offset: -60_000, reverse: true, ..ferrite_app_c::slot::DEFAULT_CFG };
    assert_eq!((s.reverse, s.f, s.air().f, s.tx_f()), (true, 14_570_000, cfg.rx_of(s.f), cfg.tx_of(s.f)));
    assert_eq!((s.air().f, s.tx_f(), s.shift_chip().as_bytes()), (14_510_000, 14_570_000, &b"R-600k"[..]));
    assert!(!r.app.antenna());

    r.app.save_now();
    r.restart();
    assert_eq!(r.app.slot(a), s, "kept over a restart");
    typed(&mut r, "145650");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.slot(a).f, r.app.slot(a).air().f), (14_565_000, 14_505_000), "and a typed frequency");

    // on the air (the radio side says so): not touched, whatever screen is up
    let on = r.app.slot(a);
    r.app.tick(4_000, &Live { tx_state: 1, ..Live::new() });
    hold(&mut r, Key::Alarm);
    assert_eq!(r.app.slot(a), on);
    r.app.tick(5_000, &Live::new());
    r.app.set_value(Item::Region, 3);
    r.app.key(Ev::Down(Key::Alarm)); // held as PTT goes down
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    r.app.key(Ev::Long(Key::Alarm));
    r.app.key(Ev::Up(Key::Alarm));
    hold(&mut r, Key::Alarm);
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.app.slot(a), on);
    r.app.tick(6_000, &Live::new());

    tap(&mut r, Key::Side2);
    r.app.key(Ev::Down(Key::Exit));
    r.app.key(Ev::Short(Key::Exit));
    r.app.key(Ev::Up(Key::Exit));
    assert!(r.app.scanning() && r.app.screen() == Screen::Home);
    hold(&mut r, Key::Alarm);
    assert!(r.app.slot(a).reverse, "not while it scans");
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.slot(a), on);

    hold(&mut r, Key::Alarm);
    assert_eq!(r.app.slot(a), rt880_app::Slot { f: 14_565_000, ..plain }, "and back");
    r.app.set_freq(a, 400_000);
    r.app.set_value(Item::Offset, 6); // -5M
    hold(&mut r, Key::Alarm);
    assert!(!r.app.slot(a).reverse, "its other side is below what the radio tunes");
}

/// On a channel hold ALARM is the channel's own Reverse, saved into it once it settles: Console reads it, the other
/// slot on that channel follows, a restart keeps it.
#[test]
fn hold_alarm_reverses_the_channel() {
    use ferrite_core_c::link::tune;
    let mut r = ready_to_talk();
    let a = r.app.active();
    let mut con = Console::open(&mut r);
    for s in [a as u8, 1] {
        assert_eq!(con.one(&mut r, msg::TUNE, &[s, tune::CHANNEL, 4, 0]).status, 0); // Club repeater, -600k
    }
    let was = r.app.store().get(4).unwrap();
    hold(&mut r, Key::Alarm);
    assert_eq!((r.app.slot(a).reverse, r.app.slot(a).air().f), (true, was.rx - 60_000));
    assert!(!r.app.store().get(4).unwrap().cfg.reverse, "saved once it has settled");
    r.app.tick(4_000, &Live::new());
    let got = decode_channel(&all_records(&mut con, &mut r, what::CHANNEL, 5)[4].1);
    assert!(got.cfg.reverse);
    let mut want = was;
    want.cfg.reverse = true;
    assert_eq!(r.app.store().get(4).unwrap(), want, "nothing else in it changed");
    assert!(r.app.slot(1).reverse, "the other slot on it");
    r.app.save_now();
    r.restart();
    assert!(r.app.slot(a).reverse);
    hold(&mut r, Key::Alarm);
    r.app.save_now();
    assert_eq!(r.app.store().get(4).unwrap(), was);
}

/// The slots' record with the reversed slots in it: v0.65 reads all it knows of it (it looks at the first 57 bytes), and
/// its own record, shorter, still loads, none reversed.
#[test]
fn the_slots_record_goes_both_ways() {
    let mut r = Rt880::new();
    r.app.set_freq(2, 14_570_000);
    hold(&mut r, Key::Alarm);
    tap(&mut r, Key::Alarm);
    // a step only below 30 MHz: v0.67 would turn down the whole record for it, so it is kept beside what v0.67 reads
    use rt880_app::model::{Item, STEPS};
    let nine = STEPS.iter().position(|&s| s == "9 kHz").unwrap() as u8;
    tap(&mut r, Key::Exit); // B, on a channel: to its VFO
    r.app.set_freq(1, 90_900);
    r.app.set_mode(1, 2);
    r.app.set_value(Item::Step, nine);
    tap(&mut r, Key::Slot);
    tap(&mut r, Key::Slot);
    r.app.save_now();
    let mut b = [0u8; 64];
    let n = r.app.store().load_slots(&mut b);
    assert_eq!((n, b[0]), (61, 1), "its version is the same");
    assert!((0..3).all(|s| b[2 + 18 * s + 7] & 0x7F < 7), "steps v0.67 has");
    r.restart();
    let slots = [0, 1, 2].map(|s| r.app.slot(s));
    assert_eq!((slots[1].step, slots[0].reverse), (nine, true));
    // from a newer version, with a step this one doesn't have: what it kept for older ones
    let mut newer = b[..n].to_vec();
    newer[58 + 1] = 200;
    r.app.store_mut().save_slots(&newer).unwrap();
    r.restart();
    assert_eq!(r.app.slot(1), rt880_app::Slot { step: 4, ..slots[1] });
    let old = b[..57].to_vec();
    assert_eq!(old[56], 1, "the antenna where v0.65 has it");
    r.app.store_mut().save_slots(&old).unwrap();
    r.restart();
    assert!(r.app.antenna());
    for (s, was) in slots.into_iter().enumerate() {
        assert_eq!(r.app.slot(s), rt880_app::Slot { reverse: false, step: if s == 1 { 4 } else { was.step }, ..was });
    }
}

/// A reversed VFO is looked at on its input by the zone watch, and saved as a channel with its Reverse.
#[test]
fn a_reversed_vfo_in_the_zone_watch_and_saved() {
    use rt880_app::model::Item;
    let mut r = three_zones();
    let a = r.app.active();
    r.app.set_freq(a, 14_570_000);
    r.app.set_value(Item::Offset, 2);
    hold(&mut r, Key::Alarm);
    let look = (0..50).filter_map(|_| r.app.zone_next(false)).find(|(k, s)| *k == a && s.chan.is_none()).expect("looked at").1;
    assert_eq!((look.f, look.tx_f()), (14_510_000, 14_570_000));
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    assert_eq!(r.app.screen(), Screen::Save);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    let c = r.app.store().nums().filter_map(|n| r.app.store().get(n)).find(|c| c.rx == 14_570_000).expect("saved");
    assert!(c.cfg.reverse && c.cfg.offset == -60_000);
}

/// The channel editor's Reverse cell; what Console would be refused, the other side out of range, it refuses too.
#[test]
fn the_channel_editor_sets_reverse() {
    use ferrite_core_c::link::tune;
    let mut r = ready_to_talk();
    let a = r.app.active() as u8;
    let mut con = Console::open(&mut r);
    assert_eq!(con.one(&mut r, msg::TUNE, &[a, tune::CHANNEL, 4, 0]).status, 0);
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    assert_eq!(r.app.screen(), Screen::ChEdit);
    for _ in 0..16 {
        r.app.key(Ev::Down(Key::Down));
    }
    tap(&mut r, Key::Menu);
    assert!(r.app.slot(a as usize).reverse);
    hold(&mut r, Key::Exit);
    let c = r.app.store().get(4).unwrap();
    assert!(c.cfg.reverse);
    // its split's side can't be tuned: the cell stays off
    let mut far = c;
    (far.cfg.reverse, far.cfg.split, far.cfg.offset) = (false, true, 140_000_000);
    r.app.store_mut().put(far).unwrap();
    assert_eq!(con.one(&mut r, msg::TUNE, &[a, tune::CHANNEL, 4, 0]).status, 0);
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    for _ in 0..16 {
        r.app.key(Ev::Down(Key::Down));
    }
    tap(&mut r, Key::Menu);
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.store().get(4).unwrap(), far);
}

/// A channel's record, as decode_channel reads it.
fn record_of(c: &Channel) -> Vec<u8> {
    let mut s = VecSink(Vec::new());
    c.num.save(&mut s);
    c.zone.save(&mut s);
    c.rx.save(&mut s);
    s.0.extend_from_slice(&c.name);
    c.cfg.save(&mut s);
    c.flags.save(&mut s);
    c.tones.save(&mut s);
    s.0
}

/// Reverse with the other side out of the radio's range is refused as it is written.
#[test]
fn a_reversed_channel_must_tune_both_ways() {
    let mut r = Rt880::new();
    let mut con = Console::open(&mut r);
    let mut c = decode_channel(&all_records(&mut con, &mut r, what::CHANNEL, 1)[0].1);
    (c.cfg.split, c.cfg.offset) = (true, 140_000_000);
    for (reverse, want) in [(false, Status::Ok), (true, Status::Invalid)] {
        c.cfg.reverse = reverse;
        assert_eq!(con.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, &[(9, record_of(&c))])).status, want as u8, "reverse {reverse}");
    }
}

/// The zone watch looks for a reversed channel on its input, with the tone it sends; one whose output is another's
/// frequency isn't that one's to hear.
#[test]
fn zone_watch_looks_at_a_reversed_channels_input() {
    let mut r = three_zones();
    let mut c = r.app.store().get(1).unwrap(); // beside Radio, 449.000 untoned
    (c.rx, c.cfg.offset, c.cfg.tx_tone, c.cfg.rx_tone, c.cfg.reverse) = (44_900_000, -100_000, 885, 2336, true);
    r.app.store_mut().put(c).unwrap();
    let n = r.app.zone_total() as usize + 1;
    let look = (0..2 * n).filter_map(|_| r.app.zone_next(false)).find(|(_, s)| s.chan == Some(1)).expect("looked at").1;
    assert_eq!((look.f, look.rx_tone, look.tx_f()), (44_800_000, 885, 44_900_000));
    r.app.tick(30_000, &Live { zone_heard: Some((0, 1)), ..Live::new() });
    assert_eq!(r.app.slot(0).air().f, look.f, "and the slot goes there");
}

/// The settings record as the radio side stores it, Mic gain among it, and the prototype's values as v0.65 wrote them
/// (34, before Mic gain was one of them).
fn as_v065_left_it(r: &mut Rt880, s: &ferrite_app_c::settings::Settings) {
    r.app.save_now();
    let vals = r.spi.sector(META)[64 + 2..64 + 2 + 34].to_vec();
    r.app.store_mut().save_settings(s, &vals).unwrap();
    assert_eq!(r.spi.sector(META)[64 + 1], 34);
    r.restart();
}

/// VOX-15: Mic gain. 8, the default, is what this radio always sent (REG_7D's 10); so is it on a radio updated from
/// v0.65, whatever Console had written there while nothing used it. From then on what is set counts, from Console and in
/// the menu, and no two steps are the same.
#[test]
fn mic_gain_starts_where_it_always_was() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    assert_eq!((r.app.value(Item::MicGain), r.app.tx_extras().mic), (8, 10));
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    s.mic_gain = 12;
    s.brightness = 3;
    as_v065_left_it(&mut r, &s);
    assert_eq!((r.app.value(Item::MicGain), r.app.tx_extras().mic), (8, 10), "nobody's audio changes by itself");
    let mut con = Console::open(&mut r);
    assert_eq!(read_settings(&mut r, &mut con).mic_gain, 8, "and Console shows what is sent");

    // set by Console, and kept
    write_settings(&mut r, &mut con, &s);
    assert_eq!((r.app.value(Item::MicGain), r.app.tx_extras().mic), (12, 31));
    r.app.save_now();
    r.restart();
    assert_eq!((r.app.value(Item::MicGain), r.app.tx_extras().mic), (12, 31));

    // in the menu: live, EXIT puts it back
    tap(&mut r, Key::Menu);
    typed(&mut r, "08319");
    assert_eq!((r.app.screen(), r.app.tx_extras().mic), (Screen::Edit(Item::MicGain), 15));
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.tx_extras().mic, 31);
    let all: Vec<u8> = (1..=12)
        .map(|v| {
            r.app.set_value(Item::MicGain, v);
            r.app.tx_extras().mic
        })
        .collect();
    assert!(all.windows(2).all(|w| w[0] < w[1]) && all[0] >= 3 && all[11] == 31, "{all:?}: each louder, inside the 5 bits");
    assert_eq!(all[7], 10);
}

fn dtmf_rec(sym: &[u8], name: &[u8]) -> Vec<u8> {
    [&[sym.len() as u8], sym, name].concat()
}

/// LINK-56, DTMF-12: the memories read, written, refused and cleared as Ferrite's link session does, and kept over a
/// restart; nothing written for one that is there already.
#[test]
fn dtmf_memories_over_the_link_match_ferrites() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = RadioSide::new();
    let empty: Vec<(u16, Vec<u8>)> = (0..16).map(|i| (i, vec![])).collect();
    let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &many(what::DTMF, &empty));
    assert_eq!((o.0, &o), (0, &t), "cleared, set or not");
    let read = read_many_p(what::DTMF, 0, 16);
    for (what_, recs) in [
        ("two set", vec![(2u16, dtmf_rec(b"*79#a", b"Link on")), (15, dtmf_rec(b"0123456789ABCD*#", b"0123456789"))]),
        ("no name", vec![(0, dtmf_rec(b"1", b""))]),
        ("renamed", vec![(2, dtmf_rec(b"*79#A", b"IRLP 3500"))]),
        ("the first good, the second not", vec![(3, dtmf_rec(b"5", b"")), (4, dtmf_rec(b"12E", b""))]),
        ("no symbols", vec![(5, dtmf_rec(b"", b"x"))]),
        ("17 symbols", vec![(5, dtmf_rec(&[b'1'; 17], b""))]),
        ("name too long", vec![(5, dtmf_rec(b"1", b"Eleven char"))]),
        ("name not printable", vec![(5, dtmf_rec(b"1", b"a\x07b"))]),
        ("cut short", vec![(5, vec![5, b'1'])]),
        ("past the last", vec![(16, dtmf_rec(b"1", b""))]),
        ("cleared", vec![(3, vec![]), (3, vec![])]),
    ] {
        let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &many(what::DTMF, &recs));
        assert_eq!(o, t, "{what_}");
        let (o, t) = both(&mut c, &mut r, &mut f, msg::READ_MANY, &read);
        assert_eq!(o, t, "{what_}: read back");
    }
    for (ty, p) in [(msg::USED, vec![what::DTMF]), (msg::DELETE, vec![what::DTMF, 2, 0])] {
        let (o, t) = both(&mut c, &mut r, &mut f, ty, &p);
        assert_eq!(o, t, "{ty:#04x}");
    }
    let (_, recs) = records(&c.one(&mut r, msg::READ_MANY, &read).rest);
    assert_eq!(recs.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 2, 15]);
    let ops = r.spi.ops();
    c.one(&mut r, msg::WRITE_MANY, &many(what::DTMF, &recs));
    assert_eq!(r.spi.ops(), ops, "the same again: nothing written");
    r.restart();
    let mut c = Console::open(&mut r);
    assert_eq!(records(&c.one(&mut r, msg::READ_MANY, &read).rest).1, recs, "after a restart");
}

/// LINK-75, DEC-24: the pager names read, written, refused and cleared as Ferrite's link session does, and kept over a restart;
/// nothing written for one that is there already, and one more leaves the others of its slot.
#[test]
fn pager_names_over_the_link_match_ferrites() {
    let rec = |cap: u32, name: &[u8]| {
        let mut n = [0u8; 12];
        n[..name.len()].copy_from_slice(name);
        [&cap.to_le_bytes()[..], &n].concat()
    };
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = RadioSide::new();
    let empty: Vec<(u16, Vec<u8>)> = (0..16).map(|i| (i, vec![])).collect();
    let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &many(what::PAGER_NAME, &empty));
    assert_eq!((o.0, &o), (0, &t), "cleared, set or not");
    let read = read_many_p(what::PAGER_NAME, 0, 16);
    for (what_, recs) in [
        ("two set", vec![(0u16, rec(1_234_567, b"Fire hall 3")), (15, rec(1, b"Twelve chars"))]),
        ("four of one slot", vec![(1, rec(2, b"b")), (2, rec(3, b"c")), (3, rec(4, b"d")), (4, rec(5, b"e"))]),
        ("renamed", vec![(1, rec(2, b"Gate"))]),
        ("another capcode", vec![(1, rec(2_097_151, b"Gate"))]),
        ("named already", vec![(7, rec(1_234_567, b"Other"))]),
        ("no capcode", vec![(7, rec(0, b"Other"))]),
        ("over 21 bits", vec![(7, rec(2_097_152, b"Other"))]),
        ("no name", vec![(7, rec(77, b""))]),
        ("blanks", vec![(7, rec(77, b"   "))]),
        ("not printable", vec![(7, rec(77, b"a\x07b"))]),
        ("cut short", vec![(7, rec(77, b"Other")[..15].to_vec())]),
        ("the first good, the second not", vec![(8, rec(78, b"Good")), (9, rec(78, b"Bad"))]),
        ("past the last", vec![(16, rec(79, b"x"))]),
        ("cleared", vec![(2, vec![]), (2, vec![]), (4, vec![])]),
    ] {
        let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &many(what::PAGER_NAME, &recs));
        assert_eq!(o, t, "{what_}");
        let (o, t) = both(&mut c, &mut r, &mut f, msg::READ_MANY, &read);
        assert_eq!(o, t, "{what_}: read back");
    }
    for (ty, p) in [(msg::USED, vec![what::PAGER_NAME]), (msg::DELETE, vec![what::PAGER_NAME, 2, 0])] {
        let (o, t) = both(&mut c, &mut r, &mut f, ty, &p);
        assert_eq!(o, t, "{ty:#04x}");
    }
    let (_, recs) = records(&c.one(&mut r, msg::READ_MANY, &read).rest);
    assert_eq!(recs.iter().map(|x| x.0).collect::<Vec<_>>(), [0, 1, 3, 8, 15]);
    let ops = r.spi.ops();
    c.one(&mut r, msg::WRITE_MANY, &many(what::PAGER_NAME, &recs));
    assert_eq!(r.spi.ops(), ops, "the same again: nothing written");
    r.restart();
    let mut c = Console::open(&mut r);
    assert_eq!(records(&c.one(&mut r, msg::READ_MANY, &read).rest).1, recs, "after a restart");
    // the DTMF memories beside them, and the reset takes both
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::DTMF, &[(15, dtmf_rec(b"1", b"Last"))])).status, 0);
    assert_eq!(records(&c.one(&mut r, msg::READ_MANY, &read).rest).1, recs);
}

/// DTMF-12, DTMF-14: hold MENU in the dialer keeps the digits, in the first empty memory or the one opened; the list
/// opens, names and clears one; MENU sends what was opened, by the dialer's own send alone.
#[test]
fn dtmf_memories_on_the_radio() {
    let mut r = ready_to_talk();
    let mem = |r: &Rt880, i: u8| r.app.store().dtmf(i).map(|(d, n)| (String::from_utf8(d.as_bytes().to_vec()).unwrap(), String::from_utf8(n.as_bytes().to_vec()).unwrap()));
    let is = |d: &str, n: &str| Some((d.to_string(), n.to_string()));
    tap(&mut r, Key::Menu);
    typed(&mut r, "0851");
    hold(&mut r, Key::Menu);
    assert_eq!(mem(&r, 0), None, "nothing typed, nothing kept");
    typed(&mut r, "12");
    hold(&mut r, Key::Digit(1));
    tap(&mut r, Key::Star);
    hold(&mut r, Key::Menu);
    assert_eq!((mem(&r, 0), r.app.screen()), (is("12A*", ""), Screen::Dtmf));
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Digit(3));
    hold(&mut r, Key::Menu);
    assert_eq!(mem(&r, 1), is("12A3", ""), "a plain dial: the next empty one");
    hold(&mut r, Key::Exit);

    // the list: its second, changed and named
    typed(&mut r, "2");
    assert_eq!(r.app.screen(), Screen::DtmfMems);
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::Text);
    typed(&mut r, "5");
    tap(&mut r, Key::Menu);
    assert_eq!((mem(&r, 0), r.app.screen()), (is("12A*", "J"), Screen::DtmfMems));
    tap(&mut r, Key::Digit(2));
    assert_eq!(r.app.screen(), Screen::Dtmf);
    typed(&mut r, "9");
    hold(&mut r, Key::Menu);
    assert_eq!((mem(&r, 1), mem(&r, 2)), (is("12A39", ""), None), "back into its own");
    for _ in 0..6 {
        tap(&mut r, Key::Exit); // five digits, then the dialer
    }
    assert_eq!(r.app.screen(), Screen::DtmfMems);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::DtmfMems, "an empty one has no name");
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Star);
    assert_eq!((mem(&r, 0), mem(&r, 1)), (is("12A*", "J"), None), "cleared");

    // sent: as it is in the memory, through the checks
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Menu);
    cmds(&mut r);
    hold(&mut r, Key::Menu);
    assert_eq!(mem(&r, 0), is("12A*", "J"), "kept again: its name stays");
    tap(&mut r, Key::Menu);
    let sent: Vec<_> = cmds(&mut r).into_iter().filter_map(|c| if let rt880_app::Cmd::Dtmf(d) = c { Some(d.as_bytes().to_vec()) } else { None }).collect();
    assert_eq!(sent, [b"12A*".to_vec()]);
    let a = r.app.active();
    let mode = r.app.slot(a).mode;
    r.app.set_mode(a, 2);
    tap(&mut r, Key::Menu);
    assert!(!cmds(&mut r).iter().any(|c| matches!(c, rt880_app::Cmd::Dtmf(_))), "AM: refused");
    r.app.set_mode(a, mode);

    // all 16 used
    for i in 0..16 {
        r.app.store_mut().put_dtmf(i, b"7", b"").unwrap();
    }
    while r.app.screen() != Screen::Home {
        hold(&mut r, Key::Exit);
    }
    tap(&mut r, Key::Menu);
    typed(&mut r, "08515");
    hold(&mut r, Key::Menu);
    assert!((0..16).all(|i| mem(&r, i) == is("7", "")));
}

/// The memories take slots that were empty: the channels, zones and settings stay as they were, whatever is written, and
/// a clear and a save at once touch only that slot.
#[test]
fn dtmf_memories_leave_the_rest_of_the_store_alone() {
    let mut r = Rt880::new();
    r.app.save_now();
    let before = r.spi.sector(META).clone();
    for i in 0..16u8 {
        r.app.store_mut().put_dtmf(i, b"*79#", b"Link on").unwrap();
    }
    r.app.store_mut().put_dtmf(4, b"", b"").unwrap();
    r.app.store_mut().put_dtmf(4, b"1", b"").unwrap(); // over a cleared one: the sector rewritten
    r.app.store_mut().put_dtmf(16, b"1", b"").unwrap(); // past the last: nothing
    let after = r.spi.sector(META).clone();
    assert_eq!(before[..43 * 64], after[..43 * 64], "header, values, settings, zones, slots");
    assert_eq!(before[59 * 64..], after[59 * 64..], "and the five free ones");
    assert_eq!(r.app.store().dtmf(4).map(|m| m.0.as_bytes().to_vec()), Some(b"1".to_vec()));
}

/// The 8.33 kHz step keeps to the airband's channels (Ferrite's step_833) on the VFO, in a scan and in the channel
/// editor: three steps are 25 kHz wherever they start.
#[test]
fn the_833_step_keeps_to_the_airbands_channels() {
    use ferrite_app_c::slot::{on_833, step_833};
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    let a = r.app.active();
    r.app.tick(2_000, &Live::new());
    r.app.set_mode(a, 2);
    r.app.set_freq(a, 11_800_000);
    r.app.set_value(Item::Step, 3);
    r.app.set_value(Item::Light, 0); // always on: no key is the one that wakes it
    // up the whole band, and down again
    let mut f = 11_800_000;
    for k in 1..=19 * 40 * 3 {
        tap(&mut r, Key::Up);
        f = step_833(f, 1);
        assert_eq!(r.app.slot(a).f, f, "step {k}");
        if k % 3 == 0 {
            assert_eq!(f, 11_800_000 + k / 3 * 2500);
        }
    }
    assert_eq!(f, 13_700_000, "the top of the airband to the hertz");
    tap(&mut r, Key::Down);
    assert_eq!(r.app.slot(a).f, step_833(f, -1));
    // SIDE2: 1 MHz as before
    r.app.set_freq(a, 11_800_833);
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!(r.app.slot(a).f, 11_900_833);

    // a scan, both ways, past the ends of the range: every step a channel, none missed
    for up in [true, false] {
        r.app.set_freq(a, if up { 13_698_333 } else { 11_800_833 });
        tap(&mut r, Key::Side2);
        assert_eq!(r.app.screen(), Screen::Scan);
        if !up {
            tap(&mut r, Key::Down);
        }
        let mut t = if up { 100_000 } else { 200_000 };
        let mut seen = vec![r.app.slot(a).f];
        while seen.len() < 6 {
            let s = r.app.slot(a);
            t += 200;
            r.app.tick(t, &Live { heard: Some((s.f, s.rx_tone, false)), ..Live::new() });
            if r.app.slot(a).f != s.f {
                seen.push(r.app.slot(a).f);
            }
        }
        assert!(seen.iter().all(|&f| on_833(f) == f && (11_800_000..13_700_000).contains(&f)), "{seen:?}");
        assert!(seen.windows(2).any(|w| w[0].abs_diff(w[1]) > 1_000_000), "round the end: {seen:?}");
        assert!(seen.windows(2).filter(|w| w[0].abs_diff(w[1]) < 1_000_000).all(|w| w[1] == step_833(w[0], if up { 1 } else { -1 })), "{seen:?}");
        tap(&mut r, Key::Side2);
        assert_eq!(r.app.screen(), Screen::Home);
    }
}

/// An SSB patch made up for the tests, in the framing Ferrite checks (0x15 a block's first record, 0x16 the rest), at
/// its place in the SPI flash. Its hash.
fn made_up_patch(spi: &Spi) -> &'static [u8; 32] {
    use rt880_app::ssb::{AT, LEN};
    let mut x = 0x2545_F491u32;
    let patch: Vec<u8> = (0..LEN)
        .map(|k| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if k % 8 > 0 { (x >> 24) as u8 } else if k % 512 == 0 { 0x15 } else { 0x16 }
        })
        .collect();
    for (k, &b) in patch.iter().enumerate() {
        let a = AT + k as u32;
        spi.sector(a & !(SECTOR - 1))[(a % SECTOR) as usize] = b;
    }
    let mut h = ferrite_core_c::ssb::hasher();
    h.update(&patch);
    Box::leak(Box::new(h.finish()))
}

/// The radio with that patch, ticked until its check has run.
fn with_patch() -> Rt880 {
    let mut r = ready_to_talk();
    r.app.set_ssb_known(made_up_patch(&r.spi));
    r
}

/// HF-18, HF-20: the SSB patch is checked once, before its first use, a piece a pass; blank, changed or another one
/// isn't taken; nothing there is ever written.
#[test]
fn the_ssb_patch_is_checked_before_its_first_use() {
    use rt880_app::ssb::{State, AT, LEN};
    let mut r = with_patch();
    let before = r.spi.outside();
    let mut t = 10_000;
    let mut tick = |r: &mut Rt880| {
        t += 10;
        let was = r.spi.0.borrow().read.get();
        r.app.tick(t, &Live::new());
        r.spi.0.borrow().read.get() - was
    };
    // not at a start: only a slot below 30 MHz needs it
    for _ in 0..100 {
        tick(&mut r);
    }
    assert_eq!(r.app.ssb_patch(), State::Unknown);
    let check = |r: &mut Rt880, tick: &mut dyn FnMut(&mut Rt880) -> u32| {
        r.app.set_freq(0, 710_000);
        let mut n = 0;
        while matches!(r.app.ssb_patch(), State::Unknown | State::Checking) {
            assert!(tick(r) <= 516, "a small piece a pass");
            n += 1;
            assert!(n < 50);
        }
        (r.app.ssb_patch(), n)
    };
    assert_eq!(check(&mut r, &mut tick).0, State::Verified);
    // once: not read again
    assert_eq!((0..100).map(|_| tick(&mut r)).sum::<u32>(), 0);
    assert_eq!(r.spi.outside(), before, "read only");
    // one bit different, at its very end
    let last = AT + LEN as u32 - 1;
    r.spi.sector(last & !(SECTOR - 1))[(last % SECTOR) as usize] ^= 1;
    let known = made_up_patch(&Spi::new());
    let mut again = |r: &mut Rt880, known: Option<&'static [u8; 32]>| {
        r.restart();
        if let Some(k) = known {
            r.app.set_ssb_known(k);
        }
        check(r, &mut tick)
    };
    assert_eq!(again(&mut r, Some(known)).0, State::Missing, "one bit");
    // whole, but not the one Ferrite knows
    made_up_patch(&r.spi);
    assert_eq!(again(&mut r, None).0, State::Missing, "another patch");
    assert_eq!(again(&mut r, Some(known)).0, State::Verified);
    // blank: said at once
    r.spi.sector(AT).fill(0xFF);
    let (s, n) = again(&mut r, Some(known));
    assert!(s == State::Missing && n <= 2, "blank: {n} passes");
}

/// Nor over the cable: raw writes are the name fonts' alone, and Ferrite's own message for a patch is refused.
#[test]
fn the_ssb_patch_cant_be_written_over_the_cable() {
    use ferrite_core_c::link::data;
    use rt880_app::ssb::{AT, LEN};
    let mut r = with_patch();
    let before = r.spi.outside();
    let mut c = Console::open(&mut r);
    for a in [AT, AT + LEN as u32 & !0xFFF] {
        let a = a.to_le_bytes();
        for p in [vec![data::ERASE, a[0], a[1], a[2], a[3]], vec![data::PROGRAM, a[0], a[1], a[2], a[3], 0]] {
            assert_eq!(c.one(&mut r, msg::DATA_WRITE, &p).status, Status::Refused as u8);
        }
    }
    assert_eq!(c.one(&mut r, msg::SSB_WRITE, &[0; 13]).status, Status::Refused as u8);
    assert_eq!(r.spi.outside(), before);
}

/// The radio's own patch passes: only with a backup of your own radio's SPI flash (4 MB) named in RT880_SPI. The patch is never
/// in this repository, nor any byte of it here.
#[test]
fn the_radios_own_ssb_patch_passes() {
    use rt880_app::ssb::{State, AT, LEN};
    let Some(dump) = std::env::var_os("RT880_SPI") else { return eprintln!("skipped: no RT880_SPI") };
    let d = std::fs::read(dump).expect("RT880_SPI can be read");
    let mut r = Rt880::new();
    for a in (AT & !(SECTOR - 1)..AT + LEN as u32).step_by(SECTOR as usize) {
        r.spi.sector(a).copy_from_slice(&d[a as usize..(a + SECTOR) as usize]);
    }
    r.app.set_freq(0, 710_000);
    for t in 1..50 {
        r.app.tick(t * 10, &Live::new());
    }
    assert!(r.app.ssb_patch() == State::Verified);
}

/// HF-24: USB, LSB and CW are receive only, wherever the slot is and whatever Extend TX says.
#[test]
fn usb_lsb_and_cw_never_transmit() {
    use rt880_app::model::Item;
    let mut r = with_patch();
    r.app.set_value(Item::ExtendTx, 1);
    let a = r.app.active();
    for mode in 3..=5 {
        for f in [370_000, 710_000, 2_850_000, 14_550_000] {
            r.app.set_freq(a, f);
            r.app.set_mode(a, mode);
            assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Receive only here"), "mode {mode} on {f}");
            while r.app.pop_cmd().is_some() {}
            r.app.key(Ev::Down(Key::Ptt));
            r.app.key(Ev::Up(Key::Ptt));
            assert!(!cmds(&mut r).iter().any(|c| matches!(c, rt880_app::Cmd::Tx(true) | rt880_app::Cmd::TxEmergency)));
        }
    }
}

/// The active slot to `mhz` as typed on the keys.
fn type_mhz(r: &mut Rt880, mhz: &str) {
    for c in mhz.chars() {
        tap(r, if c == '.' { Key::Star } else { Key::Digit(c as u8 - b'0') });
    }
    tap(r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Home, "{mhz} taken");
}

/// The values an editor steps through with UP, from where it opens, once round; closed as it was.
fn choices(r: &mut Rt880, row: u8) -> Vec<u8> {
    tap(r, Key::Menu);
    tap(r, Key::Digit(row));
    let Screen::Edit(it) = r.app.screen() else { panic!("no editor at {row}") };
    let mut out = vec![r.app.value(it)];
    loop {
        tap(r, Key::Up);
        match r.app.value(it) {
            v if v == out[0] => break,
            v => out.push(v),
        }
        assert!(out.len() < 20);
    }
    tap(r, Key::Exit);
    tap(r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Home);
    out
}

/// AM below 30 MHz, the SI4732's: a frequency typed there takes a mode it has, Ferrite's steps for AM (HF-12.4) and
/// not the VHF ones, which come back with VHF; the card says it has no squelch and doesn't transmit.
#[test]
fn am_below_30_mhz_has_ferrites_steps() {
    use rt880_app::model::{Item, MODES, STEPS, STEP_F};
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 0);
    let a = r.app.active();
    r.app.set_freq(a, 14_550_000);
    r.app.set_mode(a, 0);
    r.app.set_value(Item::Step, 4);
    let steps = |r: &mut Rt880| choices(r, 6).iter().map(|&k| STEPS[k as usize]).collect::<Vec<_>>();
    let modes = |r: &mut Rt880| choices(r, 3).iter().map(|&k| MODES[k as usize]).collect::<Vec<_>>();
    let vhf = ["12.5 kHz", "25 kHz", "50 kHz", "100 kHz", "2.5 kHz", "5 kHz", "6.25 kHz", "8.33 kHz", "10 kHz"];
    assert_eq!(steps(&mut r), vhf);
    assert_eq!(modes(&mut r), ["FM", "NFM", "AM", "NAM"], "WFM only in its band");
    // HF-10: no FM below 18 MHz
    type_mhz(&mut r, "0.909");
    assert_eq!((r.app.slot(a).f, r.app.slot(a).mode), (90_900, 2));
    assert_eq!(modes(&mut r), ["AM", "NAM"]);
    assert_eq!(steps(&mut r), ["5 kHz", "9 kHz", "10 kHz", "50 kHz", "100 kHz", "1 kHz"]);
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(a).f, 91_400);
    r.app.set_value(Item::Step, STEP_F.iter().position(|&s| s == 900).unwrap() as u8);
    tap(&mut r, Key::Down);
    assert_eq!(r.app.slot(a).f, 90_500, "medium wave's 9 kHz");
    // held 6 goes round the same steps, and the entry screen has the one it takes
    assert_eq!(held(&mut r, 6), said("Step", "10 kHz"));
    tap(&mut r, Key::Digit(0));
    let mut c = Console::open(&mut r);
    assert!(readback_what(&mut c, &mut r, 3).items.iter().any(|i| matches!(i, ferrite_console_core::ui::Item::Text { s, .. } if s == "10 kHz")));
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Home);
    for to in ["50 kHz", "100 kHz", "1 kHz", "5 kHz"] {
        assert_eq!(held(&mut r, 6), said("Step", to));
    }
    // nothing to transmit with: no other side to listen on, a reversed channel's either
    r.app.set_value(Item::Offset, 2);
    hold(&mut r, Key::Alarm);
    assert!(!r.app.slot(a).reverse);
    assert_eq!(readback(&mut c, &mut r).toast.map(|p| p.head), Some("No reverse".into()));
    assert_eq!(rt880_app::Slot { reverse: true, ..r.app.slot(a) }.air(), r.app.slot(a));
    r.app.set_value(Item::Offset, 0);
    let mut c = Console::open(&mut r);
    let mut live = Live::new();
    live.rssi[a] = -61;
    r.app.tick(3_000, &live);
    assert_eq!(readback_what(&mut c, &mut r, 0).cards[a]["state"], "HF");
    let st = ferrite_console_core::state::parse(&c.one(&mut r, msg::STATE, &[]).rest).expect("a STATE record Console reads");
    assert_eq!((st.slots[a].dbm, st.slots[a].open, st.slots[a].broadcast), (Some(-61), false, false), "its signal, though no squelch opens");
    // back on VHF: AM stays (BK-A has it there), with the VHF steps
    type_mhz(&mut r, "120");
    assert_eq!(r.app.slot(a).mode, 2);
    assert_eq!(steps(&mut r).len(), vhf.len());
    r.app.set_value(Item::Step, 6);
    assert_eq!(held(&mut r, 6), said("Step", "2.5 kHz"), "not on into the ones below 30 MHz");
    // off the end of WFM's band: FM (HF-10's rule)
    type_mhz(&mut r, "108");
    assert_eq!(modes(&mut r), ["AM", "NAM", "WFM", "FM", "NFM"]);
    r.app.set_mode(a, 6);
    r.app.set_value(Item::Step, 6);
    tap(&mut r, Key::Up);
    assert_eq!((r.app.slot(a).f, r.app.slot(a).mode), (10_810_000, 0));
}

/// Ferrite's 10 and 50 kHz on VHF and UHF too, and in the scope's menu: tuned by, kept over a restart, and what an older
/// version reads of the slot (it would turn the whole record down for one) is 12.5 kHz.
#[test]
fn ten_and_fifty_khz() {
    use rt880_app::model::{Item, SCOPE_STEPS, STEPS};
    let f = 43_350_000;
    for (name, step) in [("10 kHz", 1_000), ("50 kHz", 5_000)] {
        let k = STEPS.iter().position(|&s| s == name).unwrap() as u8;
        let mut r = ready_to_talk();
        let a = r.app.active();
        r.app.set_freq(a, f);
        r.app.set_value(Item::Step, k);
        tap(&mut r, Key::Up);
        assert_eq!(r.app.slot(a).f, f + step, "{name} up");
        tap(&mut r, Key::Down);
        tap(&mut r, Key::Down);
        assert_eq!(r.app.slot(a).f, f - step, "{name} down");
        r.app.save_now();
        let mut b = [0u8; 64];
        let n = r.app.store().load_slots(&mut b);
        assert_eq!((n, b[2 + 18 * a as usize + 7] & 0x7F), (61, 4), "{name}: 12.5 kHz for an older version");
        r.restart();
        assert_eq!((r.app.slot(a).f, r.app.slot(a).step), (f - step, k), "{name} kept");
    }
    let mut r = ready_to_talk();
    assert_eq!(menu(&mut r, "0312").0, Screen::Edit(Item::ScopeStep));
    let steps = [(); 8].map(|_| {
        tap(&mut r, Key::Up);
        SCOPE_STEPS[r.app.value(Item::ScopeStep) as usize]
    });
    assert_eq!(steps, [5_000, 10_000, 500, 625, 833, 1_000, 1_250, 2_500], "from 25 kHz, round from the smallest");
}

/// USB, LSB and CW, below 30 MHz with the SSB patch only: Ferrite's rules for the modes a frequency has (HF-10), its
/// SSB steps (100 Hz to start with) and tuning by them; the card says the patch is loading.
#[test]
fn usb_lsb_and_cw_with_the_patch() {
    use rt880_app::model::{Item, MODES, STEPS};
    let names = |v: Vec<u8>, l: &[&'static str]| v.iter().map(|&k| l[k as usize]).collect::<Vec<_>>();
    let mut r = with_patch();
    r.app.set_value(Item::Light, 0);
    let a = r.app.active();
    r.app.set_freq(a, 14_550_000);
    r.app.set_mode(a, 0);
    let mut t = 10_000;
    let mut ticks = |r: &mut Rt880, live: &Live| {
        for _ in 0..60 {
            t += 10;
            r.app.tick(t, live);
        }
    };
    assert_eq!(names(choices(&mut r, 3), &MODES), ["FM", "NFM", "AM", "NAM"]);
    type_mhz(&mut r, "7.1");
    ticks(&mut r, &Live::new());
    assert_eq!(names(choices(&mut r, 3), &MODES), ["AM", "NAM", "USB", "LSB", "CW"]);
    type_mhz(&mut r, "29.6");
    assert_eq!(names(choices(&mut r, 3), &MODES), ["AM", "NAM", "USB", "LSB", "CW", "FM", "NFM"], "FM from 18 MHz");
    type_mhz(&mut r, "7.1");
    // AM on 10 kHz, which SSB has too: it starts with 100 Hz all the same; EXIT puts both back
    r.app.set_value(Item::Step, STEPS.iter().position(|&s| s == "10 kHz").unwrap() as u8);
    let to_usb = |r: &mut Rt880| {
        tap(r, Key::Menu);
        tap(r, Key::Digit(3));
        tap(r, Key::Up);
        tap(r, Key::Up);
        assert_eq!(r.app.slot(a).mode, 3);
    };
    to_usb(&mut r);
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.slot(a).mode, STEPS[r.app.value(Item::Step) as usize]), (2, "10 kHz"));
    to_usb(&mut r);
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!(r.app.screen(), Screen::Home);
    assert_eq!(names(choices(&mut r, 6), &STEPS), ["100 Hz", "500 Hz", "1 kHz", "10 kHz", "100 kHz", "10 Hz"]);
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(a).f, 710_010);
    // typed to 10 Hz, the mode kept
    type_mhz(&mut r, "14.07453");
    assert_eq!((r.app.slot(a).f, r.app.slot(a).mode), (1_407_453, 3));
    let mut c = Console::open(&mut r);
    let state = |c: &mut Console, r: &mut Rt880| readback_what(c, r, 0).cards[a]["state"].to_string();
    ticks(&mut r, &Live { loading: 40, ..Live::new() });
    assert!(state(&mut c, &mut r).contains("loading"));
    ticks(&mut r, &Live::new());
    assert!(state(&mut c, &mut r).contains("HF"));
    let st = ferrite_console_core::state::parse(&c.one(&mut r, msg::STATE, &[]).rest).unwrap();
    assert_eq!((st.slots[a].hz, st.slots[a].broadcast), (14_074_530, false)); // Console has no name for the mode here yet
    // no SSB from 30 MHz up: a frequency typed there is on FM
    type_mhz(&mut r, "50.1");
    assert_eq!(r.app.slot(a).mode, 0);
    // without the patch: not offered, and the mode it was left in says so
    let mut r = ready_to_talk();
    type_mhz(&mut r, "7.1");
    ticks(&mut r, &Live::new());
    assert_eq!(names(choices(&mut r, 3), &MODES), ["AM", "NAM"]);
    r.app.set_mode(a, 4);
    let mut c = Console::open(&mut r);
    assert!(state(&mut c, &mut r).contains("no SSB"));
}

/// FM's own things below 30 MHz: a seek ends as the slot leaves FM and none starts there, no station's name or text, and
/// the sleep timer waits: it has its whole time when FM plays again.
#[test]
fn fms_own_things_stay_on_fm() {
    use rt880_app::model::Item;
    const MIN: u32 = 60_000;
    let (mut r, t) = on_broadcast();
    let known = made_up_patch(&r.spi);
    r.app.set_ssb_known(known);
    r.app.set_value(Item::Light, 0);
    r.app.set_value(Item::FmSleep, 1); // 15 min
    let mut c = Console::open(&mut r);
    // (the name of the station just left, had the radio side not dropped it)
    let mut live = Live { sought: (1, 9350), ..quiet() };
    live.ps[2] = *b"RADIO 2 ";
    live.rt[..5].copy_from_slice(b"Hello");
    for (k, mode) in [2, 3, 4, 5].into_iter().enumerate() {
        let t = t + k as u32 * 100 * MIN;
        r.app.tick(t - 10, &quiet());
        r.app.set_freq(2, 9_850_000);
        r.app.set_mode(2, 6);
        r.app.tick(t, &quiet());
        assert!(!readback(&mut c, &mut r).bcast.is_empty());
        tap(&mut r, Key::Side2);
        assert!(r.app.seeking().is_some());
        type_mhz(&mut r, "7.1");
        r.app.set_mode(2, mode);
        assert_eq!(r.app.seeking(), None, "the moment it leaves FM");
        r.app.tick(t + 100, &live);
        assert_eq!((r.app.slot(2).f, r.app.seeking()), (710_000, None), "no landing moves it");
        let ui = readback(&mut c, &mut r);
        assert!(ui.bcast.is_empty() && !drawn(&mut r).iter().any(|s| s.contains("RADIO 2") || s.contains("Hello")));
        tap(&mut r, Key::Side2);
        assert_eq!((r.app.seeking(), r.app.screen()), (None, Screen::Home), "SIDE2 is the mode there");
        tap(&mut r, Key::Up);
        assert_eq!(r.app.seeking(), None);
        r.app.tick(t + 20 * MIN, &live);
        assert_eq!(r.app.muted(), 0, "mode {mode}: the sleep timer isn't its");
        r.app.set_freq(2, 9_850_000);
        r.app.set_mode(2, 6);
        r.app.tick(t + 20 * MIN + 10, &quiet());
        r.app.tick(t + 34 * MIN, &quiet());
        assert_eq!(r.app.muted(), 0);
        r.app.tick(t + 35 * MIN + 10, &quiet());
        assert_eq!(r.app.muted(), 4, "its whole time again on FM");
        tap(&mut r, Key::Star);
        r.app.set_freq(2, 710_000);
        r.app.set_mode(2, 2);
    }
}

/// A VFO on LSB saved as a channel is one in Console too; back on the radio the channel editor offers the modes its
/// frequency has, and Console's change to CW is taken.
#[test]
fn an_lsb_channel_goes_both_ways() {
    use ferrite_console_core::channels::{channel_from_record, channel_record, ChanView};
    let mut r = with_patch();
    let a = r.app.active();
    type_mhz(&mut r, "3.65");
    for k in 0..60 {
        r.app.tick(10_000 + 10 * k, &Live::new());
    }
    r.app.set_mode(a, 4);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::Save);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    let n = (0..100).find(|&n| r.app.store().get(n).is_some_and(|c| c.rx == 365_000)).expect("saved");
    let mut c = Console::open(&mut r);
    let records = all_records(&mut c, &mut r, what::CHANNEL, 100);
    let mut ch = channel_from_record(&records.iter().find(|x| x.0 == n).unwrap().1).unwrap();
    assert_eq!((ChanView::of(&ch).mode.as_str(), ch.rx), ("LSB", 365_000));
    ch.cfg.mode = 5;
    let a = c.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, &[(n, channel_record(&ch))]));
    assert_eq!((a.status, a.rest), (Status::Ok as u8, vec![1]));
    assert_eq!(r.app.store().get(n).unwrap().cfg.mode, 5);
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Receive only here"));
}

/// v0.86: a channel stored as WFM where the broadcast receiver doesn't go (PMR 8 was, 2026-12-24: silent, and as the active
/// slot it stopped Watch) is received in FM on its slot and in the zone watch. It stays as stored, and
/// receive only as Ferrite has WFM, until its mode is set; a WFM channel in 64-108 MHz is the broadcast receiver's as ever.
#[test]
fn a_wfm_channel_off_the_broadcast_band_is_heard_in_fm() {
    use ferrite_console_core::channels::channel_record;
    use rt880_app::model::{bk_receives, si_receives, Item};
    let mut r = three_zones();
    r.app.set_value(Item::ExtendTx, 1);
    let pmr8 = 44_609_375;
    let n = r.app.slot(2).chan.unwrap();
    let was = r.app.store().get(n).unwrap();
    assert_eq!((r.app.slot(2).f, was.cfg.mode), (pmr8, 1));
    while r.app.active() != 2 {
        tap(&mut r, Key::Exit);
    }
    assert!(rt880_app::tx_refusal(&r.app).is_none(), "{:?}", rt880_app::tx_refusal(&r.app).map(|x| x.0));
    let write = |r: &mut Rt880, rx: u32, mode: u8| {
        let mut ch = r.app.store().get(n).unwrap();
        (ch.rx, ch.cfg.mode, ch.cfg.narrow) = (rx, mode, false);
        let mut c = Console::open(r);
        let a = c.one(r, msg::WRITE_MANY, &many(what::CHANNEL, &[(n, channel_record(&ch))]));
        assert_eq!((a.status, a.rest), (Status::Ok as u8, vec![1]));
    };
    write(&mut r, pmr8, 6);
    let s = r.app.slot(2).air();
    assert_eq!((s.f, s.mode, s.chan), (pmr8, 0, Some(n)));
    assert!(bk_receives(s.f, s.mode) && !si_receives(s.f, s.mode));
    let look = (0..100).filter_map(|_| r.app.zone_next(false)).find(|(_, s)| s.f == pmr8).expect("in the zone watch").1;
    assert_eq!((look.mode, look.chan), (0, Some(n)));
    assert_eq!(r.app.store().get(n).unwrap().cfg.mode, 6, "as it was stored");
    let (h, b) = rt880_app::tx_refusal(&r.app).expect("receive only");
    assert_eq!((h, std::str::from_utf8(b.as_bytes()).unwrap()), ("Receive only", "this channel is WFM"));
    // its Mode setting, kept: the channel is FM now, and transmits as any other
    for k in [Key::Menu, Key::Digit(3), Key::Menu] {
        tap(&mut r, k);
    }
    assert_eq!((r.app.store().get(n).unwrap().cfg.mode, r.app.slot(2).mode), (0, 0));
    assert!(rt880_app::tx_refusal(&r.app).is_none());
    // the broadcast band: the SI4732's, and not the zone watch's
    r.app.key(Ev::Long(Key::Exit));
    write(&mut r, 9_820_000, 6);
    let s = r.app.slot(2);
    assert_eq!((s.f, s.mode), (9_820_000, 6));
    assert!((0..100).filter_map(|_| r.app.zone_next(false)).all(|(_, s)| s.f != 9_820_000));
    // where neither receiver goes, and AM and SSB, as stored
    write(&mut r, 70_000_000, 6);
    assert_eq!(r.app.slot(2).mode, 6);
    write(&mut r, 12_100_000, 2);
    assert_eq!(r.app.slot(2).mode, 2);
}

/// Ferrite's keys for HF, on a VFO below 30 MHz: SIDE1 its bands (HF-32; the table is checked against Ferrite's own),
/// SIDE2 the mode, SIDE1 + ▲▼ the step. A channel there, and a VFO anywhere else, keep the keys they have.
#[test]
fn hf_has_ferrites_band_mode_and_step_keys() {
    use rt880_app::model::{Item, STEPS};
    // lo, start, amateur, name: `Band::new(15_300, 27_900, 19_800, AM, false), // LW`
    let ferrite: Vec<(u32, u32, bool, &str)> = include_str!("../../../ferrite/crates/ferrite-app/src/screens/hf.rs")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Band::new(")?.split_once("), // "))
        .map(|(v, name)| {
            let v: Vec<&str> = v.split(", ").collect();
            let f = |k: usize| v[k].replace('_', "").parse::<u32>().unwrap();
            (f(0), f(2), v[4] == "true", name)
        })
        .filter(|b| b.0 < 3_000_000)
        .collect();
    assert_eq!(ferrite.len(), 18);
    let hold = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Long(k));
        r.app.key(Ev::Up(k));
    };
    let mut r = with_patch();
    r.app.set_value(Item::Light, 0);
    let a = r.app.active();
    type_mhz(&mut r, "0.153");
    let mut c = Console::open(&mut r);
    let mut t = 10_000;
    for _ in 0..60 {
        t += 10;
        r.app.tick(t, &Live::new());
    }
    let mut at = |r: &mut Rt880| {
        let name = format!("{:?}", readback_what(&mut c, r, 0).cards[a]);
        (r.app.slot(a).f, r.app.slot(a).mode, name)
    };
    // AM: the broadcast bands from long wave up, round to long wave; held, down again
    let bc: Vec<_> = ferrite.iter().filter(|b| !b.2).collect();
    for b in bc[1..].iter().chain(&bc[..1]) {
        tap(&mut r, Key::Side1);
        let (f, m, card) = at(&mut r);
        assert_eq!((f, m), (b.1, 2), "{}", b.3);
        assert!(card.contains(b.3), "{card}");
    }
    hold(&mut r, Key::Side1);
    assert_eq!(at(&mut r).0, bc.last().unwrap().1);
    // SIDE2: what the SI4732 has there, no FM (it would be another receiver's, with other keys)
    let mode = |r: &mut Rt880| {
        tap(r, Key::Side2);
        assert_eq!(r.app.screen(), Screen::Home);
        r.app.slot(a).mode
    };
    assert_eq!([0; 5].map(|_| mode(&mut r)), [7, 3, 4, 5, 2]);
    assert_eq!([0; 2].map(|_| mode(&mut r)), [7, 3]);
    // from USB: the amateur bands and CB, LSB below 10 MHz
    type_mhz(&mut r, "1.9");
    let ham: Vec<_> = ferrite.iter().filter(|b| b.2).collect();
    for b in ham[1..].iter().chain(&ham[..1]) {
        tap(&mut r, Key::Side1);
        assert_eq!((r.app.slot(a).f, r.app.slot(a).mode), (b.1, if b.1 < 1_000_000 { 4 } else { 3 }), "{}", b.3);
    }
    r.app.set_mode(a, 5);
    hold(&mut r, Key::Side1);
    assert_eq!((r.app.slot(a).f, r.app.slot(a).mode), (2_960_000, 5), "CW stays CW");
    // SIDE1 + UP, DOWN: the step, to its ends; no band key when it is let go
    let step = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(Key::Side1));
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Up(k));
        r.app.key(Ev::Short(Key::Side1));
        r.app.key(Ev::Up(Key::Side1));
        STEPS[r.app.value(Item::Step) as usize]
    };
    assert_eq!([0; 5].map(|_| step(&mut r, Key::Up)), ["500 Hz", "1 kHz", "10 kHz", "100 kHz", "100 kHz"]);
    assert_eq!([0; 6].map(|_| step(&mut r, Key::Down)), ["10 kHz", "1 kHz", "500 Hz", "100 Hz", "10 Hz", "10 Hz"]);
    assert_eq!(r.app.slot(a).f, 2_960_000);
    assert_eq!(r.app.monitor(), 0);
    // off home, nothing to monitor; on VHF the keys are what they were
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Side1);
    assert_eq!((r.app.monitor(), r.app.slot(a).f), (0, 2_960_000));
    tap(&mut r, Key::Exit);
    type_mhz(&mut r, "145.5");
    tap(&mut r, Key::Side1);
    assert_eq!((r.app.monitor(), r.app.slot(a).f), (1 << a, 14_550_000));
    tap(&mut r, Key::Side1);
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    // without the patch an amateur band is AM
    let mut r = ready_to_talk();
    type_mhz(&mut r, "7.1");
    tap(&mut r, Key::Side1);
    assert_eq!((r.app.slot(a).f, r.app.slot(a).mode), (1_013_600, 2));
}

/// Status says whether the SSB patch is there.
#[test]
fn status_says_the_ssb_patch() {
    use ferrite_console_core::ui::Item;
    let _t = theme_lock();
    let mut r = with_patch();
    let mut c = Console::open(&mut r);
    for k in [Key::Menu, Key::Digit(0), Key::Digit(9)] {
        tap(&mut r, k);
    }
    r.app.tick(9_990, &Live::new()); // (its row on System asks already)
    assert_eq!(readback(&mut c, &mut r).rows[5].value, "Checking");
    tap(&mut r, Key::Digit(6));
    let mut says = |r: &mut Rt880, what: &str| readback_what(&mut c, r, 3).items.iter().any(|i| matches!(i, Item::Text { s, .. } if s == what));
    assert!(says(&mut r, "SSB patch") && says(&mut r, "Checking"));
    for t in 1..60 {
        r.app.tick(10_000 + t * 10, &Live::new());
    }
    assert!(says(&mut r, "Verified"));
}

/// TX-21: Busy lock in the menu is the VFO's and what a channel saved from it starts with; a channel has its own.
#[test]
fn busy_lock_is_the_channels_own() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    let a = r.app.active();
    let mut on_air = Live::new();
    on_air.rx[a] = true;
    let mut t = 3_000;
    let mut refused = |r: &mut Rt880| {
        t += 1_000;
        r.app.tick(t, &on_air);
        rt880_app::tx_refusal(&r.app).map(|x| x.0)
    };
    let mut c = r.app.store().get(0).unwrap();
    (c.rx, c.flags, c.cfg.mode, c.cfg.offset, c.cfg.split) = (14_550_000, 0, 1, 0, false);
    for (menu, own) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        r.app.set_value(Item::BusyLock, menu);
        r.app.set_freq(a, 14_550_000);
        assert_eq!(refused(&mut r), (menu == 1).then_some("Busy"), "the VFO: the menu's {menu}");
        c.cfg.busy = own;
        r.app.store_mut().put(c).unwrap();
        let mut con = Console::open(&mut r);
        assert_eq!(con.one(&mut r, msg::TUNE, &[a as u8, ferrite_core_c::link::tune::CHANNEL, 0, 0]).status, 0);
        assert_eq!(refused(&mut r), (own == 1).then_some("Busy"), "the channel's own {own}, the menu's {menu}");
    }
    // saved from the VFO
    r.app.set_freq(a, 14_550_000);
    let had: Vec<u16> = r.app.store().nums().collect();
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::Save);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    let new = r.app.store().nums().find(|n| !had.contains(n)).expect("saved");
    assert_eq!(r.app.store().get(new).unwrap().cfg.busy, 1);
}

/// Status says the cable's rate as it is.
#[test]
fn status_says_the_cables_rate() {
    use ferrite_console_core::ui::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    r.app.tick(1_000, &Live::new());
    let mut c = Console::open(&mut r);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(0));
    tap(&mut r, Key::Digit(0));
    assert_eq!(r.app.screen(), Screen::Status);
    let link = |c: &mut Console, r: &mut Rt880| {
        let ui = readback_what(c, r, 3);
        ui.items.iter().find_map(|i| match i { Item::Text { s, .. } if s.starts_with("Cable") => Some(s.clone()), _ => None }).expect("the Link row")
    };
    assert_eq!(link(&mut c, &mut r), "Cable \u{b7} 115200");
    assert_eq!(c.one(&mut r, msg::BAUD, &230_400u32.to_le_bytes()).status, 0);
    assert_eq!(link(&mut c, &mut r), "Cable \u{b7} 230400");
}

// ---- Priority channels in a scan (SCAN-12) ----

/// The receiver as the radio side drives it for a scan: on the slot, or on the scan's look at a priority channel; a
/// signal is told 45 ms after a retune, none after 70 (a carrier without its tone: after a second). It notes where it
/// was from when on.
struct Ear {
    t: u32,
    on: (u32, u16),
    at: u32,
    been: Vec<(u32, u32)>,
}

impl Ear {
    fn new(t: u32) -> Ear {
        Ear { t, on: (0, 0), at: 0, been: vec![] }
    }

    /// For `ms`, the main loop every 5 ms, with signals (frequency, the tone they send) on the air.
    fn run(&mut self, r: &mut Rt880, ms: u32, air: &[(u32, u16)]) {
        let a = r.app.active();
        let end = self.t + ms;
        while self.t < end {
            let s = r.app.scan_look().unwrap_or(r.app.slot(a).air());
            if (s.f, s.rx_tone) != self.on {
                (self.on, self.at) = ((s.f, s.rx_tone), self.t);
                self.been.push((self.t, s.f));
            }
            let there = air.iter().filter(|x| x.0 == s.f);
            let (carrier, tone) = there.fold((false, false), |(_, t), x| (true, t || s.rx_tone == 0 || s.rx_tone == x.1));
            let heard = match self.t - self.at {
                0..45 => None,
                _ if tone => Some(true),
                0..70 => None,
                70..1000 if carrier => None,
                _ => Some(false),
            };
            let mut l = Live { heard: heard.map(|h| (s.f, s.rx_tone, h)), ..Live::new() };
            l.rx[a] = heard == Some(true);
            r.app.tick(self.t, &l);
            cmds(r);
            self.t += 5;
        }
    }

    /// Up to its next look at a priority channel (one there is within 3 s).
    fn to_look(&mut self, r: &mut Rt880, air: &[(u32, u16)]) -> u32 {
        for _ in 0..600 {
            self.run(r, 5, air);
            if let Some(l) = r.app.scan_look() {
                return l.f;
            }
        }
        panic!("no look: {:?}", self.been);
    }

    /// When it went to `f`, and for how long each time.
    fn visits(&self, f: u32) -> Vec<(u32, u32)> {
        self.been.iter().zip(self.been.iter().skip(1).map(|x| x.0).chain([self.t])).filter(|(x, _)| x.1 == f).map(|(x, end)| (x.0, end - x.0)).collect()
    }
}

/// PMR's 16 channels scanned on C, the zone's priority channels its own fifth and Fairway's Radio, its tenth flagged.
const PMR5: u32 = 44_605_625;
const PMR10: u32 = 44_611_875;
const RADIO: u32 = 44_900_000;

fn pmr_scan() -> (Rt880, Ear) {
    let mut r = three_zones();
    let mut cfg = rt880_app::store::ZONE_CFG;
    let st = r.app.store_mut();
    let first = st.in_zone(2).next().unwrap().num;
    cfg.pri = [Some(first + 4), Some(0)];
    st.put_zone(2, b"PMR", cfg).unwrap();
    let mut c = st.get(first + 9).unwrap();
    c.set_scan(2);
    st.put(c).unwrap();
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.active(), 2);
    tap(&mut r, Key::Side2);
    assert_eq!(r.app.screen(), Screen::Scan);
    (r, Ear::new(20_000))
}

/// Between a scan's steps the receiver goes to the priority channels every 2 s (Ferrite's default), in Ferrite's order,
/// and the steps go on where they were; the slot itself never leaves them. MENU 0 1 3: another time, or Off.
#[test]
fn a_scan_looks_at_its_priority_channels() {
    use rt880_app::model::Item;
    let (mut r, mut ear) = pmr_scan();
    let pmr = |k: u32| 44_600_625 + 1250 * k;
    ear.run(&mut r, 10_000, &[]);
    let looks: Vec<u32> = ear.visits(RADIO).iter().map(|x| x.0).collect();
    assert_eq!(looks.len(), 4, "{looks:?}");
    assert!(looks.windows(2).all(|w| (2_000..2_200).contains(&(w[1] - w[0]))), "{looks:?}");
    // round a look: the zone's own fifth, Radio, the flagged tenth, then the next step
    let i = ear.been.iter().position(|x| x.1 == RADIO).unwrap();
    let f: Vec<u32> = ear.been[i - 2..i + 3].iter().map(|x| x.1).collect();
    assert_eq!((f[1], f[3]), (PMR5, PMR10));
    let next = (f[0] - pmr(0)) / 1250 + 1;
    assert_eq!(f[4], pmr(next % 16), "the step after the one before the look: {f:?}");
    // the slot (what PTT, the card and Console go by) stays on the steps
    while ear.to_look(&mut r, &[]) != RADIO {}
    assert!(r.app.slot(2).chan.is_some_and(|n| n > 40), "{:?}", r.app.slot(2).chan);

    r.app.set_value(Item::Priority, 5);
    ear.been.clear();
    ear.run(&mut r, 14_000, &[]);
    let looks: Vec<u32> = ear.visits(RADIO).iter().map(|x| x.0).collect();
    assert!(looks.len() >= 2 && looks.windows(2).all(|w| (5_000..5_200).contains(&(w[1] - w[0]))), "{looks:?}");
    r.app.set_value(Item::Priority, 0);
    ear.run(&mut r, 100, &[]);
    ear.been.clear();
    ear.run(&mut r, 12_000, &[]);
    assert_eq!(ear.visits(RADIO), [], "Off");
}

/// During a call the looks go on (Ferrite's SCAN-12, "from a step or a hit"), each a short gap. A signal on a priority channel takes the scan there. PTT during a look is the call's channel's.
#[test]
fn a_priority_channel_interrupts_a_call() {
    let (mut r, mut ear) = pmr_scan();
    let call = (44_616_875, 0); // PMR 14
    ear.run(&mut r, 3_000, &[call]);
    assert_eq!(r.app.slot(2).f, call.0);
    ear.been.clear();
    ear.run(&mut r, 20_000, &[call]);
    assert_eq!(r.app.slot(2).f, call.0, "still on the call");
    let away: u32 = [PMR5, RADIO, PMR10].iter().flat_map(|&f| ear.visits(f)).map(|x| x.1).sum();
    let gaps = ear.visits(RADIO).len();
    assert!((9..=10).contains(&gaps) && away <= gaps as u32 * 3 * 80, "{gaps} gaps, {away} ms away");
    // PTT in the middle of a look
    ear.to_look(&mut r, &[call]);
    assert_eq!(r.app.slot(2).f, call.0);
    // Radio comes up: there at the next look, and it stays with it
    ear.run(&mut r, 2_300, &[call, (RADIO, 0)]);
    assert_eq!((r.app.slot(2).f, r.app.slot(2).chan), (RADIO, Some(0)));
    ear.run(&mut r, 1_000, &[call, (RADIO, 0)]);
    assert_eq!((r.app.slot(2).f, r.app.scan_look()), (RADIO, None));
    let ui = readback(&mut Console::open(&mut r), &mut r);
    assert_eq!((ui.cards[0]["head"].as_str(), ui.cards[0]["state"].as_str()), (Some("001 \u{b7} Fairway"), Some("RX")));
    // stopped there: it is the slot's
    tap(&mut r, Key::Side2);
    assert_eq!((r.app.screen(), r.app.slot(2).chan, r.app.scanning()), (Screen::Home, Some(0), false));
}

/// A look ends with the scan, and with the scan held: the receiver is back on the slot. PTT meanwhile keys the call's
/// channel, never the one looked at.
#[test]
fn a_priority_look_ends_with_the_scan() {
    let looking = |call: &[(u32, u16)]| {
        let (mut r, mut ear) = pmr_scan();
        ear.run(&mut r, 3_000, call);
        ear.to_look(&mut r, call);
        r
    };
    let call = [(44_616_875, 0)];
    let mut r = looking(&call);
    hold(&mut r, Key::Menu);
    assert_eq!((r.app.scan_look(), r.app.slot(2).f), (None, call[0].0), "held");
    let mut r = looking(&call);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!((r.app.scan_look(), r.app.slot(2).f, r.app.scanning()), (None, call[0].0, false), "PTT");
    let mut r = looking(&call);
    tap(&mut r, Key::Up);
    assert_eq!((r.app.scan_look(), r.app.slot(2).f), (None, call[0].0 + 1250), "on");
    let mut r = looking(&[]);
    tap(&mut r, Key::Side2);
    assert_eq!((r.app.scan_look(), r.app.slot(2).chan), (None, Some(48)), "back where it started");
}

/// What isn't looked at: the channel the scan is on and those after it (Ferrite's order), one of the zone's marked Skip, one
/// BK-A can't hear, one gone. A carrier without its tone on a priority channel costs a call half a second at the most.
#[test]
fn priority_channels_left_out() {
    let (mut r, mut ear) = pmr_scan();
    // on the first of them: no gap at all
    ear.run(&mut r, 3_000, &[(PMR5, 0)]);
    ear.been.clear();
    ear.run(&mut r, 10_000, &[(PMR5, 0)]);
    assert_eq!(ear.been, []);
    tap(&mut r, Key::Side2);
    // its Skip flag
    let st = r.app.store_mut();
    let mut c = st.get(45).unwrap();
    c.set_scan(1);
    st.put(c).unwrap();
    // Radio on broadcast FM's band and mode: the SI4732's
    let mut c = st.get(0).unwrap();
    (c.rx, c.cfg.mode) = (9_850_000, 6);
    st.put(c).unwrap();
    // the flagged one toned
    let mut c = st.get(50).unwrap();
    c.cfg.rx_tone = 885;
    st.put(c).unwrap();
    tap(&mut r, Key::Side2);
    let call = (44_616_875, 0);
    ear.run(&mut r, 4_000, &[call]);
    ear.been.clear();
    ear.run(&mut r, 10_000, &[call, (PMR10, 670)]);
    assert_eq!((ear.visits(PMR5), ear.visits(9_850_000)), (vec![], vec![]));
    let v = ear.visits(PMR10);
    assert!(v.len() >= 4 && v.iter().all(|x| x.1 <= 460), "{v:?}");
    ear.run(&mut r, 2_600, &[call, (PMR10, 885)]);
    assert_eq!(r.app.slot(2).chan, Some(50), "with its tone it is heard");
}

// ---- A zone's own resume rule and Dwell (SCAN-5) ----

/// How long the scan of `pmr_scan` stays on PMR 14 after a call of 4 s there ends, up to 15 s (None: still there).
fn stays_after(r: &mut Rt880, ear: &mut Ear) -> Option<u32> {
    let call = [(44_616_875, 0)];
    ear.run(r, 3_000, &call);
    let there = |r: &Rt880| r.app.slot(2).f == call[0].0;
    assert!(there(r));
    ear.run(r, 4_000, &call);
    assert!(there(r), "for as long as the call goes");
    (1..=300).find(|_| {
        ear.run(r, 50, &[]);
        !there(r)
    }).map(|k| k * 50)
}

/// The radio's resume rule, each as Console writes it and Ferrite runs it: the time counts from the end of the call, a
/// signal back in it starts it again. (It had counted from the hit: a call longer than 5 s was left.)
#[test]
fn the_resume_time_counts_from_the_end_of_the_call() {
    for (code, want) in [(1, Some(1_000)), (5, Some(5_000)), (10, Some(10_000)), (11, Some(2_000)), (12, None)] {
        let (mut r, mut ear) = pmr_scan();
        let mut con = Console::open(&mut r);
        let mut s = ferrite_app_c::settings::Settings::DEFAULT;
        (s.scan_resume, s.scan_prio) = (code, 0);
        write_settings(&mut r, &mut con, &s);
        assert_eq!(r.app.value(rt880_app::Item::Resume), code - 1);
        let got = stays_after(&mut r, &mut ear);
        match want {
            Some(ms) => assert!(got.is_some_and(|g| (ms - 50..=ms + 50).contains(&g)), "{code}: {got:?}"),
            None => assert_eq!(got, None, "{code}"),
        }
    }
    // over and back within the time: with it still
    let (mut r, mut ear) = pmr_scan();
    r.app.set_value(rt880_app::Item::Priority, 0);
    let call = [(44_616_875, 0)];
    ear.run(&mut r, 3_000, &call);
    for _ in 0..3 {
        ear.run(&mut r, 4_000, &[]);
        ear.run(&mut r, 1_000, &call);
        assert_eq!(r.app.slot(2).f, call[0].0);
    }
    ear.run(&mut r, 5_200, &[]);
    assert_ne!(r.app.slot(2).f, call[0].0);
}

/// A zone's own rule counts before the radio's, and its Dwell before the rule's time, as Console writes them to the
/// zone; Global and Radio (and a Dwell of 0, as this firmware's first zones have it) are the radio's.
#[test]
fn a_zones_own_resume_and_dwell() {
    // the radio's code, the zone's, its Dwell; how long it stays
    for (radio, own, dwell, want) in [
        (12, 2, 255, Some(2_000)),
        (3, 12, 255, None),
        (3, 0, 255, Some(3_000)),
        (3, 0, 0, Some(3_000)),
        (11, 0, 4, Some(4_000)),
        (3, 7, 1, Some(1_000)),
        (3, 12, 1, None),
    ] {
        let (mut r, mut ear) = pmr_scan();
        tap(&mut r, Key::Side2);
        r.app.set_value(rt880_app::Item::Resume, radio - 1);
        r.app.set_value(rt880_app::Item::Priority, 0);
        let mut con = Console::open(&mut r);
        let mut rec = all_records(&mut con, &mut r, what::ZONE, 3)[2].1.clone();
        (rec[19], rec[20]) = (own, dwell);
        assert_eq!((decode_zone(&rec).1.resume, decode_zone(&rec).1.dwell), (own, dwell));
        assert_eq!(con.one(&mut r, msg::WRITE_MANY, &many(what::ZONE, &[(2, rec)])).status, 0);
        tap(&mut r, Key::Side2);
        let got = stays_after(&mut r, &mut ear);
        match want {
            Some(ms) => assert!(got.is_some_and(|g| (ms - 50..=ms + 50).contains(&g)), "{radio} {own} {dwell}: {got:?}"),
            None => assert_eq!(got, None, "{radio} {own} {dwell}"),
        }
    }
    // a zone this firmware makes is Radio in Console, not 0 (which Console won't write back)
    let mut r = Rt880::new();
    let mut con = Console::open(&mut r);
    assert_eq!(decode_zone(&all_records(&mut con, &mut r, what::ZONE, 1)[0].1).1.dwell, 255);
}

/// The looks at the priority channels are no quiet: with a carrier of another tone on all three, 1.3 s away each time, a
/// call with a resume of 1 s is kept.
#[test]
fn priority_looks_are_no_quiet() {
    let (mut r, mut ear) = pmr_scan();
    tap(&mut r, Key::Side2);
    let st = r.app.store_mut();
    for n in [0, 45, 50] {
        let mut c = st.get(n).unwrap();
        c.cfg.rx_tone = 885;
        st.put(c).unwrap();
    }
    r.app.set_value(rt880_app::Item::Resume, 0);
    tap(&mut r, Key::Side2);
    let call = (44_616_875, 0);
    let air = [call, (PMR5, 670), (PMR10, 670), (RADIO, 670)];
    ear.run(&mut r, 6_000, &air);
    assert_eq!(r.app.slot(2).f, call.0);
    ear.been.clear();
    ear.run(&mut r, 20_000, &air);
    assert_eq!(r.app.slot(2).f, call.0);
    assert!(ear.visits(RADIO).len() >= 5, "{:?}", ear.been);
    assert!(ear.been.iter().all(|x| [call.0, PMR5, PMR10, RADIO].contains(&x.1)), "never on: {:?}", ear.been);
}

/// v0.65 and before kept Resume as one of three; the record beside it has Ferrite's code, and that is what counts.
#[test]
fn an_older_versions_resume_is_kept() {
    for (old, code) in [(0u8, 5u8), (1, 11), (2, 12)] {
        let mut r = Rt880::new();
        let (mut s, mut vals) = (ferrite_app_c::settings::Settings::DEFAULT, [0u8; rt880_app::model::ITEMS]);
        r.app.store().load_settings(&mut s, &mut vals);
        (s.scan_resume, vals[rt880_app::Item::Resume as usize]) = (code, old);
        r.app.store_mut().save_settings(&s, &vals).unwrap();
        r.restart();
        assert_eq!(r.app.value(rt880_app::Item::Resume), code - 1);
    }
}

// ---- The home channel and the digits held (KEY-11) ----

/// A digit held on home, and the popup it left.
fn held(r: &mut Rt880, d: u8) -> Option<(String, String)> {
    r.app.tick(r.app.last_input() + 3_000, &Live::new()); // the one before is gone
    for ev in [Ev::Down, Ev::Long, Ev::Up] {
        r.app.key(ev(Key::Digit(d)));
    }
    let mut c = Console::open(r);
    readback(&mut c, r).popup.map(|p| (p.head, p.body))
}

fn said(head: &str, body: &str) -> Option<(String, String)> {
    Some((head.into(), body.into()))
}

/// The settings as they are in the flash.
fn stored(r: &mut Rt880) -> ferrite_app_c::settings::Settings {
    let (mut s, mut vals) = (ferrite_app_c::settings::Settings::DEFAULT, [0u8; rt880_app::model::ITEMS]);
    r.app.save_now();
    r.app.store().load_settings(&mut s, &mut vals);
    s
}

/// Hold 0 (CHAN-19): the active slot to the home channel Console set, from a channel, a VFO or a scan; a start goes to no
/// home channel; one deleted is none (CHAN-18).
#[test]
fn hold_0_goes_to_the_home_channel() {
    let mut r = three_zones();
    assert_eq!(held(&mut r, 0), said("No home channel", "channel editor"));
    assert_eq!(r.app.slot(0).chan, Some(0));
    let mut con = Console::open(&mut r);
    let mut s = stored(&mut r);
    s.home_ch = Some(50);
    write_settings(&mut r, &mut con, &s);
    assert_eq!(held(&mut r, 0), said("Home channel", "CH 051"));
    assert_eq!(r.app.slot(0).chan, Some(50));
    assert_eq!([1, 2].map(|s| r.app.slot(s).chan), [Some(7), Some(48)], "the other slots stay");
    // from its VFO
    r.app.key(Ev::Long(Key::Star));
    assert_eq!(r.app.slot(0).chan, None);
    held(&mut r, 0);
    assert_eq!(r.app.slot(0).chan, Some(50));
    // from a scan, left running at home: it ends, and nothing goes back to where it started
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Side2);
    tap(&mut r, Key::Exit);
    assert!(r.app.scanning() && r.app.screen() == Screen::Home);
    held(&mut r, 0);
    assert!(!r.app.scanning());
    r.app.tick(r.app.last_input() + 3_000, &Live::new());
    assert_eq!(r.app.slot(1).chan, Some(50));
    // a start: the slots as they were
    for _ in 0..2 {
        tap(&mut r, Key::Up);
        r.app.tick(r.app.last_input() + 3_000, &Live::new());
    }
    let was = [0, 1, 2].map(|s| r.app.slot(s).chan);
    assert_ne!(was[1], Some(50));
    r.app.save_now();
    r.restart();
    assert_eq!([0, 1, 2].map(|s| r.app.slot(s).chan), was);
    assert_eq!(stored(&mut r).home_ch, Some(50));
    // deleted by Console, one or many: none
    for many_del in [false, true] {
        let mut con = Console::open(&mut r);
        s.home_ch = Some(if many_del { 51 } else { 50 });
        write_settings(&mut r, &mut con, &s);
        let st = if many_del {
            con.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, &[(51, vec![])])).status
        } else {
            con.one(&mut r, msg::DELETE, &[what::CHANNEL, 50, 0]).status
        };
        assert_eq!(st, 0);
        assert_eq!(stored(&mut r).home_ch, None);
        assert_eq!(held(&mut r, 0), said("No home channel", "channel editor"));
    }
}

/// The channel editor's Home cell sets it and takes it away, and a channel given another number keeps it (CHAN-18).
#[test]
fn the_channel_editor_sets_the_home_channel() {
    let mut r = three_zones();
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::ChEdit);
    for _ in 0..20 {
        r.app.key(Ev::Down(Key::Down)); // to the last cell
    }
    tap(&mut r, Key::Menu);
    assert_eq!(stored(&mut r).home_ch, Some(0));
    // Number, two cells before: the next free one
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Menu);
    let n = r.app.slot(0).chan.unwrap();
    assert_ne!(n, 0);
    assert_eq!(stored(&mut r).home_ch, Some(n), "carried along");
    // * puts the number back, and home with it
    tap(&mut r, Key::Star);
    assert_eq!((r.app.slot(0).chan, stored(&mut r).home_ch), (Some(0), Some(0)));
    r.app.key(Ev::Down(Key::Down));
    r.app.key(Ev::Down(Key::Down));
    for k in [Key::Menu, Key::Menu, Key::Hash] {
        let on = stored(&mut r).home_ch.is_some();
        tap(&mut r, k);
        assert_eq!(stored(&mut r).home_ch, (!on).then_some(0), "{k:?}");
    }
    tap(&mut r, Key::Hash); // # is the default, No, not the other one
    assert_eq!(stored(&mut r).home_ch, None);
}

/// The other digits held, Ferrite's: 2 power, 3 squelch, 4 the watch, 5 tones, 6 step, 7 shift, 8 offset, 9 copy. A press
/// types as before, and hold 1 is the scope, with nothing over it.
#[test]
fn digits_held_are_ferrites_shortcuts() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = three_zones(); // A on a channel, Watch on Zones
    // 2: the next power, into the channel too; where PTT can't transmit, why
    r.app.set_value(Item::ExtendTx, 1); // 449.0 is outside the UK's 70 cm
    let p = r.app.slot(0).power;
    assert_eq!(held(&mut r, 2), said("TX power", rt880_app::model::POWER[(p as usize + 1) % 3]));
    assert_eq!(r.app.slot(0).power, (p + 1) % 3);
    assert_eq!(r.app.store().get(0).unwrap().cfg.power, (p + 1) % 3);
    r.app.set_value(Item::ExtendTx, 0);
    assert_eq!(held(&mut r, 2), said("No TX", "Out of band"));
    assert_eq!(r.app.slot(0).power, (p + 1) % 3);
    r.app.set_value(Item::ExtendTx, 1);
    // 3: the squelch's editor, MENU keeps it and is back home
    let q = r.app.slot(0).sq;
    assert_eq!(held(&mut r, 3), None);
    assert_eq!(r.app.screen(), Screen::Edit(Item::Squelch));
    let mut c = Console::open(&mut r);
    let ui = readback_what(&mut c, &mut r, 3);
    for want in ["1 Squelch", "TX power"] {
        assert!(ui.items.iter().any(|i| matches!(i, ferrite_console_core::ui::Item::Text { s, .. } if s == want)), "{want}: as from the Quick menu");
    }
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(0).sq), (Screen::Home, q + 1));
    // 4: off, and back as it was
    for (w, name) in [(3, "Zones"), (1, "A+B")] {
        r.app.set_value(Item::Watch, w);
        assert_eq!(held(&mut r, 4), said("Watch", "off"));
        assert_eq!(r.app.value(Item::Watch), 0);
        assert_eq!(held(&mut r, 4), said("Watch", name));
        assert_eq!(r.app.value(Item::Watch), w);
    }
    // 5: the tone picker
    held(&mut r, 5);
    assert_eq!(r.app.screen(), Screen::Tones);
    tap(&mut r, Key::Exit);
    // 6: a VFO's
    let step = r.app.slot(0).step;
    assert_eq!(held(&mut r, 6), said("Step", "VFO only"));
    assert_eq!(r.app.slot(0).step, step);
    // 7: the shift's editor
    held(&mut r, 7);
    assert_eq!(r.app.screen(), Screen::Edit(Item::Offset));
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.slot(0).offset), (Screen::Home, 0));
    // 9: the channel to the VFO
    let f = r.app.slot(0).f;
    held(&mut r, 9);
    assert_eq!((r.app.slot(0).chan, r.app.slot(0).f), (None, f));
    // 6 and 9 on a VFO: the next step, the save form
    let want = (step + 1) % rt880_app::model::STEPS.len() as u8;
    assert_eq!(held(&mut r, 6), said("Step", rt880_app::model::STEPS[want as usize]));
    assert_eq!(r.app.slot(0).step, want);
    held(&mut r, 9);
    assert_eq!(r.app.screen(), Screen::Save);
    tap(&mut r, Key::Exit);
    // 1 and the presses: as they were
    assert_eq!(held(&mut r, 1), None);
    assert_eq!(r.app.screen(), Screen::Scope);
    r.app.key(Ev::Long(Key::Exit));
    while r.app.screen() != Screen::Home {
        tap(&mut r, Key::Exit);
    }
    tap(&mut r, Key::Digit(4));
    assert_eq!(r.app.screen(), Screen::Entry);
}

/// Hold 8 (VFO-26): the offset typed, UP above and DOWN below, kept in the channel; 10 kHz to 100 MHz.
#[test]
fn hold_8_types_the_offset() {
    let mut r = three_zones();
    let amount = |r: &mut Rt880, dir: Key, typed_: &str| {
        held(r, 8);
        assert_eq!(r.app.screen(), Screen::Entry);
        tap(r, dir);
        for c in typed_.chars() {
            tap(r, if c == '*' { Key::Star } else { Key::Digit(c as u8 - b'0') });
        }
        tap(r, Key::Menu);
        (r.app.slot(0).offset, r.app.store().get(0).unwrap().cfg.offset)
    };
    assert_eq!(amount(&mut r, Key::Up, "7*6"), (760_000, 760_000));
    assert_eq!(r.app.screen(), Screen::Home);
    assert_eq!(amount(&mut r, Key::Down, "1*6"), (-160_000, -160_000));
    // too small: said, the digits still there
    assert_eq!(amount(&mut r, Key::Up, "0*005"), (-160_000, -160_000));
    assert_eq!(r.app.screen(), Screen::Entry);
    r.app.key(Ev::Long(Key::Exit));
    // without UP or DOWN it goes the way it went; on 2 m without one, the band's usual way
    held(&mut r, 8);
    typed(&mut r, "2");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(0).offset, -200_000);
    held(&mut r, 9);
    r.app.set_freq(0, 14_560_000);
    r.app.set_value(rt880_app::model::Item::Offset, 0);
    assert_eq!(r.app.slot(0).offset, 0);
    held(&mut r, 8);
    typed(&mut r, "0");
    tap(&mut r, Key::Star);
    typed(&mut r, "6");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.slot(0).offset, -60_000);
    // nothing typed: nothing changed
    held(&mut r, 8);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(0).offset), (Screen::Home, -60_000));
}

/// In a scan 8 and 9 wait for a hit, and 9 then keeps it. On the scan screen # marks the channel Skip for good, \* only
/// leaves it.
#[test]
fn a_scans_hit_is_kept_or_skipped_for_good() {
    let call = [(44_616_875, 0)];
    let there = |r: &Rt880| r.app.slot(2).f == call[0].0;
    let skipped = |r: &Rt880| r.app.store().nums().filter(|&n| r.app.store().get(n).unwrap().scan() == 1).collect::<Vec<_>>();
    // no hit yet
    let (mut r, mut ear) = pmr_scan();
    r.app.set_value(rt880_app::Item::Priority, 0);
    ear.run(&mut r, 1_000, &[]);
    tap(&mut r, Key::Hash);
    assert!(skipped(&r).is_empty());
    tap(&mut r, Key::Exit);
    for d in [8, 9] {
        for ev in [Ev::Down, Ev::Long, Ev::Up] {
            r.app.key(ev(Key::Digit(d)));
        }
        assert!(r.app.scanning() && r.app.screen() == Screen::Home, "hold {d}");
    }
    // on one: 9 to the VFO, there
    ear.run(&mut r, 3_000, &call);
    assert!(there(&r));
    for ev in [Ev::Down, Ev::Long, Ev::Up] {
        r.app.key(ev(Key::Digit(9)));
    }
    assert_eq!((r.app.scanning(), r.app.slot(2).chan, r.app.slot(2).f), (false, None, call[0].0));
    // # : never again, whatever is on it; the scan goes on
    let (mut r, mut ear) = pmr_scan();
    r.app.set_value(rt880_app::Item::Priority, 0);
    ear.run(&mut r, 3_000, &call);
    let n = r.app.slot(2).chan.unwrap();
    assert!(there(&r));
    tap(&mut r, Key::Star);
    assert!(!there(&r));
    assert!(skipped(&r).is_empty());
    // SCAN-11: this scan doesn't stop there again, until the skip list (0 1 5) lets it back in
    ear.run(&mut r, 3_000, &call);
    assert!(!there(&r), "* for this scan");
    menu(&mut r, "015");
    assert_eq!(r.app.screen(), Screen::Skips);
    tap(&mut r, Key::Menu);
    ear.t = r.app.last_input() + 100;
    ear.run(&mut r, 3_000, &call);
    assert!(there(&r), "let back in");
    // (from home, where # is home's: another scan, on its screen)
    while r.app.screen() != Screen::Home {
        tap(&mut r, Key::Exit);
    }
    tap(&mut r, Key::Side2);
    tap(&mut r, Key::Side2);
    assert_eq!((r.app.scanning(), r.app.screen()), (true, Screen::Scan));
    ear.run(&mut r, 3_000, &[]);
    ear.run(&mut r, 3_000, &call);
    assert!(there(&r));
    let mut c = r.app.store().get(n).unwrap();
    c.set_scan(2);
    r.app.store_mut().put(c).unwrap();
    tap(&mut r, Key::Hash);
    assert_eq!(skipped(&r), [n]);
    ear.been.clear();
    ear.run(&mut r, 10_000, &call);
    assert!(r.app.scanning() && ear.been.len() > 50);
    assert!(ear.visits(call[0].0).is_empty(), "{:?}", ear.been);
}

/// Hold 6 on a broadcast's VFO steps what UP and DOWN tune it by there: the FM step.
#[test]
fn hold_6_on_a_broadcast_is_the_fm_step() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let (mut r, _) = on_broadcast();
    let a = r.app.active();
    let (fm, step) = (r.app.value(Item::FmStep), r.app.slot(a).step);
    assert_eq!(held(&mut r, 6), said("Step", rt880_app::model::FM_STEP_LIST[(fm as usize + 1) % 3]));
    assert_eq!((r.app.value(Item::FmStep), r.app.slot(a).step), ((fm + 1) % 3, step));
}

/// The keys' page scrolls to the digits held; MENU 0 0 is Status, as Ferrite's.
#[test]
fn the_keys_page_has_the_digits_held() {
    use ferrite_console_core::ui::Item;
    let _t = theme_lock();
    let mut r = three_zones();
    let mut c = Console::open(&mut r);
    let mut texts = |r: &mut Rt880| -> Vec<String> {
        readback_what(&mut c, r, 3).items.into_iter().filter_map(|i| match i { Item::Text { s, .. } => Some(s), _ => None }).collect()
    };
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::Help);
    let top = texts(&mut r);
    assert!(top.iter().any(|t| t == "Next slot") && !top.iter().any(|t| t == "Hold 9"), "{top:?}");
    for _ in 0..30 {
        r.app.key(Ev::Down(Key::Down));
    }
    let end = texts(&mut r);
    for want in ["0-9", "Hold 9", "Copy VFO/channel"] {
        assert!(end.iter().any(|t| t == want), "{want}: {end:?}");
    }
    // then the HF keys, and the scan's
    for _ in 0..4 {
        r.app.key(Ev::Down(Key::Down));
    }
    let end = texts(&mut r);
    for want in ["HF: SIDE1", "Next band", "HF: hold SIDE1", "Band before", "HF: SIDE1 + UP/DN", "HF: SIDE2", "Mode", "Skip for good"] {
        assert!(end.iter().any(|t| t == want), "{want}: {end:?}");
    }
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Menu);
    typed(&mut r, "00");
    assert_eq!(r.app.screen(), Screen::Status);
}

/// Home, then the zones list with the cursor on row `i`.
fn zones_list(r: &mut Rt880, i: usize) {
    while r.app.screen() != Screen::Home {
        hold(r, Key::Exit);
    }
    hold(r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Zones);
    for _ in 0..i {
        r.app.key(Ev::Down(Key::Down));
    }
}

fn knob(r: &mut Rt880, k: Key) {
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Up(Key::Side2));
}

/// Ferrite's zone editor (A12) on the RT-880's keys: hold MENU on a zone. The name typed, Resume, Dwell and the two
/// priority channels stepped as Ferrite steps them, # back to its defaults; one save for many steps, seen by Console at
/// once; the rows the RT-880 has no use for don't change.
#[test]
fn the_zone_editor_sets_a_zones_scan() {
    let mut r = ready_to_talk();
    let mut con = Console::open(&mut r);
    let zone = |con: &mut Console, r: &mut Rt880| decode_zone(&all_records(con, r, what::ZONE, 1)[0].1);
    let nums: Vec<u16> = r.app.store().zone_nums(0).collect();
    assert!(nums.len() > 2);
    let was = r.app.store().zone_cfg(0);
    r.app.tick(20_000, &Live::new()); // the settings and slots saved
    zones_list(&mut r, 0);
    hold(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Zone(0));
    // the two rows of Ferrite's that do nothing here, and "Shown on home" between them: off and on again
    for i in 1..=3 {
        r.app.key(Ev::Down(Key::Down));
        tap(&mut r, Key::Menu);
        assert!(zone(&mut con, &mut r).1 == ZoneCfg { shown: i != 2, ..was }, "row {i}");
        knob(&mut r, Key::Up);
        assert!(zone(&mut con, &mut r).1 == was, "row {i}");
    }
    // Resume: the radio's, 1 to 10 s, carrier drop, stop
    r.app.key(Ev::Down(Key::Down));
    let erased = r.spi.erases();
    for want in [1u8, 2, 3] {
        knob(&mut r, Key::Up);
        assert_eq!(r.app.store().zone_cfg(0).resume, 0, "{want}: not saved yet");
    }
    r.app.tick(22_000, &Live::new());
    assert_eq!(r.app.store().zone_cfg(0).resume, 3, "settled: saved");
    let one = r.spi.erases() - erased;
    assert!(one <= 2, "one save, not three: {one} erases");
    for (key, want) in [(Key::Down, 2), (Key::Down, 1), (Key::Down, 0), (Key::Down, 12), (Key::Down, 11), (Key::Up, 12), (Key::Up, 0), (Key::Up, 1)] {
        knob(&mut r, key);
        assert_eq!(zone(&mut con, &mut r).1.resume, want, "Console sees it at once");
    }
    // Dwell: the radio's (255), 0 to 5 s
    r.app.key(Ev::Down(Key::Down));
    for want in [0u8, 1, 2, 3, 4, 5, 255, 0] {
        tap(&mut r, Key::Menu);
        assert_eq!(zone(&mut con, &mut r).1.dwell, want);
    }
    knob(&mut r, Key::Down);
    assert_eq!(zone(&mut con, &mut r).1.dwell, 255);
    tap(&mut r, Key::Menu);
    // the priority channels: none, then the zone's in order
    r.app.key(Ev::Down(Key::Down));
    for want in [Some(nums[0]), Some(nums[1])] {
        knob(&mut r, Key::Up);
        assert_eq!(zone(&mut con, &mut r).1.pri, [want, None]);
    }
    r.app.key(Ev::Down(Key::Down));
    knob(&mut r, Key::Down);
    assert_eq!(zone(&mut con, &mut r).1.pri, [Some(nums[1]), nums.last().copied()], "down from none: the last");
    // left at once: saved all the same
    tap(&mut r, Key::Hash);
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.store().zone_cfg(0).pri), (Screen::Zones, [Some(nums[1]), None]));
    assert_eq!((r.app.store().zone_cfg(0).resume, r.app.store().zone_cfg(0).dwell), (1, 0));

    // # on each: Ferrite's defaults again
    hold(&mut r, Key::Menu);
    for _ in 0..7 {
        r.app.key(Ev::Down(Key::Down));
        tap(&mut r, Key::Hash);
    }
    tap(&mut r, Key::Exit);
    let c = r.app.store().zone_cfg(0);
    assert_eq!((c.resume, c.dwell, c.pri), (0, 255, [None, None]));

    // the name, any characters; its settings and channels stay
    r.app.store_mut().put_zone(0, b"PMR", ZoneCfg { resume: 7, scan_all: true, ..c }).unwrap();
    hold(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    for k in [Key::Exit, Key::Exit, Key::Exit] {
        tap(&mut r, k);
    }
    tap(&mut r, Key::Menu);
    assert_eq!(&r.app.store().zone_name(0)[..4], b"PMR\0", "no name: the old one stays");
    tap(&mut r, Key::Menu);
    typed(&mut r, "2");
    for _ in 0..3 {
        tap(&mut r, Key::Hash);
    }
    typed(&mut r, "4"); // @, which a channel's name can't have
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Menu);
    let (name, cfg) = zone(&mut con, &mut r);
    assert_eq!((name.as_bytes(), cfg.resume, cfg.scan_all), (b"PMRA@" as &[u8], 7, true), "no space at the end");
    assert_eq!(r.app.store().zone_nums(0).collect::<Vec<_>>(), nums);
    r.restart();
    assert_eq!((&r.app.store().zone_name(0)[..6], r.app.store().zone_cfg(0).resume), (b"PMRA@\0" as &[u8], 7));
}

/// The zones list: # makes a zone with Ferrite's settings up to the 24 there is room for, * deletes one after asking; its
/// channels stay in All, and so does All itself.
#[test]
fn zones_made_and_deleted_on_the_radio() {
    let mut r = ready_to_talk();
    let mut con = Console::open(&mut r);
    let n = r.app.store().zones();
    let all: Vec<u16> = r.app.store().nums().collect();
    let own: Vec<u16> = r.app.store().zone_nums(0).collect();
    zones_list(&mut r, 0);
    tap(&mut r, Key::Hash);
    let recs = all_records(&mut con, &mut r, what::ZONE, n + 1);
    let (name, cfg) = decode_zone(&recs[n as usize].1);
    assert_eq!(name.as_bytes(), format!("Zone {}", n + 1).as_bytes());
    assert!(cfg == ZoneCfg { scan_all: false, shown: true, by_distance: false, resume: 0, dwell: 255, pri: [None, None] });
    // the cursor is on it: hold MENU
    hold(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Zone(n as u8));
    tap(&mut r, Key::Exit);
    // deleted only when asked twice
    tap(&mut r, Key::Star);
    assert_eq!(r.app.screen(), Screen::Confirm);
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.store().zones()), (Screen::Zones, n + 1));
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.store().zones()), (Screen::Zones, n));
    // the cursor is on All now: neither its editor nor a question
    hold(&mut r, Key::Menu);
    tap(&mut r, Key::Star);
    assert_eq!(r.app.screen(), Screen::Zones);
    // as many as there is room for
    for _ in 0..30 {
        tap(&mut r, Key::Hash);
    }
    assert_eq!(r.app.store().zones(), 24);
    // an earlier one, with channels: they go to no zone
    zones_list(&mut r, 0);
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.store().zones(), r.app.store().zone_len(0)), (24, 0));
    assert_eq!(r.app.store().nums().collect::<Vec<_>>(), all);
    assert!(own.iter().all(|&c| r.app.store().get(c).unwrap().zone == ferrite_app_c::chan::NO_ZONE));
}

/// The channels list: # skips one in scans or puts it back, hold MENU opens it in the editor on the active slot, *
/// deletes it after asking: a slot on it goes to its VFO there, and a change to it not saved yet doesn't bring it back.
#[test]
fn channels_skipped_edited_and_deleted_from_the_list() {
    let mut r = ready_to_talk();
    let a = r.app.active();
    let nums: Vec<u16> = r.app.store().zone_nums(0).collect();
    let list = |r: &mut Rt880| {
        zones_list(r, 0);
        tap(r, Key::Menu);
        assert_eq!(r.app.screen(), Screen::Channels(0));
    };
    list(&mut r);
    r.app.key(Ev::Down(Key::Down));
    for skip in [true, false] {
        tap(&mut r, Key::Hash);
        assert_eq!((r.app.store().get(nums[1]).unwrap().skip(), r.app.screen()), (skip, Screen::Channels(0)));
    }
    hold(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(a).chan), (Screen::ChEdit, Some(nums[1])));
    hold(&mut r, Key::Exit);
    // changed on home (its Reverse, saved a moment later), then deleted at once
    let was = r.app.store().get(nums[1]).unwrap();
    hold(&mut r, Key::Alarm);
    list(&mut r);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Star);
    assert_eq!(r.app.screen(), Screen::Confirm);
    assert!(r.app.store().has(nums[1]), "asked first");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Channels(0));
    r.app.tick(9_000, &Live::new());
    assert_eq!(r.app.store().get(nums[1]), None);
    assert_eq!(r.app.store().zone_nums(0).collect::<Vec<_>>().len(), nums.len() - 1);
    assert_eq!((r.app.slot(a).chan, r.app.slot(a).f), (None, was.rx), "the slot stays there, on its VFO");
    // the last of the list: the cursor stays on a channel
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Menu);
    assert!(!r.app.store().has(*nums.last().unwrap()));
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Menu);
    assert!(!r.app.store().has(nums[nums.len() - 2]), "the one the cursor went to");
}

/// CHAN-4, as Ferrite's editor: a receive-only channel has no power to set. And no name ends in a space, which the
/// link refuses.
#[test]
fn the_channel_editor_checks_as_ferrites() {
    use ferrite_core_c::link::tune;
    let mut r = ready_to_talk();
    let a = r.app.active() as u8;
    let mut con = Console::open(&mut r);
    let mut c = r.app.store().get(4).unwrap();
    c.flags |= 4;
    c.cfg.power = 2;
    r.app.store_mut().put(c).unwrap();
    assert_eq!(con.one(&mut r, msg::TUNE, &[a, tune::CHANNEL, 4, 0]).status, 0);
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    for _ in 0..7 {
        r.app.key(Ev::Down(Key::Down));
    }
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Hash);
    r.app.key(Ev::Down(Key::Up));
    assert_eq!(r.app.store().get(4).unwrap(), c);
    for _ in 0..5 {
        r.app.key(Ev::Down(Key::Up));
    }
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.store().get(4).unwrap(), c, "the same name");
}

// ---- Phase 4: Console's scope settings, the event log's page, greyed rows, what the radio says of itself ----

/// The band scope's settings (MENU 0 3 1), both ways: what Console writes the scope uses, a step or speed this radio
/// doesn't have as its nearest one, and Console then reads what is used. What was written there while nothing used it
/// doesn't change the scope at a start.
#[test]
fn the_scopes_settings_go_both_ways() {
    use ferrite_app_c::slot::STEPS;
    use rt880_app::model::{Item, SCOPE_DWELL, SCOPE_STEPS, SCOPE_STEP_SET};
    let mut r = Rt880::new();
    let used = |r: &Rt880| [Item::ScopeBars, Item::ScopeStep, Item::ScopeDwell, Item::ScopeTrig, Item::ScopeWf, Item::ScopeLine].map(|it| r.app.value(it));
    let record = |s: &ferrite_app_c::settings::Settings| (s.scope_bars, s.scope_step, s.scope_dwell, s.scope_trig, s.scope_wf, s.scope_line);
    // the places in Ferrite's list are this radio's steps
    assert_eq!(SCOPE_STEP_SET.map(|k| STEPS[k as usize].0), SCOPE_STEPS);
    // a radio updated from before, its step set in the menu and Console's still Ferrite's
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    for (it, v) in [(Item::ScopeBars, 3), (Item::ScopeStep, 0), (Item::ScopeDwell, 2)] {
        r.app.set_value(it, v);
    }
    r.app.save_now();
    let vals = r.spi.sector(META)[64 + 2..64 + 2 + rt880_app::model::ITEMS].to_vec();
    (s.scope_bars, s.scope_step, s.scope_dwell) = (0, 13, 7);
    r.app.store_mut().save_settings(&s, &vals).unwrap();
    r.restart();
    let mut con = Console::open(&mut r);
    assert_eq!(used(&r), [3, 0, 2, 0, 1, 0], "the radio's own");
    assert_eq!(record(&read_settings(&mut r, &mut con)), (3, 6, 20, 0, true, 0), "and Console shows it");
    // Console's
    (s.scope_bars, s.scope_step, s.scope_dwell, s.scope_trig, s.scope_wf, s.scope_line) = (2, 10, 50, 1, false, 7);
    write_settings(&mut r, &mut con, &s);
    assert_eq!(used(&r), [2, 3, 3, 1, 0, 7]);
    assert_eq!(record(&read_settings(&mut r, &mut con)), record(&s));
    r.app.save_now();
    r.restart();
    assert_eq!(used(&r), [2, 3, 3, 1, 0, 7], "kept");
    // every step and speed Console has: the nearest one here, and that is what the record says then
    let mut con = Console::open(&mut r);
    for k in 0..STEPS.len() as u8 {
        s.scope_step = k;
        write_settings(&mut r, &mut con, &s);
        let near = SCOPE_STEPS.iter().map(|x| x.abs_diff(STEPS[k as usize].0)).min().unwrap();
        let got = SCOPE_STEPS[r.app.value(Item::ScopeStep) as usize];
        assert_eq!(got.abs_diff(STEPS[k as usize].0), near, "{}", STEPS[k as usize].1);
        assert!(near == 0 || STEPS[k as usize].0 < 500, "every one of Ferrite's from 5 kHz up: {}", STEPS[k as usize].1);
        assert_eq!(STEPS[read_settings(&mut r, &mut con).scope_step as usize].0, got);
    }
    for (d, here) in [(1, 5), (5, 5), (8, 10), (14, 10), (16, 20), (30, 20), (40, 50), (70, 50), (80, 100), (100, 100)] {
        s.scope_dwell = d;
        write_settings(&mut r, &mut con, &s);
        assert_eq!((SCOPE_DWELL[r.app.value(Item::ScopeDwell) as usize], read_settings(&mut r, &mut con).scope_dwell), (here, here), "{d}");
    }
    // one that is no value at all: the radio's stays, and is what Console reads
    (s.scope_bars, s.scope_trig, s.scope_line) = (9, 7, 200);
    write_settings(&mut r, &mut con, &s);
    let now = read_settings(&mut r, &mut con);
    assert_eq!((now.scope_bars, now.scope_trig, now.scope_line), (2, 1, 7));
    // on the radio: the record at once
    r.app.set_value(Item::ScopeStep, 5);
    assert_eq!(read_settings(&mut r, &mut con).scope_step, 13);
}

/// DTMF's times: every step Ferrite has (0 8 5 3, 0 8 5 5), from Console and by the keys; one between two is the nearest.
#[test]
fn dtmf_times_are_ferrites() {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    let mut con = Console::open(&mut r);
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    let mut set = |r: &mut Rt880, ms: u8, delay: u8| {
        (s.dtmf_ms, s.dtmf_delay) = (ms, delay);
        write_settings(r, &mut con, &s);
        let (now, x) = (read_settings(r, &mut con), r.app.tx_extras());
        assert_eq!((now.dtmf_ms as u16, now.dtmf_delay as u16 * 10), (x.dtmf_ms, x.dtmf_delay_ms), "what is sent is what it says");
        (x.dtmf_ms, x.dtmf_delay_ms)
    };
    let text = |r: &Rt880, it| String::from_utf8(rt880_app::item_text(it, r.app.value(it)).1.as_bytes().to_vec()).unwrap();
    for ms in (50..=200u8).step_by(10) {
        for delay in (0..=100u8).step_by(5) {
            assert_eq!(set(&mut r, ms, delay), (ms as u16, delay as u16 * 10));
            assert_eq!((text(&r, Item::DtmfMs), text(&r, Item::DtmfDelay)), (format!("{ms} ms"), format!("{} ms", delay as u16 * 10)));
        }
    }
    assert_eq!([(61, 47), (199, 48)].map(|(m, d)| set(&mut r, m, d)), [(60, 450), (200, 500)]);
    // by the keys, from where it starts, and it lasts
    let mut r = Rt880::new();
    assert_eq!((r.app.tx_extras().dtmf_ms, r.app.tx_extras().dtmf_delay_ms), (100, 300));
    for path in [&[0, 8, 5, 3][..], &[0, 8, 5, 5]] {
        while r.app.screen() != Screen::Home {
            hold(&mut r, Key::Exit);
        }
        tap(&mut r, Key::Menu);
        path.iter().for_each(|&d| tap(&mut r, Key::Digit(d)));
        tap(&mut r, Key::Up);
        tap(&mut r, Key::Menu);
    }
    r.app.save_now();
    r.restart();
    assert_eq!((r.app.tx_extras().dtmf_ms, r.app.tx_extras().dtmf_delay_ms), (110, 350));
}

/// Timeout (0 8 1) in Ferrite's 30 s steps, no longer than 3 minutes here: from Console and in the words; and a store from
/// before v0.97, which had four of them, keeps the one it had.
#[test]
fn the_timeout_in_ferrites_steps() {
    use rt880_app::model::{Item, TOT_S};
    let mut r = Rt880::new();
    let mut con = Console::open(&mut r);
    let text = |r: &Rt880| String::from_utf8(rt880_app::item_text(Item::Tot, r.app.value(Item::Tot)).1.as_bytes().to_vec()).unwrap();
    assert_eq!(text(&r), "60 s", "a new radio's");
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    for k in 1..=20u8 {
        s.tx_timeout = k;
        write_settings(&mut r, &mut con, &s);
        let here = k.min(6);
        assert_eq!((text(&r), TOT_S[r.app.value(Item::Tot) as usize], read_settings(&mut r, &mut con).tx_timeout), (format!("{} s", here as u32 * 30), here as u32 * 30, here), "{k}");
    }
    // (the values' own byte, in their slot after the store's first, counted 30 s, 1, 2 and 3 min)
    for (was, k) in [(0u8, 1u8), (1, 2), (2, 4), (3, 6)] {
        let mut r = Rt880::new();
        r.app.set_value(Item::Tot, k - 1);
        r.app.save_now();
        {
            let mut m = r.spi.sector(META);
            assert_eq!((m[64 + 2 + Item::Tot as usize], m[64 + 63]), (k - 1, 5));
            (m[64 + 2 + Item::Tot as usize], m[64 + 63]) = (was, 4);
        }
        r.restart();
        assert_eq!(text(&r), format!("{} s", k as u32 * 30), "as it was in v0.96");
        r.app.set_value(Item::Bright, 3);
        r.app.save_now();
        r.restart();
        assert_eq!(text(&r), format!("{} s", k as u32 * 30));
    }
    // (one that never saved a setting has no byte for it, and Ferrite's 2 min in the record it was made with)
    let mut r = Rt880::new();
    r.restart();
    assert_eq!((text(&r), r.spi.sector(META)[64 + 63]), ("60 s".into(), 0xFF));
}

/// HOME-5: a green border round a slot that receives, the active one's stays blue; gone with the signal.
#[test]
fn green_round_a_slot_that_receives() {
    use ferrite_ui_c::gfx::{BLUE, GREEN, LINE};
    let _t = theme_lock();
    let mut r = ready_to_talk();
    r.app.set_value(rt880_app::model::Item::Theme, 0);
    let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
    let mut look = |r: &mut Rt880, at: u32, rx: [bool; 3]| {
        r.app.tick(at, &Live { rx, ..quiet() });
        r.app.render(&mut fb);
        // the cards' left edges, half way down: the active one's is 124 high, the others' 67
        [87, 188, 254].map(|y| fb.px[y * 240 + 6])
    };
    assert_eq!(r.app.active(), 0);
    assert_eq!(look(&mut r, 9_000, [false; 3]), [BLUE, LINE, LINE]);
    assert_eq!(look(&mut r, 9_100, [true, true, false]), [BLUE, GREEN, LINE]);
    assert_eq!(look(&mut r, 9_200, [false, false, true]), [BLUE, LINE, GREEN]);
    assert_eq!(look(&mut r, 9_300, [false; 3]), [BLUE, LINE, LINE]);
}

/// MENU 0 4 1 (INBOX-6, INBOX-10): the event log's pages, read from the flash as they are drawn: the list newest first,
/// one event whole, # tunes the active slot to it, * empties the log after asking.
#[test]
fn the_event_log_on_the_radio() {
    let _t = theme_lock();
    let mut r = ready_to_talk();
    r.app.set_value(rt880_app::model::Item::Light, 0);
    r.app.set_value(rt880_app::model::Item::MenuTime, 0);
    r.app.tick(5_000, &Live { minutes: 14 * 60 + 5, ..quiet() });
    tap(&mut r, Key::Menu);
    typed(&mut r, "04");
    assert_eq!(r.app.screen(), Screen::Group(4));
    typed(&mut r, "5");
    assert_eq!(r.app.screen(), Screen::Group(4), "weather alerts: not here");
    typed(&mut r, "1");
    assert_eq!(r.app.screen(), Screen::Events);
    assert!(drawn(&mut r).iter().any(|s| s == "Nothing logged"));
    for k in [Key::Menu, Key::Hash, Key::Star, Key::Down] {
        tap(&mut r, k);
        assert_eq!(r.app.screen(), Screen::Events, "nothing to open, tune to or clear");
    }
    let log = |r: &mut Rt880, k: u32| {
        let at = 10_000 + k * 60_000;
        r.app.log_event(heard(&(100 + k).to_string(), k as usize % 3, 14_400_000 + k * 1_250, at));
        r.app.tick(at + 4_000, &Live { minutes: (14 * 60 + 5 + k) as u16, ..quiet() });
    };
    (0..12).for_each(|k| log(&mut r, k));
    let words = drawn(&mut r);
    for want in ["12 events", "111", "14:16", "Slot C", "144.137", "104", "14:09"] {
        assert!(words.iter().any(|s| s == want), "{want}: {words:?}");
    }
    assert!(!words.iter().any(|s| s == "103"), "eight on the page");
    // what a page costs: the events down to its last row, each once
    r.app.key(Ev::Down(Key::Down));
    let was = r.spi.0.borrow().read.get();
    drawn(&mut r);
    assert!(r.spi.0.borrow().read.get() - was <= 8 * 68);
    let picked = |r: &mut Rt880| {
        let mut c = Console::open(r);
        readback(&mut c, r).other.iter().find(|x| x.kind == "value").and_then(|x| x.int("text")).map(|n| n.to_string())
    };
    assert_eq!(picked(&mut r).as_deref(), Some("110"));
    // one more meanwhile: the cursor stays on its event, and so does the page of one
    log(&mut r, 12);
    assert_eq!(picked(&mut r).as_deref(), Some("110"));
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Event);
    log(&mut r, 13);
    let words = drawn(&mut r);
    for want in ["DTMF sequence", "110", "144.125", "14:15", "Slot", "B", "3 min ago"] {
        assert!(words.iter().any(|s| s == want), "{want}: {words:?}");
    }
    r.app.key(Ev::Down(Key::Down));
    assert!(drawn(&mut r).iter().any(|s| s == "109"));
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), picked(&mut r).as_deref()), (Screen::Events, Some("109")), "the list went along");
    // round the ends
    (0..4).for_each(|_| r.app.key(Ev::Down(Key::Up)));
    assert_eq!(picked(&mut r).as_deref(), Some("113"));
    r.app.key(Ev::Down(Key::Up));
    assert_eq!(picked(&mut r).as_deref(), Some("100"));
    // Go: off its channel, onto the frequency
    let a = r.app.active();
    tap(&mut r, Key::Hash);
    assert_eq!((r.app.screen(), r.app.slot(a).chan, r.app.slot(a).f), (Screen::Home, None, 14_400_000));
    // cleared, once asked and answered
    tap(&mut r, Key::Menu);
    typed(&mut r, "041");
    tap(&mut r, Key::Star);
    assert_eq!(r.app.screen(), Screen::Confirm);
    assert!(drawn(&mut r).iter().any(|s| s == "All 14 events"));
    tap(&mut r, Key::Exit);
    assert_eq!((r.app.screen(), r.app.store().events_top().1), (Screen::Events, 14));
    r.app.key(Ev::Long(Key::Menu));
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.store().events_top().1), (Screen::Events, 0));
    assert!(drawn(&mut r).iter().any(|s| s == "Nothing logged"));
    // the oldest sector dropped under an open list and an open event
    (0..128).for_each(|k| log(&mut r, 20 + k));
    r.app.key(Ev::Down(Key::Up));
    assert_eq!(picked(&mut r).as_deref(), Some("120"));
    tap(&mut r, Key::Menu);
    log(&mut r, 150);
    assert_eq!((r.app.screen(), r.app.store().events_top().1), (Screen::Event, 65));
    let now: u32 = picked(&mut r).unwrap().parse().unwrap();
    assert!((184..=250).contains(&now), "one that is still there: {now}");
}

/// MENU-14, VFO-8, CHAN-4, EDIT-7: what does nothing on the active slot is greyed and says why, in Quick, the groups and
/// the channel editor, by the held digits and by SIDE1 + UP. Below 30 MHz and on broadcast FM, the SI4732's, nothing
/// opens a squelch, hears a tone or transmits.
#[test]
fn what_does_nothing_here_says_so() {
    let _t = theme_lock();
    let greyed = |r: &mut Rt880, path: &str| -> Vec<(String, String)> {
        r.app.tick(r.app.last_input() + 3_000, &Live::new()); // no popup over it
        tap(r, Key::Menu);
        typed(r, path);
        let mut c = Console::open(r);
        let n = readback(&mut c, r).rows.len();
        let mut out = vec![];
        for _ in 0..n {
            let ui = readback(&mut c, r);
            let on = ui.rows.iter().find(|x| x.sel).unwrap();
            if on.grey {
                let why = ui.help.unwrap().body;
                assert!(drawn(r).contains(&why), "{}: in the help box", on.name);
                out.push((on.name.clone(), why));
            }
            r.app.key(Ev::Down(Key::Down));
        }
        r.app.key(Ev::Long(Key::Exit));
        out
    };
    let why = |names: &[&str], w: &str| names.iter().map(|n| (n.to_string(), w.to_string())).collect::<Vec<_>>();
    let four = ["Squelch", "TX power", "Tones", "Offset"];
    // every way to the four says why, and none opens (a broadcast's Quick hasn't got them)
    let refused = |r: &mut Rt880, w: &str| {
        for (d, name) in [(3, "Squelch"), (5, "Tones"), (7, "Offset"), (8, "Offset")] {
            assert_eq!((held(r, d), r.app.screen()), (said(name, w), Screen::Home), "hold {d}");
        }
        assert_eq!(held(r, 2).unwrap().0, "No TX");
        if r.app.slot(r.app.active()).mode == 6 {
            return;
        }
        for (row, name) in [("1", "Squelch"), ("2", "TX power"), ("4", "Tones"), ("5", "Offset")] {
            tap(r, Key::Menu);
            typed(r, row);
            let mut c = Console::open(r);
            assert_eq!((r.app.screen(), readback(&mut c, r).toast.map(|t| (t.head, t.body))), (Screen::Quick, said(name, w)));
            r.app.key(Ev::Long(Key::Exit));
        }
    };
    // (a VFO below 30 MHz has the step there, Ferrite's)
    let side1 = |r: &mut Rt880, w: &str| {
        r.app.tick(r.app.last_input() + 3_000, &Live::new());
        let sq = r.app.slot(r.app.active()).sq;
        r.app.key(Ev::Down(Key::Side1));
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Side1));
        assert_eq!(r.app.slot(r.app.active()).sq, sq);
        let mut c = Console::open(r);
        assert_eq!(readback(&mut c, r).toast.map(|t| (t.head, t.body)), said("Squelch", w));
    };
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    assert_eq!(greyed(&mut r, ""), []);
    assert_eq!((held(&mut r, 7), r.app.screen()), (None, Screen::Edit(rt880_app::model::Item::Offset)));
    r.app.key(Ev::Long(Key::Exit));
    type_mhz(&mut r, "7.1");
    assert_eq!(greyed(&mut r, ""), why(&four, "not on HF"));
    refused(&mut r, "not on HF");
    // on FM the BK4829 hears it: all of it works
    type_mhz(&mut r, "29.6");
    let a = r.app.active();
    r.app.set_mode(a, 0);
    assert_eq!(greyed(&mut r, ""), []);
    // the airband: only the power does nothing
    type_mhz(&mut r, "120");
    r.app.set_mode(a, 2);
    assert_eq!(greyed(&mut r, ""), why(&["TX power"], "AM has no transmitter"));
    let (mut b, _) = on_broadcast();
    assert_eq!(greyed(&mut b, ""), [], "Quick is the broadcast's own");
    refused(&mut b, "not on broadcast FM");
    side1(&mut b, "not on broadcast FM");

    // on a channel: Step is the VFO's; one that only receives has no power
    let mut r = three_zones();
    assert_eq!(greyed(&mut r, ""), why(&["Step"], "VFO only"));
    assert_eq!(held(&mut r, 6), said("Step", "VFO only"));
    let word = |r: &mut Rt880, w: &str| drawn(r).iter().any(|s| s == w);
    let at = |r: &mut Rt880, cell: usize| {
        (0..20).for_each(|_| r.app.key(Ev::Down(Key::Up)));
        (0..cell).for_each(|_| r.app.key(Ev::Down(Key::Down)));
    };
    let was = r.app.store().get(0).unwrap();
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    at(&mut r, 12);
    tap(&mut r, Key::Menu); // RX only, On
    at(&mut r, 7);
    assert!(word(&mut r, "Power: this channel is RX only"));
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Side2));
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!(r.app.store().get(0).unwrap().cfg.power, was.cfg.power);
    assert_eq!(greyed(&mut r, ""), [why(&["TX power"], "this channel is RX only"), why(&["Step"], "VFO only")].concat());
    // and one below 30 MHz: all but its mode, scan, RX only, number and home
    r.app.store_mut().put(ferrite_app_c::chan::Channel { rx: 710_000, cfg: ferrite_app_c::slot::SlotCfg { mode: 2, ..was.cfg }, ..was }).unwrap();
    tap(&mut r, Key::Down);
    tap(&mut r, Key::Up);
    assert_eq!((r.app.slot(0).chan, r.app.slot(0).f), (Some(0), 710_000));
    side1(&mut r, "not on HF");
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    let was = r.app.store().get(0).unwrap();
    for (cell, name) in ["RX tone", "TX tone", "Offset", "Power", "Squelch", "Busy lock", "", "APRS", "", "End tone", "Tail", "", "Reverse"].into_iter().enumerate() {
        at(&mut r, 4 + cell);
        assert_eq!(word(&mut r, &format!("{name}: not on HF")), !name.is_empty(), "{cell} {name}");
        if !name.is_empty() {
            tap(&mut r, Key::Menu);
            assert_eq!(r.app.screen(), Screen::ChEdit);
            tap(&mut r, Key::Hash);
        }
    }
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!(r.app.store().get(0).unwrap(), was);
}

/// LINK-19, LINK-33, LINK-67: what the radio says of itself is what it does: transmitting, a slot muted or off, a VFO's
/// receive tone, the screen dark; and Live View's slot letters make a slot the active one.
#[test]
fn what_the_radio_says_of_itself() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    let a = r.app.active() as usize;
    let mut c = Console::open(&mut r);
    let state = |c: &mut Console, r: &mut Rt880| ferrite_console_core::state::parse(&c.one(r, msg::STATE, &[]).rest).expect("STATE");
    let st = state(&mut c, &mut r);
    assert!(!st.transmitting && st.slots.iter().all(|s| !s.transmitting && !s.muted && !s.off));
    r.app.key(Ev::Down(Key::Ptt));
    let st = state(&mut c, &mut r);
    assert!(st.transmitting && st.slots[a].transmitting);
    assert_eq!(st.slots.iter().filter(|s| s.transmitting).count(), 1, "the slot that sends alone");
    let b = (a as u8 + 1) % 3;
    assert_eq!(c.one(&mut r, msg::SLOT, &[b, 64]).status, Status::Refused as u8, "not while transmitting");
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(r.app.last_input() + 3_000, &quiet());
    assert!(!state(&mut c, &mut r).transmitting);

    // * once is muted, twice off
    tap(&mut r, Key::Star);
    let of = |st: &ferrite_console_core::state::RadioState| (st.slots[a].muted, st.slots[a].off);
    assert_eq!(of(&state(&mut c, &mut r)), (true, false));
    tap(&mut r, Key::Star);
    assert_eq!(of(&state(&mut c, &mut r)), (false, true));
    tap(&mut r, Key::Star);
    assert_eq!(of(&state(&mut c, &mut r)), (false, false));

    // a VFO's own receive tone: 88.5 Hz typed on the RX row
    held(&mut r, 5);
    tap(&mut r, Key::Up);
    typed(&mut r, "885");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(a).rx_tone, r.app.slot(a).tone), (Screen::Home, 885, 0));
    let s = c.one(&mut r, msg::SLOT, &[a as u8]).rest;
    assert_eq!((&s[10..12], &s[12..14]), (&885u16.to_le_bytes()[..], &[0, 0][..]));

    // Live View's letter: that slot active, a scan on the old one over (the rest of SLOT: system.rs)
    r.app.key(Ev::Short(Key::Side2));
    assert_eq!(r.app.screen(), Screen::Scan);
    let s = c.one(&mut r, msg::SLOT, &[b, 64]);
    assert_eq!((s.status, &s.rest[..2]), (0, &[b, 1][..]));
    assert_eq!((state(&mut c, &mut r).active, state(&mut c, &mut r).slots[a].scanning), (b, false));
    // an editor open on the radio keeps its slot
    r.app.key(Ev::Short(Key::Menu));
    tap(&mut r, Key::Digit(1));
    assert!(matches!(r.app.screen(), Screen::Edit(_)));
    assert_eq!(c.one(&mut r, msg::SLOT, &[a as u8, 64]).status, Status::Busy as u8);
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    for p in [&[3, 64][..], &[a as u8, 65, 0, 0, 0, 0], &[a as u8, 2, 8]] {
        assert_ne!(c.one(&mut r, msg::SLOT, p).status, 0, "{p:?}");
    }
    assert_eq!(state(&mut c, &mut r).active, b);

    // the light out: Console's moon
    r.app.set_value(Item::Light, 1); // 5 s
    let t = r.app.last_input();
    let dark = |c: &mut Console, r: &mut Rt880| readback_what(c, r, 0).state["dark"].as_i64().unwrap();
    r.app.tick(t + 1_000, &quiet());
    assert_eq!(dark(&mut c, &mut r), 0);
    r.app.tick(t + 20_000, &quiet());
    assert_eq!(dark(&mut c, &mut r), 1);
}

/// Pausing Watch with #, and # again, shows on every card at once, not with the next change of signal.
#[test]
fn a_pause_of_watch_shows_on_the_cards_at_once() {
    let mut r = ready_to_talk();
    let call = Live { rx: [false, true, false], ..quiet() };
    r.app.tick(r.app.last_input() + 5_000, &call);
    drawn(&mut r);
    tap(&mut r, Key::Hash);
    let w = drawn(&mut r);
    assert!(w.iter().any(|s| s == "paused"), "{w:?}");
    tap(&mut r, Key::Hash);
    let w = drawn(&mut r);
    assert!(w.iter().any(|s| s == "RX") && !w.iter().any(|s| s == "paused"), "{w:?}");
}

// ---- Home's layouts (MENU 0 7 2, HOME-3) ----

/// Ferrite's Layout: Console's setting and the radio's are one, both ways, at Ferrite's place in the menu with its names and
/// its default; a start has it as it was, and what a list doesn't have changes nothing.
#[test]
fn the_layout_is_consoles_setting() {
    use rt880_app::model::{Item, LAYOUTS};
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let names = ferrite_app_c::settings::LAYOUTS;
    assert!(LAYOUTS.iter().enumerate().all(|(i, n)| names.get(i) == Some(*n)) && names.get(LAYOUTS.len()).is_none(), "Ferrite's, in its order");
    assert_eq!((r.app.value(Item::Layout), stored(&mut r).layout), (0, 0), "Watch, as it was");
    for k in [Key::Menu, Key::Digit(0), Key::Digit(7)] {
        tap(&mut r, k);
    }
    let ui = readback(&mut c, &mut r);
    assert_eq!((ui.rows[1].num, ui.rows[1].name.as_str(), ui.rows[1].value.as_str()), (Some(2), "Layout", "Watch"));
    tap(&mut r, Key::Digit(2));
    assert_eq!(r.app.screen(), Screen::Edit(Item::Layout));
    let was = everything(&mut c, &mut r).2;
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    let now = everything(&mut c, &mut r).2;
    assert_eq!(was.iter().zip(&now).filter(|(a, b)| a != b).collect::<Vec<_>>(), [(&0, &2)], "Console reads it back");
    r.app.tick(3_000, &quiet());
    r.restart();
    assert_eq!(r.app.value(Item::Layout), 2);
    // and Console's
    let mut c = Console::open(&mut r);
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    for (v, is) in [(1, 1), (9, 1), (0, 0)] {
        s.layout = v;
        write_settings(&mut r, &mut c, &s);
        assert_eq!(r.app.value(Item::Layout), is);
    }
}

/// Slot `s`'s last minute as Watch + activity draws it, a bit a mark, the newest bit 0.
fn marks(r: &mut Rt880, fb: &mut ferrite_ui_c::fb::FrameBuffer, s: usize) -> u32 {
    r.app.render(fb);
    let lit = [0x4D1Fu16, 0xF628, 0xB4FF][s]; // Ferrite's slot colours, in the dark theme
    (0..32).filter(|i| fb.px[((87 + 82 * s as i32) * 240 + 28 + (31 - i) * 6) as usize] == lit).fold(0, |m, i| m | 1 << i)
}

/// Ferrite's Watch + activity: a mark for each 1.9 s a slot heard something or was keyed, moving left as time goes and gone
/// after a minute; kept whatever is on the screen. A squelch the monitor or level 0 holds open is no signal.
#[test]
fn the_last_minute_of_each_slot() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
    r.app.set_value(Item::Layout, 2);
    r.app.set_value(Item::Light, 0);
    let rx = |rx: [bool; 3]| Live { rx, rssi: [-80; 3], ..quiet() };
    let p = |n: u32| 1875 * n + 100; // in the nth part
    r.app.tick(p(10), &rx([true, false, false]));
    r.app.tick(p(10) + 50, &quiet());
    assert_eq!([0, 1, 2].map(|s| marks(&mut r, &mut fb, s)), [1, 0, 0], "a call shorter than a part");
    r.app.tick(p(12), &rx([false, true, false]));
    assert_eq!([0, 1, 2].map(|s| marks(&mut r, &mut fb, s)), [0b100, 1, 0]);
    // on another screen it goes on
    tap(&mut r, Key::Menu);
    r.app.render(&mut fb);
    r.app.tick(p(13), &rx([false, true, false]));
    r.app.tick(p(15), &quiet());
    r.app.render(&mut fb);
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!([0, 1, 2].map(|s| marks(&mut r, &mut fb, s)), [0b10_0000, 0b1100, 0]);
    // time alone moves them, nothing else changing
    r.app.tick(p(16), &quiet());
    assert_eq!(marks(&mut r, &mut fb, 1), 0b1_1000);
    // the monitor, and C at squelch 0
    tap(&mut r, Key::Side1);
    assert_eq!((r.app.monitor(), r.app.slot(2).sq), (1, 0));
    r.app.tick(p(17), &rx([true, false, true]));
    assert_eq!([0, 1, 2].map(|s| marks(&mut r, &mut fb, s)), [0b1000_0000, 0b11_0000, 0]);
    tap(&mut r, Key::Side1);
    // on the air
    r.app.tick(p(18), &Live { tx_state: 1, ..quiet() });
    r.app.tick(p(18) + 50, &quiet());
    assert_eq!(marks(&mut r, &mut fb, 0), 0b1_0000_0001);
    r.app.tick(p(41), &quiet());
    assert_eq!([0, 1, 2].map(|s| marks(&mut r, &mut fb, s)), [1 << 23 | 1 << 31, 1 << 28 | 1 << 29, 0]);
    r.app.tick(p(60), &quiet());
    assert_eq!([0, 1, 2].map(|s| marks(&mut r, &mut fb, s)), [0; 3]);
    // more than a minute at once
    r.app.tick(p(61), &rx([true, false, false]));
    r.app.tick(p(94), &quiet());
    assert_eq!(marks(&mut r, &mut fb, 0), 0);
}

/// Everything home says is in this layout too: the state words, DTMF, the station's name and text, the SSB patch on its
/// way, a scan's hits, a channel's name. Only what changed is drawn.
#[test]
fn watch_and_activity_says_what_home_says() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let (mut r, mut t) = on_broadcast();
    r.app.set_value(Item::Layout, 2);
    r.app.set_value(Item::Theme, 0); // drawn whole
    let mut show = |r: &mut Rt880, l: Live| {
        t += 10;
        r.app.tick(t, &l);
        drawn(r)
    };
    let has = |w: &[String], s: &str| w.iter().any(|x| x.trim_end() == s);
    let w = show(&mut r, quiet());
    for s in ["145.500", "00", "Club repeater", "145.700", "NFM  T 88.5  -600k", "FM", "WFM  No RDS", "98.500", "broadcast", "Low"] {
        assert!(has(&w, s), "{s}: {w:?}");
    }
    assert!(show(&mut r, quiet()).is_empty(), "nothing new, nothing drawn");
    let w = show(&mut r, station("TALK FM ", "News at ten"));
    assert!(has(&w, "TALK FM") && has(&w, "WFM  News at ten") && has(&w, "STEREO"), "{w:?}");
    // a call on B: its line alone
    let mut l = station("TALK FM ", "News at ten");
    (l.rx[1], l.rssi[1]) = (true, -73);
    assert_eq!(show(&mut r, l)[..4], ["B", "005 \u{b7} Repeaters", "RX S9", "EXIT"], "and the hints");
    l.dtmf[1].push(1);
    l.dtmf[1].push(14);
    assert_eq!(show(&mut r, l), ["B", "005 \u{b7} Repeaters", "DTMF 1*"]);
    // below 30 MHz, and the SSB patch on its way
    let mut r = with_patch();
    r.app.set_value(Item::Layout, 2);
    r.app.set_freq(0, 1_407_450);
    r.app.set_mode(0, 3);
    let w = show(&mut r, quiet());
    assert!(has(&w, "HF") && has(&w, "RX") && has(&w, "USB  100 Hz"), "{w:?}");
    let w = show(&mut r, Live { loading: 40, ..quiet() });
    assert!(has(&w, "loading 40%") && !has(&w, "USB  100 Hz"), "{w:?}");
    // a scan's hits, and the last one
    let mut r = Rt880::new();
    r.app.set_value(Item::Layout, 2);
    let mut t = 5_000;
    r.app.tick(t, &quiet());
    tap(&mut r, Key::Side2);
    r.app.key(Ev::Short(Key::Exit));
    assert_eq!((r.app.screen(), r.app.scanning()), (Screen::Home, true));
    let mut seen = Vec::new();
    for k in 0..400u32 {
        t += 100;
        let sl = r.app.slot(0);
        r.app.tick(t, &Live { heard: Some((sl.f, sl.rx_tone, k == 3)), ..quiet() });
        seen.extend(drawn(&mut r));
    }
    for s in ["scanning", "hit", "1 hits"] {
        assert!(has(&seen, s), "{s}: {seen:?}");
    }
    assert!(seen.iter().any(|s| s.contains("last 145.")), "{seen:?}");
}

/// Live View gets home's other layouts as drawn, as Ferrite sends them; asked for the state alone, its cards as ever. A
/// readback doesn't keep a change from the radio's own screen.
#[test]
fn live_view_gets_homes_other_layouts_as_drawn() {
    use ferrite_console_core::ui::Item as Drawn;
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    r.app.tick(2_000, &quiet());
    let texts = |ui: &ferrite_console_core::ui::Ui| -> Vec<String> { ui.items.iter().filter_map(|i| if let Drawn::Text { s, .. } = i { Some(s.clone()) } else { None }).collect() };
    for layout in [1, 2] {
        r.app.set_value(Item::Layout, layout);
        r.app.set_value(Item::Theme, 0);
        drawn(&mut r);
        let call = Live { rx: [false, true, false], ..quiet() };
        r.app.tick(r.app.last_input() + 3_000 + layout as u32, &call);
        let ui = readback_what(&mut c, &mut r, 3);
        assert_eq!((ui.screen.as_ref().unwrap().id.as_str(), ui.cards.len()), ("Home", 0));
        let w = texts(&ui);
        assert!(w.iter().any(|s| s.ends_with("Club repeater")) && w.iter().any(|s| s.starts_with("RX")), "{w:?}");
        assert!(ui.lines.iter().filter(|l| l.starts_with("t ")).all(|l| l.len() <= 240));
        audio_alone(&ui);
        assert!(drawn(&mut r).iter().any(|s| s.starts_with("RX")), "the radio's own screen says so too");
        let ui = readback(&mut c, &mut r);
        assert_eq!((ui.cards.len(), ui.items.len()), (3, 0));
        r.app.tick(r.app.last_input() + 4_000, &quiet());
    }
}

/// In each layout what a change draws leaves the screen as drawing it whole would: through a day's keys and calls.
#[test]
fn a_change_draws_what_drawing_it_whole_would() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut seed = 7u32;
    let mut rnd = move |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n
    };
    for layout in [0, 1, 2] {
        let mut r = Rt880::new();
        r.app.set_value(Item::Layout, layout);
        r.app.set_value(Item::Light, 0);
        let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
        let (mut t, mut l, mut swept) = (5_000, quiet(), 0);
        for step in 0..250 {
            t += [10, 10, 300, 2_000][rnd(4) as usize];
            // the strip's next bars, now and then
            if let Some(q) = r.app.strip().filter(|_| rnd(3) == 0) {
                if l.scope.centre != q.centre || l.scope.n != q.n {
                    (l.scope.centre, l.scope.n, l.scope.bars) = (q.centre, q.n, [0; 240]);
                }
                l.scope.bars[rnd(56) as usize] = rnd(150) as u8;
                swept += 1;
            }
            match rnd(14) {
                0 => l.rx = [false; 3],
                k @ 1..=3 => l.rx = [k == 1, k == 2, k == 3],
                4 | 5 => l.rssi[rnd(3) as usize] = -130 + rnd(100) as i16,
                6 => l.dtmf[rnd(3) as usize].push(rnd(16) as u8),
                7 => l.dtmf = quiet().dtmf,
                8 => l = Live { rx: l.rx, rssi: l.rssi, ..station("TALK FM ", if rnd(2) == 0 { "" } else { "News at ten, and a long text after it" }) },
                9 => (l.ps, l.rt, l.stereo, l.loading) = (quiet().ps, quiet().rt, false, 0),
                10 => l.loading = rnd(100) as u8,
                11 => l.listening = rnd(3) == 0,
                12 => {
                    // as Console does it: all drawn again
                    r.app.set_value(if rnd(2) == 0 { Item::BattSave } else { Item::Watch }, rnd(4) as u8);
                    r.app.set_value(Item::Theme, 0);
                }
                _ => {
                    let k = [Key::Up, Key::Down, Key::Exit, Key::Star, Key::Side2, Key::Hash, Key::Side1, Key::Alarm][rnd(8) as usize];
                    tap(&mut r, k);
                }
            }
            let sl = r.app.scan_look().unwrap_or(r.app.slot(r.app.active()).air());
            l.heard = Some((sl.f, sl.rx_tone, rnd(6) == 0));
            r.app.tick(t, &l);
            r.app.render(&mut fb);
            if r.app.screen() != Screen::Home {
                r.app.key(Ev::Long(Key::Exit));
                r.app.render(&mut fb);
            }
            if r.app.scanning() {
                // (a scan's step is shown a few times a second at the most)
                t += 300;
                r.app.tick(t, &Live { heard: None, ..l });
                r.app.render(&mut fb);
            }
            let was = fb.px.clone();
            r.app.set_value(Item::Theme, 0);
            r.app.render(&mut fb);
            // (above the hints, which a note covers)
            let diff = (0..240 * 300).find(|&i| was[i] != fb.px[i]);
            assert_eq!(diff.map(|i| (i % 240, i / 240)), None, "layout {layout}, step {step}");
        }
        assert_eq!(swept > 10, layout == 1, "{swept}");
    }
}

/// Home in Single + scope, slot A on 145.500, nothing heard for a while.
fn single() -> (Rt880, u32) {
    use rt880_app::model::Item;
    let mut r = Rt880::new();
    r.app.set_value(Item::Layout, 1);
    r.app.set_value(Item::Light, 0);
    r.app.tick(20_000, &quiet());
    drawn(&mut r);
    (r, 20_000)
}

/// Single + scope: the active slot's card as home's, its step and squelch, the others a line each, all with home's state
/// words; a broadcast's signal in the settings' place.
#[test]
fn single_and_scope_says_what_home_says() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let (mut r, mut t) = single();
    r.app.set_value(Item::Theme, 0); // drawn whole
    let mut show = |r: &mut Rt880, l: Live| {
        t += 10;
        r.app.tick(t, &l);
        drawn(r)
    };
    let has = |w: &[String], s: &str| w.iter().any(|x| x.trim_end() == s);
    let w = show(&mut r, quiet());
    for s in ["VFO \u{b7} 2 m", "145.500", "00", "LOW", "Step 12.5 kHz", "Squelch 4", "B", "145.700 \u{b7} Club repeater", "C", "98.500 \u{b7} Broadcast", "broadcast"] {
        assert!(has(&w, s), "{s}: {w:?}");
    }
    assert!(show(&mut r, quiet()).is_empty(), "nothing new, nothing drawn");
    let mut l = quiet();
    (l.rx[1], l.rssi[1]) = (true, -73);
    assert_eq!(show(&mut r, l)[..3], ["B", "145.700 \u{b7} Club repeater", "RX"]);
    l.dtmf[1].push(1);
    l.dtmf[0].push(2);
    let w = show(&mut r, l);
    assert!(has(&w, "DTMF 1") && has(&w, "DTMF 2"), "{w:?}");
    // the squelch and the step, changed from Console
    r.app.set_value(Item::Squelch, 7);
    r.app.set_value(Item::Theme, 0);
    assert!(has(&show(&mut r, l), "Squelch 7"));
    let (mut r, _) = on_broadcast();
    r.app.set_value(Item::Layout, 1);
    r.app.set_value(Item::Theme, 0);
    let w = show(&mut r, station("TALK FM ", "News at ten"));
    for s in ["TALK FM", "News at ten", "48 dBuV \u{b7} SNR 24 dB", "STEREO", "145.500 \u{b7} 2 m"] {
        assert!(has(&w, s), "{s}: {w:?}");
    }
    assert!(!w.iter().any(|s| s.starts_with("Squelch") || s.starts_with("Scope")), "{w:?}");
    let mut r = with_patch();
    r.app.set_value(Item::Layout, 1);
    r.app.set_freq(0, 1_407_450);
    r.app.set_mode(0, 3);
    assert!(has(&show(&mut r, Live { loading: 40, ..quiet() }), "loading 40%"));
}

/// The strip has the one receiver only for what costs no call: not on a slot the SI4732 plays, nor in a scan, Watch on
/// Zones, with somebody listening at the cable, without Battery Save, on a slot that is off, off home or in the dark; and
/// it says why.
#[test]
fn the_strip_sweeps_only_where_nothing_is_lost() {
    use rt880_app::model::{Item, ScopeReq};
    let _t = theme_lock();
    let (mut r, t) = single();
    let note = |r: &mut Rt880, l: &Live| {
        r.app.set_value(Item::Theme, 0);
        r.app.tick(r.app.last_input().max(t) + 5_000, l);
        drawn(r).into_iter().find(|s| s.starts_with("Scope")).unwrap_or_default()
    };
    let want = Some(ScopeReq { centre: 14_550_000, step: 400, n: 56, dwell: 100, mode: 0, listen: None });
    assert_eq!((r.app.strip(), note(&mut r, &quiet()).as_str()), (want, "Scope: after 10 s of quiet"));
    let told = Live { listening: true, ..quiet() };
    assert_eq!((note(&mut r, &told).as_str(), r.app.strip()), ("Scope off: Console listens", None));
    r.app.tick(t + 6_000, &quiet());
    for (it, v, why) in [(Item::BattSave, 0, "Scope off: needs Battery Save"), (Item::Watch, 3, "Scope off: Watch on Zones")] {
        let was = r.app.value(it);
        r.app.set_value(it, v);
        assert_eq!((note(&mut r, &quiet()).as_str(), r.app.strip()), (why, None));
        r.app.set_value(it, was);
    }
    assert_eq!(r.app.strip(), want);
    for layout in [0, 2, 1] {
        r.app.set_value(Item::Layout, layout);
        assert_eq!(r.app.strip().is_some(), layout == 1);
    }
    // * mutes the slot, which is still received; again, off
    tap(&mut r, Key::Star);
    assert_eq!(r.app.strip(), want);
    tap(&mut r, Key::Star);
    assert_eq!((note(&mut r, &quiet()).as_str(), r.app.strip()), ("Scope off: the slot is off", None));
    tap(&mut r, Key::Star);
    // a menu, and the scope screen, which asks for itself
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.strip(), None);
    r.app.key(Ev::Long(Key::Exit));
    r.app.key(Ev::Long(Key::Digit(1)));
    assert_eq!((r.app.screen(), r.app.strip()), (Screen::Scope, None));
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!(r.app.strip(), want);
    tap(&mut r, Key::Side2);
    r.app.key(Ev::Short(Key::Exit));
    assert_eq!((r.app.screen(), r.app.scanning()), (Screen::Home, true));
    assert_eq!((note(&mut r, &quiet()).as_str(), r.app.strip()), ("Scope off: scanning", None));
    tap(&mut r, Key::Side2);
    assert!(!r.app.scanning() && r.app.strip().is_some());
    // the SI4732's slots: no scope, no note (as Ferrite)
    r.app.set_freq(0, 9_850_000);
    r.app.set_mode(0, 6);
    assert_eq!((note(&mut r, &quiet()).as_str(), r.app.strip()), ("", None));
    r.app.set_freq(0, 1_407_450);
    r.app.set_mode(0, 2);
    assert_eq!((note(&mut r, &quiet()).as_str(), r.app.strip()), ("", None));
    r.app.set_freq(0, 14_550_000);
    r.app.set_mode(0, 0);
    // the screen gone dark
    r.app.set_value(Item::Light, 1);
    let at = r.app.last_input();
    for s in 0..120 {
        r.app.tick(at + 1_000 * s, &quiet());
    }
    assert!(r.app.dark());
    assert_eq!(r.app.strip(), None);
}

/// The strip shows the sweep around the active slot alone, on Ferrite's scale; a new bar draws its 40 px and no more, and
/// nothing of the rest of home.
#[test]
fn the_strip_draws_the_sweep() {
    let _t = theme_lock();
    let (mut r, t) = single();
    let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
    let mut l = quiet();
    (l.scope.centre, l.scope.n) = (14_550_000, 56);
    l.scope.bars[..56].fill(40);
    r.app.tick(t + 10, &l);
    let w = drawn(&mut r);
    assert!(["-112k", "+112k"].iter().all(|s| w.iter().any(|x| x == s)) && !w.iter().any(|s| s.starts_with("Scope")), "{w:?}");
    r.app.set_value(rt880_app::model::Item::Theme, 0);
    r.app.render(&mut fb);
    // bar i's height, of 60
    let tall = |fb: &ferrite_ui_c::fb::FrameBuffer, i: usize| (174..234).filter(|y| fb.px[y * 240 + 8 + 4 * i] == ferrite_ui_c::gfx::rgb565(0x4D, 0x80, 0xC0)).count();
    assert_eq!(tall(&fb, 30), 6, "-120 dBm");
    fb.writes.fill(0);
    l.scope.bars[30] = 120;
    r.app.tick(t + 20, &l);
    r.app.render(&mut fb);
    assert_eq!((tall(&fb, 30), tall(&fb, 31)), (60, 6), "-40 dBm: the top");
    let drew: Vec<usize> = (0..fb.writes.len()).filter(|&i| fb.writes[i] != 0).collect();
    assert!(drew.iter().all(|i| (128..168).contains(&(i % 240)) && (174..=234).contains(&(i / 240))) && drew.len() == 40 * 60, "{}", drew.len());
    // off for a while, and there again
    r.app.tick(t + 30, &Live { listening: true, ..l });
    r.app.render(&mut fb);
    assert_eq!(tall(&fb, 30), 0);
    r.app.tick(t + 40, &l);
    r.app.render(&mut fb);
    assert_eq!((tall(&fb, 30), tall(&fb, 0)), (60, 6));
    // another frequency: that sweep isn't its
    tap(&mut r, Key::Up);
    r.app.tick(t + 50, &l);
    assert!(drawn(&mut r).iter().any(|s| s == "Scope: after 10 s of quiet"));
}

/// The keys are home's in every layout: a held digit and its note, PTT and home again after it, a seek, the watch paused;
/// and what was over home leaves it whole.
#[test]
fn homes_keys_in_each_layout() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    for layout in [0, 1, 2] {
        let mut r = ready_to_talk();
        r.app.set_value(Item::Layout, layout);
        r.app.set_value(Item::Light, 0);
        r.app.tick(5_000, &quiet());
        let whole = drawn(&mut r);
        assert!(whole.iter().any(|s| s == "145.500") && whole.iter().any(|s| s.contains("Club repeater")), "{whole:?}");
        // hold 2, the power round to where it was: its notes over home, and gone
        assert_eq!([held(&mut r, 2), held(&mut r, 2), held(&mut r, 2)].map(|p| p.is_some()), [true; 3]);
        drawn(&mut r);
        r.app.tick(20_000, &quiet());
        assert_eq!(drawn(&mut r), whole, "layout {layout}");
        // PTT, and home again
        r.app.key(Ev::Down(Key::Ptt));
        assert_eq!(r.app.screen(), Screen::Tx, "layout {layout}");
        assert_eq!(r.app.strip(), None);
        r.app.tick(21_000, &Live { tx_state: 1, ..quiet() });
        drawn(&mut r);
        r.app.key(Ev::Up(Key::Ptt));
        r.app.tick(21_500, &quiet());
        assert_eq!(r.app.screen(), Screen::Home, "layout {layout}");
        let w = drawn(&mut r);
        // (all of home, but the state words (and what they leave a name), the status bar and the hints: the watch waits a while after it)
        let cards = |v: &[String]| v.iter().skip_while(|s| *s != "A").take_while(|s| *s != "EXIT").filter(|s| !["idle", "paused", "broadcast"].contains(&s.as_str())).cloned().collect::<Vec<_>>();
        let (was, is) = (cards(&whole), cards(&w));
        let cut = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|r| r.is_empty() || r.starts_with(' ')); // (at a word's end)
        assert!(was.len() > 10);
        assert!(is.len() == was.len() && is.iter().zip(&was).all(|(a, b)| cut(a, b) || cut(b, a)), "layout {layout}: {is:?} {was:?}");
        // a call on B, # pauses the watch
        r.app.tick(60_000, &Live { rx: [false, true, false], ..quiet() });
        assert!(drawn(&mut r).iter().any(|s| s.starts_with("RX")), "layout {layout}");
        tap(&mut r, Key::Hash);
        let w = drawn(&mut r);
        assert!(w.iter().any(|s| s == "paused"), "layout {layout}: {w:?}");
        // the broadcast's seek
        let (mut r, t) = on_broadcast();
        r.app.set_value(Item::Layout, layout);
        r.app.set_value(Item::Theme, 0);
        tap(&mut r, Key::Side2);
        r.app.tick(t + 100, &quiet());
        let w = drawn(&mut r);
        assert!(w.iter().any(|s| s == "seeking"), "layout {layout}: {w:?}");
    }
}

// ---- Everyday settings: Ferrite's own, from its record, which Console could already write ----

/// The record as a version before v0.71 leaves it, holding what Console wrote while the radio didn't use it.
fn from_an_older_version(r: &mut Rt880, s: &ferrite_app_c::settings::Settings) {
    r.app.save_now();
    let vals = r.spi.sector(META)[64 + 2..64 + 2 + rt880_app::model::ITEMS].to_vec();
    r.app.store_mut().save_settings(s, &vals).unwrap();
    r.spi.sector(META)[64 + 63] = 0xFF;
    r.restart();
}

/// MENU to the row with this path; the screen then, and what a toast there says.
fn menu(r: &mut Rt880, path: &str) -> (Screen, Option<(String, String)>) {
    r.app.tick(r.app.last_input() + 3_000, &quiet()); // the one before is gone
    while r.app.screen() != Screen::Home {
        // (text entry isn't left by a hold)
        if r.app.screen() == Screen::Text { tap(r, Key::Exit) } else { hold(r, Key::Exit) }
    }
    tap(r, Key::Menu);
    typed(r, path);
    let mut c = Console::open(r);
    (r.app.screen(), readback(&mut c, r).toast.map(|t| (t.head, t.body)))
}

/// DISP-18.2, DISP-18.3: the Colour theme's colour, MENU 0 7 1 2: live as it is picked, kept, and Console's at once; greyed in
/// any other theme. What a record from before says of it was never seen, and doesn't count.
#[test]
fn the_colour_themes_colour() {
    use ferrite_ui_c::theme;
    use rt880_app::model::{Item, COLORS};
    let _t = theme_lock();
    assert!(ferrite_app_c::settings::COLORS.iter().eq(COLORS), "Ferrite's names");
    assert_eq!(COLORS.len(), theme::COLORS.len());
    let mut r = ready_to_talk();
    assert_eq!(menu(&mut r, "0712"), (Screen::Group(71), said("Colour", "Colour theme only")));
    assert_eq!(menu(&mut r, "0711").0, Screen::Edit(Item::Theme));
    r.app.key(Ev::Down(Key::Down)); // round to the last: Colour
    tap(&mut r, Key::Menu);
    assert_eq!((theme::get(), theme::color()), (theme::COLOR, 0));
    assert_eq!(menu(&mut r, "0712").0, Screen::Edit(Item::Color));
    r.app.key(Ev::Down(Key::Down));
    assert_eq!(theme::color(), 9, "live");
    assert!(drawn(&mut r).iter().any(|s| s == "Ultraviolet"));
    tap(&mut r, Key::Exit);
    assert_eq!(theme::color(), 0, "as it was");
    menu(&mut r, "0712");
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Menu);
    r.app.tick(r.app.last_input() + 100, &quiet());
    theme::set_color(0);
    r.restart();
    assert_eq!((theme::color(), r.app.value(Item::Color)), (1, 1), "kept");
    // Console's
    let mut con = Console::open(&mut r);
    let mut s = read_settings(&mut r, &mut con);
    assert_eq!((s.theme, s.theme_color), (theme::COLOR, 1));
    s.theme_color = 3;
    write_settings(&mut r, &mut con, &s);
    assert_eq!(theme::color(), 3);
    from_an_older_version(&mut r, &s);
    let mut con = Console::open(&mut r);
    assert_eq!((theme::get(), theme::color(), read_settings(&mut r, &mut con).theme_color), (theme::COLOR, 0, 0));
    // and from then on it does
    s.theme_color = 4;
    write_settings(&mut r, &mut con, &s);
    r.restart();
    assert_eq!(theme::color(), 4);
    theme::set(0);
    theme::set_color(0);
}

/// Settings that worked from Console alone, on the radio too: On transmit, Dim, Dark after (greyed while Dim is off), the
/// clock's hours and the callsign, each at once, kept, and what Console reads. The callsign is typed as Ferrite's
/// (SETUP-12): capitals, digits, "-" and "/", no spaces.
#[test]
fn the_rows_for_what_console_alone_could_set() {
    use ferrite_app_c::settings as fs;
    use rt880_app::model::{Item, DIM_OFF};
    let _t = theme_lock();
    let say = |m: u8| match m {
        0 => "Never".to_string(),
        60 => "1 h".to_string(),
        m => format!("{m} min"),
    };
    assert_eq!(DIM_OFF.map(String::from).to_vec(), fs::DIM_OFF_TIMES.iter().map(|&m| say(m)).collect::<Vec<_>>());
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 1); // 5 s
    let up = |r: &mut Rt880, path: &str, it: Item| {
        assert_eq!(menu(r, path).0, Screen::Edit(it), "{path}");
        r.app.key(Ev::Down(Key::Up));
        tap(r, Key::Menu);
        r.app.key(Ev::Long(Key::Exit));
    };
    // greyed until Dim is on; then the screen dims, and goes dark a minute later
    assert_eq!(menu(&mut r, "0747"), (Screen::Group(74), said("Dark after", "Dim is off")));
    r.app.key(Ev::Long(Key::Exit));
    let full = r.app.backlight_duty();
    let after = |r: &mut Rt880, s: u32| {
        r.app.tick(r.app.last_input() + s * 1000, &quiet());
        (r.app.dark(), r.app.backlight_duty())
    };
    assert_eq!(after(&mut r, 6), (true, 0));
    tap(&mut r, Key::Digit(1)); // only wakes it
    up(&mut r, "0746", Item::Dim);
    assert!(matches!(after(&mut r, 3600), (false, d) if d < full && d > 0), "dim, for ever");
    tap(&mut r, Key::Digit(1));
    up(&mut r, "0747", Item::DimOff);
    assert!(!after(&mut r, 60).0);
    assert!(after(&mut r, 66).0, "dark a minute after the 5 s");
    tap(&mut r, Key::Digit(1));
    // a transmission darkens the screen with On transmit off
    up(&mut r, "0743", Item::TxLight);
    let keyed = Live { tx_state: 1, ..quiet() };
    type_mhz(&mut r, "145.5");
    r.app.key(Ev::Down(Key::Ptt));
    r.app.tick(r.app.last_input() + 100, &keyed);
    assert!(r.app.dark());
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(r.app.last_input() + 200, &quiet());
    assert!(!r.app.dark());
    // 12 h on the status bar
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::CLOCK, &(1_797_811_200u32 + 20 * 3600).to_le_bytes()).status, 0);
    up(&mut r, "066", Item::Clock);
    let words = drawn(&mut r);
    assert!(words.iter().any(|s| s.contains("8:0")) && !words.iter().any(|s| s.contains("20:0")), "{words:?}");
    // the callsign
    assert_eq!(menu(&mut r, "0861").0, Screen::Text);
    typed(&mut r, "2");
    r.app.tick(r.app.last_input() + 1_100, &quiet());
    typed(&mut r, "1");
    tap(&mut r, Key::Star);
    let words = drawn(&mut r);
    for want in ["Callsign", "A-", "-/1", "2/10"] {
        assert!(words.iter().any(|s| s == want), "{want}: {words:?}");
    }
    tap(&mut r, Key::Hash);
    typed(&mut r, "7");
    tap(&mut r, Key::Hash);
    typed(&mut r, "9");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Group(86));
    assert!(drawn(&mut r).iter().any(|s| s == "A-7W"));
    r.app.save_now();
    r.restart();
    let mut c = Console::open(&mut r);
    let s = read_settings(&mut r, &mut c);
    assert_eq!((s.callsign.as_bytes(), s.dim, s.dim_off, s.tx_light, s.clock), (&b"A-7W"[..], true, 1, false, 1));
    assert_eq!(s, stored(&mut r));
}

/// A screen that runs from RAM (overlay.rs, v0.89) is neither loaded nor run on the air. PTT over one shows Transmit; let go,
/// the screen is there again, but gets no key and isn't drawn until the transmitter is off (the over's end is still going
/// out). The link has none loaded then either.
#[test]
fn pages_wait_for_the_transmitter() {
    use ferrite_core_c::link::data;
    use rt880_app::overlay;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    let keyed = || Live { tx_state: 1, ..quiet() };
    let later = |r: &mut Rt880, l: &Live| r.app.tick(r.app.last_input() + 100, l);
    type_mhz(&mut r, "145.5");
    for (path, screen) in [("098", Screen::About), ("00", Screen::Status), ("0861", Screen::Text)] {
        let at = menu(&mut r, path).0;
        assert_eq!(at, screen, "{path}");
        later(&mut r, &quiet());
        let was = drawn(&mut r);
        cmds(&mut r);
        r.app.key(Ev::Down(Key::Ptt));
        assert_eq!((r.app.screen(), cmds(&mut r)), (Screen::Tx, vec![rt880_app::Cmd::Tx(true)]), "{path}");
        later(&mut r, &keyed());
        assert!(drawn(&mut r).iter().any(|s| s == "Release to stop"), "Transmit is in the program flash");
        let mut c = Console::open(&mut r);
        assert_eq!(c.one(&mut r, msg::DATA_READ, &[overlay::ASK]).status, 7, "asked for the pages while keyed: busy");
        r.app.key(Ev::Up(Key::Ptt));
        assert_eq!((r.app.screen(), cmds(&mut r)), (at, vec![rt880_app::Cmd::Tx(false)]), "{path}");
        // the pass that let go: still on
        later(&mut r, &keyed());
        assert_eq!(drawn(&mut r), Vec::<String>::new(), "{path}: not drawn, nor called missing");
        tap(&mut r, Key::Down);
        assert_eq!(r.app.screen(), at);
        assert_eq!(c.one(&mut r, msg::DATA_READ, &[overlay::ASK]).status, 7);
        assert_eq!(c.one(&mut r, msg::DATA_READ, &[data::CRC, 0, 0, 0, 0, 0, 0, 1, 0]).status, 7, "64 KB read on the air: no");
        let page = [&[data::ERASE][..], &overlay::PART.to_le_bytes()].concat();
        assert_eq!(c.one(&mut r, msg::DATA_WRITE, &page).status, 7, "nor written");
        // off: drawn whole, as it was
        later(&mut r, &quiet());
        assert_eq!(drawn(&mut r).len(), was.len(), "{path}");
        assert_eq!(c.one(&mut r, msg::DATA_READ, &[overlay::ASK]).status, 0);
        // stopped by the radio itself: the same
        r.app.key(Ev::Down(Key::Ptt));
        later(&mut r, &keyed());
        r.app.tick(r.app.last_input() + 200, &Live { tx_state: 2, tx_why: "the radio's time limit", ..quiet() });
        assert_eq!(r.app.screen(), at);
        assert!(drawn(&mut r).iter().any(|s| s == "Transmit stopped"), "{path}");
        r.app.key(Ev::Up(Key::Ptt));
        cmds(&mut r);
        later(&mut r, &quiet());
    }
}

/// The key lock's modes as Ferrite's (KEY-13, KEY-14): hold # locks the keypad at once, and while its popup shows * locks
/// PTT too, 0 all but PTT. The keypad's leaves SIDE1: the monitor, the squelch with ▲▼; not SIDE2 (ferrite#833: a bump of
/// it scanned, held it opened the counter). PTT keys as ever in the first two; in the last it doesn't, but a release always
/// unkeys. Hold # unlocks all of them.
#[test]
fn the_key_locks_modes() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 0);
    type_mhz(&mut r, "145.5");
    let keys = |r: &mut Rt880| {
        r.app.key(Ev::Down(Key::Ptt));
        let on = r.app.screen() == Screen::Tx;
        r.app.key(Ev::Up(Key::Ptt));
        assert_eq!(r.app.screen(), Screen::Home);
        on
    };
    let popup = |r: &mut Rt880, head: &str, body: &str| {
        let w = drawn(r);
        assert!(w.iter().any(|s| s == head) && (body.is_empty() || w.iter().any(|s| s == body)), "{head}, {body}: {w:?}");
    };
    let wait = |r: &mut Rt880, ms: u32| {
        let t = r.app.last_input() + ms;
        r.app.tick(t, &quiet())
    };
    let f = r.app.slot(0).f;
    // the keypad
    hold(&mut r, Key::Hash);
    popup(&mut r, "Keypad locked", "* all \u{b7} 0 all but PTT");
    wait(&mut r, 3_100);
    drawn(&mut r);
    tap(&mut r, Key::Digit(0)); // too late to choose
    tap(&mut r, Key::Star);
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(0).f, r.app.muted()), (Screen::Home, f, 0));
    popup(&mut r, "Keys locked", "Hold # to unlock");
    assert!(keys(&mut r), "PTT");
    let sq = r.app.slot(0).sq;
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Short(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    r.app.key(Ev::Short(Key::Side1));
    r.app.key(Ev::Up(Key::Side1));
    assert_eq!((r.app.slot(0).sq, r.app.monitor()), (sq + 1, 0));
    tap(&mut r, Key::Side1);
    assert_ne!(r.app.monitor(), 0);
    tap(&mut r, Key::Side1);
    // SIDE2 is locked: no scan, no counter
    wait(&mut r, 3_000);
    drawn(&mut r);
    tap(&mut r, Key::Side2);
    assert!(!r.app.scanning());
    popup(&mut r, "Keys locked", "Hold # to unlock");
    hold(&mut r, Key::Side2);
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!((r.app.screen(), r.app.scanning()), (Screen::Home, false));
    // on HF SIDE1 + ▲▼ is the step: locked
    r.app.set_freq(0, 710_000);
    r.app.set_mode(0, 2);
    assert!(r.app.slot(0).hf());
    let step = r.app.value(Item::Step);
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    r.app.key(Ev::Up(Key::Side1));
    assert_eq!(r.app.value(Item::Step), step);
    r.app.set_freq(0, 14_550_000);
    r.app.set_mode(0, 0);
    hold(&mut r, Key::Hash);
    popup(&mut r, "Keys unlocked", "");
    assert!(!r.app.locked());
    // all but PTT, then PTT too
    for (k, body, ptt) in [(Key::Digit(0), "PTT works", true), (Key::Star, "PTT too", false)] {
        hold(&mut r, Key::Hash);
        tap(&mut r, k);
        popup(&mut r, "All keys locked", body);
        wait(&mut r, 3_000);
        drawn(&mut r);
        tap(&mut r, Key::Side1);
        popup(&mut r, "Keys locked", "Hold # to unlock");
        tap(&mut r, Key::Side2);
        assert_eq!((r.app.monitor(), r.app.scanning(), r.app.muted()), (0, false, 0));
        assert_eq!(keys(&mut r), ptt);
        cmds(&mut r);
        r.app.key(Ev::Down(Key::Ptt));
        assert_eq!(cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)), ptt);
        r.app.key(Ev::Up(Key::Ptt));
        assert!(r.app.locked());
        hold(&mut r, Key::Hash);
        assert!(!r.app.locked() && keys(&mut r));
    }
    // the auto lock is the keypad's, and a start is unlocked
    hold(&mut r, Key::Hash);
    r.restart();
    assert!(!r.app.locked());
}

/// BCR-32: the broadcast's fixed gain, as Ferrite's scale: 1 the chip's most, 10 its least (index 26), 0 its own AGC again;
/// told once, again after the chip was off, and again if it refused. A chip on Auto from its start is told nothing.
#[test]
fn a_broadcasts_fixed_gain() {
    use rt880_app::fm::Gain;
    let mut fm = Fm::new(9850, &[9850]);
    let mut g = Gain::NEW;
    let step = |fm: &mut Fm, g: &mut Gain, want: u8| {
        g.want = want;
        g.step(&mut fm.chip, &mut fm.bus.clone());
        g.step(&mut fm.chip, &mut fm.bus.clone());
        std::mem::take(&mut fm.bus.0.borrow_mut().agc)
    };
    assert!(step(&mut fm, &mut g, 0).is_empty());
    assert_eq!(step(&mut fm, &mut g, 1), [[1, 0]]);
    assert_eq!(step(&mut fm, &mut g, 10), [[1, 26]]);
    assert_eq!(step(&mut fm, &mut g, 5), [[1, 11]]);
    assert_eq!(step(&mut fm, &mut g, 0), [[0, 0]]);
    step(&mut fm, &mut g, 3);
    g.off();
    assert!(step(&mut fm, &mut g, 0).is_empty(), "it starts on its own");
    assert_eq!(step(&mut fm, &mut g, 3), [[1, 5]]);
    fm.bus.0.borrow_mut().refuse = true;
    assert_eq!(step(&mut fm, &mut g, 4), [[1, 8]], "refused, then taken");
}

/// The broadcast's AGC and Radio monitor (0 2 6 2, 0 2 6 3): the radio's rows and Console's settings are one. With Radio
/// monitor off the other slots are received and not heard while the broadcast plays, nothing else muted; on, as it always
/// was. Watch on Zones is Watch then. What a record from before says of the two was never heard, and doesn't count.
#[test]
fn a_broadcasts_agc_and_radio_monitor() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let (mut r, _) = on_broadcast();
    assert_eq!((r.app.muted(), r.app.fm_gain()), (0, 0), "as it was");
    menu(&mut r, "026");
    let w = drawn(&mut r);
    assert!(w.iter().any(|s| s == "Auto") && w.iter().any(|s| s == "Radio monitor"), "{w:?}");
    assert_eq!(menu(&mut r, "0262").0, Screen::Edit(Item::FmAgc));
    typed(&mut r, "7");
    tap(&mut r, Key::Menu);
    assert_eq!(menu(&mut r, "0263").0, Screen::Edit(Item::FmMonitor));
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Long(Key::Exit));
    assert_eq!((r.app.fm_gain(), r.app.muted()), (7, 0b011), "C plays, A and B are quiet");
    r.app.tick(r.app.last_input() + 10_000, &Live { rx: [false, true, false], ..quiet() });
    let w = drawn(&mut r);
    assert!(w.iter().any(|s| s == "RX") && !w.iter().any(|s| s == "Muted"), "received: {w:?}");
    r.app.set_value(Item::Watch, 3);
    assert_eq!((r.app.zones_on(), r.app.watch_mask()), (false, 0b011));
    r.app.save_now();
    r.restart();
    let mut c = Console::open(&mut r);
    let mut s = read_settings(&mut r, &mut c);
    assert_eq!((s.fm_agc, s.fm_monitor), (7, false));
    // no broadcast: heard as ever
    r.app.set_freq(2, 14_550_000);
    r.app.set_mode(2, 0);
    assert_eq!((r.app.muted(), r.app.zones_on()), (0, true));
    // Console's
    (s.fm_agc, s.fm_monitor) = (2, true);
    write_settings(&mut r, &mut c, &s);
    assert_eq!((r.app.value(Item::FmAgc), r.app.value(Item::FmMonitor), r.app.fm_gain()), (2, 1, 2));
    s.fm_monitor = false;
    from_an_older_version(&mut r, &s);
    assert_eq!((r.app.value(Item::FmAgc), r.app.value(Item::FmMonitor)), (0, 1));
}

/// The airband's 8.33 kHz channels (VFO-18.2, VFO-18.3; MENU 0 7 3 5): on that step home shows their names, 118.010 for
/// 118.00833, in each layout and while it scans, and a name typed is its channel; on another step, or with Frequency
/// chosen, the frequency itself. The radio's setting is Console's; what an older record says of it was never seen.
#[test]
fn the_airbands_channel_names() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 0);
    r.app.set_mode(0, 2);
    r.app.set_freq(0, 11_800_833);
    r.app.set_value(Item::Step, 3);
    let has = |r: &mut Rt880, s: &str| {
        r.app.set_value(Item::Theme, 0); // drawn whole
        drawn(r).iter().any(|x| x.split(' ').any(|x| x == s))
    };
    let go_home = |r: &mut Rt880| {
        r.app.tick(r.app.last_input() + 3_000, &quiet());
        while r.app.screen() != Screen::Home {
            hold(r, Key::Exit);
        }
    };
    for freq in [false, true] {
        // (B, 118.01667)
        r.app.set_mode(1, 2);
        r.app.set_freq(1, 11_801_667);
        tap(&mut r, Key::Slot);
        r.app.set_value(Item::Step, 3);
        go_home(&mut r);
        for layout in [0, 1, 2] {
            r.app.set_value(Item::Layout, layout);
            for (name, f) in [("118.010", "118.008"), ("118.015", "118.016")] {
                assert_eq!((has(&mut r, name), has(&mut r, f)), (!freq, freq), "layout {layout}, {name}");
            }
        }
        r.app.set_value(Item::Layout, 0);
        for _ in 0..3 {
            if r.app.active() != 0 {
                tap(&mut r, Key::Slot);
            }
        }
        assert_eq!(r.app.active(), 0);
        // typed
        for (t, name, f) in [("118.010", 11_800_833, 11_801_000), ("118.005", 11_800_000, 11_800_500), ("118.015", 11_801_667, 11_801_500), ("118.020", 11_802_000, 11_802_000), ("121.500", 12_150_000, 12_150_000), ("118.00833", 11_800_833, 11_800_833)] {
            go_home(&mut r);
            type_mhz(&mut r, t);
            assert_eq!(r.app.slot(0).f, if freq { f } else { name }, "{t}");
        }
        // a scan's
        tap(&mut r, Key::Side2);
        assert_eq!(r.app.screen(), Screen::Scan);
        let f = r.app.slot(0).f;
        let name = ferrite_core_c::freq::channel_name(f).unwrap() / 100;
        assert_eq!(has(&mut r, &format!("{}.{:03}", name / 1000, name % 1000)), !freq, "{f}");
        tap(&mut r, Key::Side2);
        // on another step it is a frequency
        go_home(&mut r);
        r.app.set_value(Item::Step, 4);
        type_mhz(&mut r, "118.010");
        assert_eq!(r.app.slot(0).f, 11_801_000);
        r.app.set_freq(0, 11_800_833);
        assert!(has(&mut r, "118.008"));
        r.app.set_value(Item::Step, 3);
        if !freq {
            assert_eq!(menu(&mut r, "0735").0, Screen::Edit(Item::AirFreq));
            r.app.key(Ev::Down(Key::Up));
            tap(&mut r, Key::Menu);
        }
    }
    let mut c = Console::open(&mut r);
    let mut s = read_settings(&mut r, &mut c);
    assert!(s.air_freq);
    s.air_freq = false;
    write_settings(&mut r, &mut c, &s);
    assert_eq!(r.app.value(Item::AirFreq), 0);
    s.air_freq = true;
    write_settings(&mut r, &mut c, &s);
    r.restart();
    assert_eq!(r.app.value(Item::AirFreq), 1);
    from_an_older_version(&mut r, &s);
    assert_eq!(r.app.value(Item::AirFreq), 0);
}

/// The S-meter in dBm (MENU 0 7 3 1, SQL-12.3): each layout's S readings are the number then, the large card's in its bars'
/// place, and Console's cards say the same. The radio's setting is Console's; an older record's was never seen.
#[test]
fn the_s_meter_in_dbm() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 0);
    let call = Live { rx: [true, true, false], rssi: [-93, -101, -127], ..quiet() };
    let words = |r: &mut Rt880| {
        r.app.tick(r.app.last_input() + 5_000, &call);
        r.app.set_value(Item::Theme, 0); // drawn whole
        drawn(r)
    };
    let has = |w: &[String], s: &str| w.iter().any(|x| x == s);
    let bars = |r: &mut Rt880| {
        let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
        r.app.set_value(Item::Theme, 0);
        r.app.render(&mut fb);
        (0..180).filter(|x| fb.px[(25 + 111) * 240 + 15 + x] != fb.px[(25 + 111) * 240 + 228]).count() > 90
    };
    let w = words(&mut r);
    assert!(has(&w, "S5") && has(&w, "S4") && bars(&mut r), "{w:?}");
    menu(&mut r, "073");
    assert!(drawn(&mut r).iter().any(|s| s == "Bars"));
    assert_eq!(menu(&mut r, "0731").0, Screen::Edit(Item::MeterDbm));
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Long(Key::Exit));
    let w = words(&mut r);
    assert!(has(&w, "-93 dBm") && has(&w, "-101 dBm") && !has(&w, "S5") && !bars(&mut r), "{w:?}");
    let mut c = Console::open(&mut r);
    let ui = readback(&mut c, &mut r);
    assert_eq!((&ui.cards[0]["s"], &ui.cards[1]["s"]), (&"-93 dBm".into(), &"-101 dBm".into()));
    r.app.set_value(Item::Layout, 1);
    assert!(has(&words(&mut r), "-93 dBm"));
    r.app.set_value(Item::Layout, 2);
    let w = words(&mut r);
    assert!(has(&w, "RX -93 dBm") && has(&w, "RX -101 dBm"), "{w:?}");
    r.app.set_value(Item::Layout, 0);
    // Console's
    let mut s = read_settings(&mut r, &mut c);
    assert!(s.smeter_dbm);
    s.smeter_dbm = false;
    write_settings(&mut r, &mut c, &s);
    let w = drawn(&mut r);
    assert!(has(&w, "S5") && !has(&w, "-93 dBm"), "at once: {w:?}");
    s.smeter_dbm = true;
    write_settings(&mut r, &mut c, &s);
    r.restart();
    assert_eq!(r.app.value(Item::MeterDbm), 1);
    from_an_older_version(&mut r, &s);
    assert_eq!(r.app.value(Item::MeterDbm), 0);
}

/// Channel shows (MENU 0 2 4, CHAN-33): home shows a channel by its name, its number or its frequency in each layout, and
/// Console's cards the same; a VFO as ever. The radio's setting is Console's; an older record's was never seen.
#[test]
fn what_a_channel_shows() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    r.app.set_value(Item::Light, 0);
    let words = |r: &mut Rt880| {
        r.app.set_value(Item::Theme, 0); // drawn whole
        drawn(r)
    };
    let mut c = Console::open(&mut r);
    // B is on channel 5; large and small
    for on_b in [false, true] {
        if on_b {
            tap(&mut r, Key::Slot);
            assert_eq!(r.app.active(), 1);
        }
        for (v, want) in [(0, "Club repeater"), (1, "CH 005"), (2, "")] {
            r.app.set_value(Item::ChShows, v);
            for layout in [0, 1, 2] {
                r.app.set_value(Item::Layout, layout);
                let w = words(&mut r);
                let has = |s: &str| w.iter().any(|x| x.split(" \u{b7} ").any(|x| x == s));
                assert_eq!((has("Club repeater"), has("CH 005")), (v == 0, v == 1), "layout {layout}: {w:?}");
                assert!(w.iter().any(|x| x.starts_with("145.700")) && has("Repeaters") | (layout == 1 && !on_b) && has("98.500"), "{w:?}");
            }
            r.app.set_value(Item::Layout, 0);
            let ui = readback(&mut c, &mut r);
            assert_eq!((&ui.cards[1]["name"], &ui.cards[0]["name"]), (&want.into(), &"".into()));
        }
    }
    r.app.set_value(Item::ChShows, 0);
    assert_eq!(menu(&mut r, "024").0, Screen::Edit(Item::ChShows));
    r.app.key(Ev::Down(Key::Up));
    tap(&mut r, Key::Menu);
    let mut c = Console::open(&mut r);
    let mut s = read_settings(&mut r, &mut c);
    assert_eq!(s.ch_display, 1);
    s.ch_display = 2;
    write_settings(&mut r, &mut c, &s);
    r.restart();
    assert_eq!(r.app.value(Item::ChShows), 2);
    from_an_older_version(&mut r, &s);
    assert_eq!(r.app.value(Item::ChShows), 0);
}

// ---- CW ID, the transmit heat limit, the audio filters ----

/// The settings as Console writes them, from the defaults.
fn console_sets(r: &mut Rt880, f: impl Fn(&mut ferrite_app_c::settings::Settings)) {
    let mut c = Console::open(r);
    let mut s = read_settings(r, &mut c);
    f(&mut s);
    write_settings(r, &mut c, &s);
}

/// One over: PTT held `ms`, the radio side keyed with it; the callsign it is given at the release (and says it sent
/// whole), None when the transmitter goes off without one.
fn over(r: &mut Rt880, t: &mut u32, ms: u32) -> Option<String> {
    use rt880_app::Cmd;
    let on = Live { tx_state: 1, ..quiet() };
    r.app.tick(*t, &quiet());
    cmds(r);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(cmds(r), [Cmd::Tx(true)]);
    for k in (0..ms).step_by(500).chain([ms]) {
        r.app.tick(*t + k, &on);
    }
    *t += ms;
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(cmds(r), [Cmd::Tx(false)]);
    let id = String::from_utf8(r.app.cw_id().as_bytes().to_vec()).unwrap();
    let st = Console::open(r).one(r, msg::STATE, &[]).rest;
    assert_eq!(ferrite_console_core::state::parse(&st).unwrap().transmitting, !id.is_empty(), "as long as the callsign goes out");
    r.app.cw_id_done(!id.is_empty());
    r.app.tick(*t + 10, &quiet());
    (!id.is_empty()).then_some(id)
}

/// 0 8 6 2 (VOX-12, TONE-11): the callsign in CW as an over ends, by Ferrite's own sequencer's rule: off, once in 10
/// minutes, or each time. Only as a person's PTT is let go: never at a time-out, a cut or the dialler, never alone.
#[test]
fn cw_id_ends_an_over_when_ferrites_would() {
    use ferrite_core_c::path::{Act, Cause, Path, Rx, Sel, Steps};
    use ferrite_core_c::txseq::{Cfg, Kind, Req, TxSeq};
    use rt880_app::model::Item;
    use rt880_app::Cmd;
    for mode in 0..3u8 {
        let mut r = ready_to_talk();
        type_mhz(&mut r, "145.5");
        r.app.set_value(Item::Tot, 5);
        console_sets(&mut r, |s| {
            s.set_callsign(b"q0test");
            s.cw_id = mode;
        });
        let (mut seq, mut path) = (TxSeq::new(), Path::new());
        let f = 14_550_000;
        path.rx(Rx::Bk(Sel::rx(f)), Cause::ActiveSlot, 0, &mut Steps::default()).unwrap();
        let cfg = Cfg { timeout_s: 180, prealert_s: 0, end_tone: false, cw_id: mode != 0, cw_each: mode == 2, tail: false };
        let mut t = 10_000;
        let mut sent = vec![];
        for (k, wait) in [0, 5_000, 200_000, 380_000, 20_000, 596_000, 1_000, 700_000].into_iter().enumerate() {
            t += wait;
            let req = Req { tx: f, rx: f, kind: Kind::Voice, person: true, confirmed: false, am: false, rx_only: false, busy: false, hf_si: false, si_on: false, region: ferrite_core_c::txplan::Region::Uk, extend: false, cal_ok: true, cal_window: true, batt_ok: true, power: 0 };
            seq.key(&req, &mut path, t, &mut Steps::default()).unwrap();
            let id = over(&mut r, &mut t, 3_000);
            let mut s = Steps::default();
            seq.release(&cfg, &mut path, t, &mut s);
            assert_eq!(id.is_some(), s.as_slice().contains(&Act::CwId), "setting {mode}, over {k}");
            assert!(id.is_none_or(|i| i == "Q0TEST"));
            sent.push(s.as_slice().contains(&Act::CwId));
        }
        assert_eq!(sent.iter().filter(|&&s| s).count(), [0, 4, 8][mode as usize], "{sent:?}");
        // nobody at PTT for an hour: nothing is keyed
        for k in 0..3_600 {
            r.app.tick(t + k * 1_000, &quiet());
        }
        assert!(!cmds(&mut r).iter().any(|c| matches!(c, Cmd::Tx(_) | Cmd::TxEmergency | Cmd::Dtmf(_))));
        assert!(r.app.cw_id().is_empty());
    }
}

/// What ends or leaves out a CW ID: one cut short is due again at the next release; none at the time-out (the transmitter
/// just goes off) nor so near it that it would run past it, none on a low battery, none after the radio's own stop; and
/// while it goes out the radio is transmitting for Console too.
#[test]
fn a_cw_id_keeps_to_the_limits() {
    use rt880_app::model::Item;
    use rt880_app::Cmd;
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    r.app.set_value(Item::Tot, 0); // 30 s
    console_sets(&mut r, |s| {
        s.set_callsign(b"Q0TEST");
        s.cw_id = 1;
    });
    let on = Live { tx_state: 1, ..quiet() };
    let mut t = 10_000;
    // PTT held `ms` more than a minute after the last; the time then
    let mut key = |r: &mut Rt880, ms: u32, on: &Live| {
        t += 60_000;
        r.app.tick(t, &quiet());
        r.app.key(Ev::Down(Key::Ptt));
        for k in (0..=ms).step_by(500) {
            r.app.tick(t + k, on);
        }
        cmds(r);
        t += ms;
        t
    };
    // PTT or EXIT ended it: not sent, so due again
    for _ in 0..2 {
        key(&mut r, 2_000, &on);
        r.app.key(Ev::Up(Key::Ptt));
        assert_eq!(r.app.cw_id().as_bytes(), b"Q0TEST");
        let mut c = Console::open(&mut r);
        assert_eq!(readback(&mut c, &mut r).popup.map(|p| (p.head, p.body)), said("CW ID", "Q0TEST"));
        assert!(ferrite_console_core::state::parse(&c.one(&mut r, msg::STATE, &[]).rest).unwrap().transmitting);
        assert_eq!(c.one(&mut r, msg::REBOOT, &[]).status, Status::Busy as u8);
        r.app.cw_id_done(false);
        assert!(r.app.cw_id().is_empty() && readback(&mut c, &mut r).popup.is_none());
        assert!(!ferrite_console_core::state::parse(&c.one(&mut r, msg::STATE, &[]).rest).unwrap().transmitting);
    }
    // its own length and what goes round it fit inside the 30 s, or it stays out
    let id = ferrite_core_c::tonegen::cw_ms(b"Q0TEST", ferrite_core_c::tonegen::CW_WPM);
    assert!((3_000..9_000).contains(&id), "{id}");
    let most = ferrite_core_c::tonegen::END_TONES.iter().map(|e| e.iter().map(|s| s.1 as u32).sum::<u32>()).max().unwrap() + 800;
    let last = (30_000 - id - most) / 500 * 500;
    key(&mut r, last + 500, &on);
    r.app.key(Ev::Up(Key::Ptt));
    assert!(r.app.cw_id().is_empty());
    let mut c = Console::open(&mut r);
    assert_eq!(readback(&mut c, &mut r).toast.map(|p| (p.head, p.body)), said("No CW ID", "too near a time limit"));
    // the time-out: off at once, and PTT let go after it sends nothing
    let t = key(&mut r, 29_500, &on);
    r.app.tick(t + 500, &on);
    assert_eq!(cmds(&mut r), [Cmd::TxCut, Cmd::Sound(rt880_app::sounds::ALERT)]);
    r.app.key(Ev::Up(Key::Ptt));
    assert!(cmds(&mut r).is_empty() && r.app.cw_id().is_empty());
    // stopped by the radio side
    let t = key(&mut r, 2_000, &on);
    r.app.tick(t, &Live { tx_state: 2, tx_why: "PTT let go", ..quiet() });
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(cmds(&mut r), [Cmd::Sound(rt880_app::sounds::REFUSED)], "said with a beep, nothing sent");
    assert!(r.app.cw_id().is_empty());
    // the battery
    for low in [Live { battery_low: true, ..on }, Live { battery_cutoff: true, ..on }] {
        key(&mut r, 2_000, &low);
        r.app.key(Ev::Up(Key::Ptt));
        assert!(r.app.cw_id().is_empty());
    }
    key(&mut r, last, &on);
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.app.cw_id().as_bytes(), b"Q0TEST", "still due");
}

/// MENU 0 8 6 2: with no callsign, or N0CALL, the row is grey, says so and doesn't open, and
/// nothing is sent whatever Console set; with one it is chosen on the radio too, and kept.
#[test]
fn cw_id_needs_a_callsign() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    let mut t = 10_000;
    let open = |r: &mut Rt880, d: u8| {
        if r.app.screen() != Screen::Home {
            r.app.key(Ev::Long(Key::Exit));
        }
        r.app.tick(r.app.last_input() + 3_000, &quiet());
        tap(r, Key::Menu);
        typed(r, "086");
        tap(r, Key::Digit(d));
        let mut c = Console::open(r);
        let ui = readback(&mut c, r);
        (r.app.screen(), ui.toast.as_ref().map(|t| (t.head.clone(), t.body.clone())), ui.rows.into_iter().find(|x| x.sel))
    };
    for call in [&b""[..], b"N0CALL"] {
        console_sets(&mut r, |s| {
            s.set_callsign(call);
            s.cw_id = 2;
        });
        if r.app.screen() != Screen::Home {
            r.app.key(Ev::Long(Key::Exit));
        }
        assert_eq!(over(&mut r, &mut t, 2_000), None);
        t += 40_000;
        r.app.tick(t, &quiet());
        let (s, say, row) = open(&mut r, 2);
        assert_eq!((s, say), (Screen::Group(86), said("CW ID", "set a callsign first")));
        assert!(row.unwrap().grey);
        assert!(drawn(&mut r).contains(&"set a callsign first".to_string()));
    }

    console_sets(&mut r, |s| {
        s.set_callsign(b"Q0TEST");
        s.cw_id = 0;
    });
    assert_eq!(open(&mut r, 2).0, Screen::Edit(Item::CwId));
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Menu);
    assert_eq!(stored(&mut r).cw_id, 1);
    r.restart();
    assert_eq!(r.app.value(Item::CwId), 1);
    // a value Ferrite has none for: off
    console_sets(&mut r, |s| s.cw_id = 7);
    assert_eq!(r.app.value(Item::CwId), 0);
    // what a version that sent none had stored was seen working by nobody: off
    console_sets(&mut r, |s| s.cw_id = 2);
    assert_eq!(r.app.value(Item::CwId), 2);
    let s = stored(&mut r);
    from_an_older_version(&mut r, &s);
    assert_eq!(r.app.value(Item::CwId), 0);
}

/// TX-38: Ferrite's duty limit, step for step beside its own sequencer over hours of overs of all lengths and powers: the
/// warning 30 s before, the cut in the middle of an over, the refusal after it and when it lets go again.
#[test]
fn the_heat_limit_is_ferrites() {
    use ferrite_core_c::path::{Cause, Path, Rx, Sel, Steps};
    use ferrite_core_c::txplan::Refusal;
    use ferrite_core_c::txseq::{Cfg, Event, Kind, Req, TxSeq};
    use rt880_app::model::Item;
    use rt880_app::Cmd;
    let (f, on) = (14_550_000, Live { tx_state: 1, ..quiet() });
    let cfg = Cfg { timeout_s: 180, prealert_s: 0, end_tone: false, cw_id: false, cw_each: false, tail: false };
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    r.app.set_value(Item::Tot, 5); // 3 min
    let (mut seq, mut path) = (TxSeq::new(), Path::new());
    path.rx(Rx::Bk(Sel::rx(f)), Cause::ActiveSlot, 0, &mut Steps::default()).unwrap();
    let mut t = 60_000;
    r.app.tick(t, &quiet());
    let (mut warned, mut cut, mut refused, mut timed_out, mut rnd) = (0, 0, 0, 0, 12_345u32);
    let mut any = |lo: u32, hi: u32| {
        rnd = rnd.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        lo + (rnd >> 8) % (hi - lo)
    };
    for k in 0..400 {
        // an hour or so each: mostly High, mostly Mid, any
        let power = [2, 1, any(0, 3) as u8][k / 25 % 3];
        r.app.set_value(Item::Power, power);
        let req = Req { tx: f, rx: f, kind: Kind::Voice, person: true, confirmed: false, am: false, rx_only: false, busy: false, hf_si: false, si_on: false, region: ferrite_core_c::txplan::Region::Uk, extend: false, cal_ok: true, cal_window: true, batt_ok: true, power };
        let theirs = seq.key(&req, &mut path, t, &mut Steps::default());
        r.app.key(Ev::Down(Key::Ptt));
        let ours = cmds(&mut r).contains(&Cmd::Tx(true));
        assert_eq!(ours, theirs.is_ok(), "over {k}: {theirs:?}");
        let mut c = Console::open(&mut r);
        if !ours {
            assert_eq!(theirs, Err(Refusal::Hot));
            let p = readback(&mut c, &mut r).popup.unwrap();
            assert_eq!(p.head, "Transmitter cooling");
            assert_eq!(p.body, "again in a few minutes");
            r.app.key(Ev::Up(Key::Ptt));
            refused += 1;
            // the power is still chosen, and the dialler waits too
            held(&mut r, 2);
            cmds(&mut r);
            assert_eq!(r.app.slot(r.app.active()).power, (power + 1) % 3);
            r.app.set_value(Item::Power, power);
            assert_eq!(rt880_app::tx_refusal(&r.app).unwrap().0, "Transmitter cooling");
            // no sooner and no later than Ferrite's, five minutes at most
            for again in 1.. {
                t += 10_000;
                r.app.tick(t, &quiet());
                let theirs = seq.key(&req, &mut path, t, &mut Steps::default());
                seq.release(&cfg, &mut path, t, &mut Steps::default());
                r.app.key(Ev::Down(Key::Ptt));
                r.app.key(Ev::Up(Key::Ptt));
                // (refused: the beep that says so, and nothing else)
                assert_eq!(cmds(&mut r) == [Cmd::Sound(rt880_app::sounds::REFUSED)], theirs.is_err(), "over {k}, {again}0 s later");
                if theirs.is_ok() {
                    assert!(again <= 30);
                    break;
                }
            }
            continue;
        }
        let (held, mut live, mut said_it, mut warned_at) = (any(2, 380) * 500, on, false, 0);
        let t0 = t;
        while t - t0 < held {
            t += 500;
            let ev = seq.tick(&cfg, true, &mut path, t, &mut Steps::default());
            r.app.tick(t, &live);
            let cs = cmds(&mut r);
            let toast = readback(&mut c, &mut r).toast.map(|x| (x.head, x.body));
            let soon = toast == said("Transmitter hot", "under 30 s left");
            assert_eq!(soon && !said_it, ev == Some(Event::HotSoon), "over {k}");
            if soon && !said_it {
                warned_at = t;
            }
            said_it |= soon;
            assert!(!soon || t - warned_at < 5_000, "said once");
            match ev {
                Some(Event::Hot) => {
                    assert_eq!((cs, toast), (vec![Cmd::TxCut, Cmd::Sound(rt880_app::sounds::ALERT)], said("Transmitter hot", "transmit stopped")));
                    cut += 1;
                }
                Some(Event::Timeout) => {
                    assert_eq!((cs, toast), (vec![Cmd::TxCut, Cmd::Sound(rt880_app::sounds::ALERT)], said("Timeout", "transmit stopped")));
                    timed_out += 1;
                }
                Some(Event::HotSoon) => warned += 1,
                None => assert_eq!(cs, []),
                e => panic!("{e:?}"),
            }
            if matches!(ev, Some(Event::Hot | Event::Timeout)) {
                live = quiet();
                break;
            }
        }
        seq.release(&cfg, &mut path, t, &mut Steps::default());
        r.app.key(Ev::Up(Key::Ptt));
        r.app.tick(t, &quiet());
        assert_eq!(cmds(&mut r).len(), (live.tx_state == 1) as usize);
        let gap = any(1, 100) * 500;
        t += gap;
        r.app.tick(t, &quiet());
    }
    assert!(warned > 5 && cut > 5 && refused > 5 && timed_out > 5, "{warned} {cut} {refused} {timed_out}");
}

/// What it does to a 30 s time-out: 30 s sent and 30 s heard, over and over, is cut after 19 minutes at High and never at
/// Mid or Low; sent with hardly a pause, at High it lasts 5 minutes, at Mid 11, at Low 24.
#[test]
fn the_heat_limit_and_overs_of_30_s() {
    use rt880_app::model::Item;
    let on = Live { tx_state: 1, ..quiet() };
    // minutes until an over is cut or refused, in two hours
    let lasts = |power: u8, pause: u32| -> Option<u32> {
        let mut r = ready_to_talk();
        type_mhz(&mut r, "145.5");
        r.app.set_value(Item::Tot, 0);
        r.app.set_value(Item::Power, power);
        let start = 60_000;
        let mut t = start;
        r.app.tick(t, &quiet());
        while t - start < 7_200_000 {
            r.app.key(Ev::Down(Key::Ptt));
            let mut keyed = cmds(&mut r).contains(&rt880_app::Cmd::Tx(true));
            for _ in 0..60 {
                if keyed {
                    t += 500;
                    r.app.tick(t, &on);
                    keyed = cmds(&mut r).is_empty();
                }
            }
            let mut c = Console::open(&mut r);
            let ui = readback(&mut c, &mut r);
            r.app.key(Ev::Up(Key::Ptt));
            cmds(&mut r);
            if ui.toast.is_some_and(|x| x.head == "Transmitter hot" && x.body == "transmit stopped") || ui.popup.is_some_and(|p| p.head == "Transmitter cooling") {
                return Some((t - start) / 60_000);
            }
            r.app.tick(t, &quiet());
            for _ in 0..pause {
                t += 1_000;
                r.app.tick(t, &quiet());
            }
        }
        None
    };
    assert_eq!([2, 1, 0].map(|p| lasts(p, 30)), [Some(19), None, None]);
    assert_eq!([2, 1, 0].map(|p| lasts(p, 2)), [Some(5), Some(11), Some(24)]);
}

/// The callsign after an over and the dialler's digits heat it too, each in one go of the radio's loop; the readback has the
/// heat for the cable. A callsign that would fill it is left out.
#[test]
fn the_heat_counts_every_key_up() {
    use rt880_app::model::Item;
    let heat = |r: &mut Rt880| {
        let mut c = Console::open(r);
        readback_what(&mut c, r, 0).state["heat"].as_i64().unwrap()
    };
    let on = Live { tx_state: 1, ..quiet() };
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    r.app.set_value(Item::Power, 2);
    r.app.set_value(Item::Tot, 5);
    console_sets(&mut r, |s| {
        s.set_callsign(b"Q0TEST");
        s.cw_id = 2;
    });
    let mut t = 60_000;
    r.app.tick(t, &quiet());
    assert_eq!(heat(&mut r), 0);
    r.app.key(Ev::Down(Key::Ptt));
    r.app.tick(t, &on);
    t += 30_000;
    r.app.tick(t, &on);
    assert_eq!(heat(&mut r), 10);
    // the end tone, the callsign and the tail, 6 s of them
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.app.cw_id().as_bytes(), b"Q0TEST");
    r.app.cw_id_done(true);
    t += 6_000;
    r.app.tick(t, &quiet());
    assert_eq!(heat(&mut r), 12);
    // the dialler's 9 s
    t += 9_000;
    r.app.tick(t, &Live { dtmf_seq: 1, dtmf_ok: true, ..quiet() });
    assert_eq!(heat(&mut r), 15);
    // 15 s empty 7.5 s of it
    let quiet = Live { dtmf_seq: 1, dtmf_ok: true, ..quiet() };
    t += 15_000;
    r.app.tick(t, &quiet);
    assert_eq!(heat(&mut r), 12);
    // nearly full: the over ends without the callsign, which would fill it, and says so
    let on = Live { tx_state: 1, ..quiet };
    for ms in [170_000, 88_000] {
        r.app.cw_id_done(false);
        r.app.key(Ev::Down(Key::Ptt));
        r.app.tick(t, &on);
        t += ms;
        r.app.tick(t, &on);
        r.app.key(Ev::Up(Key::Ptt));
        r.app.tick(t, &quiet);
    }
    assert_eq!(heat(&mut r), 98);
    assert!(r.app.cw_id().is_empty());
    let mut c = Console::open(&mut r);
    assert_eq!(readback(&mut c, &mut r).toast.map(|p| (p.head, p.body)), said("No CW ID", "too near a time limit"));
}

/// SND-15 (0 8 9 6 to 8, Ferrite's 0 8 8 6 to 8): BK-A's REG_2B. With every filter in, the defaults and what a radio has
/// stored, it is what it always was: no transmit bit, and the receive de-emphasis alone out on FM and NFM. Each filter out
/// is its own bit, the high-passes only with no tone, or 55 Hz tail, for them to keep out.
#[test]
fn the_audio_filters_are_as_they_were_until_changed() {
    use rt880_app::model::{rx_af, Item, Slot, TX_AF};
    let mut r = ready_to_talk();
    type_mhz(&mut r, "145.5");
    let af = |r: &Rt880| (r.app.tx_extras().tx_af, r.app.tx_extras().rx_bass);
    assert_eq!(af(&r), (0, false));
    console_sets(&mut r, |s| *s = ferrite_app_c::settings::Settings::DEFAULT);
    assert_eq!(af(&r), (0, false));
    // the noise gate and the de-emphasis from Console: nothing of the radio's changes, and it says so (below)
    console_sets(&mut r, |s| (s.rx_gate, s.deemph) = (false, false));
    assert_eq!(af(&r), (0, false));
    r.restart();
    assert_eq!(af(&r), (0, false));

    let slot = |mode: u8, rx_tone: u16| Slot { mode, rx_tone, ..r.app.slot(0) };
    for mode in [0, 1] {
        for tone in [0, 885, 0x8013] {
            for tail in [false, true] {
                assert_eq!(rx_af(&slot(mode, tone), tail, false), Some(0x0100), "as it was");
                let out = if tone == 0 && !tail { 0x0500 } else { 0x0100 };
                assert_eq!(rx_af(&slot(mode, tone), tail, true), Some(out));
            }
        }
    }
    for mode in [2, 7] {
        assert_eq!((rx_af(&slot(mode, 0), false, false), rx_af(&slot(mode, 0), false, true)), (None, None), "AM keeps its own");
    }

    // each on the radio, kept, and Console sees it
    let a = r.app.active();
    for (d, it, bits) in [(6, Item::TxHpf, (4, false)), (7, Item::Preemph, (1, false)), (8, Item::RxHpf, (0, true))] {
        tap(&mut r, Key::Menu);
        typed(&mut r, "088");
        tap(&mut r, Key::Digit(d));
        assert_eq!((r.app.screen(), r.app.value(it)), (Screen::Edit(it), 1));
        tap(&mut r, Key::Down);
        tap(&mut r, Key::Menu);
        r.app.key(Ev::Long(Key::Exit));
        assert_eq!((r.app.value(it), af(&r)), (0, bits));
        let s = stored(&mut r);
        assert_eq!((s.tx_hpf, s.preemph, s.rx_hpf), (d != 6, d != 7, d != 8));
        r.restart();
        assert_eq!(af(&r), bits);
        console_sets(&mut r, |s| (s.tx_hpf, s.preemph, s.rx_hpf) = (true, true, true));
        assert_eq!(af(&r), (0, false));
    }
    // a tone sent keeps the transmit high-pass in, on either side of a repeater
    console_sets(&mut r, |s| (s.tx_hpf, s.preemph) = (false, false));
    assert_eq!(af(&r).0, 5);
    assert_eq!(TX_AF, 5);
    held(&mut r, 5);
    tap(&mut r, Key::Up);
    typed(&mut r, "885");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.slot(a).rx_tone, r.app.slot(a).tone, af(&r).0), (885, 0, 5), "one heard: nothing sent");
    r.app.set_value(Item::Tones, 0);
    r.app.set_value(Item::Tones, 3);
    assert_ne!(r.app.slot(a).tone, 0);
    assert_eq!(af(&r).0, 1);
}

/// What this radio can't do as Ferrite has it is a grey row that says why: dry transmit, the de-emphasis.
#[test]
fn the_filters_that_stay_say_why() {
    let _t = theme_lock();
    let mut r = Rt880::new();
    for (d, name) in [(5, "Dry TX"), (9, "De-emphasis")] {
        r.app.tick(r.app.last_input() + 3_000, &quiet());
        tap(&mut r, Key::Menu);
        typed(&mut r, "088");
        tap(&mut r, Key::Digit(d));
        assert_eq!(r.app.screen(), Screen::Group(88));
        let mut c = Console::open(&mut r);
        let ui = readback(&mut c, &mut r);
        let row = ui.rows.into_iter().find(|x| x.sel).unwrap();
        assert_eq!((row.name.as_str(), row.grey), (name, true));
        assert_eq!(ui.toast.unwrap().head, name);
        r.app.key(Ev::Long(Key::Exit));
    }
}

// ---- Add repeater, the typed split and the startup screen ----

/// The words drawn since the last look.
fn words(r: &mut Rt880) -> String {
    drawn(r).join("|")
}

/// Keys as typed: digits, and * for the point.
fn keys(r: &mut Rt880, s: &str) {
    for c in s.chars() {
        tap(r, if c == '*' { Key::Star } else { Key::Digit(c as u8 - b'0') });
    }
}

/// MENU 0 2 2, Ferrite's A10: the output typed, its shift from the region's band plan, the tone, the name and the zone.
/// Console reads the channel saved as the radio has it, the slot is on it with the editor open, and PTT goes through
/// every check on the repeater's input.
#[test]
fn add_repeater_saves_a_channel() {
    let _t = theme_lock();
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 14_550_000);
    r.app.set_mode(a, 2); // AM on the VFO: the repeater is FM whatever it was
    let n0 = r.app.store().count();
    assert_eq!(menu(&mut r, "022").0, Screen::Save);
    // the frequency typed; the shift follows it, and # puts it back
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Entry);
    typed(&mut r, "433075");
    tap(&mut r, Key::Menu);
    let w = words(&mut r);
    assert!(w.contains("+1.6M"), "RB03: {w}");
    let step = |r: &mut Rt880, k: Key, n: usize| {
        r.app.key(Ev::Down(Key::Side2));
        for _ in 0..n {
            r.app.key(Ev::Down(k));
            r.app.key(Ev::Up(k));
        }
        r.app.key(Ev::Up(Key::Side2));
    };
    tap(&mut r, Key::Down);
    step(&mut r, Key::Down, 1);
    assert!(!words(&mut r).contains("+1.6M"));
    tap(&mut r, Key::Hash);
    assert!(words(&mut r).contains("+1.6M"));
    tap(&mut r, Key::Down);
    step(&mut r, Key::Up, 5);
    tap(&mut r, Key::Down);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    typed(&mut r, "4");
    tap(&mut r, Key::Menu);
    for _ in 0..3 {
        tap(&mut r, Key::Down);
    }
    cmds(&mut r);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.store().count()), (Screen::ChEdit, n0 + 1), "saved, and its editor");
    let num = r.app.slot(a).chan.expect("on the channel");
    assert!(cmds(&mut r).contains(&rt880_app::Cmd::Tune { slot: a as u8, f: 43_307_500, mode: 1 }), "tuned");

    let mut con = Console::open(&mut r);
    let rec = all_records(&mut con, &mut r, what::CHANNEL, 1000).into_iter().find(|x| x.0 == num).expect("Console has it").1;
    let ch = decode_channel(&rec);
    let want = ferrite_app_c::slot::SlotCfg { mode: 1, narrow: true, tx_tone: 770, offset: 160_000, squelch: ferrite_app_c::slot::SQ_GLOBAL, ..ferrite_app_c::slot::DEFAULT_CFG };
    assert_eq!((ch.rx, &ch.name[..2], ch.cfg), (43_307_500, &b"G\0"[..], want));

    // keyed on the input, and refused where the UK's plan ends
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), None);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!((r.app.screen(), r.app.slot(a).tx_f()), (Screen::Tx, 43_467_500));
    assert!(cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)));
    r.app.key(Ev::Up(Key::Ptt));
    let mut c = r.app.store().get(num).unwrap();
    c.cfg.offset = 900_000;
    r.app.store_mut().put(c).unwrap();
    assert_eq!(con.one(&mut r, msg::TUNE, &[a as u8, ferrite_core_c::link::tune::CHANNEL, num as u8, (num >> 8) as u8]).status, 0);
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Out of band"), "442.075 MHz");
}

/// VFO-26: the shift proposed is the region's. In the UK the RSGB's band plan (2026), checked at each band's repeater
/// outputs; elsewhere Ferrite's. Hold 8 goes the same way. Below 18 MHz there is no repeater.
#[test]
fn the_usual_shift_is_the_regions() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    r.app.tick(2_000, &Live::new());
    let a = r.app.active();
    let uk = [
        ("29*65", "-100k"), ("50*77", "+500k"), ("145600", "-600k"), ("145787", "-600k"), ("430825", "+7.6M"), ("433000", "+1.6M"),
        ("433375", "+1.6M"), ("439112", "-9M"), ("439650", "-9M"), ("438387", "-7.6M"), ("435500", "Simplex"), ("446006", "Simplex"),
        // each stretch's ends, and what lies beside them: SSB, inputs, simplex, 4 m, and 1085.610, not 430.250's again
        ("50*720", "+500k"), ("50*870", "+500k"), ("50*150", "Simplex"), ("51*250", "Simplex"), ("70*450", "Simplex"), ("430250", "+9M"),
        ("430300", "+9M"), ("430812", "+7.6M"), ("430975", "+7.6M"), ("430990", "Simplex"), ("433400", "Simplex"), ("434600", "Simplex"),
        ("439137", "-9M"), ("439250", "Simplex"), ("439400", "-9M"), ("439775", "-9M"), ("439900", "Simplex"), ("1085*61", "Simplex"),
    ];
    let eu = [("145600", "-600k"), ("438650", "-7.6M")];
    let us = [("146940", "-600k"), ("147060", "+600k"), ("443100", "+5M")];
    for (region, list) in [(3, &uk[..]), (4, &eu), (1, &us)] {
        r.app.set_value(Item::Region, region);
        for (f, shift) in list {
            r.app.set_freq(a, 14_550_000);
            menu(&mut r, "022");
            tap(&mut r, Key::Menu);
            keys(&mut r, f);
            tap(&mut r, Key::Menu);
            let w = words(&mut r);
            let at = w.find("Shift|").expect("the row");
            assert_eq!(w[at + 6..].split('|').next(), Some(*shift), "{f} in region {region}: {w}");
        }
    }
    r.app.set_value(Item::Region, 3);
    tap(&mut r, Key::Menu);
    keys(&mut r, "7*1");
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Up); // Save
    let n = r.app.store().count();
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.store().count(), r.app.screen()), (n, Screen::Save), "7.1 MHz isn't saved");
}

/// The shift is a proposal: on the form as soon as it is made, nothing changed or stored by it, and what is saved is the
/// one shown at Save: another, or none.
#[test]
fn the_shift_proposed_can_be_changed() {
    let _t = theme_lock();
    for (steps, shows, offset) in [(0, "+1.6M", 160_000), (1, "-1.6M", -160_000), (-3, "Simplex", 0)] {
        let mut r = ready_to_talk();
        let a = r.app.active();
        r.app.set_freq(a, 14_550_000);
        let (n, was) = (r.app.store().count(), r.app.slot(a));
        menu(&mut r, "022");
        tap(&mut r, Key::Menu);
        typed(&mut r, "433075");
        tap(&mut r, Key::Menu);
        assert!(words(&mut r).contains("Shift|+1.6M"), "proposed, on the form");
        let s = r.app.slot(a);
        assert_eq!((s.f, s.offset, r.app.store().count()), (was.f, was.offset, n), "nothing done yet");
        tap(&mut r, Key::Down);
        r.app.key(Ev::Down(Key::Side2));
        for _ in 0..i32::abs(steps) {
            tap(&mut r, if steps > 0 { Key::Up } else { Key::Down });
        }
        r.app.key(Ev::Up(Key::Side2));
        for _ in 0..5 {
            tap(&mut r, Key::Down);
        }
        assert!(words(&mut r).contains(&format!("Shift|{shows}")), "{shows} at Save");
        tap(&mut r, Key::Menu);
        let ch = r.app.slot(a).chan.and_then(|c| r.app.store().get(c)).expect("saved");
        assert_eq!((ch.rx, ch.cfg.offset, ch.cfg.split), (43_307_500, offset, false));
    }
}

/// VFO-16: a split's transmit frequency typed on the radio. On the VFO Offset's last choice is Split and MENU types it;
/// until then, or with EXIT, the shift stays as it was. PTT is checked and keyed there, the transmit screen shows it, and
/// Reverse listens on it.
#[test]
fn a_split_is_typed() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.set_freq(a, 14_550_000);
    r.app.set_value(Item::Offset, 1);
    let split = |r: &mut Rt880, f: &str| {
        assert_eq!(menu(r, "5").0, Screen::Edit(Item::Offset));
        for _ in r.app.value(Item::Offset)..11 {
            tap(r, Key::Up);
        }
        let w = words(r);
        assert!(w.contains("|Split|") || w.contains("|TX "), "{w}");
        tap(r, Key::Menu);
        assert_eq!(r.app.screen(), Screen::Entry);
        assert!(words(r).contains("Split: TX frequency, MHz"));
        keys(r, f);
        tap(r, if f.is_empty() { Key::Exit } else { Key::Menu });
        (r.app.slot(a).offset, r.app.slot(a).split)
    };
    assert_eq!(split(&mut r, ""), (60_000, false), "EXIT: the old shift");
    assert_eq!(split(&mut r, "433500"), (43_350_000, true));
    assert_eq!(split(&mut r, ""), (43_350_000, true), "and the old split");
    // the editor opens on it: MENU types another; a step away and back shows it, and EXIT leaves it
    menu(&mut r, "5");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Entry);
    menu(&mut r, "5");
    tap(&mut r, Key::Up);
    assert!(!r.app.slot(a).split);
    tap(&mut r, Key::Down);
    assert!(words(&mut r).contains("TX 433.500"));
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.slot(a).tx_f(), 43_350_000);

    r.app.save_now();
    r.restart();
    r.app.tick(5_000, &quiet());
    assert_eq!((r.app.slot(a).f, r.app.slot(a).tx_f()), (14_550_000, 43_350_000), "kept over a restart");
    cmds(&mut r);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    assert!(words(&mut r).contains("433.500"), "where it transmits");
    assert!(cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)));
    r.app.key(Ev::Up(Key::Ptt));
    // every check is on the frequency sent
    split(&mut r, "446006");
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Out of band"));
    split(&mut r, "406025");
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Emergency frequency"));
    split(&mut r, "433500");
    menu(&mut r, "");
    tap(&mut r, Key::Exit);
    hold(&mut r, Key::Alarm);
    let s = r.app.slot(a);
    assert_eq!((s.air().f, s.tx_f(), s.shift_chip().as_bytes()), (43_350_000, 14_550_000, &b"R SPLIT"[..]));
}

/// The same in the channel editor: MENU on Offset types it, and Console reads it; and MENU 5 on a channel.
#[test]
fn a_channels_split_is_typed() {
    let _t = theme_lock();
    let mut r = three_zones();
    r.app.set_value(rt880_app::model::Item::Region, 3);
    let num = r.app.slot(0).chan.unwrap();
    menu(&mut r, "8");
    assert_eq!(r.app.screen(), Screen::ChEdit);
    for _ in 0..6 {
        tap(&mut r, Key::Down);
    }
    assert!(words(&mut r).contains("MENU: type TX."));
    tap(&mut r, Key::Menu);
    keys(&mut r, "433475");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::ChEdit);
    assert!(words(&mut r).contains("|TX433.475|"), "all its digits");
    let stored = |r: &mut Rt880| {
        let mut con = Console::open(r);
        let c = decode_channel(&all_records(&mut con, r, what::CHANNEL, 1000).into_iter().find(|x| x.0 == num).unwrap().1);
        (c.cfg.offset, c.cfg.split, c.cfg.tx_of(c.rx) == r.app.slot(0).tx_f())
    };
    assert_eq!(stored(&mut r), (43_347_500, true, true));
    tap(&mut r, Key::Star);
    r.app.tick(r.app.last_input() + 3_000, &quiet());
    assert!(!stored(&mut r).1, "* undoes it");
    menu(&mut r, "5");
    for _ in r.app.value(rt880_app::model::Item::Offset)..11 {
        tap(&mut r, Key::Up);
    }
    tap(&mut r, Key::Menu);
    keys(&mut r, "145225");
    tap(&mut r, Key::Menu);
    assert_eq!(stored(&mut r), (14_522_500, true, true), "MENU 5 on a channel: the channel's");
}

/// Every row greyed for good, in every group, says why in full: its toast isn't cut, and the help box has the same.
#[test]
fn a_grey_rows_reason_is_whole() {
    let _t = theme_lock();
    let mut r = ready_to_talk();
    let mut grey = vec![];
    for g in 1..=99u8 {
        for (i, (name, _)) in rt880_app::menu_rows(g).enumerate().filter(|(_, x)| x.1) {
            let of = if g < 10 { format!("0{g}") } else { format!("0{}{}", g / 10, g % 10) };
            grey.push((Screen::Group(g), format!("{of}{}", i + 1), name));
        }
    }
    // (grey on a radio without a receiver, which this one is)
    for (g, path, name) in [(6u8, "061", "GPS"), (6, "062", "Position"), (6, "067", "Waypoints"), (6, "068", "GPS off during"), (56, "0566", "Smart beacon"), (75, "0754", "Arrival tone")] {
        grey.push((Screen::Group(g), path.to_string(), name));
    }
    // (that there are any to look at: 30 with the decoders in, and every feature built takes some away)
    assert!(grey.len() > 20, "{}", grey.len());
    for (s, path, name) in grey {
        let (at, toast) = menu(&mut r, &path);
        let (head, why) = toast.unwrap_or_else(|| panic!("MENU {path} says nothing"));
        assert_eq!((at, head.as_str()), (s, name), "MENU {path}");
        assert!(!why.is_empty() && ferrite_ui_c::widgets::toast_fits(head.as_bytes(), why.as_bytes(), false), "MENU {path}: {head} {why}");
        assert!(drawn(&mut r).join(" ").contains(&why), "MENU {path}: {why}");
    }
}

/// The startup screen (MENU 0 7 3 2, 0 7 3 3; BOOT-9, SETUP-11): RT-880, the version, and the callsign or a text, in front
/// of home for a second and a half; the owner card for eight. A key, PTT or a call ends it at once and does what it does.
#[test]
fn the_startup_screen() {
    use ferrite_app_c::settings::{Settings, BOOT_SCREENS, POWER_ON};
    use rt880_app::model::{Item, Opts};
    let _t = theme_lock();
    for (it, names) in [(Item::PowerOn, POWER_ON.iter().collect::<Vec<_>>()), (Item::BootScreen, BOOT_SCREENS.iter().collect::<Vec<_>>())] {
        assert!(matches!(it.opts(), Opts::List(l) if l == names), "Ferrite's choices");
    }
    let version = format!("RT-880 v{}", rt880_app::link::VERSION.rsplit('v').next().unwrap().strip_suffix(".0").unwrap());
    // a start with these settings, half a second after the power came on
    let start = |f: &dyn Fn(&mut Settings)| {
        let mut r = Rt880::new();
        let mut s = Settings::DEFAULT;
        s.region = 3;
        f(&mut s);
        r.app.set_all(&s);
        r.app.hello(500);
        r.app.tick(510, &quiet());
        r
    };
    let shows = |r: &mut Rt880| drawn(r);
    let home = |w: &[String]| w.iter().any(|x| x == "idle");

    let mut r = start(&|s| s.set_callsign(b"Q0TEST"));
    assert_eq!(shows(&mut r), ["RT-880", "Q0TEST", version.as_str()]);
    r.app.tick(1_990, &quiet());
    assert!(shows(&mut r).is_empty(), "still, and nothing drawn again");
    r.app.tick(2_000, &quiet());
    assert!(home(&shows(&mut r)));
    // no callsign, N0CALL, Off: no line; a text
    for (call, pon) in [("", 1), ("N0CALL", 1), ("Q0TEST", 0)] {
        let mut r = start(&|s| {
            s.set_callsign(call.as_bytes());
            s.pon = pon;
        });
        assert_eq!(shows(&mut r), ["RT-880", version.as_str()], "{call} {pon}");
    }
    let text = |s: &mut Settings| {
        s.pon = 2;
        s.pon_text.set(b"Shed radio");
    };
    assert_eq!(shows(&mut start(&text)), ["RT-880", "Shed radio", version.as_str()]);

    // a key does what it does, PTT keys, a call shows
    let mut r = start(&text);
    shows(&mut r);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Quick);
    assert!(shows(&mut r).iter().any(|x| x == "Squelch"));
    let mut r = start(&text);
    shows(&mut r);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    assert!(cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)));
    assert!(shows(&mut r).iter().any(|x| x == "145.500"));
    let mut r = start(&text);
    shows(&mut r);
    r.app.tick(600, &Live { rx: [true, false, false], ..quiet() });
    assert!(shows(&mut r).len() > 10);
    // never after a crash
    let mut r = Rt880::new();
    r.app.restarted("a fault at", 0x0800_1234);
    r.app.hello(500);
    r.app.tick(510, &quiet());
    let w = shows(&mut r);
    assert!(home(&w) && w.iter().any(|x| x == "Radio restarted"), "{w:?}");

    // the owner card: eight seconds, and the logo while there is nothing on it
    let card = |s: &mut Settings| {
        s.boot_card = 1;
        s.set_callsign(b"Q0TEST");
        for (i, l) in ["A. Person", "01632 960000", "someone@radio.example"].iter().enumerate() {
            s.set_owner_line(i, l.as_bytes());
        }
    };
    let mut r = start(&card);
    let w = shows(&mut r);
    assert_eq!(w, ["THIS RADIO BELONGS TO", "Q0TEST", "A. Person", "IF FOUND, PLEASE CONTACT", "01632 960000", "someone@radio.exampl", "e", version.as_str()]);
    r.app.tick(8_490, &quiet());
    assert!(shows(&mut r).is_empty());
    r.app.tick(8_500, &quiet());
    assert!(home(&shows(&mut r)));
    let empty = |s: &mut Settings| {
        s.boot_card = 1;
        s.set_callsign(b"N0CALL");
    };
    assert_eq!(shows(&mut start(&empty)), ["RT-880", version.as_str()]);
}

/// A radio chip that no reset puts right (app/src/bkchip.rs, v0.91): said once, and at each PTT; nothing is sent, by whatever way,
/// until it is right again.
#[test]
fn a_radio_chip_that_isnt_right() {
    use ferrite_console_core::aprs::msg_send_payload;
    use rt880_app::Cmd;
    let _t = theme_lock();
    let mut r = on_aprs();
    let keyed = |r: &mut Rt880| cmds(r).iter().any(|c| matches!(c, Cmd::Tx(_) | Cmd::TxEmergency | Cmd::Dtmf(_)));
    r.app.chips(true);
    r.app.tick(1_000, &quiet());
    assert!(!drawn(&mut r).iter().any(|w| w == "Radio chip"), "right from the start: nothing said");
    r.app.chips(false);
    r.app.tick(1_100, &quiet());
    let w = drawn(&mut r);
    assert!(w.iter().any(|w| w == "Radio chip fault") && w.iter().any(|w| w == "switch off, then on"), "{w:?}");
    r.app.chips(false);
    tap(&mut r, Key::Exit);
    for slot in 0..3 {
        tap(&mut r, Key::Exit);
        r.app.tick(20_000 + 200 * slot, &quiet());
        r.app.key(Ev::Down(Key::Ptt));
        r.app.tick(20_050 + 200 * slot, &quiet());
        let w = drawn(&mut r);
        assert!(w.iter().any(|w| w == "Radio chip fault") && r.app.screen() != Screen::Tx, "{slot} {:?} {w:?}", r.app.screen());
        r.app.key(Ev::Up(Key::Ptt));
        r.app.tick(20_100 + 200 * slot, &quiet());
        assert!(!keyed(&mut r));
    }
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|w| w.0), Some("Radio chip fault"));
    // what is sent without PTT: a message of Console's, the acknowledgment of one heard
    let mut c = Console::open(&mut r);
    c.one(&mut r, msg::MSG_SEND, &msg_send_payload("Q0ABC", "hello").unwrap());
    message_in(&mut r, "Q1CCC", "hello{1");
    for k in 0..600 {
        r.app.tick(22_000 + k * 100, &quiet());
        assert!(!keyed(&mut r), "{k}");
    }
    // right again: said, and nothing refused for it
    tap(&mut r, Key::Down); // (the light on)
    r.app.tick(89_000, &quiet());
    r.app.chips(true);
    r.app.tick(90_000, &quiet());
    assert!(drawn(&mut r).iter().any(|w| w == "right again"));
    assert_ne!(rt880_app::tx_refusal(&r.app).map(|w| w.0), Some("Radio chip fault"));
}

/// A firmware that isn't whole (radio/src/whole.rs: an install that stopped near its end): the radio says what to do, until a key,
/// and again at PTT; nothing is sent, by whatever way; the cable answers as ever, REBOOT too.
#[test]
fn a_firmware_that_isnt_whole() {
    use ferrite_console_core::aprs::msg_send_payload;
    use rt880_app::Cmd;
    let _t = theme_lock();
    let mut r = on_aprs();
    r.app.restarted("a fault at", 0x0800_1234);
    r.app.cut = true;
    r.app.hello(1_000);
    let said = |r: &mut Rt880| drawn(r).iter().any(|w| w == "Install again");
    let keyed = |r: &mut Rt880| cmds(r).iter().any(|c| matches!(c, Cmd::Tx(_) | Cmd::TxEmergency | Cmd::Dtmf(_)));
    assert!(said(&mut r), "after a crash too");
    // no time and no call ends it; a key does, and does what it does
    r.app.tick(60_000, &Live { rx: [true, false, false], ..quiet() });
    assert!(drawn(&mut r).is_empty());
    tap(&mut r, Key::Menu);
    assert!(r.app.screen() == Screen::Quick && !said(&mut r));
    tap(&mut r, Key::Exit);
    // PTT, on each slot (EXIT: the next): said again, let go or not, and nothing keyed
    let mut slots = [false; 3];
    for slot in 0..3 {
        tap(&mut r, Key::Exit);
        slots[r.app.active()] = true;
        r.app.key(Ev::Down(Key::Ptt));
        r.app.tick(61_000 + 200 * slot, &quiet());
        let w = drawn(&mut r);
        assert!(w.iter().any(|w| w == "Install again") && r.app.screen() != Screen::Tx, "{slot} {:?} {w:?}", r.app.screen());
        r.app.key(Ev::Up(Key::Ptt));
        r.app.tick(61_100 + 200 * slot, &quiet());
        assert!(!keyed(&mut r) && drawn(&mut r).is_empty(), "it stays");
    }
    assert_eq!(slots, [true; 3]);
    // what is sent without PTT: a message of Console's, the acknowledgment of one heard, a beacon
    let mut c = Console::open(&mut r);
    let a = c.one(&mut r, msg::MSG_SEND, &msg_send_payload("Q0ABC", "hello").unwrap());
    message_in(&mut r, "Q1CCC", "hello{1");
    let mut out = [0u8; 328];
    for k in 0..600 {
        r.app.tick(62_000 + k * 100, &quiet());
        assert_eq!(r.app.packet_due(&mut out), None, "{} {:?}", a.status, a.rest);
    }
    assert!(!keyed(&mut r));
    // the installer
    assert_eq!(c.one(&mut r, msg::HELLO, &ferrite_console_core::answers::hello_payload("Ferrite Console")).status, 0);
    assert_eq!(c.one(&mut r, msg::REBOOT, &[]).status, 0);
    assert!(rt880_app::link::reboot_asked());
}

/// WATCH-2.1 (v0.92): Watch off watches nothing, slot A neither when B or C is active, as Ferrite's; it did until v0.91, where the
/// setting was called "A". The menu says Off, and home's cards say "off" on the slots not looked at.
#[test]
fn watch_off_watches_nothing() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    r.app.tick(1_000, &quiet());
    let mut t = 1_000;
    for (w, name, want) in [(0u8, "Off", [0u8, 0, 0]), (1, "A+B", [0b010, 0b001, 0b011]), (2, "A+B+C", [0b110, 0b101, 0b011])] {
        r.app.set_value(Item::Watch, w);
        let mut seen = [false; 3];
        for _ in 0..3 {
            let a = r.app.active();
            seen[a] = true;
            assert_eq!(r.app.watch_mask(), want[a], "{name}, slot {a} active");
            let mut c = Console::open(&mut r);
            let ui = readback_what(&mut c, &mut r, 3);
            let off = ui.cards.iter().filter(|c| c["state"] == "off").count() as u32;
            assert_eq!(off, 2 - want[a].count_ones(), "{name}, slot {a} active: {:?}", ui.cards);
            tap(&mut r, Key::Slot);
            t += 100;
            r.app.tick(t, &quiet());
        }
        assert_eq!(seen, [true; 3]);
    }
    r.app.set_value(Item::Watch, 0);
    tap(&mut r, Key::Menu);
    for k in [0, 1, 1] {
        tap(&mut r, Key::Digit(k));
    }
    let mut c = Console::open(&mut r);
    assert!(format!("{:?}", readback_what(&mut c, &mut r, 3)).contains("\"Off\""));
}

/// Its settings: kept with MENU, the text typed (0 7 3 2 on Text), Console's at once and back; what an older record says
/// beside Ferrite's defaults was never seen, and doesn't count.
#[test]
fn the_startup_screens_settings() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    assert_eq!(menu(&mut r, "0733").0, Screen::Edit(Item::BootScreen));
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Menu);
    assert_eq!(menu(&mut r, "0732").0, Screen::Edit(Item::PowerOn));
    assert_eq!(r.app.value(Item::PowerOn), 1, "Callsign");
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    typed(&mut r, "826");
    tap(&mut r, Key::Menu);
    let mut con = Console::open(&mut r);
    let mut s = read_settings(&mut r, &mut con);
    assert_eq!((s.boot_card, s.pon, s.pon_text.as_bytes()), (1, 2, &b"TAM"[..]));
    r.app.save_now();
    r.restart();
    let mut con = Console::open(&mut r);
    assert_eq!((r.app.value(Item::BootScreen), read_settings(&mut r, &mut con).pon_text.as_bytes()), (1, &b"TAM"[..]));
    (s.boot_card, s.pon) = (0, 0);
    write_settings(&mut r, &mut con, &s);
    assert_eq!((r.app.value(Item::BootScreen), r.app.value(Item::PowerOn)), (0, 0));
    (s.boot_card, s.pon) = (1, 2);
    from_an_older_version(&mut r, &s);
    assert_eq!((r.app.value(Item::BootScreen), r.app.value(Item::PowerOn)), (0, 1));
}

// ---- What the long random test (soak.rs) found in v0.79, each on its own ----

/// Quick is shorter on a broadcast: Console tuning the slot to one while its last row was selected ended in a restart.
#[test]
fn quick_gets_shorter_under_its_selection() {
    let _t = theme_lock();
    let mut r = Rt880::new();
    let a = r.app.active();
    r.app.tick(2_000, &quiet());
    let fm = r.app.store().nums().find(|&n| r.app.store().get(n).unwrap().cfg.mode == 6).expect("a broadcast channel");
    let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
    for (last, then) in [(true, Key::Up), (true, Key::Down), (false, Key::Menu), (true, Key::Menu)] {
        while r.app.screen() != Screen::Home {
            hold(&mut r, Key::Exit);
        }
        r.app.set_mode(a, 0);
        r.app.set_freq(a, 14_550_000);
        tap(&mut r, Key::Menu);
        assert_eq!(r.app.screen(), Screen::Quick);
        for _ in 0..if last { 1 } else { 3 } {
            tap(&mut r, Key::Up); // More, the last row; or two rows above it
        }
        r.app.render(&mut fb);
        let mut c = Console::open(&mut r);
        let mut p = vec![a as u8, ferrite_core_c::link::tune::CHANNEL];
        p.extend(fm.to_le_bytes());
        assert_eq!(c.one(&mut r, msg::TUNE, &p).status, Status::Ok as u8);
        assert_eq!((r.app.slot(a).mode, r.app.screen()), (6, Screen::Quick));
        r.app.render(&mut fb);
        tap(&mut r, then);
        r.app.render(&mut fb);
    }
    assert_eq!(r.app.screen(), Screen::More, "MENU on the last row it has: More");
}

/// The ms clock wraps after 49.7 days of running: a popup or a note put up just before stays its time, and no longer.
#[test]
fn a_popup_over_the_clocks_wrap() {
    for at in [u32::MAX - 1_000, u32::MAX - 100_000, 0x7FFF_FFFF - 1_000] {
        let mut r = Rt880::new();
        r.app.tick(at, &quiet());
        r.app.set_mode(0, 2);
        r.app.key(Ev::Down(Key::Ptt)); // AM: receive only, for 2.5 s
        r.app.key(Ev::Up(Key::Ptt));
        let mut up = |ms: u32| {
            r.app.tick(at.wrapping_add(ms), &quiet());
            let mut c = Console::open(&mut r);
            readback(&mut c, &mut r).popup.is_some()
        };
        assert_eq!([up(10), up(2_400), up(2_600), up(60_000)], [true, true, false, false], "from {at:#x}");
    }
}

/// With the point deleted any number of digits can be typed: too high, never wrapped round to a frequency there is
/// (43095 MHz had been 145.327).
#[test]
fn too_many_digits_are_no_frequency() {
    let mut r = Rt880::new();
    let a = r.app.active();
    r.app.tick(2_000, &quiet());
    let was = r.app.slot(a).f;
    r.app.set_freq(a, was);
    keys(&mut r, "430");
    if r.app.screen() == Screen::Entry {
        tap(&mut r, Key::Star); // (a channel's number: to a frequency)
    }
    tap(&mut r, Key::Exit);
    keys(&mut r, "95");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(a).f), (Screen::Entry, was), "out of range");
    keys(&mut r, "99999");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(a).f), (Screen::Entry, was));
}

/// PTT let go: the transmitter is on until its command is run, after the tick, so nothing is written in that tick. (The
/// slot had been tuned less than 5 s before PTT: its save was due the moment PTT was let go, and was made on the air.)
#[test]
fn nothing_is_written_on_the_pass_that_lets_go_of_ptt() {
    let mut r = ready_to_talk();
    let a = r.app.active();
    r.app.tick(20_000, &quiet());
    r.app.set_freq(a, 14_520_000);
    r.app.tick(20_100, &quiet());
    r.app.key(Ev::Down(Key::Ptt));
    r.app.tick(20_110, &quiet());
    assert!(cmds(&mut r).contains(&rt880_app::Cmd::Tx(true)));
    let on = Live { tx_state: 1, ..quiet() };
    r.app.tick(20_120 + SLOTS_SAVE_MS, &on);
    let ops = r.spi.ops();
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(20_130 + SLOTS_SAVE_MS, &on);
    assert_eq!(r.spi.ops(), ops, "the transmitter first");
    assert!(cmds(&mut r).contains(&rt880_app::Cmd::Tx(false)));
    r.app.tick(20_140 + SLOTS_SAVE_MS, &quiet());
    assert!(r.spi.ops() > ops, "then the save");
}

/// Console's knob turned 20 steps, each with its beep and its tuning: PTT's command in the same pass isn't lost among them.
#[test]
fn ptts_command_is_never_pushed_out() {
    use rt880_app::model::Item;
    let mut r = ready_to_talk();
    r.app.set_value(Item::Beep, 1);
    r.app.set_freq(r.app.active(), 14_550_000);
    let mut c = Console::open(&mut r);
    let knob = [ferrite_core_c::link::key::KNOB, 0, 20u8];
    let mut any = false;
    for p in [&knob[..], &[ferrite_core_c::link::key::KNOB, 20][..]] {
        any |= c.one(&mut r, msg::KEY, p).status == Status::Ok as u8;
    }
    assert!(any, "the knob's message");
    r.app.set_freq(r.app.active(), 14_550_000);
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Down(Key::Digit(5)));
    let got = cmds(&mut r);
    assert!(got.len() == 8 && got.contains(&rt880_app::Cmd::Tx(true)), "{got:?}");
}

/// Keys from Console never transmit: the dialler's MENU did, until v0.80, with nobody at the radio. On the radio it still sends.
#[test]
fn keys_over_the_cable_never_transmit() {
    use ferrite_core_c::keys::{Key as F, MAP};
    use ferrite_core_c::link::key::{DOWN, LONG, SHORT, UP};
    use rt880_app::Cmd;
    let code = |k: F| MAP.iter().position(|m| *m == Some(k)).unwrap() as u8;
    let keyed = |r: &mut Rt880| cmds(r).into_iter().any(|c| matches!(c, Cmd::Tx(_) | Cmd::TxEmergency | Cmd::TxCut | Cmd::Dtmf(_)));
    let mut r = ready_to_talk();
    let mut c = Console::open(&mut r);
    let mut press = |r: &mut Rt880, k: F, how: &[u8]| {
        for h in how {
            assert_eq!(c.one(r, msg::KEY, &[code(k), *h]).status, Status::Ok as u8);
        }
    };
    press(&mut r, F::Menu, &[SHORT]);
    for d in [0, 8, 5, 1, 1, 2] {
        press(&mut r, F::Digit(d), &[SHORT]);
    }
    assert_eq!(r.app.screen(), Screen::Dtmf);
    for how in [&[SHORT][..], &[DOWN, UP], &[LONG]] {
        press(&mut r, F::Menu, how);
        assert!(!keyed(&mut r), "{how:?}");
    }
    tap(&mut r, Key::Menu);
    assert!(keyed(&mut r), "MENU on the radio sends");
}

/// Watch on Zones hears another channel in the very pass PTT is pressed, or the dialler sends: the transmission is on the
/// channel that was checked and shown, not the one just heard.
#[test]
fn a_call_doesnt_move_the_slot_as_it_is_keyed() {
    use rt880_app::Cmd;
    let mut r = three_zones();
    r.app.set_value(rt880_app::model::Item::ExtendTx, 1);
    r.app.tick(40_000, &quiet());
    cmds(&mut r);
    let (a, own) = (r.app.active(), r.app.slot(r.app.active()).chan);
    let hear = |tx_state: u8| {
        let mut l = Live { zone_heard: Some((a as u8, 45)), tx_state, ..quiet() };
        l.rx[a] = true;
        l
    };
    assert_ne!(own, Some(45));
    r.app.key(Ev::Down(Key::Ptt));
    r.app.tick(40_010, &hear(0));
    assert!(cmds(&mut r).contains(&Cmd::Tx(true)));
    assert_eq!(r.app.slot(a).chan, own, "as it is keyed");
    r.app.tick(40_020, &hear(1));
    assert_eq!(r.app.slot(a).chan, own, "while it is keyed");
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(41_000, &Live { tx_state: 1, ..quiet() }); // (nothing is heard while it transmits)
    assert!(cmds(&mut r).contains(&Cmd::Tx(false)));
    r.app.cw_id_done(false);
    r.app.tick(41_010, &quiet()); // off: the dialler, a page, takes no key before that (v0.89)
    tap(&mut r, Key::Menu);
    typed(&mut r, "085112");
    assert_eq!(r.app.screen(), Screen::Dtmf);
    cmds(&mut r);
    tap(&mut r, Key::Menu);
    r.app.tick(42_000, &hear(0));
    assert!(cmds(&mut r).iter().any(|c| matches!(c, Cmd::Dtmf(_))));
    assert_eq!(r.app.slot(a).chan, own, "the dialler");
    r.app.tick(43_000, &hear(0));
    assert_eq!(r.app.slot(a).chan, Some(45), "then as ever");
}

/// The APRS messages as Console's Messages page reads them, both ways it may ask: how many, and each.
fn messages(c: &mut Console, r: &mut Rt880) -> Vec<ferrite_console_core::aprs::Message> {
    use ferrite_console_core::aprs::parse_msgs;
    let (seq, answers) = c.all(r, msg::STREAM, &[msg::MSGS, 0, 0]);
    let (mut out, mut count) = (Vec::new(), None);
    for (k, a) in answers.iter().enumerate() {
        let ty = if k + 1 < answers.len() { msg::STREAM_MORE } else { msg::STREAM };
        assert!(a.answers(ty, seq.wrapping_add(k as u8)) && a.status == 0, "frame {k} in turn");
        let m = parse_msgs(&a.rest).expect("Console reads it");
        assert_eq!(*count.get_or_insert(m.count), m.count);
        out.extend(m.messages);
    }
    assert_eq!(count, Some(out.len() as u16));
    let mut paged = Vec::new();
    loop {
        let a = c.one(r, msg::MSGS, &(paged.len() as u16).to_le_bytes());
        let m = parse_msgs(&a.rest).unwrap().messages;
        paged.extend(m);
        if paged.len() == out.len() {
            break;
        }
    }
    assert_eq!(paged, out);
    out
}

/// LINK-44, LINK-45, LINK-49, LINK-52: Console's Messages page on the RT-880: the list, one sent, stopped, deleted, read;
/// refusals in words; and the messages kept over a power-off, 96 to 128 of them.
#[test]
fn consoles_aprs_messages() {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    use ferrite_console_core::aprs::{msg_delete_payload, msg_read_payload, msg_send_payload, parse_heard};
    use rt880_app::model::Item;
    let _t = theme_lock();
    let frame = |from: &str, info: &str| {
        let (a, mut o) = (|t: &str| Address::from_text(t.as_bytes()).unwrap(), [0u8; 328]);
        let n = Frame::new(a(from), a("APRS"), &[], info.as_bytes()).unwrap().write(&mut o).unwrap();
        o[..n].to_vec()
    };
    let due = |r: &mut Rt880| {
        let mut f = [0u8; 328];
        r.app.packet_due(&mut f).map(|n| String::from_utf8_lossy(Frame::parse(&f[..n]).unwrap().info).into_owned())
    };
    let mut r = Rt880::new();
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    s.region = 3;
    r.app.set_all(&s);
    let mut now = 1_000;
    let mut run = |r: &mut Rt880, ms: u32| {
        now += ms;
        r.app.tick(now, &quiet());
    };
    run(&mut r, 10);
    let mut c = Console::open(&mut r);
    assert!(messages(&mut c, &mut r).is_empty());
    let (_, h) = c.all(&mut r, msg::STREAM, &[msg::HEARD, 0]);
    assert_eq!((h.len(), parse_heard(&h[0].rest).unwrap().count), (1, 0));
    let no = |c: &mut Console, r: &mut Rt880, to: &str, text: &str| {
        let a = c.one(r, msg::MSG_SEND, &msg_send_payload(to, text).unwrap());
        assert_eq!(a.status, Status::Invalid as u8, "{to} {text}");
        String::from_utf8(a.rest).unwrap()
    };
    assert_eq!(no(&mut c, &mut r, "Q0ABC", "hello"), "APRS mode is off: MENU 0 5 3");
    r.app.set_value(Item::AprsMode, 1);
    run(&mut r, 10);
    assert_eq!(no(&mut c, &mut r, "Q0ABC", "hello"), "No callsign: MENU 0 8 6 1");
    s.set_callsign(b"Q0TEST");
    s.aprs_mode = true;
    r.app.set_all(&s);
    run(&mut r, 10);
    // (Console asks the same first; another program might not)
    assert!(msg_send_payload("Q0ABC/99", "hello").is_err());
    let a = c.one(&mut r, msg::MSG_SEND, b"\x08Q0ABC/99\x05hello");
    assert_eq!((a.status, a.rest.as_slice()), (Status::Invalid as u8, &b"to: 1-9 capitals, digits and -"[..]));
    // one sent, from Console: on the radio's list, and out by its rules
    let a = c.one(&mut r, msg::MSG_SEND, &msg_send_payload("Q0ABC-9", "Hello from Console").unwrap());
    assert_eq!((a.status, a.rest), (0, vec![1]));
    let m = messages(&mut c, &mut r);
    assert_eq!((m.len(), m[0].inbound, m[0].state.as_str(), m[0].peer.as_str(), m[0].text.as_str()), (1, false, "pending", "Q0ABC-9", "Hello from Console"));
    run(&mut r, 1_000);
    assert_eq!(due(&mut r).as_deref(), Some(":Q0ABC-9  :Hello from Console{1"));
    // LINK-44: the stations heard, more than a frame holds: streamed, and asked for from an index
    for i in 0..30u8 {
        r.app.packet(&frame(&format!("Q2A{}{}-{}", (b'A' + i / 26) as char, (b'A' + i % 26) as char, i % 16), "!5130.12N/00007.51W>123/045/A=000361As long a comment as is kept of one, here"));
        run(&mut r, 1_000);
    }
    let (_, h) = c.all(&mut r, msg::STREAM, &[msg::HEARD, 0]);
    let all: Vec<_> = h.iter().flat_map(|a| parse_heard(&a.rest).expect("Console reads it").stations).collect();
    assert_eq!((all.len(), parse_heard(&h[0].rest).unwrap().count), (30, 30), "more than the RAM holds");
    assert!(h.len() > 5 && h.iter().all(|a| a.rest.len() <= 250));
    assert_eq!((all[0].call.as_str(), all[29].call.as_str(), all[29].ago_s - all[0].ago_s), ("Q2ABD-13", "Q2AAA", 29));
    assert_eq!((all[0].symbol_name.as_str(), all[0].course, all[0].speed, all[0].alt_m, all[0].comment.len()), ("Car", Some(123), Some(83), Some(110), 40));
    let a = c.one(&mut r, msg::HEARD, &[20]);
    let from: Vec<_> = parse_heard(&a.rest).unwrap().stations.into_iter().map(|s| s.call).collect();
    assert_eq!(from[..2], [all[20].call.clone(), all[21].call.clone()]);
    assert!(parse_heard(&c.one(&mut r, msg::HEARD, &[30]).rest).unwrap().stations.is_empty(), "past the end");
    let m = messages(&mut c, &mut r);
    assert_eq!((m[0].state.as_str(), m[0].tries), ("retrying", 1));
    // stopped: kept as cancelled, and not sent again; a second stop finds none
    let stop = msg_send_payload("Q0ABC-9", "Hello from Console").unwrap();
    assert_eq!(c.one(&mut r, msg::MSG_STOP, &stop).status, 0);
    assert_eq!(messages(&mut c, &mut r)[0].state, "cancelled");
    for _ in 0..200 {
        run(&mut r, 5_000);
        assert_eq!(due(&mut r), None);
    }
    let a = c.one(&mut r, msg::MSG_STOP, &stop);
    assert_eq!((a.status, a.rest.as_slice()), (Status::Invalid as u8, &b"not being sent"[..]));
    // delivered; refused
    for (text, answer, state) in [("two", "ack2", "acked"), ("three", "rej3", "rejected")] {
        assert_eq!(c.one(&mut r, msg::MSG_SEND, &msg_send_payload("Q0ABC-9", text).unwrap()).status, 0);
        run(&mut r, 1_000);
        due(&mut r).expect("sent");
        r.app.packet(&frame("Q0ABC-9", &format!(":Q0TEST-7 :{answer}")));
        assert_eq!(messages(&mut c, &mut r)[0].state, state);
    }
    // two in: read by station, as an open conversation does
    r.app.packet(&frame("Q0ABC-9", ":Q0TEST-7 :one for you{7"));
    r.app.packet(&frame("Q0XYZ", ":Q0TEST-7 :another{8"));
    let state = |m: &[ferrite_console_core::aprs::Message], t: &str| m.iter().find(|m| m.text == t).unwrap().state.clone();
    let a = c.one(&mut r, msg::MSG_READ, &msg_read_payload("q0abc-9"));
    assert_eq!(a.rest, vec![1]);
    let m = messages(&mut c, &mut r);
    assert_eq!((state(&m, "one for you").as_str(), state(&m, "another").as_str()), ("read", "unread"));
    // one deleted; and again: there is none
    let del = msg_delete_payload(true, "Q0ABC-9", "one for you");
    assert_eq!(c.one(&mut r, msg::MSG_DELETE, &del).status, 0);
    assert_eq!(c.one(&mut r, msg::MSG_DELETE, &del).rest, b"no such message");
    // one still being tried when the power goes: nothing goes on trying it, so it failed; the rest as it was
    assert_eq!(c.one(&mut r, msg::MSG_SEND, &msg_send_payload("Q0ABC-9", "four").unwrap()).status, 0);
    let before = messages(&mut c, &mut r);
    r.restart();
    r.app.set_all(&s);
    run(&mut r, 10);
    let mut c = Console::open(&mut r);
    let after = messages(&mut c, &mut r);
    assert_eq!(after[0].state, "failed");
    let same = |m: &ferrite_console_core::aprs::Message| (m.inbound, m.state_n, m.peer.clone(), m.text.clone());
    assert_eq!(after[1..].iter().map(same).collect::<Vec<_>>(), before[1..].iter().map(same).collect::<Vec<_>>());
    assert_eq!(after.len(), 5);
    assert!(after.iter().all(|m| m.ago_s == u32::MAX), "no clock: how long ago isn't known");
    // the oldest make room, a sector of them at a time
    for k in 0..300 {
        r.app.packet(&frame("Q0ABC-9", &format!(":Q0TEST-7 :number {k}{{{}", k % 100)));
        run(&mut r, 100);
        let n = r.app.held_messages();
        assert!(n <= 128 && (k < 128 || n >= 96), "{k}: {n}");
    }
    let m = messages(&mut c, &mut r);
    assert_eq!(m[0].text, "number 299");
    assert!(m.windows(2).all(|w| w[0].text[7..].parse::<u32>().unwrap() == w[1].text[7..].parse::<u32>().unwrap() + 1));
}

#[path = "console/radio.rs"]
mod radio;
/// LINK-66, LINK-76: the fixed position by Console's command, as Ferrite's own radio side answers it; then in the radio record
/// and the state, where Console's map and passes look for the radio's place.
#[test]
fn the_fixed_position_over_the_link() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let set = |lat: i32, lon: i32, alt: i16| [&[1][..], &lat.to_le_bytes(), &lon.to_le_bytes(), &alt.to_le_bytes()].concat();
    let place = |c: &mut Console, r: &mut Rt880| {
        let rec = c.one(r, msg::READ, &[what::RADIO, 0, 0, 0, 0, 14]).rest[2..].to_vec();
        let st = c.one(r, msg::STATE, &[]).rest;
        let le = |b: &[u8]| i32::from_le_bytes(b.try_into().unwrap());
        (rec[2], le(&rec[4..8]), le(&rec[8..12]), rec[12..14].to_vec(), le(&st[8..12]), le(&st[12..16]))
    };
    let none = vec![0xFF, 0xFF];
    assert_eq!(place(&mut c, &mut r), (0, 0, 0, none.clone(), i32::MAX, i32::MAX), "none");
    let ok = Status::Ok as u8;
    assert_eq!(c.one(&mut r, msg::FIXED_POS, &set(492_827_000, -1_231_207_000, 123)).status, ok);
    assert_eq!(c.one(&mut r, msg::FIXED_POS, &set(492_827_001, -1_231_207_000, 0x7FFF)).status, ok);
    assert_eq!(place(&mut c, &mut r), (0, 492_827_001, -1_231_207_000, none.clone(), 492_827_001, -1_231_207_000));
    assert_eq!(r.app.settings().fixed_alt, 123, "kept");
    let bad = c.one(&mut r, msg::FIXED_POS, &set(900_000_001, 0, 0));
    assert_eq!((bad.status, bad.rest.as_slice()), (Status::Invalid as u8, &b"position out of range"[..]));
    assert_eq!(c.one(&mut r, msg::FIXED_POS, &set(0, -1_800_000_001, 0)).status, Status::Invalid as u8);
    for b in [&[][..], &[1, 2, 3], &[2], &[0, 0]] {
        assert_eq!(c.one(&mut r, msg::FIXED_POS, b).status, Status::BadArg as u8);
    }
    r.app.save_now();
    r.restart();
    let mut c = Console::open(&mut r);
    assert_eq!(place(&mut c, &mut r).1, 492_827_001, "kept over a power-off");
    assert_eq!(c.one(&mut r, msg::FIXED_POS, &[0]).status, ok);
    assert_eq!(place(&mut c, &mut r).4, i32::MAX, "none again");
}

/// LINK-43: MENU 0 5's settings as Console's APRS page reads and writes them: Ferrite's own radio side beside ours, the same
/// record back from both; what the RT-880 can't do is refused in words and changes nothing; and kept over a power-off.
#[test]
fn consoles_aprs_settings() {
    use ferrite_app_c::aprs::AprsCfg;
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = RadioSide::new();
    let read = |c: &mut Console, r: &mut Rt880| {
        let a = c.one(r, msg::READ, &[what::APRS, 0, 0, 0, 0, 200]);
        assert_eq!((a.status, a.rest[0], a.rest[1]), (0, 138, 0));
        a.rest[2..].to_vec()
    };
    let parts = |rec: &[u8]| -> Vec<Vec<u8>> {
        rec.chunks(100)
            .enumerate()
            .map(|(k, d)| [&[what::APRS, 0, 0][..], &((k * 100) as u16).to_le_bytes(), &(rec.len() as u16).to_le_bytes(), d].concat())
            .collect()
    };
    let write = |c: &mut Console, r: &mut Rt880, rec: &[u8]| parts(rec).iter().map(|p| c.one(r, msg::WRITE, p)).last().unwrap();
    // as delivered: Ferrite's, but for FX.25 on transmit
    let first = read(&mut c, &mut r);
    let (s, a) = f.ask(msg::READ, &[what::APRS, 0, 0, 0, 0, 200]);
    let mut theirs = a[2..].to_vec();
    assert_eq!((s, theirs.len(), theirs[24]), (0, 138, AprsCfg::DEFAULT.fx25));
    theirs[24] = 0;
    assert_eq!(first, theirs);
    // the lot, by both
    let mut rec = first.clone();
    rec[2..8].copy_from_slice(&[4, 0, 3, 0x33, 1, 9]);
    rec[8..24].copy_from_slice(b"WIDE1-1,WIDE2-2\0");
    rec[25..29].copy_from_slice(&[2, 3, 50, 2]);
    rec[29..38].copy_from_slice(b"in a van\0");
    rec[69..72].copy_from_slice(&[2, 3, 0]);
    rec[72] = 0x21;
    rec[73..80].copy_from_slice(b"Q0ABC*\0");
    rec[82..92].copy_from_slice(b"back later");
    rec[127..129].copy_from_slice(&[3, 2]);
    rec[71] = 1; // telemetry
    for p in parts(&rec) {
        let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE, &p);
        assert_eq!((o.0, t.0), (0, 0), "{}", String::from_utf8_lossy(&o.1));
    }
    assert_eq!(read(&mut c, &mut r), rec);
    let (_, a) = f.ask(msg::READ, &[what::APRS, 0, 0, 0, 0, 200]);
    assert_eq!(a[2..], rec[..]);
    assert_eq!((r.app.value(Item::Symbol), r.app.value(Item::Beacon), r.app.value(Item::Ssid)), (3, 4, 9));
    // an older Console's, shorter: the rest stays
    let mut old = rec[..127].to_vec();
    old[26] = 5;
    assert_eq!(write(&mut c, &mut r, &old).status, 0);
    rec[26] = 5;
    assert_eq!(read(&mut c, &mut r), rec);
    // what the RT-880 hasn't, or nobody has
    let no = |c: &mut Console, r: &mut Rt880, at: usize, v: u8, why: &str| {
        let mut bad = rec.clone();
        bad[at] = v;
        let a = write(c, r, &bad);
        assert_eq!((a.status, String::from_utf8_lossy(&a.rest).as_ref()), (Status::Invalid as u8, why));
        assert_eq!(read(c, r), rec, "as it was");
    };
    for (at, v, why) in [
        (3, 2, "power: beacons and messages go out at Low on the RT-880"),
        (24, 16, "FX.25: not on the RT-880"),
        (0, 1, "frequency: the region's on the RT-880"),
        (7, 16, "SSID, path, power or digipeater out of range"),
        (8, b'w', "custom path: one or two entries like WIDE2-2"),
        (26, 40, "message sound or symbol out of range"),
        (27, 3, "TX delay: 10-100 (in 10 ms); Deviation: 0-2"),
        (30, 7, "comment: up to 40 characters"),
        (69, 5, "ambiguity or Mic-E out of range"),
        (72, 0x80, "auto reply: on/off and a delay of 0-3"),
        (73, b'q', "reply to: capitals, digits, - and *, up to 9"),
        (83, 1, "reply: up to 45 printable characters"),
        (127, 4, "text rate: 0-3 (all, every 2nd, 4th or 8th)"),
        (128, 9, "message retries: 0-4"),
        (130, 9, "smart beacon: preset 0-3; each value in range"),
    ] {
        no(&mut c, &mut r, at, v, why);
    }
    let smart = (0..=255u8).find(|&b| AprsCfg { beacon: b, ..AprsCfg::DEFAULT }.smart()).unwrap();
    no(&mut c, &mut r, 2, smart, "smart beacons need a GPS: not on the RT-880");
    for n in [0, 1, 26, 139] {
        assert_ne!(write(&mut c, &mut r, &vec![0; n.max(1)]).status, 0);
    }
    r.app.save_now();
    r.app.tick(5_000, &quiet());
    r.app.tick(6_000, &quiet());
    r.restart();
    r.app.tick(5_000, &quiet());
    let mut c = Console::open(&mut r);
    assert_eq!(read(&mut c, &mut r), rec, "kept");
}

/// LINK-54, TEXT-7: Console's quick messages: read, written, refused and put back as Ferrite's link session does it, the factory
/// texts Ferrite's; kept over a restart, beside a full list of contacts, and nothing written for one that is there already.
#[test]
fn quick_messages_over_the_link_match_ferrites() {
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = RadioSide::new();
    // (streamed, more than a frame holds)
    let read = |c: &mut Console, r: &mut Rt880, f: &mut RadioSide| {
        let mut p = 0;
        while p < 9 {
            let (o, t) = both(c, r, f, msg::READ_MANY, &read_many_p(what::QUICK, p, 9 - p));
            assert_eq!(o, t, "from {p}");
            p = records(&o.1).0;
        }
    };
    read(&mut c, &mut r, &mut f);
    for p in [read_many_p(what::QUICK, 9, 1), read_many_p(what::QUICK, 3, 0), read_many_p(what::QUICK, 8, 100)] {
        let (o, t) = both(&mut c, &mut r, &mut f, msg::READ_MANY, &p);
        assert_eq!(o, t);
    }
    for i in 0..24u8 {
        let mut b = [0u8; 23];
        b[..5].copy_from_slice(&[b'Q', b'1', b'A', b'A' + i / 10, b'A' + i % 10]);
        assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::CONTACT, &[(0xFFFF, b.to_vec())])).status, 0);
    }
    let own = |t: &[u8]| [&[1], t].concat();
    for (what_, recs) in [
        ("one", vec![(8u16, own(b"At the club tonight, 146.94"))]),
        ("the same", vec![(8, own(b"At the club tonight, 146.94"))]),
        ("empty stays empty", vec![(0, own(b""))]),
        ("as the factory's", vec![(1, own(b"QSL, thanks"))]),
        ("68 characters", vec![(2, own(&[b'x'; 68]))]),
        ("far too long", vec![(2, own(&[b'x'; 200]))]),
        ("a character APRS can't carry", vec![(2, own(b"a|b"))]),
        ("not printable", vec![(2, own(b"a\x07b"))]),
        ("the first good, the second not", vec![(3, own(b"good")), (4, own(b"~"))]),
        ("past the last", vec![(9, own(b"x"))]),
        ("no such one by its low byte", vec![(256, own(b"x"))]),
        ("no record", vec![(2, vec![])]),
        ("back, the text left out", vec![(8, vec![0])]),
        ("back, with a text", vec![(0, vec![0, b'x', b'|'])]),
        ("all nine, as long as they come", (0..9).map(|i| (i, own(&[b'a' + i as u8; 67]))).take(3).collect()),
        ("the rest", (3..6).map(|i| (i, own(&[b'a' + i as u8; 67]))).collect()),
        ("the last", (6..9).map(|i| (i, own(&[b'a' + i as u8; 67]))).collect()),
    ] {
        let (o, t) = both(&mut c, &mut r, &mut f, msg::WRITE_MANY, &many(what::QUICK, &recs));
        assert_eq!(o, t, "{what_}");
        read(&mut c, &mut r, &mut f);
    }
    r.restart();
    r.app.tick(5_000, &quiet());
    let mut c = Console::open(&mut r);
    read(&mut c, &mut r, &mut f);
    assert_eq!(all_records(&mut c, &mut r, what::CONTACT, 24).len(), 24);
}

/// APRS-42: Console's contacts: added, renamed and deleted by their callsign, in order, as Ferrite's radio side has them; 24.
#[test]
fn consoles_contacts() {
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let rec = |call: &str, name: &str, flags: u8| {
        let mut b = vec![0u8; 23];
        b[..call.len()].copy_from_slice(call.as_bytes());
        b[10..10 + name.len()].copy_from_slice(name.as_bytes());
        b[22] = flags;
        (0xFFFFu16, b)
    };
    // (Console's RadioSide keeps none, so its own rules' results: ferrite-app's contacts_over_the_link)
    let list = |c: &mut Console, r: &mut Rt880| {
        let a = c.one(r, msg::READ_MANY, &read_many_p(what::CONTACT, 0, 100));
        assert_eq!(a.status, 0);
        records(&a.rest).1
    };
    let is = |l: &[(&str, &str)]| l.iter().enumerate().map(|(i, (c, n))| (i as u16, rec(c, n, 0).1)).collect::<Vec<_>>();
    let mut write = |r: &mut Rt880, l: &[(u16, Vec<u8>)]| {
        let a = c.one(r, msg::WRITE_MANY, &many(what::CONTACT, l));
        (a.status, a.rest[0], String::from_utf8_lossy(&a.rest[1..]).into_owned(), list(&mut c, r))
    };
    assert_eq!(write(&mut r, &[rec("Q0ABC-9", "Ann's car", 0), rec("Q5XYZ", "", 0), rec("Q0ABC", "Ann", 0)]), (0, 3, String::new(), is(&[("Q0ABC", "Ann"), ("Q0ABC-9", "Ann's car"), ("Q5XYZ", "")])));
    assert_eq!(write(&mut r, &[rec("Q0ABC", "Anna", 0)]).3, is(&[("Q0ABC", "Anna"), ("Q0ABC-9", "Ann's car"), ("Q5XYZ", "")]));
    let two = is(&[("Q0ABC", "Anna"), ("Q5XYZ", "")]);
    assert_eq!(write(&mut r, &[rec("Q0ABC-9", "", 1)]).3, two);
    let bad = "callsign: capitals, digits and -, 3 to 9";
    for (l, s, why) in [(rec("Q0NONE", "", 1), Status::NotFound, ""), (rec("Q0", "short", 0), Status::Invalid, bad), (rec("q0abc", "", 0), Status::Invalid, bad), ((0, vec![1, 2, 3]), Status::Invalid, bad)] {
        assert_eq!(write(&mut r, &[l]), (s as u8, 0, why.to_string(), two.clone()));
    }
    for i in 0..30u8 {
        let l = rec(&format!("Q1A{}{}", (b'A' + i / 10) as char, (b'A' + i % 10) as char), &format!("number {i}"), 0);
        let a = write(&mut r, &[l]);
        assert_eq!((a.0, a.2.as_str()), if i < 22 { (0, "") } else { (Status::Invalid as u8, "24 contacts") }, "{i}");
    }
    // more than a frame holds: streamed, in the callsigns' order, and there after a restart
    let all = |c: &mut Console, r: &mut Rt880| all_records(c, r, what::CONTACT, 24);
    let was = all(&mut c, &mut r);
    assert_eq!(was.len(), 24);
    assert!(was.windows(2).all(|w| w[0].1[..10] < w[1].1[..10]));
    r.restart();
    r.app.tick(5_000, &quiet());
    let mut c = Console::open(&mut r);
    assert_eq!(all(&mut c, &mut r), was);
}

/// LINK-37: Console's "Beacon now": in words why not; and out it goes, as Ferrite's own radio would send it.
#[test]
fn consoles_beacon_now() {
    use ferrite_app_c::aprs_live::uaprs::ax25::Frame;
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut now = 1_000;
    let mut run = |r: &mut Rt880, ms: u32| {
        now += ms;
        r.app.tick(now, &quiet());
    };
    let mut ask = |r: &mut Rt880| {
        let a = c.one(r, msg::BEACON, &[]);
        (a.status, String::from_utf8(a.rest).unwrap())
    };
    let no = |t: &str| (Status::Invalid as u8, t.to_string());
    run(&mut r, 10);
    assert_eq!(ask(&mut r), no("APRS mode is off: MENU 0 5 3"));
    r.app.set_value(Item::AprsMode, 1);
    run(&mut r, 10);
    assert_eq!(ask(&mut r), no("No callsign: MENU 0 8 6 1"));
    let mut s = *r.app.settings();
    s.set_callsign(b"Q0TEST");
    r.app.set_all(&s);
    r.app.set_value(Item::Region, 3);
    run(&mut r, 10);
    assert_eq!(ask(&mut r), no("No position: MENU 0 6 9"));
    let mut s = *r.app.settings();
    (s.fixed_on, s.fixed.lat, s.fixed.lon) = (true, 454_215_833, -756_976_667);
    r.app.set_all(&s);
    (0..12).for_each(|_| run(&mut r, 1_000)); // (until it is known that there is no GPS receiver to wait for)
    let mut out = [0u8; 328];
    assert_eq!(r.app.packet_due(&mut out), None, "none by itself");
    assert_eq!(ask(&mut r), (0, String::new()));
    let n = r.app.packet_due(&mut out).expect("the beacon");
    let f = Frame::parse(&out[..n]).unwrap();
    assert_eq!((f.src.call(), f.src.ssid, f.info), (&b"Q0TEST"[..], 7, &b"=4525.29N/07541.86W["[..]));
    r.app.packet_sent(Ok(700));
    run(&mut r, 1_000);
    assert_eq!(r.app.packet_due(&mut out), None, "once");
}

/// The radio in APRS mode as Q0TEST-7, and a message to it from `from`.
fn on_aprs() -> Rt880 {
    let mut r = Rt880::new();
    let mut s = ferrite_app_c::settings::Settings::DEFAULT;
    s.set_callsign(b"Q0TEST");
    (s.region, s.aprs_mode) = (3, true);
    r.app.set_all(&s);
    r.app.tick(1_000, &quiet());
    r
}

fn message_in(r: &mut Rt880, from: &str, text: &str) {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let (a, mut o) = (|t: &str| Address::from_text(t.as_bytes()).unwrap(), [0u8; 328]);
    let n = Frame::new(a(from), a("APRS"), &[], format!(":Q0TEST-7 :{text}").as_bytes()).unwrap().write(&mut o).unwrap();
    r.app.packet(&o[..n]);
}

/// APRS-61.6: an open message stays open as others come and go, wherever that puts it in the list. Its own gone (deleted
/// from Console, or the oldest making room), its page closes: MENU there would read and answer another station's.
#[test]
fn a_page_stays_on_its_message() {
    use ferrite_console_core::aprs::msg_delete_payload;
    let _t = theme_lock();
    let mut r = on_aprs();
    let mut c = Console::open(&mut r);
    let shows = |r: &mut Rt880, all: &[&str]| {
        r.app.set_value(rt880_app::model::Item::Theme, 0); // drawn whole
        let w = drawn(r);
        assert!(all.iter().all(|s| w.iter().any(|w| w.contains(s))), "{:?} {all:?} {w:?}", r.app.screen());
    };
    let mut delete = |r: &mut Rt880, from: &str, text: &str| assert_eq!(c.one(r, msg::MSG_DELETE, &msg_delete_payload(true, from, text)).status, 0, "{text}");
    tap(&mut r, Key::Menu);
    typed(&mut r, "052");
    assert_eq!(r.app.screen(), Screen::Msgs);
    for (from, text) in [("Q1AAA", "one"), ("Q1BBB", "two"), ("Q1CCC", "three")] {
        message_in(&mut r, from, text);
    }
    tap(&mut r, Key::Up); // (the cursor stayed on the first)
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Msg);
    shows(&mut r, &["Q1BBB", "two"]);
    message_in(&mut r, "Q1DDD", "four");
    assert_eq!(r.app.screen(), Screen::Msg);
    shows(&mut r, &["Q1BBB", "two"]);
    delete(&mut r, "Q1DDD", "four");
    delete(&mut r, "Q1AAA", "one");
    assert_eq!(r.app.screen(), Screen::Msg);
    shows(&mut r, &["Q1BBB", "two"]);
    delete(&mut r, "Q1BBB", "two");
    assert_eq!(r.app.screen(), Screen::Msgs);
    shows(&mut r, &["three"]);
    // while an answer is written, that still goes to its station; then the list, not another's page
    message_in(&mut r, "Q1EEE", "five");
    tap(&mut r, Key::Up);
    tap(&mut r, Key::Menu);
    shows(&mut r, &["Q1EEE", "five"]);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    delete(&mut r, "Q1EEE", "five");
    assert_eq!(r.app.screen(), Screen::Text);
    shows(&mut r, &["Q1EEE"]);
    tap(&mut r, Key::Exit);
    assert_ne!(r.app.screen(), Screen::Text);
    if r.app.screen() == Screen::Msg {
        shows(&mut r, &["Q1EEE"]);
    }
}

/// APRS-2, HOME-15.3: \* on slot C in APRS mode is Mute speaker (0 5 9 6): kept over a power-off (ferrite#832), and C follows it
/// when Console changes it. \* \* from muted or not turns the slot off, nothing received there, and \* back on as it was.
#[test]
fn star_on_the_aprs_slot_is_mute_speaker() {
    let mut r = on_aprs();
    let mut con = Console::open(&mut r);
    let mut now = 1_000;
    let mut run = |r: &mut Rt880, ms: u32| {
        now += ms;
        r.app.tick(now, &quiet());
    };
    let is = |r: &Rt880| (r.app.muted() & 4 != 0, r.app.off() & 4 != 0, r.app.aprs_home());
    run(&mut r, 10);
    assert_eq!(is(&r), (true, false, true));
    // slot A's own \* leaves it
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Star);
    assert!(read_settings(&mut r, &mut con).aprs_mute && r.app.off() == 1);
    tap(&mut r, Key::Star);
    while r.app.active() != 2 {
        run(&mut r, 1_500);
        tap(&mut r, Key::Exit);
    }
    run(&mut r, 1_500);
    tap(&mut r, Key::Star);
    run(&mut r, 10);
    assert_eq!((is(&r), read_settings(&mut r, &mut con).aprs_mute), ((false, false, true), false));
    r.restart();
    let mut con = Console::open(&mut r);
    run(&mut r, 10);
    run(&mut r, 10);
    assert_eq!(is(&r), (false, false, true), "heard, as it was left");
    // from Console, both ways
    for mute in [true, false, true] {
        let mut s = read_settings(&mut r, &mut con);
        s.aprs_mute = mute;
        write_settings(&mut r, &mut con, &s);
        run(&mut r, 10);
        assert_eq!(is(&r), (mute, false, true));
    }
    // off and on again, from muted and from heard
    while r.app.active() != 2 {
        run(&mut r, 1_500);
        tap(&mut r, Key::Exit);
    }
    for mute in [true, false] {
        run(&mut r, 1_500);
        tap(&mut r, Key::Star);
        tap(&mut r, Key::Star);
        run(&mut r, 10);
        assert_eq!(is(&r), (mute, true, false), "off");
        assert_eq!(read_settings(&mut r, &mut con).aprs_mute, mute);
        run(&mut r, 1_500);
        tap(&mut r, Key::Star);
        run(&mut r, 10);
        assert_eq!(is(&r), (mute, false, true), "on as it was");
        run(&mut r, 1_500);
        tap(&mut r, Key::Star);
        run(&mut r, 10);
        assert_eq!(is(&r).0, !mute);
    }
}

/// LINK-47: an answer of Live View's draws the screen again once, however many lines it holds (it was once a line and once
/// more for the one that had no room, the receiver, the keys and PTT waiting); a stream and a page at a time give the same
/// lines.
#[test]
fn live_view_draws_once_an_answer() {
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    r.app.set_value(rt880_app::model::Item::MenuTime, 0);
    r.app.set_value(rt880_app::model::Item::Light, 0);
    for k in 0..12 {
        let at = 10_000 + k * 60_000;
        r.app.log_event(heard(&(100 + k).to_string(), 0, 14_400_000, at));
        r.app.tick(at + 4_000, &quiet());
    }
    tap(&mut r, Key::Menu);
    typed(&mut r, "041");
    assert_eq!(r.app.screen(), Screen::Events);
    let read = |r: &Rt880| r.spi.0.borrow().read.get();
    let was = read(&r);
    drawn(&mut r);
    let one = read(&r) - was;
    assert!(one > 500, "{one}");
    let was = read(&r);
    let (_, answers) = c.all(&mut r, msg::STREAM, &[msg::UI, 3]);
    let cost = read(&r) - was;
    let text: String = answers.iter().map(|a| TextChunk::parse(&a.rest).unwrap().text).collect();
    assert!(answers.len() > 5 && cost <= answers.len() as u32 * one, "{cost} bytes read, {one} a drawing, {} answers", answers.len());
    let (mut paged, mut a) = (String::new(), c.one(&mut r, msg::UI, &[3]));
    loop {
        let t = TextChunk::parse(&a.rest).unwrap();
        paged += &t.text;
        if !t.more {
            break;
        }
        a = c.one(&mut r, msg::MORE, &[]);
    }
    assert_eq!(paged, text);
}

/// A line without the room for all of it ends at a whole word, as Ferrite's do since v0.9.18 (`w::fit_name`): a message's
/// preview in the list, and what is on the other slots under the Single layout.
#[test]
fn a_cut_line_ends_at_a_whole_word() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = on_aprs();
    r.app.set_value(Item::Light, 0);
    let text = "The boat leaves the harbour at half past nine tomorrow";
    let whole = |w: &[String], all: &str| {
        let cut: Vec<_> = w.iter().filter(|w| w.len() > 9 && all.starts_with(w.as_str())).collect();
        assert_eq!(cut.len(), 1, "{w:?}");
        assert!(cut[0].len() < all.len() && all[cut[0].len()..].starts_with(' '), "{cut:?}");
    };
    message_in(&mut r, "Q1AAA", text);
    while r.app.screen() != Screen::Home {
        tap(&mut r, Key::Exit);
    }
    tap(&mut r, Key::Menu);
    typed(&mut r, "052");
    r.app.set_value(Item::Theme, 0); // drawn whole
    whole(&drawn(&mut r), text);
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    // (slot B is on channel 4)
    let (all, name) = (all_records(&mut c, &mut r, what::CHANNEL, 4000), "Rye Harbour boat");
    let rec = edited(&all.iter().find(|x| x.0 == 4).unwrap().1, name, 14_570_000);
    for (m, p) in [(msg::BEGIN, vec![3, 0]), (msg::WRITE_MANY, many(what::CHANNEL, &[(4, rec)])), (msg::END, vec![])] {
        assert_eq!(c.one(&mut r, m, &p).status, 0);
    }
    r.app.set_value(Item::Layout, 1);
    r.app.set_value(Item::Theme, 0);
    whole(&drawn(&mut r), &format!("145.700 \u{b7} {name}"));
}

/// SBAR-5: every screen a menu number opens has its name in the status bar beside a message unread, and twelve: whole, short,
/// or its first words. Ferrite's bar leaves out a name that doesn't fit, and has short forms for its own alone.
#[test]
fn the_bar_always_names_the_screen() {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = on_aprs();
    r.app.set_value(Item::Light, 0);
    let mut names = std::collections::BTreeMap::new();
    for (n, unread) in [(1, "1"), (12, "12")] {
        for k in names.is_empty() as u32..=n {
            message_in(&mut r, &format!("Q{k}AAA"), &format!("number {k}"));
        }
        r.app.tick(5_000 * n, &quiet()); // (they are counted)
        let bar = |r: &mut Rt880| {
            r.app.set_value(Item::Theme, 0); // drawn whole
            let w = drawn(r);
            let i = w.iter().position(|s| s == unread).unwrap_or_else(|| panic!("{unread} unread: {w:?}"));
            w[..i].join(" ")
        };
        for m in 11..100 {
            while r.app.screen() != Screen::Home {
                tap(&mut r, Key::Exit);
            }
            tap(&mut r, Key::Menu);
            typed(&mut r, &format!("0{m}"));
            let s = r.app.screen();
            if !matches!(s, Screen::Home | Screen::More | Screen::Quick) {
                let name = bar(&mut r);
                assert!(name.len() > 1, "{unread} unread, MENU 0 {} {}, {s:?}: {name:?}", m / 10, m % 10);
                names.entry((unread, m)).or_insert(name);
            }
        }
        while r.app.screen() != Screen::Home {
            tap(&mut r, Key::Exit);
        }
    }
    for (m, one, twelve) in [(53, "APRS", "APRS"), (25, "Local", "Local"), (13, "Priority", "Priorit"), (22, "Repeater", "Rptr"), (87, "Busy", "Busy")] {
        assert_eq!((names[&("1", m)].as_str(), names[&("12", m)].as_str()), (one, twelve), "MENU 0 {} {}", m / 10, m % 10);
    }
}

/// VFO-21: a step out of 660-840 MHz, where no receiver hears anything, goes to its far end; a frequency typed there stays.
#[test]
fn a_step_goes_over_the_gap() {
    let mut r = Rt880::new();
    let mut at = |f: u32, k: Key| {
        r.app.set_freq(0, f);
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Up(k));
        r.app.slot(0).f
    };
    for (f, k, to) in [
        (66_000_000, Key::Up, 84_000_000),
        (65_999_500, Key::Up, 84_000_000),
        (84_000_000, Key::Down, 66_000_000),
        (84_001_250, Key::Down, 84_000_000),
        (65_998_750, Key::Up, 66_000_000),
        (70_000_000, Key::Up, 84_000_000),
        (70_000_000, Key::Down, 66_000_000),
    ] {
        assert_eq!(at(f, k), to, "{f} {k:?}");
    }
    type_mhz(&mut r, "700");
    assert_eq!(r.app.slot(0).f, 70_000_000);
    // nor is there anything to scan: it says so (it ended at once without a word)
    tap(&mut r, Key::Side2);
    assert!(!r.app.scanning());
    let mut c = Console::open(&mut r);
    assert_eq!(readback(&mut c, &mut r).toast.map(|t| (t.head, t.body)), said("No scan here", "660-840 is not received"));
}
