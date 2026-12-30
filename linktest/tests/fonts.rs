//! The fonts' part (rt880_app::fonts, rt880_app::digits): where it is, what the link lets be written there and what not,
//! and that names and the large digits are drawn the same from it as with the pixels built in, or in a plain font, never
//! blank, without a good one, with one that ends after the names (v0.67 to v0.69's), and with a half-written one.
use ferrite_core_c::link::{build, data, msg, parse, Status};
use ferrite_core_c::part::{self, HEADER, NAMES};
use ferrite_ui_c::assets::{self, DIG_17, NAME_22, NAME_26};
use ferrite_ui_c::canvas;
use ferrite_ui_c::fb::FrameBuffer;
use ferrite_ui_c::font4::{rle_row, Font4, Win};
use ferrite_ui_c::fonts::TITLE;
use ferrite_ui_c::gfx::{Align, Gfx, BG, TEXT};
use ferrite_ui_c::names;
use rt880_app::digits::{self, DIG_26, DIG_28, DIG_46};
use rt880_app::fonts::{self, AREA, AREA_END, ASK, ROOM};
use rt880_app::helptext;
use rt880_app::link::{Link, Port};
use rt880_app::flashmap::owned;
use rt880_app::store::{Done, Flash, FAULT};
use rt880_app::{App, Ev, Key, Live};
use std::sync::{Mutex, MutexGuard, OnceLock};

const SIZE: usize = 4 << 20;
const SECTOR: u32 = 4096;

/// The radio's 4 MB chip: every byte its own (its address in it), so a write anywhere it shouldn't be shows; the free
/// region blank, as in the dumps. One a process, as Ferrite's reader is. An erase or a program outside this firmware's
/// areas, written out here on their own, stops the test.
struct Chip {
    mem: Vec<u8>,
    writes: u32,
    /// Bytes read from the fonts' area, and in how many reads.
    read: usize,
    reads: usize,
    /// Writes from now on don't take.
    broken: bool,
}

// (one `chip()` a statement: its guard lives to the statement's end)

static CHIP: Mutex<Chip> = Mutex::new(Chip { mem: Vec::new(), writes: 0, read: 0, reads: 0, broken: false });
/// Ferrite's part state is the program's: one test at a time.
static ONE: Mutex<()> = Mutex::new(());

fn chip() -> MutexGuard<'static, Chip> {
    CHIP.lock().unwrap_or_else(|e| e.into_inner())
}

fn may(a: u32) -> bool {
    (0x0D_2000..0x0D_5000).contains(&a) || (0x0D_8000..0x0E_A000).contains(&a) || (0x0F_0000..0x0F_4000).contains(&a) || (AREA..AREA_END).contains(&a)
}

struct Spi;

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        let mut c = chip();
        if (AREA..AREA_END).contains(&a) {
            (c.read, c.reads) = (c.read + b.len(), c.reads + 1);
        }
        for (k, d) in b.iter_mut().enumerate() {
            *d = c.mem[(a as usize + k) % SIZE]; // the chip takes the low bits, as the real one does
        }
    }

    fn erase(&mut self, a: u32) -> Done {
        assert!(a % SECTOR == 0 && may(a), "erase at {a:#010x}");
        let mut c = chip();
        c.writes += 1;
        if c.broken {
            return Err(FAULT);
        }
        c.mem[a as usize..(a + SECTOR) as usize].fill(0xFF);
        Ok(())
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        let last = a + d.len() as u32 - 1;
        assert!(may(a) && may(last) && a / 256 == last / 256, "program at {a:#010x}, {} bytes", d.len());
        let mut c = chip();
        c.writes += 1;
        if c.broken {
            return Err(FAULT);
        }
        let at = &mut c.mem[a as usize..][..d.len()];
        at.iter_mut().zip(d).for_each(|(m, x)| *m &= x);
        if at == d { Ok(()) } else { Err(FAULT) }
    }
}

fn font_read(a: u32, b: &mut [u8]) -> bool {
    fonts::at(a, b.len()).map(|a| Spi.read(a, b)).is_some()
}

fn part_of(build: &str, body: &[u8]) -> Vec<u8> {
    [&part::header(&NAMES, build, body)[..], body].concat()
}

