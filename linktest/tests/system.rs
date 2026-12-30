//! What is around the radio (sounds, lights, the PIN, the clock by hand, the reset) through the app's own keys, its settings
//! record and Console's link, on a flash in memory that stops the test on any write outside the store.
use ferrite_app_c::persist::{Persist, Source};
use ferrite_app_c::settings::Settings;
use ferrite_console_core::session::{Answer, Session, CTRL_C};
use ferrite_core_c::link::{msg, what, Status};
use ferrite_core_c::{permit, tonegen};
use rt880_app::keys::{Ev, Key};
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::sounds::{ALERT, KEY, MESSAGE, PERMIT, PULSE, REFUSED};
use rt880_app::store::{Done, Flash, Mounted, FAULT, META, SECTOR};
use rt880_app::wps::WPS;
use rt880_app::{App, Cmd, Live, Screen};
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

/// The channels' positions and the lists (0x0D2000), the waypoints, the store's sectors, the APRS messages, the satellites, the event log, the
/// slots' log, what APRS keeps and what the decoders heard, written out here on their own.
fn ours(a: u32) -> bool {
    (0x0D_2000..0x0D_6000).contains(&a) || (0x0D_8000..0x0F_4000).contains(&a) || (0x0F_C000..0x10_0000).contains(&a)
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
    /// Events that came with an answer.
    ev: Vec<Answer>,
}

impl Console {
    fn open(r: &mut Rt880) -> Self {
        let mut s = Session::new();
        assert!(r.feed(&[CTRL_C]).is_empty(), "Ctrl-C before the link has the port is the terminal's");
        let sync = s.take_cable(0.0);
        assert!(r.feed(&sync).is_empty(), "a lone 0x00 is only a sync");
        Console { s, now: 0.0, ev: vec![] }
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
        let (ev, answers) = self.s.feed(&back).into_iter().partition(|a| a.event);
        self.ev.extend::<Vec<Answer>>(ev);
        (seq, answers)
    }

    fn one(&mut self, r: &mut Rt880, ty: u8, p: &[u8]) -> Answer {
        let (seq, answers) = self.all(r, ty, p);
        let mut mine: Vec<Answer> = answers.into_iter().filter(|a| a.answers(ty, seq)).collect();
        assert_eq!(mine.len(), 1, "one answer to {ty:#04x}");
        mine.remove(0)
    }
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


struct VecSink(Vec<u8>);

impl ferrite_app_c::persist::Sink for VecSink {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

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

/// The settings as Console writes them, from what they are.
fn console_sets(r: &mut Rt880, f: impl Fn(&mut Settings)) {
    let mut c = Console::open(r);
    let mut s = read_settings(r, &mut c);
    f(&mut s);
    write_settings(r, &mut c, &s);
}

fn settings(r: &mut Rt880) -> Settings {
    let mut c = Console::open(r);
    read_settings(r, &mut c)
}

fn quiet() -> Live {
    Live { minutes: 0xFFFF, ..Live::new() }
}

fn tap(r: &mut Rt880, k: Key) {
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Short(k));
    r.app.key(Ev::Up(k));
}

fn hold(r: &mut Rt880, k: Key) {
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Long(k));
    r.app.key(Ev::Up(k));
}

fn typed(r: &mut Rt880, digits: &str) {
    for c in digits.bytes() {
        tap(r, Key::Digit(c - b'0'));
    }
}

fn cmds(r: &mut Rt880) -> Vec<Cmd> {
    std::iter::from_fn(|| r.app.pop_cmd()).filter(|c| !matches!(c, Cmd::Beep)).collect()
}

/// The readback's text: 0 what the screen says, 3 as it is drawn.
fn readback(r: &mut Rt880, what: u8) -> String {
    let mut c = Console::open(r);
    let (_, answers) = c.all(r, msg::STREAM, &[msg::UI, what]);
    answers.iter().map(|a| ferrite_console_core::answers::TextChunk::parse(&a.rest).expect("a text chunk").text).collect()
}

fn ui(r: &mut Rt880) -> ferrite_console_core::ui::Ui {
    ferrite_console_core::ui::parse(&readback(r, 0))
}

fn drawn(r: &mut Rt880) -> String {
    readback(r, 3)
}

/// Home, from wherever it is (held on home EXIT is the zone list).
fn go_home(r: &mut Rt880) {
    while r.app.screen() != Screen::Home {
        hold(r, Key::Exit);
    }
}

/// A toast on the screen: its two lines.
fn toast(r: &mut Rt880) -> Option<(String, String)> {
    ui(r).toast.map(|t| (t.head, t.body))
}

fn said(a: &str, b: &str) -> Option<(String, String)> {
    Some((a.into(), b.into()))
}

/// The settings that began to count in this version: each from Console, and to it.
#[test]
fn each_new_setting_is_ferrites_field_both_ways() {
    type Get = fn(&Settings) -> u8;
    type Set = fn(&mut Settings, u8);
    let all: [(Item, u8, Get, Set); 18] = [
        (Item::Tz, 38, |s| s.tz, |s, v| s.tz = v),
        (Item::KeyLight, 4, |s| s.keypad_light, |s, v| s.keypad_light = v),
        (Item::Leds, 3, |s| s.leds, |s, v| s.leds = v),
        (Item::BeepVol, 4, |s| s.beep_vol - 1, |s, v| s.beep_vol = v + 1), // (Ferrite's 1 to 4)
        (Item::AlertTones, 2, |s| s.alert_tones as u8, |s, v| s.alert_tones = v != 0),
        (Item::MsgVol, 4, |s| s.msg_vol, |s, v| s.msg_vol = v),
        (Item::PermitVol, 11, |s| s.permit_vol, |s, v| s.permit_vol = v),
        (Item::ToneLevel, 3, |s| s.tone_level, |s, v| s.tone_level = v),
        (Item::Sidetone, 2, |s| s.dtmf_sidetone as u8, |s, v| s.dtmf_sidetone = v != 0),
        (Item::PinMode, 3, |s| s.pin_mode, |s, v| s.pin_mode = v),
        (Item::ChanOnly, 2, |s| s.chan_only as u8, |s, v| s.chan_only = v != 0),
        (Item::Lpm, 3, |s| s.lpm, |s, v| s.lpm = v),
        (Item::LpmBelow, 4, |s| s.lpm_below / 10 - 1, |s, v| s.lpm_below = 10 * v + 10),
        (Item::AutoOff, 5, |s| s.auto_off, |s, v| s.auto_off = v),
        (Item::DtmfRx, 2, |s| s.dtmf_rx as u8, |s, v| s.dtmf_rx = v != 0),
        (Item::MsgCard, 2, |s| s.msg_card as u8, |s, v| s.msg_card = v != 0),
        (Item::BootScreen, 3, |s| s.boot_card, |s, v| s.boot_card = v),
        (Item::PicTime, 3, |s| s.picture_time, |s, v| s.picture_time = v),
    ];
    for (it, n, get, set) in all {
        let mut r = Rt880::new();
        r.app.tick(10_000, &quiet());
        for v in 0..n {
            r.app.set_value(it, v);
            assert_eq!((r.app.value(it), get(&settings(&mut r))), (v, v), "{it:?} on the radio, read by Console");
        }
        for v in (0..n).rev() {
            console_sets(&mut r, |s| set(s, v));
            // (the PIN and when it is asked for are the radio's own: Console can't change them)
            assert_eq!(r.app.value(it), if it == Item::PinMode { n - 1 } else { v }, "{it:?} from Console");
        }
        r.app.set_value(it, n - 1);
        r.app.save_now();
        r.restart();
        assert_eq!(r.app.value(it), n - 1, "{it:?} after a restart");
    }
}

/// Where this radio starts otherwise than Ferrite: what was not tried on it yet is off, and it beeps and lights as it did.
#[test]
fn what_a_new_radio_starts_with() {
    let mut r = Rt880::new();
    let s = settings(&mut r);
    assert_eq!((s.keypad_light, s.leds, s.dtmf_sidetone, s.beep_vol), (0, 1, false, 4));
    let d = Settings::DEFAULT;
    assert_eq!((s.alert_tones, s.msg_vol, s.permit_on, s.permit_vol, s.tone_level), (d.alert_tones, d.msg_vol, false, d.permit_vol, 1));
    assert_eq!((s.pin_mode, s.pin_len, s.chan_only, s.vox), (0, 0, false, false));
}

/// A store an older version left: what Console had written into the fields it ignored doesn't switch on by itself.
#[test]
fn what_an_older_version_ignored_starts_afresh() {
    let mut r = Rt880::new();
    console_sets(&mut r, |s| {
        (s.keypad_light, s.leds, s.tone_level, s.dtmf_sidetone, s.chan_only) = (3, 2, 2, true, true);
        (s.tz, s.beep_vol) = (5, 1);
        s.permit_on = true;
    });
    r.app.save_now();
    let seen = (META % SECTOR) as usize + 64 + 63;
    assert_eq!(r.spi.sector(META)[seen], 5);
    r.spi.sector(META)[seen] = 3; // (as v0.89 leaves it)
    r.restart();
    let s = settings(&mut r);
    assert_eq!((s.keypad_light, s.leds, s.tone_level, s.dtmf_sidetone, s.pin_mode, s.chan_only), (0, 1, 1, false, 0, false));
    assert_eq!((s.permit_on, s.beep_vol), (false, 4));
    assert_eq!(s.tz, 5, "(the clock used it already)");
    // and once it has started, they count
    r.app.set_value(Item::Leds, 2);
    r.app.save_now();
    r.restart();
    assert_eq!(settings(&mut r).leds, 2);
}

