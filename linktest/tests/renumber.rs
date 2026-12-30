//! A channel given another number, copied, moved or deleted, on the radio and by the cable: everything that goes by its number goes with
//! it (its position, the zones' priority places, the slots on it), and nothing of it stays for the next channel there.
mod rig;
use ferrite_app_c::chan::{Channel, FLAG_PRIORITY, FLAG_RX_ONLY, NO_ZONE};
use ferrite_app_c::persist::Sink;
use ferrite_app_c::slot::SlotCfg;
use ferrite_core_c::link::{build, msg, parse, what, MAX_WIRE};
use rig::{Chip, Rig};
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::place::Pos;
use rt880_app::store::{channel_save, Done, Flash, FAULT, ZONE_CFG};
use rt880_app::{App, Ev, Key, Live, Screen};
use std::cell::Cell;
use std::rc::Rc;

const HERE: Pos = Pos { lat: 454_215_000, lon: -756_972_000 };
/// Channel `n`'s place: the higher the number, the nearer.
fn place(n: u16) -> Pos {
    Pos { lat: HERE.lat + 100_000 * (40 - n as i32), lon: HERE.lon }
}

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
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

/// A `WRITE_MANY` of these.
fn many(w: u8, l: &[(u16, Vec<u8>)]) -> Vec<u8> {
    l.iter().fold(vec![w], |f, (n, r)| [&f[..], &n.to_le_bytes(), &[r.len() as u8], r].concat())
}

struct Bytes(Vec<u8>);