/// The file's part, as the packer (rt880-sim fonts) makes it.
fn part_for(build: &str) -> Vec<u8> {
    part_of(build, &[names::body(), digits::body().collect(), helptext::body().collect()].concat())
}

/// v0.67 to v0.69's: the names alone. The build is the same, so Ferrite's own check finds it good.
fn names_part() -> Vec<u8> {
    part_of(ferrite_core_c::BUILD, &names::body())
}

fn good_part() -> Vec<u8> {
    part_for(ferrite_core_c::BUILD)
}

struct Radio {
    app: App,
    link: Link,
    fb: FrameBuffer,
    ms: u32,
    seq: u8,
}

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

impl Radio {
    /// Power on, on the chip as it is, as the radio's main does it.
    fn start() -> Radio {
        let mut app = App::new();
        app.mount(Box::leak(Box::new(Spi)));
        fonts::mount(font_read);
        let mut r = Radio { app, link: Link::new(), fb: FrameBuffer::new(), ms: 0, seq: 0 };
        r.run(2_000);
        r
    }

    fn run(&mut self, ms: u32) {
        self.ms += ms;
        self.app.tick(self.ms, &Live::new());
        while self.app.pop_cmd().is_some() {}
        self.app.render(&mut self.fb);
    }

    fn tap(&mut self, k: Key) {
        for e in [Ev::Down(k), Ev::Short(k), Ev::Up(k)] {
            self.app.key(e);
        }
        self.run(20);
    }

    fn ask(&mut self, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
        self.seq = self.seq.wrapping_add(1);
        let mut w = [0u8; 300];
        let n = build(ty, self.seq, p, &mut w).expect("a frame");
        let mut out = Wire(Vec::new());
        for &b in std::iter::once(&0).chain(&w[..n]) {
            while !self.link.ready() {
                self.link.poll(&mut self.app, &mut out);
            }
            self.link.feed(b);
        }
        for _ in 0..4 {
            self.link.poll(&mut self.app, &mut out);
        }
        let mut body = out.0.strip_suffix(&[0]).expect("one whole answer").to_vec();
        let f = parse(&mut body).expect("a frame back");
        assert_eq!((f.ty, f.seq), (ty | 0x80, self.seq));
        (f.payload[0], f.payload[1..].to_vec())
    }

    /// [`ASK`]'s answer: whether the part is good.
    fn good(&mut self) -> bool {
        let (st, a) = self.ask(msg::DATA_READ, &[ASK]);
        assert_eq!((st, a.len()), (0, 25));
        assert_eq!(a[1..5], AREA.to_le_bytes());
        assert_eq!(a[5..9], ROOM.to_le_bytes());
        let b = ferrite_core_c::BUILD.as_bytes();
        assert!(a[9..].starts_with(b) && a[9 + b.len()..].iter().all(|&c| c == 0), "the build the part must be for");
        a[0] == 1
    }

    fn erase(&mut self, a: u32) -> u8 {
        self.ask(msg::DATA_WRITE, &[&[data::ERASE][..], &a.to_le_bytes()].concat()).0
    }

    fn program(&mut self, a: u32, d: &[u8]) -> u8 {
        self.ask(msg::DATA_WRITE, &[&[data::PROGRAM][..], &a.to_le_bytes(), d].concat()).0
    }

    /// The part written as the installers write it.
    fn install(&mut self, v: &[u8]) {
        for a in (AREA..AREA + v.len() as u32).step_by(SECTOR as usize) {
            assert_eq!(self.erase(a), 0);
        }
        for (k, d) in v.chunks(data::PROGRAM_MAX).enumerate() {
            assert_eq!(self.program(AREA + (k * data::PROGRAM_MAX) as u32, d), 0);
        }
    }

    fn screen(&self) -> Vec<u16> {
        self.fb.px.clone()
    }

    /// About's words, as drawn.
    fn about(&mut self) -> Vec<u8> {
        self.app.key(Ev::Long(Key::Menu));
        self.tap(Key::Digit(9));
        self.tap(Key::Digit(8));
        assert_eq!(self.app.screen(), rt880_app::Screen::About);
        let mut ui = self.ask(msg::UI, &[3]).1;
        for _ in 0..8 {
            ui.extend(self.ask(msg::MORE, &[]).1);
        }
        ui
    }

