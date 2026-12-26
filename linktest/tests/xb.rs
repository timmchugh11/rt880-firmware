//! The crossband repeater (rt880_app::xb, xbrun, xbkey; docs/CROSSBAND.md) with the made-up second chip (xbfake): what is on
//! the air, and what stops it. Nothing of it runs on the radio: the first test.
use ferrite_app_c::settings::Settings;
use ferrite_core_c::msg::XbCfg;
use rt880_app::model::{Item, TX_A2_ENABLED, XB_TX_ENABLED, XB_TX_FIRST};
use rt880_app::xbfake::{Air, Pair, Signal};
use rt880_app::xbkey::{self, key_up, may, unkey, Out, Regs, Step};
use rt880_app::{App, Cmd, Ev, Key, Live, Screen};

const VHF: u32 = 14_550_000;
const UHF: u32 = 43_350_000;
const NEAR: i16 = -80;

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

/// A radio with slot A on 2 m and B on 70 cm, in the UK, on the repeater's start page.
struct Radio {
    app: App,
    pair: Pair,
    ms: u32,
    live: Live,
    /// What the app asked the radio side for, and whether BK-B was still on the air then.
    cmds: Vec<(Cmd, bool)>,
    /// The time on the air, ms.
    aired: u32,
}

impl Radio {
    fn new(c: XbCfg) -> Radio {
        let mut app = App::new();
        app.xb_allow();
        app.set_all(&with(c));
        let mut r = Radio { app, pair: Pair::new(), ms: 0, live: Live { minutes: 0xFFFF, battery_pct: 80, ..Live::new() }, cmds: vec![], aired: 0 };
        r.run(2_000);
        r.app.set_value(Item::Region, 3);
        for (s, f) in [(0, VHF), (1, UHF), (2, 44_600_625)] {
            while r.app.active() != s {
                r.tap(Key::Exit);
            }
            r.app.set_freq(s, f);
            for it in [Item::Mode, Item::Tones, Item::Offset] {
                r.app.set_value(it, 0);
            }
        }
        r.tap(Key::Exit);
        r.tap(Key::Menu);
        for d in [0, 3, 4] {
            r.tap(Key::Digit(d));
        }
        assert_eq!(r.app.screen(), Screen::Crossband);
        r
    }

    /// As the radio's main loop has it: the repeater before the app's own commands.
    fn pass(&mut self) {
        self.ms += 10;
        self.pair.at(self.ms);
        self.app.xb_step(self.ms, &mut self.pair);
        self.app.tick(self.ms, &self.live);
        while let Some(c) = self.app.pop_cmd() {
            self.cmds.push((c, !self.pair.quiet()));
        }
        self.aired += if self.pair.air().is_some() { 10 } else { 0 };
        assert_eq!(self.pair.bad, None, "at {} ms", self.ms);
        assert!(self.pair.air().is_none() || self.app.xb_on(), "on the air with no repeater");
    }

    fn run(&mut self, ms: u32) {
        (0..ms / 10).for_each(|_| self.pass());
    }

    /// Until `f`; how long it took.
    fn until(&mut self, most: u32, f: impl Fn(&Radio) -> bool) -> u32 {
        let t = self.ms;
        while !f(self) {
            assert!(self.ms - t < most, "still not after {most} ms");
            self.pass();
        }
        self.ms - t
    }

    fn tap(&mut self, k: Key) {
        for e in [Ev::Down(k), Ev::Short(k), Ev::Up(k)] {
            self.app.key(e);
        }
    }

    fn hears(&mut self, f: u32, tone: u16) {
        self.pair.world[0] = Some(Signal { f, tone, dbm: NEAR });
    }

    fn nothing(&mut self) {
        self.pair.world = [None; 4];
    }

    fn start(&mut self) {
        self.tap(Key::Hash);
        assert_eq!((self.app.screen(), self.app.xb_on()), (Screen::Repeat, true));
        self.run(500);
        assert!(self.pair.started && self.pair.quiet());
    }

    /// A pass from side 1's signal, under way.
    fn passing(c: XbCfg) -> Radio {
        let mut r = Radio::new(c);
        r.start();
        r.hears(VHF, 0);
        r.until(500, |r| r.pair.air().is_some());
        r.run(300);
        r
    }