impl Sink for Bytes {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn bytes(c: &Channel) -> Vec<u8> {
    let mut b = Bytes(vec![]);
    channel_save(c, &mut b);
    b.0
}

fn channel(num: u16, zone: u16) -> Channel {
    let cfg = SlotCfg { rx_tone: 885, tx_tone: 1035, offset: 60_000, power: 1, squelch: 3, busy: 1, ..ferrite_app_c::slot::DEFAULT_CFG };
    let mut c = Channel { num, zone, rx: 14_500_000 + 1_250 * num as u32, name: [0; 16], cfg, flags: 0, tones: 9 };
    c.name[..3].copy_from_slice(&[b'C', b'0' + (num / 10) as u8, b'0' + (num % 10) as u8]);
    c
}

/// Without the channels a new one has.
fn empty() -> Rig {
    let mut r = Rig::new();
    let st = r.app.store_mut();
    for n in st.nums().collect::<Vec<_>>() {
        st.delete(n).unwrap();
    }
    (0..st.zones()).rev().for_each(|z| st.delete_zone(z).unwrap());
    r
}

/// Two zones, channels 0-8 in the first and 20-25 in the second, each with a place; channel 4 a priority channel of both, the home
/// channel, with a setting of each kind; slots A and B on it, C on 22.
fn radio() -> Rig {
    let mut r = empty();
    r.app.set_value(Item::Region, 3);
    let st = r.app.store_mut();
    for (z, name) in ["ONE", "TWO"].iter().enumerate() {
        st.put_zone(z as u16, name.as_bytes(), ZONE_CFG).unwrap();
    }
    for (n, z) in (0..9).map(|n| (n, 0)).chain((20..26).map(|n| (n, 1))) {
        let mut c = channel(n, z);
        if n == 4 {
            c.flags = FLAG_PRIORITY | FLAG_RX_ONLY;
        }
        st.put(c).unwrap();
        st.put_position(n, Some(place(n))).unwrap();
    }
    for (z, pri) in [(0, [Some(4), None]), (1, [Some(21), Some(4)])] {
        let name = st.zone_name(z);
        st.put_zone(z, &name[..3], ferrite_app_c::data::ZoneCfg { pri, ..ZONE_CFG }).unwrap();
    }
    let mut s = *r.app.settings();
    (s.home_ch, s.fixed_on, s.fixed) = (Some(4), true, HERE);
    r.app.set_all(&s);
    for n in [4, 4, 22] {
        on(&mut r, n);
        r.run(2_000);
        r.tap(Key::Exit);
    }
    assert_eq!([0, 1, 2].map(|s| r.app.slot(s).chan), [Some(4), Some(4), Some(22)]);
    r.run(3_000);
    r
}

/// The active slot on channel `n`, from the zone list.
fn on(r: &mut Rig, n: u16) {
    let z = n / 20;
    r.app.key(Ev::Long(Key::Exit));
    r.tap(Key::Digit(z as u8 + 1));
    r.tap(Key::Digit((n - 20 * z) as u8 + 1));
}

/// The channel editor's Number: the next free one, `times`. Where the channel is then.
fn renumber(r: &mut Rig, times: usize) -> u16 {
    if r.app.screen() != Screen::ChEdit {
        r.tap(Key::Menu);
        r.tap(Key::Digit(8));
        assert_eq!(r.app.screen(), Screen::ChEdit);
        (0..20).for_each(|_| r.tap(Key::Down));
        (0..2).for_each(|_| r.tap(Key::Up));
    }
    (0..times).for_each(|_| r.tap(Key::Menu));
    r.app.slot(0).chan.unwrap_or(u16::MAX)
}

/// Everything there is of channel `n`, whatever its number: its record, its place, whether it is the home channel, the zones' priority
/// places it has, and the slots on it.
fn of(app: &App, n: u16) -> String {
    let st = app.store();
    let c = Channel { num: 0, ..st.get(n).unwrap_or_else(|| panic!("no channel {n}")) };
    let pri: Vec<_> = (0..st.zones()).map(|z| st.zone_cfg(z).pri.map(|p| p == Some(n))).collect();
    format!("{c:?} {:?} home {} pri {pri:?} slots {:?}", st.position(n), app.settings().home_ch == Some(n), [0, 1, 2].map(|s| app.slot(s).chan == Some(n)))
}

/// Nothing goes by number `n` any more: not after another channel is stored there either.
fn free(r: &mut Rig, n: u16) {
    assert!(!r.app.store().has(n));
    r.app.store_mut().put(channel(n, NO_ZONE)).unwrap();
    let st = r.app.store();
    assert!(st.position(n).is_none(), "{n}'s position");
    assert!((0..st.zones()).all(|z| !st.zone_cfg(z).pri.contains(&Some(n))), "{n} a priority channel");
    assert!(r.app.settings().home_ch != Some(n), "{n} the home channel");
    assert!((0..3).all(|s| r.app.slot(s).chan != Some(n)), "a slot on {n}");
    r.app.store_mut().delete(n).unwrap();
}

/// Two zones and this one channel.
fn with(c: Channel) -> Rig {
    let mut r = empty();
    for z in 0..2 {
        r.app.store_mut().put_zone(z, b"Z", ZONE_CFG).unwrap();
    }
    r.app.store_mut().put(c).unwrap();
    r
}

/// The editor's Number (EDIT-5): all of it at the new number, the other slot on it too; \* puts all of it back; after the power was off as
/// well.
#[test]
fn renumbered_in_the_editor() {
    let mut r = radio();
    let was = of(&r.app, 4);
    let n = renumber(&mut r, 1);
    assert_eq!(n, 9);
    assert_eq!(of(&r.app, 9), was);
    r.tap(Key::Star);
    assert_eq!(of(&r.app, 4), was, "undone");
    assert!(!r.app.store().has(9));
    // four numbers on, over the ones in between: 9, 10, 11, 12
    assert_eq!(renumber(&mut r, 4), 12);
    assert_eq!(of(&r.app, 12), was);
    for k in [4, 9, 10, 11] {
        free(&mut r, k);
    }
    r.app.save_now();
    let mut r = r.restart();
    r.run(3_000);
    assert_eq!(of(&r.app, 12), was, "after a restart");
    for k in [4, 9, 10, 11] {
        free(&mut r, k);
    }
}

/// One without a position gets none, and one far off, in the positions' other sector, keeps its own.
#[test]
fn any_two_numbers() {
    for (from, pos) in [(4, None), (4, Some(place(4))), (503, Some(place(4))), (999, Some(place(4)))] {
        let mut r = with(channel(from, 0));
        // every number up to the one it goes to is taken: past the positions' first sector, and round from the last to the first
        let to = [(4, 600), (503, 504), (999, 0)].iter().find(|t| t.0 == from).unwrap().1;
        for n in from + 1..to {
            r.app.store_mut().put(channel(n, 1)).unwrap();
        }
        r.app.store_mut().put_position(from, pos).unwrap();
        r.hold(Key::Star); // (V/M: the first channel there is)
        assert_eq!(r.app.slot(0).chan, Some(from));
        let was = of(&r.app, from);
        assert_eq!(renumber(&mut r, 1), to);
        assert_eq!(of(&r.app, to), was, "{from} to {to}");
        assert_eq!(r.app.store().position(to), pos);
    }
}

/// What is only in RAM: V/M's way back, the zone's last channel, Local's order, the recent ones.
#[test]
fn what_the_radio_remembers() {
    let mut r = radio();
    r.app.set_value(Item::LocalRange, 3);
    // slot C to its VFO from channel 4
    r.tap(Key::Exit);
    r.run(1_500);
    r.tap(Key::Exit);
    on(&mut r, 4);
    r.hold(Key::Star);
    assert_eq!(r.app.slot(2).chan, None);
    r.run(1_500);
    r.tap(Key::Exit);
    // slot B's went from 4 to the next zone with the home's keys: 4 is what zone ONE was left on
    r.run(1_500);
    r.tap(Key::Exit);
    let zone = |r: &mut Rig| {
        r.app.key(Ev::Down(Key::Side2));
        r.app.key(Ev::Down(Key::Exit));
        r.app.key(Ev::Up(Key::Exit));
        r.app.key(Ev::Up(Key::Side2));
        r.run(1_500);
    };
    zone(&mut r);
    assert_eq!(r.app.slot(1).chan, Some(20));
    r.tap(Key::Exit);
    r.run(1_500);
    r.tap(Key::Exit);
    r.run(1_500);
    let to = renumber(&mut r, 1);
    r.hold(Key::Exit);
    r.run(1_500);
    // B: back in its zone, on the same channel
    r.tap(Key::Exit);
    zone(&mut r);
    assert!(r.app.slot(1).local, "Local, after the last zone");
    zone(&mut r);
    assert_eq!(r.app.slot(1).chan, Some(to), "the zone's last one");
    r.run(1_500);
    r.tap(Key::Exit);
    r.hold(Key::Star);
    assert_eq!(r.app.slot(2).chan, Some(to), "V/M's");
}

/// A slot that something else has just now (APRS mode has C, a call on another channel of the zones has B) comes back on the channel as it
/// is then: with its new number, changed, or gone.
#[test]
fn a_slot_put_aside() {
    #[derive(Debug)]
    enum Way {
        Number,
        Changed,
        Deleted,
    }
    for way in [Way::Number, Way::Changed, Way::Deleted] {
        for aprs in [true, false] {
            let mut r = radio();
            let k = if aprs { 2 } else { 1 };
            if aprs {
                r.tap(Key::Exit);
                r.run(1_500);
                r.tap(Key::Exit);
                on(&mut r, 4);
                r.run(2_000);
                r.tap(Key::Exit);
                let mut s = *r.app.settings();
                s.set_callsign(b"Q0TEST");
                r.app.set_all(&s);
                r.app.set_value(Item::AprsMode, 1);
            } else {
                r.app.set_value(Item::Watch, 3);
                r.run(200);
                r.live.zone_heard = Some((1, 6));
                r.live.rx[1] = true;
            }
            r.run(1_000);
            assert_eq!(r.app.slot(k).chan, if aprs { None } else { Some(6) });
            let (mut n, mut f) = (4, channel(4, 0).rx);
            match way {
                Way::Number => n = renumber(&mut r, 1),
                Way::Changed => {
                    f = 14_600_000;
                    let c = Channel { rx: f, ..channel(4, 0) };
                    assert_eq!(ask(&mut r.app, msg::WRITE_MANY, &many(what::CHANNEL, &[(4, bytes(&c))])).0, 0);
                }
                Way::Deleted => assert_eq!(ask(&mut r.app, msg::DELETE, &[what::CHANNEL, 4, 0]).0, 0),
            }
            r.live.zone_heard = None;
            r.live.rx = [false; 3];
            r.app.set_value(Item::AprsMode, 0);
            r.run(15_000);
            let sl = r.app.slot(k);
            let want = if matches!(way, Way::Deleted) { None } else { Some(n) };
            assert_eq!((sl.chan, sl.f), (want, f), "{way:?}, APRS {aprs}");
        }
    }
}

/// The power gone at every write of a renumbering: the channel is there with its position, at the old number, the new one, or both, and is
/// a zone's priority channel by one that is there.
#[test]
fn cut_short() {
    let mut r = radio();
    r.app.save_now();
    let mem = r.chip.0.borrow().b.clone();
    let want = r.app.store().get(4).unwrap();
    for cut in 0.. {
        let chip = Chip::new();
        chip.0.borrow_mut().b = mem.clone();
        let mut r = Rig::on(chip);
        r.run(3_000);
        assert_eq!(r.app.slot(0).chan, Some(4));
        renumber(&mut r, 0);
        r.chip.cut_after(cut);
        // (the key alone: no pass of the main loop after it)
        r.app.key(Ev::Down(Key::Menu));
        r.app.key(Ev::Short(Key::Menu));
        let over = { let c = r.chip.0.borrow(); c.ops <= c.cut.unwrap() };
        let mut r = r.restart();
        r.run(3_000);
        let st = r.app.store();
        let there: Vec<u16> = [4, 9].into_iter().filter(|&n| st.has(n)).collect();
        assert!(!there.is_empty(), "cut at {cut}: neither");
        for &n in &there {
            assert_eq!(Channel { num: 4, ..st.get(n).unwrap() }, want, "cut at {cut}");
        }
        assert!(there.iter().any(|&n| st.position(n) == Some(place(4))), "cut at {cut}: {there:?} without a position");
        for (z, i) in [(0, 0), (1, 1)] {
            assert!(st.zone_cfg(z).pri[i].is_some_and(|n| there.contains(&n)), "cut at {cut}: zone {z}'s {:?}, {there:?}", st.zone_cfg(z).pri);
        }
        assert!(r.app.settings().home_ch.is_some_and(|n| there.contains(&n)), "cut at {cut}: home {:?}, {there:?}", r.app.settings().home_ch);
        if there == [9] {
            r.app.store_mut().put(channel(4, NO_ZONE)).unwrap();
            assert_eq!(r.app.store().position(4), None, "cut at {cut}");
        }
        if over {
            assert_eq!(there, [9]);
            assert!(cut > 4);
            break;
        }
    }
}

/// The chip, one of whose writes fails, or every one from there.
struct Bad(Chip, Rc<Cell<(u32, bool)>>);

impl Bad {
    fn ok(&self) -> bool {
        let (n, all) = self.1.get();
        self.1.set((if n == 0 && all { 0 } else { n.wrapping_sub(1) }, all));
        n != 0
    }
}

impl Flash for Bad {
    fn read(&self, a: u32, b: &mut [u8]) {
        self.0.read(a, b);
    }
    fn erase(&mut self, a: u32) -> Done {
        if self.ok() { self.0.erase(a) } else { Err(FAULT) }
    }
    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        if self.ok() { self.0.program(a, d) } else { Err(FAULT) }
    }
}

