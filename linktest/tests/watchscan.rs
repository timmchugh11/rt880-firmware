//! Watch on Zones and the scan against what a person chose: whichever channel is heard meanwhile, a slot's own channel, and
//! what PTT sends, stay theirs. Through the App's keys and ticks, with the receiver as the radio side drives it.
mod rig;
use ferrite_app_c::chan::FLAG_SKIP;
use ferrite_app_c::data::RangePreset;
use rig::Rig;
use rt880_app::model::Item;
use rt880_app::{Cmd, Ev, Key, Live, Screen, Slot};

/// A signal on the air: its frequency, and the tone it sends (0: none).
type Air = (u32, u16);
/// A channel: zone, frequency, both tones, shift, power.
type Ch = (u16, u32, u16, i32, u8);

#[derive(Clone, Copy)]
enum Look {
    Home,
    At(usize, Slot),
    /// The slot, where, when last heard, and that the slot was there.
    Hold(usize, Slot, u32, bool),
}

/// The radio: the App, and its one receiver as `Rx::pass` in radio/src/main.rs has it, the squelch open 45 ms after a retune
/// and a quiet channel left after 70 (a carrier without the tone: after a second).
struct Radio {
    r: Rig,
    look: Look,
    more: Option<bool>,
    zones: bool,
    on: Air,
    at: u32,
    /// Where it went, in order: the frequency.
    been: Vec<u32>,
}

impl Radio {
    /// Zones 1.. with these channels, numbered as they come; Watch on Zones, everything allowed to transmit.
    fn new(chans: &[Ch]) -> Radio {
        let mut r = Rig::new();
        let mut c = r.app.store().get(0).unwrap();
        let st = r.app.store_mut();
        for _ in 0..st.zones() {
            let _ = st.delete_zone(0);
        }
        for n in st.nums().collect::<Vec<_>>() {
            st.delete(n).unwrap();
        }
        for z in 0..=chans.iter().map(|c| c.0).max().unwrap() {
            st.put_zone(z, format!("Zone {}", z + 1).as_bytes(), rt880_app::store::ZONE_CFG).unwrap();
        }
        (c.flags, c.cfg.mode, c.cfg.narrow, c.cfg.split, c.cfg.reverse, c.cfg.busy) = (0, 1, true, false, false, 0);
        for (n, &(zone, f, tone, offset, power)) in chans.iter().enumerate() {
            (c.num, c.zone, c.rx, c.cfg.tx_tone, c.cfg.rx_tone, c.cfg.offset, c.cfg.power) = (n as u16, zone, f, tone, tone, offset, power);
            st.put(c).unwrap();
        }
        r.app.set_value(Item::Region, 3);
        r.app.set_value(Item::ExtendTx, 1);
        r.app.set_value(Item::Light, 0); // always on: no key is the one that wakes it
        r.app.set_value(Item::Watch, 3);
        Radio { r, look: Look::Home, more: None, zones: false, on: (0, 0), at: 0, been: vec![] }
    }

    /// The slots on these channels, by the keys, slot A active.
    fn sit(&mut self, chans: [u16; 3]) {
        for n in chans {
            let c = self.r.app.store().get(n).unwrap();
            let place = self.r.app.store().zone_nums(c.zone).position(|m| m == n).unwrap();
            self.r.hold(Key::Exit);
            self.r.tap(Key::Digit(c.zone as u8 + 1));
            self.r.tap(Key::Digit(place as u8 + 1));
            self.r.run(4_000);
            self.r.tap(Key::Exit); // the next slot
        }
        assert_eq!((self.chans(), self.r.app.active()), (chans.map(Some), 0));
        self.r.run(2_000);
        assert!(self.r.app.zones_on());
    }

    fn home(&mut self) {
        while self.r.app.screen() != Screen::Home {
            self.r.tap(Key::Exit);
        }
    }

    /// Slot `s` the active one.
    fn active(&mut self, s: usize) {
        while self.r.app.active() != s {
            self.r.tap(Key::Exit);
        }
        self.r.run(500);
    }

    fn chans(&self) -> [Option<u16>; 3] {
        [0, 1, 2].map(|s| self.r.app.slot(s).chan)
    }

