//! Receiving, channels and scanning: Ferrite's functions of 0 1, 0 2 and 0 4 that came with v0.90.
use super::*;
use ferrite_ui_c::fb::FrameBuffer;
use ferrite_ui_c::gfx::GREEN;
use rt880_app::model::Item;

/// A card on a signal, as Ferrite's (HOME-2): the framed RX on the active one, green, the S-meter in its colours only while
/// the squelch is open, and the others' border green.
#[test]
fn a_receiving_card_says_rx() {
    let _t = theme_lock();
    let mut r = Rt880::new();
    let mut fb = FrameBuffer::new();
    r.app.set_value(Item::Layout, 0);
    r.app.set_value(Item::Light, 0);
    r.app.tick(9_000, &quiet());
    r.app.render(&mut fb);
    let mut at = |r: &mut Rt880, ms: u32, rx: [bool; 3]| {
        r.app.tick(ms, &Live { rx, rssi: [-70; 3], ..quiet() });
        r.app.render(&mut fb);
        // green in the active card's first row, right half, and in its S-meter's first blocks
        let n = |y: core::ops::Range<usize>, x: core::ops::Range<usize>| y.flat_map(|y| x.clone().map(move |x| (x, y))).filter(|&(x, y)| fb.px[y * 240 + x] == GREEN).count();
        (n(28..50, 150..232), n(90..150, 8..120))
    };
    assert_eq!(at(&mut r, 9_100, [false; 3]), (0, 0), "shut: a signal under the squelch is grey");
    let open = at(&mut r, 9_200, [true, false, false]);
    assert!(open.0 > 60 && open.1 > 60, "{open:?}");
    assert!(drawn(&mut r).is_empty() || drawn(&mut r).iter().all(|w| w != "busy"));
    assert_eq!(at(&mut r, 9_300, [false; 3]), (0, 0));
}

// ---- What the channels, scans and lists keep past the channel table ----

/// Made up, on the globe and near nobody: 0.01 degree of latitude is 1.11 km.
const HERE: (i32, i32) = (471_000_000, 82_000_000);

fn pos(dlat: i32, dlon: i32) -> Vec<u8> {
    let mut b = (HERE.0 + dlat * 100_000).to_le_bytes().to_vec();
    b.extend((HERE.1 + dlon * 100_000).to_le_bytes());
    b
}

fn put_pos(r: &mut Rt880, num: u16, dlat: i32, dlon: i32) {
    let mut c = Console::open(r);
    let a = c.one(r, msg::WRITE_MANY, &many(what::POSITION, &[(num, pos(dlat, dlon))]));
    assert_eq!(a.status, Status::Ok as u8, "{:?}", a.rest);
}

/// The radio's place set from Console, as Settings has it (0 6 9).
fn place_here(r: &mut Rt880) {
    console_sets(r, |s| {
        s.fixed = ferrite_app_c::data::Pos { lat: HERE.0, lon: HERE.1 };
        s.fixed_on = true;
    });
    r.app.tick(r.app.last_input() + 4_000, &quiet());
}

fn preset_rec(name: &str, start: u32, end: u32, skips: u8) -> Vec<u8> {
    ferrite_console_core::presets::preset_record(&ferrite_app_c::data::RangePreset { name: ferrite_ui_c::text::Buf::from(name.as_bytes()), start, end, step: 10, mode: 1, narrow: true, skips, resume: 0 })
}

/// LINK-53: a channel's position is Console's, as a Ferrite radio keeps it: written, read back, cleared with an empty one,
/// kept over a restart, gone with its channel. The same answers as Ferrite's own radio side, the refusals too.
#[test]
fn channels_have_positions() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    let mut same = |c: &mut Console, r: &mut Rt880, ty: u8, p: &[u8]| {
        let (ours, theirs) = both(c, r, &mut f, ty, p);
        assert_eq!(ours, theirs, "{ty:02x} {p:02x?}");
        ours
    };
    same(&mut c, &mut r, msg::READ_MANY, &read_many_p(what::POSITION, 0, 4000));
    same(&mut c, &mut r, msg::WRITE_MANY, &many(what::POSITION, &[(0, pos(1, 0)), (3, pos(-5, 7)), (25, pos(0, 0))]));
    let a = same(&mut c, &mut r, msg::READ_MANY, &read_many_p(what::POSITION, 0, 4000));
    assert_eq!(records(&a.1).1, [(0, pos(1, 0)), (3, pos(-5, 7)), (25, pos(0, 0))]);
    for bad in [vec![0; 3], [910_000_000i32.to_le_bytes(), 0i32.to_le_bytes()].concat(), [0i32.to_le_bytes(), (-1_810_000_000i32).to_le_bytes()].concat()] {
        same(&mut c, &mut r, msg::WRITE_MANY, &many(what::POSITION, &[(1, bad)]));
    }
    // cleared, changed (written where it is or not: the newest counts), and a whole table's worth of changes
    same(&mut c, &mut r, msg::WRITE_MANY, &many(what::POSITION, &[(0, vec![])]));
    for k in 0..1200 {
        let a = c.one(&mut r, msg::WRITE_MANY, &many(what::POSITION, &[(3, pos(k, -k))]));
        assert_eq!(a.status, 0, "{k}");
    }
    let _ = f.ask(msg::WRITE_MANY, &many(what::POSITION, &[(3, pos(1199, -1199))]));
    let read = |c: &mut Console, r: &mut Rt880, f: &mut RadioSide| {
        let (ours, theirs) = both(c, r, f, msg::READ_MANY, &read_many_p(what::POSITION, 0, 4000));
        assert_eq!(ours, theirs);
        records(&ours.1).1
    };
    let want = [(3, pos(1199, -1199)), (25, pos(0, 0))];
    assert_eq!(read(&mut c, &mut r, &mut f), want);
    r.restart();
    let mut c = Console::open(&mut r);
    assert_eq!(read(&mut c, &mut r, &mut f), want, "after a restart");
    // gone with its channel, and not the next one's under that number
    let rec = all_records(&mut c, &mut r, what::CHANNEL, 4)[3].1.clone();
    assert_eq!(c.one(&mut r, msg::DELETE, &[what::CHANNEL, 3, 0]).status, 0);
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::CHANNEL, &[(3, rec)])).status, 0);
    assert!(r.app.store().position(3).is_none());
    r.restart();
    assert!(r.app.store().position(3).is_none() && r.app.store().position(25).is_some());
}

/// LINK-58: the range presets and their skipped frequencies as Console writes and reads them, against Ferrite's radio side.
#[test]
fn range_presets_are_consoles() {
    let mut r = Rt880::new();
    let mut c = Console::open(&mut r);
    let mut f = ferrite_radio_with(&mut c, &mut r);
    // (Ferrite's sample may have presets of its own: both start empty)
    while f.ask(msg::DELETE, &[what::PRESET, 0, 0]).0 == 0 {}
    let mut same = |c: &mut Console, r: &mut Rt880, ty: u8, p: &[u8]| {
        let (ours, theirs) = both(c, r, &mut f, ty, p);
        assert_eq!(ours, theirs, "{ty:02x} {p:02x?}");
        ours
    };
    let skips = |l: &[u32]| l.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<_>>();
    for (i, (name, lo, hi)) in [("2 m", 14_400_000, 14_600_000), ("70 cm", 43_000_000, 44_000_000), ("Air", 11_800_000, 13_700_000)].iter().enumerate() {
        same(&mut c, &mut r, msg::WRITE_MANY, &many(what::PRESET, &[(i as u16, preset_rec(name, *lo, *hi, 0))]));
    }
    same(&mut c, &mut r, msg::WRITE_MANY, &many(what::PRESET_SKIPS, &[(0, skips(&[14_450_000, 14_460_000])), (2, skips(&[12_150_000]))]));
    for (i, bad) in [(9, preset_rec("x", 14_400_000, 14_600_000, 0)), (0, preset_rec("x", 14_600_000, 14_400_000, 0)), (0, preset_rec("x", 100, 14_400_000, 0)), (0, vec![1, 2]), (0, preset_rec("a\u{1}", 14_400_000, 14_600_000, 0))] {
        same(&mut c, &mut r, msg::WRITE_MANY, &many(what::PRESET, &[(i, bad)]));
    }
    for bad in [skips(&[14_700_000]), skips(&[14_450_000, 14_450_000]), vec![1, 2, 3], skips(&(0..49).map(|k| 14_400_000 + k).collect::<Vec<_>>())] {
        same(&mut c, &mut r, msg::WRITE_MANY, &many(what::PRESET_SKIPS, &[(0, bad)]));
    }
    for w in [what::PRESET, what::PRESET_SKIPS] {
        let a = same(&mut c, &mut r, msg::READ_MANY, &read_many_p(w, 0, 100));
        assert!(records(&a.1).1.len() >= 2, "{w}");
        same(&mut c, &mut r, msg::USED, &[w]);
    }
    // the first deleted: the others move down with their skips
    same(&mut c, &mut r, msg::DELETE, &[what::PRESET, 0, 0]);
    let a = same(&mut c, &mut r, msg::READ_MANY, &read_many_p(what::PRESET_SKIPS, 0, 100));
    assert_eq!(records(&a.1).1, [(1, skips(&[12_150_000]))]);
    let a = same(&mut c, &mut r, msg::READ_MANY, &read_many_p(what::PRESET, 0, 100));
    r.restart();
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::READ_MANY, &read_many_p(what::PRESET, 0, 100)).rest, a.1, "kept");
    assert_eq!((0..3).map(|i| r.app.store().preset(i).map(|p| (p.start, p.skips))).collect::<Vec<_>>(), [Some((43_000_000, 0)), Some((11_800_000, 1)), None]);
}

/// The power cut at every erase and program of a change to them: the old or the new after it, and everything else as it was.
#[test]
fn a_cut_leaves_positions_and_presets_whole() {
    use rt880_app::store::{preset_load, PRESET_CAP};
    let preset = |k: u32| preset_load(&preset_rec("Range", 14_400_000 + k * 1000, 14_600_000, 0)).unwrap();
    let full = || {
        let mut r = Rt880::new();
        let st = r.app.store_mut();
        for n in 0..26 {
            st.put_position(n, Some(rt880_app::place::Pos { lat: n as i32, lon: -(n as i32) })).unwrap();
        }
        for i in 0..PRESET_CAP {
            st.put_preset(i, &preset(i as u32)).unwrap();
            st.add_preset_skip(i, 14_500_000 + i as u32).unwrap();
        }
        // the sector's free places used up: the next change writes it anew
        for k in 0..470 {
            st.put_position(5, Some(rt880_app::place::Pos { lat: 5, lon: k })).unwrap();
        }
        st.put_position(5, Some(rt880_app::place::Pos { lat: 5, lon: -5 })).unwrap();
        r
    };
    type State = (Vec<Option<(i32, i32)>>, Vec<Option<(u32, u32)>>);
    let state = |r: &Rt880| -> State {
        let st = r.app.store();
        ((0..26).map(|n| st.position(n).map(|p| (p.lat, p.lon))).collect(), (0..PRESET_CAP).map(|i| st.preset(i).map(|p| (p.start, st.preset_skip(i, 0).unwrap_or(0)))).collect())
    };
    type Change = fn(&mut rt880_app::store::Store) -> Result<(), &'static str>;
    let changes: [(&str, Change); 6] = [
        ("a position", |st| (0..60).try_for_each(|k| st.put_position(7, Some(rt880_app::place::Pos { lat: 7, lon: if k == 59 { 70 } else { -7 } })))),
        ("one cleared", |st| st.put_position(7, None)),
        ("a preset", |st| {
            let mut q = st.preset(3).unwrap();
            q.start += 7;
            st.put_preset(3, &q)
        }),
        ("one deleted", |st| st.delete_preset(3)),
        ("a skip", |st| st.add_preset_skip(3, 14_555_000)),
        ("a channel deleted", |st| st.delete(7)),
    ];
    // (its flash copied for each cut)
    let made = full().spi;
    let full = || {
        let c = made.0.borrow();
        Rt880::on(Spi(Rc::new(RefCell::new(Chip { sectors: c.sectors.clone(), ..Chip::default() }))))
    };
    for (name, change) in changes {
        let mut r = full();
        let (old, ops) = (state(&r), r.spi.ops());
        change(r.app.store_mut()).unwrap();
        let (new, total) = (state(&r), r.spi.ops() - ops);
        r.restart();
        assert!(state(&r) == new, "{name}: kept");
        let step = (total / 40).max(1);
        for cut in (0..=total).step_by(step as usize) {
            let mut r = full();
            r.spi.cut_after(Some(cut));
            let _ = change(r.app.store_mut());
            r.spi.cut_after(None);
            r.restart();
            let got = state(&r);
            assert!(got == old || got == new, "{name}, cut after {cut} of {total}: {got:?}");
            // and it takes changes again
            r.app.store_mut().put_position(9, None).unwrap();
            r.app.store_mut().put_preset(0, &preset(99)).unwrap();
            r.restart();
            assert_eq!((r.app.store().position(9), r.app.store().preset(0).unwrap().start), (None, 14_499_000), "{name}, cut after {cut}");
        }
    }
}