/// DTMF decode and Message card count from v0.97 on: whatever an older version's record says of them, they start on; v0.90's
/// own stay as they were set.
#[test]
fn what_v0_96_ignored_starts_on() {
    let mut r = Rt880::new();
    assert_eq!((r.app.value(Item::DtmfRx), r.app.value(Item::MsgCard)), (1, 1), "a new radio");
    console_sets(&mut r, |s| (s.dtmf_rx, s.msg_card, s.leds) = (false, false, 2));
    r.app.save_now();
    r.restart();
    assert_eq!((r.app.value(Item::DtmfRx), r.app.value(Item::MsgCard)), (0, 0), "set, and kept");
    r.spi.sector(META)[(META % SECTOR) as usize + 64 + 63] = 4;
    r.restart();
    assert_eq!((r.app.value(Item::DtmfRx), r.app.value(Item::MsgCard), settings(&mut r).leds), (1, 1, 2));
}

/// 0 4 3, DEC-6: what the radio asks before a digit it heard counts. On to begin with; never in Low Power Mode.
#[test]
fn dtmf_decode_off_and_on() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    assert!(r.app.dtmf_wanted());
    r.app.set_value(Item::DtmfRx, 0);
    assert!(!r.app.dtmf_wanted());
    r.app.set_value(Item::DtmfRx, 1);
    r.app.set_value(Item::Lpm, 1);
    r.app.tick(20_000, &quiet());
    assert!(r.app.low_power() && !r.app.dtmf_wanted());
    r.app.set_value(Item::Lpm, 0);
    r.app.tick(30_000, &quiet());
    assert!(r.app.dtmf_wanted());
}

fn notes(r: &Rt880, s: u8) -> Vec<(u16, u32, u16)> {
    (0..).map_while(|i| r.app.sound(s, i)).take(400).collect()
}

/// Each sound's notes, lengths and level are Ferrite's.
#[test]
fn the_sounds_are_ferrites() {
    let mut r = Rt880::new();
    for vol in 1..5u8 {
        console_sets(&mut r, |s| s.beep_vol = vol);
        let l = tonegen::beep_level(vol) as usize;
        for (s, hz, ms) in [(KEY, 1000, 30), (REFUSED, 440, 80), (ALERT, 1050, 500)] {
            assert_eq!(notes(&r, s), [(hz, ms * 1000, PULSE[l])], "sound {s} at {vol}");
        }
    }
    // a message's: every row of notes but Off's, at its own volume
    for vol in 0..4u8 {
        r.app.set_value(Item::MsgVol, vol);
        let l = PULSE[tonegen::CHIME_LEVELS[vol as usize] as usize];
        for kind in 0..5u8 {
            r.app.set_value(Item::MsgSound, kind);
            let got = notes(&r, MESSAGE);
            if kind == tonegen::CHIME_PACKET {
                assert_eq!(got.len(), tonegen::PACKET.len() * tonegen::PACKET_REPEAT as usize);
                for (g, (hz, bits)) in got.iter().zip(tonegen::PACKET.iter().cycle()) {
                    assert_eq!(*g, (*hz, *bits as u32 * 10_000 / 12, l));
                }
            } else {
                let theirs: Vec<_> = tonegen::CHIMES[kind as usize].iter().map(|&(hz, ms)| (hz, ms as u32 * 1000, l)).collect();
                assert_eq!(got, theirs, "message sound {kind}");
            }
        }
    }
    // talk permit's: Ferrite's own steps, cut at half a second, at its level from the beep's
    let raws: [[permit::Step; 6]; 5] = [
        [(1200, 60), (0, 30), (1600, 80), (900, 0), (2000, 100), (2000, 100)],
        [(1000, 300), (1500, 300), (500, 10), (500, 10), (0, 0), (0, 0)],
        [(299, 100), (3001, 100), (300, 100), (3000, 100), (400, 100), (400, 100)],
        [(1200, 0); 6],
        [(1000, 10); 6],
    ];
    for raw in raws {
        for (beep, vol) in [(1, 0), (2, 5), (4, 10), (4, 0), (1, 7)] {
            console_sets(&mut r, |s| {
                (s.permit_on, s.beep_vol, s.permit_vol) = (true, beep, vol);
                s.permit_hz = raw.map(|x| x.0);
                s.permit_ms = raw.map(|x| x.1);
            });
            let l = PULSE[permit::level(tonegen::beep_level(beep), vol as i8 - 5) as usize];
            let theirs: Vec<_> = permit::steps(&raw).map(|(hz, ms)| (hz, ms as u32 * 1000, l)).collect();
            assert_eq!(notes(&r, PERMIT), theirs, "{raw:?}");
        }
    }
    assert!(PULSE.windows(2).all(|w| w[0] < w[1]) && PULSE[11] == 500, "louder is wider, Max a square wave");
}

/// SND-4: a refused PTT and a message not sent say so with a beep; TX-30.2: the time-out with the alert tone, once the transmitter
/// is off, whatever 0 7 5 3 says (as Ferrite's).
#[test]
fn what_is_refused_beeps_and_a_timeout_is_an_alert() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    r.app.set_freq(0, 9_850_000);
    r.app.set_mode(0, 6);
    cmds(&mut r);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(cmds(&mut r), [Cmd::Sound(REFUSED)], "a broadcast");
    r.app.key(Ev::Up(Key::Ptt));
    assert!(cmds(&mut r).is_empty());
    for on in [1, 0] {
        let mut r = Rt880::new();
        r.app.tick(10_000, &quiet());
        r.app.set_value(Item::Region, 3);
        r.app.set_value(Item::AlertTones, on);
        console_sets(&mut r, |s| s.tx_timeout = 0);
        r.app.set_value(Item::Tot, 1); // 1 min
        r.app.tick(20_000, &quiet());
        r.app.key(Ev::Down(Key::Ptt));
        assert_eq!(cmds(&mut r).last(), Some(&Cmd::Tx(true)));
        let keyed = Live { tx_state: 1, ..quiet() };
        let mut all = vec![];
        for t in (20_000..85_000).step_by(100) {
            r.app.tick(t, &if all.contains(&Cmd::TxCut) { quiet() } else { keyed });
            all.extend(cmds(&mut r));
        }
        let cut = all.iter().position(|c| *c == Cmd::TxCut).expect("cut");
        assert_eq!(all.iter().skip(cut + 1).filter(|c| **c == Cmd::Sound(ALERT)).count(), 1, "alert tones {on}: {all:?}");
        assert!(!all[..cut].iter().any(|c| matches!(c, Cmd::Sound(_))), "nothing on the air: {all:?}");
    }
}

/// What is sent with no extras asked for (an APRS packet) has a sub-tone as strong as Subtone level's Normal, not Low.
#[test]
fn a_subtone_is_normal_unless_set() {
    let d = rt880_app::model::TxExtras::default();
    assert_eq!((d.sub, rt880_app::model::SUB_GAIN[d.sub as usize]), (1, (74, 51)), "what this radio always sent");
    assert!(!d.permit && !d.sidetone && !d.led && !d.tail_tx && d.end_tone == 0);
    let mut r = Rt880::new();
    assert_eq!(r.app.tx_extras().sub, 1);
    for v in [0, 2, 1] {
        r.app.set_value(Item::ToneLevel, v);
        assert_eq!(r.app.tx_extras().sub, v);
    }
}

/// A value past the end of its list (a damaged record, or Console's): used as the menu shows it, the default, not as the last
/// choice: no High sub-tone, no key light always on.
#[test]
fn a_value_out_of_range_is_the_default() {
    let mut r = Rt880::new();
    console_sets(&mut r, |s| (s.tone_level, s.keypad_light, s.leds) = (7, 9, 9));
    for _ in 0..2 {
        assert_eq!(settings(&mut r).tone_level, 7, "kept as it is");
        assert_eq!([Item::ToneLevel, Item::KeyLight, Item::Leds].map(|it| r.app.get(it)), [1, 0, 1]);
        assert_eq!(r.app.tx_extras().sub, 1, "sent at Normal");
        r.app.tick(1_000, &quiet());
        assert_eq!((r.app.lamps(false, false), r.app.lamps(true, false), r.app.lamps(false, true)), (0, 1, 2));
        r.app.save_now();
        r.restart();
    }
}

/// The LEDs' and the key light's rules (0 7 6, 0 7 4 5), as Ferrite's lights.rs.
#[test]
fn the_leds_and_the_key_light() {
    let (green, red, keys) = (1, 2, 4);
    let mut r = Rt880::new();
    let live = Live { battery_pct: 90, ..quiet() };
    r.app.tick(1_000, &live);
    for (mode, open, keyed) in [(0, 0, 0), (1, green, red), (2, green, red)] {
        r.app.set_value(Item::Leds, mode);
        assert_eq!((r.app.lamps(true, false), r.app.lamps(false, true), r.app.lamps(true, true)), (open, keyed, keyed));
        assert_eq!(r.app.lamps(false, false), 0, "a lit screen: no heartbeat");
    }
    // the heartbeat, on a dark screen, in the battery's colour
    console_sets(&mut r, |s| (s.leds, s.backlight, s.dim) = (2, 1, false));
    let mut now = 1_000;
    let mut beats = |r: &mut Rt880, live: Live| {
        now += 200_000;
        r.app.tick(now, &live);
        assert!(r.app.dark());
        let mut seen = vec![];
        for t in 0..20_000 / 20 {
            r.app.tick(now + t * 20, &live);
            seen.push(r.app.lamps(false, false));
        }
        now += 20_000;
        let on: Vec<u8> = seen.iter().copied().filter(|&l| l != 0).collect();
        assert!(on.len() >= 20 && on.len() <= 28, "120 ms every 5 s: {}", on.len());
        assert!(on.iter().all(|&l| l == on[0]));
        on[0]
    };
    assert_eq!(beats(&mut r, live), green);
    assert_eq!(beats(&mut r, Live { battery_pct: 50, ..live }), green | red);
    assert_eq!(beats(&mut r, Live { battery_pct: 10, ..live }), red);
    // the key light: Off, with the screen, on a key press, always; never while transmitting
    console_sets(&mut r, |s| (s.leds, s.backlight) = (1, 0));
    let mut t = now + 1_000;
    for (mode, fresh, later) in [(0, 0, 0), (1, keys, keys), (2, keys, 0), (3, keys, keys)] {
        r.app.set_value(Item::KeyLight, mode);
        t += 1_000;
        r.app.tick(t, &live);
        tap(&mut r, Key::Side1);
        assert_eq!(r.app.lamps(false, false), fresh, "mode {mode}, a key");
        assert_eq!(r.app.lamps(false, true), red, "mode {mode}, keyed");
        t += 6_000;
        r.app.tick(t, &live);
        assert_eq!(r.app.lamps(false, false), later, "mode {mode}, 6 s on");
    }
}