/// Each write refused by the chip in turn, that one alone or all after it as well: it is said, and the channel the slot is on is whole.
#[test]
fn a_write_that_fails() {
    for all in [false, true] {
        for bad in 0.. {
            let mut r = radio();
            r.run(8_000); // (the slots saved)
            let was = of(&r.app, 4);
            let (left, chip) = (Rc::new(Cell::new((u32::MAX, false))), r.restart().chip);
            let mut r = Rig { app: App::new(), chip: chip.clone(), now: 2_000, live: Live::new() };
            r.app.mount(Box::leak(Box::new(Bad(chip, left.clone()))));
            r.run(8_000);
            renumber(&mut r, 0);
            left.set((bad, all));
            r.app.key(Ev::Down(Key::Menu));
            r.app.key(Ev::Short(Key::Menu));
            let over = (1..1_000).contains(&left.replace((u32::MAX, false)).0);
            let n = r.app.slot(0).chan.unwrap();
            assert_eq!(r.app.store().position(n), Some(place(4)), "the one the slot is on, {n}, write {bad}, {all}");
            let said = [r.words().contains("Not saved"), r.words().contains("Old number kept")];
            match n {
                // (one that failed and was right the next time is no failure)
                9 if said == [false; 2] => {
                    assert_eq!(of(&r.app, 9), was, "write {bad}, {all}");
                    assert!(!r.app.store().has(4), "write {bad}, {all}");
                }
                9 => assert_eq!(r.app.store().get(9), Some(Channel { num: 9, flags: FLAG_PRIORITY | FLAG_RX_ONLY, ..channel(4, 0) })),
                _ => {
                    assert!(said[0], "write {bad}, {all}: {}", r.words());
                    assert_eq!(of(&r.app, 4), was, "write {bad}, {all}");
                }
            }
            if over {
                assert!(bad > 6 && said == [false; 2]);
                break;
            }
        }
    }
}

