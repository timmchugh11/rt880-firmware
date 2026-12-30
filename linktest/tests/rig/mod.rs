//! A radio for the APRS pages' tests: the App on a made-up SPI flash, its keys, its clock and what it draws.
#![allow(dead_code)]
pub mod cable;
use rt880_app::model::Item;
use rt880_app::store::{Done, Flash, FAULT, SECTOR};
use rt880_app::{App, Ev, Key, Live, Screen};
use std::cell::RefCell;
use std::rc::Rc;

/// The chip: 4 MB of it, how many erases and programs, and how many more before the power goes.
#[derive(Clone)]
pub struct Chip(pub Rc<RefCell<Inner>>);

pub struct Inner {
    pub b: Vec<u8>,
    pub ops: u32,
    pub erases: u32,
    pub erased: Vec<u32>,
    pub cut: Option<u32>,
    /// Where it may be written.
    pub ours: fn(u32) -> bool,
}

impl Chip {
    pub fn new() -> Chip {
        Chip(Rc::new(RefCell::new(Inner { b: vec![0xFF; 0x40_0000], ops: 0, erases: 0, erased: Vec::new(), cut: None, ours: |a| (0x0D_2000..0x0D_5000).contains(&a) || (0x0D_8000..0x0E_E000).contains(&a) || (0x0F_0000..0x0F_4000).contains(&a) || (0x0F_C000..0x0F_E000).contains(&a) })))
    }

    fn op(&self, a: u32) -> bool {
        let mut c = self.0.borrow_mut();
        assert!((c.ours)(a), "written outside the store's sectors: {a:#08x}");
        c.ops += 1;
        !c.cut.is_some_and(|n| c.ops > n)
    }

    pub fn app(&self) -> App {
        let mut app = App::new();
        app.mount(Box::leak(Box::new(self.clone())));
        app
    }

    /// The power gone after `n` more writes.
    pub fn cut_after(&self, n: u32) {
        let mut c = self.0.borrow_mut();
        c.cut = Some(c.ops + n);
    }
}

impl Flash for Chip {
    fn read(&self, a: u32, b: &mut [u8]) {
        b.copy_from_slice(&self.0.borrow().b[a as usize..a as usize + b.len()]);
    }

    fn erase(&mut self, a: u32) -> Done {
        assert_eq!(a % SECTOR, 0);
        if !self.op(a) {
            return Err(FAULT);
        }
        let mut c = self.0.borrow_mut();
        c.erases += 1;
        c.erased.push(a);
        c.b[a as usize..(a + SECTOR) as usize].fill(0xFF);
        Ok(())
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        assert_eq!(a / 256, (a + d.len() as u32 - 1) / 256, "a program across a page");
        if !self.op(a) {
            return Err(FAULT);
        }
        let mut c = self.0.borrow_mut();
        d.iter().enumerate().for_each(|(k, &x)| c.b[a as usize + k] &= x);
        Ok(())
    }
}

/// A frame off the air (its check bytes gone).
pub fn frame(from: &str, dest: &str, via: &[&str], info: &[u8]) -> Vec<u8> {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let p: Vec<Address> = via.iter().map(|t| a(t)).collect();
    let mut o = [0u8; rt880_app::packet::FRAME_MAX];
    let n = Frame::new(a(from), a(dest), &p, info).unwrap().write(&mut o).unwrap();
    o[..n].to_vec()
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

pub struct Rig {
    pub app: App,
    pub chip: Chip,
    pub now: u32,
    pub live: Live,
}

impl Rig {
    pub fn new() -> Rig {
        Rig::on(Chip::new())
    }

    pub fn on(chip: Chip) -> Rig {
        let mut r = Rig { app: chip.app(), chip, now: 2_000, live: Live::new() };
        r.run(20);
        r
    }

    /// A radio of this callsign in APRS mode, in the UK's region.
    pub fn aprs(call: &str) -> Rig {
        let mut r = Rig::new();
        r.app.set_value(Item::Region, 3);
        let mut s = *r.app.settings();
        s.set_callsign(call.as_bytes());
        r.app.set_all(&s);
        r.app.set_value(Item::AprsMode, 1);
        r.run(1000);
        r
    }

    /// Off and on again.
    pub fn restart(self) -> Rig {
        let Rig { mut app, chip, .. } = self;
        app.unmount();
        chip.0.borrow_mut().cut = None;
        Rig::on(chip)
    }

    pub fn run(&mut self, ms: u32) {
        for _ in 0..ms.div_ceil(100) {
            self.now += 100;
            self.app.tick(self.now, &self.live);
        }
    }

    pub fn tap(&mut self, k: Key) {
        self.app.key(Ev::Down(k));
        self.app.key(Ev::Short(k));
        self.app.key(Ev::Up(k));
        self.run(50);
    }

    pub fn hold(&mut self, k: Key) {
        self.app.key(Ev::Down(k));
        self.app.key(Ev::Long(k));
        self.app.key(Ev::Up(k));
        self.run(50);
    }

    /// Digits, * and #.
    pub fn keys(&mut self, s: &str) {
        for c in s.chars() {
            self.tap(match c {
                '*' => Key::Star,
                '#' => Key::Hash,
                d => Key::Digit(d as u8 - b'0'),
            });
        }
    }

    /// Text in the capitals' layout, a key at a time (another key, or a second, between two letters of one).
    pub fn text(&mut self, s: &str) {
        const KEYS: [&str; 10] = ["0", "-/1", "ABC2", "DEF3", "GHI4", "JKL5", "MNO6", "PQRS7", "TUV8", "WXYZ9"];
        for c in s.chars() {
            let (d, n) = KEYS.iter().enumerate().find_map(|(d, l)| l.find(c).map(|n| (d as u8, n))).unwrap();
            // (a square's 1 key has the 1 alone)
            for _ in 0..if d == 1 && self.app.text_layout() == 20 { 1 } else { n + 1 } {
                self.tap(Key::Digit(d));
            }
            self.run(1200);
        }
    }

    /// A packet off the air, from a station by these digipeaters (the used ones with a *).
    pub fn hear(&mut self, from: &str, dest: &str, via: &[&str], info: &[u8]) {
        let f = frame(from, dest, via, info);
        self.app.packet(&f);
        self.run(20);
    }

    /// The next frame the radio would send.
    pub fn due(&mut self) -> Option<Vec<u8>> {
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        self.app.packet_due(&mut f).map(|n| f[..n].to_vec())
    }

    /// Home, then MENU and these digits.
    pub fn menu(&mut self, path: &str) -> Screen {
        for _ in 0..80 {
            if self.app.screen() == Screen::Home {
                break;
            }
            self.tap(Key::Exit);
        }
        self.tap(Key::Menu);
        self.keys(path);
        self.app.screen()
    }

    /// What the screen says now, all of it drawn again.
    pub fn words(&mut self) -> String {
        let mut w = Words(Vec::new());
        self.app.redraw();
        self.app.render(&mut w);
        w.0.retain(|s| !s.is_empty());
        w.0.join("|")
    }

    /// Whether the screen says it.
    pub fn says(&mut self, s: &str) {
        let w = self.words();
        assert!(w.contains(s), "{s}: {w}");
    }
}
