//! What the decoders make of what they hear (docs/DECODERS.md), on the App: CW decode (0 4 6), Pager mode (0 4 2) with slot C,
//! the event log and its sources, against Ferrite's rules. What they read out of audio: docs/DECODERS.md.
use rt880_app::decoders::Kind;
use rt880_app::keys::{Ev, Key};
use rt880_app::model::{Item, Live};
use rt880_app::store::{Done, Flash, FAULT};
use rt880_app::{App, Cmd, Screen, APRS_SLOT as C};
mod rig;
use std::cell::RefCell;
use std::rc::Rc;

/// The SPI flash: blank, its writes only where they may be, and its power can go after some of them.
#[derive(Clone)]
struct Spi(Rc<RefCell<(Vec<u8>, Option<u32>)>>);

const DC: u32 = 0x0F_E000;

fn ours(a: u32) -> bool {
    (0x0D_8000..0x0E_E000).contains(&a) || (0x0F_0000..0x0F_4000).contains(&a) || (DC..0x10_0000).contains(&a)
}

impl Spi {
    fn on(&self) -> bool {
        match &mut self.0.borrow_mut().1 {
            Some(0) => false,
            Some(n) => {
                *n -= 1;
                true
            }
            None => true,
        }
    }
}

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        b.copy_from_slice(&self.0.borrow().0[a as usize..a as usize + b.len()]);
    }
    fn erase(&mut self, a: u32) -> Done {
        assert!(a % 4096 == 0 && ours(a), "erase at {a:#x}");
        if !self.on() {
            return Err(FAULT);
        }
        self.0.borrow_mut().0[a as usize..a as usize + 4096].fill(0xFF);
        Ok(())
    }
    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        let end = a + d.len() as u32 - 1;
        assert!(ours(a) && ours(end) && a / 256 == end / 256, "program at {a:#x}");
        if !self.on() {
            return Err(FAULT);
        }
        self.0.borrow_mut().0[a as usize..].iter_mut().zip(d).for_each(|(x, y)| *x &= y);
        Ok(())
    }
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

struct Radio {
    app: Box<App>,
    spi: Spi,
    now: u32,
    live: Live,
    /// The toasts drawn since they were last asked for.
    cmds: Vec<Cmd>,
}

impl Radio {
    fn new() -> Radio {
        Radio::on(Spi(Rc::new(RefCell::new((vec![0xFF; 4 << 20], None)))))
    }

    fn on(spi: Spi) -> Radio {
        let mut app = Box::new(App::new());
        app.mount(Box::leak(Box::new(spi.clone())));
        let mut r = Radio { app, spi, now: 5000, live: Live::new(), cmds: Vec::new() };
        r.app.set_value(Item::Region, 3); // the UK
        r.app.set_value(Item::MenuTime, 0);
        r.app.set_value(Item::Light, 0);
        r.run(20);
        r
    }

    fn restart(&mut self) {
        self.app.unmount();
        *self = Radio::on(self.spi.clone());
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms / 10 {
            self.now += 10;
            self.app.tick(self.now, &self.live);
            while let Some(c) = self.app.pop_cmd() {
                self.cmds.push(c);
            }
        }
    }

    fn tap(&mut self, k: Key) {
        [Ev::Down(k), Ev::Short(k), Ev::Up(k)].into_iter().for_each(|e| self.app.key(e));
        self.run(20);
    }

    fn typed(&mut self, s: &str) {
        s.bytes().for_each(|c| self.tap(Key::Digit(c - b'0')));
    }

    fn home(&mut self) {
        for _ in 0..8 {
            if self.app.screen() == Screen::Home {
                return;
            }
            self.tap(Key::Exit);
        }
        panic!("home");
    }

    fn menu(&mut self, path: &str) {
        self.home();
        self.tap(Key::Menu);
        self.typed(path);
    }

    fn words(&mut self) -> Vec<String> {
        let mut w = Words(Vec::new());
        self.app.render(&mut w);
        w.0.retain(|s| !s.is_empty());
        w.0
    }

    /// Everything on the screen drawn afresh.
    fn all_words(&mut self) -> Vec<String> {
        let t = self.app.value(Item::Theme);
        self.app.set_value(Item::Theme, 1 - t);
        self.words();
        self.app.set_value(Item::Theme, t);
        self.words()
    }

    fn says(&mut self, want: &[&str]) {
        let w = self.all_words();
        for x in want {
            assert!(w.iter().any(|s| s == x), "{x}: {w:?}");
        }
    }

    fn page(&mut self, cap: u32, function: u8, text: &str) {
        let mut b = cap.to_le_bytes().to_vec();
        b.extend([function, rt880_app::store::BAUDS.iter().position(|&x| x == 1200).unwrap() as u8]);
        b.extend(text.as_bytes());
        self.app.decoded(Kind::Pages, &b);
        self.run(20);
    }

    /// A slot's squelch open for as long as `text` takes, a character every 0.6 s, then shut.
    fn morse(&mut self, slot: usize, text: &str) {
        self.live.rx[slot] = true;
        self.run(20);
        for c in text.bytes() {
            self.app.decoded(Kind::Cw, &[c]);
            self.run(600);
        }
        self.live.rx[slot] = false;
        self.run(20);
    }

    /// The log, newest first: who or what, and the text.
    fn log(&self) -> Vec<(u8, u32, String)> {
        let s = self.app.store();
        let mut b = Default::default();
        s.events()
            .map(|e| {
                s.page_text(&e, &mut b);
                (e.src, e.capcode(), String::from_utf8(b.as_bytes().to_vec()).unwrap())
            })
            .collect()
    }
}

/// The tests that draw one at a time: the theme is the process's.
fn drawing() -> std::sync::MutexGuard<'static, ()> {
    static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
    L.lock().unwrap_or_else(|e| e.into_inner())
}

const PAGER: u8 = ferrite_app_c::data::Src::Pocsag as u8;
const CW: u8 = ferrite_app_c::data::Src::Cw as u8;

/// Who has the decoder: nobody to begin with; APRS mode or the pager before CW decode, never two; CW not while something else
/// needs the receiver.
#[test]
fn one_decoder_at_a_time() {
    let mut r = Radio::new();
    assert_eq!(r.app.decoder(), Kind::Off, "all of them off until switched on");
    r.app.set_value(Item::CwRx, 1);
    assert_eq!(r.app.decoder(), Kind::Cw);
    r.menu("032");
    assert_eq!((r.app.screen(), r.app.decoder()), (Screen::Counter, Kind::Off));
    r.home();
    assert_eq!(r.app.decoder(), Kind::Cw);
    r.app.set_value(Item::AprsMode, 1);
    r.run(20);
    assert_eq!(r.app.decoder(), Kind::Packets);
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    assert_eq!((r.app.decoder(), r.app.value(Item::AprsMode)), (Kind::Pages, 0));
    assert_eq!(r.app.muted(), 4, "0 5 9 6 is whoever's has slot C (Ferrite's c_packets), the pager's as well");
    r.app.set_value(Item::Pocsag, 0);
    r.run(20);
    assert_eq!((r.app.decoder(), r.app.value(Item::AprsMode)), (Kind::Packets, 1), "the one it replaced comes back");
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    r.app.set_value(Item::AprsMode, 1);
    r.run(20);
    assert_eq!((r.app.decoder(), r.app.value(Item::Pocsag)), (Kind::Packets, 0));
    r.app.set_value(Item::AprsMode, 0);
    r.run(20);
    assert_eq!(r.app.decoder(), Kind::Cw);
    // Low Power Mode has none, and slot C back (PWR-24)
    let was = r.app.slot(C);
    r.app.set_value(Item::Lpm, 1);
    r.run(20);
    assert_eq!((r.app.low_power(), r.app.decoder()), (true, Kind::Off));
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    assert_eq!((r.app.decoder(), r.app.slot(C)), (Kind::Off, was));
    r.app.set_value(Item::Lpm, 0);
    r.run(20);
    assert_eq!((r.app.decoder(), r.app.slot(C).f), (Kind::Pages, 43_998_750));
}