/// The editor opened while a scan runs (MENU 8 at home, or Console's hold SLOT): the scan ends, or the next change
/// went into whichever channel it had come to.
#[test]
fn the_editor_and_a_scan() {
    for console in [false, true] {
        let mut r = radio();
        r.run(2_000);
        let was: Vec<_> = r.app.store().nums().map(|n| r.app.store().get(n).unwrap()).collect();
        r.tap(Key::Side2);
        assert!(r.app.scanning());
        r.run(700);
        r.tap(Key::Exit);
        assert!(r.app.scanning() && r.app.screen() == Screen::Home);
        if console {
            r.hold(Key::Slot);
        } else {
            r.tap(Key::Menu);
            r.tap(Key::Digit(8));
        }
        assert_eq!((r.app.screen(), r.app.scanning(), r.app.slot(0).chan), (Screen::ChEdit, false, Some(4)), "where it started");
        r.run(5_000);
        let n = 4;
        let to = renumber(&mut r, 1);
        for c in was {
            let at = if c.num == n { to } else { c.num };
            assert_eq!(r.app.store().get(at), Some(Channel { num: at, ..c }));
        }
    }
}

/// Moved to another zone and its frequency stepped in the editor, and undone: the position stays, and the priority places. Copied (hold 9
/// to the VFO, MENU 8 to save that): a new channel, without them (as Ferrite's), also at the number of one deleted that had a position.
/// Deleted from the list (Ferrite's CHAN-13: asked, no undo): nothing is left of it.
#[test]
fn moved_copied_deleted() {
    let mut r = radio();
    let was = of(&r.app, 4);
    r.tap(Key::Menu);
    r.tap(Key::Digit(8));
    let step = |r: &mut Rig| {
        r.app.key(Ev::Down(Key::Side2));
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
        r.app.key(Ev::Up(Key::Side2));
        r.run(2_000);
    };
    step(&mut r); // (the first cell: its zone)
    assert_eq!(r.app.store().get(4).unwrap().zone, 1);
    assert_eq!(of(&r.app, 4), was.replace("zone: 0", "zone: 1"));
    r.tap(Key::Star);
    r.run(2_000);
    assert_eq!(of(&r.app, 4), was);
    r.hold(Key::Exit);
    // copied to where 5 was
    assert_eq!(ask(&mut r.app, msg::DELETE, &[what::CHANNEL, 5, 0]).0, 0);
    r.run(2_000);
    r.hold(Key::Digit(9));
    assert_eq!(r.app.slot(0).chan, None);
    r.tap(Key::Menu);
    r.tap(Key::Digit(8));
    assert_eq!(r.app.screen(), Screen::Save);
    r.tap(Key::Up); // (its last row: Save)
    for _ in 0..8 {
        if r.app.store().has(5) {
            break;
        }
        r.tap(Key::Menu);
        r.tap(Key::Up);
    }
    let c = r.app.store().get(5).unwrap();
    assert_eq!((c.rx, c.cfg.rx_tone, r.app.store().position(5)), (channel(4, 0).rx, channel(4, 0).cfg.rx_tone, None));
    assert_eq!(r.app.store().position(4), Some(place(4)));
    assert!((0..2).all(|z| !r.app.store().zone_cfg(z).pri.contains(&Some(5))));
    // deleted
    r.hold(Key::Exit);
    on(&mut r, 4);
    r.app.key(Ev::Long(Key::Exit));
    r.tap(Key::Digit(1));
    (0..4).for_each(|_| r.tap(Key::Down));
    let n = r.app.store().count();
    r.tap(Key::Star);
    assert_eq!(r.app.screen(), Screen::Confirm);
    assert!(r.app.store().has(4), "asked first");
    r.tap(Key::Menu);
    r.run(1_000);
    assert_eq!((r.app.store().count(), r.app.store().has(4)), (n - 1, false), "{}", r.words());
    assert_eq!([0, 1, 2].map(|s| r.app.slot(s).chan), [None, None, Some(22)]);
    assert_eq!(r.app.settings().home_ch, None);
    r.app.store_mut().put(channel(4, 0)).unwrap();
    assert_eq!(r.app.store().position(4), None, "another one there");
}