    /// Slots A and B on channels: a large name on the active card, a smaller one on another.
    fn names_on_home(&mut self) -> Vec<u16> {
        self.tap(Key::Exit); // B, on a channel
        self.run(2_000);
        self.screen()
    }
}

/// Every character of both fonts, a line at a time, through Ferrite's bands as home draws its cards.
fn alphabet() -> Vec<u16> {
    let mut fb = FrameBuffer::new();
    let all: Vec<u8> = (0x20..0x7F).collect();
    for (k, line) in all.chunks(12).enumerate() {
        for (f, y) in [(&NAME_26, k as i32 * 36), (&NAME_22, 0)] {
            canvas::banded(&mut fb, 0, y, 240, 36, BG, |b| {
                b.text4(4, y + 28, line, f, TEXT, BG);
            });
        }
    }
    fb.px
}

/// Every character of the three digit fonts, a line at a time, and each by itself in the middle of a box: centring
/// measures its ink.
fn all_digits(fonts: [&'static Font4; 3]) -> Vec<u16> {
    let mut fb = FrameBuffer::new();
    for (k, f) in fonts.into_iter().enumerate() {
        for (i, s) in [&b"-.01234"[..], b"567 89"].into_iter().enumerate() {
            canvas::banded(&mut fb, 0, (k * 2 + i) as i32 * 50, 240, 50, BG, |b| {
                b.text4(2, (k * 2 + i) as i32 * 50 + 45, s, f, TEXT, BG);
            });
        }
    }
    let mut px = fb.px;
    for f in fonts {
        let mut fb = FrameBuffer::new();
        for (i, c) in b"-.0123456789".iter().enumerate() {
            let (x, y) = (i as i32 % 4 * 60, i as i32 / 4 * 60);
            canvas::banded(&mut fb, x, y, 60, 60, BG, |b| {
                b.text4_aligned(x + 30, y + 50, Align::Center, &[*c], f, TEXT, BG);
            });
        }
        px.extend(fb.px);
    }
    px
}

fn ours() -> [&'static Font4; 3] {
    [&DIG_46, &DIG_28, &DIG_26]
}

/// What these draw with the pixels built in: taken once, before any test sets the reader.
struct Built {
    alphabet: Vec<u16>,
    digits: Vec<u16>,
    home: Vec<u16>,
}

fn begin() -> (MutexGuard<'static, ()>, &'static Built) {
    static BUILT: OnceLock<Built> = OnceLock::new();
    let g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut c = chip();
        c.mem = (0..SIZE as u32).map(|a| (a ^ a >> 8 ^ a >> 16) as u8 & 0x7F).collect();
        c.mem[0x0D_8000..0x10_0000].fill(0xFF);
        c.mem[AREA as usize..AREA_END as usize].fill(0xFF);
        (c.writes, c.read, c.broken) = (0, 0, false);
    }
    let b = BUILT.get_or_init(|| {
        assert!(!part::has_reader());
        let mut app = App::new();
        app.mount(Box::leak(Box::new(Spi)));
        let mut r = Radio { app, link: Link::new(), fb: FrameBuffer::new(), ms: 0, seq: 0 };
        r.run(2_000);
        let b = Built { alphabet: alphabet(), digits: all_digits(ours()), home: r.names_on_home() };
        assert!(b.digits == all_digits([&assets::DIG_46, &assets::DIG_28, &assets::DIG_26]), "as Ferrite's own, DIG_26 packed too");
        chip().mem[0x0D_8000..0x10_0000].fill(0xFF);
        chip().mem[AREA as usize..AREA_END as usize].fill(0xFF);
        b
    });
    (g, b)
}

/// The part straight onto the chip (an install that has been).
fn put(v: &[u8]) {
    chip().mem[AREA as usize..][..v.len()].copy_from_slice(v);
}

fn outside() -> Vec<u8> {
    let c = chip();
    [&c.mem[..AREA as usize], &c.mem[AREA_END as usize..]].concat()
}