// ---- What the screens say ----

/// Every text on the screen, as it is drawn whole for Console's live view.
fn shown(r: &mut Rt880) -> Vec<String> {
    use ferrite_console_core::ui::Item;
    let mut c = Console::open(r);
    readback_what(&mut c, r, 3).items.iter().filter_map(|i| if let Item::Text { s, .. } = i { Some(s.clone()) } else { None }).collect()
}

fn has(r: &mut Rt880, want: &str) {
    let t = shown(r);
    assert!(t.iter().any(|s| s.contains(want)), "{want:?} in {t:?}");
}

/// What the toast says.
fn says(r: &mut Rt880, want: &str) {
    let mut c = Console::open(r);
    let t = readback(&mut c, r).toast.map(|t| format!("{}|{}", t.head, t.body));
    assert!(t.as_deref().is_some_and(|t| t.contains(want)), "{want:?} in {t:?}");
}

fn has_not(r: &mut Rt880, not: &str) {
    let t = shown(r);
    assert!(!t.iter().any(|s| s.contains(not)), "{not:?} in {t:?}");
}

/// SIDE2 held, a key pressed.
fn side2(r: &mut Rt880, k: Key) {
    r.app.key(Ev::Down(Key::Side2));
    r.app.key(Ev::Down(k));
    r.app.key(Ev::Up(k));
    r.app.key(Ev::Up(Key::Side2));
}

/// MENU 0 4 7 (FOX-1): the level, its peak and its history as Ferrite's screen has them (its own cov/fox.rs), the receiver
/// kept on the slot, the display lit.
#[test]
fn fox_hunt() {
    let _t = theme_lock();
    let mut r = three_zones();
    r.app.set_value(Item::Watch, 2);
    r.app.set_value(Item::Light, 1);
    r.app.set_value(Item::BattSave, 3);
    assert!(r.app.watch_mask() != 0);
    assert_eq!(menu(&mut r, "047").0, Screen::Fox);
    assert!(r.app.hunting() && r.app.watch_mask() == 0 && !r.app.zones_on());
    has(&mut r, "No reading yet");
    let mut t = r.app.last_input();
    let a = r.app.active();
    let mut read = |r: &mut Rt880, levels: &[(i16, u32)]| {
        for &(dbm, ms) in levels {
            for _ in 0..ms / 20 {
                t += 20;
                let mut l = Live { rssi: [-127; 3], ..quiet() };
                l.rssi[a] = dbm;
                r.app.tick(t, &l);
            }
        }
    };
    read(&mut r, &[(-110, 2000), (-70, 300), (-95, 1000)]);
    has(&mut r, "Peak -70");
    has(&mut r, "-112 to -68 dBm");
    has(&mut r, "-95");
    has(&mut r, "10 s");
    tap(&mut r, Key::Digit(2));
    read(&mut r, &[(-95, 100)]);
    has(&mut r, "Peak -95");
    has(&mut r, "-112 to -68 dBm"); // 2 keeps the graph
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    read(&mut r, &[(-95, 100)]);
    has(&mut r, "20 s");
    has(&mut r, "-105 to -85 dBm");
    for _ in 0..5 {
        r.app.key(Ev::Down(Key::Down));
        r.app.key(Ev::Up(Key::Down));
    }
    read(&mut r, &[(-110, 500), (-70, 100)]);
    has(&mut r, "5 s");
    tap(&mut r, Key::Digit(1));
    read(&mut r, &[(-90, 500)]);
    has(&mut r, "Peak -90");
    // the display stays lit past its time, and the graph keeps its length
    read(&mut r, &[(-90, 120_000)]);
    assert!(!r.app.dark());
    has(&mut r, "-100 to -80 dBm");
    // a pass that took long: the time line is kept
    r.app.tick(r.app.last_input() + 500_000, &Live { rssi: [-60; 3], ..quiet() });
    has(&mut r, "-70 to -50 dBm");
    tap(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Group(4));
    assert!(r.app.watch_mask() != 0 && !r.app.hunting());
    // opened over a scan: it stops
    hold(&mut r, Key::Exit);
    tap(&mut r, Key::Side2);
    assert!(r.app.scanning());
    assert_eq!(menu(&mut r, "047").0, Screen::Fox);
    assert!(!r.app.scanning());
}

/// 0 1 4 (SCAN-26, SCAN-27): a preset made, changed and scanned on the radio, and what Console reads of it.
#[test]
fn range_presets_on_the_radio() {
    let _t = theme_lock();
    let mut r = three_zones();
    assert_eq!(menu(&mut r, "014").0, Screen::Ranges);
    has(&mut r, "No range presets");
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::Range(0));
    has(&mut r, "New range");
    let down = |r: &mut Rt880, n: usize| {
        for _ in 0..n {
            r.app.key(Ev::Down(Key::Down));
            r.app.key(Ev::Up(Key::Down));
        }
    };
    let settle = |r: &mut Rt880| r.app.tick(r.app.last_input() + 5_000, &quiet());
    let kept = |r: &Rt880, i: u8| r.app.store().preset(i).map(|p| (p.start, p.end, p.step, p.mode, p.resume)).unwrap();
    // its edges typed; an end before the start isn't taken
    down(&mut r, 2);
    tap(&mut r, Key::Menu);
    typed(&mut r, "14300000");
    if r.app.screen() == Screen::Entry { tap(&mut r, Key::Menu) }
    says(&mut r, "Out of range");
    while r.app.screen() == Screen::Entry { tap(&mut r, Key::Exit) }
    assert_eq!(r.app.screen(), Screen::Range(0));
    tap(&mut r, Key::Menu);
    typed(&mut r, "14500000");
    if r.app.screen() == Screen::Entry { tap(&mut r, Key::Menu) }
    assert_eq!(r.app.screen(), Screen::Range(0));
    settle(&mut r);
    assert_eq!(kept(&r, 0), (14_400_000, 14_500_000, 10, 1, 0));
    // SIDE2 and ▲▼ change a value, saved once it is left alone: the start by 100 kHz, the step, the mode, the resume rule
    r.app.key(Ev::Down(Key::Up));
    side2(&mut r, Key::Up);
    down(&mut r, 2);
    side2(&mut r, Key::Down);
    down(&mut r, 1);
    side2(&mut r, Key::Up);
    down(&mut r, 1);
    side2(&mut r, Key::Up);
    assert_eq!(kept(&r, 0).0, 14_400_000, "held");
    has(&mut r, "144.100-145 MHz");
    settle(&mut r);
    let k = kept(&r, 0);
    assert_eq!((k.0, k.1, k.2), (14_410_000, 14_500_000, 9));
    assert!(k.3 != 1 && k.4 == 1, "{k:?}");
    // the name, and all of it as Console reads it
    down(&mut r, 2);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Text);
    tap(&mut r, Key::Exit);
    if r.app.screen() == Screen::Text { tap(&mut r, Key::Exit) }
    r.app.save_now();
    let mut c = Console::open(&mut r);
    let a = c.one(&mut r, msg::READ_MANY, &read_many_p(what::PRESET, 0, 200));
    assert_eq!(records(&a.rest).1.len(), 1);
    // a scan of it (SIDE2): the slot on it, its steps within it, home with EXIT
    assert_eq!(menu(&mut r, "014").0, Screen::Ranges);
    has(&mut r, "144.100-145 MHz");
    tap(&mut r, Key::Side2);
    assert!(r.app.scanning());
    let a = r.app.active();
    assert_eq!((r.app.slot(a).chan, r.app.slot(a).mode), (None, k.3));
    let mut ear = Ear::new(r.app.last_input() + 20);
    ear.run(&mut r, 3_000, &[]);
    assert!(ear.been.len() > 20 && ear.been.iter().all(|x| (14_410_000..=14_500_000).contains(&x.1)), "{:?}", ear.been);
    // a stop there; # and the scan never stops on it again: the preset's list, Console's too
    let f = ear.been.last().unwrap().1 + 2 * (ear.been[1].1 - ear.been[0].1);
    ear.run(&mut r, 1_000, &[(f, 0)]);
    assert_eq!((r.app.scanning(), r.app.slot(a).f), (true, f));
    r.app.key(Ev::Down(Key::Hash));
    r.app.key(Ev::Short(Key::Hash));
    r.app.key(Ev::Up(Key::Hash));
    says(&mut r, "by this preset");
    assert_eq!(r.app.store().preset_skip(0, 0), Some(f));
    ear.been.clear();
    ear.run(&mut r, 15_000, &[(f, 0)]);
    assert!(ear.been.len() > 60 && ear.visits(f).len() <= 1, "{} {:?}", ear.been.len(), ear.visits(f));
    // deleted, asked first: the scan of it stops
    tap(&mut r, Key::Exit);
    assert_eq!(menu(&mut r, "014").0, Screen::Ranges);
    tap(&mut r, Key::Star);
    assert_eq!(r.app.screen(), Screen::Confirm);
    tap(&mut r, Key::Menu);
    says(&mut r, "Deleted");
    assert_eq!((r.app.store().presets(), r.app.scanning(), r.app.screen()), (0, false, Screen::Ranges));
    // sixteen of them, no more
    for _ in 0..16 {
        tap(&mut r, Key::Hash);
        tap(&mut r, Key::Exit);
    }
    assert_eq!(r.app.store().presets(), 16);
    tap(&mut r, Key::Hash);
    says(&mut r, "16 presets");
}

/// 0 1 5 (SCAN-17.1): what * skips in a scan is this scan's alone, and MENU there lets one back in, # all of them.
#[test]
fn a_scans_skips() {
    let _t = theme_lock();
    let (mut r, mut ear) = pmr_scan();
    r.app.set_value(Item::Priority, 0);
    r.app.set_value(Item::Resume, 0);
    let pmr = |k: u32| 44_600_625 + 1250 * k;
    for k in [3, 7] {
        ear.run(&mut r, 4_000, &[(pmr(k), 0)]);
        assert_eq!(r.app.slot(2).f, pmr(k));
        tap(&mut r, Key::Star);
    }
    ear.been.clear();
    ear.run(&mut r, 6_000, &[(pmr(3), 0), (pmr(7), 0)]);
    assert!(ear.been.len() > 30 && ear.visits(pmr(3)).is_empty() && ear.visits(pmr(7)).is_empty());
    assert!(!r.app.store().in_zone(2).any(|c| c.flags != 0 && c.rx == pmr(3)), "not in the channel's record");
    // (over the scan, which goes on)
    let open = |r: &mut Rt880| {
        hold(r, Key::Exit);
        tap(r, Key::Menu);
        typed(r, "015");
        assert_eq!((r.app.screen(), r.app.scanning()), (Screen::Skips, true));
    };
    open(&mut r);
    has(&mut r, "2 skipped");
    has(&mut r, "446.043");
    tap(&mut r, Key::Menu);
    has(&mut r, "1 skipped");
    ear.been.clear();
    ear.run(&mut r, 3_000, &[]);
    assert_eq!((ear.visits(pmr(3)).is_empty(), ear.visits(pmr(7)).is_empty()), (false, true));
    tap(&mut r, Key::Hash);
    assert_eq!(r.app.screen(), Screen::Confirm);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Skips);
    ear.been.clear();
    ear.run(&mut r, 3_000, &[]);
    assert!(!ear.visits(pmr(7)).is_empty());
}