    /// The main loop every 5 ms for `ms`, with these signals on the air.
    fn run(&mut self, ms: u32, air: &[Air]) {
        for _ in 0..ms / 5 {
            self.r.now += 5;
            let (t, app) = (self.r.now, &mut self.r.app);
            let a = app.active();
            if app.zones_on() != self.zones {
                (self.zones, self.look, self.more) = (app.zones_on(), Look::Home, None);
            }
            if let Some(carrier) = self.more.take().filter(|_| self.zones) {
                self.look = app.zone_next(carrier).map_or(Look::Home, |(s, sl)| Look::At(s, sl));
            }
            if let Look::Hold(s, p, _, there) = &mut self.look {
                let sl = app.slot(*s);
                let now = sl.chan == p.chan || sl.air().f == p.f;
                if *there && !now {
                    self.look = Look::Home; // moved by hand
                } else {
                    *there |= now;
                }
            }
            let (s, sl) = match self.look {
                Look::Home => (a, app.scan_look().unwrap_or(app.slot(a).air())),
                Look::At(s, p) | Look::Hold(s, p, ..) => (s, p),
            };
            if (sl.f, sl.rx_tone) != self.on {
                (self.on, self.at) = ((sl.f, sl.rx_tone), t);
                self.been.push(sl.f);
            }
            let on = t - self.at;
            let carrier = air.iter().any(|x| x.0 == sl.f);
            let open = on >= 45 && air.iter().any(|x| x.0 == sl.f && (sl.rx_tone == 0 || sl.rx_tone == x.1));
            let over = on >= if carrier { 1_000 } else { 70 };
            let mut l = Live::new();
            l.rx[s] = open;
            if self.zones {
                self.look = match self.look {
                    Look::Hold(s, p, last, there) if open || t - last < 2_000 => Look::Hold(s, p, if open { t } else { last }, there),
                    _ if open => Look::Hold(s, sl, t, false),
                    at => {
                        if over {
                            self.more = Some(carrier);
                        }
                        at
                    }
                };
                if let (Look::Hold(s, Slot { chan: Some(n), .. }, ..), true) = (self.look, open) {
                    l.zone_heard = Some((s as u8, n));
                }
            } else {
                l.heard = (open || over).then_some((sl.f, sl.rx_tone, open));
            }
            app.tick(t, &l);
        }
    }

    /// PTT pressed and let go: what goes out (frequency, tone, power), nothing when it is refused.
    fn ptt(&mut self) -> Option<(u32, u16, u8)> {
        while self.r.app.pop_cmd().is_some() {}
        self.r.app.key(Ev::Down(Key::Ptt));
        let keyed = std::iter::from_fn(|| self.r.app.pop_cmd()).any(|c| c == Cmd::Tx(true));
        let sl = self.r.app.slot(self.r.app.active());
        self.r.app.key(Ev::Up(Key::Ptt));
        keyed.then_some((sl.tx_f(), sl.air().tone, sl.power))
    }

    /// What a key-up on channel `n` would send.
    fn sends(&self, n: u16) -> Option<(u32, u16, u8)> {
        let c = self.r.app.store().get(n).unwrap();
        Some((c.cfg.tx_of(c.rx), c.cfg.tx_tone, c.cfg.power))
    }
}

// ---- 1: a call moves no slot off the channel its owner chose for that frequency ----

const F: u32 = 44_600_625;
const G: u32 = 44_950_000;
const H: u32 = 14_550_000;

/// A zone's untoned channel hears the calls on the frequency of the slot's own toned one: the slot stays on its own, with its
/// tone, shift and power for PTT, whatever tone the call has. On another frequency it goes to the channel heard, and PTT
/// answers there, for the 10 s; then its own is back.
#[test]
fn a_call_on_the_slots_own_frequency_leaves_it_there() {
    for (tone, offset, power) in [(720, 0, 0), (0, -60_000, 2), (1035, 500_000, 1)] {
        for call in [720, 1035, 885, 0] {
            // the slot's own is the zone's second, or its fourth: after and before the untoned one
            for own in [1, 3] {
                let mut chans = [(0, F, 0, 0, 2), (0, F, 670, 0, 0), (0, G, 0, 0, 2), (0, F, 1273, 160_000, 1), (1, H, 0, 0, 0), (2, H + 2500, 0, 0, 0)];
                chans[own as usize] = (0, F, tone, offset, power);
                let mut r = Radio::new(&chans);
                r.sit([own, 4, 5]);
                r.run(4_000, &[(F, call)]);
                assert_eq!(r.chans(), [Some(own), Some(4), Some(5)], "a call with {call} on {tone}'s frequency");
                assert!(r.been.contains(&F));
                assert_eq!(r.ptt(), r.sends(own), "a call with {call} answered on {tone}");
                r.r.tap(Key::Exit); // the pause for the reply ended, and slot B
                r.active(0);
                r.run(2_500, &[]);
                r.run(1_500, &[(G, 0)]);
                assert_eq!(r.chans()[0], Some(2), "another frequency's: the channel heard");
                assert_eq!(r.ptt(), r.sends(2));
            }
        }
    }
}