/// The help box's words come from the part, in the menus and in every setting's editor; without a part, or with the one of
/// v0.72 to v0.84 (it ends after the digits), the box is empty, the radio says the part isn't good, and why a row is grey stays.
#[test]
fn the_help_texts_are_on_the_part() {
    let _g = begin();
    let older = part_of(ferrite_core_c::BUILD, &[names::body(), digits::body().collect()].concat());
    let help = |r: &mut Radio| {
        let mut b = r.ask(msg::UI, &[1]).1;
        let mut ui = b[1..].to_vec();
        while b[0] != 0 {
            b = r.ask(msg::MORE, &[]).1;
            ui.extend(&b[1..]);
        }
        String::from_utf8_lossy(&ui).into_owned()
    };
    for (v, good) in [(Some(good_part()), true), (Some(older), false), (None, false)] {
        chip().mem[AREA as usize..AREA_END as usize].fill(0xFF);
        if let Some(v) = &v {
            put(v);
        }
        let mut r = Radio::start();
        assert_eq!(r.good(), good);
        r.tap(Key::Menu);
        let ui = help(&mut r);
        assert!(ui.contains(if good { "help \"Squelch\" \"Audio opens above this level.\"" } else { "help \"Squelch\" \"\"" }), "{ui}");
        // each menu's rows gone through, and each setting opened and closed
        let mut opened = 0;
        for g in [&[][..], &[0], &[0, 1], &[0, 2], &[0, 2, 6], &[0, 3], &[0, 3, 1], &[0, 4], &[0, 5], &[0, 5, 5], &[0, 6], &[0, 7], &[0, 7, 1], &[0, 7, 3], &[0, 7, 4], &[0, 7, 5], &[0, 7, 7], &[0, 8], &[0, 8, 3], &[0, 8, 5], &[0, 8, 6], &[0, 8, 8], &[0, 9], &[0, 9, 1]] {
            // each row on a radio just started: what a row opens has keys of its own
            for k in 0..10 {
                let mut r = Radio::start();
                r.tap(Key::Menu);
                g.iter().for_each(|&d| r.tap(Key::Digit(d)));
                let at = r.app.screen();
                (0..k).for_each(|_| r.tap(Key::Down));
                let ui = help(&mut r);
                let line = ui.lines().find(|l| l.starts_with("help ")).unwrap_or_else(|| panic!("{ui}"));
                let grey = ui.lines().any(|l| l.starts_with("row ") && l.ends_with(" sel grey"));
                assert!(line.ends_with(" \"\"") == (!good && !grey), "{line}");
                r.tap(Key::Menu);
                if matches!(r.app.screen(), rt880_app::Screen::Edit(_)) {
                    opened += 1;
                    r.tap(Key::Exit);
                    assert_eq!(r.app.screen(), at);
                }
            }
        }
        assert!(opened > 60, "{opened} settings opened");
    }
}

#[test]
fn from_the_part_names_and_digits_are_drawn_as_built_in() {
    let (_g, built) = begin();
    put(&good_part());
    let mut r = Radio::start();
    assert!(r.good());
    assert!(!r.about().windows(13).any(|w| w == b"Fonts missing"));
    let mut r = Radio::start();
    assert!(alphabet() == built.alphabet, "every character of both fonts");
    let reads = chip().read;
    assert!(all_digits(ours()) == built.digits, "every digit of the three");
    assert!(chip().read > reads, "from the part");
    assert!(r.names_on_home() == built.home, "home");
}

/// What Ferrite's windows ask of a font on the part, as its own test has it for the names: a row of 16 bytes at the
/// most. (A glyph of DIG_46 is longer than the 256 bytes that centring measures: `all_digits` centres each.)
#[test]
fn a_row_of_digits_fits_ferrites_window() {
    let _g = begin();
    put(&good_part());
    Radio::start();
    for f in ours() {
        assert!(f.rle);
        for g in f.glyphs {
            let (mut pos, mut row) = (g.off as usize, [0u8; 64]);
            for _ in 0..g.h() {
                let from = pos;
                rle_row(f.bits, &mut pos, g.w() as usize, &mut row);
                assert!(pos - from <= Win::ROW_MAX, "a row of {} bytes", pos - from);
            }
        }
    }
}