/// Talk permit's editor: Ferrite's steps on this radio's keys.
#[test]
fn the_talk_permit_editor() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    tap(&mut r, Key::Menu);
    typed(&mut r, "0757");
    assert_eq!(r.app.screen(), Screen::Permit);
    cmds(&mut r);
    tap(&mut r, Key::Menu);
    assert_eq!(cmds(&mut r), [Cmd::Sound(PERMIT)], "MENU plays it, off or on");
    tap(&mut r, Key::Hash);
    assert!(settings(&mut r).permit_on);
    let before = settings(&mut r);
    r.app.key(Ev::Down(Key::Side2));
    for _ in 0..3 {
        tap(&mut r, Key::Up);
    }
    r.app.key(Ev::Up(Key::Side2));
    let s = settings(&mut r);
    assert_eq!(s.permit_hz[0], before.permit_hz[0] + 30);
    assert_eq!(s.permit_hz[1..], before.permit_hz[1..]);
    // its length, on step 2, no longer than half a second in all
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Down);
    r.app.key(Ev::Down(Key::Side2));
    for _ in 0..60 {
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
    }
    r.app.key(Ev::Up(Key::Side2));
    let s = settings(&mut r);
    assert!(s.permit_ms.iter().take_while(|&&m| m != 0).sum::<u16>() <= 500, "{:?}", s.permit_ms);
    assert_eq!(s.permit_hz[1], before.permit_hz[1]);
    assert_eq!(r.app.screen(), Screen::Permit, "SIDE2 let go opens nothing");
}

/// GPS-23: the date and time by hand (0 6 6, #), local, in the time zone set; the clock runs on from it.
#[test]
fn the_clock_by_hand() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    assert_eq!(r.app.clock(), None);
    tap(&mut r, Key::Menu);
    typed(&mut r, "066");
    assert_eq!(r.app.screen(), Screen::Edit(Item::Clock));
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::Text);
    tap(&mut r, Key::Hash);
    typed(&mut r, "2026130814"); // no thirteenth month, and too short
    tap(&mut r, Key::Menu);
    assert_eq!(toast(&mut r), said("Date and time", "like 202610081430"));
    assert_eq!((r.app.screen(), r.app.clock()), (Screen::Text, None), "to be put right");
    for _ in 0..10 {
        tap(&mut r, Key::Exit);
    }
    typed(&mut r, "2026100814309"); // (a digit too many isn't taken)
    tap(&mut r, Key::Menu);
    assert_eq!(toast(&mut r), said("Clock", "set"));
    assert_eq!(r.app.clock(), Some(14 * 60 + 30));
    r.app.tick(10_000 + 31 * 60_000, &quiet());
    assert_eq!(r.app.clock(), Some(15 * 60 + 1));
    // another zone: the same moment, its own time
    let tz = r.app.value(Item::Tz);
    r.app.set_value(Item::Tz, tz + 1);
    assert_ne!(r.app.clock(), Some(15 * 60 + 1));
}

/// Sets a PIN with the lock's mode at MENU 0 9 3 1.
fn set_pin(r: &mut Rt880, mode: u8, pin: &str) {
    go_home(r);
    tap(r, Key::Menu);
    typed(r, "0931");
    assert_eq!(r.app.screen(), Screen::Edit(Item::PinMode));
    for _ in 0..mode {
        tap(r, Key::Up);
    }
    assert_eq!(settings(r).pin_mode, 0, "not before its PIN");
    tap(r, Key::Menu);
    assert!(matches!(r.app.screen(), Screen::Pin(_)));
    typed(r, pin);
    tap(r, Key::Menu);
    typed(r, pin);
    tap(r, Key::Menu);
    assert_eq!(toast(r), said("PIN set", ""));
    let s = settings(r);
    // (LINK-21: Console sees that there is one, never what it is)
    assert_eq!((s.pin_mode, s.pin, s.pin_len), (mode, 0, pin.len() as u8));
}

/// A new start, as the radio side makes it.
fn start(r: &mut Rt880) {
    r.app.save_now();
    r.restart();
    r.app.power_on();
    r.app.tick(10_000, &quiet());
}

/// PIN-1 to PIN-4: asked at power on, nothing before it but listening; three tries, then 30 s, over a restart too.
#[test]
fn the_pin_at_power_on() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    r.app.power_on();
    assert_eq!(r.app.screen(), Screen::Home, "none set");
    r.app.set_value(Item::Region, 3);
    set_pin(&mut r, 1, "0042");
    start(&mut r);
    assert_eq!(r.app.screen(), Screen::Pin(0));
    cmds(&mut r);
    // nothing else works
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Up(Key::Ptt));
    for k in [Key::Exit, Key::Hash, Key::Star, Key::Side1, Key::Side2, Key::Up, Key::Alarm] {
        tap(&mut r, k);
        hold(&mut r, k);
    }
    assert_eq!(r.app.screen(), Screen::Pin(0));
    assert!(!cmds(&mut r).iter().any(|c| matches!(c, Cmd::Tx(_) | Cmd::TxEmergency | Cmd::Tune { .. })));
    // the same number with other digits in front is not it, nor is the start of it
    for wrong in ["42", "42000", "1042"] {
        typed(&mut r, wrong);
        tap(&mut r, Key::Menu);
        assert_eq!(r.app.screen(), Screen::Pin(0), "{wrong}");
        for _ in 0..6 {
            tap(&mut r, Key::Exit);
        }
    }
    assert!(drawn(&mut r).contains("1 attempt left"), "(two digits aren't a try)");
    typed(&mut r, "9999");
    tap(&mut r, Key::Menu);
    assert!(drawn(&mut r).contains("Wait 30 s"));
    typed(&mut r, "0042");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Pin(0), "30 s first");
    // off and on doesn't shorten it
    start(&mut r);
    r.app.tick(35_000, &quiet());
    typed(&mut r, "0042");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Pin(0));
    r.app.tick(41_000, &quiet());
    typed(&mut r, "0042");
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Home);
    let s = settings(&mut r);
    assert_eq!((s.pin_misses, s.pin_wait), (0, 0));
    r.app.key(Ev::Down(Key::Ptt));
    assert!(cmds(&mut r).iter().any(|c| matches!(c, Cmd::Tx(true))), "and the radio works");
}

/// KEY-16: with "Power on + unlock" hold # asks for it; PTT goes on working (the keypad's lock); PIN-9, PIN-10: changing it and
/// turning it off want the old one.
#[test]
fn the_pin_to_unlock_to_change_and_to_turn_off() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    r.app.set_value(Item::Region, 3);
    set_pin(&mut r, 2, "123456");
    go_home(&mut r);
    r.app.tick(20_000, &quiet());
    hold(&mut r, Key::Hash);
    assert!(r.app.locked());
    r.app.tick(30_000, &quiet());
    hold(&mut r, Key::Hash);
    assert_eq!((r.app.screen(), r.app.locked()), (Screen::Pin(1), true));
    cmds(&mut r);
    r.app.key(Ev::Down(Key::Ptt));
    assert!(cmds(&mut r).iter().any(|c| matches!(c, Cmd::Tx(true))));
    r.app.key(Ev::Up(Key::Ptt));
    r.app.tick(31_000, &quiet());
    typed(&mut r, "123456");
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.locked()), (Screen::Home, false));
    // change it: the old one, the new one twice (differing: again)
    tap(&mut r, Key::Menu);
    typed(&mut r, "0933");
    for p in ["123456", "7777", "7778", "7777", "7777"] {
        typed(&mut r, p);
        tap(&mut r, Key::Menu);
    }
    let s = settings(&mut r);
    assert_eq!((s.pin_len, s.pin_mode), (4, 2));
    // off: EXIT leaves it on
    let off = |r: &mut Rt880| {
        go_home(r);
        tap(r, Key::Menu);
        typed(r, "0931");
        tap(r, Key::Up); // (round to Off)
        tap(r, Key::Menu);
    };
    off(&mut r);
    assert_eq!(r.app.screen(), Screen::Pin(2));
    tap(&mut r, Key::Exit);
    assert_eq!(settings(&mut r).pin_mode, 2);
    off(&mut r);
    typed(&mut r, "7777");
    tap(&mut r, Key::Menu);
    assert_eq!(toast(&mut r), said("PIN lock off", ""));
    assert_eq!(settings(&mut r).pin_mode, 0);
    start(&mut r);
    assert_eq!(r.app.screen(), Screen::Home);
}