    fn words(&mut self) -> Vec<String> {
        let mut w = Words(vec![]);
        self.app.render(&mut w);
        w.0.retain(|s| !s.is_empty());
        w.0
    }

    /// Drawn now (what has changed since the last time, on the running page).
    fn says(&mut self, all: &[&str]) -> bool {
        let w = self.words();
        all.iter().all(|s| w.iter().any(|x| x == s))
    }

    /// It has stopped by itself, everything off, and says why.
    fn stopped(&mut self, why: &str) {
        self.run(20);
        assert!(!self.app.xb_on() && self.pair.quiet(), "{why}");
        assert_ne!(self.app.screen(), Screen::Repeat);
        let w = self.words();
        assert!(w.iter().any(|s| s == "Repeater stopped") && (why.is_empty() || w.iter().any(|s| s == why)), "{w:?}");
    }
}

fn with(c: XbCfg) -> Settings {
    Settings { xb: c, backlight: 0, ..Settings::DEFAULT }
}

const PLAIN: XbCfg = XbCfg { hang_ds: 0, timeout_10s: 3, ..XbCfg::DEFAULT };

fn out(uhf: bool) -> Out {
    Out { f: if uhf { UHF } else { VHF }, narrow: uhf, tone: 0, code: 20, dev: 0x34F0, filter: 0xF50B }
}

/// This firmware has it off, whatever is pressed: # says so, and nothing is written to a chip.
#[test]
fn off_in_this_firmware() {
    assert!(!XB_TX_ENABLED && XB_TX_FIRST && !TX_A2_ENABLED);
    let mut r = Radio::new(PLAIN);
    let mut app = App::new(); // without the tests' own leave
    std::mem::swap(&mut r.app, &mut app);
    r.app.tick(2_000, &r.live);
    r.app.set_value(Item::Region, 3);
    r.app.set_freq(0, VHF);
    r.app.set_freq(1, UHF);
    r.tap(Key::Menu);
    [0, 3, 4].into_iter().for_each(|d| r.tap(Key::Digit(d)));
    assert_eq!(r.app.screen(), Screen::Crossband);
    assert!(r.says(&["Not tried on this radio yet", "Can't start yet"]));
    let writes = r.pair.writes;
    r.tap(Key::Hash);
    assert_eq!((r.app.screen(), r.app.xb_on()), (Screen::Crossband, false));
    assert_eq!(r.words(), ["Not tried on this radio yet"], "the toast, alone on the hint bar");
    r.hears(VHF, 0);
    r.run(5_000);
    assert!(r.pair.writes == writes && r.pair.quiet() && r.cmds.iter().all(|c| !matches!(c.0, Cmd::Tx(_))));
}

/// Every key-up cut short after each of its writes, on each band: nothing is on the air before the last one, then only
/// what was asked for, and the unkey always ends with all of it off. (The model checks every write besides.)
#[test]
fn nothing_on_the_air_before_the_last_write() {
    for uhf in [false, true] {
        let (o, l) = (out(uhf), key_up(&out(uhf)));
        for n in 0..=l.len() {
            let mut p = Pair::new();
            assert_eq!(xbkey::run(&xbkey::START, &mut p), Ok(()));
            p.set(0, 0x33, o.rx());
            for &s in &l[..n] {
                p.step(Some(o), s).unwrap();
                assert!(p.air().is_none() || s == l[l.len() - 1], "on the air at {s:?}");
            }
            assert_eq!(p.air(), (n == l.len()).then_some(Air { chip: 1, f: o.f, code: o.code, audio: true }));
            for s in unkey(o.rx()) {
                p.step(None, s).unwrap(); // (as after a cut: nothing armed)
                assert_eq!(p.air(), None, "the unkey's first write ends it");
                // (the supply is the second to go)
                if s != unkey(o.rx())[0] {
                    assert_eq!(p.reg(0, 0x33), o.rx());
                }
            }
            assert!(p.quiet() || n == 0, "after {n}");
            if n > 0 && n < l.len() - 2 {
                assert_eq!(p.bad, None);
            }
        }
    }
}