/// DEC-20: Pager mode has slot C on its frequency, holds it there, and gives it back as it was, with APRS mode on before too.
#[test]
fn the_pager_has_slot_c() {
    let _t = drawing();
    for aprs in [false, true] {
        let mut r = Radio::new();
        r.app.set_freq(C, 43_350_000);
        r.run(20);
        let was = r.app.slot(C);
        r.app.set_value(Item::AprsMode, aprs as u8);
        r.run(20);
        r.menu("042");
        assert_eq!(r.app.screen(), Screen::Group(42));
        r.typed("2");
        assert_eq!(r.app.screen(), Screen::Edit(Item::Pocsag));
        r.app.key(Ev::Down(Key::Up));
        r.tap(Key::Menu);
        let c = r.app.slot(C);
        assert_eq!((r.app.value(Item::Pocsag), c.f, c.mode, c.tone, c.rx_tone, c.power, c.chan), (1, 43_998_750, 0, 0, 0, 0, None));
        assert!(r.app.aprs_home());
        r.says(&["Pager on", if aprs { "C muted, APRS off" } else { "C muted 439.987" }]);
        assert_eq!(r.app.muted() & 4, 4, "Mute speaker, on by default, is the pager's too (APRS-2)");
        r.app.set_freq(C, 14_550_000);
        r.run(20);
        assert_eq!(r.app.slot(C).f, 43_998_750);
        r.says(&["Slot C held by", "Pager"]);
        // its frequency typed (0 4 2 3): out of range refused, then taken, and the slot goes there
        r.menu("0423");
        assert_eq!(r.app.screen(), Screen::Entry);
        r.typed("6000");
        r.tap(Key::Menu);
        assert_eq!(r.app.screen(), Screen::Entry);
        (0..8).for_each(|_| r.tap(Key::Exit));
        r.menu("0423");
        r.typed("1530375");
        r.tap(Key::Menu);
        assert_eq!((r.app.screen(), r.app.slot(C).f), (Screen::Group(42), 15_303_750));
        r.says(&["153.037"]);
        // and off
        r.app.set_value(Item::Pocsag, 0);
        r.run(20);
        assert_eq!(r.app.value(Item::AprsMode) == 1, aprs);
        assert_eq!(r.app.muted() & 4 != 0, aprs);
        if !aprs {
            assert_eq!(r.app.slot(C), was);
            r.says(&["Pager off", "slot C restored"]);
        } else {
            assert_eq!(r.app.slot(C).f, 14_480_000);
            r.app.set_value(Item::AprsMode, 0);
            r.run(20);
            assert_eq!(r.app.slot(C), was, "the owner's own slot, not the pager's");
        }
    }
}

/// APRS-2: with Mute speaker off the pages are heard, and the popup says so; the setting is followed at once.
#[test]
fn the_pager_heard() {
    let _t = drawing();
    let mut r = Radio::new();
    r.app.set_value(Item::MutePackets, 0);
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    r.says(&["Pager on", "C on 439.987"]);
    for v in [1, 0, 1] {
        r.app.set_value(Item::MutePackets, v);
        r.run(20);
        assert_eq!(r.app.muted() & 4 != 0, v != 0);
        assert!(r.app.aprs_home() && r.app.decoder() == Kind::Pages, "read, heard or not");
    }
    r.app.set_value(Item::Pocsag, 0);
    r.run(20);
    assert_eq!(r.app.muted() & 4, 0);
}

/// Each page's own explanation (they are kept in one list, by their place in it): the capcode's, and the fixed position's three.
#[test]
fn the_right_help() {
    let _t = drawing();
    let mut r = Radio::new();
    let mut page = |path: &str, down: usize| {
        r.menu(path);
        (0..down).for_each(|_| r.tap(Key::Down));
        r.all_words().join(" ")
    };
    let texts = [("0424", 0, "With none, every capcode"), ("069", 0, "Used when there is no GPS fix"), ("069", 3, "MENU types a grid square")];
    for (path, down, want) in texts {
        let w = page(path, down);
        assert!(w.contains(want), "{path}, {down} down: {w}");
        assert!(texts.iter().all(|t| t.2 == want || !w.contains(t.2)), "{path}: another page's");
    }
}

/// Nothing is ever sent on the pager's slot: PTT there opens the pages (DEC-21), and no packet of ours goes out.
#[test]
fn nothing_is_sent_on_the_pagers_slot() {
    let mut r = Radio::new();
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    while r.app.active() != C {
        r.run(1500);
        r.tap(Key::Exit);
    }
    r.home();
    r.cmds.clear();
    for s in [Screen::Events, Screen::Events] {
        r.app.key(Ev::Down(Key::Ptt));
        r.run(500);
        r.app.key(Ev::Up(Key::Ptt));
        r.run(500);
        assert_eq!(r.app.screen(), s);
    }
    // from any other page: refused
    r.menu("042");
    r.app.key(Ev::Down(Key::Ptt));
    r.run(500);
    r.app.key(Ev::Up(Key::Ptt));
    r.run(500);
    assert!(!r.cmds.iter().any(|c| matches!(c, Cmd::Tx(true))), "keyed");
    assert_eq!(rt880_app::tx_refusal(&r.app).map(|x| x.0), Some("Slot C held by"));
    assert_eq!(r.app.packet_due(&mut [0; ferrite_app_c::aprs_live::FRAME_MAX]), None);
}

/// The mode changed over the cable and PTT pressed on slot C before the app's next pass, which is what moves the slot: nothing goes
/// out on the pagers' frequency, neither as the mode comes on, nor as it goes off, nor from one mode to the other.
#[test]
fn nothing_is_sent_as_the_pager_comes_and_goes() {
    // (Pager and APRS mode before, then after; whether PTT may key)
    for (was, then, keys) in [((0, 0), (1, 0), false), ((1, 0), (0, 0), false), ((0, 1), (1, 0), false), ((1, 0), (0, 1), false), ((0, 0), (0, 0), true)] {
        let mut r = Radio::new();
        r.app.set_freq(C, 43_350_000);
        r.app.set_mode(C, 0);
        let set = |r: &mut Radio, (p, a): (u8, u8)| {
            r.app.set_value(Item::Pocsag, p);
            r.app.set_value(Item::AprsMode, a);
        };
        set(&mut r, was);
        r.run(20);
        while r.app.active() != C {
            r.run(1500);
            r.tap(Key::Exit);
        }
        r.menu("042");
        set(&mut r, then);
        r.cmds.clear();
        r.app.key(Ev::Down(Key::Ptt));
        r.run(500);
        assert_eq!(r.cmds.iter().any(|c| matches!(c, Cmd::Tx(true))), keys, "{was:?} to {then:?}");
        let f = r.app.slot(C).f;
        r.app.key(Ev::Up(Key::Ptt));
        r.run(500);
        assert_eq!(f, if then.0 == 1 { 43_998_750 } else if then.1 == 1 { 14_480_000 } else { 43_350_000 });
        assert_eq!(r.app.slot(C).f, f);
    }
}