/// A frequency is the slot's whose own channel has it, whichever slot's zone brings another channel on it: the active slot
/// isn't taken there, and PTT stays where it was.
#[test]
fn a_call_on_another_slots_own_frequency_is_that_slots() {
    // A and B in one zone, B's own the toned one of a frequency the zone has an untoned channel on; C elsewhere
    let mut r = Radio::new(&[(0, G, 0, 0, 1), (0, F, 0, 0, 2), (0, F, 720, 0, 0), (1, H, 0, 0, 0)]);
    r.sit([0, 2, 3]);
    for call in [720, 0, 885] {
        r.run(3_000, &[(F, call)]);
        assert_eq!(r.chans(), [Some(0), Some(2), Some(3)], "a call with {call}");
        assert_eq!(r.ptt(), r.sends(0), "slot A's");
        r.active(1);
        r.active(0);
    }
    // the same with B on a frequency of its own, no channel
    r.r.app.set_freq(1, F);
    r.r.run(500);
    r.run(3_000, &[(F, 0)]);
    assert_eq!(r.chans(), [Some(0), None, Some(3)]);
    assert_eq!(r.r.app.slot(1).f, F);
}

/// Whatever two channels share a frequency (tones, shifts, powers), after a call PTT sends as the card's channel is stored,
/// and that is another channel than the slot's own only on a frequency the slot's own hasn't.
#[test]
fn ptt_sends_as_the_card_says() {
    let kinds = [(0, 0, 0), (0, -60_000, 2), (720, 0, 1), (885, 500_000, 2)];
    for (i, &(t1, o1, p1)) in kinds.iter().enumerate() {
        for (k, &(t2, o2, p2)) in kinds.iter().enumerate() {
            for own in 0..3 {
                for call in [0, 720, 885] {
                    let mut r = Radio::new(&[(0, F, t1, o1, p1), (0, F, t2, o2, p2), (0, G, 0, 0, 0), (1, H, 0, 0, 0)]);
                    r.sit([own, 3, 3]);
                    r.run(3_500, &[(F, call)]);
                    let on = r.chans()[0].unwrap();
                    let own_f = r.r.app.store().get(own).unwrap().rx;
                    assert!(on == own || own_f != F && on < 2, "{i} {k} own {own} call {call}: on {on}");
                    if on < 2 && on != own {
                        // it is one that hears the call, the first of them
                        let hears = |n: u16| [t1, t2][n as usize] == 0 || [t1, t2][n as usize] == call;
                        assert!(hears(on) && (on == 0 || !hears(0) || t2 == 0), "{i} {k} own {own} call {call}: {on}");
                    }
                    assert_eq!(r.ptt(), r.sends(on), "{i} {k} own {own} call {call}");
                }
            }
        }
    }
}

/// The 10 s after a call, and back: the slot's own channel whole, on Local too (0 2 5), with a change made to it meanwhile;
/// the channel heard chosen by hand is the slot's own from then on.
#[test]
fn a_slot_goes_back_to_its_own_whole() {
    let chans = [(0, G, 0, 0, 1), (0, F, 0, 0, 2), (0, F + 1250, 0, 0, 0), (1, H, 0, 0, 0)];
    let mut r = Radio::new(&chans);
    r.sit([0, 3, 3]);
    let own = r.r.app.slot(0);
    r.run(1_500, &[(F, 0)]);
    assert_eq!(r.chans()[0], Some(1));
    r.run(9_000, &[]);
    assert_eq!(r.chans()[0], Some(1), "time to answer");
    r.run(3_500, &[]);
    assert!(r.r.app.slot(0) == own, "as it was");
    // its own power changed meanwhile (Console)
    r.run(1_500, &[(F, 0)]);
    let mut c = r.r.app.store().get(0).unwrap();
    c.cfg.power = 0;
    r.r.app.store_mut().put(c).unwrap();
    r.run(12_500, &[]);
    assert_eq!(r.ptt(), r.sends(0));
    r.r.run(40_000);
    // chosen by its number in the zone while it is on it for a call
    r.run(1_500, &[(F, 0)]);
    assert_eq!(r.chans()[0], Some(1));
    r.r.tap(Key::Digit(1));
    r.r.tap(Key::Digit(2));
    r.run(20_000, &[]);
    assert_eq!(r.chans()[0], Some(1), "chosen: it stays");
}