/// The guard refusing any one write of a key-up ends it there, everything off.
#[test]
fn a_key_up_that_fails_anywhere_is_off() {
    let mut n = 0;
    for k in 1.. {
        let mut p = Pair::new();
        p.set(0, 0x33, xbkey::RX_V);
        p.refuse = k;
        let done = p.send(out(true), 1000);
        if p.refuse != 0 {
            assert_eq!(done, Ok(()));
            break;
        }
        assert_eq!(done, Err("refused by the guard"), "write {k}");
        assert!(p.quiet() && p.bad.is_none(), "write {k}: {:?}", p.bad);
        n += 1;
    }
    assert!(n > 20, "{n}");
    let mut p = Pair::new();
    p.deaf = true;
    assert_eq!(p.send(out(true), 1000), Err("second chip didn't tune"));
    assert!(p.quiet() && p.bad.is_none());
    // before the PA had its supply
    assert!(key_up(&out(true)).iter().position(|s| matches!(s, Step::Same(..))) < key_up(&out(true)).iter().position(|s| matches!(s, Step::Set(0, 0x33, _))));
}

/// The guard's rule, over every value: with no key-up under way nothing it lets through can put BK-B on the air or give a PA
/// its supply; with one, only the lists' own; and the unkey always passes.
#[test]
fn the_guard() {
    for v in 0..=u16::MAX {
        assert!(!may(0, 0x33, v, false, 63));
        assert_eq!(may(1, 0x30, v, false, 63), v == 0);
        assert_eq!(may(1, 0x33, v, false, 63), v == 0);
        assert_eq!(may(1, 0x36, v, false, 63), v == 0 || v == 0x007F);
        assert!(!may(1, 0x51, v, false, 63) || v & 0x8000 == 0);
        assert!(!may(1, 0x00, v, true, 63), "never a reset");
        assert_eq!(may(0, 0x33, v, true, 63), v == 0x14 || v == 0x28);
        // never its receiver
        assert!(!may(1, 0x30, v, true, 63) || v & 1 == 0);
        // no more than the calibration's code
        assert!(!may(1, 0x36, v, true, 20) || v >> 10 <= 20 || v == 0);
        for reg in (0..=0x7F).filter(|r| *r != 0x33) {
            assert!(!may(0, reg, v, true, 63), "BK-A's others go by its own rule");
        }
    }
    for uhf in [false, true] {
        for s in unkey(out(uhf).rx()) {
            if let Step::Set(1, reg, v) = s {
                assert!(may(1, reg, v, false, 0), "{s:?}");
            }
        }
        for s in key_up(&out(uhf)) {
            if let Step::Set(chip, reg, v) = s {
                assert!(may(chip, reg, v, true, 20), "{s:?}");
            }
        }
    }
}

/// Side 1's signal goes out on side 2's frequency with side 2's tone, and the other way; BK-A receives throughout (the
/// model's check); the hang time keeps it on with the audio off.
#[test]
fn both_ways() {
    let mut r = Radio::new(XbCfg { hang_ds: 10, ..PLAIN });
    r.start();
    for (from, to, state) in [(VHF, UHF, 1), (UHF, VHF, 2)] {
        r.hears(from, 0);
        let t = r.until(600, |r| r.pair.air().is_some());
        assert!(t <= 450, "{t}");
        assert_eq!(r.pair.air(), Some(Air { chip: 1, f: to, code: 20, audio: true }));
        assert_eq!((r.app.xb_live().unwrap().state, r.pair.tone), (state, 0));
        r.run(3_000);
        // gone: 0.1 s, then the hang time with nothing heard, and off
        r.nothing();
        assert_eq!(r.until(300, |r| r.pair.air().is_some_and(|a| !a.audio)), 100);
        // back inside it: the same pass
        r.hears(from, 0);
        r.until(50, |r| r.pair.air().is_some_and(|a| a.audio));
        r.nothing();
        let t = r.until(1_500, |r| r.pair.quiet());
        assert!((1_100..=1_130).contains(&t), "{t}");
        r.run(1_000);
    }
    assert_eq!((r.pair.keyed, r.app.xb_live().unwrap().passes), (2, 2));
    assert!(r.app.xb_on());
}