/// What ends in the pass that keys stays in the radio's queue for the over (`App::takes`): nothing can be done with it on the air. A
/// message to us was lost there, and its sender had no ack.
#[test]
fn what_is_heard_waits_for_the_overs_end() {
    let mut r = rig::Rig::aprs("Q0AAA");
    let f = rig::frame("Q1BBB", "APRS", &[], b":Q0AAA    :hello{1");
    assert!(r.app.takes(Kind::Packets) && !r.app.takes(Kind::Off));
    r.app.key(Ev::Down(Key::Ptt));
    r.run(100);
    assert_eq!(r.app.screen(), Screen::Tx);
    let ops = r.chip.0.borrow().ops;
    r.app.packet(&f);
    r.run(100);
    assert_eq!((r.app.held_messages(), r.chip.0.borrow().ops), (0, ops), "nothing of it is kept on the air");
    for k in [Kind::Packets, Kind::Pages, Kind::Acars, Kind::Cw] {
        assert!(!r.app.takes(k), "{k:?} taken on the air");
    }
    r.app.key(Ev::Up(Key::Ptt));
    r.run(100);
    assert!(r.app.takes(Kind::Packets));
    r.app.packet(&f);
    assert_eq!(r.app.held_messages(), 1);
    assert!(r.due().is_some(), "the ack");
}

/// DEC-7.1, DEC-7.2: a page's sound comes at the end of its transmission, one for all of them; after ten seconds on a channel that
/// is never quiet; and never on the air.
#[test]
fn a_pages_sound_waits_for_its_transmission() {
    let mut r = Radio::new();
    r.app.set_value(Item::Pocsag, 1);
    r.run(4000);
    let heard = |r: &mut Radio| core::mem::take(&mut r.cmds).iter().filter(|c| matches!(c, Cmd::Sound(rt880_app::sounds::MESSAGE))).count();
    heard(&mut r);
    r.live.rx[C] = true;
    r.page(1_000_003, 3, "THE FIRST");
    r.page(1_000_010, 3, "THE SECOND");
    r.run(1000);
    assert_eq!(heard(&mut r), 0, "the rest of the transmission would be lost");
    r.live.rx[C] = false;
    r.run(1000);
    assert_eq!(heard(&mut r), 1);
    r.live.rx[C] = true;
    r.page(1_000_017, 3, "ON AND ON");
    r.run(9_900);
    assert_eq!(heard(&mut r), 0);
    r.run(200);
    assert_eq!(heard(&mut r), 1);
    r.live.rx[C] = false;
    r.app.key(Ev::Down(Key::Ptt));
    r.app.decoded(Kind::Pages, &[1, 0, 0, 0, 3, 1, b'A']);
    r.run(1000);
    assert_eq!(heard(&mut r), 0, "on the air");
    r.app.key(Ev::Up(Key::Ptt));
    r.run(3000);
}

/// What a page costs the SPI flash: one record of 64 bytes, a long one 256 more, and nothing else is written for it. Each of the
/// log's two sectors is erased once in 128 pages, each of the long texts' once in 32 long ones (docs/DECODERS.md, wear).
#[test]
fn what_a_page_costs_the_flash() {
    for (long, evs, dcs) in [(false, 10, 0), (true, 10, 40)] {
        let mut r = rig::Rig::aprs("Q0AAA");
        r.chip.0.borrow_mut().ours = ours;
        r.app.set_value(Item::Pocsag, 1);
        r.run(20_000);
        let n = |r: &rig::Rig, a: u32| r.chip.0.borrow().erased.iter().filter(|&&e| e == a).count();
        let was = r.chip.0.borrow().erased.len();
        for i in 0..1280u32 {
            let mut b = (1_000_000 + i).to_le_bytes().to_vec();
            b.extend([3, 1]);
            b.extend(if long { format!("A PAGE OF MORE THAN THIRTY-TWO CHARACTERS, {i}") } else { format!("PAGE {i}") }.bytes());
            r.app.decoded(Kind::Pages, &b);
            r.run(3000);
        }
        let all = r.chip.0.borrow().erased.len() - was;
        let each = [0x0F_0000, 0x0F_1000, DC, DC + 0x1000].map(|a| n(&r, a));
        println!("long {long}: {each:?} of {all} erases in 1280 pages");
        assert!(each[..2].iter().all(|n| (evs - 1..=evs).contains(n)) && each[2..].iter().all(|n| *n == dcs || *n + 1 == dcs), "{each:?}");
        assert_eq!(all, each.iter().sum::<usize>(), "something else is written for a page");
    }
}

/// DEC-4.2, DEC-4.3, DEC-7: what is shown and logged, with the filter, the empty pages, the repeats and Popups.
#[test]
fn pages_go_into_the_log() {
    let _t = drawing();
    let mut r = Radio::new();
    r.page(1, 0, "with the mode off");
    assert!(r.log().is_empty());
    r.app.set_value(Item::Pocsag, 1);
    r.run(4000);
    r.page(1_234_567, 3, "CALL THE OFFICE");
    r.says(&["Pager 1234567", "CALL THE OFFICE"]);
    assert_eq!(r.log(), [(PAGER, 1_234_567, "CALL THE OFFICE".into())]);
    r.run(4000);
    r.page(1_234_567, 3, "CALL THE OFFICE");
    assert_eq!(r.log().len(), 1, "a repeat");
    r.page(1_234_567, 2, "CALL THE OFFICE");
    r.page(1_234_568, 3, "CALL THE OFFICE");
    assert_eq!(r.log().len(), 3, "another function, another pager");
    for t in ["", "   ", "|%", "-- ."] {
        r.page(460_292, 0, t);
    }
    assert_eq!(r.log().len(), 3, "nothing to read in them");
    r.home();
    r.says(&["Pager", "3 pages", "5 hidden"]);
    r.run(600_000);
    r.page(1_234_567, 3, "CALL THE OFFICE");
    assert_eq!(r.log().len(), 4, "the same after ten minutes");
    // the filter (0 4 2 4): only that one, its empty pages too
    r.menu("0424");
    r.typed("2097152");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Entry, "over 21 bits");
    (0..9).for_each(|_| r.tap(Key::Exit));
    r.menu("0424");
    r.typed("0000042");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Group(42));
    r.says(&["42"]);
    r.page(1_234_567, 3, "NOT FOR US");
    assert_eq!(r.log().len(), 4);
    r.page(42, 1, "");
    assert_eq!(r.log()[0], (PAGER, 42, "(tone only)".into()));
    r.page(42, 1, "");
    assert_eq!(r.log().len(), 5, "a repeat");
    // none typed: every one again
    r.menu("0424");
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Group(42));
    r.says(&["None"]);
    // Popups off: the log only
    r.app.set_value(Item::Popups, 0);
    r.home();
    r.run(4000);
    r.page(7, 0, "QUIET");
    assert!(!r.all_words().iter().any(|s| s == "Pager 7"));
    assert_eq!(r.log()[0].2, "QUIET");
}

