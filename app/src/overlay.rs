//! Screens whose code is on the SPI flash (v0.89): one of them at a time is copied into a window in RAM nothing else uses
//! ([AREA]) and run there. It frees 32 KB of the program flash.
//!
//! **Only App's dispatchers** (draw_screen, key, tick, and job for work that is no screen's; work, for what has no screen; cable_asks, cable_writes; and frame, for
//! what the decoders read) call into such a page, each after [ready]. tools/pages.py links
//! each page's code apart, by [unit] and those dispatchers, writes the part, and stops the build if anything else refers to
//! it. Nothing is loaded before one is opened: starting, home, tuning, transmitting, the menus' lists, the link's reads and an install
//! need none of it (a setting's value is changed on a page).
//!
//! **The part, in three places** ([PLACES]): in the first an entry of 16 bytes a page (the CRC-32 of the firmware it was linked with, its own bytes' CRC-32, where and
//! how long), then the pages, and the text fonts' pixels in the same way ([FONTS]). What doesn't fit there is in the second place, then the third, each behind a head of its own that
//! only an install reads (whose the place is: tools/rt880_slot.py); the entries say where. The firmware's CRC-32 is the slot image's own (its trailer, tools/rt880_slot.py), so a page of
//! any other build, a blank or half written part or a damaged page is never run: the screen says so ([absent]).
//!
//! **Never while transmitting:** then none is loaded and none runs (App::on_air, which asks the radio's own flag too:
//! [TX_ARMED]). PTT's own screen is in the program flash.
//!
//! **A page is gone once another is loaded:** what one leaves behind has to be copied (a `Buf`), never a reference or a
//! function of its own. tools/pages.py knows every pointer the statics can hold and stops at a new one.
use crate::draw::{AnyPanel, Draw};
use crate::store::SECTOR;
use crate::{App, Screen};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use ferrite_ui::fonts::BODY_B;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::widgets as w;

/// Where a page runs: the top 4 KB of the RAM, over the stack's top (radio/memory.x), so an overflowing stack runs away
/// from it. The stock bootloader's own RAM ends at 0x20000A80, and its REBOOT hands nothing over in RAM.
pub const AREA: usize = 0x2000_B000;
pub const SIZE: usize = 0x1000;
/// Where the pages are, and how much is kept for them: the table's place, then those for what doesn't fit there. tools/pages.py
/// fills them in this order. All are blank in both dumps of this radio, and named by no firmware of stock's or nicFW's
/// (docs/HARDWARE.md). Another radio may have data there: an installer asks its owner first (docs/RECOVERY.md).
/// The last is where v0.89 had its own: an install writes it once all that goes elsewhere is there and right, and then v0.89
/// needs its pages written again (they are in its file).
pub const PLACES: [(u32, u32); 3] = [(0x3D_D000, 0x2_2000), (0x34_3000, 0xF000), (0x0C_6000, 0xC000)];
/// The table's.
pub const PART: u32 = PLACES[0].0;
pub const ROOM: u32 = PLACES[0].1;
const ENTRY: usize = 16;
/// How many pages the part has.
pub const PAGES: u8 = 76;
/// After the pages: the pixels of three of the four text fonts, which the image hasn't (ferrite-ui/src/textpix.rs says which
/// and how they are drawn), an entry each as a page has. Checked whole at the start ([mount]) and after an install ([good]),
/// not at each text. Without a good one its texts are in the body font.
pub const FONTS: u8 = 3;

/// The radio's transmitter is on, or may be: set by what turns it on, whoever asked for it, and cleared by what turns it off
/// (radio/src/main.rs). For App::on_air.
pub static TX_ARMED: AtomicBool = AtomicBool::new(false);

const _: () = {
    let mut k = 0;
    while k < PLACES.len() {
        let (at, room) = PLACES[k];
        assert!(may_be(at, room));
        k += 1;
    }
};

/// Whether a place may be there: whole sectors, after the calibration and stock's first data, not in the flash's last sector, and
/// clear of what is between 0x0D2000 and 0x342FFF: what the store keeps, the fonts, and stock's own data.
pub const fn may_be(at: u32, room: u32) -> bool {
    let end = at.saturating_add(room);
    at % SECTOR == 0 && room % SECTOR == 0 && room > 0 && at >= 0x0C_6000 && end <= 0x3F_F000 && (end <= crate::store::PLACES || at >= 0x34_3000)
}