/// Between a new firmware's start and its fonts' install, and when they never come.
#[test]
fn a_part_with_the_names_alone_gives_the_names_and_plain_digits() {
    let (_g, built) = begin();
    let v = names_part();
    put(&v);
    let mut r = Radio::start();
    assert!(part::ok(&NAMES), "Ferrite's check finds it good");
    assert!(!r.good(), "and the installers are told it isn't, so that they write the new one");
    assert!(alphabet() == built.alphabet, "the names are drawn from it");
    let home = r.names_on_home();
    for f in ours() {
        assert!(core::ptr::eq(f, &DIG_17));
    }
    assert!(r.about().windows(13).any(|w| w == b"Fonts missing"), "About");
    // home as with the whole part but for the frequencies: the names there, large, and the digits in DIG_17
    assert!(home != built.home);
    let row = |p: &[u16], y: i32| p[y as usize * 240..][..240].to_vec();
    let same = (0..320).filter(|&y| row(&home, y) == row(&built.home, y)).count();
    assert!(same > 200, "only the frequencies' rows are others: {same}");
    chip().mem[AREA as usize..AREA_END as usize].fill(0xFF);
    let none = Radio::start().names_on_home();
    assert!(none != home, "with no part the names are plain too");
    // a part whose digits are another firmware's (longer, the right length, one of these changed): the same
    let body = &[names::body(), digits::body().collect()].concat()[..];
    let mut other = body.to_vec();
    *other.last_mut().unwrap() ^= 1;
    for (what, b) in [("the mark another's", &other[..]), ("no mark", &body[..body.len() - 4]), ("half of it", &body[..body.len() - 1]), ("longer", &[&other[..], &[0; 900]].concat())] {
        put(&part_of(ferrite_core_c::BUILD, b));
        let mut r = Radio::start();
        assert!(part::ok(&NAMES) && !r.good(), "{what}");
        assert!(r.names_on_home() == home, "{what}");
    }
    // the installers' part over it: the area starts erased here, as they leave it
    put(&v);
    let mut r = Radio::start();
    r.names_on_home();
    r.install(&good_part());
    assert!(r.good());
    r.run(20);
    assert!(r.screen() == built.home, "and home with all of them");
}

/// Console's own writes (RT880 Console's core) put this part over an older one.
#[test]
fn console_writes_it_over_an_older_part() {
    let (_g, built) = begin();
    put(&names_part());
    let mut r = Radio::start();
    r.names_on_home();
    assert!(!r.good(), "so Console doesn't stop at \"there already\", and its page offers to write them");
    let before = outside();
    let file = [&[0; ferrite_console_core::rt880boot::IMAGE][..], &good_part()].concat();
    for w in ferrite_console_core::rt880boot::font_writes(&file, AREA, ROOM, true).expect("a place for them") {
        assert_eq!(r.ask(msg::DATA_WRITE, &w).0, 0);
    }
    assert!(r.good());
    r.run(20);
    assert!(r.screen() == built.home);
    assert!(outside() == before);
}

/// The part's names stay where they are, so v0.67 to v0.69, which look no further, take a longer part.
#[test]
fn an_older_firmware_takes_this_part_for_its_names() {
    let (v, old) = (good_part(), names_part());
    assert!(v.len() > old.len() && v[HEADER..][..old.len() - HEADER] == old[HEADER..]);
    let mut read = |a: u32, b: &mut [u8]| {
        b.copy_from_slice(&v[(a - NAMES.slot.start) as usize..][..b.len()]);
        true
    };
    assert_eq!(part::check(&NAMES, ferrite_core_c::BUILD, &mut read), Some((v.len() - HEADER) as u32), "its whole check at the start");
}

/// An install that stops anywhere, over any part: plain fonts, a restart too, until it is done again.
#[test]
fn an_install_cut_short_leaves_plain_fonts() {
    let (_g, built) = begin();
    let v = good_part();
    let none = Radio::start().names_on_home();
    let sectors = v.len().div_ceil(SECTOR as usize);
    let chunks = v.len().div_ceil(data::PROGRAM_MAX);
    // erases done, then programs done: the first alone, all the erases, a few, up to the names' end, all but the last
    let names = names_part().len() / data::PROGRAM_MAX;
    for (what, was) in [("nothing", vec![]), ("the names' part", names_part()), ("this part", v.clone())] {
        for (e, p) in [(1, 0), (sectors, 0), (sectors, 1), (sectors, 5), (sectors, names), (sectors, names + 1), (sectors, chunks - 1)] {
            chip().mem[AREA as usize..AREA_END as usize].fill(0xFF);
            put(&was);
            let mut r = Radio::start();
            r.names_on_home();
            for k in 0..e {
                assert_eq!(r.erase(AREA + k as u32 * SECTOR), 0);
                r.run(20);
            }
            for (k, d) in v.chunks(data::PROGRAM_MAX).enumerate().take(p) {
                assert_eq!(r.program(AREA + (k * data::PROGRAM_MAX) as u32, d), 0);
            }
            r.run(20);
            assert!(r.screen() == none, "over {what}, {e} erased, {p} written: all of home in the plain fonts, nothing left of the large");
            assert!(!r.good(), "over {what}, {e} erased, {p} written");
            let mut r = Radio::start();
            assert!(!r.good());
            assert!(r.names_on_home() == none, "and after a restart");
            r.install(&v);
            assert!(r.good(), "written again, whole");
            r.run(20);
            assert!(r.screen() == built.home);
        }
    }
}