/// Console's way (channels.svelte.ts): in a session the old one deleted and the new one written, the zones with their priority places, then
/// the positions of the new numbers; two exchanged as well. The same as the radio's own, but the slots, which are left on a VFO.
#[test]
fn by_console() {
    let write = |r: &mut Rig, b: Vec<u8>| assert_eq!(ask(&mut r.app, msg::WRITE_MANY, &b).0, 0);
    let pos = |p: Pos| [p.lat.to_le_bytes(), p.lon.to_le_bytes()].concat();
    let mut r = radio();
    let (four, six) = (r.app.store().get(4).unwrap(), r.app.store().get(6).unwrap());
    write(&mut r, many(what::CHANNEL, &[(4, vec![]), (30, bytes(&four))]));
    // (the cable pulled here: the channel is there, without its position until Console writes again)
    assert_eq!(r.app.store().position(30), None);
    write(&mut r, many(what::POSITION, &[(30, pos(place(4)))]));
    assert_eq!((r.app.store().get(30), r.app.store().position(30)), (Some(Channel { num: 30, ..four }), Some(place(4))));
    assert_eq!(r.app.store().position(4), None);
    // exchanged
    write(&mut r, many(what::CHANNEL, &[(6, bytes(&four)), (30, bytes(&six))]));
    write(&mut r, many(what::POSITION, &[(6, pos(place(4))), (30, pos(place(6)))]));
    let mut r = { r.app.save_now(); r.restart() };
    r.run(3_000);
    let st = r.app.store();
    assert_eq!((st.get(6).unwrap().rx, st.position(6), st.get(30).unwrap().rx, st.position(30)), (four.rx, Some(place(4)), six.rx, Some(place(6))));
}

