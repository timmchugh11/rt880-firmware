#![no_std]
//! # rt880-app
//!
//! An RT-880 interface in Ferrite's design, unofficial (not a Ferrite product, nor supported by it): its screens, navigation and look, drawn with Ferrite's own UI
//! library (`ferrite-ui`, unchanged, pinned to a release), on the RT-880's keys. One state machine, the same in
//! the desktop simulator (`rt880-sim`) and the radio's firmware (`rt880-radio`).
//!
//! In: key events ([`App::key`]), the time and the radio's readings ([`App::tick`]). Out: drawing through any
//! [`Panel`] ([`App::render`], only what changed) and commands for the radio side ([`App::pop_cmd`]).
//! No heap, fixed-size state.

/// The build's number, written once: the version HELLO and INFO name, About, and the radio's start-up line (which
/// Console and tools/rt880_slot.py find in an image). A macro, because `concat!` takes only literals.
#[macro_export]
macro_rules! build {
    () => {
        "0.96"
    };
}

/// This build transmits; without it the image is receive only.
pub const TRANSMITS: bool = cfg!(feature = "transmit");
/// The stock bootloader this firmware was tried beside: its 10 KB's CRC-32. Another one means a radio nobody has tried
/// it on (another board, or the RT-880G): it says so, and doesn't transmit there ([`model::Live::known`]).
pub const BOOTLOADER_CRC: u32 = 0x7F50_4417;

/// `$t::new()` made in place: all zeros, then the fields that don't start as zeros. `new()` says what they start as (each
/// `none`: a `None`, or an array of them, without its bytes in flash); one left out here is found by linktest's
/// `made_in_place`. As a static with its value, the App would be 4.6 KB of flash, nearly all of it zeros and one filled
/// array.
macro_rules! new_at {
    ($at:ident: $t:ident { $($($f:ident).+),+; none $($($n:ident).+),+ $(,)? }) => {{
        let p: *mut $t = $at.as_mut_ptr();
        // SAFETY: `p` is this function's alone and as big as a `$t`; each value is written to its own field
        unsafe {
            p.write_bytes(0, 1);
            $(core::ptr::addr_of_mut!((*p).$($f).+).write(const { $t::new().$($f).+ });)+
            $($crate::Nones::none(core::ptr::addr_of_mut!((*p).$($n).+));)+
            &mut *p
        }
    }};
}

/// An option, or an array of them, set to none where it is.
pub(crate) trait Nones {
    /// # Safety
    /// `p` is valid for writes.
    unsafe fn none(p: *mut Self);
}

impl<T> Nones for Option<T> {
    unsafe fn none(p: *mut Self) {
        // SAFETY: the caller's
        unsafe { p.write(None) }
    }
}

impl<T, const N: usize> Nones for [Option<T>; N] {
    unsafe fn none(p: *mut Self) {
        for i in 0..N {
            // SAFETY: the caller's, one of its elements
            unsafe { p.cast::<Option<T>>().add(i).write(None) }
        }
    }
}

/// The tx-bench build: nothing it transmits gets the PA (the radio's `dry_ok`), and the cable may key it (bench.rs).
pub const DRY: bool = cfg!(feature = "tx-bench");
#[cfg(feature = "tx-bench")]
pub mod bench;
mod acars;
mod acfg;
mod book;
mod chat;
mod inbox;
pub mod alert;
pub mod aprs;
mod ask;
mod digi;
pub mod decoders;
pub mod packet;
pub mod report;
mod satcalc;
mod sats;
pub mod satstore;
mod satui;
mod compass;
pub mod geo;
pub mod gps;
mod gpsread;
mod gpsui;
pub mod wps;

pub mod digits;
pub mod events;
pub mod fm;
pub mod fonts;
pub mod hf;
pub mod keys;
pub mod link;
pub mod model;
pub mod gate;
pub mod helptext;
mod keep;
mod kiss;
mod labels;
mod lists;
pub mod listen;
mod local;
mod ranges;
pub mod naps;
mod over;
mod pager;
mod phrases;
mod posentry;
mod permit;
mod pin;
mod power;
pub mod sounds;
pub mod ssb;
pub mod store;
mod opts;
pub mod traffic;

mod chans;
pub mod cw;
mod draw;
mod dtmf;
mod edit;
mod entry;
mod hear;
mod heard;
mod home;
mod info;
mod layouts;
mod lights;
mod log;
mod lowhome;
mod menu;
mod msgs;
/// Slot C, which APRS mode takes.
pub const APRS_SLOT: usize = msgs::C;
pub(crate) mod readback;
pub mod overlay;
pub mod place;
mod scan;
mod smart;
mod station;
mod tones;
pub mod counter;
mod scope;
mod tsearch;
pub use tsearch::Detect;
mod fox;
mod hfmode;
mod forms;
mod hello;
mod text;
mod chedit;
mod zones;
mod zonelist;
mod save;
mod tx;
pub mod bkchip;
mod xb;
#[cfg(not(target_os = "none"))]
pub mod xbfake;
pub mod xbkey;
pub mod xbrun;
pub mod zwatch;

use draw::Draw;
use ferrite_ui::fonts::{BODY, BODY_ADV, SBAR_H};
use ferrite_ui::gfx::{Gfx, BG};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, StatusBar};
/// linktest's check against Ferrite's own lists: a menu's rows (a group's number, 74 for MENU 0 7 4; 0 is Quick), each
/// its name and whether it is greyed for good.
pub fn menu_rows(g: u8) -> impl Iterator<Item = (&'static str, bool)> {
    menu::entries(if g == 0 { Screen::Quick } else { Screen::Group(g) }).iter().map(|e| (e.name(), matches!(e.act, menu::Act::Grey)))
}

/// linktest's check of the packed words ([`labels`]) against what they are made from: a setting's name, and its value `v`.
pub fn item_text(it: Item, v: u8) -> (&'static str, Buf<20>) {
    (labels::name(it), draw::value_text(it, v))
}

/// Ferrite's checks at PTT on the RT-880 (tests): why it won't transmit, None when it would.
pub fn tx_refusal(app: &App) -> Option<(&'static str, ferrite_ui::text::Buf<28>)> {
    tx::refusal(app)
}
pub use keys::{Ev, Key};
pub use model::{Cmd, Item, Live, Slot, SLOTS};

/// The slots' stored state: a version, the active slot, 18 bytes a slot, then the antenna (v0.29) and which slots are
/// reversed (v0.66, a bit each), and each one's step. A record from before them, that much shorter, still loads: on A1,
/// none reversed; an older version passes over what it doesn't know.
const SLOTS_REC: usize = SLOTS_ANT + 2 + SLOTS;
const SLOTS_ANT: usize = 2 + 18 * SLOTS;
const SLOTS_VERSION: u8 = 1;
/// How long the slots must stay the same before they are saved.
pub const SLOTS_SAVE_MS: u32 = 5000;
use decoders::Kind;
use labels::{word, Hints};
use ranges::Job;
use model::*;
use overlay::Work;

/// A screen. Lists keep their selection and scroll in the navigation stack.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Home,
    /// MENU on home: the active slot's quick settings (Ferrite's Quick menu).
    Quick,
    /// MENU 0: the setting groups (Ferrite's More).
    More,
    /// One of More's groups, by its number.
    Group(u8),
    /// A setting's value editor.
    Edit(Item),
    /// Direct frequency entry (digits on home).
    Entry,
    Zones,
    Channels(u8),
    /// Hold MENU in the zones list: a zone's settings (Ferrite's zone editor, A12).
    Zone(u8),
    /// Whether a zone or a channel is to be deleted (MENU-23).
    Confirm,
    Dtmf,
    /// MENU 0 8 5 2: the DTMF memories.
    DtmfMems,
    /// MENU 0 4 1: the event log (Ferrite's C1), and one of its events (C2).
    Events,
    Event,
    /// MENU 0 5 2: the APRS messages (Ferrite's C5), and one of them (C6).
    Msgs,
    Msg,
    /// MENU 0 5 1: the stations heard (Ferrite's C3), and one of them (C4).
    Heard,
    Station,
    /// MENU 0 3 8: the ACARS messages, and one of them.
    Acars,
    AcarsMsg,
    /// Every packet heard lately (Ferrite's Traffic, C3b).
    Traffic,
    /// The contacts kept (Ferrite's C5a), and our beacons since the start (C3a).
    Contacts,
    Sent,
    Scan,
    /// MENU on it: its last hits (SCAN-23).
    Hits,
    /// MENU 0 1 4: the range presets, and one of them; MENU 0 1 5: this scan's skips.
    Ranges,
    Range(u8),
    Skips,
    /// No screens: the names of two pages of code, the lists' writing ([`App::serve`]) and the channels' distances
    /// ([`App::near`]).
    Lists,
    Near,
    Status,
    About,
    KeyTest,
    /// # on home (HOME-10): the keys, the RT-880's own layout of Ferrite's.
    Help,
    /// MENU 4: the RX and TX tones apart (Ferrite's tone picker).
    Tones,
    /// MENU 0 3 2, SIDE2 held alone: the frequency counter.
    Counter,
    /// TX-3: PTT on an emergency frequency: a second PTT within 5 s transmits.
    Emergency,
    /// Hold 1 on home, MENU 0 3 1 6: the band scope (SCOPE-1).
    Scope,
    /// MENU 0 3 5: tone search (TSRCH-1).
    ToneSearch,
    Fox,
    /// HF mode (MENU 0 3 3), and its recent frequencies.
    Hf,
    HfRecent,
    /// MENU 8 on a channel: the channel editor (EDIT-2).
    ChEdit,
    /// Text entry (KEY-12).
    Text,
    /// MENU 8 on a VFO: save as a channel (VFO-9).
    Save,
    Tx,
    /// MENU 0 6 9: the fixed position (Ferrite's A8).
    PosEntry,
    /// No screens: work whose code is on pages like theirs ([App::job]). An APRS packet heard: what it is to us, and who sent it.
    AprsIn,
    AprsHeard,
    AprsTraffic,
    /// What goes out next in APRS mode; and what of it is kept in the SPI flash ([keep]).
    AprsOut,
    AprsBeacon,
    AprsTake,
    AprsKeep,
    /// What a page's own options do ([opts::act]).
    AprsDo,
    /// The questions other stations ask, and the answers ([ask]).
    AprsAsk,
    /// A packet heard, for the digipeater ([digi]).
    AprsDigi,
    /// The quick messages' list (TEXT-7); and they on an empty message (TEXT-6, [App::picks]), whose screen is `Text`.
    QuickMsgs,
    /// The top of [Screen::Station]'s page, whose code is with the list's.
    StationTop,
    /// MENU 0 3 4: the crossband repeater's start page (XB-2), and the page while it runs.
    Crossband,
    Repeat,
    /// MENU 0 3 6: the satellites' passes (Ferrite's B22), one of them (B23), where to point (B24), a satellite's options,
    /// the alarm's box.
    Sats,
    SatPass,
    SatPoint,
    SatOpts,
    SatAlarm,
    /// MENU 0 6 2, with a GPS receiver: the position (Ferrite's C16) and the satellites (C17); 0 6 7: the waypoints (C14),
    /// going to one (C15), and the options of all four. The receiver's own page (hold MENU in MENU 0 6) is this radio's.
    GpsPos,
    GpsSky,
    Waypoints,
    GoTo,
    WpOpts,
    GpsRx,
    /// MENU 0 5 6 6, with a GPS receiver: SmartBeaconing's values (Ferrite's A16c).
    Smart,
    /// Talk permit's steps (MENU 0 7 5 7).
    Permit,
    /// The PIN (MENU 0 9 3, and at power on), and what it is asked for ([`pin`]).
    Pin(u8),
    /// An alert ([`alert`]).
    Alert,
    /// No screen: the page with what the cable asks for (`link::asks`, `link::writes`).
    Cable,
}

#[derive(Clone, Copy)]
pub(crate) struct Nav {
    pub s: Screen,
    /// (u16: All can hold 1000 channels)
    pub sel: u16,
    pub top: u16,
}

impl Nav {
    /// The list moved for its cursor to be seen.
    fn keep_visible(&mut self) {
        let rows = if self.s == Screen::Zones { zonelist::ROWS } else { draw::ROWS };
        self.top = draw::keep_visible(self.sel as usize, self.top as usize, rows) as u16;
    }
}

/// `v` is one of item `it`'s values.
fn in_range(it: Item, v: u8) -> bool {
    match labels::opts(it) {
        labels::Pick::List(n) => v < n,
        labels::Pick::Range(lo, hi) => (lo..=hi).contains(&v),
    }
}

/// The place of the value nearest `v` in a list (the first of two as near).
fn nearest(l: &[u8], v: u8) -> u8 {
    l.iter().enumerate().min_by_key(|(_, m)| m.abs_diff(v)).map_or(0, |(i, _)| i as u8)
}

/// The settings this prototype kept only for itself before v0.50, and Mic gain and the scope's ([`App::set_from_vals`]).
const OWN: [Item; 11] = [Item::Bright, Item::Beep, Item::Tot, Item::BusyLock, Item::MicGain, Item::ScopeBars, Item::ScopeStep, Item::ScopeDwell, Item::ScopeTrig, Item::ScopeWf, Item::ScopeLine];

/// Ferrite's settings record as firmware before v0.48 could leave it: a save of the slots blanked (0xFF) every 64 bytes
/// of it that began with a 0. These are never 255 in a good one.
fn settings_damaged(s: &ferrite_app::settings::Settings) -> bool {
    [s.lpm, s.scan_prio, s.spk_gain, s.keypad_light, s.leds, s.backlight, s.tone_level, s.msg_vol, s.menu_timeout, s.tail_phase, s.dtmf_ms]
        .contains(&0xFF)
}

/// A damaged record made good: Ferrite's defaults (Extend TX off: a blanked byte reads as on), with what could not
/// have been hit, or still reads as a value, kept.
fn settings_repaired(s: &ferrite_app::settings::Settings) -> ferrite_app::settings::Settings {
    let mut n = model::FRESH;
    let text = |b: &[u8]| b.iter().all(|&c| c == 0 || (0x20..0x7F).contains(&c));
    if text(s.callsign.as_bytes()) {
        n.callsign = s.callsign;
    }
    if s.owner.iter().all(|o| text(o.as_bytes())) {
        n.owner = s.owner;
    }
    for (it, v, to) in [
        (Item::Region, s.region, &mut n.region),
        (Item::Theme, s.theme, &mut n.theme),
        (Item::EndTone, s.end_tone, &mut n.end_tone),
        (Item::TailMode, s.tail_mode, &mut n.tail_mode),
        (Item::TailPhase, s.tail_phase, &mut n.tail_phase),
    ] {
        if in_range(it, v) {
            *to = v;
        }
    }
    if DTMF_MS.contains(&s.dtmf_ms) {
        n.dtmf_ms = s.dtmf_ms;
    }
    if DTMF_DELAY.contains(&s.dtmf_delay) {
        n.dtmf_delay = s.dtmf_delay;
    }
    n
}

#[derive(Clone, Copy)]
pub(crate) struct Note {
    pub head: Buf<20>,
    pub body: Buf<28>,
    pub until: u32,
}

/// Whether `until` has come. (The ms clock wraps after 49.7 days of running, so never `now >= until`.)
pub(crate) fn past(now: u32, until: u32) -> bool {
    now.wrapping_sub(until) as i32 >= 0
}