/// Every screen uses the digits by our name for them: Ferrite's own would put its pixels back in the firmware.
#[test]
fn no_screen_uses_ferrites_own_digits() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src");
    let files = |d: &std::path::Path| std::fs::read_dir(d).unwrap().map(|f| f.unwrap().path()).collect::<Vec<_>>();
    let mut seen = 0;
    let files = |d: &std::path::Path| files(&d).into_iter().flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] }).collect::<Vec<_>>();
    let all = files(&dir).into_iter().flat_map(|p| if p.is_dir() { files(&p) } else { vec![p] });
    for f in all.filter(|p| !p.ends_with("digits.rs")) {
        let t = std::fs::read_to_string(&f).unwrap();
        for u in t.split(';').filter(|u| u.trim_start().starts_with("use ferrite_ui") || u.contains("ferrite_ui::assets::DIG")) {
            assert!(!["DIG_46", "DIG_28", "DIG_26"].iter().any(|d| u.contains(d)), "{}: {}", f.display(), u.trim());
        }
        seen += t.contains("use crate::digits::") as usize;
    }
    assert!(seen >= 9, "{seen} files use them");
}

#[test]
fn the_part_is_checked_at_the_start_not_at_each_draw() {
    let (_g, _) = begin();
    let v = good_part();
    put(&v);
    let mut r = Radio::start();
    let n = |f: &mut dyn FnMut()| {
        {
            let mut c = chip();
            (c.read, c.reads) = (0, 0);
        }
        f();
        chip().read
    };
    assert!(n(&mut || fonts::mount(font_read)) >= v.len(), "the start's check reads it whole");
    assert!(n(&mut || assert!(r.good())) == 0, "asking doesn't check again");
    r.names_on_home();
    r.app.key(Ev::Long(Key::Menu));
    r.run(20);
    let draw = n(&mut || {
        r.app.key(Ev::Long(Key::Exit));
        r.run(20);
    });
    eprintln!("home, its names and digits drawn: {draw} bytes in {} reads", chip().reads);
    assert!(draw > 0 && draw < v.len() / 2, "home reads its names' and digits' own rows: {draw}");
    // the reader has the part's place and no other: Ferrite's other parts aren't looked for in what stock keeps there
    for k in part::KINDS.iter().filter(|k| k.magic != NAMES.magic) {
        assert_eq!(fonts::at(k.slot.start, 32), None, "{}", k.file);
    }
    let (from, to) = (NAMES.slot.start, NAMES.slot.end);
    assert_eq!((fonts::at(from, 32), fonts::at(to - 1, 1)), (Some(AREA), Some(AREA_END - 1)));
    for (a, n) in [(from - 1, 2), (to - 1, 2), (to, 1), (AREA, 32), (0, 1), (u32::MAX, 1), (u32::MAX, 2)] {
        assert_eq!(fonts::at(a, n), None, "{a:#010x}+{n}");
    }
}

#[test]
fn installed_over_the_link_while_the_radio_runs_on() {
    let (_g, built) = begin();
    let mut r = Radio::start();
    assert!(!r.good(), "a blank area");
    let plain = r.names_on_home();
    assert!(plain != built.home);
    let v = good_part();
    let before = outside();
    // the slots' save waits meanwhile, and home is drawn between the writes: the plain font, never a half-written one
    for a in (AREA..AREA + v.len() as u32).step_by(SECTOR as usize) {
        assert_eq!(r.erase(a), 0);
    }
    for (k, d) in v.chunks(data::PROGRAM_MAX).enumerate() {
        assert_eq!(r.program(AREA + (k * data::PROGRAM_MAX) as u32, d), 0);
        if k % 32 == 0 {
            assert!(core::ptr::eq(ferrite_ui_c::names::usable(&NAME_26), &TITLE));
            assert!(alphabet() != built.alphabet);
        }
    }
    assert!(outside() == before, "nothing written but the fonts");
    assert!(r.good(), "checked when asked");
    r.run(20);
    assert!(r.screen() == built.home, "and home drawn again with them");
    r.run(20_000); // the slots' save
    assert!(outside() != before, "the store writes on as before");
    let mut r = Radio::start();
    assert!(r.good(), "and after a restart");
    assert!(chip().mem[AREA as usize..][..v.len()] == v);
}