/// PIN-5: channel-only mode: no menu, no editing, no VFO; the channels, the zones, the squelch and PTT work; hold # leaves it, by
/// the PIN when there is one.
#[test]
fn channel_only_mode() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    hold(&mut r, Key::Star); // (a channel first)
    let on = |r: &mut Rt880| {
        go_home(r);
        tap(r, Key::Menu);
        typed(r, "0932");
        tap(r, Key::Up);
        assert!(!settings(r).chan_only, "at MENU, not before");
        tap(r, Key::Menu);
        assert_eq!(toast(r), said("Channel-only", "hold # to leave"));
        assert_eq!(r.app.screen(), Screen::Home);
        assert!(settings(r).chan_only);
    };
    assert!(r.app.slot(0).chan.is_some());
    on(&mut r);
    let was = r.app.slot(0);
    // a number is a channel's, never a frequency
    typed(&mut r, "14555");
    assert_eq!(toast(&mut r), said("Channel-only", "hold # to leave"));
    tap(&mut r, Key::Star);
    go_home(&mut r);
    assert_eq!(r.app.slot(0).f, was.f);
    let mut t = 20_000;
    for (k, long) in [(Key::Menu, false), (Key::Menu, true), (Key::Star, true), (Key::Digit(3), true), (Key::Digit(0), true), (Key::Digit(2), true), (Key::Digit(9), true)] {
        r.app.tick(t, &quiet());
        t += 5_000;
        if long { hold(&mut r, k) } else { tap(&mut r, k) }
        assert_eq!(r.app.screen(), Screen::Home, "{k:?} {long}");
        assert_eq!(toast(&mut r), said("Channel-only", "hold # to leave"), "{k:?} {long}");
        assert_eq!(r.app.slot(0).f, was.f);
    }
    r.app.tick(t, &quiet());
    tap(&mut r, Key::Up);
    assert_ne!(r.app.slot(0).chan, was.chan, "the next channel");
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Zones, "the zone list");
    go_home(&mut r);
    // left without a PIN, then with one
    hold(&mut r, Key::Hash);
    assert!(!settings(&mut r).chan_only && !r.app.locked());
    set_pin(&mut r, 1, "2580");
    on(&mut r);
    start(&mut r);
    typed(&mut r, "2580");
    tap(&mut r, Key::Menu);
    assert!(settings(&mut r).chan_only, "kept over a start");
    hold(&mut r, Key::Hash);
    assert!(settings(&mut r).chan_only && matches!(r.app.screen(), Screen::Pin(_)));
    typed(&mut r, "2580");
    tap(&mut r, Key::Menu);
    assert!(!settings(&mut r).chan_only);
    assert_eq!(toast(&mut r), said("Channel-only mode", "off"));
}

/// The reset's two questions, then # held.
fn ask_reset(r: &mut Rt880) {
    go_home(r);
    tap(r, Key::Menu);
    typed(r, "0972");
    assert_eq!(r.app.screen(), Screen::Confirm);
}

/// BOOT-14: the reset asks, then wants # held for 3 s; everything of the user's goes and nothing else, and the next start is a
/// new radio's. The chip in these tests stops one that writes outside the store.
#[test]
fn the_reset() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    let fresh = r.spi.sector(META).clone();
    let outside = r.spi.outside();
    set_pin(&mut r, 1, "2580");
    console_sets(&mut r, |s| s.set_callsign(b"Q0TEST"));
    r.app.store_mut().delete(0).unwrap();
    r.app.save_now();
    // something in every sector of the positions and lists, the messages, the satellites, the logs, what APRS keeps and what the
    // decoders heard
    let rest = (0x0D_2000..0x0D_5000).chain(0x0E_A000..0x0F_4000).chain(0x0F_C000..0x10_0000).step_by(SECTOR as usize);
    rest.clone().for_each(|a| r.spi.sector(a)[4000] = 0x42);
    // and in the waypoints'
    r.spi.sector(WPS)[..8].copy_from_slice(b"RT880WP\x01");
    r.spi.sector(WPS)[64..200].fill(0x42);
    let used = r.spi.sector(META).clone();
    // not by MENU alone, nor by a short hold, nor when # is let go in time, nor after EXIT
    ask_reset(&mut r);
    hold(&mut r, Key::Hash);
    r.app.tick(20_000, &quiet());
    assert!(cmds(&mut r).is_empty() && r.app.locked(), "not armed: # is the lock");
    hold(&mut r, Key::Hash);
    ask_reset(&mut r);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Down(Key::Hash));
    r.app.tick(22_900, &quiet());
    r.app.key(Ev::Long(Key::Hash));
    r.app.key(Ev::Up(Key::Hash));
    r.app.tick(30_000, &quiet());
    r.app.key(Ev::Down(Key::Hash));
    tap(&mut r, Key::Exit);
    r.app.tick(40_000, &quiet());
    assert!(cmds(&mut r).is_empty() && !r.app.locked());
    assert_eq!(*r.spi.sector(META), used);
    r.app.key(Ev::Up(Key::Hash));
    // and then so
    ask_reset(&mut r);
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Down(Key::Hash));
    r.app.key(Ev::Long(Key::Hash));
    r.app.tick(42_900, &quiet());
    assert!(cmds(&mut r).is_empty());
    r.app.tick(43_000, &quiet());
    assert_eq!(cmds(&mut r), [Cmd::Restart]);
    assert!(r.spi.sector(0x0F_C000).iter().all(|&b| b == 0xFF), "APRS's contacts and stations");
    let left = r.spi.sector(WPS).clone();
    assert!(left[..8] == *b"RT880WP\x01" && left[8..].iter().all(|&b| b == 0xFF), "the waypoints");
    // nothing of it is written back before the restart
    r.app.set_value(Item::Bright, 3);
    r.app.save_now();
    r.app.unmount();
    for a in rest {
        assert!(r.spi.sector(a).iter().all(|&b| b == 0xFF), "{a:#x} is left");
    }
    let mut app = App::new();
    assert_eq!(r.spi.mount(&mut app), Mounted::Made);
    assert_eq!(*r.spi.sector(META), fresh);
    assert_eq!(app.store().count(), Rt880::new().app.store().count());
    app.power_on();
    assert_eq!(app.screen(), Screen::Home, "no PIN");
    assert_eq!(r.spi.outside(), outside, "nothing outside the store");
}

/// Somebody else's data in the waypoints' place outlives the reset.
#[test]
fn the_reset_leaves_what_is_not_ours() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    r.spi.sector(WPS)[..9].copy_from_slice(b"SOMETHING");
    let was = r.spi.sector(WPS).clone();
    r.app.store_mut().wipe().unwrap();
    assert_eq!(*r.spi.sector(WPS), was);
}

/// Power lost anywhere in the reset: the radio starts as it was (perhaps without its logs), or new; never half.
#[test]
fn a_reset_cut_short() {
    let mut whole = 0;
    for n in 0.. {
        let mut r = Rt880::new();
        r.app.tick(10_000, &quiet());
        console_sets(&mut r, |s| s.set_callsign(b"Q0TEST"));
        r.app.save_now();
        r.spi.cut_after(Some(n));
        let done = r.app.store_mut().wipe().is_ok();
        r.spi.cut_after(None);
        r.restart();
        let call = settings(&mut r).callsign.as_bytes().to_vec();
        assert!(call == b"Q0TEST" && !done || call.is_empty(), "after {n}");
        assert_eq!(r.app.store().count(), Rt880::new().app.store().count());
        r.app.set_value(Item::Bright, 3);
        r.app.save_now();
        r.restart();
        assert_eq!(r.app.value(Item::Bright), 3, "after {n}: it stores again");
        if done {
            whole += 1;
            if whole == 2 {
                break;
            }
        }
    }
}

/// PIN-6: a forgotten PIN: MENU held on the question at power on is the reset, which asks as it always does; PTT still waits.
#[test]
fn a_forgotten_pin() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    set_pin(&mut r, 1, "2580");
    start(&mut r);
    hold(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Confirm);
    cmds(&mut r);
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Up(Key::Ptt));
    assert!(!cmds(&mut r).iter().any(|c| matches!(c, Cmd::Tx(_))));
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Pin(0), "not past it");
    hold(&mut r, Key::Menu);
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Pin(0));
    hold(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    r.app.key(Ev::Down(Key::Hash));
    r.app.key(Ev::Long(Key::Hash));
    r.app.tick(13_000, &quiet());
    assert!(cmds(&mut r).contains(&Cmd::Restart));
}

/// The time goes on to `to` ms, a quarter of a second at a time.
fn until(r: &mut Rt880, live: &Live, to: u32) {
    while r.app.now() < to {
        let t = (r.app.now() + 250).min(to);
        r.app.tick(t, live);
    }
}