/// DEC-22, INBOX-7: Pages is the log with only its pages; one is unread until opened, counted in the bar's badge, and all of it
/// is there after a restart.
#[test]
fn pages_are_read() {
    let _t = drawing();
    let mut r = Radio::new();
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    let long: String = (0..240u8).map(|k| (b'A' + k % 26) as char).collect();
    r.page(100, 0, "ONE");
    r.page(200, 3, &long);
    r.page(300, 1, "THREE IS LONGER THAN AN EVENT'S OWN 32");
    r.app.set_value(Item::Pocsag, 0);
    r.app.set_value(Item::CwRx, 1);
    r.morse(0, "DE Q0ABC");
    r.run(9000);
    assert_eq!(r.log().iter().map(|e| e.0).collect::<Vec<_>>(), [CW, PAGER, PAGER, PAGER]);
    r.menu("042");
    r.says(&["3 new"]);
    r.typed("1");
    r.says(&["Pages", "3 events \u{b7} 3 new", "< Pager >", "300", "200", "100"]);
    r.tap(Key::Down);
    r.tap(Key::Menu);
    assert_eq!(r.app.screen(), Screen::Event);
    let w = r.all_words().concat();
    assert!(w.contains("Capcode 200") && w.contains("1200 \u{b7} function 3 (D)"), "{w}");
    assert!(w.replace(' ', "").contains(&long[..30]) && w.contains(&long[230..]), "the whole of it: {w}");
    r.tap(Key::Down);
    r.says(&["Capcode 100", "0 (A)", "1200", "ONE"]);
    r.tap(Key::Exit);
    r.says(&["3 events \u{b7} 1 new"]);
    // SIDE2: the next source, all of them after the last
    for (name, n) in [("< DTMF >", "0 events"), ("< CW >", "1 event"), ("newest first", "4 events \u{b7} 1 new"), ("< Pager >", "3 events \u{b7} 1 new")] {
        r.tap(Key::Side2);
        r.says(&[name, n]);
    }
    r.restart();
    assert_eq!(r.log()[2], (PAGER, 200, long), "read back whole");
    r.menu("0421");
    r.says(&["3 events \u{b7} 1 new", "300"]);
    r.tap(Key::Menu);
    r.says(&["THREE IS LONGER THAN AN EVENT'S", "OWN 32"]);
    r.tap(Key::Exit);
    r.says(&["3 events"]);
}

/// The long pages' own log: full round, and the power cut at every write of a page: the ones before it are whole, a page is
/// there with all its text or not at all, and the next one goes in.
#[test]
fn long_pages_survive_power_cuts() {
    let mut r = Radio::new();
    r.app.set_value(Item::Pocsag, 1);
    r.app.set_value(Item::Popups, 0);
    r.run(20);
    let text = |k: u32| format!("PAGE {k} ").repeat(30)[..200 + k as usize % 40].to_string();
    for k in 0..80 {
        r.page(k + 1, 0, &text(k));
        let l = r.log();
        assert_eq!(l.len() as u32, k + 1);
        // 16 to 32 of them whole, the older ones' starts
        for (i, e) in l.iter().enumerate() {
            let whole = text(k - i as u32);
            assert_eq!(e.1, k + 1 - i as u32);
            assert!(e.2 == whole || i >= 16 && e.2 == whole[..32], "{k}, {i} back: {}", e.2);
        }
    }
    let mut k = 80;
    for n in 0..160 {
        r.spi.0.borrow_mut().1 = Some(n % 8);
        r.page(k + 1, 0, &text(k));
        r.spi.0.borrow_mut().1 = None;
        r.restart();
        r.app.set_value(Item::Pocsag, 1);
        r.app.set_value(Item::Popups, 0);
        r.run(20);
        let l = r.log();
        let new = l[0].1 == k + 1;
        assert!(new || l[0].1 == k, "cut {n}: the newest is {:?}", l[0]);
        for (i, e) in l.iter().enumerate() {
            let whole = text(e.1 - 1);
            assert!(e.2 == whole || (i >= 10 || i == 0 && new) && e.2 == whole[..32], "cut {n}, {i} back: {e:?}");
        }
        r.page(k + 2, 0, &text(k + 1));
        assert_eq!(r.log()[0], (PAGER, k + 2, text(k + 1)), "after cut {n}");
        k += 2;
    }
    // something else there: left alone, the pages' starts are kept
    let spi = Spi(Rc::new(RefCell::new((vec![0xFF; 4 << 20], None))));
    spi.0.borrow_mut().0[DC as usize + 700..DC as usize + 900].fill(0x33);
    let mut r = Radio::on(spi.clone());
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    r.page(1, 0, &text(1));
    assert_eq!(r.log(), [(PAGER, 1, text(1)[..32].into())]);
    assert!(spi.0.borrow().0[DC as usize + 700..DC as usize + 900].iter().all(|&b| b == 0x33));
    assert!(spi.0.borrow().0[DC as usize..DC as usize + 700].iter().all(|&b| b == 0xFF));
}

/// The text kept for a card is what Ferrite's own keeps, character by character: finished, gone, a new one, full.
#[test]
fn morse_is_kept_as_ferrites() {
    let (mut a, mut b) = (rt880_app::cw::Track::NEW, ferrite_core_c::cwrx::Track::NEW);
    let mut s = 0x1234_5678u32;
    let mut r = move |n: u32| { s ^= s << 13; s ^= s >> 17; s ^= s << 5; s % n };
    let (mut now, mut open, mut ends) = (0, false, 0);
    for _ in 0..200_000 {
        now += [10, 100, 900, 5_000, 31_000][r(1000).min(996).saturating_sub(992) as usize];
        if r(20) == 0 {
            open = !open;
        }
        if r(3) == 0 {
            let c = b"EISHTA05/  "[r(11) as usize];
            a.char(c, now);
            b.char(c, now);
        }
        let ((da, ga), (db, gb)) = (a.tick(now, open), b.tick(now, open));
        assert_eq!((da, ga), (db.is_some(), gb));
        assert_eq!(a.text.as_bytes(), b.heard.text().as_bytes());
        ends += da as u32;
    }
    assert!(ends > 100, "{ends}");
}

