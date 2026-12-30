//! The boot picture (rt880_app::bootpic; Ferrite's BOOT-20): what is shown at the start, a strip in each pass, and what ends it; that
//! nothing of one that isn't whole is ever seen; its menu rows; what the link writes and says of it.
mod rig;
use ferrite_app_c::settings::{Settings, BOOT_PICTURE, BOOT_SCREENS, PICTURE_MS, PICTURE_TIMES};
use ferrite_core_c::link::{build, data, msg, parse, Status};
use ferrite_core_c::{bootpic, layout, part};
use ferrite_ui_c::fb::FrameBuffer;
use ferrite_ui_c::panel::Panel;
use rig::Chip;
use rt880_app::bootpic::{ours, ASK, AT, ROOM};
use rt880_app::link::{Link, Port};
use rt880_app::model::{Item, Opts};
use rt880_app::overlay::GONE;
use rt880_app::{App, Cmd, Ev, Key, Live, Screen};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, MutexGuard};

const SECTOR: u32 = 4096;
/// The start's clock: five seconds after the power came on.
const T0: u32 = 5_000;

/// (the theme and GONE are one for all the threads)
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Every pixel its own: rows and columns can't be taken for each other.
fn px(x: u32, y: u32) -> u16 {
    ((y * 240 + x).wrapping_mul(0x9E37_79B1) >> 16) as u16
}

/// As Console writes one, by Ferrite's own code.
fn picture() -> Vec<u8> {
    let mut body = bootpic::head(240, 320).to_vec();
    (0..320).for_each(|y| (0..240).for_each(|x| body.extend(px(x, y).to_le_bytes())));
    [&part::header(&bootpic::KIND, "", &body)[..], &body].concat()
}

/// A chip with these bytes at the picture's place, which may be written there too.
fn chip(v: &[u8]) -> Chip {
    let c = Chip::new();
    c.0.borrow_mut().b[AT as usize..][..v.len()].copy_from_slice(v);
    c.0.borrow_mut().ours = |a| (0x0D_2000..0x0D_6000).contains(&a) || (0x0D_8000..0x0F_4000).contains(&a) || (0x0F_C000..0x10_0000).contains(&a) || (0x3A_B000..0x3D_1000).contains(&a);
    c
}

/// What reaches the panel: the pixels, how many of them were a picture's (its strips are as wide as the screen, 10 rows, 80 pixels at a time), and
/// the texts.
struct Lcd {
    fb: FrameBuffer,
    strip: bool,
    pushed: usize,
    words: Vec<String>,
}

impl Panel for Lcd {
    fn window(&mut self, a: i32, b: i32, c: i32, d: i32) {
        self.strip = a == 0 && c == 239 && b % 10 == 0 && d == b + 9;
        self.fb.window(a, b, c, d)
    }
    fn push(&mut self, c: u16, n: u32) {
        self.fb.push(c, n)
    }
    fn push_buf(&mut self, px: &[u16]) {
        if self.strip && px.len() == 80 {
            self.pushed += px.len();
        }
        self.fb.push_buf(px)
    }
    fn text_hint(&mut self, _: i32, _: i32, _: i32, _: i32, s: &[u8]) {
        self.words.push(String::from_utf8_lossy(s).into_owned());
    }
}

struct Radio {
    app: App,
    lcd: Lcd,
    now: u32,
    live: Live,
}

impl Radio {
    /// A start with Boot screen at Picture and what `f` says.
    fn start(c: &Chip, f: impl Fn(&mut Settings)) -> Radio {
        let mut app = c.app();
        let mut s = *app.settings();
        (s.region, s.boot_card) = (3, BOOT_PICTURE);
        f(&mut s);
        app.set_all(&s);
        app.power_on();
        app.hello(T0);
        Radio { app, lcd: Lcd { fb: FrameBuffer::new(), strip: false, pushed: 0, words: Vec::new() }, now: T0, live: Live::new() }
    }

    /// A pass of the main loop: how much of a picture it drew.
    fn pass(&mut self, ms: u32) -> usize {
        self.now += ms;
        self.app.tick(self.now, &self.live);
        self.lcd.pushed = 0;
        self.app.render(&mut self.lcd);
        self.lcd.pushed
    }

