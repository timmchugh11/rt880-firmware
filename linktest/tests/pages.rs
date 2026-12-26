//! The pages' part (rt880_app::overlay). Which bytes its loader accepts, with every single bit of a part changed, a part cut
//! short at every write, another build's, blank and zeroed flash; and what the link lets be written for it, on a chip that
//! stops the test at any erase or program outside this firmware's areas. (Never one on the air: console.rs,
//! `pages_wait_for_the_transmitter`.)
use ferrite_core_c::link::{build, data, msg, parse};
use ferrite_core_c::part::crc32;
use rt880_app::link::{Link, Port};
use rt880_app::overlay::{fetch, font, ours, Missed, Why, ASK, ASK_MORE, FONTS, PAGES, PART, PLACES, ROOM, SIZE};
use rt880_app::store::{Done, Flash, FAULT};
use rt880_app::App;
use std::sync::Mutex;

const SECTOR: u32 = 4096;
const STAMP: u32 = 0x1234_5678;

static MEM: Mutex<Vec<u8>> = Mutex::new(Vec::new());

fn may(a: u32) -> bool {
    (0x0D_2000..0x0D_5000).contains(&a) || (0x0D_8000..0x0E_A000).contains(&a) || (0x0F_0000..0x0F_C000).contains(&a) || page_place(a)
}

/// The pages' two places: free in every dump and every firmware looked at (docs/HARDWARE.md).
fn page_place(a: u32) -> bool {
    (0x3D_D000..0x3F_F000).contains(&a) || (0x34_3000..0x35_2000).contains(&a) || (0x0C_6000..0x0D_2000).contains(&a)
}

struct Spi;
impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        b.copy_from_slice(&MEM.lock().unwrap()[a as usize..][..b.len()]);
    }
    fn erase(&mut self, a: u32) -> Done {
        assert!(a % SECTOR == 0 && may(a), "erase at {a:#010x}");
        MEM.lock().unwrap()[a as usize..][..SECTOR as usize].fill(0xFF);
        Ok(())
    }
    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        let last = a + d.len() as u32 - 1;
        assert!(may(a) && may(last) && a / 256 == last / 256, "program at {a:#010x}, {} bytes", d.len());
        let mut m = MEM.lock().unwrap();
        let at = &mut m[a as usize..][..d.len()];
        at.iter_mut().zip(d).for_each(|(m, x)| *m &= x);
        if at == d { Ok(()) } else { Err(FAULT) }
    }
}

/// A part of these pages, as tools/pages.py writes it.
fn part(stamp: u32, pages: &[Vec<u8>]) -> Vec<u8> {
    let (mut head, mut rest) = (Vec::new(), Vec::<u8>::new());
    for p in pages {
        for w in [stamp, crc32(0, p), PART + (pages.len() * 16 + rest.len()) as u32, p.len() as u32] {
            head.extend(w.to_le_bytes());
        }
        rest.extend(p);
    }
    head.extend(rest);
    head
}

fn page(n: usize, k: u32) -> Vec<u8> {
    (0..n as u32).map(|i| ((i ^ k).wrapping_mul(0x9E37_79B1) >> 17) as u8).collect()
}

fn get(v: &[u8], stamp: u32, u: u8, window: usize) -> Result<Vec<u8>, Why> {
    let mut to = vec![0u8; window];
    let read = |a: u32, b: &mut [u8]| {
        for (k, d) in b.iter_mut().enumerate() {
            *d = a.checked_sub(PART).and_then(|o| v.get(o as usize + k)).copied().unwrap_or(0xFF);
        }
        true
    };
    fetch(read, stamp, u, &mut to).map(|n| to[..n].to_vec())
}

#[test]
fn a_good_one_and_what_isnt() {
    let w = SIZE;
    let pages = [page(1960, 1), page(w, 2), page(w + 1, 3), page(7, 4)];
    let v = part(STAMP, &pages);
    assert_eq!(get(&v, STAMP, 0, w).as_ref(), Ok(&pages[0]));
    assert_eq!(get(&v, STAMP, 1, w).as_ref(), Ok(&pages[1]), "as long as the window");
    assert_eq!(get(&v, STAMP, 2, w), Err(Why::Absent), "a byte longer");
    assert_eq!(get(&v, STAMP, 3, w).as_ref(), Ok(&pages[3]));
    assert_eq!(get(&v, STAMP + 1, 0, w), Err(Why::Absent), "another build's");
    for (what, fill) in [("blank", 0xFFu8), ("zeroed", 0)] {
        let b = vec![fill; ROOM as usize];
        for st in [STAMP, 0, u32::MAX] {
            assert_eq!(get(&b, st, 0, w), Err(Why::Absent), "{what}, the firmware's own CRC-32 {st:#x}");
        }
    }
    assert_eq!(fetch(|_, _| false, STAMP, 0, &mut vec![0; w]), Err(Why::Absent), "no flash");
}