/// DEC-24: a capcode's name in its place, in the popup, on the card, in the list and on the page's own screen, also for pages logged
/// before it had one; its pages with nothing to read are shown; Named only (0 4 2 6) keeps the named ones' alone.
#[test]
fn a_named_capcode() {
    use ferrite_app_c::pager::PagerName;
    let _t = drawing();
    let mut r = Radio::new();
    r.app.set_value(Item::Pocsag, 1);
    r.run(4000);
    r.page(1_234_567, 3, "BEFORE IT HAD A NAME");
    r.app.store_mut().put_pager_name(5, PagerName::check(1_234_567, b"Fire hall 3").ok()).unwrap();
    r.run(4000);
    r.page(1_234_567, 3, "CALL BASE");
    r.says(&["Pager Fire hall 3", "CALL BASE"]);
    r.page(1_234_567, 0, "");
    r.page(1_234_568, 0, "");
    assert_eq!(r.log().len(), 3, "a tone for the named one alone");
    r.run(4000);
    r.home();
    r.tap(Key::Exit);
    r.tap(Key::Exit); // C, the large card
    r.says(&["3 pages", "Every capcode"]);
    assert!(r.all_words().iter().any(|s| s.starts_with("Fire hall 3 \u{b7} ")), "the card");
    r.menu("0421");
    let w = r.all_words();
    assert_eq!(w.iter().filter(|s| *s == "Fire hall 3").count(), 3, "each of its pages: {w:?}");
    assert!(!w.iter().any(|s| s.contains("1234567")));
    r.tap(Key::Menu);
    r.says(&["Fire hall 3", "Capcode", "1234567"]);
    // a long one is whole under the four rows
    let long = "LONG ".repeat(48);
    r.page(1_234_567, 1, long.trim());
    r.menu("0421");
    r.tap(Key::Menu);
    let w = r.all_words();
    assert_eq!(w.iter().map(|s| s.matches("LONG").count()).sum::<usize>(), 48, "{w:?}");
    // 0 4 2 6
    r.menu("0426");
    assert_eq!(r.app.screen(), Screen::Edit(Item::Named));
    r.tap(Key::Up);
    r.tap(Key::Menu);
    assert_eq!(r.app.value(Item::Named), 1);
    let n = r.log().len();
    r.page(1_234_568, 3, "NOT NAMED");
    assert_eq!(r.log().len(), n);
    r.home();
    r.says(&["Named capcodes"]);
    r.page(1_234_567, 3, "NAMED");
    assert_eq!(r.log().len(), n + 1);
    // the filter goes first
    r.menu("0424");
    r.typed("1234568");
    r.tap(Key::Menu);
    r.page(1_234_568, 3, "FILTERED, NOT NAMED");
    r.page(1_234_567, 3, "NAMED, NOT FILTERED");
    assert_eq!((r.log().len(), r.log()[0].1), (n + 2, 1_234_568));
    r.restart();
    assert_eq!((r.app.value(Item::Named), r.app.store().pager_name(5).unwrap().name.as_bytes()), (1, &b"Fire hall 3"[..]));
}

/// DEC-25: a repeater's ID on its slot's card, logged once it has ended, and not again within half an hour.
#[test]
fn morse_goes_on_the_card_and_into_the_log() {
    let _t = drawing();
    let mut r = Radio::new();
    r.app.set_value(Item::CwRx, 1);
    let f = r.app.slot(0).f;
    r.morse(0, "DE Q0ABC");
    r.says(&["CW DE Q0ABC"]);
    assert!(r.log().is_empty(), "not ended yet");
    r.run(5000);
    assert_eq!(r.log(), [(CW, 0, "DE Q0ABC".into())]);
    r.run(26_000);
    assert!(!r.all_words().iter().any(|s| s.starts_with("CW ")), "gone after 30 s");
    r.morse(0, "DE Q0ABC");
    r.run(9_000);
    r.morse(0, "TT E 5");
    r.run(9_000);
    assert_eq!(r.log().len(), 1, "the same again, and no callsign");
    r.morse(1, "Q0XYZ");
    r.run(9_000);
    assert_eq!((r.log().len(), r.log()[0].2.as_str()), (2, "Q0XYZ"), "another slot");
    r.morse(0, "DE Q0ABC");
    r.run(1_800_000);
    r.morse(0, "DE Q0ABC");
    r.run(9_000);
    assert_eq!(r.log().len(), 4, "half an hour later, and after another");
    r.menu("041");
    r.says(&["Q0ABC", "Q0XYZ"]);
    r.tap(Key::Menu);
    r.says(&["CW ID", "DE Q0ABC", std::str::from_utf8(ferrite_ui_c::widgets::freq3(f).as_bytes()).unwrap()]);
}

// ---- ACARS (0 3 8) ----

use ferrite_app_c::acars::{sample::FRAMES, AcarsLive, FREQS};
use ferrite_core_c::acars::{data_kind, encode, label, label_text, DataKind, Fields, Msg, GAP, NAK};

const FREQ: u32 = FREQS[0];