    /// Passes until all of it is there: how many.
    fn painted(&mut self) -> u32 {
        let mut n = 0;
        while self.app.painting() {
            assert!(!self.home() && n < 100, "{:?}", self.lcd.words);
            self.pass(12);
            n += 1;
        }
        n
    }

    fn whole(&self) -> bool {
        (0..320).all(|y| (0..240).all(|x| self.lcd.fb.at(x, y) == px(x as u32, y as u32)))
    }

    fn home(&self) -> bool {
        self.lcd.words.iter().any(|w| w == "idle")
    }

    fn logo(&self) -> bool {
        self.lcd.words.iter().any(|w| w == "RT-880")
    }

    fn keyed(&mut self) -> bool {
        std::iter::from_fn(|| self.app.pop_cmd()).any(|c| c == Cmd::Tx(true))
    }
}

/// Our place is Ferrite's layout moved, and no more: the same room, nothing of anything else's.
#[test]
fn its_place() {
    let f = layout::BOOT_PICTURE;
    assert_eq!((AT, ROOM), (0x3A_B000, f.end - f.start));
    assert!(ours(AT, ROOM) && !ours(AT - 1, 2) && !ours(AT, ROOM + 1) && !ours(AT + ROOM - 1, 2) && !ours(u32::MAX, 2));
    for a in (0..0x40_0000).step_by(SECTOR as usize) {
        assert!(!ours(a, SECTOR) || !rt880_app::overlay::ours(a, SECTOR) && !rt880_app::fonts::ours(a, SECTOR) && !rt880_app::flashmap::owned(a, SECTOR), "{a:#x}");
    }
}

/// Drawn 10 rows a pass, the light off until the last; every pixel right; then it stays its time, counted from the last strip, and home comes.
#[test]
fn it_shows_and_goes() {
    let _one = alone();
    let c = chip(&picture());
    for (k, ms) in PICTURE_MS.into_iter().enumerate() {
        let mut r = Radio::start(&c, |s| s.picture_time = k as u8);
        assert!(r.app.painting());
        for n in 0..32 {
            assert!(r.app.painting() && !r.whole());
            assert_eq!(r.pass(12), 10 * 240, "strip {n}");
        }
        assert!(r.whole() && !r.app.painting() && r.lcd.words.is_empty());
        r.pass(10);
        let end = r.now + ms as u32;
        while r.now + 100 < end {
            assert_eq!(r.pass(100), 0, "nothing is drawn again");
            assert!(r.whole() && r.lcd.words.is_empty() && !r.app.dark());
        }
        r.pass(end - r.now);
        assert!(r.home() && !r.whole());
    }
    assert!(PICTURE_TIMES.iter().eq(["2.5 s", "5 s", "10 s"]));
}

/// A light that goes out after five seconds (0 7 4 1) doesn't under a picture of ten; its time counts from there.
#[test]
fn the_light_stays_on_under_it() {
    let _one = alone();
    let mut r = Radio::start(&chip(&picture()), |s| (s.picture_time, s.backlight) = (2, 1));
    r.painted();
    for _ in 0..98 {
        r.pass(100);
        assert!(r.whole() && !r.app.dark() && r.app.backlight_duty() > 0);
    }
    for _ in 0..20 {
        r.pass(100);
    }
    assert!(r.home() && !r.app.dark());
    for _ in 0..40 {
        r.pass(100);
    }
    assert!(r.app.dark());
}

/// At any strip, and once it is all there: a key ends it and does what it does, PTT keys at once, a call shows.
#[test]
fn what_ends_it() {
    let _one = alone();
    let c = chip(&picture());
    for at in [0, 1, 7, 19, 31, 32, 33, 60] {
        let start = || {
            let mut r = Radio::start(&c, |s| s.picture_time = 2);
            (0..at).for_each(|_| _ = r.pass(12));
            r
        };
        let mut r = start();
        r.app.key(Ev::Down(Key::Menu));
        r.app.key(Ev::Short(Key::Menu));
        r.app.key(Ev::Up(Key::Menu));
        assert_eq!((r.pass(12), r.app.screen(), r.app.painting()), (0, Screen::Quick, false), "after {at} passes");
        assert!(r.lcd.words.iter().any(|w| w == "Squelch"));

        let mut r = start();
        r.app.key(Ev::Down(Key::Ptt));
        assert!(r.keyed() && r.app.screen() == Screen::Tx, "PTT after {at} passes");
        assert_eq!(r.pass(12), 0);

        let mut r = start();
        r.live.rx[0] = true;
        assert_eq!(r.pass(12), 0, "a call after {at} passes");
        assert!(r.lcd.words.iter().any(|w| w.starts_with("RX")), "{:?}", r.lcd.words);

        // a radio chip that stopped, said by a popup: over home, not hidden for ten seconds
        let mut r = start();
        r.app.chips(false);
        r.pass(12);
        assert!(r.lcd.words.iter().any(|w| w == "Radio chip fault"), "a popup after {at} passes");
    }
}