/// XB-5's tone gate: a side's receive tone opens it, no other; without the gate the carrier does. What goes out has the other side's.
#[test]
fn the_tone_gate() {
    for gate in [true, false] {
        let mut r = Radio::new(XbCfg { flags: if gate { XbCfg::TONE_GATE } else { 0 }, ..PLAIN });
        // (a slot's tone, from the settings' own page)
        r.tap(Key::Exit);
        while r.app.screen() != Screen::Home {
            r.tap(Key::Exit);
        }
        r.app.set_value(Item::Tones, 9);
        let t = r.app.slot(0).heard_tone();
        assert_ne!(t, 0);
        r.tap(Key::Menu);
        [0, 3, 4].into_iter().for_each(|d| r.tap(Key::Digit(d)));
        r.start();
        for (tone, opens) in [(0, false), (t + 1, false), (t, true)] {
            r.hears(VHF, tone);
            r.run(1_500);
            assert_eq!(r.pair.air().is_some(), opens || !gate, "gate {gate}, tone {tone}");
            r.nothing();
            r.run(1_000);
            assert!(r.pair.quiet());
        }
        r.hears(UHF, 0);
        r.run(1_000);
        assert_eq!((r.pair.air().map(|a| a.f), r.pair.tone), (Some(VHF), t));
    }
}

/// XB-9: a signal that stays (or our own transmitter heard) is off after the time-out, and can't pass until it has gone.
#[test]
fn the_time_out() {
    let mut r = Radio::new(PLAIN);
    r.start();
    r.hears(VHF, 0);
    r.until(600, |r| r.pair.air().is_some());
    let t = r.until(31_000, |r| r.pair.quiet());
    assert!((29_900..=30_000).contains(&t), "{t}");
    assert_eq!(r.app.xb_live().unwrap().state, 4);
    r.run(120_000);
    assert_eq!((r.pair.keyed, r.pair.quiet(), r.app.xb_live().unwrap().state), (1, true, 4), "it stays, and nothing is sent");
    assert!(r.app.xb_on());
    r.nothing();
    r.run(1_000);
    r.hears(VHF, 0);
    r.run(1_000);
    assert_eq!((r.pair.keyed, r.pair.air().is_some()), (2, true), "gone and come again: a new pass");
}

/// The radio side's own clock: it ends the pass with the main loop stopped, and the repeater takes it as a cut.
#[test]
fn the_radios_own_limit() {
    let mut r = Radio::new(PLAIN);
    r.pair.limit_ms = 10_000;
    r.start();
    r.hears(VHF, 0);
    r.until(600, |r| r.pair.air().is_some());
    r.pair.at(r.ms + 9_990);
    assert!(r.pair.air().is_some());
    r.pair.at(r.ms + 10_000); // (nothing else has run)
    assert!(r.pair.quiet() && r.pair.bad.is_none());
    r.ms += 10_000;
    r.app.tick(r.ms, &r.live);
    r.run(500);
    assert!(r.says(&["Pass cut"]) && r.app.xb_on());
    r.run(20_000);
    assert_eq!((r.pair.keyed, r.pair.quiet()), (1, true), "the signal is still there: not again until it has gone");
}

/// XB-20.5: any key but PTT and SIDE1 stops it, in a pass or not, dark, locked, and does nothing else.
#[test]
fn a_key_stops_it() {
    let keys = [Key::Menu, Key::Exit, Key::Up, Key::Down, Key::Star, Key::Hash, Key::Side2, Key::Alarm, Key::Digit(0), Key::Digit(5)];
    for k in keys {
        for (dark, locked, passing) in [(false, false, true), (true, false, true), (false, true, true), (true, true, false)] {
            let mut r = Radio::new(PLAIN);
            let mut s = with(PLAIN);
            (s.backlight, s.dim, s.auto_lock) = (if dark { 1 } else { 0 }, false, if locked { 1 } else { 0 });
            r.start();
            r.app.set_all(&s);
            r.app.set_value(Item::Region, 3);
            r.run(61_000);
            assert_eq!((r.app.dark(), r.app.locked()), (dark, locked));
            assert!(r.app.xb_on(), "neither stops it");
            if passing {
                r.hears(VHF, 0);
                r.run(1_000);
                assert!(r.pair.air().is_some());
            }
            let slots = [r.app.slot(0), r.app.slot(1), r.app.slot(2)];
            r.app.key(Ev::Down(k));
            r.pass();
            assert!(!r.app.xb_on() && r.pair.quiet(), "{k:?}: in the next pass of the loop");
            assert!(!r.app.dark());
            for e in [Ev::Short(k), Ev::Long(k), Ev::Up(k)] {
                r.app.key(e);
            }
            r.run(500);
            assert_eq!((r.app.screen(), r.app.xb_on()), (Screen::Crossband, false), "{k:?}: nothing else");
            assert!(r.says(&["Repeater stopped"]));
            assert_eq!([r.app.slot(0), r.app.slot(1), r.app.slot(2)], slots);
            assert!(!r.app.antenna());
        }
    }
}