/// Whether `len` bytes at `a` are in one of the pages' places.
pub const fn ours(a: u32, len: u32) -> bool {
    let mut k = 0;
    while k < PLACES.len() {
        let (at, room) = PLACES[k];
        if a >= at && a.saturating_add(len) <= at + room {
            return true;
        }
        k += 1;
    }
    false
}

/// `DATA_READ`'s op for the pages, as fonts.rs's ASK (a firmware without them answers "bad argument"): how many are good,
/// how many there are (the text fonts among them), the table's place and its room (u32 each), the firmware's CRC-32 they must be for.
pub const ASK: u8 = 0x81;
/// And for the further places: each one's address and room (u32 each). Apart from [ASK], whose answer older installers know.
pub const ASK_MORE: u8 = 0x82;

/// The page's number in the part; None: its code is in the program flash. `key`: for its keys (the longest are in halves,
/// the drawing and the keys). tools/pages.py reads this table: one arm a line.
const fn unit(s: Screen, key: bool) -> Option<u8> {
    match s {
        Screen::Counter => Some(0),
        Screen::Scope if !key => Some(1),
        Screen::Scope if key => Some(2),
        Screen::ChEdit if !key => Some(3),
        Screen::ChEdit if key => Some(4),
        Screen::Tones => Some(5),
        Screen::Status | Screen::About | Screen::KeyTest | Screen::Help => Some(6),
        Screen::Text if !key => Some(7),
        Screen::ToneSearch => Some(8),
        Screen::Save => Some(9),
        Screen::Heard | Screen::StationTop => Some(10),
        Screen::Dtmf | Screen::DtmfMems => Some(11),
        Screen::Msgs => Some(12),
        Screen::Scan | Screen::Hits if !key => Some(13),
        Screen::Zone(_) => Some(14),
        Screen::Events | Screen::Event => Some(15),
        Screen::Crossband if !key => Some(16),
        Screen::Crossband if key => Some(17),
        Screen::Sats if !key => Some(18),
        Screen::SatPass if !key => Some(19),
        Screen::SatPoint if !key => Some(20),
        Screen::SatOpts | Screen::SatAlarm if !key => Some(21),
        Screen::Sats | Screen::SatPass | Screen::SatPoint | Screen::SatOpts | Screen::SatAlarm if key => Some(22),
        Screen::Permit => Some(28),
        Screen::Pin(_) => Some(29),
        Screen::Edit(_) => Some(30),
        Screen::Alert => Some(31),
        Screen::Cable if !key => Some(32),
        Screen::Cable if key => Some(33),
        Screen::Text if key => Some(34),
        Screen::PosEntry => Some(35),
        Screen::AprsIn => Some(36),
        Screen::Station => Some(37),
        Screen::AprsHeard => Some(38),
        Screen::Traffic => Some(39),
        Screen::AprsOut => Some(40),
        Screen::AprsKeep => Some(41),
        Screen::AprsTake => Some(42),
        Screen::Contacts | Screen::Sent | Screen::AprsDo => Some(43),
        Screen::Msg => Some(44),
        Screen::AprsTraffic => Some(45),
        Screen::Ranges | Screen::Range(_) | Screen::Skips if !key => Some(46),
        Screen::Scan | Screen::Hits if key => Some(47),
        Screen::Ranges | Screen::Range(_) | Screen::Skips if key => Some(48),
        Screen::Lists => Some(49),
        Screen::Channels(_) | Screen::Near if !key => Some(50),
        Screen::Fox => Some(51),
        Screen::Zones | Screen::Channels(_) if key => Some(52),
        Screen::Entry => Some(53),
        Screen::Hf if !key => Some(54),
        Screen::Hf | Screen::HfRecent if key => Some(55),
        Screen::HfRecent if !key => Some(56),
        Screen::Confirm => Some(57),
        Screen::Acars if !key => Some(58),
        Screen::Acars | Screen::AcarsMsg if key => Some(59),
        Screen::AcarsMsg if !key => Some(60),
        Screen::GpsPos if !key => Some(61),
        Screen::GpsSky | Screen::WpOpts if !key => Some(62),
        Screen::Waypoints | Screen::GpsRx if !key => Some(63),
        Screen::GpsPos | Screen::GpsSky | Screen::Waypoints | Screen::GoTo | Screen::WpOpts | Screen::GpsRx if key => Some(64),
        Screen::GoTo if !key => Some(67),
        Screen::Smart => Some(68),
        Screen::AprsBeacon => Some(69),
        Screen::QuickMsgs => Some(70),
        Screen::AprsAsk => Some(71),
        Screen::AprsDigi => Some(72),
        Screen::Zones if !key => Some(74),
        _ => None,
    }
}