/// The PIN's page is under it, and is asked for as it goes; nothing gets past it.
#[test]
fn over_the_pin() {
    let _one = alone();
    let c = chip(&picture());
    let mut r = Radio::start(&c, |s| (s.pin, s.pin_len, s.pin_mode) = (1234, 4, 1));
    assert!(matches!(r.app.screen(), Screen::Pin(_)));
    r.painted();
    assert!(r.whole());
    r.app.key(Ev::Down(Key::Ptt));
    assert!(!r.keyed() && matches!(r.app.screen(), Screen::Pin(_)));
    r.pass(12);
    assert!(!r.whole());
}

/// None stored, one cut short anywhere, another screen's, a flipped bit, no pages of this firmware's: the logo as with none, pixel for pixel, and
/// before it no light (App::painting: the main loop's word for it).
#[test]
fn one_that_isnt_whole() {
    let _one = alone();
    let v = picture();
    let logo = {
        let mut r = Radio::start(&chip(&[]), |s| s.boot_card = 0);
        assert_eq!((r.pass(12), r.logo()), (0, true));
        r.lcd.fb
    };
    let no = |v: &[u8], what: &str| {
        let mut r = Radio::start(&chip(v), |_| ());
        let mut n = 0;
        while !r.logo() {
            r.pass(12);
            assert!(r.app.painting() != r.logo(), "{what}: the light on something of it");
            assert!(!r.home() && n < 32, "{what}");
            n += 1;
        }
        assert!((0..320).all(|y| (0..240).all(|x| r.lcd.fb.at(x, y) == logo.at(x, y))), "{what}: something of it left");
        let end = r.now + 1_470;
        while r.now < end {
            assert_eq!(r.pass(10), 0);
            assert!(!r.home(), "{what}: the logo has its time");
        }
        r.pass(40);
        assert!(r.home(), "{what}");
    };
    no(&[], "none");
    for n in [16, 32, 40, 4096, v.len() / 2, v.len() - 64, v.len() - 1] {
        no(&v[..n], &format!("the first {n} bytes"));
    }
    let mut early = v.clone();
    early[..32].fill(0xFF);
    no(&early, "its header not written yet");
    for at in [0, 5, 9, 24, 28, 31, 32, 34, 40, 41, 7_719, 7_720, 80_000, v.len() - 1] {
        let mut bad = v.clone();
        bad[at] ^= 0x20;
        no(&bad, &format!("a wrong bit at {at}"));
    }
    let wide: Vec<u8> = {
        let mut b = v[32..].to_vec();
        b[..8].copy_from_slice(&bootpic::head(320, 240));
        [&part::header(&bootpic::KIND, "", &b)[..], &b].concat()
    };
    no(&wide, "another radio's");
    GONE.store(true, Relaxed);
    let r = std::panic::catch_unwind(|| no(&v, "no pages"));
    GONE.store(false, Relaxed);
    r.unwrap();
    // and with Logo or the owner card picked it isn't shown
    for card in [0, 1] {
        let mut r = Radio::start(&chip(&v), |s| {
            s.boot_card = card;
            s.set_callsign(b"Q0TEST");
        });
        assert_eq!((r.app.painting(), r.pass(12)), (false, 0));
        assert!(r.lcd.words.iter().any(|w| w == "Q0TEST"));
    }
}