fn frame(f: &Fields, bad: bool) -> Vec<u8> {
    let mut b = [0u8; 256];
    let n = encode(f, &mut b);
    b[n - 3] ^= if bad { 0x5A } else { 0 };
    b[..n - 1].to_vec()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A message page's Check, and where the words after it begin (its value goes over two lines when it has the parity in it, the
/// second drawn first).
fn checked(w: &[String]) -> (String, usize) {
    let at = w.iter().position(|s| s == "Check").unwrap() + 1;
    let two = w[at].starts_with("mode ");
    (w[at + two as usize].clone(), at + 1 + two as usize)
}

/// What Ferrite says a message is: its label's meaning, or a data report's kind.
fn means(m: &Msg, t: &[u8]) -> String {
    match data_kind(m.label, t) {
        Some(DataKind::Named(n)) => n.into(),
        Some(DataKind::Sub(s)) => format!("data (#{})", text(&s)),
        None => label(m.label).meaning.into(),
    }
}

/// A message's row as Ferrite's list has it: the tag, the title, the line under it, its right end.
fn row_of(m: &Msg, t: &[u8]) -> [String; 4] {
    let (flight, reg) = (text(m.flight()), text(m.reg()));
    let mut sub = if !m.crc_ok() { "CRC bad \u{b7} ".to_string() } else { String::new() };
    sub += &match () {
        _ if m.is_data() => format!("{} \u{b7} {} chars", means(m, t), m.text_len()),
        _ if !t.is_empty() => text(&t[..t.len().min(48)]).replace('\n', " "),
        _ if flight.is_empty() => format!("{}{}", if m.up() { "from ground \u{b7} " } else { "" }, means(m, t)),
        _ => format!("{} \u{b7} {reg}", &flight[..2]),
    };
    let n = if m.repeats > 0 { format!("{}x ", m.repeats + 1) } else { String::new() };
    [label(m.label).tag.into(), if flight.is_empty() { reg } else { flight }, sub, n + &text(&label_text(m.label))]
}

impl Radio {
    fn acars(&mut self, f: &[u8]) {
        self.app.decoded(Kind::Acars, f);
        self.run(20);
    }

    /// The rows drawn: everything between the header and the hints.
    fn rows(&mut self) -> Vec<String> {
        let w = self.all_words();
        let at = w.iter().position(|s| ["listening", "receiving", "scanning", "not listening", "not airband"].contains(&&s[..])).unwrap() + 1;
        let end = w.iter().rposition(|s| s == "MENU").unwrap();
        w[at..end].to_vec()
    }
}

/// The words of a row are cut to their room: `have` is `want`, or its start.
fn fits(have: &str, want: &str) -> bool {
    have == want || !have.is_empty() && want.starts_with(have.trim_end_matches(['.', '\u{85}']).trim_end())
}

/// 0 3 8: nothing of it runs until its screen is open; then the receiver is on the frequency shown, in AM; # the next one, the
/// active slot's last; APRS mode and the pager keep the decoder; it all ends with the screen.
#[test]
fn acars_listens_while_its_screen_is_open() {
    let _t = drawing();
    let mut r = Radio::new();
    assert_eq!((r.app.acars_rx(), r.app.decoder()), (None, Kind::Off));
    r.menu("038");
    assert_eq!((r.app.screen(), r.app.acars_rx(), r.app.decoder()), (Screen::Acars, Some(FREQ), Kind::Acars));
    r.says(&["ACARS", "131.550 AM \u{b7} 0 msgs", "listening", "No messages yet"]);
    r.live.scope.open = true;
    r.run(20);
    assert!(r.words().iter().any(|s| s == "receiving"));
    r.live.scope.open = false;
    for f in &FREQS[1..] {
        r.tap(Key::Hash);
        assert_eq!(r.app.acars_rx(), Some(*f));
    }
    r.tap(Key::Hash);
    r.says(&["Slot A 145.500 \u{b7} 0", "not airband"]);
    assert_eq!(r.app.acars_rx(), Some(14_550_000), "Ferrite listens there all the same");
    r.tap(Key::Hash);
    r.tap(Key::Hash);
    r.says(&["131.725 AM \u{b7} 0 msgs"]);
    r.app.set_value(Item::Pocsag, 1);
    r.run(20);
    assert_eq!(r.app.decoder(), Kind::Pages);
    r.says(&["not listening"]);
    r.app.set_value(Item::Pocsag, 0);
    r.app.set_value(Item::CwRx, 1);
    r.run(20);
    assert_eq!(r.app.decoder(), Kind::Acars, "before CW");
    // a frame when the screen has gone is nobody's
    r.home();
    assert_eq!((r.app.acars_rx(), r.app.decoder()), (None, Kind::Cw));
    r.acars(&frame(&FRAMES[2].1, false));
    r.restart();
    r.menu("038");
    r.says(&["131.725 AM \u{b7} 0 msgs"]);
}

/// Ferrite's sample traffic: the same rows as its list's, and each message's page what Ferrite's has.
#[test]
fn acars_rows_and_pages_are_ferrites() {
    let _t = drawing();
    let mut r = Radio::new();
    let theirs = AcarsLive::new();
    r.menu("038");
    let mut order: Vec<_> = FRAMES.iter().collect();
    order.sort_by_key(|f| std::cmp::Reverse(f.0));
    let t0 = r.now;
    for (ago, f, bad) in order {
        r.run(t0 + (600 - *ago as u32) * 1000 - r.now);
        let b = frame(f, *bad);
        r.acars(&b);
        theirs.frame(&b, FREQ, r.now / 1000).unwrap();
    }
    theirs.tick(r.now / 1000);
    assert_eq!((r.app.acars_rows(), theirs.len()), (11, 11));
    let mut t = [0u8; 1760];
    let msgs: Vec<(Msg, Vec<u8>)> = (0..11).map(|i| theirs.get(i, &mut t).map(|(m, n)| (m, t[..n].to_vec())).unwrap()).collect();
    r.says(&["131.550 AM \u{b7} 11 msgs"]);
    let check = |rows: Vec<String>, from: usize| {
        let mut h = rows.iter();
        for (m, t) in &msgs[from..from + 8] {
            let [tag, title, sub, right] = row_of(m, t);
            // (drawn in this order: the tag, the time, the title (a squitter has none), the right end, the line)
            assert_eq!(h.next(), Some(&tag), "{rows:?}");
            h.next();
            assert!(title.is_empty() || h.next() == Some(&title), "{title}: {rows:?}");
            assert_eq!(h.next(), Some(&right), "{rows:?}");
            assert!(fits(h.next().unwrap(), &sub), "{rows:?} for {sub}");
        }
        assert_eq!(h.next(), None);
    };
    check(r.rows(), 0);
    (0..10).for_each(|_| r.tap(Key::Down));
    check(r.rows(), 3);
    r.tap(Key::Down);
    // every page
    r.tap(Key::Menu);
    for (i, (m, t)) in msgs.iter().enumerate() {
        assert_eq!(r.app.screen(), Screen::AcarsMsg);
        let w = r.all_words();
        let has = |s: &str| assert!(w.iter().any(|x| fits(x, s)), "{i}: {s} in {w:?}");
        has(&format!("{} \u{b7} {}", text(&label_text(m.label)), means(m, t)));
        has(&format!("{} \u{b7} block {}", if m.up() { "ground" } else { "aircraft" }, m.block as char));
        has(&match m.ack {
            NAK => format!("CRC {} \u{b7} mode 2", if m.crc_ok() { "ok" } else { "bad" }),
            a => format!("CRC ok \u{b7} mode 2 \u{b7} ack {}", a as char),
        });
        if m.blocks > 1 {
            has(&format!("M01A \u{b7} {} blocks", m.blocks));
        }
        if m.label == *b"SQ" {
            ["CYVR", "YVR \u{b7} CYVR", "Airport"].iter().for_each(|s| has(s));
        } else if m.flight().is_empty() {
            has(&text(m.reg()));
        } else {
            [text(m.flight()), text(m.reg()), format!("{} (not in the table)", text(&m.flight()[..2]))].iter().for_each(|s| has(s));
        }
        let all = w.concat().replace(' ', "");
        assert!(all.contains(&if t.is_empty() { "Notext".into() } else { text(t).replace(' ', "") }), "{i}: {all}");
        r.tap(Key::Down);
    }
    assert_eq!(r.app.screen(), Screen::AcarsMsg, "round to the newest");
    r.says(&["C-FJZS"]);
    r.tap(Key::Exit);
    // ACARS-4.2: * those with text
    r.tap(Key::Star);
    r.says(&[&format!("131.550 AM \u{b7} {} text", msgs.iter().filter(|(m, _)| m.has_text() && !m.is_data()).count())]);
}

/// ACARS-2.3, 2.4, 4.1: blocks joined, copies dropped, repeats counted, bad ones left alone: 300 times a dozen made-up frames,
/// the messages the same as Ferrite's own log makes of them.
#[test]
fn acars_messages_are_joined_as_ferrites() {
    let _t = drawing();
    let mut seed = 77u32;
    let mut rnd = move |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) % n
    };
    let (mut joined, mut again, mut gaps) = (0, 0, 0);
    let spi = Spi(Rc::new(RefCell::new((vec![0xFF; 4 << 20], None))));
    for round in 0..300 {
        let mut r = Radio::on(spi.clone());
        r.app.set_value(Item::MenuTime, 0);
        r.menu("038");
        let theirs = AcarsLive::new();
        let mut sent: Vec<(Vec<u8>, u32)> = Vec::new();
        // two that send texts of several blocks, up and down, and one without text
        let mut next = [(b'A', 0u8); 2];
        for _ in 0..12 {
            r.run((1 + rnd(13)) * 1000);
            let old = sent.iter().rev().take(4).find(|s| r.now / 1000 - s.1 < 55).map(|s| s.0.clone());
            let b = match rnd(6) {
                // (now and then the copy is damaged, in its text or its check: ACARS-2.6)
                0 if old.is_some() => {
                    let mut b = old.unwrap();
                    let n = b.len() - 1;
                    match rnd(4) {
                        0 => b[n - 1] ^= 0x5A,
                        1 => (0..1 + rnd(3) as usize).for_each(|k| b[n - 5 - k] ^= 1),
                        _ => {}
                    }
                    b
                }
                1 | 2 => frame(&Fields { mode: b'2', reg: b"QA-XYZ", ack: NAK, label: *b"Q0", block: b'0' + rnd(10) as u8, msgno: &[b'S', b'0' + rnd(10) as u8, b'1', b'A'], flight: b"QQ0001", ..Default::default() }, rnd(9) == 0),
                _ => {
                    let who = rnd(2) as usize;
                    let (more, n) = (rnd(2) == 0, &mut next[who]);
                    let body = format!("{} PART {} OF IT\r\nAND MORE", round, rnd(1000));
                    let no = [b'M', b'0', b'0' + n.1 % 10, n.0];
                    let up = who == 1;
                    let f = Fields { mode: b'2', reg: if up { b"QA-UP" } else { b"QA-DN" }, ack: NAK, label: *b"H1", block: if up { b'A' + rnd(26) as u8 } else { b'0' + rnd(10) as u8 }, msgno: if up { b"" } else { &no }, flight: if up { b"" } else { b"QQ0777" }, text: body.as_bytes(), more };
                    // (Ferrite puts two messages together at a time, this radio any number: so an aircraft's last block isn't damaged,
                    // which would leave its message open beside the next)
                    let b = frame(&f, rnd(9) == 0 && (up || more || n.0 == b'A'));
                    // the next block's letter, now and then one skipped
                    *n = if more { (n.0 + 1 + (rnd(8) == 0) as u8, n.1) } else { (b'A', n.1 + 1) };
                    b
                }
            };
            sent.push((b.clone(), r.now / 1000));
            theirs.frame(&b, FREQ, r.now / 1000).unwrap();
            r.acars(&b);
        }
        r.run(31_000);
        theirs.tick(r.now / 1000);
        // (Ferrite lists a message when it has ended, this radio when it begins: the same ones, in another order)
        let mut t = [0u8; 1760];
        let mut want: Vec<Vec<String>> = (0..theirs.len())
            .map(|i| {
                let (m, n) = theirs.get(i, &mut t).unwrap();
                (joined, again, gaps) = (joined + (m.blocks > 1) as u32, again + (m.repeats > 0) as u32, gaps + (m.flags & GAP != 0) as u32);
                let no = text(ferrite_core_c::acars::field(&m.msgno));
                let state = if !m.crc_ok() { "CRC bad" } else if m.flags & GAP != 0 { "blocks missing" } else { "CRC ok" };
                vec![
                    text(m.reg()),
                    format!("{} \u{b7} block {}", if m.up() { "ground" } else { "aircraft" }, m.block as char),
                    if no.is_empty() { "-".into() } else { no } + &if m.blocks > 1 { format!(" \u{b7} {} blocks", m.blocks) } else { String::new() },
                    if m.repeats > 0 { format!("{}x", m.repeats + 1) } else { String::new() },
                    state.into(),
                    text(&t[..n]).replace([' ', '\n'], ""),
                ]
            })
            .collect();
        r.run(100);
        let mut have: Vec<Vec<String>> = Vec::new();
        r.home();
        r.menu("038");
        assert_eq!(r.app.acars_rows(), want.len(), "round {round}");
        r.tap(Key::Menu);
        for _ in 0..want.len() {
            // the text's lines, all of them scrolled through
            let (mut w, mut lines) = (r.all_words(), Vec::new());
            let val = |w: &[String], name: &str| w[w.iter().position(|s| s == name).unwrap() + 1].clone();
            let (from, no, heard, check) = (val(&w, "From"), val(&w, "Message"), val(&w, "Heard"), checked(&w).0);
            let reg = w.iter().find(|s| s.starts_with("QA-")).unwrap().clone();
            let sel = r.app.sel();
            loop {
                let at = checked(&w).1;
                let end = w.iter().rposition(|s| s == "Next").unwrap(); // (the hints: the arrows are drawn)
                let now: Vec<String> = w[at..end].to_vec();
                if lines.is_empty() { lines = now } else { lines.push(now.last().unwrap().clone()) }
                r.tap(Key::Down);
                if r.app.sel() != sel || want.len() == 1 && r.app.sel() == sel && !scrolled(&mut r, &w) {
                    break;
                }
                w = r.all_words();
            }
            let body = lines.concat().replace(' ', "");
            let x = heard.rsplit(" \u{b7} ").next().unwrap();
            have.push(vec![reg, from, no, if x.ends_with('x') { x.into() } else { String::new() }, check.split(" \u{b7} ").next().unwrap().into(), if body == "Notext" { String::new() } else { body }]);
        }
        want.sort();
        have.sort();
        assert_eq!(have, want, "round {round}");
        r.app.unmount();
    }
    println!("{joined} messages of several blocks, {again} rows of repeats, {gaps} with blocks missing");
    assert!(joined > 200 && again > 50 && gaps > 100);
}