const DEPTH: usize = 8;
pub(crate) const TOAST_MS: u32 = 2500;
pub(crate) const POPUP_MS: u32 = 1500;
/// Ferrite's (KEY-13).
const LOCK_ASK: &str = "* all · 0 all but PTT";

pub struct App {
    pub(crate) nav: [Nav; DEPTH],
    pub(crate) depth: usize,
    pub(crate) slots: [Slot; SLOTS],
    pub(crate) active: u8,
    pub(crate) vals: [u8; ITEMS],
    pub(crate) entry: Buf<12>,
    pub(crate) dtmf: Buf<16>,
    /// The memory the dialer is on, or none (dtmf::PLAIN).
    pub(crate) dtmf_mem: u8,
    /// What Confirm asks about.
    pub(crate) ask: zones::Ask,
    /// When # went down on the armed reset, and when the PIN's wait began to count (0: neither).
    pub(crate) reset_at: u32,
    pub(crate) pin_at: u32,
    pub(crate) edit_val: u8,
    pub(crate) edit_orig: u8,
    /// The cable's rate now (the link's to say).
    pub(crate) cable: u32,
    /// The active slot as the editor opened.
    pub(crate) edit_slot: Slot,
    pub(crate) toast: Option<Note>,
    pub(crate) popup: Option<Note>,
    pub(crate) now: u32,
    pub(crate) live: Live,
    pub(crate) drawn_live: Live,
    pub(crate) sb: Option<StatusBar>,
    pub(crate) full: bool,
    pub(crate) part: bool,
    pub(crate) live_dirty: bool,
    pub(crate) hints_dirty: bool,
    pub(crate) toast_drawn: bool,
    /// The key lock: 0 off, else Ferrite's modes (KEY-14): 1 the keypad, 2 all but PTT, 3 PTT too. Not stored.
    pub(crate) lock: u8,
    pub(crate) scan: scan::Scan,
    /// The scan's last hits (SCAN-23), or the fox hunt's last minute: a fox hunt stops a scan.
    pub(crate) trail: [u32; 56],
    /// CHAN-34: the channels near the radio.
    pub(crate) local: local::Local,
    /// BCR-25: the broadcast's seek.
    pub(crate) seek: fm::Seeking,
    /// BCR-5: its sleep timer.
    pub(crate) sleep: fm::Sleep,
    pub(crate) tx_since: Option<u32>,
    pub(crate) tx_shown: u32,
    pub(crate) keylog: [Option<Ev>; 5],
    pub(crate) cmds: [Option<Cmd>; 8],
    /// The key being taken came over the cable (`link`): nothing it does may transmit.
    pub(crate) from_cable: bool,
    /// Ferrite's settings record, as Console reads and writes it; the prototype's own settings map into it.
    pub(crate) set: ferrite_app::settings::Settings,
    /// The channels, zones and settings on the SPI flash (Ferrite's records; see [`store`]).
    pub(crate) store: store::Store,
    /// A radio-wide setting changed here: stored once its editor closes.
    pub(crate) dirty: bool,
    /// The slots' state as last stored, and as last seen (with when it last changed): saved once it has stayed the
    /// same SLOTS_SAVE_MS (scrolling through frequencies writes nothing until it settles).
    slots_saved: [u8; SLOTS_REC],
    slots_seen: [u8; SLOTS_REC],
    slots_seen_at: u32,
    /// The antenna connector (v0.29, ALARM): false A1 (VHF/UHF), true A2 (HF and 800 MHz).
    ant2: bool,
    /// SQL-9 (v0.31): the slots with monitor latched (a SIDE1 tap), and the slot (plus 1; 0 none) SIDE1 held alone
    /// opened, closed at its release.
    pub(crate) monitor: u8,
    pub(crate) mon_held: u8,
    /// HOME-15: muted and off slots (\* on home; RAM only), and when a \* muted one (\* \* turns it off).
    pub(crate) mute: u8,
    pub(crate) off: u8,
    pub(crate) star_at: Option<u32>,
    /// KEY-14.4: SIDE1 and SIDE2 held, and whether each was used with another key (its release then does nothing).
    pub(crate) side_down: [bool; 2],
    pub(crate) side_used: [bool; 2],
    /// WATCH-6: the watch paused (# with a watched slot receiving) until.
    pub(crate) paused_until: Option<u32>,
    /// The hint bar's middle pair as last drawn (it follows the watch).
    hint_mid: u8,
    /// The RM-08's rule (KEY, ferrite-app keys.rs): EXIT on home is the slot key only once home has shown a second;
    /// when the screen was last seen not home (None: not since the start).
    pub(crate) not_home_at: Option<u32>,
    /// V/M (hold \*): the channel each slot was last on, for V/M from its VFO.
    pub(crate) last_chan: [Option<u16>; SLOTS],
    /// WATCH-7: what the watch was when it was last on (hold 4 puts it back). RAM only, as Ferrite's.
    pub(crate) watch_on: u8,
    /// The tone picker's state (v0.33, Ferrite's).
    pub(crate) tones: tones::Tones,
    /// The frequency counter's (v0.34).
    pub(crate) counter: counter::Counter,
    /// v0.39, TX-3: the emergency prompt's end (its second PTT before it keys); the dialler's last result seen.
    pub(crate) emergency_until: u32,
    pub(crate) dtmf_seen: u8,
    /// v0.41, the band scope: its state, centre, a centre being typed, and what each of its regions shows as drawn.
    pub(crate) scope: scope::Scope,
    pub(crate) scope_centre: Freq10,
    /// What the frequency being typed is for.
    pub(crate) entry_for: entry::For,
    /// The screen each key last went down on.
    down_on: [Option<Screen>; keys::KEYS],
    /// The watch's pause is the one after a transmission (WATCH-16), not #'s.
    pub(crate) tx_pause: bool,
    pub(crate) scope_hash: [core::cell::Cell<u32>; 16],
    /// v0.42: tone search's state.
    pub(crate) tsearch: tsearch::ToneSearch,
    pub(crate) fox: fox::Fox,
    pub(crate) hf: hfmode::Hf,
    /// The channels used most recently (CHAN-25), Ferrite's list.
    pub(crate) recent: ferrite_app::chan::RecentList,
    /// CHAN-11.1: the channel each zone was left on by home's keys, until the radio restarts. (0 to start with: the first
    /// channel, and so its own zone's first.)
    pub(crate) zone_last: [u16; store::ZONE_CAP],
    pub(crate) bands: core::cell::Cell<chans::Bands>,
    /// v0.60: the zone watch's lists, and the slots it has moved.
    pub(crate) zw: zwatch::ZoneWatch,
    /// v0.43: the channel editor, text entry (the text, its state, the legend's mode as drawn), the save form, and
    /// a channel frequency being typed.
    pub(crate) ched: chedit::ChEdit,
    pub(crate) text: Buf<{ aprs::TEXT }>,
    pub(crate) text_st: text::Text,
    pub(crate) text_drawn_mode: core::cell::Cell<u8>,
    pub(crate) save: save::Save,
    /// KEY-22: SIDE2's long press fired (held alone and let go: the counter).
    pub(crate) side_long: bool,
    /// Each slot's last minute (Watch + activity).
    pub(crate) act: layouts::Act,
    /// v0.50: the screen's light, the auto lock and the menus' time-out.
    pub(crate) lights: lights::Lights,
    /// The time Console set (LINK-65): UTC seconds, at `now` ms. None until it does: the radio keeps none.
    clock_set: Option<(u32, u32)>,
    /// Events waiting to be written to the log.
    pub(crate) events: events::Waiting,
    /// CHAN-14: each slot's own squelch, for a VFO and the channels that follow it; one with its own only borrows
    /// the slot (`Slot::sq` is the level in use).
    pub(crate) own_sq: [u8; SLOTS],
    /// The SI4732's SSB patch: whether it is there.
    pub(crate) ssb: ssb::Patch,
    pub(crate) over: over::Over,
    /// Until when the startup screen shows; 0 not.
    pub(crate) hello: u32,
    /// The firmware on this radio isn't whole (the radio side's check at the start): the startup screen says what to do about it,
    /// also at each PTT, and nothing is transmitted.
    pub cut: bool,
    /// The radio side: a receiver chip (they transmit too) isn't as a reset leaves it, whatever was tried (bkchip.rs). Nothing
    /// is transmitted.
    pub(crate) rf_bad: bool,
    /// APRS: what is owed and tried on the air, its settings, what is kept of it, and the messages.
    pub(crate) aprs: aprs::Aprs,
    pub(crate) acfg: ferrite_app::aprs::AprsCfg,
    pub(crate) keep: keep::Keep,
    pub(crate) msgs: msgs::Msgs,
    /// CW decode: the text heard on each slot.
    pub(crate) cw: cw::Cw,
    pub(crate) pager: pager::Pager,
    pub(crate) acars: acars::Acars,
    /// The event log's source shown (log.rs).
    pub(crate) log_src: u8,
    /// The fixed position being typed.
    pub(crate) pos: posentry::PosEntry,
    /// The crossband repeater, while it runs.
    pub(crate) xb: xb::Xb,
    pub(crate) sat: sats::Sats,
    /// The GPS receiver, if there is one.
    pub(crate) gps: gps::Gps,
    /// Low Power Mode, auto power off.
    pub(crate) power: power::Power,
    /// The alert shown, and when its tone last sounded (0: silenced).
    pub(crate) alert: alert::Alert,
    pub(crate) alert_at: u32,
}

impl Default for App {
    fn default() -> Self {
        App::new()
    }
}

impl App {
    /// [`App::new`] where it is to live (the radio's: a static). Its own function, so that main's frame stays as it is.
    #[inline(never)]
    pub fn new_at(at: &mut core::mem::MaybeUninit<App>) -> &mut App {
        new_at!(at: App {
            depth, slots, recent, vals, dtmf_mem, ask, cable, full, seek, set, watch_on, tones, scope, entry_for, text_st, text_drawn_mode, save,
            lights, own_sq, ssb, acfg, store.zone, scan.step, scan.preset, scan.up, scan.dwell, scan.prio, live.known, live.rssi, live.tx_why, live.dtmf_why,
            live.battery_pct, live.minutes, drawn_live.known, drawn_live.rssi, drawn_live.tx_why, drawn_live.dtmf_why, drawn_live.battery_pct,
            drawn_live.minutes, sat.lead, alert;
            none xb.run, gps.to, gps.ask, sat.trk, sat.pos, sat.own, sat.choice, sat.toast_at, aprs.acks, aprs.out, aprs.auto, aprs.beacon.last, aprs.beacon.wait, aprs.reply, aprs.asked.one, aprs.asked.all, aprs.asked.last, keep.wrote, keep.heard, msgs.own, msgs.by, keylog, cmds, down_on, sb, scan.look, zw.of, zw.back, ched.undo, ched.work, ched.zone, ched.preset, live.heard, live.tx_cal,
            drawn_live.heard, drawn_live.tx_cal,
        })
    }

    pub const fn new() -> Self {
        App {
            nav: [Nav { s: Screen::Home, sel: 0, top: 0 }; DEPTH],
            depth: 1,
            slots: [
                Slot { f: 14_550_000, mode: 0, sq: 4, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 4, chan: None, local: false, marks: 0 },
                Slot { f: 14_570_000, mode: 1, sq: 3, power: 1, tone: 885, rx_tone: 885, offset: -60_000, split: false, reverse: false, step: 4, chan: Some(4), local: false, marks: 0 },
                Slot { f: 9_850_000, mode: 6, sq: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 6, chan: None, local: false, marks: 0 },
            ],
            active: 0,
            vals: defaults(),
            entry: Buf::new(),
            dtmf: Buf::new(),
            dtmf_mem: dtmf::PLAIN,
            ask: zones::Ask::Zone(0),
            reset_at: 0,
            pin_at: 0,
            edit_val: 0,
            edit_orig: 0,
            cable: link::REST_BAUD,
            edit_slot: scan::Scan::new().from,
            toast: None,
            popup: None,
            now: 0,
            live: Live::new(),
            drawn_live: Live::new(),
            sb: None,
            full: true,
            part: false,
            live_dirty: false,
            hints_dirty: false,
            toast_drawn: false,
            lock: 0,
            scan: scan::Scan::new(),
            trail: [0; 56],
            local: local::Local::NEW,
            seek: fm::Seeking::NEW,
            sleep: fm::Sleep::NEW,
            tx_since: None,
            tx_shown: 0,
            keylog: [None; 5],
            cmds: [None; 8],
            from_cable: false,
            set: model::FRESH,
            store: store::Store::new(),
            dirty: false,
            slots_saved: [0; SLOTS_REC],
            slots_seen: [0; SLOTS_REC],
            slots_seen_at: 0,
            ant2: false,
            monitor: 0,
            mon_held: 0,
            mute: 0,
            off: 0,
            star_at: None,
            side_down: [false; 2],
            side_used: [false; 2],
            paused_until: None,
            hint_mid: 0,
            not_home_at: None,
            last_chan: [None; SLOTS],
            watch_on: Item::Watch.default(),
            tones: tones::Tones::new(),
            counter: counter::Counter::new(),
            emergency_until: 0,
            dtmf_seen: 0,
            scope: scope::Scope::new(),
            scope_centre: 0,
            entry_for: entry::For::Vfo,
            down_on: [None; keys::KEYS],
            tx_pause: false,
            scope_hash: [const { core::cell::Cell::new(0) }; 16],
            tsearch: tsearch::ToneSearch::new(),
            fox: fox::Fox::NEW,
            hf: hfmode::Hf::NEW,
            recent: ferrite_app::chan::RecentList::new(),
            zone_last: [0; store::ZONE_CAP],
            bands: core::cell::Cell::new(chans::NO_BANDS),
            zw: zwatch::ZoneWatch::new(),
            ched: chedit::ChEdit::new(),
            text: Buf::new(),
            text_st: text::Text::new(text::TextFor::SaveName),
            text_drawn_mode: core::cell::Cell::new(255),
            save: save::Save::new(),
            side_long: false,
            act: layouts::Act::NEW,
            lights: lights::Lights::new(),
            clock_set: None,
            events: events::NONE,
            own_sq: [4, 3, 0],
            ssb: ssb::Patch::new(),
            over: over::Over::new(),
            hello: 0,
            cut: false,
            rf_bad: false,
            aprs: aprs::Aprs::new(),
            acfg: acfg::START,
            keep: keep::Keep::new(),
            msgs: msgs::Msgs::new(),
            cw: cw::Cw::new(),
            pager: pager::Pager::new(),
            acars: acars::Acars::new(),
            log_src: 0,
            pos: posentry::PosEntry::NEW,
            xb: xb::Xb::new(),
            sat: sats::Sats::new(),
            gps: gps::Gps::new(),
            power: power::Power::NEW,
            alert: alert::Alert::NONE,
            alert_at: 0,
        }
    }

    /// LINK-65: the time set over the link, UTC seconds; and as it is now.
    pub fn set_clock(&mut self, utc: u32) {
        self.clock_set = Some((utc, self.now));
        self.gps.clock = false; // (gpsread.rs says when it was the receiver)
    }