/// A scan's own keys (SCAN-3, SCAN-15, SCAN-23): ▲▼ its direction, digits its zones, MENU its hits and back to one.
#[test]
fn a_scans_zones_direction_and_hits() {
    let _t = theme_lock();
    let (mut r, mut ear) = pmr_scan();
    r.app.set_value(Item::Priority, 0);
    let pmr = |k: u32| 44_600_625 + 1250 * k;
    ear.run(&mut r, 1_000, &[]);
    r.app.key(Ev::Down(Key::Down));
    r.app.key(Ev::Up(Key::Down));
    ear.been.clear();
    ear.run(&mut r, 1_000, &[]);
    assert!(ear.been[1..].windows(2).all(|w| w[1].1 + 1250 == w[0].1 || w[1].1 == pmr(15)), "{:?}", ear.been);
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    // zone 1 (Fairway) added and taken out again; no zone 5
    tap(&mut r, Key::Digit(1));
    says(&mut r, "Zone 1 added");
    ear.been.clear();
    ear.run(&mut r, 3_000, &[]);
    assert!(!ear.visits(RADIO).is_empty() && !ear.visits(pmr(4)).is_empty(), "{:?}", ear.been);
    tap(&mut r, Key::Digit(8));
    says(&mut r, "No such zone");
    tap(&mut r, Key::Digit(1));
    says(&mut r, "Zone 1 removed");
    ear.run(&mut r, 100, &[]);
    ear.been.clear();
    ear.run(&mut r, 3_000, &[]);
    assert!(ear.visits(RADIO).is_empty() && !ear.visits(pmr(4)).is_empty(), "{:?}", ear.been);
    // two hits: the list, the newest first; MENU goes to one, the scan ended
    ear.run(&mut r, 2_000, &[(pmr(4), 0)]);
    ear.run(&mut r, 9_000, &[]);
    ear.run(&mut r, 2_000, &[(pmr(9), 0)]);
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Hits);
    let t = shown(&mut r);
    let at = |s: &str| t.iter().position(|x| x.contains(s)).unwrap_or_else(|| panic!("{s} in {t:?}"));
    assert!(at("now") < at("11 s"), "{t:?}");
    r.app.key(Ev::Down(Key::Down));
    r.app.key(Ev::Up(Key::Down));
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.scanning(), r.app.slot(2).f, r.app.screen()), (false, pmr(4), Screen::Home));
}

/// 0 2 5 (CHAN-34): Local, the channels near the radio's place, the nearest first, by the range set; ▲▼ and a scan go through
/// it, the lists and home say how far and which way each is; nothing of it is stored.
#[test]
fn the_local_zone() {
    const LOCAL: u8 = 0xFE;
    let _t = theme_lock();
    let mut r = three_zones();
    let mut t = 60_000;
    let mut run = |r: &mut Rt880, ms: u32| {
        for _ in 0..ms / 50 {
            t += 50;
            r.app.tick(t, &quiet());
        }
    };
    // (channel, north, east; 0.01 degree is 1.11 km north, 0.76 km east here): 11 km, 2.2 km, 38 km west, 100 km
    for (n, dy, dx) in [(0u16, 10, 0), (1, -2, 0), (43, 0, -50), (45, 90, 0)] {
        put_pos(&mut r, n, dy, dx);
    }
    // no place yet: the zone is there, empty, and says why
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Zones);
    has(&mut r, "Local");
    for _ in 0..8 {
        r.app.key(Ev::Down(Key::Up)); // past Recent, the bands and All
        r.app.key(Ev::Up(Key::Up));
    }
    tap(&mut r, Key::Menu);
    says(&mut r, "no position");
    hold(&mut r, Key::Exit);
    place_here(&mut r);
    run(&mut r, 3_000);
    hold(&mut r, Key::Exit);
    has(&mut r, "Local");
    while !r.app.screen().eq(&Screen::Channels(LOCAL)) {
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
        tap(&mut r, Key::Menu);
        if !matches!(r.app.screen(), Screen::Channels(_)) { break }
        if r.app.screen() != Screen::Channels(LOCAL) { tap(&mut r, Key::Exit) }
    }
    assert_eq!(r.app.screen(), Screen::Channels(LOCAL));
    let at = shown(&mut r);
    let place = |s: &str| at.iter().position(|x| x.contains(s)).unwrap_or_else(|| panic!("{s} in {at:?}"));
    assert!(place("S 2.2km") < place("N 11.1km") && place("N 11.1km") < place("W 37.8km"), "{at:?}");
    has_not(&mut r, "100");
    // MENU takes the first; home says how far under its name; ▲▼ go through Local, whatever the channels' own zones
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Home);
    let a = r.app.active();
    assert_eq!(r.app.slot(a).chan, Some(1));
    r.app.set_value(Item::Layout, 0);
    run(&mut r, 5_000);
    let t = drawn(&mut r);
    assert!(t.iter().any(|s| s == "S 2.2km") && t.iter().any(|s| s.contains("Local")), "{t:?}");
    let mut seen = vec![];
    for _ in 0..3 {
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
        run(&mut r, 100);
        seen.push(r.app.slot(a).chan.unwrap());
    }
    seen.sort();
    assert_eq!(seen, [0, 1, 43]);
    // a scan of it: those three, and no others
    tap(&mut r, Key::Side2);
    assert!(r.app.scanning());
    let mut ear = Ear::new(r.app.last_input() + 200_000);
    ear.run(&mut r, 3_000, &[]);
    let mut f: Vec<u32> = ear.been.iter().map(|x| x.1).collect();
    f.sort();
    f.dedup();
    assert_eq!(f.len(), 3, "{f:?}");
    tap(&mut r, Key::Side2);
    // 25 km: the far one goes; Off: there is no Local, and the slot is on its channel as before
    let mut t = ear.t;
    let mut run = |r: &mut Rt880, ms: u32| {
        for _ in 0..ms / 50 {
            t += 50;
            r.app.tick(t, &quiet());
        }
    };
    let choices = [0u8, 1, 2, 3, 4, 5];
    let n = |r: &mut Rt880, run: &mut dyn FnMut(&mut Rt880, u32)| {
        run(r, 3_000);
        hold(r, Key::Exit);
        if r.app.screen() != Screen::Zones { hold(r, Key::Exit) }
        let t = shown(r);
        while r.app.screen() != Screen::Home { hold(r, Key::Exit) }
        t.iter().any(|s| s == "Local")
    };
    let mut some = 0;
    for c in choices {
        r.app.set_value(Item::LocalRange, c);
        assert_eq!(n(&mut r, &mut run), c != 0, "{c}");
        some += 1;
    }
    assert_eq!(some, 6);
    // a channel's position taken away: gone from it once the channels have been quiet for 2 s
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::POSITION, &[(1, vec![])])).status, 0);
    run(&mut r, 5_000);
    hold(&mut r, Key::Exit);
    if r.app.screen() != Screen::Zones { hold(&mut r, Key::Exit) }
    assert_eq!(r.app.store().zones(), 6, "nothing stored");
}

/// The zones' list (CHAN-27): seven lines, the active slot's letter on its zone, and under them the picked zone's bands, first
/// four channels with their distances, how many more, and its first priority channel.
#[test]
fn the_zones_list_shows_what_is_in_one() {
    let _t = theme_lock();
    let mut r = three_zones();
    let down = |r: &mut Rt880, n: usize| {
        for _ in 0..n {
            r.app.key(Ev::Down(Key::Down));
            r.app.key(Ev::Up(Key::Down));
        }
    };
    let last = r.app.store().get(56).unwrap();
    for (num, zone, rx, name) in [(200u16, 2u16, 14_550_000, "VHF one"), (201, 2, 5_151_000, "Six"), (202, 2, 12_000_025, ""), (203, 2, 15_600_000, "Boat")] {
        let mut c = last;
        (c.num, c.zone, c.rx, c.name) = (num, zone, rx, Default::default());
        c.set_name(name.as_bytes());
        r.app.store_mut().put(c).unwrap();
    }
    let n = |r: &Rt880, z: u16| r.app.store().zone_len(z);
    hold(&mut r, Key::Exit);
    let t = drawn(&mut r);
    let all = |t: &[String], want: &[&str]| want.iter().for_each(|w| assert!(t.iter().any(|s| s == w), "{w:?} in {t:?}"));
    let total = r.app.store().count();
    all(&t, &[&format!("6 zones · {total} ch"), "FAIRWAY", "70cm", "449.000", "448.9125", "Open", "Edit", "New"]);
    assert!(!t.iter().any(|s| s.starts_with('+')), "two channels: no more of them: {t:?}");
    // the second: a priority channel, and the rest counted
    let nums: Vec<u16> = r.app.store().zone_nums(1).collect();
    let mut c = r.app.store().get(nums[1]).unwrap();
    c.set_name(b"Net");
    r.app.store_mut().put(c).unwrap();
    let cfg = r.app.store().zone_cfg(1);
    r.app.store_mut().put_zone(1, b"PMR 1", ferrite_app_c::data::ZoneCfg { pri: [Some(nums[1]), None], ..cfg }).unwrap();
    down(&mut r, 1);
    let t = drawn(&mut r);
    all(&t, &["PMR 1", "446.00625", &format!("+{} more · ★ Net", n(&r, 1) - 4)]);
    // only what changed is drawn again
    assert!(!t.iter().any(|s| s == "Fairway" || s.ends_with(" ch")) || t.iter().filter(|s| *s == "Fairway").count() == 1, "{t:?}");
    down(&mut r, 1);
    let t = drawn(&mut r);
    all(&t, &["PMR"]);
    let bands = t.iter().find(|s| s.starts_with("6m")).unwrap_or_else(|| panic!("{t:?}"));
    assert_eq!(bands, "6m · air · 2m +2");
    // three empty ones, then Local; seven are seen, so the eighth line, All, moves the list
    down(&mut r, 1);
    all(&drawn(&mut r), &["empty"]);
    down(&mut r, 4);
    let t = drawn(&mut r);
    all(&t, &["All", "ALL", &format!("+{} more", total - 4)]);
    down(&mut r, 4);
    let t = drawn(&mut r);
    all(&t, &["MARINE", "Boat", "156.000"]);
    // Local without a position says what it needs; with one, how far each channel is
    let local = |r: &mut Rt880| {
        while !r.app.screen().eq(&Screen::Home) { hold(r, Key::Exit) }
        r.app.tick(r.app.last_input() + 5_000, &quiet());
        hold(r, Key::Exit);
        drawn(r);
        down(r, 6);
        drawn(r)
    };
    let t = local(&mut r);
    all(&t, &["LOCAL", "no position", "Set the fixed one (0 6 9)"]);
    for (n, dy, dx) in [(0u16, 10, 0), (1, -2, 0), (43, 0, -50), (45, 90, 0)] {
        put_pos(&mut r, n, dy, dx);
    }
    place_here(&mut r);
    let mut at = r.app.last_input() + 6_000;
    (0..80).for_each(|_| { at += 50; r.app.tick(at, &quiet()) });
    let t = local(&mut r);
    all(&t, &["within 50 km", "S 2.2km", "N 11.1km", "W 37.8km", "nearest first"]);
    // the active slot's letter, on its zone
    let a = r.app.active();
    while !r.app.screen().eq(&Screen::Home) { hold(&mut r, Key::Exit) }
    hold(&mut r, Key::Exit);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(a).chan), (Screen::Home, Some(0)));
    hold(&mut r, Key::Exit);
    let t = drawn(&mut r);
    all(&t, &[["A", "B", "C"][a as usize], "Fairway"]);
    // the zone's page has its words where Ferrite has them, at its own number
    hold(&mut r, Key::Menu);
    all(&drawn(&mut r), &["MENU 0 2 3"]);
}