/// The build itself stops where a place of overlay.rs's isn't one.
#[test]
fn where_a_place_may_be() {
    use rt880_app::overlay::may_be;
    assert!(PLACES.iter().all(|&(at, room)| may_be(at, room)));
    assert!(may_be(0x0C_6000, 0xC000), "v0.89's, up to the channels' positions");
    // the calibration, stock's data, the positions, the waypoints, the store, the logs, the fonts, the SSB patch, the pictures; the last sector; no sectors
    for (at, room) in [(0, 0x1000), (0x1000, 0x1000), (0x0C_5000, 0x1000), (0x0C_6000, 0xD000), (0x0D_2000, 0x1000), (0x0D_5000, 0x1000), (0x0C_6000, 0x1_3000), (0x0D_8000, 0x1000), (0x0F_0000, 0x1000), (0x0F_4000, 0x8000), (0x12_6000, 0x4000), (0x34_2000, 0x2000), (0x0C_6000, 0x33_9000), (0x3D_D000, 0x2_3000), (0x34_3000, 0), (0x34_3100, 0x1000), (0x34_3000, 0x800), (0xFFFF_F000, 0x1000)] {
        assert!(!may_be(at, room), "{at:#x} {room:#x}");
    }
}

/// A page in the second place and in the third, and entries that lead out of all: into stock's pictures and prompts beside the
/// one, stock's data and the channels' positions beside the other, the calibration, over a place's end, from one into the next.
#[test]
fn the_further_places() {
    let p = page(1960, 1);
    let mut flash = vec![0xFFu8; 4 << 20];
    let mut at = |to: u32| {
        flash[to as usize..][..p.len()].copy_from_slice(&p);
        for (k, w) in [STAMP, crc32(0, &p), to, p.len() as u32].into_iter().enumerate() {
            flash[PART as usize + 4 * k..][..4].copy_from_slice(&w.to_le_bytes());
        }
        let read = |a: u32, b: &mut [u8]| (b.copy_from_slice(&flash[a as usize..][..b.len()]), true).1;
        let mut to = vec![0u8; SIZE];
        fetch(read, STAMP, 0, &mut to).map(|n| to[..n] == p)
    };
    let ((b, n), (c, m)) = (PLACES[1], PLACES[2]);
    for to in [PART + 16, PART + ROOM - 1960, b, b + 24, b + n - 1960, c, c + 24, c + m - 1960] {
        assert_eq!(at(to), Ok(true), "{to:#x}");
    }
    for to in [0, 0x1000, c - 1, c - 1960, c + m - 1959, c + m, 0x0F_4000, 0x12_6000, b - 1, b - 1960, b + n - 1959, b + n, PART - 1, PART + ROOM - 1959, 0x3F_F000] {
        assert_eq!(at(to), Err(Why::Absent), "{to:#x}");
    }
    let console = ferrite_console_core::rt880boot::PLACES;
    assert_eq!(PLACES.map(|(a, n)| a..a + n), console, "Console writes the same places");
}

/// An entry of no bytes is no page, whatever its sum: nothing would be loaded, and what the window still holds would run.
#[test]
fn one_of_no_bytes() {
    let v = part(STAMP, &[page(0, 1), page(300, 2)]);
    assert_eq!(get(&v, STAMP, 0, SIZE), Err(Why::Absent));
    assert!(get(&v, STAMP, 1, SIZE).is_ok());
}

/// Every bit of a page and its entry, one at a time.
#[test]
fn any_one_bit() {
    let pages = [page(1960, 1), page(300, 2)];
    let mut v = part(STAMP, &pages);
    for bit in 0..(32 + 1960) * 8 {
        v[bit / 8] ^= 1 << (bit % 8);
        let own = !(16 * 8..32 * 8).contains(&bit); // the second's entry
        assert_eq!(get(&v, STAMP, 0, 4096).is_err(), own, "bit {bit}");
        assert_eq!(get(&v, STAMP, 1, 4096).is_err(), !own || bit / 8 >= 32 + 1960, "bit {bit}, the other page");
        v[bit / 8] ^= 1 << (bit % 8);
    }
}