    pub(crate) fn utc(&self) -> Option<u32> {
        self.clock_set.map(|(utc, at)| utc.wrapping_add(self.now.wrapping_sub(at) / 1000))
    }

    /// How long ago the time was set, seconds.
    pub(crate) fn clock_age(&self) -> u32 {
        self.clock_set.map_or(0, |(_, at)| self.now.wrapping_sub(at) / 1000)
    }

    /// Minutes since local midnight (Ferrite's time zone setting), None while the radio has no time.
    pub fn clock(&self) -> Option<u16> {
        match self.utc() {
            Some(t) => Some(ferrite_app::gpsdata::local_clock(t, self.set.tz).0),
            None => Some(self.live.minutes).filter(|&m| m != 0xFFFF),
        }
    }

    /// The SPI flash attached: the store found or made (see [`store`]), the settings and values it holds loaded,
    /// the slots on channels tuned to them as they are now.
    pub fn mount(&mut self, f: &'static mut dyn store::Flash) -> store::Mounted {
        let how = self.store.mount(f);
        let mut vals = self.vals;
        if self.store.load_settings(&mut self.set, &mut vals) {
            // a value past its list's end (a damaged record): the default stays
            for (k, (v, new)) in self.vals.iter_mut().zip(vals).enumerate() {
                if model::ALL.get(k).is_none_or(|it| in_range(*it, new)) {
                    *v = new;
                }
            }
        }
        let damaged = settings_damaged(&self.set);
        if damaged {
            self.set = settings_repaired(&self.set);
            for it in [Item::ScopeBars, Item::ScopeStep, Item::ScopeDwell, Item::ScopeTrig, Item::ScopeWf, Item::ScopeLine] {
                self.put(it, self.vals[it as usize]);
            }
            self.dirty = true;
        }
        // the slots as they were (a record that doesn't read as valid leaves the defaults)
        let mut rec = [0u8; 64];
        let n = self.store.load_slots(&mut rec);
        self.slots_from(&rec[..n]);
        self.set_from_vals();
        self.vals_from_set();
        self.show_theme();
        for s in 0..SLOTS as u8 {
            match self.slots[s as usize].chan {
                Some(n) if self.store.has(n) => chans::tune(self, s, n),
                Some(_) => self.slots[s as usize].chan = None,
                None => {}
            }
        }
        let b = self.slots_bytes();
        (self.slots_saved, self.slots_seen) = (b, b);
        self.full = true;
        let say: Option<(&[u8], &[u8])> = match how {
            store::Mounted::Foreign => Some((b"Flash not recognised", b"nothing will be saved")),
            store::Mounted::Failed => Some((b"Flash fault", b"nothing will be saved")),
            store::Mounted::Rebuilt => Some((b"Store repaired", b"check your channels")),
            _ if damaged => Some((b"Settings repaired", b"Extend TX is now Off")),
            _ => None,
        };
        if let Some((head, body)) = say {
            self.popup = Some(Note { head: Buf::from(head), body: Buf::from(body), until: self.now.wrapping_add(15_000) });
        }
        how
    }

    /// The theme and its colour as set, in everything drawn from now on.
    pub(crate) fn show_theme(&mut self) {
        ferrite_ui::theme::set(self.vals[Item::Theme as usize]);
        ferrite_ui::theme::set_color(self.set.theme_color);
        self.full = true;
    }

    /// The settings this prototype kept only for itself before v0.50, into Ferrite's record at a start (from then on
    /// both change together), so Console's Settings page shows and sets them. Mic gain and the scope's with them: what
    /// Console wrote there while the radio didn't use it doesn't count; the radio's own does until it is set again.
    fn set_from_vals(&mut self) {
        for it in OWN {
            self.to_set(it, self.vals[it as usize]);
        }
    }

    /// Those from the record, when Console writes it: a time-out this radio's list doesn't have becomes the nearest
    /// shorter one, a scope's step or speed the nearest. The record then has every value as the radio uses it.
    pub(crate) fn vals_from_console(&mut self) {
        // (slot C goes on it)
        if !entry::PAGER.contains(&self.set.pocsag_freq) {
            self.set.pocsag_freq = ferrite_app::settings::Settings::DEFAULT.pocsag_freq;
        }
        self.take(&OWN);
        self.vals_from_set();
        for it in model::ALL {
            self.to_set(it, self.vals[it as usize]);
        }
    }

    /// These settings from Ferrite's record, but the ones out of range there: they stay as they are.
    fn take(&mut self, its: &[Item]) {
        for &it in its {
            let v = self.from_set(it);
            if in_range(it, v) {
                self.vals[it as usize] = v;
            }
        }
    }

    /// Where Ferrite's record has the setting, and what it holds for the first choice.
    fn field(&mut self, it: Item) -> Option<(&mut u8, u8)> {
        let w = *model::FIELD.get(it as usize).filter(|w| **w != 0)?;
        // SAFETY: a byte or a bool of the record, by its own offset; a bool only ever gets one of its two choices
        Some((unsafe { &mut *core::ptr::addr_of_mut!(self.set).cast::<u8>().add(w as usize & 0x7FFF) }, (w >> 15) as u8))
    }

    /// One value into Ferrite's record.
    fn to_set(&mut self, it: Item, v: u8) {
        if let Some((b, one)) = self.field(it) {
            if in_range(it, v) {
                *b = v + one;
            }
            return;
        }
        let s = &mut self.set;
        match it {
            Item::Region => s.region = v,
            Item::ScopeStep => s.scope_step = SCOPE_STEP_SET[v as usize % SCOPE_STEP_SET.len()],
            Item::ScopeDwell => s.scope_dwell = SCOPE_DWELL[v as usize % SCOPE_DWELL.len()],
            Item::DtmfMs => s.dtmf_ms = DTMF_MS[v as usize % DTMF_MS.len()],
            Item::DtmfDelay => s.dtmf_delay = DTMF_DELAY[v as usize % DTMF_DELAY.len()],
            Item::Tot => s.tx_timeout = TOT_30S[v as usize % TOT_30S.len()],
            Item::Resume => s.scan_resume = v + 1,
            Item::LpmBelow => s.lpm_below = 10 * v + 10,
            Item::Gps => s.gps = ferrite_app::settings::GPS_ORDER[v as usize % 3],
            // (without a receiver the flag stays as it was, as Ferrite's)
            Item::Clock => (s.clock, s.clock_gps) = (v & 1, if self.gps.seen { v & 2 != 0 } else { s.clock_gps }),
            // (Ferrite's one setting of five: the pager's is 0 4 2 2 here. Any of them ends the others)
            Item::AprsMode => {
                (s.aprs_mode, s.kiss_port) = (v == 1, (v == 2) as u8);
                s.pocsag_on &= v == 0;
                self.pager.took = false;
            }
            Item::Pocsag => pager::set(self, v == 1),
            _ => {}
        }
    }

    /// And back: what the record has for it (perhaps none of its choices).
    fn from_set(&self, it: Item) -> u8 {
        let s = &self.set;
        match it {
            Item::Region if s.region == 0 => 0xFF,
            Item::Region => s.region,
            Item::ScopeStep => nearest(&SCOPE_STEP_SET, s.scope_step),
            Item::ScopeDwell => nearest(&SCOPE_DWELL, s.scope_dwell),
            Item::DtmfMs => nearest(&DTMF_MS, s.dtmf_ms),
            Item::DtmfDelay => nearest(&DTMF_DELAY, s.dtmf_delay),
            Item::LpmBelow => (s.lpm_below / 10).wrapping_sub(1),
            Item::Gps => ferrite_app::settings::GPS_ORDER.iter().position(|&o| o == s.gps).unwrap_or(1) as u8,
            Item::Clock => s.clock + 2 * (self.gps.seen && s.clock_gps) as u8,
            Item::AprsMode if self.kiss_set() => 2,
            Item::AprsMode => s.aprs_mode as u8,
            Item::Pocsag => s.pocsag_on as u8,
            Item::Tot => TOT_30S.iter().rposition(|&t| t <= s.tx_timeout).unwrap_or(0) as u8,
            // (a code Ferrite doesn't have is its 5 s, as Resume::from_code has it)
            Item::Resume => if (1..=12).contains(&s.scan_resume) { s.scan_resume - 1 } else { 4 },
            _ => match model::FIELD.get(it as usize) {
                // SAFETY: as in `field`
                Some(&w) if w != 0 => (unsafe { *core::ptr::addr_of!(self.set).cast::<u8>().add(w as usize & 0x7FFF) }).wrapping_sub((w >> 15) as u8),
                _ => 0xFF,
            },
        }
    }

    /// Ferrite's settings record into the values this prototype shows and uses (at a start, and when Console writes
    /// it): the theme, the region, Extend TX, the end tone, tail elimination, DTMF timing (the nearest this radio has),
    /// the screen's times and the auto lock. Out of range: kept.
    pub(crate) fn vals_from_set(&mut self) {
        self.take(&[
            Item::Theme, Item::Region, Item::ExtendTx, Item::EndTone, Item::TailMode, Item::TailPhase, Item::DtmfMs, Item::DtmfDelay, Item::Resume,
            Item::Priority, Item::AutoLock, Item::Light, Item::Wake, Item::MenuTime, Item::FmStep, Item::FmSleep, Item::Layout,
        ]);
    }

    /// The slots' state as stored: a version, the active slot, then 18 bytes a slot (frequency, mode, squelch,
    /// power, step (bit 7: a split), transmit and receive tones, shift or the split's frequency, channel or 0xFFFF).
    fn slots_bytes(&self) -> [u8; SLOTS_REC] {
        let mut b = [0u8; SLOTS_REC];
        (b[0], b[1]) = (SLOTS_VERSION, self.active);
        for (k, s) in self.slots.iter().enumerate() {
            // a scanning slot counts as where the scan started: its steps and hits aren't saved
            let s = if self.scan.on && k == self.active as usize || self.hf.on && k == self.hf.slot as usize { &self.scan.from } else { s };
            // nor what the zone watch has it on for now
            let s = self.zw.back[k].as_ref().unwrap_or(s);
            // nor slot C as the APRS slot
            let s = self.msgs.own.as_ref().filter(|_| k == msgs::C).unwrap_or(s);
            // nor a satellite's
            let s = self.sat_own(k).unwrap_or(s);
            let o = 2 + 18 * k;
            b[o..o + 4].copy_from_slice(&s.f.to_le_bytes());
            // an older version turns the whole record down for a step it doesn't have (the ones below 30 MHz): 12.5 kHz there
            let step = if s.step < STEPS_BEFORE { s.step } else { Item::Step.default() };
            (b[o + 4], b[o + 5], b[o + 6], b[o + 7]) = (s.mode, self.own_sq[k], s.power, step | (s.split as u8) << 7);
            b[SLOTS_ANT + 2 + k] = s.step;
            b[o + 8..o + 10].copy_from_slice(&s.tone.to_le_bytes());
            b[o + 10..o + 12].copy_from_slice(&s.rx_tone.to_le_bytes());
            b[o + 12..o + 16].copy_from_slice(&s.offset.to_le_bytes());
            b[o + 16..o + 18].copy_from_slice(&s.chan.unwrap_or(0xFFFF).to_le_bytes());
            b[SLOTS_ANT + 1] |= (s.reverse as u8) << k;
        }
        b[SLOTS_ANT] = self.ant2 as u8;
        b
    }

    /// The slots from their stored bytes, all or nothing: false (the slots as they are) for a record that isn't
    /// this version or holds a value out of range.
    fn slots_from(&mut self, b: &[u8]) -> bool {
        if b.len() < SLOTS_ANT || b[0] != SLOTS_VERSION || b[1] as usize >= SLOTS {
            return false;
        }
        let mut out = self.slots;
        for (k, s) in out.iter_mut().enumerate() {
            let o = 2 + 18 * k;
            let u16_at = |i: usize| u16::from_le_bytes([b[o + i], b[o + i + 1]]);
            let f = u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
            let (mode, sq, power) = (b[o + 4], b[o + 5], b[o + 6]);
            // (one this version doesn't have, from a newer one: what that kept for older ones)
            let step = b.get(SLOTS_ANT + 2 + k).copied().filter(|&s| (s as usize) < STEP_F.len()).unwrap_or(b[o + 7] & 0x7F);
            if !(10_000..=130_000_000).contains(&f) || mode > 7 || sq > 9 || power > 2 || step as usize >= STEP_F.len() {
                return false;
            }
            let chan = u16_at(16);
            *s = Slot {
                f,
                mode,
                sq,
                power,
                step,
                tone: u16_at(8),
                rx_tone: u16_at(10),
                offset: i32::from_le_bytes([b[o + 12], b[o + 13], b[o + 14], b[o + 15]]),
                split: b[o + 7] & 0x80 != 0,
                // (a channel's is read again at the start)
                reverse: b.get(SLOTS_ANT + 1).is_some_and(|r| r & 1 << k != 0),
                chan: (chan != 0xFFFF).then_some(chan),
                local: false,
                marks: 0,
            };
        }
        self.slots = out;
        self.own_sq = out.map(|s| s.sq);
        self.active = b[1];
        self.ant2 = b.get(SLOTS_ANT) == Some(&1);
        true
    }

    /// The antenna connector (ALARM): false A1 (VHF/UHF), true A2 (HF and 800 MHz).
    pub fn antenna(&self) -> bool {
        self.ant2
    }

    /// v0.39: the active slot's key-up extras: its channel's own end tone and tail (Ferrite's record byte 31: 0
    /// Global) over the radio's (0 8 4, 0 8 8 2/3), and the DTMF timing (0 8 5 3, 0 8 5 5).
    pub fn tx_extras(&self) -> TxExtras {
        let a = self.active as usize;
        let ch = self.slots[a].chan.and_then(|n| self.store.get(n));
        let end_tone = match ch.map(|c| c.end_tone()) {
            Some(v) if v >= 1 => v - 1,
            _ => self.vals[Item::EndTone as usize],
        };
        let mode = self.vals[Item::TailMode as usize];
        let (tail_rx, tail_tx) = match ch.map(|c| c.tail()) {
            Some(1) => (false, false),
            Some(2) => (true, true),
            _ => (mode & 1 != 0, mode & 2 != 0),
        };
        TxExtras {
            end_tone: if self.sat_on() { 0 } else { end_tone },
            // (no end tone and no tail through a satellite)
            tail_tx: tail_tx && !self.sat_on(),
            tail_rx,
            tail_phase: self.vals[Item::TailPhase as usize],
            dtmf_ms: DTMF_MS[self.vals[Item::DtmfMs as usize] as usize % DTMF_MS.len()] as u16,
            dtmf_delay_ms: DTMF_DELAY[self.vals[Item::DtmfDelay as usize] as usize % DTMF_DELAY.len()] as u16 * 10,
            mic: MIC_REG[(self.vals[Item::MicGain as usize] as usize).clamp(1, MIC_REG.len()) - 1],
            // SND-15, 0 8 8 6 and 0 8 8 7: the high-pass stays in with a tone, which the voice's low end would disturb
            tx_af: ((!self.set.tx_hpf && self.slots[a].sent_tone() == 0) as u16) << 2 | !self.set.preemph as u16,
            rx_bass: !self.set.rx_hpf,
            // (a damaged value is Normal, as the menu shows it)
            sub: self.get(Item::ToneLevel),
            sidetone: self.set.dtmf_sidetone,
            permit: self.permit(),
            led: self.set.leds != 0,
        }
    }