/// A crash's popup, and a firmware that isn't whole, come first.
#[test]
fn after_a_crash() {
    let _one = alone();
    let c = chip(&picture());
    for cut in [false, true] {
        let mut app = c.app();
        let mut s = *app.settings();
        s.boot_card = BOOT_PICTURE;
        app.set_all(&s);
        app.restarted("a fault at", 0x0800_1234);
        app.cut = cut;
        app.hello(T0);
        let mut r = Radio { app, lcd: Lcd { fb: FrameBuffer::new(), strip: false, pushed: 0, words: Vec::new() }, now: T0, live: Live::new() };
        assert_eq!((r.app.painting(), r.pass(12)), (false, 0));
        assert!(r.lcd.words.iter().any(|w| w == if cut { "Install again" } else { "Radio restarted" }));
    }
}

/// 0 7 3 3 offers Picture once one is stored (BOOT-20.2), and 0 7 3 4 its time with Picture picked (BOOT-20.3); both kept.
#[test]
fn its_settings() {
    let _one = alone();
    assert!(matches!(Item::BootScreen.opts(), Opts::List(l) if BOOT_SCREENS.iter().eq(l.iter().copied())), "Ferrite's choices");
    assert!(matches!(Item::PicTime.opts(), Opts::List(l) if PICTURE_TIMES.iter().eq(l.iter().copied())));
    for (v, offered) in [(vec![], &[0u8, 1, 0, 1, 0][..]), (picture(), &[0, 1, 2, 0, 1][..])] {
        let mut r = rig::Rig::on(chip(&v));
        assert_eq!((r.app.value(Item::BootScreen), r.app.value(Item::PicTime)), (0, 0), "a new radio");
        assert_eq!(r.menu("0734"), Screen::Group(73), "greyed");
        r.says("Picture off");
        assert_eq!(r.menu("0733"), Screen::Edit(Item::BootScreen));
        for want in offered {
            assert_eq!(r.app.value(Item::BootScreen), *want);
            r.tap(Key::Up);
        }
        if v.is_empty() {
            continue;
        }
        assert_eq!(r.app.value(Item::BootScreen), BOOT_PICTURE);
        r.says("Picture");
        r.tap(Key::Menu);
        assert_eq!(r.menu("0734"), Screen::Edit(Item::PicTime));
        r.tap(Key::Up);
        r.tap(Key::Up);
        r.says("10 s");
        r.tap(Key::Menu);
        r.app.save_now();
        let mut r = r.restart();
        assert_eq!((r.app.value(Item::BootScreen), r.app.value(Item::PicTime)), (BOOT_PICTURE, 2));
        // the picture gone: what was picked stays, and the knob goes on from it
        r.chip.0.borrow_mut().b[AT as usize] = 0;
        assert_eq!(r.menu("0733"), Screen::Edit(Item::BootScreen));
        assert_eq!(r.app.value(Item::BootScreen), BOOT_PICTURE);
        r.tap(Key::Up);
        assert_eq!(r.app.value(Item::BootScreen), 0);
        r.tap(Key::Down);
        assert_eq!(r.app.value(Item::BootScreen), 1);
    }
}

struct Wire(Vec<u8>);
impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn ask(app: &mut App, link: &mut Link, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
    let mut w = [0u8; 300];
    let n = build(ty, 7, p, &mut w).expect("a frame");
    let mut out = Wire(Vec::new());
    for &b in std::iter::once(&0).chain(&w[..n]) {
        while !link.ready() {
            link.poll(app, &mut out);
        }
        link.feed(b);
    }
    for _ in 0..4 {
        link.poll(app, &mut out);
    }
    let mut body = out.0.strip_suffix(&[0]).expect("one whole answer").to_vec();
    let f = parse(&mut body).expect("a frame back");
    (f.payload[0], f.payload[1..].to_vec())
}

fn erase(a: u32) -> Vec<u8> {
    [&[data::ERASE][..], &a.to_le_bytes()].concat()
}

fn program(a: u32, d: &[u8]) -> Vec<u8> {
    [&[data::PROGRAM][..], &a.to_le_bytes(), d].concat()
}