/// Home's keys for the zones (Ferrite's ◀▶ on a channel, CHAN-11): SIDE2 + EXIT the next with a channel for the slot, SIDE1 +
/// EXIT the one before; a zone left comes back on its channel; one that isn't "Shown on home" (0 2 3) is passed over, Local
/// comes after the last. Console's ◀▶ is the same. On a VFO EXIT is the slot key as ever.
#[test]
fn zones_by_homes_keys() {
    use ferrite_core_c::link::tune as t;
    let _t = theme_lock();
    let mut r = three_zones();
    let a = r.app.active();
    let mut at = 60_000;
    let mut chord = |r: &mut Rt880, side: Key| {
        r.app.key(Ev::Down(side));
        r.app.key(Ev::Down(Key::Exit));
        r.app.key(Ev::Short(Key::Exit));
        r.app.key(Ev::Up(Key::Exit));
        r.app.key(Ev::Short(side));
        r.app.key(Ev::Up(side));
        at += 5_000;
        r.app.tick(at, &quiet());
        assert_eq!((r.app.screen(), r.app.active(), r.app.scanning(), r.app.monitor()), (Screen::Home, a, false, 0));
        r.app.slot(a as usize).chan
    };
    let nums = |r: &Rt880, z: u16| r.app.store().zone_nums(z).collect::<Vec<u16>>();
    // onto the first zone's first channel, by the list
    hold(&mut r, Key::Exit);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    let (z0, z1, z2) = (nums(&r, 0), nums(&r, 1), nums(&r, 2));
    assert_eq!(r.app.slot(a as usize).chan, Some(z0[0]));
    assert_eq!(chord(&mut r, Key::Side2), Some(z1[0]));
    r.app.key(Ev::Down(Key::Up));
    r.app.key(Ev::Up(Key::Up));
    assert_eq!(r.app.slot(a as usize).chan, Some(z1[1]));
    assert_eq!(chord(&mut r, Key::Side2), Some(z2[0]));
    assert_eq!(chord(&mut r, Key::Side1), Some(z1[1]), "the channel it was left on");
    // three empty zones and no Local without a place: round to the first
    assert_eq!(chord(&mut r, Key::Side2), Some(z2[0]));
    assert_eq!(chord(&mut r, Key::Side2), Some(z0[0]));
    assert_eq!(chord(&mut r, Key::Side1), Some(z2[0]));
    assert_eq!(chord(&mut r, Key::Side2), Some(z0[0]));
    // the second zone not shown on home: the row on its page, HID in the list
    hold(&mut r, Key::Exit);
    r.app.key(Ev::Down(Key::Down));
    hold(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Zone(1));
    r.app.key(Ev::Down(Key::Down));
    r.app.key(Ev::Down(Key::Down));
    has(&mut r, "Shown on home");
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Exit);
    assert!(!r.app.store().zone_cfg(1).shown);
    assert!(drawn(&mut r).iter().any(|s| s == "HID"));
    hold(&mut r, Key::Exit);
    assert_eq!(chord(&mut r, Key::Side2), Some(z2[0]));
    assert_eq!(chord(&mut r, Key::Side1), Some(z0[0]));
    // Console's ◀▶, two presses at once
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::TUNE, &[a as u8, t::GROUP, 1]).status, 0);
    assert_eq!(r.app.slot(a as usize).chan, Some(z2[0]));
    assert_eq!(c.one(&mut r, msg::TUNE, &[a as u8, t::GROUP, 0xFE]).status, 0);
    assert_eq!(r.app.slot(a as usize).chan, Some(z2[0]), "past the first, and round");
    // Local after the last, when there is a place and something near it
    put_pos(&mut r, z1[3], 1, 0);
    place_here(&mut r);
    let mut ear = r.app.last_input() + 200_000;
    (0..100).for_each(|_| { ear += 50; r.app.tick(ear, &quiet()) });
    let mut at = ear;
    let mut chord = |r: &mut Rt880, side: Key| {
        for e in [Ev::Down(side), Ev::Down(Key::Exit), Ev::Short(Key::Exit), Ev::Up(Key::Exit), Ev::Short(side), Ev::Up(side)] {
            r.app.key(e);
        }
        at += 5_000;
        r.app.tick(at, &quiet());
        (r.app.slot(a as usize).chan, r.app.slot(a as usize).local)
    };
    assert_eq!(chord(&mut r, Key::Side2), (Some(z1[3]), true));
    assert_eq!(chord(&mut r, Key::Side2), (Some(z0[0]), false));
    assert_eq!(chord(&mut r, Key::Side1), (Some(z1[3]), true));
    // a VFO: the slot key
    hold(&mut r, Key::Star);
    assert_eq!(r.app.slot(a as usize).chan, None);
    chord(&mut r, Key::Side2);
    assert_ne!(r.app.active(), a);
}

/// The browser's views (CHAN-14) and hidden channels: the bands, worked out; 0 hides a channel from the lists, held they show
/// the hidden ones; a hidden one is still there by number, and scanned.
#[test]
fn views_and_hidden_channels() {
    let _t = theme_lock();
    let mut r = three_zones();
    let up = |r: &mut Rt880, n: usize| {
        for _ in 0..n {
            r.app.key(Ev::Down(Key::Up));
            r.app.key(Ev::Up(Key::Up));
        }
    };
    let last = r.app.store().get(56).unwrap();
    for (num, rx, name) in [(100u16, 14_550_000, "VHF one"), (101, 9_580_000, "Radio Q"), (102, 10_800_000, "Radio R"), (103, 10_800_010, "Not FM")] {
        let mut c = last;
        (c.num, c.zone, c.rx) = (num, 3, rx);
        c.cfg.mode = if num == 101 || num == 102 { 6 } else { 1 };
        c.set_name(name.as_bytes());
        r.app.store_mut().put(c).unwrap();
    }
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.screen(), Screen::Zones);
    up(&mut r, 2); // round to the last but Recent: Broadcast
    has(&mut r, "Broadcast");
    tap(&mut r, Key::Menu);
    has(&mut r, "Radio Q");
    has(&mut r, "2 channels");
    has_not(&mut r, "Not FM");
    tap(&mut r, Key::Exit);
    up(&mut r, 4); // 2 m
    tap(&mut r, Key::Menu);
    has(&mut r, "1 channels");
    // hidden: gone from every list, there by number
    tap(&mut r, Key::Digit(0));
    says(&mut r, "Hidden in lists");
    has(&mut r, "No channels here");
    assert!(r.app.store().get(100).unwrap().flags & 0x40 != 0);
    hold(&mut r, Key::Digit(0));
    says(&mut r, "Hidden channels|shown");
    has(&mut r, "VHF one");
    has(&mut r, "hidden 145.500");
    tap(&mut r, Key::Digit(0));
    says(&mut r, "Shown in lists");
    hold(&mut r, Key::Digit(0));
    has(&mut r, "VHF one");
    hold(&mut r, Key::Exit);
    // quick settings on a broadcast: its saved stations; one plays on the slot's VFO
    let (mut r, _) = on_broadcast();
    let a = r.app.active();
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(5));
    if r.app.store().nums().filter(|&n| (7_600_000..=10_800_000).contains(&r.app.store().get(n).unwrap().rx)).count() == 0 {
        has(&mut r, "No stations saved");
    }
    while r.app.screen() != Screen::Home { tap(&mut r, Key::Exit) }
    // hold 9 saves what plays, as anywhere
    let before = r.app.store().nums().filter(|&n| r.app.store().get(n).unwrap().rx == 9_850_000).count();
    hold(&mut r, Key::Digit(9));
    assert_eq!(r.app.screen(), Screen::Save);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    while r.app.screen() != Screen::Home { tap(&mut r, Key::Exit) }
    let had = |r: &Rt880| r.app.store().nums().filter(|&n| r.app.store().get(n).unwrap().rx == 9_850_000).count();
    assert_eq!(had(&r), before + 1, "saved");
    r.app.set_freq(a, 10_000_000);
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Digit(5));
    has(&mut r, "98.500");
    let at = shown(&mut r).iter().filter(|s| s.contains(".")).position(|s| s.contains("98.500")).unwrap();
    for _ in 0..at {
        r.app.key(Ev::Down(Key::Down));
        r.app.key(Ev::Up(Key::Down));
    }
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.screen(), r.app.slot(a).f, r.app.slot(a).mode, r.app.slot(a).chan), (Screen::Home, 9_850_000, 6, None));
}