/// Console's session for these, whole: BEGIN, each record in a frame of its own, END. The radio runs on between the frames.
fn session(r: &mut Rig, recs: &[(u16, Vec<u8>)]) {
    assert_eq!(ask(&mut r.app, msg::BEGIN, &(recs.len() as u16).to_le_bytes()).0, 0);
    for x in recs {
        assert_eq!(ask(&mut r.app, msg::WRITE_MANY, &many(what::CHANNEL, std::slice::from_ref(x))).0, 0);
        r.run(300);
    }
    assert_eq!(ask(&mut r.app, msg::END, &[]).0, 0);
}

/// What has a slot elsewhere while its own channel, 4, is given another number.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Has {
    Nothing,
    /// V/M: the slot on its VFO, its channel the way back.
    Vfo,
    Call,
    Scan,
    Hf,
    Aprs,
    Pager,
}
const ALL: [Has; 7] = [Has::Nothing, Has::Vfo, Has::Call, Has::Scan, Has::Hf, Has::Aprs, Has::Pager];

impl Has {
    /// Taken: the slot, which was on channel 4.
    fn take(self, r: &mut Rig) -> usize {
        match self {
            Has::Nothing => return 0,
            Has::Vfo => r.hold(Key::Star),
            Has::Call => {
                r.app.set_value(Item::Watch, 3);
                r.run(200);
                r.live.zone_heard = Some((1, 6));
                r.live.rx[1] = true;
            }
            Has::Scan => r.tap(Key::Side2),
            Has::Hf => assert_eq!(r.menu("033"), Screen::Hf),
            Has::Aprs | Has::Pager => {
                r.tap(Key::Exit);
                r.run(1_500);
                r.tap(Key::Exit);
                on(r, 4);
                r.run(2_000);
                let mut s = *r.app.settings();
                s.set_callsign(b"Q0TEST");
                r.app.set_all(&s);
                r.app.set_value(if self == Has::Aprs { Item::AprsMode } else { Item::Pocsag }, 1);
            }
        }
        r.run(700);
        let k = match self {
            Has::Call => 1,
            Has::Aprs | Has::Pager => 2,
            _ => 0,
        };
        assert_ne!(r.app.slot(k).chan, Some(4), "{self:?}");
        k
    }