/// Stopped after each write of 64 bytes, over blank flash and over noise: a page is taken only once all of it is there.
#[test]
fn cut_anywhere() {
    let pages = [page(1960, 1), page(4096, 2), page(333, 3)];
    let v = part(STAMP, &pages);
    for noise in [false, true] {
        for n in (0..=v.len()).step_by(64).chain([v.len()]) {
            let mut b: Vec<u8> = if noise { page(v.len(), 99) } else { vec![0xFF; v.len()] };
            b[..n].copy_from_slice(&v[..n]);
            let mut end = 48;
            for (u, p) in pages.iter().enumerate() {
                end += p.len();
                assert_eq!(get(&b, STAMP, u as u8, 4096).is_ok(), n >= end, "{n} bytes, page {u}");
            }
        }
    }
}

/// Another build's page at the same place, and an entry that points at another page's bytes.
#[test]
fn mixed_builds() {
    let (a, b) = (part(1, &[page(1000, 1), page(2000, 2)]), part(2, &[page(1000, 3), page(2000, 4)]));
    let mut m = b.clone();
    m[32..].copy_from_slice(&a[32..]); // the new table over the old pages
    assert_eq!((get(&m, 2, 0, 4096), get(&m, 2, 1, 4096)), (Err(Why::Damaged), Err(Why::Damaged)));
    let mut m = a.clone();
    m[32..].copy_from_slice(&b[32..]); // the old table over the new pages
    assert_eq!((get(&m, 2, 0, 4096), get(&m, 2, 1, 4096)), (Err(Why::Absent), Err(Why::Absent)));
}