/// XB-14, XB-15: PTT takes BK-B off the air before BK-A is asked to send, the repeater waits and carries on after; SIDE1 is
/// heard while held.
#[test]
fn ptt_and_side1() {
    let mut r = Radio::passing(PLAIN);
    r.cmds.clear();
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Tx);
    r.pass();
    assert_eq!(r.cmds, [(Cmd::Tx(true), false)], "BK-B off, then the command");
    r.live.tx_state = 1;
    r.run(3_000);
    assert!(r.pair.quiet() && r.app.xb_on());
    r.app.key(Ev::Up(Key::Ptt));
    r.run(200);
    assert!(r.pair.quiet(), "the over's end is still being sent");
    r.live.tx_state = 0;
    assert_eq!(r.app.screen(), Screen::Repeat);
    let t = r.until(1_000, |r| r.pair.air().is_some());
    assert!(t >= 100, "{t}");
    assert_eq!(r.pair.keyed, 2, "and it carries on");
    // SIDE1
    assert!(!r.pair.loud);
    r.app.key(Ev::Down(Key::Side1));
    r.run(100);
    assert!(r.pair.loud && r.app.xb_on() && r.app.monitor() == 0);
    // (let go under a transmission of PTT's: not left on)
    r.app.key(Ev::Down(Key::Ptt));
    for e in [Ev::Short(Key::Side1), Ev::Up(Key::Side1), Ev::Up(Key::Ptt)] {
        r.app.key(e);
    }
    r.run(1_000);
    assert!(!r.pair.loud && r.app.xb_on() && r.app.monitor() == 0);
    // the Speaker setting
    let mut r = Radio::new(XbCfg { flags: XbCfg::SPEAKER, ..PLAIN });
    r.start();
    assert!(r.pair.loud);
}

/// XB-10: half of any ten minutes, whichever sides; then nothing until some of it is long enough ago.
#[test]
fn the_duty_limit() {
    let mut r = Radio::new(PLAIN);
    r.start();
    r.aired = 0;
    let from = r.ms;
    let mut most = 0;
    let mut last = std::collections::VecDeque::from([(from, 0)]);
    for i in 0..180 {
        // (the first hour in short overs to and fro)
        r.hears(if i % 3 == 0 || i < 120 && i % 2 == 0 { UHF } else { VHF }, 0);
        r.run(if i < 120 { 10_000 } else { 28_000 });
        r.nothing();
        r.run(1_000);
        last.push_back((r.ms, r.aired));
        while r.ms - last[0].0 > 600_000 {
            last.pop_front();
        }
        most = most.max(r.aired - last[0].1);
        assert!(r.app.xb_live().unwrap().duty <= 51, "{:?}", r.app.xb_live());
    }
    assert!((270_000..=315_000).contains(&most), "{most} ms in 10 minutes");
    assert!(r.app.xb_on() && r.aired > 600_000, "it goes on, at half: {}", r.aired);
}

#[test]
fn the_duty_limit_says_so() {
    let mut r = Radio::passing(XbCfg { timeout_10s: 60, ..PLAIN });
    // (Console's 10 minutes is 3 here: the radio side's own limit is just over)
    r.until(181_000, |r| r.pair.quiet());
    r.nothing();
    r.run(1_000);
    r.hears(UHF, 0);
    let t = r.until(130_000, |r| r.pair.keyed == 2 && r.pair.quiet());
    assert!((119_000..=122_000).contains(&t), "{t}");
    assert!(r.says(&["Pass cut", "half of 10 min used"]));
    r.run(5_000);
    r.nothing();
    r.run(500);
    r.hears(VHF, 0);
    r.run(700);
    assert!(r.says(&["No pass", "half of 10 min used"]) && r.pair.keyed == 2);
}