/// HF mode (MENU 0 3 3) as Ferrite's (HF-1 to HF-37), its keys on the RT-880's: the active slot lent to it and given back, also
/// over a restart in the middle; bands, modes, steps, filters, AGC, typing, seeking, the recent ones, the memories.
#[test]
fn hf_mode() {
    use rt880_app::fm::Ask;
    use rt880_app::model::STEPS;
    let _t = theme_lock();
    let mut r = with_patch();
    r.app.set_value(rt880_app::model::Item::Light, 0);
    let a = r.app.active();
    let mut t = 10_000;
    let tick = |r: &mut Rt880, t: &mut u32, ms: u32, l: &Live| {
        *t += ms;
        r.app.tick(*t, l);
        r.app.render(&mut NullPanel);
    };
    tick(&mut r, &mut t, 10, &quiet());
    let was = r.app.slot(a);
    let open = |r: &mut Rt880| {
        for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(3)] {
            tap(r, k);
        }
        assert_eq!(r.app.screen(), Screen::Hf);
    };
    let at = |r: &Rt880| (r.app.slot(a).f, r.app.slot(a).mode, STEPS[r.app.slot(a).step_now() as usize]);
    open(&mut r);
    assert_eq!(at(&r), (958_000, 2, "5 kHz"), "Ferrite's start: 9.580 MHz AM");
    assert_eq!((r.app.hf_opts(), r.app.watch_mask(), r.app.zones_on(), r.app.hunting()), (Some((0, 0)), 0, false, true));
    for w in ["AM", "6 kHz", "Auto", "31 m", "5 kHz · SI4732", "broadcast", "9.400", "9.900", "hold 7", "Save"] {
        has(&mut r, w);
    }
    let w = drawn(&mut r);
    assert!(["Memory", "More"].iter().all(|h| w.iter().any(|s| s == h)), "{w:?}");
    // the patch is checked meanwhile
    for _ in 0..60 {
        tick(&mut r, &mut t, 10, &quiet());
    }
    let live = Live { rssi: [-67; 3], snr: 21, ..quiet() };
    tick(&mut r, &mut t, 10, &live);
    has(&mut r, "S9+0  SNR 21");
    let live = Live { rssi: [-85; 3], snr: 9, ..quiet() };
    tick(&mut r, &mut t, 10, &live);
    has(&mut r, "S7  SNR 9");
    // UP, DOWN by the step; SIDE1 with them the step, SIDE2 1 MHz
    tap(&mut r, Key::Up);
    assert_eq!(at(&r).0, 958_500);
    r.app.key(Ev::Repeat(Key::Up));
    assert_eq!(at(&r).0, 959_000);
    side2(&mut r, Key::Down);
    assert_eq!(at(&r), (859_000, 2, "5 kHz"));
    side2(&mut r, Key::Up);
    let step = |r: &mut Rt880, k: Key| {
        r.app.key(Ev::Down(Key::Side1));
        r.app.key(Ev::Down(k));
        r.app.key(Ev::Up(k));
        r.app.key(Ev::Short(Key::Side1));
        r.app.key(Ev::Up(Key::Side1));
        STEPS[r.app.slot(a).step_now() as usize]
    };
    assert_eq!([0; 5].map(|_| step(&mut r, Key::Up)), ["9 kHz", "10 kHz", "50 kHz", "100 kHz", "100 kHz"]);
    assert_eq!([0; 4].map(|_| step(&mut r, Key::Down)), ["50 kHz", "10 kHz", "9 kHz", "5 kHz"]);
    assert_eq!((at(&r).0, r.app.monitor()), (959_000, 0), "no band change, no monitor");
    // the filter, narrower and wider, and the AGC
    assert_eq!([0; 4].map(|_| { tap(&mut r, Key::Star); r.app.hf_opts().unwrap().0 }), [1, 2, 3, 3]);
    has(&mut r, "2 kHz");
    assert_eq!([0; 3].map(|_| { tap(&mut r, Key::Hash); r.app.hf_opts().unwrap().0 }), [2, 1, 0]);
    hold(&mut r, Key::Digit(4));
    has(&mut r, "Fixed 1");
    assert_eq!(r.app.hf_opts(), Some((0, 1)));
    for _ in 0..10 {
        hold(&mut r, Key::Digit(4));
    }
    assert_eq!(r.app.hf_opts(), Some((0, 0)));
    // SIDE1: the broadcast bands from AM, each as it was left
    tap(&mut r, Key::Star);
    tap(&mut r, Key::Side1);
    assert_eq!((at(&r), r.app.hf_opts()), ((1_177_000, 2, "5 kHz"), Some((0, 0))), "25 m, its start and Ferrite's settings");
    hold(&mut r, Key::Side1);
    assert_eq!((at(&r), r.app.hf_opts()), ((959_000, 2, "5 kHz"), Some((1, 0))), "31 m as it was left");
    // SIDE2: the modes this frequency has, its row for a moment
    let mode = |r: &mut Rt880| { tap(r, Key::Side2); r.app.slot(a).mode };
    assert_eq!([0; 4].map(|_| mode(&mut r)), [3, 4, 5, 2], "no FM below 18 MHz");
    assert_eq!(mode(&mut r), 3);
    has(&mut r, "MODE   SIDE2 next");
    assert_eq!((at(&r).2, r.app.hf_opts()), ("100 Hz", Some((0, 0))), "a sideband's own step and filter");
    tick(&mut r, &mut t, 1_600, &quiet());
    has_not(&mut r, "MODE");
    // SIDE1 from a sideband: the amateur bands, in one: LSB below 10 MHz, USB above, CW stays CW
    tap(&mut r, Key::Side1);
    assert_eq!(at(&r), (1_013_600, 3, "100 Hz"), "30 m");
    has(&mut r, "CW  data  phone");
    hold(&mut r, Key::Side1);
    assert_eq!(at(&r), (707_400, 4, "100 Hz"), "40 m");
    r.app.key(Ev::Down(Key::Side1));
    r.app.key(Ev::Short(Key::Side1));
    assert_eq!((mode(&mut r), mode(&mut r)), (4, 5));
    tap(&mut r, Key::Side1);
    assert_eq!((at(&r), r.app.hf_opts()), ((1_407_400, 5, "100 Hz"), Some((3, 0))), "20 m in CW: 0.5 kHz");
    // the patch going in
    tick(&mut r, &mut t, 10, &Live { loading: 40, ..quiet() });
    has(&mut r, "Loading SSB patch");
    tick(&mut r, &mut t, 10, &quiet());
    has_not(&mut r, "Loading SSB patch");
    // typed: kHz without a point, MHz with one; \* after a digit past it enters; out of range
    typed(&mut r, "7074");
    has(&mut r, "Go to 7074 kHz");
    assert!(drawn(&mut r).iter().any(|s| s == "Go"));
    tap(&mut r, Key::Menu);
    assert_eq!(at(&r).0, 707_400);
    typed(&mut r, "14");
    tap(&mut r, Key::Star);
    typed(&mut r, "2");
    has(&mut r, "Go to 14.2 MHz");
    tap(&mut r, Key::Star);
    assert_eq!((at(&r).0, at(&r).1), (1_420_000, 5));
    typed(&mut r, "5");
    tap(&mut r, Key::Exit);
    assert_eq!((at(&r).0, r.app.screen()), (1_420_000, Screen::Hf));
    typed(&mut r, "64000");
    tap(&mut r, Key::Menu);
    says(&mut r, "HF mode|0.15 to 64 MHz");
    // off SSB's end: FM on the BK4819, wide or narrow
    typed(&mut r, "51510");
    tap(&mut r, Key::Menu);
    assert_eq!(at(&r), (5_151_000, 0, "12.5 kHz"));
    has(&mut r, "12.5 kHz · BK4819");
    has(&mut r, "6 m");
    tap(&mut r, Key::Star);
    assert_eq!(at(&r).1, 1);
    has(&mut r, "Narrow");
    tap(&mut r, Key::Hash);
    assert_eq!(at(&r).1, 0);
    // PTT sends nothing here
    r.app.key(Ev::Down(Key::Ptt));
    r.app.key(Ev::Up(Key::Ptt));
    assert_eq!(r.app.screen(), Screen::Hf);
    assert!(!cmds(&mut r).iter().any(|c| matches!(c, rt880_app::Cmd::Tx(_) | rt880_app::Cmd::TxEmergency)));
    tick(&mut r, &mut t, 5_000, &quiet());
    // seeking: AM below 18 MHz
    hold(&mut r, Key::Digit(3));
    says(&mut r, "Seek|AM below 18 MHz only");
    typed(&mut r, "6000");
    tap(&mut r, Key::Menu);
    assert_eq!(at(&r).1, 2, "no FM there: AM");
    hold(&mut r, Key::Digit(3));
    let n = r.app.seeking().unwrap().n;
    assert_eq!(r.app.seeking(), Some(Ask { n, up: true, lo: 150, hi: 18_000, spacing: 5 }));
    has(&mut r, "seeking");
    tick(&mut r, &mut t, 100, &Live { sought: (n, 6_070), ..quiet() });
    assert_eq!((at(&r).0, r.app.seeking()), (607_000, None));
    hold(&mut r, Key::Digit(1));
    assert_eq!(r.app.seeking(), Some(Ask { n: n + 1, up: false, lo: 150, hi: 18_000, spacing: 5 }));
    tap(&mut r, Key::Up);
    assert_eq!((at(&r).0, r.app.seeking()), (607_000, None), "a key ends it, nothing else");
    typed(&mut r, "909");
    tap(&mut r, Key::Menu);
    hold(&mut r, Key::Digit(3));
    assert_eq!(r.app.seeking().unwrap().spacing, 9, "medium wave in the UK");
    tick(&mut r, &mut t, 100, &Live { sought: (n + 2, 0), ..quiet() });
    says(&mut r, "No station found");
    // ten seconds on a frequency: among the recent ones, once, the newest first
    for f in ["198", "648", "909", "648"] {
        typed(&mut r, f);
        tap(&mut r, Key::Menu);
        tick(&mut r, &mut t, 100, &quiet());
        tick(&mut r, &mut t, 10_000, &quiet());
    }
    typed(&mut r, "1215");
    tap(&mut r, Key::Menu);
    has(&mut r, "0.648 AM · 0.909 AM");
    hold(&mut r, Key::Digit(7));
    assert_eq!(r.app.screen(), Screen::HfRecent);
    has(&mut r, "newest first");
    let rows: Vec<_> = shown(&mut r).into_iter().filter(|s| s.ends_with(" MHz")).collect();
    assert_eq!(rows, ["0.648 MHz", "0.909 MHz", "0.198 MHz", "7.074 MHz"][..rows.len().min(4)], "{rows:?}");
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    assert_eq!((at(&r).0, r.app.screen()), (90_900, Screen::Hf));
    // saved, and among the memories: the channels below 64 MHz
    tap(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::Channels(0xF5));
    has(&mut r, "HF memories");
    tap(&mut r, Key::Exit);
    let before = r.app.store().count();
    hold(&mut r, Key::Digit(9));
    assert_eq!(r.app.screen(), Screen::Save);
    tap(&mut r, Key::Down);
    tap(&mut r, Key::Menu);
    assert_eq!((r.app.store().count(), r.app.screen()), (before + 1, Screen::Hf));
    typed(&mut r, "198");
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Menu);
    let i = shown(&mut r).iter().filter(|s| s.contains('.')).position(|s| s.contains("0.909")).unwrap();
    for _ in 0..i {
        r.app.key(Ev::Down(Key::Down));
        r.app.key(Ev::Up(Key::Down));
    }
    tap(&mut r, Key::Menu);
    assert_eq!((at(&r).0, r.app.slot(a).chan, r.app.screen()), (90_900, None, Screen::Hf), "recalled, back in HF mode");
    // EDIT-8: a memory changed from the list; HF mode is where it was after it
    typed(&mut r, "198");
    tap(&mut r, Key::Menu);
    let was_at = at(&r);
    tap(&mut r, Key::Menu);
    hold(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::ChEdit);
    assert!(r.app.slot(a).chan.is_some());
    tick(&mut r, &mut t, 100, &quiet());
    tap(&mut r, Key::Exit);
    tap(&mut r, Key::Exit);
    tick(&mut r, &mut t, 100, &quiet());
    assert_eq!((at(&r), r.app.slot(a).chan, r.app.screen()), (was_at, None, Screen::Hf));
    // no scan in it; the full menu leaves it on
    hold(&mut r, Key::Menu);
    assert_eq!(r.app.screen(), Screen::More);
    tick(&mut r, &mut t, 10, &quiet());
    assert!(r.app.hunting());
    // power off in the middle: the slot is where it was before
    tick(&mut r, &mut t, 5_000, &quiet());
    tick(&mut r, &mut t, 5_000, &quiet());
    let mut o = Rt880::on(r.spi.clone());
    o.app.tick(1, &quiet());
    assert_eq!((o.app.slot(a), o.app.screen()), (was, Screen::Home));
    // left: the slot given back; opened again, everything as it was
    r = Rt880::on(r.spi.clone());
    r.app.set_ssb_known(made_up_patch(&r.spi));
    tick(&mut r, &mut t, 10, &quiet());
    open(&mut r);
    typed(&mut r, "198");
    tap(&mut r, Key::Menu);
    tap(&mut r, Key::Star);
    tick(&mut r, &mut t, 100, &quiet());
    tick(&mut r, &mut t, 10_000, &quiet());
    let left = (at(&r), r.app.hf_opts());
    tap(&mut r, Key::Exit);
    tick(&mut r, &mut t, 10, &quiet());
    assert_eq!((r.app.slot(a), r.app.hunting(), r.app.hf_opts()), (was, false, None));
    r.restart();
    tick(&mut r, &mut t, 10, &quiet());
    open(&mut r);
    assert_eq!((at(&r), r.app.hf_opts()), left);
    // the list cleared, asked first
    hold(&mut r, Key::Digit(7));
    has(&mut r, "0.198 MHz");
    tap(&mut r, Key::Hash);
    has(&mut r, "Clear the recent list?");
    tap(&mut r, Key::Menu);
    has(&mut r, "Nothing yet");
    tap(&mut r, Key::Exit);
    // a menu left alone goes back to HF mode, not home
    hold(&mut r, Key::Digit(7));
    tick(&mut r, &mut t, 120_000, &quiet());
    assert_eq!(r.app.screen(), Screen::Hf);
    // a channel picked from the full menu: the slot is on it, HF mode over
    hold(&mut r, Key::Menu);
    for k in [Key::Digit(2), Key::Digit(1), Key::Menu, Key::Menu] {
        tap(&mut r, k);
    }
    tick(&mut r, &mut t, 10, &quiet());
    assert!(r.app.slot(a).chan.is_some() && !r.app.hunting() && r.app.screen() == Screen::Home, "{:?} {:?}", r.app.slot(a), r.app.screen());
}