/// PWR-24: Low Power Mode by hand: what it stops, what it leaves, and the ways out; no stored setting but its own changes.
#[test]
fn low_power_mode() {
    let mut r = Rt880::new();
    let live = quiet();
    r.app.tick(10_000, &live);
    r.app.set_value(Item::Watch, 2);
    r.app.set_value(Item::BattSave, 1);
    r.app.set_value(Item::AprsMode, 1);
    console_sets(&mut r, |s| (s.brightness, s.keypad_light) = (10, 3));
    r.app.tick(11_000, &live);
    assert_eq!((r.app.low_power(), r.app.watch(), r.app.save_level(), r.app.aprs_on(), r.app.backlight_duty()), (false, 2, 1, true, 1000));
    assert_eq!(r.app.lamps(false, false), 4, "the key light always");
    let before = settings(&mut r);
    // 0 7 7 2: nothing yet while the editor is open, in at MENU
    tap(&mut r, Key::Menu);
    typed(&mut r, "0772");
    assert_eq!(r.app.screen(), Screen::Edit(Item::Lpm));
    tap(&mut r, Key::Up);
    let t = r.app.now();
    until(&mut r, &live, t + 500);
    assert_eq!((r.app.value(Item::Lpm), r.app.low_power()), (0, false));
    tap(&mut r, Key::Menu);
    until(&mut r, &live, t + 1000);
    assert!(r.app.low_power());
    assert_eq!((r.app.screen(), toast(&mut r)), (Screen::Home, said("Low Power Mode", "hold SIDE1+2: off")));
    assert_eq!((r.app.watch(), r.app.watch_mask(), r.app.zones_on(), r.app.save_level(), r.app.aprs_on()), (0, 0, false, 3, false));
    assert_eq!((r.app.backlight_duty(), r.app.lamps(false, false)), (250, 0), "a quarter of the light at most, the keys dark");
    // the active slot alone, whichever it is (up to v0.90 slot A was watched as well with B or C active)
    let from = r.app.active();
    let mut seen = [false; 3];
    for k in 0..6 {
        assert_eq!((r.app.watch_mask(), r.app.zones_on()), (0, false), "slot {}", r.app.active());
        seen[r.app.active()] = true;
        if seen == [true; 3] && r.app.active() == from {
            break;
        }
        tap(&mut r, Key::Slot);
        until(&mut r, &live, t + 1100 + 100 * k);
    }
    assert_eq!((seen, r.app.active()), ([true; 3], from));
    // its own setting apart, the record is as it was
    let mut now = settings(&mut r);
    now.lpm = before.lpm;
    assert_eq!(now, before);
    assert_eq!((r.app.value(Item::Watch), r.app.value(Item::BattSave)), (2, 1));
    // refused: a scan, the scope, the counter, the watch's key
    for k in [Key::Star, Key::Digit(4)] {
        hold(&mut r, k);
    }
    assert!(!r.app.scanning());
    let t = r.app.now();
    for keys in ["8", "031", "032", "037"] {
        go_home(&mut r);
        tap(&mut r, Key::Menu);
        typed(&mut r, keys);
        assert!(!matches!(r.app.screen(), Screen::Scan | Screen::Scope | Screen::Counter | Screen::ToneSearch), "{keys}");
    }
    assert_eq!(r.app.value(Item::Watch), 2);
    go_home(&mut r);
    until(&mut r, &live, t + 6000);
    // SIDE1 and SIDE2 held for a second: out, and Off; neither key does its own
    let monitor = r.app.monitor();
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Side2));
    let t = r.app.now();
    until(&mut r, &live, t + 900);
    assert!(r.app.low_power(), "let go early: still on");
    r.app.key(Ev::Long(Key::Side1));
    r.app.key(Ev::Long(Key::Side2));
    until(&mut r, &live, t + 1500);
    assert_eq!((r.app.low_power(), r.app.value(Item::Lpm)), (false, 0));
    r.app.key(Ev::Up(Key::Side1));
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!((toast(&mut r), r.app.monitor(), r.app.screen()), (said("Low Power Mode", "off"), monitor, Screen::Home));
    assert_eq!((r.app.watch(), r.app.save_level(), r.app.aprs_on(), r.app.backlight_duty()), (2, 1, true, 1000), "all as it was");
    // the two keys don't put it on
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Side2));
    let t = r.app.now();
    until(&mut r, &live, t + 3000);
    assert!(!r.app.low_power());
}

/// PWR-24.7: home in the mode is its own, amber round the active slot alone: receiving, the last reception, the box while the
/// two keys are held; with nothing changing nothing is drawn. Every other screen, and home after the mode, has its bars again.
#[test]
fn low_power_home() {
    use ferrite_ui_c::gfx::rgb565;
    let (amber, green) = (rgb565(0xFF, 0xB0, 0), rgb565(0x4C, 0xFF, 0x8F));
    let mut r = Rt880::new();
    let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
    let mut live = quiet();
    r.app.tick(10_000, &live);
    r.app.set_value(Item::Region, 1);
    r.app.set_freq(1, 44_600_000); // (its first channel there is receive only)
    let count = |fb: &ferrite_ui_c::fb::FrameBuffer, (x, y, w, h): (usize, usize, usize, usize), c: u16| (y..y + h).flat_map(|y| (x..x + w).map(move |x| y * 240 + x)).filter(|&k| fb.px[k] == c).count();
    let band = |fb: &ferrite_ui_c::fb::FrameBuffer| [(0, 0, 240, 3), (0, 317, 240, 3), (0, 100, 4, 100), (236, 100, 4, 100)].iter().all(|&b| count(fb, b, amber) == b.2 * b.3);
    let step = |r: &mut Rt880, fb: &mut ferrite_ui_c::fb::FrameBuffer, live: &Live, ms: u32| {
        for _ in 0..ms / 50 {
            let t = r.app.now() + 50;
            r.app.tick(t, live);
            r.app.render(fb);
        }
    };
    step(&mut r, &mut fb, &live, 500);
    let was = fb.px.clone();
    console_sets(&mut r, |s| s.lpm = 1);
    step(&mut r, &mut fb, &live, 5_000);
    assert!(r.app.low_power() && band(&fb));
    let (meter, note, head) = ((14, 228, 212, 32), (14, 270, 212, 20), (180, 36, 46, 26));
    let black = |fb: &_, b: (usize, usize, usize, usize)| count(fb, b, 0) == b.2 * b.3;
    assert!(count(&fb, meter, green) == 0 && black(&fb, note) && count(&fb, head, green) == 0, "quiet, and nothing heard yet");
    // a call: RX in its block, half the meter; S9 and S5 fill different numbers of blocks
    (live.rx[0], live.rssi[0]) = (true, -93);
    step(&mut r, &mut fb, &live, 1_000);
    let strong = count(&fb, meter, green);
    assert!(strong > 23 * 32 && count(&fb, head, green) > 100, "{strong}");
    live.rssi[0] = -120;
    step(&mut r, &mut fb, &live, 1_000);
    let weak = count(&fb, meter, green);
    assert!(weak < strong && weak % (23 * 32) == 0, "{weak} {strong}");
    assert!(black(&fb, note));
    // over: how long ago under the meter; the other slot has none of it
    live.rx[0] = false;
    step(&mut r, &mut fb, &live, 4_000);
    assert!(count(&fb, meter, green) == 0 && !black(&fb, note));
    let four = fb.px.clone();
    step(&mut r, &mut fb, &live, 1_000);
    assert_ne!(four, fb.px, "5 s");
    tap(&mut r, Key::Exit);
    step(&mut r, &mut fb, &live, 200);
    assert!(r.app.active() == 1 && black(&fb, note));
    // over a menu and back: the bars as always there, and its own again
    tap(&mut r, Key::Menu);
    step(&mut r, &mut fb, &live, 100);
    assert!(!band(&fb));
    tap(&mut r, Key::Exit);
    step(&mut r, &mut fb, &live, 5_000);
    assert!(band(&fb) && r.app.active() == 1);
    let before = fb.px.clone();
    // the box over the frequency, fuller by the time; let go, what was there again
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Down(Key::Side2));
    let bar = (20, 146, 200, 10);
    step(&mut r, &mut fb, &live, 300);
    let some = count(&fb, bar, amber);
    step(&mut r, &mut fb, &live, 400);
    let more = count(&fb, bar, amber);
    assert!(some > 100 && more > some && more < 2000, "{some} {more}");
    r.app.key(Ev::Up(Key::Side1));
    r.app.key(Ev::Up(Key::Side2));
    step(&mut r, &mut fb, &live, 5_000);
    assert!(before == fb.px, "as before the box");
    // PTT has the screen it always has, and what is sent still when it is let go doesn't draw home
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    live.tx_state = 1;
    step(&mut r, &mut fb, &live, 500);
    assert!(!band(&fb));
    let tx = fb.px.clone();
    r.app.key(Ev::Up(Key::Ptt));
    r.app.render(&mut fb);
    assert!(r.app.screen() == Screen::Home && tx == fb.px, "home drawn on the air");
    live.tx_state = 0;
    step(&mut r, &mut fb, &live, 500);
    assert!(band(&fb));
    // out of the mode: home as it was
    console_sets(&mut r, |s| s.lpm = 0);
    live = quiet();
    while r.app.active() != 0 {
        step(&mut r, &mut fb, &live, 2_000);
        tap(&mut r, Key::Exit);
    }
    step(&mut r, &mut fb, &live, 40_000);
    assert!(was == fb.px, "home as before the mode");
}

/// PWR-24.3: Auto: in below its level, not from a gauge that is still settling; out at 80 %, or by the keys until the battery
/// has been 10 above the level; a broadcast slot gives way to A.
#[test]
fn low_power_auto() {
    let mut r = Rt880::new();
    let mut live = quiet();
    live.battery_pct = 19;
    live.battery_settling = true;
    r.app.tick(10_000, &live);
    console_sets(&mut r, |s| (s.lpm, s.lpm_below) = (2, 20));
    until(&mut r, &live, 12_000);
    assert!(!r.app.low_power(), "the gauge settles first");
    live.battery_settling = false;
    until(&mut r, &live, 13_000);
    assert!(r.app.low_power());
    for (pct, on) in [(20, true), (60, true), (79, true), (80, false), (25, false), (20, false), (19, true)] {
        live.battery_pct = pct;
        let t = r.app.now();
        until(&mut r, &live, t + 500);
        assert_eq!(r.app.low_power(), on, "at {pct} %");
    }
    // out by the keys: Auto stays set, and waits
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Side1));
    let t = r.app.now();
    until(&mut r, &live, t + 1500);
    r.app.key(Ev::Up(Key::Side1));
    r.app.key(Ev::Up(Key::Side2));
    assert_eq!((r.app.low_power(), r.app.value(Item::Lpm)), (false, 2));
    for (pct, on) in [(15, false), (29, false), (19, false), (30, false), (19, true)] {
        live.battery_pct = pct;
        let t = r.app.now();
        until(&mut r, &live, t + 500);
        assert_eq!(r.app.low_power(), on, "held: at {pct} %");
    }
    // never while transmitting
    live.battery_pct = 80;
    live.tx_state = 1;
    let t = r.app.now();
    until(&mut r, &live, t + 1000);
    assert!(r.app.low_power());
    live.tx_state = 0;
    until(&mut r, &live, t + 2000);
    assert!(!r.app.low_power());
    // On to Auto at 32 %: out, it doesn't wait for 80
    live.battery_pct = 32;
    console_sets(&mut r, |s| s.lpm = 1);
    until(&mut r, &live, t + 3000);
    assert!(r.app.low_power());
    console_sets(&mut r, |s| s.lpm = 2);
    until(&mut r, &live, t + 4000);
    assert!(!r.app.low_power());
}