/// TX-38, TX-20: the transmitter's heat and the battery's cut-off, before a pass and in it.
#[test]
fn heat_and_battery() {
    let mut r = Radio::new(PLAIN);
    r.app.set_value(Item::Power, 2);
    r.start();
    r.hears(VHF, 0);
    r.run(1_000);
    assert_eq!(r.pair.air().map(|a| a.code), Some(20), "the repeater's own power, not the slot's");
    r.live.battery_cutoff = true;
    r.run(30);
    assert!(r.pair.quiet() && r.says(&["Battery low"]) && r.app.xb_on());
    r.nothing();
    r.run(500);
    r.hears(VHF, 0);
    r.run(700);
    assert!(r.pair.keyed == 1 && r.says(&["No pass"]));
    r.live.battery_cutoff = false;
    r.nothing();
    r.run(500);
    r.hears(VHF, 0);
    r.run(700);
    assert!(r.pair.air().is_some());
    // PTT at High until the transmitter is hot
    r.nothing();
    r.run(500);
    r.live.tx_state = 1;
    r.run(305_000);
    r.live.tx_state = 0;
    r.hears(VHF, 0);
    r.run(700);
    assert!(r.pair.quiet() && r.says(&["No pass", "Transmitter cooling"]));
    // and at the start
    r.tap(Key::Exit);
    r.run(100);
    r.tap(Key::Hash);
    assert!(!r.app.xb_on() && r.says(&["Transmitter cooling"]));
}

/// Whatever it was checked with changes under it (Console, APRS mode): it stops, on the air or not. Another slot's doesn't.
#[test]
fn a_change_stops_it() {
    type Change = fn(&mut Radio);
    let changes: [(&str, Change); 8] = [
        ("side 1's frequency", |r| r.app.set_freq(0, VHF + 2_500)),
        ("side 2's", |r| r.app.set_freq(1, 43_000_000)),
        ("its mode", |r| r.app.set_mode(1, 1)),
        ("the squelch", |r| r.app.set_value(Item::Squelch, 0)),
        ("APRS mode", |r| {
            let mut s = with(PLAIN);
            s.set_callsign(b"Q0TEST");
            r.app.set_all(&s);
            r.app.set_value(Item::Region, 3);
            r.app.set_value(Item::AprsMode, 1);
        }),
        ("Pager mode", |r| r.app.set_value(Item::Pocsag, 1)),
        ("its sides", |r| r.app.set_all(&with(XbCfg { side2: 2, ..PLAIN }))),
        ("its power", |r| r.app.set_all(&with(XbCfg { power: 1, ..PLAIN }))),
    ];
    for (what, f) in changes {
        let mut r = Radio::passing(PLAIN);
        f(&mut r);
        r.pass();
        assert!(!r.app.xb_on() && r.pair.quiet(), "{what}");
        r.stopped("its settings changed");
    }
    let mut r = Radio::passing(PLAIN);
    r.app.set_freq(2, 43_300_000);
    r.run(100);
    assert!(r.app.xb_on() && r.pair.air().is_some());
}

/// A key-up the radio side couldn't do: said, everything off, and not asked again until that signal has gone.
#[test]
fn a_key_up_refused() {
    let mut r = Radio::new(PLAIN);
    r.start();
    r.pair.deaf = true;
    r.hears(VHF, 0);
    r.run(700);
    assert!(r.says(&["No pass", "second chip didn't tune"]));
    r.run(20_000);
    assert_eq!((r.pair.keyed, r.pair.quiet(), r.app.xb_live().unwrap().passes), (1, true, 0));
}

/// Every reason fits the hint bar whole, after its head.
#[test]
fn the_reasons_fit() {
    use ferrite_ui_c::widgets::toast_fits;
    for why in ["refused by the guard", "second chip didn't tune", "half of 10 min used", "Transmitter cooling", "Battery low", "the radio's own limit", "Out of band", "Region isn't set"] {
        assert!(toast_fits(b"No pass", why.as_bytes(), false) && toast_fits(b"Pass cut", why.as_bytes(), false), "{why}");
    }
    assert!(toast_fits(b"", b"Not tried on this radio yet", false));
}