/// A value being set on the active slot is its own channel's: a call doesn't take the slot away under the editor, and nothing
/// of it lands in the channel heard.
#[test]
fn a_call_leaves_the_editors_alone() {
    let mut r = Radio::new(&[(0, G, 0, 0, 0), (0, F, 0, 0, 0), (1, H, 0, 0, 0)]);
    r.sit([0, 2, 2]);
    let before = r.r.app.store().get(1).unwrap();
    // MENU 5: the shift; the call comes with its editor up
    r.r.tap(Key::Menu);
    r.r.tap(Key::Digit(5));
    assert_eq!(r.r.app.screen(), Screen::Edit(Item::Offset));
    r.run(1_500, &[(F, 0)]);
    r.r.tap(Key::Up);
    r.r.tap(Key::Menu);
    r.r.run(3_000);
    assert!(r.r.app.store().get(1).unwrap() == before, "the channel heard is as it was");
    assert_ne!(r.r.app.store().get(0).unwrap().cfg.offset, 0, "the slot's own has what was set");
    // the channel editor opened on a channel heard stays on it, however long
    r.home();
    r.run(20_000, &[]);
    r.run(1_500, &[(F, 0)]);
    assert_eq!(r.chans()[0], Some(1));
    r.r.tap(Key::Menu);
    r.r.tap(Key::Digit(8));
    assert_eq!(r.r.app.screen(), Screen::ChEdit);
    r.r.run(25_000);
    assert_eq!((r.r.app.screen(), r.chans()[0]), (Screen::ChEdit, Some(1)));
    r.home();
    r.run(12_000, &[]);
    assert_eq!(r.chans()[0], Some(0), "closed: its own again");
}

// ---- 9: what a scan, a VFO or APRS mode goes back to ----

/// A scan started while the slot is on a channel heard goes back to the slot's own channel: stopped with nothing heard, by
/// PTT, and after a restart; stopped on a call it stays there.
#[test]
fn a_scan_after_a_call_goes_back_to_the_slots_own() {
    let chans = [(0, G, 0, 0, 1), (0, F, 0, 0, 2), (0, F + 1250, 0, 0, 0), (0, F + 2500, 0, 0, 0), (1, H, 0, 0, 0)];
    let start = || {
        let mut r = Radio::new(&chans);
        r.sit([0, 4, 4]);
        r.run(1_500, &[(F, 0)]);
        assert_eq!(r.chans()[0], Some(1), "on the channel heard");
        r.r.tap(Key::Side2);
        assert_eq!(r.r.app.screen(), Screen::Scan);
        r.run(1_000, &[]);
        r
    };
    let mut r = start();
    r.r.tap(Key::Side2);
    assert_eq!((r.r.app.scanning(), r.chans()[0]), (false, Some(0)), "stopped");
    let mut r = start();
    assert_eq!(r.ptt(), r.sends(0), "PTT between hits: the slot's own");
    let mut r = start();
    r.r.app.save_now();
    assert_eq!(r.r.restart().app.slot(0).chan, Some(0), "kept over a restart");
    let mut r = start();
    r.run(1_500, &[(F + 2500, 0)]);
    r.r.tap(Key::Side2);
    assert_eq!((r.r.app.scanning(), r.chans()[0]), (false, Some(3)), "stopped on a call");
    r.run(15_000, &[]);
    assert_eq!(r.chans()[0], Some(3), "its own from then on");
    // the other slots' go back during the scan
    let mut r = Radio::new(&[(0, G, 0, 0, 1), (0, F, 0, 0, 2), (1, H, 0, 0, 0), (1, H + 2500, 0, 0, 0), (1, H + 5000, 0, 0, 0)]);
    r.sit([0, 2, 0]);
    r.run(1_500, &[(H + 2500, 0)]);
    assert_eq!(r.chans()[1], Some(3));
    r.r.tap(Key::Side2);
    r.run(12_000, &[]);
    assert_eq!((r.r.app.scanning(), r.chans()[1]), (true, Some(2)));
}