/// PWR-17: auto power off: a warning 10 s before; a key, a slot receiving, a transmission or somebody listening on the cable
/// starts the time again.
#[test]
fn auto_power_off() {
    let mut r = Rt880::new();
    let live = quiet();
    r.app.tick(1_000, &live);
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Up(Key::Side2));
    until(&mut r, &live, 3 * 3_600_000);
    assert!(!cmds(&mut r).contains(&Cmd::Off), "off to begin with");
    console_sets(&mut r, |s| s.auto_off = 1); // 30 min
    let t0 = r.app.now();
    tap(&mut r, Key::Up);
    until(&mut r, &live, t0 + 29 * 60_000 + 45_000);
    assert_eq!((toast(&mut r), r.app.dark()), (None, true));
    until(&mut r, &live, t0 + 29 * 60_000 + 52_000);
    assert_eq!((toast(&mut r), r.app.dark()), (said("Off in 10 s", "press a key"), false), "seen");
    tap(&mut r, Key::Up);
    until(&mut r, &live, t0 + 45 * 60_000);
    for what in 0..3 {
        let mut l = live;
        match what {
            0 => l.rx[1] = true,
            1 => l.tx_state = 1,
            _ => l.listening = true,
        }
        let t = r.app.now();
        until(&mut r, &l, t + 1000);
        assert!(!cmds(&mut r).contains(&Cmd::Off));
        until(&mut r, &live, t + 1000 + 29 * 60_000);
        assert!(!cmds(&mut r).contains(&Cmd::Off), "{what}: started again");
    }
    let t = r.app.now();
    until(&mut r, &live, t + 65_000);
    assert_eq!(cmds(&mut r).iter().filter(|c| **c == Cmd::Off).count(), 1);
}

/// The alert: lit up, its tone each second, MENU stops that, EXIT goes back to where it was; the popup alone under the PIN of
/// the start or while transmitting, and no tone with alert tones off.
#[test]
fn an_alert() {
    use rt880_app::alert::Alert;
    let a = {
        let mut a = Alert { kind: Default::default(), head: Default::default(), rows: Default::default() };
        a.kind.set(b"WEATHER ALERT");
        a.head.set(b"Severe Thunderstorm Warning");
        a.rows[1].set(b"14:30 (45 min)");
        a
    };
    let mut r = Rt880::new();
    let live = quiet();
    r.app.tick(10_000, &live);
    tap(&mut r, Key::Menu);
    typed(&mut r, "07");
    let was = r.app.screen();
    until(&mut r, &live, 60_000 * 10);
    let was = if r.app.screen() == was { was } else { r.app.screen() }; // (the menu's time-out)
    assert!(r.app.dark());
    cmds(&mut r);
    r.app.alert(a);
    assert_eq!((r.app.screen(), r.app.dark(), cmds(&mut r)), (Screen::Alert, false, vec![Cmd::Sound(ALERT)]));
    let t = r.app.now();
    until(&mut r, &live, t + 3100);
    assert_eq!(cmds(&mut r), [Cmd::Sound(ALERT); 3]);
    assert!(drawn(&mut r).contains("Tone sounding"));
    let d = drawn(&mut r);
    assert!(d.contains("WEATHER ALERT") && d.contains("Severe Thunderstorm") && d.contains("14:30 (45 min)") && !d.contains("Issued"), "{d}");
    tap(&mut r, Key::Menu);
    cmds(&mut r);
    until(&mut r, &live, t + 6000);
    assert_eq!(cmds(&mut r), []);
    assert!(drawn(&mut r).contains("Silenced"));
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), was);
    // alert tones off: seen, not heard
    console_sets(&mut r, |s| s.alert_tones = false);
    cmds(&mut r);
    r.app.alert(a);
    let t = r.app.now();
    until(&mut r, &live, t + 2500);
    assert_eq!((r.app.screen(), cmds(&mut r)), (Screen::Alert, vec![]));
    tap(&mut r, Key::Exit);
    // on the air: the popup, and nothing over the transmission
    console_sets(&mut r, |s| s.alert_tones = true);
    let mut keyed = live;
    keyed.tx_state = 1;
    let t = r.app.now();
    until(&mut r, &keyed, t + 500);
    let at = r.app.screen();
    cmds(&mut r);
    r.app.alert(a);
    assert_eq!((r.app.screen(), cmds(&mut r)), (at, vec![]));
}

/// The events the radio sends unasked over `ms`, as Console's session has them, each frame's number one after the last's.
fn events(r: &mut Rt880, c: &mut Console, live: &Live, ms: u32) -> Vec<Vec<u8>> {
    let (mut out, end) = (std::mem::take(&mut c.ev), r.app.now() + ms);
    while r.app.now() < end {
        let t = r.app.now() + 100;
        r.app.tick(t, live);
        let back = r.feed(&[]);
        for a in c.s.feed(&back) {
            assert!(a.event && a.ty == msg::EVENT, "{a:?}");
            out.push(a);
        }
    }
    for w in out.windows(2) {
        assert_eq!(w[1].seq, w[0].seq.wrapping_add(1));
    }
    out.into_iter().map(|a| a.rest).collect()
}

fn frame(src: &str, info: &str) -> Vec<u8> {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let mut o = [0u8; ferrite_app_c::aprs_live::FRAME_MAX];
    let n = Frame::new(a(src), a("APRS"), &[], info.as_bytes()).unwrap().write(&mut o).unwrap();
    o[..n].to_vec()
}

/// LINK-46: SUBSCRIBE: what the radio gives, renewed or ended; each kind once, as Console reads it; none in an answer's way.
#[test]
fn events_as_they_happen() {
    use ferrite_console_core::aprs::{parse_event, subscribe_payload, Event};
    use ferrite_console_core::state;
    use ferrite_core_c::link::event as ev;
    let mut r = Rt880::new();
    let live = quiet();
    r.app.tick(10_000, &live);
    r.app.set_value(Item::Region, 3); // (nothing is sent without one)
    console_sets(&mut r, |s| s.set_callsign(b"Q0TEST"));
    r.app.set_value(Item::AprsMode, 1);
    until(&mut r, &live, 12_000);
    r.app.packet(&frame("Q1OLD", ">before"));
    let mut c = Console::open(&mut r);
    // nothing unasked for
    assert_eq!(events(&mut r, &mut c, &live, 3_000), Vec::<Vec<u8>>::new());
    // the mask given: heard, messages, the log, the state; not Live View, the lists, ACARS or frames
    let a = c.one(&mut r, msg::SUBSCRIBE, &[0xFF, 0, 0]);
    assert_eq!((a.status, &a.rest[..]), (0, &[ev::SUB_HEARD | ev::SUB_MSGS | ev::SUB_LOG | ev::SUB_STATE, 0][..]));
    assert_eq!(c.one(&mut r, msg::SUBSCRIBE, &[]).status, Status::BadArg as u8);

    // the state: whole at first, then the parts that change
    let e = events(&mut r, &mut c, &live, 1_000);
    assert_eq!((e.len(), e[0][0], e[0][1]), (1, ev::STATE, 0x0F));
    let mut kept = state::merge(None, &e[0][1..]).expect("whole");
    assert_eq!(kept, c.one(&mut r, msg::STATE, &[]).rest);
    r.app.set_freq(1, 43_350_000);
    let e = events(&mut r, &mut c, &live, 1_000);
    assert_eq!((e.len(), e[0][1]), (1, 4), "slot B's part alone");
    kept = state::merge(Some(&kept), &e[0][1..]).unwrap();
    assert_eq!((state::parse(&kept).unwrap().slots[1].hz, kept.clone()), (433_500_000, c.one(&mut r, msg::STATE, &[]).rest));

    // from here without the state: a station, a message to us, one logged event, each once and in Console's words
    let sub = subscribe_payload(ev::SUB_HEARD | ev::SUB_MSGS | ev::SUB_LOG, 0, false, false);
    assert_eq!(c.one(&mut r, msg::SUBSCRIBE, &sub).status, 0);
    assert_eq!(events(&mut r, &mut c, &live, 2_000), Vec::<Vec<u8>>::new(), "what was there before isn't news");
    r.app.packet(&frame("Q1NEW-7", ">on the air"));
    let e = events(&mut r, &mut c, &live, 1_000);
    assert!(matches!(&e.iter().map(|e| parse_event(e).unwrap()).collect::<Vec<_>>()[..], [Event::Heard { count: 2, station }] if station.call == "Q1NEW-7" && station.comment == "on the air"), "{e:?}");
    r.app.packet(&frame("Q1NEW-7", ":Q0TEST   :hello{1"));
    r.app.packet(&frame("Q1NEW-7", ":Q0TEST   :again{2"));
    let e: Vec<Event> = events(&mut r, &mut c, &live, 3_000).iter().map(|e| parse_event(e).unwrap()).collect();
    assert!(matches!(&e[..], [Event::Heard { count: 2, .. }, Event::Message { count: 2, message: a }, Event::Message { count: 2, message: b }]
        if a.text == "hello" && b.text == "again" && a.inbound && a.peer == "Q1NEW-7"), "the oldest first: {e:?}");
    // read on the radio (or by Console): its state
    let p = ferrite_console_core::aprs::msg_read_payload("Q1NEW-7");
    assert_eq!(c.one(&mut r, msg::MSG_READ, &p).status, 0);
    let e: Vec<Event> = events(&mut r, &mut c, &live, 3_000).iter().map(|e| parse_event(e).unwrap()).collect();
    assert_eq!(e.iter().filter(|e| matches!(e, Event::MessageState { .. })).count(), 2, "{e:?}");
    // one of ours: new, then stopped
    let p = ferrite_console_core::aprs::msg_send_payload("Q1NEW-7", "back").unwrap();
    assert_eq!(c.one(&mut r, msg::MSG_SEND, &p).status, 0);
    let e: Vec<Event> = events(&mut r, &mut c, &live, 1_000).iter().map(|e| parse_event(e).unwrap()).collect();
    assert!(matches!(&e[..], [Event::Message { count: 3, message: a }] if a.text == "back" && !a.inbound), "{e:?}");
    // one deleted says nothing, and what was below it isn't new
    let p = ferrite_console_core::aprs::msg_delete_payload(false, "Q1NEW-7", "back");
    assert_eq!(c.one(&mut r, msg::MSG_DELETE, &p).status, 0);
    assert_eq!(events(&mut r, &mut c, &live, 2_000), Vec::<Vec<u8>>::new());
    // DTMF heard: the log's record
    let mut d = rt880_app::events::Digits::new();
    [7, 9, 7].iter().for_each(|&k| d.digit(1, k, 43_350_000, r.app.now()));
    r.app.log_event(d.ended(r.app.now() + 60_000).unwrap());
    let e: Vec<Event> = events(&mut r, &mut c, &live, 10_000).iter().map(|e| parse_event(e).unwrap()).collect();
    assert!(matches!(&e[..], [Event::Log { record }] if record.source == "DTMF" && record.text == "797"), "{e:?}");

    // renewed they go on; with nothing asked for ten seconds they end, as with a new HELLO
    let renew = subscribe_payload(ev::SUB_HEARD | ev::SUB_MSGS | ev::SUB_LOG, 0, true, false);
    for k in 0..4u32 {
        assert_eq!(c.one(&mut r, msg::SUBSCRIBE, &renew).status, 0);
        assert_eq!(events(&mut r, &mut c, &live, 5_000).len(), 0);
        r.app.packet(&frame("Q1NEW-7", &format!(">{k}")));
        assert_eq!(events(&mut r, &mut c, &live, 1_000).len(), 1);
    }
    events(&mut r, &mut c, &live, 11_000);
    r.app.packet(&frame("Q1NEW-7", ">late"));
    assert_eq!(events(&mut r, &mut c, &live, 1_000).len(), 0);
    assert_eq!(c.one(&mut r, msg::SUBSCRIBE, &sub).status, 0);
    assert_eq!(c.one(&mut r, msg::HELLO, &[1]).status, 0);
    r.app.packet(&frame("Q1NEW-7", ">later"));
    assert_eq!(events(&mut r, &mut c, &live, 1_000).len(), 0);
}