/// Sent as Console sends one: no picture before its header is there, then the radio says so, and the next start shows it. Its place to the
/// last byte and nothing beside it; not on the air.
#[test]
fn over_the_link() {
    let _one = alone();
    let c = chip(&[0x80; ROOM as usize]); // (stock's prompts)
    let mut app = c.app();
    let mut link = Link::new();
    let says = |good: u8| (0, [&[good][..], &AT.to_le_bytes(), &ROOM.to_le_bytes()].concat());
    assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &[ASK]), says(0));
    assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &[ASK, 0]).0, Status::BadArg as u8, "alone");
    // (just under it are the fonts, which the link writes too: linktest/tests/pages.rs asks every sector)
    for a in [0x34_2000, AT + ROOM, 0x3D_D000, 0x3F_F000, 0x0C_6000, 0x0F_4000, 0x25_0000, 0, 0x1000, 0x10_0000, 0x12_6000] {
        assert_eq!(ask(&mut app, &mut link, msg::DATA_WRITE, &erase(a)).0, Status::Refused as u8, "{a:#x}");
        assert_eq!(ask(&mut app, &mut link, msg::DATA_WRITE, &program(a, &[0; 64])).0, Status::Refused as u8, "{a:#x}");
    }
    let v = picture();
    for a in (AT..AT + ROOM).step_by(SECTOR as usize) {
        assert_eq!(ask(&mut app, &mut link, msg::DATA_WRITE, &erase(a)).0, 0);
    }
    assert!(c.0.borrow().b[AT as usize..][..ROOM as usize].iter().all(|&b| b == 0xFF));
    // the body from its first byte (its head is in the header's page), then the header
    let mut at = 32;
    while at < v.len() {
        let n = (64 - at % 64).min(v.len() - at);
        assert_eq!(ask(&mut app, &mut link, msg::DATA_WRITE, &program(AT + at as u32, &v[at..at + n])).0, 0);
        at += n;
    }
    assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &[ASK]), says(0), "the header not yet");
    assert_eq!(ask(&mut app, &mut link, msg::DATA_WRITE, &program(AT, &v[..32])).0, 0);
    assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &[ASK]), says(1));
    let mut r = Radio::start(&c, |_| ());
    assert_eq!(r.painted(), 32);
    assert!(r.whole());

    // the read-out says that it is over home (Ferrite's words), and no more once it is gone
    let state = |r: &mut Radio, link: &mut Link| {
        let t = String::from_utf8(ask(&mut r.app, link, msg::UI, &[1]).1[1..].to_vec()).unwrap();
        assert!(t.starts_with("screen Home "), "{t}");
        t.lines().nth(1).unwrap().contains(" picture=1 ")
    };
    assert!(state(&mut r, &mut link));
    // written while it shows: gone at once, home drawn
    assert_eq!(ask(&mut r.app, &mut link, msg::DATA_WRITE, &erase(AT)).0, 0);
    r.pass(12);
    assert!(r.home() && !state(&mut r, &mut link));
    assert_eq!(ask(&mut r.app, &mut link, msg::DATA_READ, &[ASK]), says(0), "and it is taken away");

    // on the air: neither
    r.app.key(Ev::Down(Key::Ptt));
    assert!(r.keyed());
    r.live.tx_state = 1;
    r.pass(12);
    for (ty, p) in [(msg::DATA_READ, vec![ASK]), (msg::DATA_WRITE, erase(AT)), (msg::DATA_WRITE, program(AT, &[0; 32]))] {
        assert_eq!(ask(&mut r.app, &mut link, ty, &p).0, Status::Busy as u8);
    }
}

/// The reset (0 9 7 2, BOOT-14.3) takes it, its header last; what is no picture there stays as it is.
#[test]
fn the_reset_takes_it() {
    let _one = alone();
    let c = chip(&picture());
    c.app().store_mut().wipe().unwrap();
    assert!(c.0.borrow().b[AT as usize..][..ROOM as usize].iter().all(|&b| b == 0xFF));
    let its: Vec<u32> = c.0.borrow().erased.iter().copied().filter(|&a| ours(a, 1)).collect();
    assert_eq!((its.len(), its.last()), (38, Some(&AT)));
    let c = chip(&[0x80; ROOM as usize]);
    c.app().store_mut().wipe().unwrap();
    assert!(c.0.borrow().b[AT as usize..][..ROOM as usize].iter().all(|&b| b == 0x80));
}