    fn give_back(self, r: &mut Rig) {
        match self {
            Has::Nothing => {}
            Has::Vfo => r.hold(Key::Star),
            Has::Call => (r.live.zone_heard, r.live.rx) = (None, [false; 3]),
            Has::Scan => {
                r.tap(Key::Exit);
                r.tap(Key::Side2);
                assert!(!r.app.scanning());
            }
            Has::Hf => r.hold(Key::Exit),
            Has::Aprs => r.app.set_value(Item::AprsMode, 0),
            Has::Pager => r.app.set_value(Item::Pocsag, 0),
        }
        r.run(15_000);
    }
}

/// A slot's own channel renumbered by Console (it deletes the one and writes the other) while something has the slot elsewhere: the slot
/// goes back to its channel at the new number, not to the VFO; after a restart too. One deleted for good is no channel's, one that another
/// takes the number of isn't that one's, and a session after it remembers nothing.
#[test]
fn renumbered_by_console_under_something() {
    let mut bad = vec![];
    for has in ALL {
        let mut r = radio();
        let k = has.take(&mut r);
        let four = r.app.store().get(4).unwrap();
        session(&mut r, &[(4, vec![]), (30, bytes(&four))]);
        if !matches!(has, Has::Nothing | Has::Vfo) {
            assert_ne!(r.app.slot(k).chan, Some(30), "{has:?} still has it");
        }
        has.give_back(&mut r);
        let sl = r.app.slot(k);
        if (sl.chan, sl.f, sl.tone) != (Some(30), four.rx, four.cfg.tx_tone) {
            bad.push(format!("{has:?}: {:?}", sl.chan));
        }
        r.app.save_now();
        let mut r = r.restart();
        r.run(3_000);
        if r.app.slot(k).chan != Some(30) {
            bad.push(format!("{has:?}, after a restart: {:?}", r.app.slot(k).chan));
        }

        // deleted, and another channel written: not that one
        let mut r = radio();
        let k = has.take(&mut r);
        session(&mut r, &[(4, vec![]), (30, bytes(&Channel { rx: 14_600_000, ..four }))]);
        has.give_back(&mut r);
        let none = if has == Has::Vfo { Some(0) } else { None }; // (V/M without a way back: the first channel there is)
        assert_eq!(r.app.slot(k).chan, none, "{has:?}, deleted");

        // the same channel in the next session: a new one
        let mut r = radio();
        let k = has.take(&mut r);
        session(&mut r, &[(4, vec![])]);
        session(&mut r, &[(30, bytes(&four))]);
        has.give_back(&mut r);
        assert_eq!(r.app.slot(k).chan, none, "{has:?}, another session");
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// The same in the radio's own editor, for what lets it be opened: a slot that isn't the active one is on a call in the zones, or slot C is
/// APRS mode's or the pager's; and the active slot's V/M.
#[test]
fn renumbered_in_the_editor_under_something() {
    for has in [Has::Call, Has::Aprs, Has::Pager] {
        let mut r = radio();
        let four = r.app.store().get(4).unwrap();
        let k = has.take(&mut r);
        while r.app.active() != 0 {
            r.tap(Key::Exit);
            r.run(1_500);
        }
        assert_eq!(r.app.slot(0).chan, Some(4));
        let n = renumber(&mut r, 1);
        assert_ne!(n, 4);
        has.give_back(&mut r);
        assert_eq!((r.app.slot(k).chan, r.app.slot(k).f), (Some(n), four.rx), "{has:?}");
    }
}