#[test]
fn a_bad_part_is_the_title_font_never_blank() {
    let (_g, built) = begin();
    let v = good_part();
    let cases: [(&str, Vec<u8>); 5] = [
        ("none", vec![]),
        ("another build's", part_for("0000000")),
        ("a bit wrong", {
            let mut v = v.clone();
            v[HEADER + 9_000] ^= 1;
            v
        }),
        ("cut short", v[..3 * SECTOR as usize].to_vec()),
        ("a length past the area", {
            let mut v = v.clone();
            v[24..28].copy_from_slice(&(ROOM - 16).to_le_bytes());
            v
        }),
    ];
    let mut plain = None;
    for (what, p) in cases {
        chip().mem[AREA as usize..AREA_END as usize].fill(0xFF);
        chip().mem[0x0D_8000..0x0F_4000].fill(0xFF);
        put(&p);
        let mut r = Radio::start();
        assert!(!r.good(), "{what}");
        let home = r.names_on_home();
        assert!(home != built.home, "{what}: not the large font");
        assert!(core::ptr::eq(ferrite_ui_c::names::usable(&NAME_22), &TITLE), "{what}");
        assert!(plain.get_or_insert(home.clone()) == &home, "{what}: all the same plain font");
        // the name's own box (home.rs: x 14-226, the active card's name rows) has ink in it
        let lit = (20 * 240..220 * 240).filter(|&i| home[i] == TEXT).count();
        assert!(lit > 300, "{what}: {lit}");
        assert!(r.about().windows(13).any(|w| w == b"Fonts missing"), "{what}: About");
    }
}