/// The text fonts' pixels, after the pages: taken whole or not at all, one longer than the pages' window too. Any one bit of
/// them or of their entry, a cut anywhere, another build's.
#[test]
fn text_fonts() {
    let mut pages: Vec<_> = (0..PAGES as u32).map(|k| page(40 + k as usize, k)).collect();
    pages.extend([page(300, 50), page(SIZE + 900, 51), page(129, 52)]);
    assert_eq!(pages.len(), (PAGES + FONTS) as usize);
    let good = part(STAMP, &pages);
    let at = |v: &[u8], stamp: u32, n: u8| {
        let read = |a: u32, b: &mut [u8]| {
            for (k, d) in b.iter_mut().enumerate() {
                *d = a.checked_sub(PART).and_then(|o| v.get(o as usize + k)).copied().unwrap_or(0xFF);
            }
            true
        };
        font(read, stamp, n)
    };
    let place = |n: usize| PART as usize + pages.len() * 16 + pages[..PAGES as usize + n].iter().map(Vec::len).sum::<usize>();
    for n in 0..FONTS {
        assert_eq!(at(&good, STAMP, n), Some(place(n as usize) as u32));
        assert_eq!(at(&good, STAMP + 1, n), None, "another build's");
        assert_eq!(at(&vec![0xFF; ROOM as usize], STAMP, n), None, "blank");
        assert_eq!(at(&[], u32::MAX, n), None, "blank, whatever the firmware's CRC-32");
    }
    assert_eq!(font(|_, _| false, STAMP, 0), None, "no flash");
    let (entry, body) = ((PAGES as usize + 2) * 16, place(2) - PART as usize);
    let mut v = good.clone();
    for bit in (entry * 8..(entry + 16) * 8).chain(body * 8..(body + 129) * 8) {
        v[bit / 8] ^= 1 << (bit % 8);
        assert_eq!((at(&v, STAMP, 2), at(&v, STAMP, 0).is_some()), (None, true), "bit {bit}");
        v[bit / 8] ^= 1 << (bit % 8);
    }
    for n in (0..good.len()).step_by(64) {
        let mut v = vec![0xFF; good.len()];
        v[..n].copy_from_slice(&good[..n]);
        assert_eq!(at(&v, STAMP, 2), None, "{n} bytes written");
        assert_eq!(at(&v, STAMP, 0).is_some(), n >= place(1) - PART as usize, "{n} bytes written");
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

/// The link writes the pages' places to their last byte and nothing beside them: not the calibration, the SSB patch, what is
/// before and after each (stock's pictures and its voice prompts), the store.
#[test]
fn what_the_link_writes() {
    *MEM.lock().unwrap() = vec![0xFF; 4 << 20];
    let mut app = App::new();
    app.mount(Box::leak(Box::new(Spi)));
    let mut link = Link::new();
    let erase = |a: u32| [&[data::ERASE][..], &a.to_le_bytes()].concat();
    let prog = |a: u32, d: &[u8]| [&[data::PROGRAM][..], &a.to_le_bytes(), d].concat();
    for a in (0..0x40_0000).step_by(SECTOR as usize) {
        let took = ask(&mut app, &mut link, msg::DATA_WRITE, &erase(a)).0 == 0;
        assert_eq!(took, ours(a, SECTOR) || (0x0F_4000..0x0F_C000).contains(&a), "erase at {a:#x}");
        assert_eq!(ours(a, SECTOR), page_place(a));
        let took = ask(&mut app, &mut link, msg::DATA_WRITE, &prog(a + 192, &[0x5A; 64])).0 == 0;
        assert_eq!(took, ours(a, SECTOR) || (0x0F_4000..0x0F_C000).contains(&a), "program at {a:#x}");
    }
    let ((b, n), (c, m)) = (PLACES[1], PLACES[2]);
    for a in [b - 1, b + n - 1, b - 64, b + n - 32, b + n, c - 1, c - 64, c + m - 1, c + m - 32, c + m, PART - 1, PART + ROOM - 1, PART - 64, PART + ROOM - 32, 0, 0x1FFF, 0x12_6000, u32::MAX - 8, 0x0D_6000, 0x0D_7F00, 0x3F_EFFF, 0x3F_F000] {
        assert_ne!(ask(&mut app, &mut link, msg::DATA_WRITE, &prog(a, &[0; 64])).0, 0, "64 bytes at {a:#x}");
    }
    // Console's own writes put a part there: over this firmware's own, all of it erased; where it is blank past the first sector
    let v = part(STAMP, &[page(1960, 1), page(SIZE, 2), page(333, 3), page(3000, 4)]);
    for known in [true, false] {
        MEM.lock().unwrap()[PART as usize..][..if known { ROOM } else { SECTOR } as usize].fill(0xA5);
        for w in ferrite_console_core::rt880boot::page_writes(&v, PART, ROOM, known).expect("a place for them") {
            assert_eq!(ask(&mut app, &mut link, msg::DATA_WRITE, &w).0, 0);
        }
        let m = MEM.lock().unwrap()[PART as usize..][..ROOM as usize].to_vec();
        assert!(m[..v.len()] == v && m[v.len()..].iter().all(|&b| b == 0xFF));
        assert_eq!(get(&m, STAMP, 1, SIZE), Ok(page(SIZE, 2)));
    }
    // Ferrite's CRC of a range: a blank place is known without reading it over the cable
    let crc = |a: u32, n: u32| [&[data::CRC][..], &a.to_le_bytes(), &n.to_le_bytes()].concat();
    for (a, n) in [(PART, 0x2_0000), (b, n), (PART + SECTOR, SECTOR), (PART, 1), (PART + 5, 129), (0x3F_F000, SECTOR), (0x40_0000 - 1, 1), (0, 0x2_0000)] {
        let want = crc32(0, &MEM.lock().unwrap()[a as usize..][..n as usize]);
        assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &crc(a, n)), (0, want.to_le_bytes().to_vec()), "{a:#x}, {n}");
    }
    for (a, n) in [(PART, 0), (0, 0x2_0001), (0, u32::MAX), (0x40_0000, 1), (0x3F_F000, SECTOR + 1), (u32::MAX, 1), (0x0800_0000, 1024)] {
        assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &crc(a, n)).0, 3, "{a:#x}, {n}");
    }
    let (st, a) = ask(&mut app, &mut link, msg::DATA_READ, &[ASK]);
    assert_eq!((st, a.len(), a[1]), (0, 14, PAGES + FONTS), "the pages, and the text fonts' pixels with them");
    assert_eq!((&a[2..6], &a[6..10]), (&PART.to_le_bytes()[..], &ROOM.to_le_bytes()[..]));
    let more = [0x34_3000u32, 0xF000, 0x0C_6000, 0xC000].map(u32::to_le_bytes).concat();
    assert_eq!(ask(&mut app, &mut link, msg::DATA_READ, &[ASK_MORE]), (0, more), "and the further places");
}

/// A page that can't be had isn't read again for each thing that wants it, but looked for again in the next second.
#[test]
fn a_missing_page_is_asked_for_once_a_second() {
    let m = Missed::new();
    for start in [0u32, 5_000, u32::MAX - 3000] {
        let mut reads = [0; PAGES as usize];
        for now in (0..4096).map(|k| start.wrapping_add(k)) {
            for u in [0, 31, 32, PAGES - 1] {
                if !m.is(now, u) {
                    reads[u as usize] += 1;
                    m.add(u);
                }
            }
            assert!(!m.is(now, 1) && !m.is(now, 33), "another page's");
        }
        assert!([0, 31, 32, PAGES as usize - 1].into_iter().all(|u| (4..=5).contains(&reads[u])), "{reads:?}");
    }
}