/// XB-2: each check, by itself.
#[test]
fn the_checks() {
    let start = |f: &dyn Fn(&mut Radio), c: XbCfg| {
        let mut r = Radio::new(c);
        f(&mut r);
        let shown = r.words();
        r.tap(Key::Hash);
        (shown, r.app.xb_on())
    };
    let has = |w: &[String], s: &str| assert!(w.iter().any(|x| x == s), "{s}: {w:?}");
    let (w, on) = start(&|_| {}, PLAIN);
    assert!(on);
    for s in ["VHF and UHF, two chips", "Transmit allowed on both", "ID off", "Battery 80%: runs unattended", "# Start"] {
        has(&w, s);
    }
    let both = "One on 2 m, one on 70 cm";
    type Case<'a> = (&'a dyn Fn(&mut Radio), XbCfg, &'a str);
    let cases: [Case; 13] = [
        (&|r| r.app.set_freq(1, 14_500_000), PLAIN, both),
        (&|r| r.app.set_freq(1, 12_100_000), PLAIN, both),
        (&|r| r.app.set_freq(0, 5_010_000), PLAIN, both),
        (&|r| r.app.set_mode(0, 2), PLAIN, "FM or NFM on both sides"),
        (&|r| r.app.set_mode(1, 7), PLAIN, "FM or NFM on both sides"),
        // the UK's bands
        (&|r| r.app.set_freq(1, 44_600_625), PLAIN, "Side 2 can't transmit there"),
        (&|r| r.app.set_freq(0, 15_600_000), PLAIN, "Side 1 can't transmit there"),
        (&|r| (r.app.set_value(Item::Region, 0), r.app.set_freq(0, 15_600_000)).1, PLAIN, "Region isn't set"),
        (&|r| r.app.set_value(Item::Squelch, 0), PLAIN, "Squelch is 0 on a side"),
        (&|r| (r.live.battery_cutoff, r.ms) = (true, r.ms + { let l = Live { battery_cutoff: true, ..r.live }; r.app.tick(r.ms + 10, &l); 10 }), PLAIN, "Battery low"),
        (&|_| {}, XbCfg { flags: XbCfg::ID, ..PLAIN }, "ID needs a callsign"),
        (
            &|r| {
                let mut s = with(PLAIN);
                s.set_callsign(b"Q0TEST");
                r.app.set_all(&s);
                r.app.set_value(Item::Region, 3);
                r.app.set_value(Item::AprsMode, 1);
            },
            PLAIN,
            "APRS mode is on",
        ),
        (&|r| r.app.set_value(Item::Pocsag, 1), PLAIN, "Pager mode is on"),
    ];
    for (f, c, why) in cases {
        let (w, on) = start(f, c);
        has(&w, why);
        has(&w, "Can't start yet");
        assert!(!on, "{why}");
    }
    // a warning only
    let (w, on) = start(&|r| r.app.set_value(Item::Offset, 1), PLAIN);
    if w.iter().any(|x| x == "Simplex: shifts are ignored") {
        assert!(on);
    }
}

/// XB-21: one way. The other side's own shift is used, only the first keys it, and that side is heard.
#[test]
fn one_way() {
    let mut c = PLAIN;
    c.set_dir(1);
    let mut r = Radio::new(c);
    r.start();
    r.hears(UHF, 0);
    r.run(3_000);
    assert!(r.pair.quiet() && r.pair.keyed == 0, "side 2 keys nothing");
    r.pair.world[1] = Some(Signal { f: VHF, tone: 0, dbm: NEAR });
    r.until(3_000, |r| r.pair.air().is_some());
    assert_eq!(r.pair.air().unwrap().f, UHF);
}

/// XB-12: the callsign in CW at the end of the first pass, then at most every 10 minutes.
#[test]
fn the_callsign() {
    let c = XbCfg { flags: XbCfg::ID, ..PLAIN };
    let mut r = Radio::new(c);
    let mut s = with(c);
    s.set_callsign(b"Q0TEST");
    r.app.set_all(&s);
    r.app.set_value(Item::Region, 3);
    r.start();
    let mut ids = vec![];
    for _ in 0..12 {
        r.hears(VHF, 0);
        r.run(1_000);
        r.nothing();
        r.run(59_000);
        ids.push(r.pair.ids);
    }
    assert_eq!(ids, [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2]);
}

/// Neither the menu's time-out nor the lock ends it; the page is drawn as it goes.
#[test]
fn it_runs_unattended() {
    let mut r = Radio::new(PLAIN);
    r.start();
    r.run(60 * 60_000);
    assert!(r.app.xb_on() && r.app.screen() == Screen::Repeat);
    let w = r.words();
    for s in ["READY ", "listening both", "1h 0m", "No passes yet", "0 \u{b7} 0 min", "0% of 50%", "none yet", "on carrier", "145.500", "433.500"] {
        assert!(w.iter().any(|x| x == s), "{s}: {w:?}");
    }
    r.hears(VHF, 0);
    r.run(4_300);
    let w = r.words();
    for s in ["PASSING ", "IN", "OUT", "TX Low", "Timeout", "0:04 / 0:30", "now"] {
        assert!(w.iter().any(|x| x == s), "{s}: {w:?}");
    }
}