/// A frequency typed while the slot is on a channel heard, or on a scan's step: V/M goes back to the slot's own channel. And
/// APRS mode gives slot C back on its own.
#[test]
fn what_else_moves_a_slot_keeps_its_own_too() {
    let chans = [(0, G, 0, 0, 1), (0, F, 0, 0, 2), (0, F + 1250, 0, 0, 0), (1, H, 0, 0, 0)];
    for scan in [false, true] {
        let mut r = Radio::new(&chans);
        r.sit([0, 3, 3]);
        r.run(1_500, &[(F, 0)]);
        assert_eq!(r.chans()[0], Some(1));
        if scan {
            r.r.tap(Key::Side2);
            r.run(200, &[]);
            r.home();
        } else {
            // V/M alone
            r.r.hold(Key::Star);
            assert_eq!((r.chans()[0], r.r.app.slot(0).f), (None, F), "the VFO, where the call was");
            r.r.hold(Key::Star);
            assert_eq!(r.chans()[0], Some(0));
            r.run(1_500, &[(F, 0)]);
            assert_eq!(r.chans()[0], Some(1));
        }
        for d in [1, 4, 5, 5, 0, 0] {
            r.r.tap(Key::Digit(d));
        }
        r.r.tap(Key::Menu);
        assert_eq!((r.r.app.scanning(), r.chans()[0], r.r.app.slot(0).f), (false, None, H));
        r.home();
        r.r.hold(Key::Star);
        assert_eq!(r.chans()[0], Some(0), "scan {scan}");
    }
    // the next zone and back (SIDE2 + EXIT, SIDE1 + EXIT)
    let mut r = Radio::new(&chans);
    r.sit([0, 3, 3]);
    r.run(1_500, &[(F, 0)]);
    assert_eq!(r.chans()[0], Some(1));
    for (side, to) in [(Key::Side2, 3), (Key::Side1, 0)] {
        r.r.app.key(Ev::Down(side));
        r.r.app.key(Ev::Down(Key::Exit));
        r.r.app.key(Ev::Up(Key::Exit));
        r.r.app.key(Ev::Up(side));
        r.r.run(100);
        assert_eq!(r.chans()[0], Some(to), "{side:?}");
    }
    let mut r = Radio::new(&chans);
    r.sit([3, 3, 0]);
    r.run(1_500, &[(F, 0)]);
    assert_eq!(r.chans()[2], Some(1));
    r.r.app.set_value(Item::AprsMode, 1);
    r.r.run(500);
    assert_eq!(r.chans()[2], None, "APRS mode has it");
    r.r.app.set_value(Item::AprsMode, 0);
    r.r.run(500);
    assert_eq!(r.chans()[2], Some(0), "its own back");
}

// ---- 6: a scan with nothing left ----