/// ACARS-2.6 (ferrite#853): an aircraft's block heard twice, once or both times damaged: one row, the better one's, whichever
/// came first. Another message number, one after a minute and a ground station's are rows of their own.
#[test]
fn acars_bad_copies_make_one_row() {
    let _t = drawing();
    let down = Fields { mode: b'2', reg: b"QA-XYZ", ack: NAK, label: *b"10", block: b'3', msgno: b"M01A", flight: b"QQ0001", text: b"POSITION AND WEATHER", more: false };
    let damaged = |f: &Fields, n: usize| {
        let mut b = frame(f, false);
        (30..30 + n).for_each(|i| b[i] ^= 1);
        b
    };
    let good = frame(&down, false);
    let check = |r: &mut Radio| {
        r.tap(Key::Menu);
        let w = r.all_words();
        r.tap(Key::Exit);
        checked(&w).0
    };
    let on = || {
        let mut r = Radio::on(Spi(Rc::new(RefCell::new((vec![0xFF; 4 << 20], None)))));
        r.menu("038");
        r
    };
    let mut r = on();
    r.acars(&damaged(&down, 3));
    assert!(check(&mut r).starts_with("CRC bad"));
    r.acars(&good);
    assert_eq!(r.app.acars_rows(), 1);
    assert!(check(&mut r).starts_with("CRC ok"));
    r.acars(&damaged(&down, 1));
    assert_eq!(r.app.acars_rows(), 1);
    assert!(check(&mut r).starts_with("CRC ok"), "the good one stays");
    // two bad ones: the one with fewer wrong characters
    for (a, b) in [(3, 1), (1, 3)] {
        let mut r = on();
        r.acars(&damaged(&down, a));
        let one = r.all_words();
        r.acars(&damaged(&down, b));
        assert_eq!((r.app.acars_rows(), r.all_words() == one), (1, a == 1), "{a} {b}");
    }
    // not copies
    let mut r = on();
    r.acars(&damaged(&down, 1));
    r.acars(&damaged(&Fields { msgno: b"M02A", ..down }, 1));
    r.run(61_000);
    r.acars(&damaged(&down, 3));
    assert_eq!(r.app.acars_rows(), 3);
    let up = Fields { block: b'A', msgno: b"", flight: b"", text: b"UPLINK FOR THE FLIGHT DECK", ..down };
    let mut r = on();
    (1..3).for_each(|n| r.acars(&damaged(&up, n)));
    assert_eq!(r.app.acars_rows(), 2);
}

/// Whether ▼ scrolled the page (a single message goes round to itself).
fn scrolled(r: &mut Radio, was: &[String]) -> bool {
    r.all_words() != was
}

/// A frame of made-up aircraft `k`.
fn plain(k: u32) -> Vec<u8> {
    let (reg, fl, t) = (format!("QA-{:03}", k % 1000), format!("QQ{:04}", k % 10_000), format!("MESSAGE {k}"));
    frame(&Fields { mode: b'2', reg: reg.as_bytes(), ack: NAK, label: *b"10", block: b'0' + (k % 10) as u8, msgno: b"M01A", flight: fl.as_bytes(), text: t.as_bytes(), more: false }, false)
}