    /// v0.42: tone search is up and searching: the active slot heard with its sub-tone detectors in scan.
    pub fn tone_searching(&self) -> bool {
        tsearch::searching(self)
    }

    /// The broadcast's AGC or fixed gain (0 2 6 2), for the radio side.
    pub fn fm_gain(&self) -> u8 {
        self.set.fm_agc
    }

    /// Home on a VFO below 30 MHz: whether `ev` was one of HF's keys (their code is HF mode's: overlay.rs).
    fn hf_key(&mut self, ev: Ev) -> bool {
        matches!(ev.key(), Key::Side1 | Key::Side2 | Key::Up | Key::Down)
            && home::hf_vfo(self)
            && overlay::ready(self, Screen::Hf, true)
            && match Screen::Hf {
                Screen::Hf => hfmode::home_key(self, ev),
                _ => false,
            }
    }

    /// What a page does for the rest of the app, away from its screen (its code is there: overlay.rs). Never from a page's own
    /// code: the pages take turns in one window. Not done on the air, nor without the page.
    #[inline(never)]
    pub(crate) fn serve(&mut self, s: Screen, j: Job) -> Result<(), lists::Refused> {
        if !overlay::ready(self, s, true) {
            return Err((self.no_page(), if self.on_air() { "the radio is busy" } else { "its page is missing: install again" }));
        }
        match s {
            Screen::Skips => scan::serve(self, j),
            Screen::Lists => ranges::serve(self, j),
            Screen::Hf => hfmode::serve(self, j),
            Screen::Zones => chans::serve(self, j),
            _ => Ok(()),
        }
    }

    /// Row `k` of the list on the screen, for the readback; none on the air.
    #[inline(never)]
    pub(crate) fn said(&self, k: usize) -> readback::Said {
        let s = self.cur().s;
        match s {
            _ if !overlay::ready(self, s, false) => Default::default(),
            Screen::Zones => zonelist::said(self, k),
            Screen::Channels(_) => chans::said(self, k),
            Screen::Zone(_) => zones::said(self, k),
            Screen::Confirm => zones::asked(self, k),
            _ => Default::default(),
        }
    }

    /// Where channel `num` is from here ("NW 23.4km"), empty when that isn't known (HOME-19, CHAN-34).
    #[inline(never)]
    pub(crate) fn near(&self, num: u16) -> Buf<12> {
        // (looked at first: most channels have none)
        if self.place().is_none() || self.store.position(num).is_none() || !overlay::ready(self, Screen::Near, false) {
            return Buf::new();
        }
        match Screen::Near {
            Screen::Near => local::near(self, num),
            _ => Buf::new(),
        }
    }

    /// The Local zone found again (CHAN-34); false: not now.
    #[inline(never)]
    pub(crate) fn find_local(&mut self) -> bool {
        // (the name is what tools/pages.py reads: a screen's arm, as in the dispatchers)
        overlay::ready(self, Screen::Near, false)
            && match Screen::Near {
                Screen::Near => local::find(self),
                _ => false,
            }
    }

    /// The broadcast's seek, for the radio side while one runs.
    pub fn seeking(&self) -> Option<fm::Ask> {
        fm::ask(self)
    }

    /// v0.41: what the band scope asks of the radio side while it is up (a sweep, or a listen), None otherwise.
    pub fn scoping(&self) -> Option<ScopeReq> {
        scope::request(self)
    }

    /// The strip under home's Single + scope: what it asks of the radio side, to be swept only while the receiver rests
    /// (Battery Save).
    pub fn strip(&self) -> Option<ScopeReq> {
        layouts::strip(self)
    }

    /// v0.45, LINK-24's "saves": the settings and the slots stored now, whatever their waits (before a reboot).
    pub fn save_now(&mut self) {
        chedit::flush(self);
        if self.dirty {
            let _ = self.save_settings();
        }
        if self.keep.now {
            keep::save(self);
        }
        let cur = self.slots_bytes();
        if cur != self.slots_saved {
            let r = self.store.save_slots(&cur);
            self.unsaved(r);
            (self.slots_saved, self.slots_seen) = (cur, cur);
        }
    }

    /// The radio side restarted by itself (a fault, a main loop that stopped): said once, long enough to read.
    pub fn restarted(&mut self, why: &str, at: u32) {
        let mut b = Buf::<28>::from(why.as_bytes());
        if at != 0 {
            b.push(b" ");
            for k in (0..8).rev() {
                b.push(&[b"0123456789ABCDEF"[(at >> (4 * k) & 15) as usize]]);
            }
        }
        self.popup = Some(Note { head: Buf::from(b"Radio restarted" as &[u8]), body: b, until: self.now.wrapping_add(15_000) });
        self.full = true;
    }

    /// The radio side: its chips are right, or aren't (bkchip.rs): said once, over whatever shows.
    pub fn chips(&mut self, ok: bool) {
        if self.rf_bad == ok {
            self.rf_bad = !ok;
            let (a, b) = if ok { ("Radio chip", "right again") } else { tx::RF_BAD };
            self.popup = Some(Note { head: Buf::from(a.as_bytes()), body: Buf::from(b.as_bytes()), until: self.now.wrapping_add(15_000) });
            self.full = true;
        }
    }

    /// The startup screen: called once, last of the start.
    pub fn hello(&mut self, now: u32) {
        hello::start(self, now);
    }

    /// For tests and tools: a radio-wide setting as its editor would set it.
    pub fn set_value(&mut self, it: Item, v: u8) {
        self.put(it, v);
    }

    /// And as it is now.
    pub fn value(&self, it: Item) -> u8 {
        self.get(it)
    }

    /// The time of the last pass (ms).
    pub fn now(&self) -> u32 {
        self.now
    }

    /// The last key's time (a new one: a person is there).
    pub fn last_input(&self) -> u32 {
        self.lights.input
    }

    /// The SSB patch: whether this radio has it (ssb.rs).
    pub fn ssb_patch(&self) -> ssb::State {
        self.ssb.state
    }

    /// For the tests and the simulator, whose patch is made up: the hash it must have.
    pub fn set_ssb_known(&mut self, sha: &'static [u8; 32]) {
        self.ssb.known = sha;
    }

    /// A scan is on: it needs the receiver all the time.
    pub fn scanning(&self) -> bool {
        self.scan.on
    }

    /// SCAN-12: the scan's look at a priority channel, for the radio side: what the active slot's receiver is on
    /// meanwhile. The slot itself stays as it is (PTT, the cards and Console go by it).
    pub fn scan_look(&self) -> Option<Slot> {
        self.scan.look()
    }

    /// The keys locked.
    pub fn locked(&self) -> bool {
        self.lock != 0
    }

    /// KEY-13: the lock put on or off, and said. The keypad's popup asks for more while it shows (`LOCK_ASK`).
    fn set_lock(&mut self, m: u8) {
        self.lock = m;
        let (head, body) = [("Keys unlocked", ""), ("Keypad locked", LOCK_ASK), ("All keys locked", "PTT works"), ("All keys locked", "PTT too")][m as usize & 3];
        self.pop(head, body);
        if let Some(p) = self.popup.as_mut().filter(|_| m == 1) {
            p.until = self.now.wrapping_add(TOAST_MS);
        }
    }

    fn say_locked(&mut self) {
        self.note("Keys locked", "Hold # to unlock");
    }

    /// For tests and tools: the settings record, as Console writes it.
    pub fn set_all(&mut self, s: &ferrite_app::settings::Settings) {
        self.set = *s;
        self.vals_from_console();
    }

    /// For tests and tools: that record; everything drawn again; the typing keys' layout.
    pub fn settings(&self) -> &ferrite_app::settings::Settings {
        &self.set
    }

    pub fn redraw(&mut self) {
        self.full = true;
    }

    pub fn text_layout(&self) -> u8 {
        self.text_st.keys()
    }

    /// For tests and tools: the slot's frequency (as a VFO) and mode.
    pub fn set_freq(&mut self, s: usize, f: Freq10) {
        self.slots[s].chan = None;
        self.slots[s].f = f;
    }

    pub fn set_mode(&mut self, s: usize, m: u8) {
        self.slots[s].mode = m;
    }

    /// The frequency counter is up: the band to count in (0 VHF, 1 UHF, 2 800 MHz).
    pub fn counting(&self) -> Option<u8> {
        (self.cur().s == Screen::Counter).then_some(self.counter.band)
    }

    /// SQL-9: the slots whose squelch is held open (SIDE1 latched, or held alone).
    pub fn monitor(&self) -> u8 {
        self.monitor | if self.mon_held != 0 { 1 << (self.mon_held - 1) } else { 0 }
    }

    /// HOME-15: the muted slots (received, never heard) and the off ones (not received at all). PIN-11: every slot until the PIN
    /// asked for at power on is given.
    pub fn muted(&self) -> u8 {
        self.quiet() | if self.guarded() { 7 } else if self.alone() { 7 & !(1 << self.active) } else { 0 }
    }

    /// The slots muted by hand; not the one HF mode has: that is heard while the mode lasts, and muted again after it.
    pub(crate) fn quiet(&self) -> u8 {
        self.mute & !((self.hf.on as u8) << self.hf.slot)
    }

    /// BCR-4: with Radio monitor off nothing takes the speaker from a broadcast. The other slots are received, not heard.
    fn alone(&self) -> bool {
        !self.set.fm_monitor && fm::on(self)
    }

    /// Fox hunt is up (FOX-1) or HF mode on (HF-1): the receiver stays on the active slot, awake.
    pub fn hunting(&self) -> bool {
        self.hf.on || self.cur().s == Screen::Fox
    }

    /// For the radio side: HF mode's filter and AGC for the SI4732 (HF-35).
    pub fn hf_opts(&self) -> Option<(u8, u8)> {
        self.hf.on.then_some((self.set.hf.bw, self.set.hf.agc))
    }

    pub fn off(&self) -> u8 {
        self.off
    }

    /// The slots watched besides the active one: Watch's, none while the watch is paused (WATCH-6) or a scan runs,
    /// never an off slot.
    pub fn watch_mask(&self) -> u8 {
        if self.scan.on || self.paused_until.is_some() || self.hunting() || self.sat_on() || self.low_power() {
            return 0; // (PWR-24.4: Low Power Mode has the active slot alone, also when that is B or C)
        }
        (0..SLOTS as u8).filter(|&k| k != self.active && self.watches(k)).fold(0u8, |m, k| m | 1 << k) & !self.off
    }

    /// VFO-18.2: a slot takes airband channels by their names (118.010 for 118.00833): on the 8.33 kHz step, a channel's its
    /// own, unless 0 7 3 4 says frequencies.
    pub(crate) fn names(&self, sl: &Slot) -> bool {
        (if sl.chan.is_some() { sl.marks & 15 == ferrite_app::slot::STEP_833 } else { STEP_F[sl.step as usize] == STEP_833 }) && !self.set.air_freq
    }

    /// A slot's frequency as home shows it.
    #[inline(never)]
    pub(crate) fn shown(&self, sl: &Slot) -> Freq10 {
        if self.names(sl) { ferrite_core::freq::shown_833(sl.f) } else { sl.f }
    }

    /// v0.60: Watch on Zones, and nothing holding it (the watch's pause, a scan).
    pub fn zones_on(&self) -> bool {
        self.watch() == WATCH_ZONES && self.holder().is_none() && !self.scan.on && self.paused_until.is_none() && !self.sat_on() && !self.alone() && !self.hunting()
    }

    /// The zone watch's next look, for the radio side (`zwatch::next`).
    pub fn zone_next(&mut self, carrier: bool) -> Option<(usize, Slot)> {
        zwatch::next(self, carrier)
    }

    /// How many channels the zone watch looks at in a round.
    pub fn zone_total(&self) -> u16 {
        self.zw.total()
    }

    /// A watched slot (not the active one, unless the zone watch moved it) receiving.
    pub(crate) fn watched_rx(&self) -> bool {
        (0..SLOTS).any(|k| (k != self.active as usize || self.zw.back[k].is_some()) && self.live.rx[k])
    }

    /// SQL-14.1: the active slot changed from `old`: a monitor latched or held there goes off.
    pub(crate) fn monitor_off_leaving(&mut self, old: u8) {
        if old != self.active && self.monitor() & 1 << old != 0 {
            self.monitor &= !(1 << old);
            self.mon_held = 0;
            self.note("Monitor off", "slot changed");
        }
    }

    /// SQL-9: SIDE1 on the active slot: a tap latches the squelch open until tapped again; held alone, open while
    /// held.
    fn monitor_key(&mut self, ev: Ev) {
        let a = self.active;
        match ev {
            Ev::Short(_) if self.off & 1 << a != 0 => self.off_refuse(a),
            Ev::Short(_) | Ev::Long(_) if self.slots[a as usize].hf() => self.note("No monitor", "no squelch on HF"),
            Ev::Short(_) => {
                self.monitor ^= 1 << a;
                if self.monitor & 1 << a != 0 {
                    self.note("Monitor", "on: tap SIDE1 again");
                } else {
                    self.note("Monitor", "off");
                }
                self.part = true;
            }
            Ev::Long(_) if self.monitor & 1 << a == 0 && self.off & 1 << a == 0 => {
                self.mon_held = a + 1;
                self.part = true;
            }
            _ => {}
        }
    }

    /// HOME-15.4: an off slot refuses what would need it on.
    pub(crate) fn off_refuse(&mut self, s: u8) {
        let mut h = Buf::<16>::from(b"Slot ");
        h.push(&[b'A' + s]);
        h.push(b" is off");
        self.toast = Some(Note { head: Buf::from(h.as_bytes()), body: Buf::from(b"* turns it on"), until: self.now.wrapping_add(TOAST_MS) });
        self.toast_drawn = false;
    }

    /// ALARM: the other connector.
    pub(crate) fn antenna_toggle(&mut self) {
        self.ant2 = !self.ant2;
        if self.ant2 {
            self.note("Antenna A2", "the HF and 800 MHz connector");
        } else {
            self.note("Antenna A1", "the VHF/UHF connector");
        }
    }