/// Every channel skipped (* for this scan, # for good, or marked Skip before it began): the scan ends, says so, and the slot is
/// where it started. A VFO's preset with all of its frequencies skipped the same.
#[test]
fn a_scan_with_everything_skipped_ends() {
    let chans = [(0, G, 0, 0, 1), (0, F, 0, 0, 2), (0, F + 1250, 0, 0, 0), (1, H, 0, 0, 0)];
    let fs = [G, F, F + 1250];
    for key in [Key::Star, Key::Hash] {
        let mut r = Radio::new(&chans);
        r.sit([1, 3, 3]);
        r.r.tap(Key::Side2);
        for k in 0..3 {
            assert!(r.r.app.scanning(), "{key:?} {k}");
            r.run(1_500, &fs.map(|f| (f, 0)));
            r.r.tap(key);
        }
        assert_eq!((r.r.app.scanning(), r.r.app.screen(), r.chans()[0]), (false, Screen::Home, Some(1)), "{key:?}: nothing left");
        r.r.says("skipped");
    }
    // one left: it goes on with that one
    let mut r = Radio::new(&chans);
    for n in 0..2 {
        let mut c = r.r.app.store().get(n).unwrap();
        c.flags |= FLAG_SKIP;
        r.r.app.store_mut().put(c).unwrap();
    }
    r.sit([0, 3, 3]);
    r.r.tap(Key::Side2);
    r.run(1_000, &[]);
    assert_eq!((r.r.app.scanning(), r.chans()[0]), (true, Some(2)));
    r.r.tap(Key::Side2);
    // and none from the start
    let mut c = r.r.app.store().get(2).unwrap();
    c.flags |= FLAG_SKIP;
    r.r.app.store_mut().put(c).unwrap();
    r.r.tap(Key::Side2);
    r.run(500, &[]);
    assert_eq!((r.r.app.scanning(), r.r.app.screen(), r.chans()[0]), (false, Screen::Home, Some(0)));
    r.r.says("all skipped");
    // a preset's five frequencies, from the VFO on its second
    let mut r = Radio::new(&chans);
    r.sit([0, 3, 3]);
    let steps = ferrite_app_c::slot::STEPS;
    let p = RangePreset { name: ferrite_ui_c::text::Buf::from(b"Five"), start: F, end: F + 5000, step: steps.iter().position(|x| x.0 == 1250).unwrap() as u8, mode: 1, narrow: true, skips: 0, resume: 0 };
    r.r.app.store_mut().put_preset(0, &p).unwrap();
    r.r.app.set_freq(0, F + 1250);
    assert_eq!(r.r.menu("014"), Screen::Ranges);
    r.r.tap(Key::Side2);
    let all = [0, 1, 2, 3, 4].map(|k| (F + 1250 * k, 0));
    for k in 0..5 {
        assert!(r.r.app.scanning(), "{k}");
        r.run(1_500, &all);
        r.r.tap(if k < 2 { Key::Star } else { Key::Hash });
    }
    assert_eq!((r.r.app.scanning(), r.r.app.slot(0).chan, r.r.app.slot(0).f), (false, None, F + 1250));
    r.r.says("all skipped");
}

// ---- 7: a busy priority channel ----

/// A zone of a hundred channels, its fifth the priority channel, busy all the time (each time the scan stops there, ▲ or * sends
/// it on), or with a short call every few seconds: every other channel still gets its turn, and a call the look interrupted is
/// gone back to.
#[test]
fn a_busy_priority_channel_doesnt_starve_the_scan() {
    let at = |k: u32| 43_000_000 + 1250 * k;
    let radio = || {
        let mut chans: Vec<Ch> = (0..100).map(|k| (0, at(k), 0, 0, 0)).collect();
        chans.push((1, H, 0, 0, 0));
        let mut r = Radio::new(&chans);
        r.sit([0, 100, 100]);
        let mut z = rt880_app::store::ZONE_CFG;
        z.pri = [Some(4), None];
        r.r.app.store_mut().put_zone(0, b"Zone 1", z).unwrap();
        r.r.app.set_value(Item::Priority, 2); // every 2 s: some 27 steps of the 100
        r.r.tap(Key::Side2);
        r.been.clear();
        r
    };
    let all = |r: &Radio| (0..100).filter(|&k| !r.been.contains(&at(k))).collect::<Vec<_>>();
    let mut r = radio();
    for _ in 0..12 {
        r.run(3_000, &[(at(4), 0)]);
        assert_eq!(r.chans()[0], Some(4), "stopped on it");
        r.r.tap(Key::Up);
    }
    assert_eq!(all(&r), [], "busy all the time: never looked at");
    // a call of half a second, every 5 s
    let mut r = radio();
    for _ in 0..16 {
        r.run(4_500, &[]);
        r.run(500, &[(at(4), 0)]);
    }
    assert_eq!(all(&r), [], "short calls: never looked at");
    // a long call elsewhere, interrupted by the priority channel's: back to it
    let mut r = radio();
    r.run(6_000, &[(at(50), 0)]);
    assert_eq!(r.chans()[0], Some(50));
    r.run(4_000, &[(at(50), 0), (at(4), 0)]);
    assert_eq!(r.chans()[0], Some(4));
    r.been.clear();
    r.run(6_000, &[(at(50), 0)]);
    assert_eq!(r.been.iter().find(|&&f| f != at(4)), Some(&at(50)), "first the call it left");
    assert_eq!(r.chans()[0], Some(50));
    // skipped, for this scan or for good, it isn't looked at: the zone's own, and one of another zone
    for (n, f) in [(4, at(4)), (100, H)] {
        for key in [Key::Star, Key::Hash] {
            let mut r = radio();
            let mut z = rt880_app::store::ZONE_CFG;
            z.pri = [Some(n), None];
            r.r.app.store_mut().put_zone(0, b"Zone 1", z).unwrap();
            r.r.tap(Key::Side2);
            r.r.tap(Key::Side2);
            r.run(3_000, &[(f, 0)]);
            assert_eq!(r.chans()[0], Some(n));
            r.r.tap(key);
            r.been.clear();
            r.run(15_000, &[(f, 0)]);
            assert!(!r.been.contains(&f), "{key:?} on {n}");
            assert!(r.been.len() > 150 && r.r.app.scanning());
        }
    }
}