/// The power cut while HF mode's memory is stored as it is left: the old or the new after it, the presets beside it as they
/// were.
#[test]
fn a_cut_leaves_hf_modes_memory_whole() {
    let _t = theme_lock();
    let go = |r: &mut Rt880, khz: &str, t: u32| {
        r.app.tick(t, &quiet());
        for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(3)] {
            tap(r, k);
        }
        let was = r.app.slot(r.app.active()).f;
        typed(r, khz);
        tap(r, Key::Menu);
        tap(r, Key::Exit);
        was
    };
    let mut r = Rt880::new();
    r.app.store_mut().put_preset(0, &rt880_app::store::preset_load(&preset_rec("Range", 14_400_000, 14_600_000, 0)).unwrap()).unwrap();
    go(&mut r, "198", 10_000);
    r.app.tick(10_010, &quiet());
    let made = r.spi.0.borrow().sectors.clone();
    let full = || Rt880::on(Spi(Rc::new(RefCell::new(Chip { sectors: made.clone(), ..Chip::default() }))));
    let mut r = full();
    assert_eq!(go(&mut r, "648", 10_000), 19_800);
    let ops = r.spi.ops();
    r.app.tick(10_010, &quiet());
    let total = r.spi.ops() - ops;
    assert!(total > 3, "{total}");
    let mut seen = [0; 2];
    for cut in 0..=total {
        let mut r = full();
        go(&mut r, "648", 10_000);
        r.spi.cut_after(Some(cut));
        r.app.tick(10_010, &quiet());
        r.spi.cut_after(None);
        r.restart();
        let f = go(&mut r, "909", 10_000);
        assert!(f == 19_800 || f == 64_800, "cut after {cut} of {total}: {f}");
        seen[(f == 64_800) as usize] += 1;
        assert_eq!(r.app.store().preset(0).unwrap().start, 14_400_000, "cut after {cut}");
        r.app.tick(10_010, &quiet());
        r.restart();
        assert_eq!(go(&mut r, "1215", 10_000), 90_900, "and it takes changes again");
    }
    assert!(seen[0] > 0 && seen[1] > 0, "{seen:?}");
}

/// TSRCH-17: the counter shows, lists and copies the channel a reading is of, by Ferrite's own list of them.
#[test]
fn the_counter_rounds_to_the_channel() {
    let mut r = ready_to_talk();
    let mut t = 10_000;
    for (raw, ch, shows) in [
        (14_652_027, 14_652_000, "146.520"),
        (15_534_730, 15_534_750, "155.347"),
        (16_242_518, 16_242_500, "162.425"),
        (22_350_040, 22_350_000, "223.500"),
        (44_600_655, 44_600_625, "446.006"),
        (44_647_460, 44_647_500, "446.475"),
        (44_000_020, 44_000_000, "440.000"),
        (11_800_850, 11_800_833, "118.008"),
        (11_801_640, 11_801_667, "118.016"),
    ] {
        r.app.key(Ev::Down(Key::Side2));
        r.app.key(Ev::Long(Key::Side2));
        r.app.key(Ev::Up(Key::Side2));
        assert_eq!(r.app.screen(), Screen::Counter);
        t += 5_000;
        r.app.tick(t, &Live { counted: Some((raw, -60)), ..quiet() });
        has(&mut r, shows);
        tap(&mut r, Key::Menu);
        assert_eq!(r.app.slot(r.app.active()).f, ch, "{raw}");
    }
}

/// CHAN-25: the browser's Recent: the channels tuned to and those heard, newest first, each once; not what a scan steps
/// through; a deleted one gone.
#[test]
fn recent_channels() {
    use ferrite_core_c::link::tune;
    let mut r = three_zones();
    let mut c = Console::open(&mut r);
    let a = r.app.active();
    const NAMES: [&str; 4] = ["Alpha", "Bravo", "Charlie", "Delta"];
    for (k, n) in NAMES.iter().enumerate() {
        let mut ch = r.app.store().get(10 + k as u16).unwrap();
        ch.name = [0; 16];
        ch.name[..n.len()].copy_from_slice(n.as_bytes());
        r.app.store_mut().put(ch).unwrap();
    }
    let mut t = 20_000;
    let mut tick = |r: &mut Rt880, l: &Live| {
        t += 100;
        r.app.tick(t, l);
    };
    // Recent, the last row: the named ones in it, in order
    let recent = |r: &mut Rt880| -> Vec<String> {
        r.app.key(Ev::Long(Key::Exit));
        assert_eq!(r.app.screen(), Screen::Zones);
        r.app.key(Ev::Down(Key::Up));
        has(r, "Recent");
        tap(r, Key::Menu);
        assert_eq!(r.app.screen(), Screen::Channels(0xF6));
        let l = shown(r).into_iter().filter(|s| NAMES.contains(&s.as_str())).collect();
        r.app.key(Ev::Long(Key::Exit));
        l
    };
    assert!(recent(&mut r).is_empty());
    for n in [10u16, 11, 12, 11] {
        assert_eq!(c.one(&mut r, msg::TUNE, &[a as u8, tune::CHANNEL, n as u8, 0]).status, 0);
        tick(&mut r, &quiet());
        tick(&mut r, &quiet());
    }
    assert_eq!(recent(&mut r), ["Bravo", "Charlie", "Alpha"]);
    // another slot on a channel: only once it is heard
    let b = (a + 1) % 3;
    assert_eq!(c.one(&mut r, msg::TUNE, &[b as u8, tune::CHANNEL, 13, 0]).status, 0);
    tick(&mut r, &quiet());
    assert_eq!(recent(&mut r).len(), 3);
    let mut l = quiet();
    l.rx[b] = true;
    tick(&mut r, &l);
    tick(&mut r, &quiet());
    assert_eq!(recent(&mut r), ["Delta", "Bravo", "Charlie", "Alpha"]);
    // a scan through them changes nothing
    tap(&mut r, Key::Side2);
    assert!(r.app.scanning());
    for _ in 0..200 {
        tick(&mut r, &quiet());
    }
    tap(&mut r, Key::Side2);
    assert!(!r.app.scanning());
    if r.app.screen() != Screen::Home {
        r.app.key(Ev::Long(Key::Exit));
    }
    assert_eq!(recent(&mut r).iter().filter(|n| *n != "Bravo").collect::<Vec<_>>(), ["Delta", "Charlie", "Alpha"]);
    r.app.store_mut().delete(12).unwrap();
    assert_eq!(recent(&mut r).iter().filter(|n| *n != "Bravo").collect::<Vec<_>>(), ["Delta", "Alpha"]);
}

/// The zones' list with 642 channels: the bands' numbers are counted once, in one pass over the records, not at every key;
/// again when a channel changed.
#[test]
fn the_views_are_counted_once() {
    let mut r = Rt880::new();
    let mut c = r.app.store().get(0).unwrap();
    for n in r.app.store().nums().collect::<Vec<_>>() {
        r.app.store_mut().delete(n).unwrap();
    }
    for k in 0..642u16 {
        (c.num, c.zone, c.rx) = (k, 0, 14_400_000 + k as u32 * 250);
        r.app.store_mut().put(c).unwrap();
    }
    r.app.tick(2_000, &quiet());
    r.app.render(&mut NullPanel);
    hold(&mut r, Key::Exit);
    let up = |r: &mut Rt880| {
        r.spi.0.borrow().read.set(0);
        r.app.key(Ev::Down(Key::Up));
        r.app.key(Ev::Up(Key::Up));
        r.app.render(&mut NullPanel);
        r.spi.0.borrow().read.get()
    };
    let first = up(&mut r);
    assert!((642 * 41..642 * 70).contains(&first), "one pass: {first}");
    for _ in 0..12 {
        assert!(up(&mut r) < 1_000);
    }
    c.rx = 11_900_000;
    r.app.store_mut().put(c).unwrap();
    assert!((642 * 41..642 * 70).contains(&up(&mut r)));
    while !shown(&mut r).iter().any(|s| s == "Recent") {
        up(&mut r);
    }
    let w = shown(&mut r);
    let at = |s: &str| w.iter().rposition(|x| x == s).unwrap_or_else(|| panic!("{s} in {w:?}"));
    assert_eq!((&w[at("2 m") + 1], &w[at("Air") + 1]), (&"641".to_string(), &"1".to_string()), "{w:?}");
}

/// HF mode's slot isn't the crossband repeater's nor a satellite's to take; Low Power Mode ends it, the slot as it was and still
/// the active one, and has none of what keeps a receiver busy (PWR-24.4).
#[test]
fn hf_mode_and_low_power_beside_the_rest() {
    let _t = theme_lock();
    let mut r = with_patch();
    let ticks = |r: &mut Rt880, n: u32| (0..n).for_each(|_| r.app.tick(r.app.now() + 100, &quiet()));
    r.app.tick(10_000, &quiet());
    tap(&mut r, Key::Slot);
    let (b, was) = (r.app.active(), r.app.slot(r.app.active()));
    assert_ne!(b, 0);
    let open = |r: &mut Rt880, path: &str| {
        while r.app.screen() != Screen::Home {
            tap(r, Key::Exit);
        }
        tap(r, Key::Menu);
        typed(r, path);
    };
    open(&mut r, "033");
    assert_eq!(r.app.screen(), Screen::Hf);
    ticks(&mut r, 3);
    for d in [4, 6, 8] {
        hold(&mut r, Key::Menu);
        tap(&mut r, Key::Digit(3));
        tap(&mut r, Key::Digit(d));
        assert_eq!(r.app.screen(), Screen::Group(3), "0 3 {d}");
        says(&mut r, "Not in HF mode|EXIT leaves");
        tap(&mut r, Key::Exit);
        tap(&mut r, Key::Exit);
        assert_eq!((r.app.screen(), r.app.hf_opts().is_some()), (Screen::Hf, true));
    }
    assert_ne!(r.app.slot(b).f, was.f);
    console_sets(&mut r, |s| s.lpm = 1);
    ticks(&mut r, 5);
    assert!(r.app.low_power());
    assert_eq!((r.app.screen(), r.app.hf_opts(), r.app.active(), r.app.slot(b)), (Screen::Home, None, b, was));
    for path in ["033", "034", "036"] {
        open(&mut r, path);
        assert!(!matches!(r.app.screen(), Screen::Hf | Screen::Crossband | Screen::Sats | Screen::Scan), "{path}");
        says(&mut r, "Low Power Mode|");
    }
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::PRESET, &[(0, preset_rec("Range", 14_400_000, 14_500_000, 0))])).status, 0);
    open(&mut r, "014");
    assert_eq!(r.app.screen(), Screen::Ranges);
    tap(&mut r, Key::Side2);
    ticks(&mut r, 2);
    assert!(!r.app.scanning());
    says(&mut r, "Low Power Mode|");
    assert_eq!(r.app.slot(b), was);
}

/// Console starts a scan while HF mode or the fox hunt is on: refused, on their slot and on another. (HF mode ended by it with its
/// screen still up, whose keys then tuned the slot that had come back; the fox hunt's history was drawn over the scan's hits.)
#[test]
fn no_scan_by_the_cable_in_hf_mode() {
    use ferrite_core_c::link::{tune as t, Status};
    let _t = theme_lock();
    for (path, screen) in [("033", Screen::Hf), ("047", Screen::Fox)] {
        let mut r = with_patch();
        r.app.tick(10_000, &quiet());
        let mut c = Console::open(&mut r);
        tap(&mut r, Key::Menu);
        typed(&mut r, path);
        let was = [0, 1, 2].map(|k| r.app.slot(k));
        assert_eq!(r.app.screen(), screen);
        for s in 0..3 {
            let a = c.one(&mut r, msg::TUNE, &[s, t::SCAN, 1]);
            assert_eq!((a.status, String::from_utf8_lossy(&a.rest).as_ref()), (Status::Invalid as u8, "not in HF mode or a fox hunt"));
            (0..5).for_each(|_| r.app.tick(r.app.now() + 100, &quiet()));
            assert_eq!((r.app.screen(), r.app.active(), r.app.hunting(), r.app.scanning()), (screen, 0, true, false));
            assert_eq!([0, 1, 2].map(|k| r.app.slot(k)), was);
        }
    }
}