    /// The flash back, as at power off (the tests restart on it).
    pub fn unmount(&mut self) -> Option<&'static mut dyn store::Flash> {
        self.store.unmount()
    }

    /// The settings and the prototype's values stored (when they changed).
    pub(crate) fn save_settings(&mut self) -> store::Done {
        let vals = self.vals;
        let r = self.store.save_settings(&self.set, &vals);
        self.dirty = false; // not tried again by itself: a worn sector isn't hammered; the next change is
        self.unsaved(r);
        r
    }

    /// A save that failed, said on the screen (a store that can't be written said so at the start).
    fn unsaved(&mut self, r: store::Done) {
        if let Err(e) = r {
            if e != store::READ_ONLY {
                self.pop("Not saved", e);
            }
        }
    }

    /// The screen on top.
    pub fn screen(&self) -> Screen {
        self.cur().s
    }

    /// A slot's values as its channel or VFO has them; the radio side takes them through [`Slot::air`].
    pub fn slot(&self, s: usize) -> Slot {
        self.slots[s]
    }

    /// The active slot (0 to SLOTS - 1): the one the radio receives.
    pub fn active(&self) -> usize {
        self.active as usize
    }

    /// Watch (0 off, 1 A+B, 2 A+B+C): besides the active slot, the slots up to this one are watched. 3: their zones.
    pub fn watch(&self) -> u8 {
        if self.low_power() { 0 } else { self.vals[Item::Watch as usize] }
    }

    /// WATCH-2.1: Watch has slot `k` in its round. Off, it has none, slot A neither when B or C is active.
    pub(crate) fn watches(&self, k: u8) -> bool {
        self.watch() != 0 && k <= self.watch()
    }

    /// The channels and zones.
    pub fn store(&self) -> &store::Store {
        &self.store
    }

    /// The store itself (for tools and tests).
    pub fn store_mut(&mut self) -> &mut store::Store {
        &mut self.store
    }

    /// A key event (see [`Ev`]).
    pub fn key(&mut self, ev: Ev) {
        hello::key(self, ev);
        if xbrun::key(self, ev) {
            return;
        }
        // the key that wakes the screen does nothing else (PTT does: it transmits at once)
        if lights::key(self, ev) | fm::play_on(self, ev) {
            return;
        }
        self.keylog = [Some(ev), self.keylog[0], self.keylog[1], self.keylog[2], self.keylog[3]];
        let s = self.cur().s;
        if s != Screen::Home {
            self.not_home_at = Some(self.now);
        }
        // KEY-14.4: the side keys held, and used as modifiers; SQL-9.1: SIDE1 let go closes its held monitor
        match ev {
            Ev::Down(Key::Side1) => (self.side_down[0], self.side_used[0]) = (true, false),
            Ev::Down(Key::Side2) => (self.side_down[1], self.side_used[1], self.side_long) = (true, false, false),
            Ev::Long(Key::Side2) => self.side_long = true,
            Ev::Up(Key::Side1) => {
                self.side_down[0] = false;
                if self.mon_held != 0 {
                    self.mon_held = 0;
                    self.part = true;
                }
            }
            Ev::Up(Key::Side2) => self.side_down[1] = false,
            _ => {}
        }
        // a key belongs to the screen it went down on: one held across a change (a digit held as PTT is let go, EXIT
        // held while a screen closes by itself) does nothing on the next
        match ev {
            Ev::Down(k) => self.down_on[k.index()] = Some(s),
            Ev::Short(k) | Ev::Long(k) | Ev::Repeat(k) if self.down_on[k.index()].is_some_and(|d| d != s) => return,
            Ev::Up(k) => self.down_on[k.index()] = None,
            _ => {}
        }
        // WATCH-16: a key ends the watch's pause after a transmission
        if self.tx_pause && matches!(ev, Ev::Down(k) if k != Key::Ptt) {
            (self.paused_until, self.tx_pause) = (None, false);
            self.hints_dirty = true;
        }
        if s == Screen::KeyTest {
            if ev == Ev::Long(Key::Exit) {
                self.back();
            } else {
                self.part = true;
            }
            return;
        }
        // PIN-1: until it is right the PIN has every key, at the start PTT too
        if let Screen::Pin(p @ ..=pin::UNLOCK) = s {
            if p == pin::POWER_ON || ev.key() != Key::Ptt {
                if overlay::ready(self, s, true) {
                    pin::key(self, p, ev);
                }
                return;
            }
        }
        // KEY-9: hold # locks the keys; while keyed # is a DTMF symbol, its release ending the tone (v0.46). In channel-only
        // mode it leaves that (PIN-5); on an armed reset it is the reset's
        if ev == Ev::Long(Key::Hash) && s != Screen::Tx {
            if s == Screen::Confirm && self.ask == zones::Ask::Reset(true) {
                return;
            }
            let (lock, pin) = (self.locked(), self.set.pin_len > 0);
            return match (lock, self.set.chan_only) {
                (true, _) if pin && self.set.pin_mode == 2 => pin::open(self, pin::UNLOCK),
                (false, true) if pin => pin::open(self, pin::LEAVE),
                (false, true) => {
                    (self.set.chan_only, self.dirty) = (false, true);
                    self.note("Channel-only mode", "off");
                }
                _ => self.set_lock(!lock as u8),
            };
        }
        match ev {
            // KEY-14.3: locked too
            Ev::Down(Key::Ptt) if self.lock == 3 || self.guarded() => return self.say_locked(),
            Ev::Down(Key::Ptt) => return tx::ptt(self, true),
            Ev::Up(Key::Ptt) => return tx::ptt(self, false),
            _ => {}
        }
        // SND-3: a beep on each key (not PTT; not while transmitting)
        if let Ev::Down(k) = ev {
            if k != Key::Ptt && self.vals[Item::Beep as usize] == 1 && self.tx_since.is_none() {
                self.push(Cmd::Beep);
            }
        }
        // SQL-11, SQL-9.3: SIDE1 is the monitor key on every screen, the keypad locked too (unless used as a modifier);
        // the counter has no audio to monitor, and a VFO on HF has its own use for it on home
        if self.lock < 2 && matches!(ev, Ev::Short(Key::Side1) | Ev::Long(Key::Side1)) && s != Screen::Tx && s != Screen::Counter && s != Screen::Scope && s != Screen::Hf && !(s == Screen::Home && home::hf_vfo(self)) {
            if !self.side_used[0] {
                self.monitor_key(ev);
            }
            return;
        }
        // KEY-14.1: the keypad's lock leaves SIDE1, and SIDE1 + ▲▼ where it is the squelch (SQL-11); not SIDE2, a bump of
        // which started a scan (ferrite#833). While keyed the RT-880 locks them all
        let sides = self.lock == 1
            && match ev.key() {
                Key::Side1 => s != Screen::Tx,
                Key::Up | Key::Down => s == Screen::Home && self.side_down[0] && !home::hf_vfo(self),
                _ => false,
            };
        if self.locked() && !sides {
            // KEY-14.4: a side key held through a refused key does nothing when it is let go
            self.side_used = [true; 2];
            let asking = self.lock == 1 && self.popup.is_some_and(|p| p.body.as_bytes() == LOCK_ASK.as_bytes());
            match ev {
                Ev::Short(Key::Star) | Ev::Long(Key::Star) if asking => self.set_lock(3),
                Ev::Short(Key::Digit(0)) | Ev::Long(Key::Digit(0)) if asking => self.set_lock(2),
                Ev::Short(_) => self.say_locked(),
                _ => {}
            }
            return;
        }
        // SAT-12: MENU on the alarm's toast
        if ev == Ev::Short(Key::Menu) && s != Screen::Tx && sats::toast_key(self) {
            return;
        }
        let s = if self.picks() { Screen::QuickMsgs } else { s };
        if s == Screen::Emergency || !overlay::ready(self, s, true) {
            if matches!(ev, Ev::Short(Key::Exit) | Ev::Long(Key::Exit)) {
                self.back();
            }
            return;
        }
        match s {
            Screen::Home if self.hf_key(ev) => {}
            Screen::Home => home::key(self, ev),
            Screen::Quick | Screen::More | Screen::Group(_) => menu::key(self, ev),
            Screen::Edit(it) => edit::key(self, it, ev),
            Screen::Entry => entry::key(self, ev),
            Screen::Zones | Screen::Channels(_) => chans::key(self, ev),
            Screen::Zone(z) => zones::key(self, z, ev),
            Screen::Confirm => zones::confirm_key(self, ev),
            Screen::Dtmf => dtmf::key(self, ev),
            Screen::DtmfMems => dtmf::list_key(self, ev),
            Screen::Events | Screen::Event => log::key(self, ev),
            Screen::Msgs => inbox::key(self, ev),
            Screen::Msg => chat::key(self, ev),
            Screen::Contacts | Screen::Sent => book::key(self, ev),
            Screen::Heard => heard::key(self, ev),
            Screen::Station => station::key(self, ev),
            Screen::Traffic => traffic::key(self, ev),
            Screen::Acars | Screen::AcarsMsg => acars::key(self, ev),
            Screen::Scan | Screen::Hits => scan::key(self, ev),
            Screen::Ranges | Screen::Range(_) | Screen::Skips => ranges::key(self, ev),
            Screen::Status | Screen::About | Screen::Help => info::key(self, ev),
            Screen::Tones => tones::key(self, ev),
            Screen::Scope => scope::key(self, ev),
            Screen::ToneSearch => tsearch::key(self, ev),
            Screen::Fox => fox::key(self, ev),
            Screen::Hf | Screen::HfRecent => hfmode::key(self, ev),
            Screen::ChEdit => chedit::key(self, ev),
            Screen::Text => text::key(self, ev),
            Screen::QuickMsgs => phrases::key(self, ev),
            Screen::Save => save::key(self, ev),
            Screen::Tx => tx::key(self, ev),
            Screen::Counter => counter::key(self, ev),
            Screen::Sats | Screen::SatPass | Screen::SatPoint | Screen::SatOpts | Screen::SatAlarm => satui::key(self, ev),
            Screen::GpsPos | Screen::GpsSky | Screen::Waypoints | Screen::GoTo | Screen::WpOpts | Screen::GpsRx => gpsui::key(self, ev),
            Screen::Crossband => xb::key(self, ev),
            Screen::Permit => permit::key(self, ev),
            Screen::Pin(p) => pin::key(self, p, ev),
            Screen::Alert => alert::key(self, ev),
            Screen::PosEntry => posentry::key(self, ev),
            Screen::Smart => smart::key(self, ev),
            _ => {}
        }
        // what a page asked for that another one does
        let ask = core::mem::replace(&mut self.ask, zones::Ask::Log);
        let _ = match ask {
            zones::Ask::Scan(i) => self.serve(Screen::Skips, Job::Preset(i)),
            zones::Ask::Gone(i) => self.serve(Screen::Lists, Job::Drop(i)),
            zones::Ask::New => self.serve(Screen::Lists, Job::New),
            zones::Ask::Save => self.serve(Screen::Lists, Job::Save),
            zones::Ask::Settle => self.serve(Screen::Zones, Job::Save),
            _ => {
                self.ask = ask;
                Ok(())
            }
        };
    }

    /// The answer when a page can't be had: on the air it can be soon; else it is missing, and asking again is no use.
    pub(crate) fn no_page(&self) -> ferrite_core::link::Status {
        use ferrite_core::link::Status;
        if self.on_air() { Status::Busy } else { Status::Refused }
    }

    /// The list's cursor on the screen up, or on the list under a message's page (the tests).
    #[cfg(not(target_os = "none"))]
    pub fn sel(&self) -> u16 {
        self.nav[self.depth - 1 - (self.cur().s == Screen::AcarsMsg) as usize].sel
    }

    /// What a decoder read, for the code that takes it: a dispatcher as [`App::key`] is. All of it is on the page of the ACARS
    /// screen's keys, whatever screen is up.
    #[inline(never)]
    pub(crate) fn frame(&mut self, k: Kind, b: &[u8]) {
        if overlay::ready(self, Screen::Acars, true) {
            match k {
                Kind::Pages => pager::heard(self, b),
                Kind::Acars => acars::heard(self, b),
                _ => {}
            }
        }
    }

    /// What runs from a page without a screen ([overlay::Work]). Not on the air: then it is busy.
    #[inline(never)]
    pub(crate) fn work(&mut self, w: Work<'_>) -> Result<(), (ferrite_core::link::Status, &'static str)> {
        if !overlay::ready_for(self, &w) {
            return Err((self.no_page(), ""));
        }
        match w {
            Work::SatSet => satcalc::set(self),
            Work::SatRun => satcalc::run(self),
            Work::SatTune => satcalc::tune(self),
            Work::SatKeep(now) => satstore::keep(self, now),
            Work::SatPut(w, i, rec) => satstore::put(self, w, i, rec)?,
            Work::SatFoot | Work::LowHome | Work::ZoneFoot => {} // (App::draw_more)
            Work::GpsRead(b) => gpsread::read(self, b),
            Work::GpsStep => gpsread::step(self),
            Work::WpKeep => wps::keep(self),
            Work::WpPut(i, w) => wps::put(self, i, w)?,
        }
        Ok(())
    }

    /// The time in ms and the radio's readings.
    pub fn tick(&mut self, now: u32, live: &Live) {
        // (on the air at either end of the time since the last: all of it; the dialler keys and unkeys within one)
        let keyed = self.live.tx_state == 1 || live.tx_state == 1 || live.dtmf_seq != self.dtmf_seen || self.xb.sending().is_some();
        over::heat(self, now.wrapping_sub(self.now), keyed && !DRY);
        self.now = now;
        if self.cur().s != Screen::Home {
            self.not_home_at = Some(now);
        }
        // WATCH-6: the pause ends
        if self.paused_until.is_some_and(|u| past(now, u)) {
            (self.paused_until, self.tx_pause) = (None, false);
            self.part = true;
        }
        // WATCH-16: after a transmission, 30 s of quiet on the active slot before the watch goes on
        if self.tx_pause && live.rx[self.active as usize] {
            self.paused_until = Some(now.wrapping_add(tx::TX_PAUSE_MS));
        }
        if self.live.ps != live.ps {
            self.full = true; // an RDS name in: the card shows it
        }
        if self.live.rt != live.rt && self.cur().s == Screen::Home {
            self.part = true; // and its text
        }
        self.live = *live;
        if let Some(t) = self.toast {
            if past(now, t.until) {
                self.toast = None;
                self.hints_dirty = true;
            }
        }
        if let Some(p) = self.popup {
            if past(now, p.until) {
                self.popup = None;
                self.full = true;
            }
        }
        hello::tick(self);
        local::tick(self);
        scan::tick(self);
        fm::tick(self);
        tx::tick(self);
        #[cfg(feature = "tx-bench")]
        bench::tick(self);
        power::tick(self);
        if self.alert_at != 0 {
            alert::tick(self);
        }
        zwatch::tick(self);
        layouts::tick(self);
        // CHAN-25: tuned to (the active slot), or heard; not what a scan steps through
        for (k, s) in self.slots.iter().enumerate().filter(|_| !self.scan.on) {
            if let Some(n) = s.chan {
                if self.live.rx[k] || self.keyed() && k == self.active as usize {
                    self.recent.touch(n);
                }
                if k == self.active as usize {
                    self.recent.tuned(n);
                }
            }
        }
        if !self.store.found() {
            let _ = self.serve(Screen::Skips, Job::Find);
        }
        // HF mode is on while its screen is up, or what was opened from it
        if self.hf.on && (self.active != self.hf.slot || !self.nav[..self.depth].iter().any(|n| n.s == Screen::Hf)) {
            let _ = self.serve(Screen::Hf, Job::Save).and_then(|()| self.serve(Screen::Lists, Job::Hf));
        }
        let s = self.cur().s;
        if matches!(s, Screen::Counter | Screen::Scope | Screen::ToneSearch | Screen::Fox | Screen::Hf | Screen::Acars) && overlay::ready(self, s, false) {
            match s {
                Screen::Counter => counter::tick(self),
                Screen::Scope => scope::tick(self),
                Screen::ToneSearch => tsearch::tick(self),
                Screen::Acars => acars::tick(self),
                Screen::Fox => fox::tick(self),
                Screen::Hf => hfmode::tick(self),
                _ => {}
            }
            self.live_dirty |= s == Screen::ToneSearch; // the time while searching
        }
        msgs::tick(self);
        cw::tick(self);
        pager::tick(self);
        sats::tick(self);
        gps::tick(self);
        // the hint bar's middle pair follows the watch (KEY-9: # Pause with a watched slot receiving)
        let mid = home::hint_mid(self);
        if mid != self.hint_mid {
            self.hint_mid = mid;
            self.hints_dirty = true;
        }
        lights::tick(self);
        if self.set.pin_wait != 0 {
            pin::tick(self);
        }
        // nothing is written to the flash while keyed: a sector takes 0.1 s and more, and PTT waits for it. Nor on the pass
        // that lets go of PTT, the transmitter still on until its command is run after this (v0.80): the wait was on the air,
        // and one of 0.3 s had the transmitter's own clock cut off the end tone
        if self.on_air() {
            return;
        }
        // BOOT-14: # held for 3 s on the armed reset
        self.live_dirty |= self.reset_at != 0;
        if self.reset_at != 0 && self.cur().s == Screen::Confirm && self.ask == zones::Ask::Reset(true) && now.wrapping_sub(self.reset_at) >= 3000 {
            self.reset_at = 0;
            match self.store.wipe() {
                Ok(()) => self.push(Cmd::Restart),
                Err(e) => self.note("Not reset", e),
            }
        }
        chedit::tick(self);
        events::tick(self);
        keep::tick(self);
        ssb::tick(self);
        // the slots saved once they have settled
        let cur = self.slots_bytes();
        if cur != self.slots_seen {
            (self.slots_seen, self.slots_seen_at) = (cur, now);
        } else if cur != self.slots_saved && now.wrapping_sub(self.slots_seen_at) >= SLOTS_SAVE_MS {
            let r = self.store.save_slots(&cur);
            self.slots_saved = cur;
            self.unsaved(r);
        }
        if self.dirty && !matches!(self.cur().s, Screen::Edit(_) | Screen::PosEntry) {
            let _ = self.save_settings();
        }
    }

    /// Draws what changed since the last call (everything the first time); nothing while the screen is dark (what
    /// changes meanwhile is drawn before its light comes back).
    pub fn render(&mut self, lcd: &mut dyn Panel) {
        let lcd = &mut draw::AnyPanel(lcd);
        if self.dark() && self.sb.is_some() || overlay::waits(self) {
            return;
        }
        if self.hello != 0 {
            if self.full {
                hello::draw(self, lcd);
                self.full = false;
            }
            return;
        }
        // (Low Power Mode's own home has no bars but its own)
        let low = self.low_home();
        let sb = self.status_bar();
        if self.full {
            self.sat.more.set(0);
            if low {
                self.draw_more(Work::LowHome, lcd, Draw::Full);
            } else {
                lcd.fill(0, SBAR_H, W, w::HINT_Y - SBAR_H, BG);
                sb.draw(lcd, None);
                self.draw_screen(lcd, Draw::Full);
                w::hint_bar(lcd, self.hints().pairs().all());
            }
            self.full = false;
            self.part = false;
            self.hints_dirty = false;
            self.toast_drawn = false;
            if let Some(p) = self.popup {
                w::popup(lcd, p.head.as_bytes(), p.body.as_bytes());
            }
        } else if low {
            if self.popup.is_none() && (self.part || self.hints_dirty || self.live_dirty || self.live != self.drawn_live) {
                (self.part, self.hints_dirty) = (false, false);
                self.draw_more(Work::LowHome, lcd, Draw::Live);
            }
        } else {
            sb.draw(lcd, self.sb.as_ref());
            if self.popup.is_none() {
                if self.part {
                    self.draw_screen(lcd, Draw::Part);
                    self.part = false;
                } else if self.live_dirty || self.live != self.drawn_live || self.sat.more.get() > sats::SOON {
                    self.draw_screen(lcd, Draw::Live);
                }
            }
            if self.hints_dirty {
                w::hint_bar(lcd, self.hints().pairs().all());
                self.hints_dirty = false;
            }
        }
        self.drawn_live = self.live;
        self.live_dirty = false;
        self.scan.paint = false;
        if let Some(t) = self.toast {
            if !self.toast_drawn {
                w::toast(lcd, t.head.as_bytes(), t.body.as_bytes(), false);
                self.toast_drawn = true;
            }
        }
        self.sb = Some(sb);
    }

    /// The next command for the radio side.
    pub fn pop_cmd(&mut self) -> Option<Cmd> {
        let c = self.cmds[0];
        if c.is_some() {
            self.cmds.copy_within(1.., 0);
            self.cmds[self.cmds.len() - 1] = None;
        }
        c
    }

    /// What the cable asks for whose code is on a page (two of them): the answer into `a`, and how long it is.
    pub(crate) fn by_cable(&mut self, ty: u8, p: &[u8], a: &mut link::Answer) -> usize {
        let w = link::is_write(ty);
        if !overlay::ready(self, Screen::Cable, w) {
            a[0] = self.no_page() as u8;
            return 1;
        }
        if w { self.cable_writes(ty, p, a) } else { self.cable_asks(ty, p, a) }
    }

    #[inline(always)]
    fn cable_asks(&mut self, ty: u8, p: &[u8], a: &mut link::Answer) -> usize {
        match Screen::Cable {
            Screen::Cable => link::asks(self, ty, p, a),
            _ => 0,
        }
    }

    #[inline(always)]
    fn cable_writes(&mut self, ty: u8, p: &[u8], a: &mut link::Answer) -> usize {
        match Screen::Cable {
            Screen::Cable => link::writes(self, ty, p, a),
            _ => 0,
        }
    }

    pub(crate) fn draw_screen(&self, lcd: &mut draw::AnyPanel<'_>, d: Draw) {
        let mut s = if self.picks() { Screen::QuickMsgs } else { self.cur().s };
        // a satellite's pass is two pages, not both in one pass of the main loop; what changes by itself is in the lower one
        let halves = s == Screen::SatPass && d == Draw::Live;
        if halves && !self.live_dirty && self.sat.more.get() != sats::AGAIN {
            self.sat.more.set(0);
            return self.draw_more(Work::SatFoot, lcd, d);
        }
        loop {
            if !overlay::ready(self, s, false) {
                return overlay::absent(self, lcd, d);
            }
            match s {
                Screen::Home => home::draw(self, lcd, d),
                Screen::Quick | Screen::More | Screen::Group(_) => menu::draw(self, lcd, d),
                Screen::Edit(it) => edit::draw(self, lcd, it, d),
                Screen::Entry => entry::draw(self, lcd, d),
                Screen::Zones => zonelist::draw(self, lcd, d),
                Screen::Channels(_) => chans::draw(self, lcd, d),
                Screen::Zone(z) => zones::draw(self, lcd, z, d),
                Screen::Confirm => zones::confirm_draw(self, lcd, d),
                Screen::Dtmf => dtmf::draw(self, lcd, d),
                Screen::DtmfMems => dtmf::list_draw(self, lcd, d),
                Screen::Events | Screen::Event => log::draw(self, lcd, d),
                Screen::Msgs => inbox::draw(self, lcd, d),
                Screen::Msg => chat::draw(self, lcd, d),
                Screen::Contacts | Screen::Sent => book::draw(self, lcd, d),
                Screen::Heard => heard::draw(self, lcd, d),
                Screen::Station => station::draw(self, lcd, d),
                Screen::Traffic => traffic::draw(self, lcd, d),
                Screen::Acars => acars::draw(self, lcd, d),
                Screen::AcarsMsg => acars::msg_draw(self, lcd, d),
                Screen::Scan | Screen::Hits => scan::draw(self, lcd, d),
                Screen::Ranges | Screen::Range(_) | Screen::Skips => ranges::draw(self, lcd, d),
                Screen::Status | Screen::About | Screen::KeyTest | Screen::Help => info::draw(self, lcd, d),
                Screen::Tones => tones::draw(self, lcd, d),
                Screen::Scope => scope::draw(self, lcd, d),
                Screen::ToneSearch => tsearch::draw(self, lcd, d),
                Screen::Fox => fox::draw(self, lcd, d),
                Screen::Hf => hfmode::draw(self, lcd, d),
                Screen::HfRecent => hfmode::low(self, lcd, d),
                Screen::ChEdit => chedit::draw(self, lcd, d),
                Screen::Text => text::draw(self, lcd, d),
                Screen::QuickMsgs => phrases::draw(self, lcd, d),
                Screen::Save => save::draw(self, lcd, d),
                Screen::Emergency => tx::draw_emergency(self, lcd, d),
                Screen::Counter => counter::draw(self, lcd, d),
                Screen::Permit => permit::draw(self, lcd, d),
                Screen::Pin(p) => pin::draw(self, lcd, p, d),
                Screen::Alert => alert::draw(self, lcd, d),
                Screen::Cable | Screen::Lists | Screen::Near => {}
                Screen::Tx => tx::draw(self, lcd, d),
                Screen::Crossband => xb::draw(self, lcd, d),
                Screen::Repeat => xbrun::draw(self, lcd, d),
                Screen::Sats => satui::list(self, lcd, d),
                Screen::SatPass => satui::pass(self, lcd, d),
                Screen::SatPoint => satui::point(self, lcd, d),
                Screen::SatOpts | Screen::SatAlarm => satui::opts(self, lcd, d),
                Screen::GpsPos => gpsui::pos(self, lcd, d),
                Screen::GpsSky => gpsui::sky(self, lcd, d),
                Screen::GoTo => gpsui::go(self, lcd, d),
                Screen::Waypoints => gpsui::list(self, lcd, d),
                Screen::WpOpts => gpsui::opts(self, lcd, d),
                Screen::GpsRx => gpsui::receiver(self, lcd, d),
                Screen::PosEntry => posentry::draw(self, lcd, d),
                Screen::Smart => smart::draw(self, lcd, d),
                Screen::AprsIn | Screen::AprsHeard | Screen::AprsTraffic | Screen::AprsOut | Screen::AprsBeacon | Screen::AprsTake | Screen::AprsKeep | Screen::AprsDo | Screen::AprsAsk | Screen::AprsDigi | Screen::StationTop => {}
            }
            // HF mode's screen is on two pages: what only its keys change is on the second, the recent frequencies'
            if s != Screen::Hf || d == Draw::Live {
                break;
            }
            s = Screen::HfRecent;
        }
        if s == Screen::Station && overlay::ready(self, Screen::StationTop, false) {
            // Screen::StationTop => heard::top( (for tools/pages.py: its arm)
            heard::top(self, lcd, d);
        }
        if halves {
            self.sat.more.set(self.sat.more.get().max(sats::LEFT));
        } else if s == Screen::SatPass {
            self.draw_more(Work::SatFoot, lcd, d);
        } else if s == Screen::Zones && d != Draw::Live {
            self.draw_more(Work::ZoneFoot, lcd, d);
        }
    }

    /// Work that is no screen's, its code on a page of the SPI flash all the same: `from` to work on, `to` for what comes of it
    /// and how long that is. None too when the page can't be had, or on the air. Never from a page itself.
    pub(crate) fn job(&mut self, j: Screen, from: &[u8], to: &mut [u8]) -> Option<usize> {
        if !overlay::ready(self, j, false) {
            return None;
        }
        match j {
            Screen::AprsIn => msgs::hear(self, from, to),
            Screen::AprsHeard => hear::hear(self, from, to),
            Screen::AprsTraffic => traffic::note(self, from, to),
            Screen::AprsOut => msgs::out(self, from, to),
            Screen::AprsBeacon => msgs::beacon(self, from, to),
            Screen::AprsTake => keep::take(self, from, to),
            Screen::AprsKeep => keep::give(self, from, to),
            Screen::AprsDo => opts::act(self, from, to),
            Screen::AprsAsk => ask::job(self, from, to),
            Screen::AprsDigi => digi::hear(self, from, to),
            Screen::QuickMsgs => phrases::records(self, from, to),
            _ => None,
        }
    }

    /// The part of a screen that is a page of its own.
    pub(crate) fn draw_more(&self, w: Work<'_>, lcd: &mut draw::AnyPanel<'_>, d: Draw) {
        if !overlay::ready_for(self, &w) {
            return;
        }
        match w {
            Work::SatFoot => satui::foot(self, lcd, d),
            Work::LowHome => lowhome::draw(self, lcd, d),
            Work::ZoneFoot => zonelist::preview(self, lcd),
            _ => {}
        }
    }

    fn status_bar(&self) -> StatusBar {
        let mut sb = StatusBar::default();
        sb.sat = self.sat_mark();
        sb.gps = self.gps_state().0;
        (sb.locked, sb.lock_ptt) = (self.locked(), self.lock == 3);
        // SBAR-16: TW and DW, and the zone watch's SCN, only where the watch matters (home, Status, Watch and scan's
        // settings): elsewhere they took the screen's name its room. No SCN while APRS mode has the zones waiting
        let here = matches!(self.cur().s, Screen::Home | Screen::Status | Screen::Group(1));
        sb.scan = self.scan.on || here && self.watch() == WATCH_ZONES && self.holder().is_none();
        sb.watch = match self.watch() {
            2 | WATCH_ZONES if here => 3,
            1 if here => 2,
            _ => 0,
        };
        // SBAR-2: the time once Console has set it, the callsign until then
        sb.clock = self.clock();
        sb.h12 = self.set.clock == 1;
        let call = self.set.callsign.as_bytes();
        sb.call = Buf::from(&call[..call.len().min(6)]);
        let p = self.live.battery_pct;
        // SBAR-9: Ferrite's bars and colours from its gauge's percentage and warning
        sb.battery = ferrite_core::battery::bars(p);
        sb.battery_pct = p;
        sb.battery_tier = ferrite_core::battery::tier(p, self.live.battery_low);
        sb.battery_low = self.live.battery_low;
        sb.battery_cutoff = self.live.battery_cutoff;
        sb.inbox = self.msgs.unread.saturating_add(self.pager.unread.min(255) as u8); // DEC-22
        sb.battery_settling = self.live.battery_settling;
        if DRY {
            sb.dry = true;
        }
        sb.lpm = self.low_power(); // SBAR-24
        let name = self.title();
        // SBAR-5: beside the marks Ferrite's bar has a name whole, in its own short form, or not at all; of our longer ones
        // ("APRS mode") it knows none, and with a message unread the screen would have no name: ours keep their first words
        let mark = |on: bool, w: i32| if on { w } else { 0 };
        let marks = mark(sb.locked, 19) + mark(sb.scan, 26) + mark(sb.watch >= 2, 19) + mark(sb.inbox > 0, 26) + mark(sb.inbox > 9, 7);
        let room = (88 - marks).min(10 * BODY_ADV);
        let short = w::squeeze_name(name, room);
        sb.name = Buf::from(if short.is_empty() { w::fit_name(name, &BODY, room) } else { short });
        sb
    }

    /// The status bar's title: the screen's name, or an open pass's satellite.
    pub(crate) fn title(&self) -> &[u8] {
        if self.sat.on_pass && matches!(self.cur().s, Screen::SatPass | Screen::SatPoint | Screen::SatOpts | Screen::SatAlarm) {
            return self.sat.name.as_bytes();
        }
        self.name().as_bytes()
    }

    pub(crate) fn name(&self) -> &'static str {
        let l = match self.cur().s {
            Screen::Home | Screen::Cable => const { word("") },
            Screen::Quick => const { word("Quick") },
            Screen::More => const { word("More") },
            Screen::Group(g) => return menu::group_short(g),
            Screen::Edit(it) => return labels::name(it),
            Screen::Entry => const { word("Freq") },
            Screen::Zones => const { word("Zones") },
            Screen::Channels(_) => const { word("Channels") },
            Screen::Zone(_) => const { word("Zone") },
            Screen::Confirm if matches!(self.ask, zones::Ask::Reset(_)) => const { word("Reset") },
            Screen::Confirm => const { word("Delete") },
            Screen::Dtmf => const { word("DTMF") },
            Screen::DtmfMems => const { word("DTMF mem") },
            Screen::Msgs => const { word("Messages") },
            Screen::Msg => const { word("Message") },
            Screen::Contacts => const { word("Contacts") },
            Screen::Sent => const { word("Sent") },
            Screen::Heard => const { word("Heard") },
            Screen::Station => const { word("APRS") },
            Screen::Acars | Screen::AcarsMsg => const { word("ACARS") },
            Screen::Events if self.log_src == log::PAGES => const { word("Pages") },
            Screen::Traffic => const { word("Traffic") },
            Screen::Events => const { word("Events") },
            Screen::Event => const { word("Event") },
            Screen::Scan => const { word("Scan") },
            Screen::Hits => const { word("Hits") },
            Screen::Ranges => const { word("Ranges") },
            Screen::Range(_) => const { word("Range") },
            Screen::Skips => const { word("Skips") },
            Screen::Lists | Screen::Near => const { word("Local") },
            Screen::Status => const { word("Status") },
            Screen::About => const { word("About") },
            Screen::KeyTest => const { word("Key test") },
            Screen::Help => const { word("Keys") },
            Screen::Tones => const { word("Tones") },
            Screen::Counter => const { word("Counter") },
            Screen::Emergency => const { word("Distress") },
            Screen::Scope => const { word("Scope") },
            Screen::ToneSearch => const { word("Search") },
            Screen::Fox => const { word("Fox hunt") },
            Screen::Hf => const { word("HF") },
            Screen::HfRecent => const { word("HF recent") },
            Screen::ChEdit => const { word("Edit") },
            Screen::Text => const { word("Text") },
            Screen::QuickMsgs => const { word("Quick") },
            Screen::Save if self.save.repeater => const { word("Repeater") },
            Screen::Save => const { word("Save") },
            Screen::Tx => const { word("TX") },
            Screen::PosEntry => const { word("Position") },
            Screen::Smart => const { word("Smart") },
            Screen::AprsIn | Screen::AprsHeard | Screen::AprsTraffic | Screen::AprsOut | Screen::AprsBeacon | Screen::AprsTake | Screen::AprsKeep | Screen::AprsDo | Screen::AprsAsk | Screen::AprsDigi | Screen::StationTop => const { word("") },
            Screen::Crossband | Screen::Repeat => const { word("Repeater") },
            Screen::Sats | Screen::SatPass | Screen::SatPoint | Screen::SatOpts | Screen::SatAlarm => const { word("Passes") },
            Screen::GpsPos => const { word("GPS") },
            Screen::GpsSky => const { word("Sky") },
            Screen::Waypoints => const { word("Waypoint") },
            Screen::GoTo => const { word("Go to") },
            Screen::WpOpts => const { word("Options") },
            Screen::GpsRx => const { word("Receiver") },
            Screen::Permit => const { word("Permit") },
            Screen::Pin(_) => const { word("PIN") },
            Screen::Alert => const { word("Alert") },
        };
        l.get()
    }

    /// The hint bar: at most three key + label pairs (Ferrite's KEY-9), the RT-880's own key names.
    pub(crate) fn hints(&self) -> Hints {
        match self.cur().s {
            Screen::Home => {
                // KEY-9: the slot key (EXIT, as the RM-08's), the middle pair (# Pause with a watched slot
                // receiving, else MENU Quick), the arrows
                let ch = self.slots[self.active as usize].chan.is_some();
                match (home::hint_mid(self), ch) {
                    // BCR-25: the seek, on a broadcast's VFO
                    (3, _) => const { Hints::of(&[("\x18\x19", "Direction"), ("SIDE2", "Stop")]) },
                    (4, _) => const { Hints::of(&[("EXIT", "Slot"), ("SIDE2", "Seek"), ("\x18\x19", "Seek")]) },
                    (5, _) => const { Hints::of(&[("EXIT", "Slot"), ("MENU", "Quick"), ("SIDE2", "Seek")]) },
                    (6, _) => const { Hints::of(&[("EXIT", "Scan"), ("SIDE2", "Stop"), ("*", "Skip")]) },
                    (1, true) => const { Hints::of(&[("EXIT", "Slot"), ("#", "Pause"), ("\x18\x19", "Channel")]) },
                    (1, false) => const { Hints::of(&[("EXIT", "Slot"), ("#", "Pause"), ("\x18\x19", "Tune")]) },
                    (2, true) => const { Hints::of(&[("EXIT", "Slot"), ("#", "Watch on"), ("\x18\x19", "Channel")]) },
                    (2, false) => const { Hints::of(&[("EXIT", "Slot"), ("#", "Watch on"), ("\x18\x19", "Tune")]) },
                    (_, true) => const { Hints::of(&[("EXIT", "Slot"), ("MENU", "Quick"), ("\x18\x19", "Channel")]) },
                    (_, false) => const { Hints::of(&[("EXIT", "Slot"), ("MENU", "Quick"), ("\x18\x19", "Tune")]) },
                }
            }
            Screen::Quick | Screen::More | Screen::Group(_) => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Open"), ("EXIT", "Back")]) },
            Screen::Zones => const { Hints::of(&[("MENU", "Open"), ("Hold MENU", "Edit"), ("#", "New")]) },
            Screen::Channels(_) => const { Hints::of(&[("MENU", "Tune"), ("#", "Skip"), ("*", "Delete")]) },
            Screen::Range(_) if self.cur().sel < 3 => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Type"), ("EXIT", "Done")]) },
            Screen::Range(_) => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Next"), ("EXIT", "Done")]) },
            Screen::Ranges => const { Hints::of(&[("MENU", "Edit"), ("SIDE2", "Scan"), ("#", "New")]) },
            Screen::Skips => const { Hints::of(&[("MENU", "Unskip"), ("#", "Clear"), ("EXIT", "Back")]) },
            Screen::Zone(_) if self.cur().sel == 0 => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Type"), ("EXIT", "Back")]) },
            Screen::Zone(_) => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Next"), ("#", "Reset")]) },
            Screen::Confirm if matches!(self.ask, zones::Ask::Log | zones::Ask::Skips) => const { Hints::of(&[("MENU", "Clear"), ("EXIT", "Cancel")]) },
            Screen::Confirm if self.ask == zones::Ask::Reset(false) => const { Hints::of(&[("MENU", "Next"), ("EXIT", "Cancel")]) },
            Screen::Confirm if self.ask == zones::Ask::Reset(true) => const { Hints::of(&[("#", "Hold"), ("EXIT", "Cancel")]) },
            Screen::Confirm => const { Hints::of(&[("MENU", "Delete"), ("EXIT", "Cancel")]) },
            Screen::Pin(_) => const { Hints::of(&[("MENU", "Done"), ("EXIT", "Delete")]) },
            Screen::Edit(Item::Clock) => const { Hints::of(&[("#", "Type"), ("MENU", "Keep"), ("EXIT", "Undo")]) },
            Screen::Edit(_) => const { Hints::of(&[("\x18\x19", "Change"), ("MENU", "Keep"), ("EXIT", "Undo")]) },
            Screen::Entry if self.entry_for == entry::For::Number => const { Hints::of(&[("*", "Freq"), ("MENU", "Go"), ("EXIT", "Delete")]) },
            Screen::Entry if self.entry_for == entry::For::Capcode => const { Hints::of(&[("0-9*#", "Type"), ("MENU", "Keep"), ("EXIT", "Delete")]) },
            Screen::Entry if matches!(self.entry_for, entry::For::Offset(_)) => const { Hints::of(&[("\x18\x19", "+/-"), ("MENU", "Go"), ("EXIT", "Delete")]) },
            Screen::Entry => const { Hints::of(&[("*", "Point"), ("MENU", "Go"), ("EXIT", "Delete")]) },
            Screen::Dtmf => const { Hints::of(&[("0-9*#", "Type"), ("MENU", "Send"), ("EXIT", "Delete")]) },
            Screen::DtmfMems => const { Hints::of(&[("MENU", "Open"), ("#", "Name"), ("*", "Clear")]) },
            Screen::Msgs if !TRANSMITS => const { Hints::of(&[("MENU", "Open"), ("Hold MENU", "More"), ("EXIT", "Back")]) },
            Screen::Msg if !TRANSMITS => const { Hints::of(&[("\x18\x19", "Next"), ("EXIT", "Close")]) },
            Screen::Msgs => const { Hints::of(&[("MENU", "Open"), ("#", "New"), ("Hold MENU", "More")]) },
            Screen::Contacts => const { Hints::of(&[("MENU", "Msg"), ("#", "New"), ("Hold MENU", "More")]) },
            Screen::Sent => const { Hints::of(&[("\x18\x19", "Move"), ("EXIT", "Back")]) },
            Screen::Msg if self.depth == 2 => const { Hints::of(&[("MENU", "Reply"), ("Hold MENU", "Inbox")]) },
            Screen::Msg => const { Hints::of(&[("MENU", "Reply"), ("\x18\x19", "Next"), ("EXIT", "List")]) },
            Screen::Traffic => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Open"), ("EXIT", "Back")]) },
            Screen::Heard => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Open"), ("Hold MENU", "More")]) },
            Screen::Station => const { Hints::of(&[("MENU", "Msg"), ("\x18\x19", "Next"), ("Hold MENU", "More")]) },
            Screen::Acars if self.acars.scan => const { Hints::of(&[("MENU", "Open"), ("#", "Freq"), ("SIDE2", "Stop")]) },
            Screen::Acars => const { Hints::of(&[("MENU", "Open"), ("#", "Freq"), ("SIDE2", "Scan")]) },
            Screen::AcarsMsg => const { Hints::of(&[("\x18\x19", "Next"), ("EXIT", "List")]) },
            Screen::Events => const { Hints::of(&[("MENU", "Open"), ("*", "Clear"), ("SIDE2", "Source")]) },
            Screen::Event => const { Hints::of(&[("\x18\x19", "Next"), ("#", "Go"), ("EXIT", "List")]) },
            Screen::Scan => match (self.scan.hit, self.scan.chans) {
                (true, true) => const { Hints::of(&[("*", "Skip"), ("#", "Skip always"), ("\x18\x19", "Go on")]) },
                (true, false) => const { Hints::of(&[("*", "Skip"), ("\x18\x19", "Go on"), ("SIDE2", "Stop")]) },
                (_, true) => const { Hints::of(&[("0-9", "Zones"), ("MENU", "Hits"), ("SIDE2", "Stop")]) },
                _ => const { Hints::of(&[("\x18\x19", "Direction"), ("MENU", "Hits"), ("SIDE2", "Stop")]) },
            },
            Screen::Hits => const { Hints::of(&[("MENU", "Tune"), ("Hold 9", "Save"), ("EXIT", "Back")]) },
            Screen::Status | Screen::About | Screen::Help => const { Hints::of(&[("\x18\x19", "Move"), ("EXIT", "Back")]) },
            // TONE-2.1 on the RT-880's keys: * the mode (Ferrite's ◀▶), SIDE2 + ▲▼ the value (its knob)
            Screen::Tones => const { Hints::of(&[("\x18\x19", "RX/TX"), ("*", "Mode"), ("MENU", "Keep")]) },
            Screen::Emergency => const { Hints::of(&[("PTT", "Transmit"), ("EXIT", "Cancel")]) },
            Screen::Lists | Screen::Near => const { Hints::of(&[]) },
            Screen::ChEdit => match self.ched.cell {
                1 | 2 | chedit::OFFSET => const { Hints::of(&[("\x18\x19", "Pick"), ("MENU", "Type"), ("EXIT", "Done")]) },
                _ if self.ched.undo.is_some() => const { Hints::of(&[("\x18\x19", "Pick"), ("*", "Undo"), ("EXIT", "Done")]) },
                _ => const { Hints::of(&[("\x18\x19", "Pick"), ("MENU", "Next"), ("EXIT", "Done")]) },
            },
            Screen::QuickMsgs => const { Hints::of(&[("MENU", "Edit"), ("#", "Factory"), ("EXIT", "Back")]) },
            Screen::Text if self.picks() => const { Hints::of(&[("\x18\x19", "Pick"), ("MENU", "Insert"), ("*", "Write")]) },
            Screen::Text if self.text_st.to == text::TextFor::MsgText => const { Hints::of(&[("#", "Case"), ("MENU", "Send"), ("EXIT", "Delete")]) },
            Screen::Text => match (self.text_st.next(), self.text.is_empty()) {
                (1, false) => const { Hints::of(&[("#", "abc"), ("MENU", "Keep"), ("EXIT", "Delete")]) },
                (2, false) => const { Hints::of(&[("#", "123"), ("MENU", "Keep"), ("EXIT", "Delete")]) },
                (3, false) => const { Hints::of(&[("#", "Sym"), ("MENU", "Keep"), ("EXIT", "Delete")]) },
                (_, false) => const { Hints::of(&[("#", "ABC"), ("MENU", "Keep"), ("EXIT", "Delete")]) },
                (1, true) => const { Hints::of(&[("#", "abc"), ("MENU", "Keep"), ("EXIT", "Back")]) },
                (2, true) => const { Hints::of(&[("#", "123"), ("MENU", "Keep"), ("EXIT", "Back")]) },
                (3, true) => const { Hints::of(&[("#", "Sym"), ("MENU", "Keep"), ("EXIT", "Back")]) },
                _ => const { Hints::of(&[("#", "ABC"), ("MENU", "Keep"), ("EXIT", "Back")]) },
            },
            Screen::Save if self.save.types() => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Type"), ("EXIT", "Cancel")]) },
            Screen::Save => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Save"), ("EXIT", "Cancel")]) },
            Screen::Hf if self.hf.typing() => const { Hints::of(&[("*", "Point"), ("MENU", "Go"), ("EXIT", "Cancel")]) },
            Screen::Hf => const { Hints::of(&[("MENU", "Memory"), ("Hold MENU", "More")]) },
            Screen::HfRecent => const { Hints::of(&[("MENU", "Tune"), ("#", "Clear"), ("EXIT", "Back")]) },
            Screen::Fox => const { Hints::of(&[("\x18\x19", "Length"), ("1", "Reset"), ("2", "Peak")]) },
            Screen::ToneSearch => {
                let ch = self.slots[self.active as usize].chan.is_some();
                let found = self.tsearch.hits[0].tone != 0;
                match (self.tsearch.ask_tx, ch, found) {
                    (true, true, _) => const { Hints::of(&[("MENU", "TX too"), ("#", "Save"), ("EXIT", "RX only")]) },
                    (true, false, _) => const { Hints::of(&[("MENU", "TX too"), ("EXIT", "RX only")]) },
                    (false, true, true) => const { Hints::of(&[("MENU", "Apply"), ("#", "Save"), ("EXIT", "Cancel")]) },
                    (false, false, true) => const { Hints::of(&[("MENU", "Apply"), ("EXIT", "Cancel")]) },
                    _ => const { Hints::of(&[("EXIT", "Cancel")]) },
                }
            }
            Screen::Scope => match self.scope.listen {
                0 => const { Hints::of(&[("\x18\x19", "Marker"), ("SIDE1", "Listen"), ("MENU", "Go")]) },
                1 => const { Hints::of(&[("PTT", "Talk"), ("SIDE1", "Stop"), ("MENU", "Go")]) },
                2 => const { Hints::of(&[("PTT", "Talk"), ("SIDE2", "Stop"), ("MENU", "Go")]) },
                _ => const { Hints::of(&[("PTT", "Talk"), ("EXIT", "Stop"), ("MENU", "Go")]) },
            },
            Screen::Counter if self.counter.hold => const { Hints::of(&[("MENU", "To VFO"), ("#", "Release"), ("EXIT", "Back")]) },
            Screen::Counter => const { Hints::of(&[("MENU", "To VFO"), ("#", "Hold"), ("EXIT", "Back")]) },
            Screen::KeyTest | Screen::Cable => const { Hints::of(&[("Hold EXIT", "Back")]) },
            Screen::Alert => const { Hints::of(&[("MENU", "Silence"), ("EXIT", "Close")]) },
            Screen::Permit => const { Hints::of(&[("\x18\x19", "Step"), ("MENU", "Hear"), ("#", "On/off")]) },
            Screen::Tx => const { Hints::of(&[("PTT", "Release to stop")]) },
            Screen::Smart => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Change"), ("EXIT", "Back")]) },
            Screen::PosEntry => match self.pos.row() {
                0 => const { Hints::of(&[("0-9", "Type"), ("*", "N/S"), ("MENU", "Save")]) },
                1 => const { Hints::of(&[("0-9", "Type"), ("*", "E/W"), ("MENU", "Save")]) },
                2 => const { Hints::of(&[("0-9", "Type"), ("*", "+/-"), ("MENU", "Save")]) },
                _ => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Type"), ("#", "Clear")]) },
            },
            Screen::AprsIn | Screen::AprsHeard | Screen::AprsTraffic | Screen::AprsOut | Screen::AprsBeacon | Screen::AprsTake | Screen::AprsKeep | Screen::AprsDo | Screen::AprsAsk | Screen::AprsDigi | Screen::StationTop => const { Hints::of(&[]) },
            Screen::Crossband => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Change"), ("#", "Start")]) },
            Screen::Repeat => const { Hints::of(&[("Any key", "Stop"), ("SIDE1", "Listen")]) },
            Screen::Sats if self.sat.only_list != 0 => const { Hints::of(&[("MENU", "Open"), ("*", "Satellite"), ("EXIT", "All")]) },
            Screen::Sats => const { Hints::of(&[("MENU", "Open"), ("#", "Alarm"), ("*", "Satellite")]) },
            Screen::SatPass if !self.sat.cur.up(self.sat.sec) => const { Hints::of(&[("1-5", "Mode"), ("#", "Alarm"), ("EXIT", "Back")]) },
            Screen::SatPass if SAT_TX_ENABLED => const { Hints::of(&[("PTT", "Talk"), ("\x18\x19", "Trim"), ("1-5", "Mode")]) },
            Screen::SatPass => const { Hints::of(&[("\x18\x19", "Trim"), ("1-5", "Mode"), ("0", "Point")]) },
            Screen::SatPoint if SAT_TX_ENABLED => const { Hints::of(&[("PTT", "Talk"), ("0", "Plot"), ("EXIT", "Back")]) },
            Screen::SatPoint => const { Hints::of(&[("0", "Plot"), ("#", "Alarm"), ("EXIT", "Back")]) },
            Screen::SatOpts if self.cur().sel == 4 => const { Hints::of(&[("MENU", "Reset"), ("EXIT", "Back")]) },
            Screen::SatOpts => const { Hints::of(&[("MENU", "Change"), ("EXIT", "Back")]) },
            Screen::SatAlarm => const { Hints::of(&[("MENU", "Set"), ("\x18\x19", "Move"), ("EXIT", "Cancel")]) },
            Screen::GpsPos | Screen::GpsSky => const { Hints::of(&[("MENU", "Next"), ("#", "Mark"), ("EXIT", "Back")]) },
            Screen::Waypoints => const { Hints::of(&[("MENU", "Go"), ("#", "Mark"), ("EXIT", "Back")]) },
            Screen::GoTo => const { Hints::of(&[("\x18\x19", "Next"), ("#", "Mark"), ("EXIT", "List")]) },
            Screen::WpOpts => const { Hints::of(&[("\x18\x19", "Move"), ("MENU", "Pick"), ("EXIT", "Back")]) },
            Screen::GpsRx => const { Hints::of(&[("#", "Next"), ("EXIT", "Back")]) },
        }
    }

    pub(crate) fn cur(&self) -> Nav {
        self.nav[self.depth - 1]
    }

    pub(crate) fn go(&mut self, s: Screen) {
        // PIN-5: channel-only mode has no menu and no editing
        if (matches!(s, Screen::Quick | Screen::More | Screen::Edit(_) | Screen::ChEdit | Screen::Save | Screen::Zone(_)) || s == Screen::Entry && !matches!(self.entry_for, entry::For::Number | entry::For::Scope)) && self.chan_only() {
            return;
        }
        if matches!(s, Screen::Scope | Screen::Counter | Screen::ToneSearch | Screen::Crossband | Screen::Sats | Screen::SatPass) && self.low_refuse() {
            return;
        }
        if self.depth < DEPTH {
            self.depth += 1;
        }
        self.nav[self.depth - 1] = Nav { s, sel: 0, top: 0 };
        if s == Screen::Events {
            self.log_src = 0;
        }
        self.acars.scan &= s != Screen::Acars; // ACARS-12: it ended with the screen
        self.toast = None;
        self.full = true;
    }

    pub(crate) fn back(&mut self) {
        if self.depth > 1 {
            self.depth -= 1;
        }
        self.full = true;
    }

    pub(crate) fn home(&mut self) {
        self.depth = 1 + self.guarded() as usize;
        self.full = true;
    }

    /// The PIN of the start isn't given yet (PIN-1).
    pub(crate) fn guarded(&self) -> bool {
        self.depth > 1 && self.nav[1].s == Screen::Pin(pin::POWER_ON)
    }

    /// The start's last step but the startup screen: the PIN, when one is asked for at power on. Not without the page it is on.
    pub fn power_on(&mut self) {
        let s = Screen::Pin(pin::POWER_ON);
        if self.set.pin_len > 0 && self.set.pin_mode > 0 && overlay::ready(self, s, true) {
            pin::open(self, pin::POWER_ON);
        }
    }

    /// PIN-5: in channel-only mode this is refused, and said.
    pub(crate) fn chan_only(&mut self) -> bool {
        if self.set.chan_only {
            self.note("Channel-only", "hold # to leave");
        }
        self.set.chan_only
    }

    pub(crate) fn move_sel(&mut self, n: usize, d: i32) {
        if n == 0 {
            return;
        }
        let nav = &mut self.nav[self.depth - 1];
        nav.sel = (nav.sel as i32 + d).rem_euclid(n as i32) as u16;
        nav.keep_visible();
        self.part = true;
    }

    pub(crate) fn set_sel(&mut self, i: usize) {
        let nav = &mut self.nav[self.depth - 1];
        nav.sel = i as u16;
        nav.keep_visible();
        self.part = true;
    }

    pub(crate) fn push(&mut self, c: Cmd) {
        match self.cmds.iter_mut().find(|c| c.is_none()) {
            Some(slot) => *slot = Some(c),
            None => {
                // full (Console's knob turns 20 steps at once): the oldest goes that isn't PTT's
                let n = self.cmds.len();
                let i = self.cmds.iter().position(|c| matches!(c, Some(Cmd::Beep | Cmd::Sound(_) | Cmd::Tune { .. } | Cmd::Scan(_)))).unwrap_or(n - 1);
                self.cmds.copy_within(i + 1.., i);
                self.cmds[n - 1] = Some(c);
            }
        }
    }

    /// Why a setting does nothing on the active slot as it is (Ferrite's `greyed`, with what the SI4732 lacks: no squelch,
    /// tones or transmitter): its row is greyed, and opening it says this.
    pub(crate) fn greyed(&self, it: Item) -> Option<&'static str> {
        let s = &self.slots[self.active as usize];
        match it {
            Item::Step if s.chan.is_some() => Some("VFO only"), // VFO-8
            Item::Squelch | Item::Tones | Item::Offset | Item::Power if si_receives(s.f, s.mode) => Some(if s.mode == 6 { "not on broadcast FM" } else { "not on HF" }),
            Item::Power if chedit::rx_only(self) => Some("this channel is RX only"), // CHAN-4
            Item::Power if matches!(s.mode, 2 | 7) => Some("AM has no transmitter"),
            Item::Color if self.vals[Item::Theme as usize] != ferrite_ui::theme::COLOR => Some("Colour theme only"), // DISP-18.3
            Item::DimOff if !self.set.dim => Some("Dim is off"),
            Item::CwId if self.call().is_empty() => Some("set a callsign first"), // VOX-10
            // (0 6 1 alone can bring a receiver back that was never listened for)
            Item::Gps if !self.gps.seen && self.set.gps == ferrite_app::settings::GPS_OFF => None,
            Item::Gps | Item::GpsRxTx | Item::ArrivalTone if !self.gps.seen => Some(menu::NO_GPS),
            _ => None,
        }
    }

    /// Whether `it` does nothing here, said.
    pub(crate) fn refused(&mut self, it: Item) -> bool {
        let why = self.greyed(it);
        if let Some(why) = why {
            self.note(labels::name(it), why);
        }
        why.is_some()
    }

    /// A toast in the hint bar's place (Ferrite's HOME-9).
    pub(crate) fn note(&mut self, head: &str, body: &str) {
        self.note_buf(head, body.as_bytes());
    }

    pub(crate) fn note_buf(&mut self, head: &str, body: &[u8]) {
        self.toast = Some(Note { head: Buf::from(head.as_bytes()), body: Buf::from(body), until: self.now.wrapping_add(TOAST_MS) });
        self.toast_drawn = false;
    }

    /// DEC-7: what a decoder heard, as a toast while Popups (0 4 4) is on.
    pub(crate) fn notify_decode(&mut self, head: &[u8], body: &[u8]) {
        if self.set.popups {
            self.toast = Some(Note { head: Buf::from(head), body: Buf::from(body), until: self.now.wrapping_add(3000) });
            self.toast_drawn = false;
        }
    }

    /// A popup in the middle of the screen (Ferrite's HOME-8).
    pub(crate) fn pop(&mut self, head: &str, body: &str) {
        self.pop_bytes(head.as_bytes(), body.as_bytes());
    }

    pub(crate) fn pop_bytes(&mut self, head: &[u8], body: &[u8]) {
        self.popup = Some(Note { head: Buf::from(head), body: Buf::from(body), until: self.now.wrapping_add(POPUP_MS) });
        self.full = true;
    }

    pub fn get(&self, it: Item) -> u8 {
        let s = &self.slots[self.active as usize];
        match it {
            Item::Squelch => s.sq,
            Item::Power => s.power,
            Item::Mode => MODE_IDS.iter().position(|&m| m == s.mode).unwrap_or(0) as u8,
            Item::Tones => TONE_IDS.iter().position(|&t| t == s.tone).unwrap_or(0) as u8,
            Item::Offset if s.split => SPLIT,
            Item::Offset => OFFSET_IDS.iter().position(|&o| o == s.offset).unwrap_or(0) as u8,
            Item::Step => s.step_now(),
            // in the settings record alone (one of its own that isn't a choice here: the default)
            _ if it as usize >= ITEMS => acfg::get(self, it).or(Some(self.from_set(it)).filter(|&v| in_range(it, v))).unwrap_or(it.default()),
            _ => self.vals[it as usize],
        }
    }

    /// One of the active slot's values back exactly as it was in `o` (the editor's EXIT).
    pub(crate) fn unput(&mut self, it: Item, o: Slot) {
        let a = self.active as usize;
        let back = |s: &mut Slot| match it {
            Item::Mode => (s.mode, s.step) = (o.mode, o.step),
            Item::Tones => (s.tone, s.rx_tone) = (o.tone, o.rx_tone),
            Item::Offset => (s.offset, s.split) = (o.offset, o.split),
            _ => {}
        };
        back(&mut self.slots[a]);
        if self.scan.on {
            back(&mut self.scan.from);
        }
        if it == Item::Mode {
            let s = self.slots[a];
            self.push(Cmd::Tune { slot: a as u8, f: s.f, mode: s.mode });
        }
    }

    pub(crate) fn put(&mut self, it: Item, v: u8) {
        let a = self.active as usize;
        match it {
            Item::Squelch => {
                self.slots[a].sq = v;
                if !chans::has_sq(self, a) {
                    self.own_sq[a] = v;
                }
            }
            Item::Power => self.slots[a].power = v,
            Item::Mode => {
                let (was, m) = (self.slots[a].mode, MODE_IDS[v as usize % MODE_IDS.len()]);
                self.slots[a].mode = m;
                // into SSB from another mode: its 100 Hz step, as Ferrite's HF mode
                if hf::is_ssb(m) && !hf::is_ssb(was) {
                    self.slots[a].step = self.slots[a].first_step();
                }
            }
            Item::Tones => {
                // one Tones item, both ways (as Ferrite's VFO Tones)
                let t = TONE_IDS[v as usize % TONE_IDS.len()];
                self.slots[a].tone = t;
                self.slots[a].rx_tone = t;
            }
            // Split: as it was until its frequency is typed
            Item::Offset => (self.slots[a].offset, self.slots[a].split) = OFFSET_IDS.get(v as usize).map_or((self.edit_slot.offset, self.edit_slot.split), |&o| (o, false)),
            Item::Step => self.slots[a].step = v,
            _ if acfg::put(self, it, v) => {}
            _ if it as usize >= ITEMS => self.dirty = true, // (in the settings record alone)
            _ => {
                if it == Item::Watch && self.vals[it as usize] != 0 {
                    self.watch_on = self.vals[it as usize];
                }
                self.vals[it as usize] = v;
                self.dirty = true;
            }
        }
        // SCAN-6: what is set during a scan stays when the slot goes back to where the scan started
        if self.scan.on {
            let s = self.slots[a];
            let from = &mut self.scan.from;
            match it {
                Item::Squelch => from.sq = s.sq,
                Item::Power => from.power = s.power,
                Item::Mode => from.mode = s.mode,
                Item::Tones => (from.tone, from.rx_tone) = (s.tone, s.rx_tone),
                Item::Offset => (from.offset, from.split) = (s.offset, s.split),
                Item::Step => from.step = s.step,
                _ => {}
            }
        }
        self.to_set(it, v);
        if matches!(it, Item::Theme | Item::Color) {
            self.show_theme();
        }
        if it == Item::MutePackets && self.msgs.own.is_some() && self.holder().is_some() {
            self.mute = self.mute & !(1 << msgs::C) | v << msgs::C;
        }
        if it == Item::Mode {
            let s = self.slots[a];
            self.push(Cmd::Tune { slot: a as u8, f: s.f, mode: s.mode });
        }
    }
}