/// Only the fonts' area: every other address refused with nothing written, whatever the arithmetic would make of it.
#[test]
fn every_other_address_is_refused() {
    let (_g, _) = begin();
    put(&good_part());
    let mut r = Radio::start();
    r.run(60_000);
    let state = || {
        let c = chip();
        (c.mem.clone(), c.writes)
    };
    let before = state();
    let (refused, bad) = (Status::Refused as u8, Status::BadArg as u8);
    for a in [
        0, 0x1000, 0x2000, // the calibration, both copies; stock's settings
        0x05_0000, 0x0C_5000, 0x0D_2000, 0x0D_6000, 0x0D_7000, // nicFW's, free, stock's
        0x0D_8000, 0x0E_9000, 0x0F_0000, 0x0F_3000, 0x0F_4000, 0x0F_B000, // the store, the logs, where the area was before v0.106
        0x0F_C000, 0x10_0000, 0x12_6000, 0x28_0000, 0x34_2000, 0x3F_F000, // APRS's, stock's, the patch, Ferrite's own place, stock's again
        0x3D_1000, 0x3D_2000, 0x3D_D000, // the sector after the boot picture, which is right after it (tests/bootpic.rs), spare, the pages' before v0.106
        0x40_0000, 0x7A_3000, 0x13A_3000, 0x83A_3000, // the area again for a chip that takes only 22 or 24 bits
        0x0800_2000, 0x0800_3000, 0x083A_3000, 0x7FFF_F000, 0x8000_0000, 0xFFFF_F000, // the MCU's flash, the ends
    ] {
        assert_eq!(r.erase(a), refused, "erase {a:#010x}");
        for d in [&[0u8; 1][..], &[0; 64]] {
            assert_eq!(r.program(a, d), refused, "program {a:#010x}, {}", d.len());
            assert_eq!(r.program(a + 0xFC0, d), refused, "program {:#010x}, {}", a + 0xFC0, d.len());
        }
        assert!(!fonts::ours(a, SECTOR) && !fonts::ours(a, 1), "the driver's own check: {a:#010x}");
    }
    assert_eq!(r.program(0xFFFF_FFFF, &[0]), refused);
    // (what is before it is the pages': tests/pages.rs)
    assert_eq!(r.program(0x3D_1000, &[0]), refused);
    // lengths and places Ferrite calls bad arguments
    for d in [0, 65, 200] {
        assert_eq!(r.program(AREA, &vec![0; d]), bad, "{d} bytes");
    }
    for (a, n) in [(AREA - 1, 2), (AREA + 0xFF, 2), (AREA + 0xC1, 64), (AREA_END - 1, 2), (0xFFFF_FFFF, 2), (0xFFFF_FFC1, 64)] {
        assert_eq!(r.program(a, &vec![0; n]), bad, "across a page: {a:#010x}, {n}");
    }
    for a in [AREA + 1, AREA + 0x800, AREA_END - 1, 0xFFFF_FFFF] {
        assert_eq!(r.erase(a), bad, "not a sector's start: {a:#010x}");
    }
    // the payload itself cut short, too long, or another op (STAMP, PART: Ferrite's; the rest nobody's)
    let at = AREA.to_le_bytes();
    for n in 0..4 {
        for op in [data::ERASE, data::PROGRAM] {
            assert_eq!(r.ask(msg::DATA_WRITE, &[&[op][..], &at[..n]].concat()).0, bad, "{n} bytes of an address");
        }
    }
    assert_eq!(r.ask(msg::DATA_WRITE, &[data::ERASE, at[0], at[1], at[2], at[3], 0]).0, bad, "an erase with something after it");
    assert_eq!(r.ask(msg::DATA_WRITE, &[]).0, refused);
    for op in 2..=255u8 {
        assert_eq!(r.ask(msg::DATA_WRITE, &[op, at[0], at[1], at[2], at[3], 1]).0, refused, "op {op}");
    }
    assert!(state() == before, "nothing written");
    assert!(r.good(), "and the part still counts");
    // the store's guard, which the radio's driver shares: an address whose end wraps isn't the store's
    for a in [0xFFFF_F000u32, 0xFFFF_FF00] {
        assert!(!owned(a, a.wrapping_neg()) && !owned(a, SECTOR) && !fonts::ours(a, SECTOR));
    }
}

#[test]
fn not_while_transmitting() {
    use rt880_app::model::Item;
    let (_g, _) = begin();
    let v = good_part();
    put(&v);
    let mut r = Radio::start();
    r.app.set_value(Item::Region, 3);
    r.app.key(Ev::Down(Key::Ptt));
    assert_eq!(r.app.screen(), rt880_app::Screen::Tx);
    let writes = chip().writes;
    assert_eq!(r.erase(AREA), Status::Busy as u8);
    assert_eq!(r.program(AREA + 0x5000, &[0; 64]), Status::Busy as u8);
    assert_eq!(r.erase(0), Status::Refused as u8, "never, not later");
    assert_eq!(chip().writes, writes);
    assert!(r.good(), "the part is as it was");
    r.app.key(Ev::Up(Key::Ptt));
    r.run(20);
    // let go: over the good one that is there, which stops counting at the first write
    assert_eq!(r.erase(AREA + 4 * SECTOR), 0);
    assert!(core::ptr::eq(ferrite_ui_c::names::usable(&NAME_26), &TITLE));
    r.install(&v);
    assert!(r.good());
}

#[test]
fn a_write_that_doesnt_take_says_so() {
    let (_g, built) = begin();
    let v = good_part();
    put(&v);
    let mut r = Radio::start();
    // bytes that aren't erased: programming only clears bits
    let (st, why) = r.ask(msg::DATA_WRITE, &[&[data::PROGRAM][..], &(AREA + 64).to_le_bytes(), &[0xFF; 8]].concat());
    assert_eq!((st, &why[..]), (Status::Invalid as u8, &b"flash: a write failed"[..]), "Ferrite's words, which Console tries again on");
    assert!(r.good(), "nothing was changed by it, and it is checked again");
    chip().broken = true;
    assert_eq!(r.erase(AREA), Status::Invalid as u8);
    chip().broken = false;
    r.install(&v[..v.len() - 1]);
    assert!(!r.good(), "a byte short");
    r.install(&v);
    assert!(r.good() && alphabet() == built.alphabet);
}