/// A page's event (LINK-42's record): a long one's two, its start first, each with the number LOG_READ gives it; they play the
/// message sound, one for the two that came together.
#[test]
fn a_long_pages_events() {
    use ferrite_console_core::aprs::{parse_event, subscribe_payload, Event};
    use ferrite_core_c::link::event as ev;
    use rt880_app::decoders::Kind;
    let mut r = Rt880::new();
    let live = quiet();
    r.app.tick(10_000, &live);
    r.app.set_value(Item::Pocsag, 1);
    until(&mut r, &live, 12_000);
    let page = |r: &mut Rt880, cap: u32, text: &str| {
        let mut b = cap.to_le_bytes().to_vec();
        b.extend([3, rt880_app::store::BAUDS.iter().position(|&x| x == 1200).unwrap() as u8]);
        b.extend(text.as_bytes());
        r.app.decoded(Kind::Pages, &b);
    };
    page(&mut r, 100, "BEFORE");
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::SUBSCRIBE, &subscribe_payload(ev::SUB_LOG, 0, false, false)).status, 0);
    cmds(&mut r);
    let long: String = (0..240u8).map(|k| (b'A' + k % 26) as char).collect();
    page(&mut r, 1_234_567, &long);
    page(&mut r, 200, "AFTER");
    let e: Vec<_> = events(&mut r, &mut c, &live, 4_000).iter().map(|e| if let Event::Log { record } = parse_event(e).unwrap() { record } else { panic!("{e:?}") }).collect();
    assert_eq!(cmds(&mut r).iter().filter(|c| **c == Cmd::Sound(MESSAGE)).count(), 1);
    let is: Vec<_> = e.iter().map(|e| (e.id, e.long, e.part)).collect();
    assert_eq!(is, [(1_234_567, true, 0), (1_234_567, false, 1), (200, false, 0)]);
    let mut held = vec![];
    for before in [u32::MAX, e[1].seq] {
        let a = c.one(&mut r, msg::LOG_READ, &ferrite_console_core::log::read_payload(before, 2 - held.len() as u8 / 2));
        held.extend(ferrite_console_core::log::parse_page(&a.rest).unwrap().records);
    }
    held.reverse();
    assert_eq!(held.iter().map(|e| (e.seq, &e.text)).collect::<Vec<_>>(), e.iter().map(|e| (e.seq, &e.text)).collect::<Vec<_>>());
    assert_eq!(format!("{}{}", e[0].text, e[1].text), long);
    assert!(e[2].text == "AFTER" && e[0].source == "Pager" && e[0].unread, "{e:?}");
    assert_eq!(events(&mut r, &mut c, &live, 3_000).len(), 0, "each once");
}

/// LINK-46: the events keep to the cable's rate, whatever changes.
#[test]
fn events_leave_room_for_the_answers() {
    use ferrite_core_c::link::event as ev;
    let mut r = Rt880::new();
    let live = quiet();
    r.app.tick(10_000, &live);
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::SUBSCRIBE, &[ev::SUB_STATE, 1, 0]).status, 0);
    let mut n = 0;
    for k in 0..100u32 {
        r.app.set_freq(k as usize % 3, 43_300_000 + k * 1250);
        let t = r.app.now() + 100;
        r.app.tick(t, &live);
        n += r.feed(&[]).len();
        if k % 40 == 0 {
            c.one(&mut r, msg::SUBSCRIBE, &[ev::SUB_STATE, 1, ev::RENEW]);
        }
    }
    assert!((3_000..=(ev::RATE_CABLE * 10 + ev::BURST) as usize).contains(&n), "{n} bytes in ten seconds");
}

/// A `SLOT` as Ferrite's session reads it: the mask's fields in order.
fn slot_payload(s: u8, mask: u8, f: Option<u32>, bytes: &[&[u8]]) -> Vec<u8> {
    let mut p = vec![s, mask];
    if let Some(f) = f {
        p.extend(f.to_le_bytes());
    }
    bytes.iter().for_each(|b| p.extend_from_slice(b));
    p
}

/// LINK-33: a slot set from Console as the keypad would: the library's Tune, one field alone, into the channel it is on; and
/// what is refused changes nothing.
#[test]
fn a_slot_set_from_console() {
    use ferrite_core_c::link::slot as m;
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    let mut c = Console::open(&mut r);
    // the library's Tune: a repeater, and nothing of the last frequency's left
    let p = ferrite_console_core::library::slot_tune(0, 145_700_000, "FM", "118.8", "", -600_000).unwrap();
    let a = c.one(&mut r, msg::SLOT, &p);
    assert_eq!(a.status, 0, "{:?}", String::from_utf8_lossy(&a.rest));
    let s = r.app.slot(0);
    assert_eq!((s.f, s.mode, s.tone, s.rx_tone, s.offset, s.split, s.chan), (14_570_000, 0, 1188, 0, -60_000, false, None));
    assert_eq!(s.tx_f(), 14_510_000);
    assert!(cmds(&mut r).contains(&Cmd::Tune { slot: 0, f: 14_570_000, mode: 0 }));
    let p = ferrite_console_core::library::slot_tune(0, 118_100_000, "AM", "", "", 0).unwrap();
    assert_eq!(c.one(&mut r, msg::SLOT, &p).status, 0);
    let s = r.app.slot(0);
    assert_eq!((s.f, s.mode, s.tone, s.offset), (11_810_000, 7, 0, 0));
    // one field alone, and the slot made active after
    let p = ferrite_console_core::library::slot_tune(1, 433_500_000, "NFM", "", "", 0).unwrap();
    assert_eq!(c.one(&mut r, msg::SLOT, &p).status, 0);
    let a = c.one(&mut r, msg::SLOT, &slot_payload(1, m::POWER | m::ACTIVE, None, &[&[1]]));
    assert_eq!((a.status, a.rest[1], r.app.slot(1).power, r.app.active()), (0, 1, 1, 1));
    // refused, with why, and nothing changed
    let was = (r.app.slot(0), r.app.slot(1), r.app.slot(2), r.app.active());
    for (p, why) in [
        (slot_payload(1, m::FREQ, Some(140_000_000), &[]), "frequency: the RT-880 tunes 0.153-1300 MHz"),
        (slot_payload(1, m::FREQ | m::MODE, Some(43_300_000), &[&[6]]), "mode: not on this frequency"),
        (slot_payload(1, m::MODE, None, &[&[3]]), "mode: not on this frequency"),
        (slot_payload(1, m::POWER, None, &[&[3]]), "power: 0 to 2"),
        (slot_payload(1, m::RX_TONE, None, &[&5u16.to_le_bytes()]), "tone: CTCSS 60.0-260.0 Hz or DCS D000-D777"),
        (slot_payload(1, m::OFFSET, None, &[&12_000_000i32.to_le_bytes(), &[0]]), "offset: under 100 MHz"),
        (slot_payload(1, m::OFFSET, None, &[&140_000_000i32.to_le_bytes(), &[1]]), "offset: under 100 MHz"),
    ] {
        let a = c.one(&mut r, msg::SLOT, &p);
        assert_eq!((a.status, String::from_utf8_lossy(&a.rest).as_ref()), (Status::Invalid as u8, why), "{p:?}");
    }
    for p in [&[1u8, m::FREQ, 1, 2][..], &[1, m::OFFSET, 0, 0, 0, 0, 2], &[1, 0, 9], &[7, 0]] {
        assert_eq!(c.one(&mut r, msg::SLOT, p).status, Status::BadArg as u8, "{p:?}");
    }
    assert_eq!((r.app.slot(0), r.app.slot(1), r.app.slot(2), r.app.active()), was);

    // on a channel: into the channel, as a change made on the radio
    let n = r.app.store().zone_nums(0).find(|&n| r.app.store().get(n).is_some_and(|c| c.cfg.mode == 0 && c.rx > 14_000_000)).unwrap();
    let old = r.app.store().get(n).unwrap();
    assert_eq!(c.one(&mut r, msg::TUNE, &ferrite_console_core::state::tune_payload(1, "channel", n as i32 + 1).unwrap()).status, 0);
    assert_eq!(r.app.slot(1).chan, Some(n));
    let a = c.one(&mut r, msg::SLOT, &slot_payload(1, m::MODE | m::TX_TONE, None, &[&[1], &885u16.to_le_bytes()]));
    assert_eq!(a.status, 0);
    let kept = r.app.store().get(n).unwrap();
    assert_eq!((kept.cfg.mode, kept.cfg.narrow, kept.cfg.tx_tone, r.app.slot(1).chan, r.app.slot(1).tone), (1, true, 885, Some(n), 885));
    assert_eq!((kept.rx, kept.cfg.rx_tone, kept.cfg.offset, kept.name), (old.rx, old.cfg.rx_tone, old.cfg.offset, old.name));
    let a = c.one(&mut r, msg::SLOT, &slot_payload(1, m::FREQ, Some(43_300_000), &[]));
    assert!(String::from_utf8_lossy(&a.rest).contains("add vfo"));
    // to its VFO: a copy, the channel as it was
    let a = c.one(&mut r, msg::SLOT, &slot_payload(1, m::VFO, None, &[]));
    assert_eq!((a.status, r.app.slot(1).chan, r.app.slot(1).f, r.app.store().get(n).unwrap()), (0, None, old.rx, kept));
    // channel-only mode: the active slot alone
    console_sets(&mut r, |s| s.chan_only = true);
    let mut c = Console::open(&mut r);
    let a = c.one(&mut r, msg::SLOT, &slot_payload(1, m::POWER, None, &[&[0]]));
    assert!(String::from_utf8_lossy(&a.rest).contains("PIN-5"));
    assert_eq!(c.one(&mut r, msg::SLOT, &[2, m::ACTIVE]).status, 0);
    assert_eq!(r.app.active(), 2);
}