/// A muted slot is heard in HF mode, and muted again after it, however that ends; one that wasn't isn't.
#[test]
fn hf_mode_gives_the_mute_back() {
    let _t = theme_lock();
    for (muted, lpm) in [(false, false), (true, false), (true, true)] {
        let mut r = with_patch();
        let ticks = |r: &mut Rt880, n: u32| (0..n).for_each(|_| r.app.tick(r.app.now() + 100, &quiet()));
        r.app.tick(10_000, &quiet());
        let a = r.app.active();
        if muted {
            tap(&mut r, Key::Star);
        }
        assert_eq!(r.app.muted(), (muted as u8) << a);
        for k in [Key::Menu, Key::Digit(0), Key::Digit(3), Key::Digit(3)] {
            tap(&mut r, k);
        }
        assert_eq!(r.app.screen(), Screen::Hf);
        ticks(&mut r, 3);
        assert_eq!(r.app.muted(), 0);
        if lpm { console_sets(&mut r, |s| s.lpm = 1) } else { tap(&mut r, Key::Exit) }
        ticks(&mut r, 5);
        assert_eq!((r.app.hunting(), r.app.muted()), (false, (muted as u8) << a), "{muted} {lpm}");
    }
}

/// APRS mode holds slot C: a scan started on it ends at once, HF mode takes it and gives it back, and meanwhile nothing goes out
/// and the mode can end.
#[test]
fn aprs_mode_beside_a_scan_and_hf_mode_on_slot_c() {
    a_mode_beside_a_scan_and_hf_mode_on_slot_c(rt880_app::model::Item::AprsMode, "Slot C held by|APRS mode");
}

/// So does Pager mode.
#[test]
fn pager_mode_beside_a_scan_and_hf_mode_on_slot_c() {
    a_mode_beside_a_scan_and_hf_mode_on_slot_c(rt880_app::model::Item::Pocsag, "Slot C held by|Pager");
}

fn a_mode_beside_a_scan_and_hf_mode_on_slot_c(mode: rt880_app::model::Item, held_by: &str) {
    use rt880_app::model::Item;
    let _t = theme_lock();
    let mut r = with_patch();
    let ticks = |r: &mut Rt880, n: u32| (0..n).for_each(|_| r.app.tick(r.app.now() + 100, &quiet()));
    let open = |r: &mut Rt880, path: &str| {
        while r.app.screen() != Screen::Home {
            tap(r, Key::Exit);
        }
        tap(r, Key::Menu);
        typed(r, path);
    };
    r.app.tick(10_000, &quiet());
    let mut c = Console::open(&mut r);
    assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::PRESET, &[(0, preset_rec("Range", 14_400_000, 14_500_000, 0))])).status, 0);
    while r.app.active() != 2 {
        tap(&mut r, Key::Slot);
    }
    let own = r.app.slot(2);
    let mut s = *r.app.settings();
    s.set_callsign(b"Q0TEST");
    r.app.set_all(&s);
    r.app.set_value(Item::Region, 3);
    r.app.set_value(mode, 1);
    ticks(&mut r, 2);
    let held = r.app.slot(2);
    assert_ne!(held.f, own.f);
    // a range's scan
    open(&mut r, "014");
    tap(&mut r, Key::Side2);
    ticks(&mut r, 3);
    assert!(!r.app.scanning());
    // (the range's step stays with the slot: APRS mode has no use for it, and what the slot was is kept apart)
    let after = r.app.slot(2);
    assert_eq!((rt880_app::model::Slot { step: held.step, ..after }, r.app.active()), (held, 2));
    let held = after;
    says(&mut r, held_by);
    // HF mode, and a beacon asked for in it
    open(&mut r, "033");
    ticks(&mut r, 3);
    tap(&mut r, Key::Up);
    ticks(&mut r, 3);
    let hf = r.app.slot(2);
    assert_eq!(r.app.screen(), Screen::Hf);
    assert!(hf.f < 6_400_000 && hf != held);
    c.one(&mut r, msg::BEACON, &[]);
    ticks(&mut r, 30);
    assert_eq!((r.app.packet_due(&mut [0; 328]), r.app.slot(2)), (None, hf));
    open(&mut r, "");
    ticks(&mut r, 2);
    assert_eq!(r.app.slot(2), held, "back on the mode's");
    // the mode off meanwhile: its own place comes back with HF mode's end
    open(&mut r, "033");
    ticks(&mut r, 2);
    r.app.set_value(mode, 0);
    ticks(&mut r, 3);
    assert_eq!((r.app.screen(), r.app.slot(2).f), (Screen::Hf, hf.f));
    open(&mut r, "");
    ticks(&mut r, 2);
    assert_eq!(r.app.slot(2), own);
}

/// VFO-18.2, VFO-23: a channel's own step names it on the airband, on home and in its editor, whatever the slot's is; hold 9's
/// copy takes it to the VFO, where V/M leaves the VFO the step it had; and a VFO saved as a channel keeps its own there.
#[test]
fn a_channels_own_step() {
    let _t = theme_lock();
    let mut r = three_zones();
    r.app.set_value(Item::Light, 0);
    let mut c = r.app.store().get(0).unwrap();
    let mut put = |r: &mut Rt880, num: u16, step: u8| {
        (c.num, c.rx, c.cfg.mode, c.cfg.step) = (num, 11_800_833, 2, step);
        r.app.store_mut().put(c).unwrap();
    };
    put(&mut r, 0, ferrite_app_c::slot::STEP_833);
    put(&mut r, 1, ferrite_app_c::slot::STEP_12K5);
    let mut con = Console::open(&mut r);
    let mut tune = |r: &mut Rt880, n: u8| assert_eq!(con.one(r, msg::TUNE, &[0, ferrite_core_c::link::tune::CHANNEL, n, 0]).status, 0);
    let has = |r: &mut Rt880, s: &str| {
        r.app.set_value(Item::Theme, 0); // drawn whole
        drawn(r).iter().any(|x| x.split(' ').any(|x| x == s))
    };
    tune(&mut r, 0);
    assert_eq!(r.app.slot(0).step, 4, "the slot's own stays");
    for (n, name) in [(0, true), (1, false), (0, true)] {
        tune(&mut r, n);
        assert_eq!((has(&mut r, "118.010"), has(&mut r, "118.008")), (name, !name), "home, {n}");
        tap(&mut r, Key::Menu);
        typed(&mut r, "8");
        assert_eq!(r.app.screen(), Screen::ChEdit);
        assert_eq!((has(&mut r, "118.010"), has(&mut r, "118.008")), (name, !name), "its editor, {n}");
        hold(&mut r, Key::Exit);
    }
    // Frequency chosen in 0 7 3 4
    let mut s = *r.app.settings();
    s.air_freq = true;
    r.app.set_all(&s);
    assert!(has(&mut r, "118.008"));
    s.air_freq = false;
    r.app.set_all(&s);
    // V/M: the VFO's step; hold 9: the channel's with it
    r.app.key(Ev::Long(Key::Star));
    assert_eq!((r.app.slot(0).chan, r.app.slot(0).step), (None, 4));
    tune(&mut r, 0);
    hold(&mut r, Key::Digit(9));
    assert_eq!((r.app.slot(0).chan, r.app.slot(0).f, r.app.slot(0).step), (None, 11_800_833, 3));
    tap(&mut r, Key::Up);
    assert_eq!(r.app.slot(0).f, 11_801_667, "a channel up");
    // saved: the step with it
    hold(&mut r, Key::Digit(9));
    assert_eq!(r.app.screen(), Screen::Save);
    r.app.key(Ev::Down(Key::Down));
    tap(&mut r, Key::Menu);
    let n = r.app.store().nums().filter_map(|n| r.app.store().get(n)).find(|c| c.rx == 11_801_667).expect("saved");
    assert_eq!(n.cfg.step, ferrite_app_c::slot::STEP_833);
    // one this radio hasn't (Ferrite's 50 Hz): the slot's own stays
    put(&mut r, 1, 1);
    let was = r.app.slot(0).step;
    tune(&mut r, 1);
    r.app.key(Ev::Long(Key::Digit(9)));
    assert_eq!(r.app.slot(0).step, was);
}

/// APRS-22: the APRS mark in the channel editor; with the active slot on a channel that has it, and no APRS mode, the packets it
/// hears are decoded: the stations heard and the messages. Nothing is sent for them, not even when APRS mode is on later.
#[test]
fn a_channel_with_the_aprs_mark_decodes() {
    use rt880_app::decoders::Kind;
    let mut r = three_zones();
    console_sets(&mut r, |s| s.set_callsign(b"Q0TEST"));
    let run = |r: &mut Rt880, ms: u32| (0..ms / 100).for_each(|_| r.app.tick(r.app.now() + 100, &quiet()));
    let mut out = [0u8; rt880_app::packet::FRAME_MAX];
    run(&mut r, 1_000);
    assert_eq!((r.app.aprs_mark(), r.app.decoder()), (false, Kind::Off));
    let msg = rig_frame("Q0ABC-9", b":Q0TEST   :one for you{7");
    r.app.packet(&msg);
    assert_eq!(r.app.held_messages(), 0, "not without the mark");
    tap(&mut r, Key::Menu);
    typed(&mut r, "8");
    for _ in 0..11 {
        r.app.key(Ev::Down(Key::Down));
    }
    assert!(shown(&mut r).iter().any(|t| t == "APRS"));
    tap(&mut r, Key::Menu);
    hold(&mut r, Key::Exit);
    assert_eq!(r.app.store().get(0).unwrap().flags, ferrite_app_c::chan::FLAG_APRS);
    run(&mut r, 1_000);
    assert_eq!((r.app.aprs_mark(), r.app.aprs_home(), r.app.decoder()), (true, false, Kind::Packets), "the receiver's home stays the active slot");
    r.app.packet(&msg);
    assert_eq!(r.app.held_messages(), 1);
    for _ in 0..30 {
        run(&mut r, 1_000);
        assert_eq!(r.app.packet_due(&mut out), None, "no ack");
        assert!(!r.app.on_air() && cmds(&mut r).iter().all(|c| !matches!(c, rt880_app::Cmd::Tx(_) | rt880_app::Cmd::TxEmergency)));
    }
    // held over a restart, as the channel's; not on another channel, nor in Low Power Mode
    let low = |r: &mut Rt880, on: u8| {
        console_sets(r, |s| s.lpm = on);
        run(r, 1_000);
        assert_eq!(r.app.low_power(), on == 1);
    };
    r.app.save_now();
    r.restart();
    run(&mut r, 1_000);
    assert!(r.app.aprs_mark());
    low(&mut r, 1);
    assert_eq!((r.app.aprs_mark(), r.app.decoder()), (false, Kind::Off));
    low(&mut r, 0);
    tap(&mut r, Key::Up);
    assert!(!r.app.aprs_mark());
    tap(&mut r, Key::Down);
    assert!(r.app.aprs_mark());
    // a scan; then APRS mode, which has slot C for it: no ack for the one before
    tap(&mut r, Key::Side2);
    assert!(r.app.scanning() && !r.app.aprs_mark());
    tap(&mut r, Key::Side2);
    hold(&mut r, Key::Exit);
    r.app.packet(&rig_frame("Q0ABC-9", b":Q0TEST   :two{8"));
    assert_eq!(r.app.held_messages(), 2);
    let mut s = *r.app.settings();
    s.aprs_mode = true;
    r.app.set_all(&s);
    for _ in 0..30 {
        run(&mut r, 1_000);
        assert_eq!((r.app.aprs_mark(), r.app.decoder()), (false, Kind::Packets));
        assert_eq!(r.app.packet_due(&mut out), None, "no ack later either");
    }
    r.app.packet(&rig_frame("Q0ABC-9", b":Q0TEST   :three{9"));
    run(&mut r, 5_000);
    assert!(r.app.packet_due(&mut out).is_some(), "APRS mode's is");
}