// ---- 8: the steps of a VFO's scan ----

/// A scan of a range preset keeps to the preset's own steps, wherever in the range the VFO was (Ferrite's `range_pos`): all of its
/// frequencies and no others, both ways round, the airband's 8.33 kHz too. A band's from a frequency off its steps likewise.
#[test]
fn a_range_scan_keeps_to_its_own_steps() {
    let steps = ferrite_app_c::slot::STEPS;
    let step = |s: u32| steps.iter().position(|x| x.0 == s).unwrap() as u8;
    let name = |n: &[u8]| ferrite_ui_c::text::Buf::<12>::from(n);
    let pmr: Vec<u32> = (0..16).map(|k| 44_600_625 + 1250 * k).collect();
    let air: Vec<u32> = (0..13).map(|k| 11_800_000 + (k * 2500 + 1) / 3).collect();
    for (p, want) in [
        (RangePreset { name: name(b"PMR"), start: 44_600_625, end: 44_619_375, step: step(1250), mode: 1, narrow: true, skips: 0, resume: 0 }, &pmr),
        (RangePreset { name: name(b"Air"), start: 11_800_000, end: 11_810_000, step: step(833), mode: 2, narrow: false, skips: 0, resume: 0 }, &air),
        (RangePreset { name: name(b"Air"), start: 11_800_000, end: 11_810_500, step: step(833), mode: 2, narrow: false, skips: 0, resume: 0 }, &air),
    ] {
        for from in [0, p.start, p.start + 1000, p.start + 3 * 1250 + 7, p.end] {
            for down in [false, true] {
                let mut r = Radio::new(&[(0, G, 0, 0, 0), (0, H, 0, 0, 0)]);
                r.sit([0, 1, 1]);
                r.r.app.store_mut().put_preset(0, &p).unwrap();
                let mut s = *r.r.app.settings();
                s.scan_down = down;
                r.r.app.set_all(&s);
                if from != 0 {
                    r.r.app.set_freq(0, from);
                }
                assert_eq!(r.r.menu("014"), Screen::Ranges);
                r.r.tap(Key::Side2);
                assert_eq!(r.r.app.screen(), Screen::Scan);
                r.been.clear();
                r.run(3_000, &[]);
                let mut got = r.been.clone();
                got.sort();
                got.dedup();
                assert_eq!(&got, want, "from {from}, down {down}");
                let up = r.been.windows(2).filter(|w| w[1] > w[0]).count() * 2 > r.been.len();
                assert_eq!(up, !down);
            }
        }
    }
    // the band's own: PMR's channels, 2 m's steps of 12.5 kHz
    for (from, lo) in [(44_600_625, 44_600_625), (44_610_000, 44_600_625), (14_550_300, 14_400_000), (14_550_000, 14_400_000)] {
        let mut r = Radio::new(&[(0, G, 0, 0, 0), (0, H, 0, 0, 0)]);
        r.sit([0, 1, 1]);
        r.r.app.set_freq(0, from);
        r.r.app.set_value(Item::Step, rt880_app::model::STEP_F.iter().position(|&s| s == 1250).unwrap() as u8);
        r.been.clear();
        r.r.tap(Key::Side2);
        assert_eq!(r.r.app.screen(), Screen::Scan);
        r.run(2_000, &[]);
        assert!(r.been.len() > 15 && r.been.iter().all(|f| (f - lo) % 1250 == 0), "from {from}: {:?}", &r.been[..5]);
    }
}