/// LINK-68: what Ferrite's slot_tune refuses is refused here, and changes nothing; a scan started on another slot leaves the
/// first where it was, and its screen opens over home alone: not over the PIN.
#[test]
fn a_slot_tuned_only_when_it_may_be() {
    use ferrite_core_c::link::tune as t;
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    let mut c = Console::open(&mut r);
    let slots = |r: &Rt880| ([0, 1, 2].map(|s| r.app.slot(s)), r.app.active(), r.app.scanning());
    let mut refused = |r: &mut Rt880, p: &[u8], why: &str| {
        let was = slots(r);
        let a = c.one(r, msg::TUNE, p);
        assert_eq!((a.status, String::from_utf8_lossy(&a.rest).as_ref()), (Status::Invalid as u8, why), "{p:?}");
        assert_eq!(slots(r), was, "{p:?}");
    };
    // the scanning slot: only its stop
    let was = slots(&r);
    let mut con = Console::open(&mut r);
    assert_eq!(con.one(&mut r, msg::TUNE, &[0, t::SCAN, 1]).status, 0);
    assert_eq!((r.app.scanning(), r.app.active(), r.app.screen()), (true, 0, Screen::Scan));
    for p in [&[0, t::STEP, 1][..], &[0, t::CHANNEL, 0, 0], &[0, t::ZONE, 0, 0], &[0, t::GROUP, 1]] {
        refused(&mut r, p, "the slot is scanning: SIDE2 stops it");
    }
    // a scan on B: A is back where it was
    assert_eq!(con.one(&mut r, msg::TUNE, &[1, t::SCAN, 1]).status, 0);
    assert_eq!((r.app.scanning(), r.app.active(), r.app.slot(0)), (true, 1, was.0[0]));
    assert_eq!(con.one(&mut r, msg::TUNE, &[1, t::SCAN, 0]).status, 0);
    assert_eq!(slots(&r).0, was.0);
    // APRS mode has slot C
    console_sets(&mut r, |s| s.aprs_mode = true);
    assert!(r.app.aprs_on());
    for p in [&[2, t::STEP, 1][..], &[2, t::CHANNEL, 0, 0], &[2, t::SCAN, 1]] {
        refused(&mut r, p, "APRS mode has slot C");
    }
    console_sets(&mut r, |s| s.aprs_mode = false);
    // so has Pager mode
    r.app.set_value(Item::Pocsag, 1);
    for p in [&[2, t::STEP, 1][..], &[2, t::CHANNEL, 0, 0], &[2, t::SCAN, 1]] {
        refused(&mut r, p, "Pager mode has slot C");
    }
    r.app.set_value(Item::Pocsag, 0);
    // channel-only mode: the active slot alone
    console_sets(&mut r, |s| s.chan_only = true);
    let (a, other) = (r.app.active() as u8, (r.app.active() as u8 + 1) % 2);
    for p in [&[other, t::STEP, 1][..], &[other, t::CHANNEL, 0, 0], &[other, t::SCAN, 1]] {
        refused(&mut r, p, "channel-only mode: only the active slot can change (PIN-5)");
    }
    assert_eq!(con.one(&mut r, msg::TUNE, &[a, t::CHANNEL, 0, 0]).status, 0);
    console_sets(&mut r, |s| s.chan_only = false);
    // while the PIN is asked for, the question stays up
    set_pin(&mut r, 1, "2580");
    start(&mut r);
    let mut con = Console::open(&mut r);
    assert_eq!(con.one(&mut r, msg::TUNE, &[a, t::SCAN, 1]).status, 0);
    assert_eq!((r.app.scanning(), r.app.screen()), (true, Screen::Pin(0)));
}

/// LINK-68: the zones stepped through from Live View, those with nothing passed over; a VFO has no bands here.
#[test]
fn zones_stepped_from_console() {
    let mut r = Rt880::new();
    r.app.tick(10_000, &quiet());
    let mut c = Console::open(&mut r);
    let go = |c: &mut Console, r: &mut Rt880, n: i32| c.one(r, msg::TUNE, &ferrite_console_core::state::tune_payload(0, "group", n).unwrap());
    let a = go(&mut c, &mut r, 1);
    assert_eq!((a.status, String::from_utf8_lossy(&a.rest).into_owned()), (Status::Invalid as u8, "no bands to step through on the RT-880".into()));
    // the demo's zones, and an empty one at the end
    let zones = r.app.store().zones();
    let first: Vec<u16> = (0..zones).filter_map(|z| r.app.store().zone_nums(z).next()).collect();
    assert!(first.len() > 2);
    assert_eq!(c.one(&mut r, msg::TUNE, &ferrite_console_core::state::tune_payload(0, "channel", first[0] as i32 + 1).unwrap()).status, 0);
    let at = |r: &Rt880| r.app.slot(0).chan.unwrap();
    for (n, want) in [(1, first[1]), (1, first[2]), (-2, first[0]), (-1, *first.last().unwrap()), (1, first[0])] {
        assert_eq!(go(&mut c, &mut r, n).status, 0);
        assert_eq!(at(&r), want, "{n}");
    }
}

/// LINK-66: the radio's own values: Watch, Battery Save and the message sound, as Console's Radio Settings reads and sets them.
#[test]
fn the_message_sound_from_console() {
    use ferrite_console_core::settings::extras_from_radio;
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let read = |c: &mut Console, r: &mut Rt880| extras_from_radio(&c.one(r, msg::READ, &[what::RADIO, 0, 0, 0, 0, 200]).rest[2..]);
    assert_eq!(read(&mut c, &mut r)["0 7 5 5"], "Packet");
    let mut write = |r: &mut Rt880, rec: &[u8]| {
        let mut p = vec![what::RADIO, 0, 0, 0, 0, rec.len() as u8, 0];
        p.extend(rec);
        c.one(r, msg::WRITE, &p).status
    };
    assert_eq!(write(&mut r, &[1, 2, 0, 4]), 0);
    assert_eq!((r.app.value(Item::Watch), r.app.value(Item::BattSave), r.app.value(Item::MsgSound)), (1, 2, 4));
    assert_eq!(write(&mut r, &[2, 1]), 0, "a short one leaves the sound");
    assert_eq!((r.app.value(Item::Watch), r.app.value(Item::BattSave), r.app.value(Item::MsgSound)), (2, 1, 4));
    assert_eq!(write(&mut r, &[0, 0, 0, 6]), Status::Invalid as u8);
    r.restart();
    assert_eq!((r.app.value(Item::Watch), r.app.value(Item::MsgSound)), (2, 4));
    assert_eq!(read(&mut Console::open(&mut r), &mut r)["0 7 5 5"], "Droid");
}

/// The side keys' ladder: every resistor and the pull-up up to 1 % off either way (they are 1 % parts), and the tried radio's own readings.
#[test]
fn the_side_keys_ladder() {
    use rt880_app::model::side_keys;
    for (adc, k) in [(4087, 0), (2453, 1), (1307, 2), (2988, 4)] {
        assert_eq!(side_keys(adc), k, "measured");
    }
    let (up, side) = (10_000.0f64, [15_000.0, 4_700.0, 27_000.0]);
    for keys in 0u32..8 {
        for off in 0u32..16 {
            let r = |i: usize, v: f64| v * if off >> i & 1 != 0 { 1.01 } else { 0.99 };
            let to_ground: f64 = (0..3).filter(|&i| keys >> i & 1 != 0).map(|i| 1.0 / r(i, side[i])).sum();
            let adc = 4095.0 / (1.0 + r(3, up) * to_ground);
            // (with ALARM the side key alone, or, all three, SIDE2; SIDE1 with ALARM is on the line between the two: never both, never ALARM)
            let want = [0, 1, 2, 3, 4, 1, 2, 2][keys as usize];
            let got = side_keys(adc as u16);
            assert!(got == want || keys == 5 && got == 2, "keys {keys:03b}, {adc:.0}: {got}");
        }
    }
}