/// The start page's cells: ▲▼ between them, MENU the next value, SIDE2 with ▲▼ either way; kept in the settings.
#[test]
fn the_settings() {
    let mut r = Radio::new(PLAIN);
    let down = |r: &mut Radio, n: usize| (0..n).for_each(|_| r.app.key(Ev::Down(Key::Down)));
    // side 1: A, then C (B is side 2's), and round
    r.tap(Key::Menu);
    assert!(r.says(&["446.006"]));
    r.tap(Key::Menu);
    let w = r.words();
    assert!(w.iter().all(|x| x != "446.006") && w.iter().any(|x| x == "145.500"));
    down(&mut r, 3); // Timeout
    for want in ["1 min", "2 min", "3 min", "30 s"] {
        r.tap(Key::Menu);
        assert!(r.says(&[want]), "{want}: {:?}", r.words());
    }
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    assert!(r.says(&["1 min"]));
    r.app.key(Ev::Down(Key::Down));
    r.app.key(Ev::Up(Key::Down));
    r.app.key(Ev::Up(Key::Side2));
    assert!(r.says(&["30 s"]));
    down(&mut r, 1); // Hang
    r.tap(Key::Menu);
    assert!(r.says(&["0.5 s"]));
    down(&mut r, 1);
    r.tap(Key::Menu);
    assert_eq!(r.words().iter().filter(|x| *x == "Off").count(), 3, "with ID and Speaker");
    down(&mut r, 1);
    r.tap(Key::Menu);
    assert!(r.says(&["CW 10 m", "ID needs a callsign"]));
    down(&mut r, 2); // Direction
    r.tap(Key::Menu);
    assert!(r.says(&["1 -> 2"]));
    r.tap(Key::Menu);
    assert!(r.says(&["2 -> 1"]));
    r.tap(Key::Menu);
    assert!(r.says(&["Both ways"]));
    down(&mut r, 3); // Power
    r.tap(Key::Menu);
    assert!(r.says(&["Mid"]));
    r.tap(Key::Menu);
    assert!(r.says(&["Low"]));
    r.tap(Key::Exit);
    assert_ne!(r.app.screen(), Screen::Crossband);
}

/// Anything at all for a while: the model's rules hold, and what is left at the end is off.
#[test]
fn any_order() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut rnd = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 11) % n
    };
    let (mut keyed, mut starts) = (0, 0);
    for round in 0..60 {
        let mut r = Radio::new(XbCfg { flags: (rnd(8)) as u8 & 5, hang_ds: rnd(31) as u8, timeout_10s: 3 + rnd(6) as u8, power: rnd(2) as u8, ..PLAIN });
        for _ in 0..200 {
            match rnd(14) {
                0..=4 => r.hears(if rnd(2) == 0 { VHF } else { UHF }, 0),
                5..=6 => r.nothing(),
                7 => r.app.key(Ev::Down(Key::Ptt)),
                8 => r.app.key(Ev::Up(Key::Ptt)),
                9 => r.tap(Key::Side1),
                10 if rnd(6) == 0 => r.tap(Key::Exit),
                11 => r.live.battery_cutoff = rnd(8) == 0,
                12 if rnd(10) == 0 => r.pair.refuse = 1 + rnd(25) as u32,
                13 if rnd(10) == 0 => r.app.set_freq(0, VHF),
                _ if r.app.screen() == Screen::Crossband => {
                    r.tap(Key::Hash);
                    starts += r.app.xb_on() as u32;
                }
                _ => {}
            }
            r.live.tx_state = 0;
            r.run(rnd(3000) as u32);
        }
        keyed += r.pair.keyed;
        while r.app.xb_on() {
            r.app.key(Ev::Up(Key::Ptt));
            r.tap(Key::Star);
            r.run(100);
        }
        assert!(r.pair.quiet(), "round {round}");
    }
    assert!(keyed > 500 && starts > 60, "{keyed} {starts}");
}