/// ACARS-12: 2.5 s a frequency, 4 s after a frame, up to 15 s of a signal; it waits while a message is read, SIDE2 or # ends it,
/// and so does leaving.
#[test]
fn acars_scans_as_ferrites() {
    let _t = drawing();
    let mut r = Radio::new();
    r.menu("038");
    r.tap(Key::Hash);
    r.tap(Key::Side2);
    r.says(&["131.550 AM \u{b7} 0 msgs", "scanning", "Stop"]);
    let stay = |r: &mut Radio| {
        let (f, t) = (r.app.acars_rx(), r.now);
        while r.app.acars_rx() == f {
            r.run(10);
            assert!(r.now - t < 60_000, "it never left");
        }
        r.now - t
    };
    stay(&mut r);
    for f in FREQS[1..].iter().chain(&FREQS[..2]) {
        assert_eq!(r.app.acars_rx(), Some(*f));
        assert_eq!(stay(&mut r), 2500);
    }
    r.acars(&plain(1));
    assert!((3950..4050).contains(&stay(&mut r)));
    r.live.scope.open = true;
    assert!((17_450..17_550).contains(&stay(&mut r)), "a carrier that never ends: 15 s, then the usual wait");
    r.live.scope.open = false;
    r.tap(Key::Menu);
    let f = r.app.acars_rx();
    r.run(20_000);
    assert_eq!((r.app.screen(), r.app.acars_rx()), (Screen::AcarsMsg, f), "it waits");
    r.tap(Key::Exit);
    r.tap(Key::Side2);
    r.says(&["131.725 AM \u{b7} 1 msg", "listening", "Scan"]);
    r.tap(Key::Side2);
    r.tap(Key::Hash);
    r.says(&["130.025 AM \u{b7} 1 msg", "listening"]);
    r.tap(Key::Side2);
    r.menu("038");
    r.says(&["130.025 AM \u{b7} 1 msg", "listening"]);
}

/// The cursor stays on its message, and an open page on its own, while others come, repeat and go.
#[test]
fn acars_cursor_follows_its_message() {
    let _t = drawing();
    let mut r = Radio::new();
    r.menu("038");
    (0..12).for_each(|k| r.acars(&plain(k)));
    assert_eq!(r.app.sel(), 0, "on the newest: it stays there");
    (0..9).for_each(|_| r.tap(Key::Down));
    r.tap(Key::Menu);
    r.says(&["QQ0002", "MESSAGE 2"]);
    (12..15).for_each(|k| r.acars(&plain(k)));
    r.says(&["QQ0002", "MESSAGE 2"]);
    r.tap(Key::Exit);
    assert_eq!(r.app.sel(), 12);
    assert!(r.rows().iter().any(|s| s == "QQ0002"));
    // one without text, and the same of it again: it moves to the front, the cursor doesn't
    let still = |k: u8| frame(&Fields { mode: b'2', reg: b"QA-TST", ack: NAK, label: *b"Q0", block: b'0' + k, msgno: &[b'S', b'0', b'0' + k, b'A'], flight: b"QQ9999", ..Default::default() }, false);
    r.acars(&still(1));
    r.acars(&plain(20));
    assert_eq!(r.app.sel(), 14);
    r.acars(&still(2));
    assert_eq!((r.app.sel(), r.app.acars_rows()), (14, 17));
    r.tap(Key::Menu);
    r.says(&["QQ0002"]);
    r.tap(Key::Exit);
    (0..14).for_each(|_| r.tap(Key::Up));
    assert_eq!(r.app.sel(), 0);
    r.tap(Key::Down);
    r.tap(Key::Menu);
    r.says(&["QQ0020"]);
    r.tap(Key::Exit);
    r.tap(Key::Up);
    r.tap(Key::Menu);
    r.says(&["QQ9999", "S02A", "No text"]);
    r.acars(&still(3));
    r.says(&["QQ9999", "S03A"]);
    r.tap(Key::Exit);
    // the log's sectors go round: never fewer than 16, the cursor always on one that is there
    (0..30).for_each(|_| r.tap(Key::Up));
    for k in 100..200 {
        r.acars(&plain(k));
        assert!(r.app.acars_rows() >= 15 && (r.app.sel() as usize) < r.app.acars_rows(), "{k}: {} of {}", r.app.sel(), r.app.acars_rows());
        r.all_words();
    }
}

/// Whatever comes as a frame: nothing breaks, and nothing that isn't one is listed.
#[test]
fn acars_takes_any_bytes() {
    let _t = drawing();
    let mut r = Radio::new();
    r.menu("038");
    let whole = plain(5);
    // every shorter one, one byte at a time
    (0..whole.len()).for_each(|n| r.acars(&whole[..n]));
    assert_eq!(r.app.acars_rows(), 0, "cut short");
    let mut seed = 5u32;
    let mut rnd = move || {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        seed >> 16
    };
    for k in 0..4000 {
        let n = rnd() as usize % 300;
        let mut b: Vec<u8> = (0..n).map(|_| rnd() as u8).collect();
        match k % 4 {
            0 if n > 12 => b[12] = 0x02,
            1 if n > 12 => b[12] = 0x83,
            2 => {
                b = plain(rnd());
                let i = rnd() as usize % b.len();
                b[i] = rnd() as u8;
            }
            _ => {}
        }
        let shape = b.len() >= 15 && ferrite_core_c::acars::parse(&b).is_ok();
        let was = r.app.acars_rows();
        r.acars(&b);
        assert!(shape || r.app.acars_rows() == was, "{b:02x?}");
        if k % 16 == 0 {
            r.tap([Key::Menu, Key::Down, Key::Exit, Key::Up, Key::Star][rnd() as usize % 5]);
            if r.app.screen() != Screen::AcarsMsg && r.app.screen() != Screen::Acars {
                r.menu("038");
            }
            r.all_words();
        }
    }
}

/// The decoders' log with both in it: the pages' texts and the messages don't get in each other's way, and the power cut at any
/// write of a message leaves the pages that are there readable and the next message listed.
#[test]
fn acars_beside_the_pages() {
    let mut r = Radio::new();
    r.app.set_value(Item::Popups, 0);
    let long = |k: u32| format!("PAGE {k} ").repeat(30)[..200].to_string();
    for n in 0..60u32 {
        r.app.set_value(Item::Pocsag, 1);
        r.run(20);
        r.page(n + 1, 0, &long(n));
        r.app.set_value(Item::Pocsag, 0);
        r.run(20);
        r.menu("038");
        r.acars(&plain(3 * n));
        r.spi.0.borrow_mut().1 = Some(n % 6);
        r.acars(&plain(3 * n + 1));
        r.spi.0.borrow_mut().1 = None;
        r.restart();
        r.app.set_value(Item::Popups, 0);
        let l = r.log();
        assert_eq!((l[0].1, &l[0].2), (n + 1, &long(n)), "cut {n}: the page before it");
        r.menu("038");
        assert_eq!(r.app.acars_rows(), 0, "since the start");
        r.acars(&plain(3 * n + 2));
        assert_eq!(r.app.acars_rows(), 1, "after cut {n}");
        r.home();
    }
}