/// A frame off the air (its check bytes gone).
fn rig_frame(from: &str, info: &[u8]) -> Vec<u8> {
    use ferrite_app_c::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let mut o = [0u8; rt880_app::packet::FRAME_MAX];
    let n = Frame::new(a(from), a("APZRT8"), &[], info).unwrap().write(&mut o).unwrap();
    o[..n].to_vec()
}

/// The records of a kind as the link writes them, whole.
fn put_record(c: &mut Console, r: &mut Rt880, w: u8, i: u16, rec: &[u8]) -> u8 {
    if w != what::APRS {
        return c.one(r, msg::WRITE_MANY, &many(w, &[(i, rec.to_vec())])).status;
    }
    let mut last = 0;
    for (k, part) in rec.chunks(200).enumerate() {
        let mut p = vec![w, 0, 0];
        [k * 200, rec.len()].iter().for_each(|n| p.extend((*n as u16).to_le_bytes()));
        p.extend(part);
        last = c.one(r, msg::WRITE, &p).status;
    }
    last
}

fn get_record(c: &mut Console, r: &mut Rt880, w: u8, i: u16) -> Vec<u8> {
    if w == what::APRS {
        return c.one(r, msg::READ, &[w, 0, 0, 0, 0, 200]).rest[2..].to_vec();
    }
    records(&c.one(r, msg::READ_MANY, &read_many_p(w, i, 1)).rest).1.pop().map_or(vec![], |x| x.1)
}

/// A channel, a zone, a pager name, a quick message and APRS's settings with any one byte of the record any of the 256, and cut short
/// or too long: refused with nothing changed, or taken as what the radio then says it has, the same after a restart, and written
/// back it changes nothing. The channel is on the active slot meanwhile, its screens drawn.
#[test]
fn records_with_any_byte_wrong() {
    let _t = theme_lock();
    let mut r = three_zones();
    let mut c = Console::open(&mut r);
    let mut name = [0u8; 16];
    name[..4].copy_from_slice(&1_234_567u32.to_le_bytes());
    name[4..8].copy_from_slice(b"Name");
    for (w, i, rec) in [(what::PAGER_NAME, 5u16, name.to_vec()), (what::QUICK, 3, b"\x01In the car".to_vec())] {
        assert_eq!(put_record(&mut c, &mut r, w, i, &rec), 0);
    }
    r.app.tick(r.app.now() + 5_000, &quiet());
    assert_eq!(c.one(&mut r, msg::TUNE, &[0, ferrite_core_c::link::tune::CHANNEL, 0, 0]).status, 0);
    let mut seen = [0u32; 2];
    for (w, i) in [(what::CHANNEL, 0u16), (what::ZONE, 1), (what::PAGER_NAME, 5), (what::QUICK, 3), (what::APRS, 0)] {
        let good = get_record(&mut c, &mut r, w, i);
        assert!(good.len() > 9, "{w}");
        let flip = |k: usize, v: u8| {
            let mut b = good.clone();
            b[k] = v;
            b
        };
        let mut all: Vec<Vec<u8>> = (0..good.len()).flat_map(|k| (0..=255).map(move |v| (k, v))).map(|(k, v)| flip(k, v)).collect();
        all.extend((1..good.len()).map(|n| good[..n].to_vec()));
        all.extend([1, 7, 40].map(|n| [&good[..], &vec![0xFF; n]].concat()).into_iter().filter(|b| b.len() < 230));
        for (n, b) in all.into_iter().enumerate() {
            let (was, ops) = (get_record(&mut c, &mut r, w, i), r.spi.ops());
            let taken = put_record(&mut c, &mut r, w, i, &b) == 0;
            seen[taken as usize] += 1;
            let has = get_record(&mut c, &mut r, w, i);
            if !taken {
                assert!(has == was && r.spi.ops() == ops, "{w}: refused, and changed: {b:?}");
                continue;
            }
            if n % 16 == 0 || w == what::CHANNEL && n % 256 > 250 {
                r.app.tick(r.app.now() + 1_000, &quiet());
                r.app.set_value(Item::Theme, 0);
                drawn(&mut r);
            }
            if n % 61 == 0 {
                r.app.tick(r.app.now() + 5_000, &quiet());
                r.restart();
                r.app.tick(5_000, &quiet());
                c = Console::open(&mut r);
                assert!(get_record(&mut c, &mut r, w, i) == has, "{w}: another after a restart: {b:?}");
                assert_eq!(c.one(&mut r, msg::TUNE, &[0, ferrite_core_c::link::tune::CHANNEL, 0, 0]).status, 0);
            }
            assert_eq!(put_record(&mut c, &mut r, w, i, &has), 0, "{w}: what it says it has it doesn't take: {has:?}");
            assert!(get_record(&mut c, &mut r, w, i) == has, "{w}: {b:?}");
        }
        assert_eq!(put_record(&mut c, &mut r, w, i, &good), 0);
        assert!(get_record(&mut c, &mut r, w, i) == good, "{w}");
    }
    assert!(seen[0] > 5_000 && seen[1] > 5_000, "{seen:?}");
}

/// And the same bytes wrong on the flash itself (a slip, another firmware's): the radio starts and draws, the others are as they were,
/// and the place can be written again.
#[test]
fn slots_with_any_byte_wrong() {
    let _t = theme_lock();
    let mut r = three_zones();
    let mut c = Console::open(&mut r);
    let rec = |k: u16| [&(1_000 + k as u32).to_le_bytes()[..], b"Name\0\0\0\0\0\0\0\0"].concat();
    let names: Vec<(u16, Vec<u8>)> = (0..16).map(|k| (k, rec(k))).collect();
    names.chunks(8).for_each(|n| assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::PAGER_NAME, n)).status, 0));
    r.app.save_now();
    r.app.unmount();
    let sectors = r.spi.0.borrow().sectors.clone();
    let find = |t: &[u8]| {
        let s = &sectors[&META];
        let at = s.windows(t.len()).position(|x| x == t).unwrap();
        META + (at / 64 * 64) as u32
    };
    let spi = || {
        let s = Spi::new();
        s.0.borrow_mut().sectors = sectors.clone();
        s
    };
    let read = |r: &mut Rt880, c: &mut Console| {
        let zones = (0..r.app.store().zones()).map(|z| (z, get_record(c, r, what::ZONE, z))).collect::<Vec<_>>();
        [zones, all_records(c, r, what::PAGER_NAME, 16)]
    };
    let was = {
        let mut r = Rt880::on(spi());
        let mut c = Console::open(&mut r);
        read(&mut r, &mut c)
    };
    // the second zone, and the second four of the names
    for (slot, k) in [(find(b"PMR 1"), 0usize), (find(&[0xEC, 0x03, 0, b'N']), 1)] {
        for at in 0..64usize {
            let now = sectors[&META][(slot - META) as usize + at];
            for v in [0, 1, 0x1F, 0x20, 0x7F, 0x80, 0xFE, 0xFF, now ^ 1, now ^ 0x80] {
                let s = spi();
                s.sector(META)[(slot - META) as usize + at] = v;
                let mut r = Rt880::on(s);
                r.app.tick(5_000, &quiet());
                drawn(&mut r);
                hold(&mut r, Key::Exit);
                drawn(&mut r);
                let mut c = Console::open(&mut r);
                let is = read(&mut r, &mut c);
                assert!(is[1 - k] == was[1 - k], "byte {at} is {v:#04x}");
                if k == 1 {
                    assert!(is[1].iter().all(|x| was[1].contains(x) || (4..8).contains(&x.0)) && was[1].iter().all(|x| is[1].contains(x) || (4..8).contains(&x.0)), "byte {at} is {v:#04x}: {:?}", is[1]);
                    // (cleared first: one can have come to be another's capcode, which is refused)
                    let clear = names[4..8].iter().map(|n| (n.0, vec![]));
                    clear.chain(names[4..8].iter().cloned()).for_each(|n| assert_eq!(c.one(&mut r, msg::WRITE_MANY, &many(what::PAGER_NAME, &[n])).status, 0, "byte {at} is {v:#04x}"));
                    assert!(read(&mut r, &mut c)[1] == was[1], "byte {at} is {v:#04x}: not again");
                }
            }
        }
    }
}

/// CHAN-11 beside PTT: the zones' keys, EXIT and PTT in any order, one straight after the other. What is keyed is the channel the slot is on then
/// and one that may be sent on, and it stays as it is until PTT is let go.
#[test]
fn the_zones_keys_beside_ptt() {
    use rt880_app::Cmd;
    let mut r = three_zones();
    // on 70 cm, where PTT may; every third is received only, and a zone of the airband
    for n in 0..57 {
        let mut c = r.app.store().get(n).unwrap();
        c.rx = 43_300_000 + n as u32 * 1250;
        c.flags |= if n % 3 == 1 { ferrite_app_c::chan::FLAG_RX_ONLY } else { 0 };
        r.app.store_mut().put(c).unwrap();
    }
    let mut con = Console::open(&mut r);
    for (s, n) in [(0, 0), (1, 7), (2, 48)] {
        assert_eq!(con.one(&mut r, msg::TUNE, &[s, ferrite_core_c::link::tune::CHANNEL, n, 0]).status, 0);
    }
    r.app.store_mut().put_zone(3, b"Air", rt880_app::store::ZONE_CFG).unwrap();
    let mut c = r.app.store().get(0).unwrap();
    (c.num, c.zone, c.rx, c.cfg.mode) = (57, 3, 11_800_000, 2);
    r.app.store_mut().put(c).unwrap();
    let mut k = 0x0880_c4bbu32;
    let mut rnd = |n: u32| {
        (k ^= k << 13, k ^= k >> 17, k ^= k << 5);
        k % n
    };
    let (mut live, mut down, mut keyed) = (quiet(), [false; 6], None);
    let keys = [Key::Side1, Key::Side2, Key::Exit, Key::Ptt, Key::Up, Key::Exit];
    let (mut overs, mut zones, mut refused) = (0, 0, 0);
    let mut zone = 0;
    for n in 0..60_000 {
        let i = rnd(7) as usize;
        if i < 6 {
            down[i] = !down[i];
            if !down[i] && i != 3 {
                r.app.key(Ev::Short(keys[i]));
            }
            r.app.key(if down[i] { Ev::Down(keys[i]) } else { Ev::Up(keys[i]) });
            refused += (i == 3 && down[3] && r.app.screen() != Screen::Tx) as u32;        } else {
            let t = r.app.now() + rnd(1500);
            r.app.tick(t, &live);
        }
        let a = r.app.active();
        for c in cmds(&mut r) {
            match c {
                Cmd::Tx(true) | Cmd::TxEmergency => {
                    let ch = r.app.store().get(r.app.slot(a).chan.unwrap()).unwrap();
                    assert!(ch.flags & ferrite_app_c::chan::FLAG_RX_ONLY == 0 && ch.cfg.mode < 2 && ch.rx == r.app.slot(a).f, "{n}: {ch:?}");
                    (keyed, live.tx_state, overs) = (Some((a, r.app.slot(a))), 1, overs + 1);
                }
                Cmd::Tx(false) | Cmd::TxCut => (keyed, live.tx_state) = (None, 0),
                _ => {}
            }
        }
        if let Some(k) = keyed {
            assert_eq!(k, (r.app.active(), r.app.slot(r.app.active())), "{n}: changed on the air");
        }
        let z = r.app.slot(a).chan.and_then(|c| r.app.store().get(c)).map_or(9, |c| c.zone);
        (zones, zone) = (zones + (z != zone) as u32, z);
    }
    println!("{overs} overs, {refused} refused, {zones} changes of zone");
    assert!(overs > 300 && refused > 50 && zones > 300);
}