/// What runs from a page without a screen of its own, through App::work: the satellites' orbits and their flash.
#[derive(Clone, Copy)]
pub(crate) enum Work<'a> {
    SatSet,
    SatRun,
    SatTune,
    /// What is due in the flash; whether a list half sent is taken as it is.
    SatKeep(bool),
    /// The link's write: the record's kind, its index, its bytes.
    SatPut(u8, u16, &'a [u8]),
    /// The lower half of a pass's page (App::draw_more).
    SatFoot,
    /// What the GPS receiver sent.
    GpsRead(&'a [u8]),
    /// Whether the receiver is to be on, and at what rate.
    GpsStep,
    /// A waypoint marked or deleted by a key; one written by the link: its index, its record.
    WpKeep,
    WpPut(u16, &'a [u8]),
    /// Low Power Mode's home (App::draw_more).
    LowHome,
    /// What is in the zone picked in the zones' list (App::draw_more).
    ZoneFoot,
}

/// Its page's number, after the screens' own. tools/pages.py reads this table too.
const fn work_unit(w: &Work<'_>) -> u8 {
    match w {
        Work::SatSet => 23,
        Work::SatRun => 24,
        Work::SatTune => 25,
        Work::SatKeep(_) | Work::SatPut(..) => 26,
        Work::SatFoot => 27,
        Work::GpsRead(_) => 65,
        Work::GpsStep | Work::WpKeep | Work::WpPut(..) => 66,
        Work::LowHome => 73,
        Work::ZoneFoot => 75,
    }
}

/// Why a page can't be had.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// No flash, no part, or one of another build.
    Absent,
    /// Its bytes aren't what was installed.
    Damaged,
}

/// Page `u` into `to`, off the flash through `read`, for the firmware whose CRC-32 is `stamp`: how long it is. Nothing in `to`
/// may be run unless this says so.
pub fn fetch(read: impl Fn(u32, &mut [u8]) -> bool, stamp: u32, u: u8, to: &mut [u8]) -> Result<usize, Why> {
    let [crc, at, len] = entry(&read, stamp, u).ok_or(Why::Absent)?;
    let b = to.get_mut(..len as usize).ok_or(Why::Absent)?;
    read(at, b);
    if ferrite_core::part::crc32(0, b) != crc {
        return Err(Why::Damaged);
    }
    Ok(len as usize)
}

/// What the part says of page `u`: its CRC-32, where it is and how long, when it is this firmware's and inside the area.
fn entry(read: impl Fn(u32, &mut [u8]) -> bool, stamp: u32, u: u8) -> Option<[u32; 3]> {
    let mut e = [0u32; ENTRY / 4];
    // SAFETY: plain words
    let raw = unsafe { core::slice::from_raw_parts_mut(e.as_mut_ptr().cast::<u8>(), ENTRY) };
    let [st, crc, at, len] = if read(PART + (u as usize * ENTRY) as u32, raw) { e } else { return None };
    // (none of no bytes, whose sum is 0: what the window still holds would run)
    (st == stamp && len > 0 && ours(at, len)).then_some([crc, at, len])
}

/// Where text font `n`'s pixels are, if every byte of them is there: read in pieces, not into the pages' window.
pub fn font(read: impl Fn(u32, &mut [u8]) -> bool, stamp: u32, n: u8) -> Option<u32> {
    let [crc, at, len] = entry(&read, stamp, PAGES + n)?;
    (crc32(&read, at, len) == crc).then_some(at)
}

/// The CRC-32 of `len` bytes at `at`, read in pieces: 1 ms a KB.
pub(crate) fn crc32(read: impl Fn(u32, &mut [u8]) -> bool, at: u32, len: u32) -> u32 {
    let (mut b, mut c, mut k) = ([0u8; 128], 0, 0);
    while k < len {
        let b = &mut b[..(len - k).min(128) as usize];
        read(at + k, b);
        c = ferrite_core::part::crc32(c, b);
        k += b.len() as u32;
    }
    c
}

/// Where each text font's pixels are on the flash; 0: not there, or not good.
static FONT_AT: [AtomicU32; FONTS as usize] = [const { AtomicU32::new(0) }; FONTS as usize];

/// Where byte `off` of text font `n` is, for the radio's reader.
pub fn font_at(n: u32, off: u32) -> Option<u32> {
    match FONT_AT.get(n as usize)?.load(Relaxed) {
        0 => None,
        at => Some(at + off),
    }
}

/// The text fonts checked, at the start once the flash can be read: how many are good.
#[cfg(target_os = "none")]
pub fn mount(app: &App) -> usize {
    let one = |n| (0..2).find_map(|_| font(|a, b| app.store.read_raw(a, b), on::stamp(), n)).unwrap_or(0);
    (0..FONTS).filter(|&n| {
        let at = one(n);
        FONT_AT[n as usize].store(at, Relaxed);
        at != 0
    }).count()
}

/// The pages that couldn't be had, for a second at most: what wants one asks on every pass, and to find 4 KB wrong takes 16 ms. (With
/// four of them wanted, while a new version's pages are being written, each 64 bytes took the radio 65 ms, not 10.)
pub struct Missed([AtomicU32; PAGES.div_ceil(32) as usize + 1]);

impl Missed {
    pub const fn new() -> Missed {
        Missed([const { AtomicU32::new(0) }; PAGES.div_ceil(32) as usize + 1])
    }

    /// Whether page `u` was found missing in this second (`now`: ms).
    pub fn is(&self, now: u32, u: u8) -> bool {
        let [at, bits @ ..] = &self.0;
        if at.load(Relaxed) != now / 1024 {
            at.store(now / 1024, Relaxed);
            bits.iter().for_each(|b| b.store(0, Relaxed));
        }
        bits[u as usize / 32].load(Relaxed) >> (u % 32) & 1 != 0
    }

    pub fn add(&self, u: u8) {
        let b = &self.0[u as usize / 32 + 1];
        b.store(b.load(Relaxed) | 1 << (u % 32), Relaxed);
    }
}

#[cfg(target_os = "none")]
mod on {
    use super::*;
    use core::sync::atomic::{compiler_fence, AtomicU8, Ordering::*};
    /// The page in the window, plus 1; 0: none.
    static LOADED: AtomicU8 = AtomicU8::new(0);
    static MISSED: Missed = Missed::new();

    /// Page `u` is in the window, or put there now.
    pub(super) fn get(app: &App, u: u8) -> bool {
        if is(u) {
            return true;
        }
        let ok = !MISSED.is(app.now, u) && load(app, u);
        if !ok {
            MISSED.add(u);
        }
        ok
    }

    /// The slot image's CRC-32 in its trailer.
    pub(super) fn stamp() -> u32 {
        // SAFETY: the slot's last bytes are always there to read
        unsafe { (0x0803_FFF0 as *const u32).read_volatile() }
    }

    pub(super) fn forget() {
        LOADED.store(0, Relaxed);
        guard::open();
    }

    #[inline(always)]
    pub(super) fn is(u: u8) -> bool {
        LOADED.load(Relaxed) == u + 1
    }

    #[inline(never)]
    pub(super) fn load(app: &App, u: u8) -> bool {
        forget();
        // SAFETY: RAM of nobody else's, and no page is running: only App's dispatchers come here, never a page
        let b = unsafe { core::slice::from_raw_parts_mut(AREA as *mut u8, SIZE) };
        // once more, should the bus have slipped
        let ok = (0..2).any(|_| fetch(|a, b| app.store.read_raw(a, b), stamp(), u, b).is_ok());
        if ok {
            compiler_fence(SeqCst);
            guard::close(); // (its barriers: what was written is seen by the next instruction fetched)
            LOADED.store(u + 1, Relaxed);
        }
        ok
    }

    /// The memory protection unit: no code runs from RAM but a page that has been checked, and nothing writes over it.
    mod guard {
        use super::super::{AREA, SIZE};
        const _: () = assert!(SIZE.is_power_of_two() && AREA % SIZE == 0);
        /// Region `n`: `size` bytes at `base`, access `ap`, not executable `xn`; ordinary RAM. Then the protection on, the rest
        /// of the memory as without it, and none of it in a fault's own handler.
        fn region(n: u32, base: usize, size: usize, ap: u32, xn: bool, on: bool) {
            let wr = |a: usize, v: u32| {
                // SAFETY: the MPU's registers
                unsafe { (a as *mut u32).write_volatile(v) }
            };
            // SAFETY: barriers, before and after
            unsafe { core::arch::asm!("dsb", "isb") };
            wr(0xE000_ED98, n);
            wr(0xE000_ED9C, base as u32);
            wr(0xE000_EDA0, (xn as u32) << 28 | ap << 24 | 0b110 << 16 | (size.trailing_zeros() - 1) << 1 | on as u32);
            wr(0xE000_ED94, 0b101);
            unsafe { core::arch::asm!("dsb", "isb") };
        }
        /// All of the RAM read and written, none of it run.
        pub fn open() {
            region(0, 0x2000_0000, 0x1_0000, 0b011, true, true);
            region(1, AREA, SIZE, 0b110, false, false);
        }
        /// The window run and read, not written.
        pub fn close() {
            region(1, AREA, SIZE, 0b110, false, true);
        }
    }
}

/// Before the stock bootloader is started: the memory protection as at reset.
#[cfg(target_os = "none")]
pub fn off() {
    // SAFETY: the MPU's control register
    unsafe {
        (0xE000_ED94 as *mut u32).write_volatile(0);
        core::arch::asm!("dsb", "isb");
    }
}

/// The part is about to be written: what is in the window no longer counts.
pub(crate) fn changing() {
    #[cfg(target_os = "none")]
    on::forget();
    FONT_AT.iter().for_each(|a| a.store(0, Relaxed));
}

/// The screen's code is where it runs: in the program flash, or loaded now. False: it can't be had, or not on the air, and must
/// not be called.
#[inline(never)]
pub(crate) fn ready(app: &App, s: Screen, key: bool) -> bool {
    match unit(s, key) {
        None => true,
        Some(u) => get(app, u),
    }
}

/// The same for App::work's.
#[inline(never)]
pub(crate) fn ready_for(app: &App, w: &Work<'_>) -> bool {
    get(app, work_unit(w))
}

/// On the PC, for its tests: no page can be had, as between an update and its pages.
#[cfg(not(target_os = "none"))]
pub static GONE: AtomicBool = AtomicBool::new(false);

fn get(app: &App, u: u8) -> bool {
    if app.on_air() {
        return false;
    }
    #[cfg(target_os = "none")]
    return on::get(app, u);
    #[cfg(not(target_os = "none"))]
    {
        let _ = u;
        !GONE.load(Relaxed)
    }
}

/// The screen isn't drawn now but once the transmitter is off: a page comes back to the front in the pass that lets go of
/// PTT, the over's end still to be sent.
pub(crate) fn waits(app: &App) -> bool {
    app.on_air() && (unit(app.cur().s, false).is_some() || app.low_power() && app.cur().s == Screen::Home)
}

/// What the radio has of its pages, for [ASK]: how many are good, and the build they must be for.
pub(crate) fn good(app: &App) -> (u8, u32) {
    #[cfg(target_os = "none")]
    return (((0..PAGES).filter(|&u| on::load(app, u)).count() + mount(app)) as u8, on::stamp());
    #[cfg(not(target_os = "none"))]
    {
        let _ = app;
        (0, 0)
    }
}

/// In a page's place.
pub(crate) fn absent(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Full && !waits(app) {
        w::field(lcd, 8, W - 16, 130, 147, 143, b"Page missing: install again", &w::st(&BODY_B, SUB, BG, Align::Center));
    }
}
