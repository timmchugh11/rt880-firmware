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
        "0.92"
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
pub mod aprs;
pub mod packet;
pub mod report;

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
pub mod listen;
pub mod naps;
mod over;
pub mod ssb;
pub mod store;

mod chans;
mod draw;
mod dtmf;
mod edit;
mod entry;
mod heard;
mod home;
mod info;
mod layouts;
mod lights;
mod log;
mod menu;
mod msgs;
/// Slot C, which APRS mode takes.
pub const APRS_SLOT: usize = msgs::C;
pub(crate) mod readback;
mod scan;
mod tones;
pub mod counter;
mod scope;
mod tsearch;
mod forms;
mod hello;
mod text;
mod chedit;
mod zones;
mod save;
mod tx;
pub mod bkchip;
pub mod zwatch;

use draw::Draw;
use ferrite_ui::fonts::SBAR_H;
use ferrite_ui::gfx::{Gfx, BG};
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets::{self as w, StatusBar};
/// linktest's check against Ferrite's own lists: a menu's rows (a group's number, 74 for MENU 0 7 4; 0 is Quick), each
/// its name and whether it is greyed for good.
pub fn menu_rows(g: u8) -> impl Iterator<Item = (&'static str, bool)> {
    menu::entries(if g == 0 { Screen::Quick } else { Screen::Group(g) }).iter().map(|e| (e.name, matches!(e.act, menu::Act::Grey)))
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
use model::*;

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
    Scan,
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
    /// MENU 8 on a channel: the channel editor (EDIT-2).
    ChEdit,
    /// Text entry (KEY-12).
    Text,
    /// MENU 8 on a VFO: save as a channel (VFO-9).
    Save,
    Tx,
}

#[derive(Clone, Copy)]
pub(crate) struct Nav {
    pub s: Screen,
    /// (u16: All can hold 1000 channels)
    pub sel: u16,
    pub top: u16,
}

/// `v` is one of item `it`'s values.
fn in_range(it: Item, v: u8) -> bool {
    match it.opts() {
        Opts::List(l) => (v as usize) < l.len(),
        Opts::Range(lo, hi) => (lo..=hi).contains(&v),
    }
}

/// The place of the value nearest `v` in a list (the first of two as near).
fn nearest(l: &[u8], v: u8) -> u8 {
    l.iter().enumerate().min_by_key(|(_, m)| m.abs_diff(v)).map_or(0, |(i, _)| i as u8)
}

/// Ferrite's settings record as firmware before v0.48 could leave it: a save of the slots blanked (0xFF) every 64 bytes
/// of it that began with a 0. These are never 255 in a good one.
fn settings_damaged(s: &ferrite_app::settings::Settings) -> bool {
    [s.lpm, s.scan_prio, s.spk_gain, s.keypad_light, s.leds, s.backlight, s.tone_level, s.msg_vol, s.menu_timeout, s.tail_phase, s.dtmf_ms]
        .contains(&0xFF)
}

/// A damaged record made good: Ferrite's defaults (Extend TX off: a blanked byte reads as on), with what could not
/// have been hit, or still reads as a value, kept.
fn settings_repaired(s: &ferrite_app::settings::Settings) -> ferrite_app::settings::Settings {
    let mut n = ferrite_app::settings::Settings::DEFAULT;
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
    /// The radio side: a radio chip isn't as a reset leaves it, whatever was tried (bkchip.rs). Nothing is transmitted.
    pub(crate) rf_bad: bool,
    /// APRS: what is owed and tried on the air, and the messages.
    pub(crate) aprs: aprs::Aprs,
    pub(crate) msgs: msgs::Msgs,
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
            depth, slots, vals, dtmf_mem, ask, cable, full, seek, set, watch_on, tones, scope, entry_for, text_st, text_drawn_mode, save,
            lights, own_sq, ssb, store.zone, scan.step, scan.up, scan.dwell, scan.prio, live.known, live.rssi, live.tx_why, live.dtmf_why,
            live.battery_pct, live.minutes, drawn_live.known, drawn_live.rssi, drawn_live.tx_why, drawn_live.dtmf_why, drawn_live.battery_pct,
            drawn_live.minutes;
            none aprs.acks, aprs.out, aprs.auto, msgs.own, keylog, cmds, down_on, sb, scan.look, zw.of, zw.back, ched.undo, ched.work, ched.zone, live.heard, live.tx_cal,
            drawn_live.heard, drawn_live.tx_cal,
        })
    }

    pub const fn new() -> Self {
        App {
            nav: [Nav { s: Screen::Home, sel: 0, top: 0 }; DEPTH],
            depth: 1,
            slots: [
                Slot { f: 14_550_000, mode: 0, sq: 4, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 4, chan: None },
                Slot { f: 14_570_000, mode: 1, sq: 3, power: 0, tone: 885, rx_tone: 885, offset: -60_000, split: false, reverse: false, step: 4, chan: Some(4) },
                Slot { f: 9_850_000, mode: 6, sq: 0, power: 0, tone: 0, rx_tone: 0, offset: 0, split: false, reverse: false, step: 6, chan: None },
            ],
            active: 0,
            vals: defaults(),
            entry: Buf::new(),
            dtmf: Buf::new(),
            dtmf_mem: dtmf::PLAIN,
            ask: zones::Ask::Zone(0),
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
            seek: fm::Seeking::NEW,
            sleep: fm::Sleep::NEW,
            tx_since: None,
            tx_shown: 0,
            keylog: [None; 5],
            cmds: [None; 8],
            from_cable: false,
            set: ferrite_app::settings::Settings::DEFAULT,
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
            rf_bad: false,
            aprs: aprs::Aprs::new(),
            msgs: msgs::Msgs::new(),
        }
    }

    /// LINK-65: the time set over the link, UTC seconds; and as it is now.
    pub(crate) fn set_clock(&mut self, utc: u32) {
        self.clock_set = Some((utc, self.now));
    }

    pub(crate) fn utc(&self) -> Option<u32> {
        self.clock_set.map(|(utc, at)| utc.wrapping_add(self.now.wrapping_sub(at) / 1000))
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
        for it in [Item::Bright, Item::Beep, Item::Tot, Item::BusyLock, Item::MicGain, Item::ScopeBars, Item::ScopeStep, Item::ScopeDwell, Item::ScopeTrig, Item::ScopeWf, Item::ScopeLine] {
            self.to_set(it, self.vals[it as usize]);
        }
    }

    /// Those from the record, when Console writes it: a time-out this radio's list doesn't have becomes the nearest
    /// shorter one, a scope's step or speed the nearest. The record then has every value as the radio uses it.
    pub(crate) fn vals_from_console(&mut self) {
        let s = &self.set;
        let tot = TOT_30S.iter().rposition(|&t| t <= s.tx_timeout).unwrap_or(0) as u8;
        self.take(&[
            (Item::Bright, s.brightness),
            (Item::Beep, s.key_beep as u8),
            (Item::Tot, tot),
            (Item::BusyLock, s.busy_default as u8),
            (Item::MicGain, s.mic_gain),
            (Item::ScopeBars, s.scope_bars),
            (Item::ScopeStep, nearest(&SCOPE_STEP_SET, s.scope_step)),
            (Item::ScopeDwell, nearest(&SCOPE_DWELL, s.scope_dwell)),
            (Item::ScopeTrig, s.scope_trig),
            (Item::ScopeWf, s.scope_wf as u8),
            (Item::ScopeLine, s.scope_line),
        ]);
        self.vals_from_set();
        for it in model::ALL {
            self.to_set(it, self.vals[it as usize]);
        }
    }

    /// These values, but the ones out of range: they stay as they are.
    fn take(&mut self, vals: &[(Item, u8)]) {
        for &(it, v) in vals {
            if in_range(it, v) {
                self.vals[it as usize] = v;
            }
        }
    }

    /// One value into Ferrite's record.
    fn to_set(&mut self, it: Item, v: u8) {
        let s = &mut self.set;
        match it {
            Item::Theme => s.theme = v,
            Item::Region => s.region = v,
            Item::ExtendTx => s.extend_tx = v == 1,
            Item::ScopeBars => s.scope_bars = v,
            Item::ScopeStep => s.scope_step = SCOPE_STEP_SET[v as usize % SCOPE_STEP_SET.len()],
            Item::ScopeDwell => s.scope_dwell = SCOPE_DWELL[v as usize % SCOPE_DWELL.len()],
            Item::ScopeTrig => s.scope_trig = v,
            Item::ScopeWf => s.scope_wf = v == 1,
            Item::ScopeLine => s.scope_line = v,
            Item::EndTone => s.end_tone = v,
            Item::TailMode => s.tail_mode = v,
            Item::TailPhase => s.tail_phase = v,
            Item::DtmfMs => s.dtmf_ms = DTMF_MS[v as usize % DTMF_MS.len()],
            Item::DtmfDelay => s.dtmf_delay = DTMF_DELAY[v as usize % DTMF_DELAY.len()],
            Item::Bright => s.brightness = v,
            Item::Beep => s.key_beep = v == 1,
            Item::Tot => s.tx_timeout = TOT_30S[v as usize % TOT_30S.len()],
            Item::BusyLock => s.busy_default = v == 1,
            Item::Resume => s.scan_resume = v + 1,
            Item::Priority => s.scan_prio = v,
            Item::AutoLock => s.auto_lock = v,
            Item::Light => s.backlight = v,
            Item::Wake => s.wake_on = v,
            Item::MenuTime => s.menu_timeout = v,
            Item::MicGain => s.mic_gain = v,
            Item::CwId => s.cw_id = v,
            Item::TxHpf => s.tx_hpf = v == 1,
            Item::Preemph => s.preemph = v == 1,
            Item::RxHpf => s.rx_hpf = v == 1,
            Item::PowerOn => s.pon = v,
            Item::BootScreen => s.boot_card = v == 1,
            Item::FmStep => s.fm_step = v,
            Item::FmSleep => s.fm_sleep = v,
            Item::Layout => s.layout = v,
            Item::Color => s.theme_color = v,
            Item::TxLight => s.tx_light = v == 1,
            Item::Dim => s.dim = v == 1,
            Item::DimOff => s.dim_off = v,
            Item::Clock => s.clock = v,
            Item::FmAgc => s.fm_agc = v,
            Item::FmMonitor => s.fm_monitor = v == 1,
            Item::AirFreq => s.air_freq = v == 1,
            Item::MeterDbm => s.smeter_dbm = v == 1,
            Item::ChShows => s.ch_display = v,
            // (Ferrite's one setting of five: the other modes aren't here)
            Item::AprsMode => s.aprs_mode = v == 1,
            _ => {}
        }
    }

    /// Ferrite's settings record into the values this prototype shows and uses (at a start, and when Console writes
    /// it): the theme, the region, Extend TX, the end tone, tail elimination, DTMF timing (the nearest this radio has),
    /// the screen's times and the auto lock. Out of range: kept.
    pub(crate) fn vals_from_set(&mut self) {
        let s = &self.set;
        let region = if s.region == 0 { 0xFF } else { s.region };
        self.take(&[
            (Item::Theme, s.theme),
            (Item::Region, region),
            (Item::ExtendTx, s.extend_tx as u8),
            (Item::EndTone, s.end_tone),
            (Item::TailMode, s.tail_mode),
            (Item::TailPhase, s.tail_phase),
            (Item::DtmfMs, nearest(&DTMF_MS, s.dtmf_ms)),
            (Item::DtmfDelay, nearest(&DTMF_DELAY, s.dtmf_delay)),
            // (a code Ferrite doesn't have is its 5 s, as Resume::from_code has it)
            (Item::Resume, if (1..=12).contains(&s.scan_resume) { s.scan_resume - 1 } else { 4 }),
            (Item::Priority, s.scan_prio),
            (Item::AutoLock, s.auto_lock),
            (Item::Light, s.backlight),
            (Item::Wake, s.wake_on),
            (Item::MenuTime, s.menu_timeout),
            (Item::FmStep, s.fm_step),
            (Item::FmSleep, s.fm_sleep),
            (Item::Layout, s.layout),
        ]);
    }

    /// The slots' state as stored: a version, the active slot, then 18 bytes a slot (frequency, mode, squelch,
    /// power, step (bit 7: a split), transmit and receive tones, shift or the split's frequency, channel or 0xFFFF).
    fn slots_bytes(&self) -> [u8; SLOTS_REC] {
        let mut b = [0u8; SLOTS_REC];
        (b[0], b[1]) = (SLOTS_VERSION, self.active);
        for (k, s) in self.slots.iter().enumerate() {
            // a scanning slot counts as where the scan started: its steps and hits aren't saved
            let s = if self.scan.on && k == self.active as usize { &self.scan.from } else { s };
            // nor what the zone watch has it on for now
            let s = self.zw.back[k].as_ref().unwrap_or(s);
            // nor slot C as the APRS slot
            let s = self.msgs.own.as_ref().filter(|_| k == msgs::C).unwrap_or(s);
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
            end_tone,
            tail_tx,
            tail_rx,
            tail_phase: self.vals[Item::TailPhase as usize],
            dtmf_ms: DTMF_MS[self.vals[Item::DtmfMs as usize] as usize % DTMF_MS.len()] as u16,
            dtmf_delay_ms: DTMF_DELAY[self.vals[Item::DtmfDelay as usize] as usize % DTMF_DELAY.len()] as u16 * 10,
            mic: MIC_REG[(self.vals[Item::MicGain as usize] as usize).clamp(1, MIC_REG.len()) - 1],
            // SND-15, 0 8 8 6 and 0 8 8 7: the high-pass stays in with a tone, which the voice's low end would disturb
            tx_af: ((!self.set.tx_hpf && self.slots[a].sent_tone() == 0) as u16) << 2 | !self.set.preemph as u16,
            rx_bass: !self.set.rx_hpf,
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

    /// HOME-15: the muted slots (received, never heard) and the off ones (not received at all).
    pub fn muted(&self) -> u8 {
        self.mute | if self.alone() { 7 & !(1 << self.active) } else { 0 }
    }

    /// BCR-4: with Radio monitor off nothing takes the speaker from a broadcast. The other slots are received, not heard.
    fn alone(&self) -> bool {
        !self.set.fm_monitor && fm::on(self)
    }

    pub fn off(&self) -> u8 {
        self.off
    }

    /// The slots watched besides the active one: Watch's, none while the watch is paused (WATCH-6) or a scan runs,
    /// never an off slot.
    pub fn watch_mask(&self) -> u8 {
        if self.scan.on || self.paused_until.is_some() {
            return 0;
        }
        (0..SLOTS as u8).filter(|&k| k != self.active && self.watches(k)).fold(0u8, |m, k| m | 1 << k) & !self.off
    }

    /// VFO-18.2: a slot takes airband channels by their names (118.010 for 118.00833): on the 8.33 kHz step, unless 0 7 3 4
    /// says frequencies.
    pub(crate) fn names(&self, sl: &Slot) -> bool {
        STEP_F[sl.step as usize] == STEP_833 && !self.set.air_freq
    }

    /// A slot's frequency as home shows it.
    #[inline(never)]
    pub(crate) fn shown(&self, sl: &Slot) -> Freq10 {
        if self.names(sl) { ferrite_core::freq::shown_833(sl.f) } else { sl.f }
    }

    /// v0.60: Watch on Zones, and nothing holding it (the watch's pause, a scan).
    pub fn zones_on(&self) -> bool {
        self.watch() == WATCH_ZONES && !self.aprs_on() && !self.scan.on && self.paused_until.is_none() && !self.alone()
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
        self.vals[Item::Watch as usize]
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
        hello::end(self);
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
        // KEY-9: hold # locks the keys; while keyed # is a DTMF symbol, its release ending the tone (v0.46)
        if ev == Ev::Long(Key::Hash) && s != Screen::Tx {
            return self.set_lock(!self.locked() as u8);
        }
        match ev {
            // KEY-14.3: locked too
            Ev::Down(Key::Ptt) if self.lock == 3 => return self.say_locked(),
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
        if self.lock < 2 && matches!(ev, Ev::Short(Key::Side1) | Ev::Long(Key::Side1)) && s != Screen::Tx && s != Screen::Counter && s != Screen::Scope && !(s == Screen::Home && home::hf_vfo(self)) {
            if !self.side_used[0] {
                self.monitor_key(ev);
            }
            return;
        }
        // KEY-14.1: the keypad's lock leaves the side keys, and SIDE1 + ▲▼ where it is the squelch (SQL-11); while keyed
        // the RT-880 locks them all
        let sides = self.lock == 1
            && match ev.key() {
                Key::Side1 | Key::Side2 => s != Screen::Tx,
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
        match s {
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
            Screen::Msgs | Screen::Msg => msgs::key(self, ev),
            Screen::Heard | Screen::Station => heard::key(self, ev),
            Screen::Scan => scan::key(self, ev),
            Screen::Status | Screen::About | Screen::Help => info::key(self, ev),
            Screen::Tones => tones::key(self, ev),
            Screen::Scope => scope::key(self, ev),
            Screen::ToneSearch => tsearch::key(self, ev),
            Screen::ChEdit => chedit::key(self, ev),
            Screen::Text => text::key(self, ev),
            Screen::Save => save::key(self, ev),
            Screen::Tx => tx::key(self, ev),
            Screen::Emergency => {
                if matches!(ev, Ev::Short(Key::Exit) | Ev::Long(Key::Exit)) {
                    self.back();
                }
            }
            Screen::Counter => counter::key(self, ev),
            Screen::KeyTest => {}
        }
    }

    /// The time in ms and the radio's readings.
    pub fn tick(&mut self, now: u32, live: &Live) {
        // (on the air at either end of the time since the last: all of it; the dialler keys and unkeys within one)
        let keyed = self.live.tx_state == 1 || live.tx_state == 1 || live.dtmf_seq != self.dtmf_seen;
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
        scan::tick(self);
        fm::tick(self);
        tx::tick(self);
        #[cfg(feature = "tx-bench")]
        bench::tick(self);
        zwatch::tick(self);
        layouts::tick(self);
        if self.cur().s == Screen::Counter {
            counter::tick(self);
        }
        if self.cur().s == Screen::Scope {
            scope::tick(self);
        }
        if self.cur().s == Screen::ToneSearch {
            tsearch::tick(self);
            self.live_dirty = true; // the time while searching
        }
        msgs::tick(self);
        // the hint bar's middle pair follows the watch (KEY-9: # Pause with a watched slot receiving)
        let mid = home::hint_mid(self);
        if mid != self.hint_mid {
            self.hint_mid = mid;
            self.hints_dirty = true;
        }
        lights::tick(self);
        // nothing is written to the flash while keyed: a sector takes 0.1 s and more, and PTT waits for it. Nor on the pass
        // that lets go of PTT, the transmitter still on until its command is run after this (v0.80): the wait was on the air,
        // and one of 0.3 s had the transmitter's own clock cut off the end tone
        if self.keyed() || live.tx_state == 1 {
            return;
        }
        chedit::tick(self);
        events::tick(self);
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
        if self.dirty && !matches!(self.cur().s, Screen::Edit(_)) {
            let _ = self.save_settings();
        }
    }

    /// Draws what changed since the last call (everything the first time); nothing while the screen is dark (what
    /// changes meanwhile is drawn before its light comes back).
    pub fn render(&mut self, lcd: &mut dyn Panel) {
        let lcd = &mut draw::AnyPanel(lcd);
        if self.dark() && self.sb.is_some() {
            return;
        }
        if self.hello != 0 {
            if self.full {
                hello::draw(self, lcd);
                self.full = false;
            }
            return;
        }
        let sb = self.status_bar();
        if self.full {
            lcd.fill(0, SBAR_H, W, w::HINT_Y - SBAR_H, BG);
            sb.draw(lcd, None);
            self.draw_screen(lcd, Draw::Full);
            w::hint_bar(lcd, self.hints());
            self.full = false;
            self.part = false;
            self.hints_dirty = false;
            self.toast_drawn = false;
            if let Some(p) = self.popup {
                w::popup(lcd, p.head.as_bytes(), p.body.as_bytes());
            }
        } else {
            sb.draw(lcd, self.sb.as_ref());
            if self.popup.is_none() {
                if self.part {
                    self.draw_screen(lcd, Draw::Part);
                    self.part = false;
                } else if self.live_dirty || self.live != self.drawn_live {
                    self.draw_screen(lcd, Draw::Live);
                }
            }
            if self.hints_dirty {
                w::hint_bar(lcd, self.hints());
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

    pub(crate) fn draw_screen(&self, lcd: &mut draw::AnyPanel<'_>, d: Draw) {
        match self.cur().s {
            Screen::Home => home::draw(self, lcd, d),
            Screen::Quick | Screen::More | Screen::Group(_) => menu::draw(self, lcd, d),
            Screen::Edit(it) => edit::draw(self, lcd, it, d),
            Screen::Entry => entry::draw(self, lcd, d),
            Screen::Zones | Screen::Channels(_) => chans::draw(self, lcd, d),
            Screen::Zone(z) => zones::draw(self, lcd, z, d),
            Screen::Confirm => zones::confirm_draw(self, lcd, d),
            Screen::Dtmf => dtmf::draw(self, lcd, d),
            Screen::DtmfMems => dtmf::list_draw(self, lcd, d),
            Screen::Events | Screen::Event => log::draw(self, lcd, d),
            Screen::Msgs | Screen::Msg => msgs::draw(self, lcd, d),
            Screen::Heard | Screen::Station => heard::draw(self, lcd, d),
            Screen::Scan => scan::draw(self, lcd, d),
            Screen::Status | Screen::About | Screen::KeyTest | Screen::Help => info::draw(self, lcd, d),
            Screen::Tones => tones::draw(self, lcd, d),
            Screen::Scope => scope::draw(self, lcd, d),
            Screen::ToneSearch => tsearch::draw(self, lcd, d),
            Screen::ChEdit => chedit::draw(self, lcd, d),
            Screen::Text => text::draw(self, lcd, d),
            Screen::Save => save::draw(self, lcd, d),
            Screen::Emergency => tx::draw_emergency(self, lcd, d),
            Screen::Counter => counter::draw(self, lcd, d),
            Screen::Tx => tx::draw(self, lcd, d),
        }
    }

    fn status_bar(&self) -> StatusBar {
        let mut sb = StatusBar::default();
        sb.name = Buf::from(self.name().as_bytes());
        (sb.locked, sb.lock_ptt) = (self.locked(), self.lock == 3);
        // SBAR-16: TW and DW, and the zone watch's SCN, only where the watch matters (home, Status, Watch and scan's
        // settings): elsewhere they took the screen's name its room. No SCN while APRS mode has the zones waiting
        let here = matches!(self.cur().s, Screen::Home | Screen::Status | Screen::Group(1));
        sb.scan = self.scan.on || here && self.watch() == WATCH_ZONES && !self.aprs_on();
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
        sb.inbox = self.msgs.unread;
        sb.battery_settling = self.live.battery_settling;
        if DRY {
            sb.dry = true;
        }
        sb
    }

    pub(crate) fn name(&self) -> &'static str {
        match self.cur().s {
            Screen::Home => "",
            Screen::Quick => "Quick",
            Screen::More => "More",
            Screen::Group(g) => menu::group_short(g),
            Screen::Edit(it) => it.name(),
            Screen::Entry => "Freq",
            Screen::Zones => "Zones",
            Screen::Channels(_) => "Channels",
            Screen::Zone(_) => "Zone",
            Screen::Confirm => "Delete",
            Screen::Dtmf => "DTMF",
            Screen::DtmfMems => "DTMF mem",
            Screen::Msgs => "Messages",
            Screen::Msg => "Message",
            Screen::Heard => "Heard",
            Screen::Station => "APRS",
            Screen::Events => "Events",
            Screen::Event => "Event",
            Screen::Scan => "Scan",
            Screen::Status => "Status",
            Screen::About => "About",
            Screen::KeyTest => "Key test",
            Screen::Help => "Keys",
            Screen::Tones => "Tones",
            Screen::Counter => "Counter",
            Screen::Emergency => "Distress",
            Screen::Scope => "Scope",
            Screen::ToneSearch => "Search",
            Screen::ChEdit => "Edit",
            Screen::Text => "Text",
            Screen::Save if self.save.repeater => "Repeater",
            Screen::Save => "Save",
            Screen::Tx => "TX",
        }
    }

    /// The hint bar: at most three key + label pairs (Ferrite's KEY-9), the RT-880's own key names.
    pub(crate) fn hints(&self) -> &'static [(&'static str, &'static str)] {
        match self.cur().s {
            Screen::Home => {
                // KEY-9: the slot key (EXIT, as the RM-08's), the middle pair (# Pause with a watched slot
                // receiving, else MENU Quick), the arrows
                let ch = self.slots[self.active as usize].chan.is_some();
                match (home::hint_mid(self), ch) {
                    // BCR-25: the seek, on a broadcast's VFO
                    (3, _) => &[("\x18\x19", "Direction"), ("SIDE2", "Stop")],
                    (4, _) => &[("EXIT", "Slot"), ("SIDE2", "Seek"), ("\x18\x19", "Seek")],
                    (5, _) => &[("EXIT", "Slot"), ("MENU", "Quick"), ("SIDE2", "Seek")],
                    (6, _) => &[("EXIT", "Scan"), ("SIDE2", "Stop"), ("*", "Skip")],
                    (1, true) => &[("EXIT", "Slot"), ("#", "Pause"), ("\x18\x19", "Channel")],
                    (1, false) => &[("EXIT", "Slot"), ("#", "Pause"), ("\x18\x19", "Tune")],
                    (2, true) => &[("EXIT", "Slot"), ("#", "Watch on"), ("\x18\x19", "Channel")],
                    (2, false) => &[("EXIT", "Slot"), ("#", "Watch on"), ("\x18\x19", "Tune")],
                    (_, true) => &[("EXIT", "Slot"), ("MENU", "Quick"), ("\x18\x19", "Channel")],
                    (_, false) => &[("EXIT", "Slot"), ("MENU", "Quick"), ("\x18\x19", "Tune")],
                }
            }
            Screen::Quick | Screen::More | Screen::Group(_) => &[("\x18\x19", "Move"), ("MENU", "Open"), ("EXIT", "Back")],
            Screen::Zones => &[("MENU", "Open"), ("#", "New"), ("*", "Delete")],
            Screen::Channels(_) => &[("MENU", "Tune"), ("#", "Skip"), ("*", "Delete")],
            Screen::Zone(_) if self.cur().sel == 0 => &[("\x18\x19", "Move"), ("MENU", "Type"), ("EXIT", "Back")],
            Screen::Zone(_) => &[("\x18\x19", "Move"), ("MENU", "Next"), ("#", "Reset")],
            Screen::Confirm => &[("MENU", "Delete"), ("EXIT", "Cancel")],
            Screen::Edit(_) => &[("\x18\x19", "Change"), ("MENU", "Keep"), ("EXIT", "Undo")],
            Screen::Entry if self.entry_for == entry::For::Number => &[("*", "Freq"), ("MENU", "Go"), ("EXIT", "Delete")],
            Screen::Entry if matches!(self.entry_for, entry::For::Offset(_)) => &[("\x18\x19", "+/-"), ("MENU", "Go"), ("EXIT", "Delete")],
            Screen::Entry => &[("*", "Point"), ("MENU", "Go"), ("EXIT", "Delete")],
            Screen::Dtmf => &[("0-9*#", "Type"), ("MENU", "Send"), ("EXIT", "Delete")],
            Screen::DtmfMems => &[("MENU", "Open"), ("#", "Name"), ("*", "Clear")],
            Screen::Msgs if !TRANSMITS => &[("MENU", "Open"), ("EXIT", "Back")],
            Screen::Msg if !TRANSMITS => &[("\x18\x19", "Next"), ("EXIT", "Close")],
            Screen::Msgs => &[("MENU", "Open"), ("#", "New"), ("EXIT", "Back")],
            Screen::Msg if self.depth == 2 => &[("MENU", "Reply"), ("Hold MENU", "Inbox")],
            Screen::Msg => &[("MENU", "Reply"), ("\x18\x19", "Next"), ("EXIT", "List")],
            Screen::Heard => &[("\x18\x19", "Move"), ("MENU", "Open"), ("EXIT", "Back")],
            Screen::Station => &[("MENU", "Msg"), ("\x18\x19", "Next"), ("EXIT", "List")],
            Screen::Events => &[("MENU", "Open"), ("#", "Go"), ("*", "Clear")],
            Screen::Event => &[("\x18\x19", "Next"), ("#", "Go"), ("EXIT", "List")],
            Screen::Scan => &[("\x18\x19", "Direction"), ("*", "Skip"), ("SIDE2", "Stop")],
            Screen::Status | Screen::About | Screen::Help => &[("\x18\x19", "Move"), ("EXIT", "Back")],
            // TONE-2.1 on the RT-880's keys: * the mode (Ferrite's ◀▶), SIDE2 + ▲▼ the value (its knob)
            Screen::Tones => &[("\x18\x19", "RX/TX"), ("*", "Mode"), ("MENU", "Keep")],
            Screen::Emergency => &[("PTT", "Transmit"), ("EXIT", "Cancel")],
            Screen::ChEdit => match self.ched.cell {
                1 | 2 | chedit::OFFSET => &[("\x18\x19", "Pick"), ("MENU", "Type"), ("EXIT", "Done")],
                _ if self.ched.undo.is_some() => &[("\x18\x19", "Pick"), ("*", "Undo"), ("EXIT", "Done")],
                _ => &[("\x18\x19", "Pick"), ("MENU", "Next"), ("EXIT", "Done")],
            },
            Screen::Text if self.text_st.to == text::TextFor::MsgText => &[("#", "Case"), ("MENU", "Send"), ("EXIT", "Delete")],
            Screen::Text => match (self.text_st.next(), self.text.is_empty()) {
                (1, false) => &[("#", "abc"), ("MENU", "Keep"), ("EXIT", "Delete")],
                (2, false) => &[("#", "123"), ("MENU", "Keep"), ("EXIT", "Delete")],
                (3, false) => &[("#", "Sym"), ("MENU", "Keep"), ("EXIT", "Delete")],
                (_, false) => &[("#", "ABC"), ("MENU", "Keep"), ("EXIT", "Delete")],
                (1, true) => &[("#", "abc"), ("MENU", "Keep"), ("EXIT", "Back")],
                (2, true) => &[("#", "123"), ("MENU", "Keep"), ("EXIT", "Back")],
                (3, true) => &[("#", "Sym"), ("MENU", "Keep"), ("EXIT", "Back")],
                _ => &[("#", "ABC"), ("MENU", "Keep"), ("EXIT", "Back")],
            },
            Screen::Save if self.save.types() => &[("\x18\x19", "Move"), ("MENU", "Type"), ("EXIT", "Cancel")],
            Screen::Save => &[("\x18\x19", "Move"), ("MENU", "Save"), ("EXIT", "Cancel")],
            Screen::ToneSearch => {
                let ch = self.slots[self.active as usize].chan.is_some();
                let found = self.tsearch.hits[0].tone != 0;
                match (self.tsearch.ask_tx, ch, found) {
                    (true, true, _) => &[("MENU", "TX too"), ("#", "Save"), ("EXIT", "RX only")],
                    (true, false, _) => &[("MENU", "TX too"), ("EXIT", "RX only")],
                    (false, true, true) => &[("MENU", "Apply"), ("#", "Save"), ("EXIT", "Cancel")],
                    (false, false, true) => &[("MENU", "Apply"), ("EXIT", "Cancel")],
                    _ => &[("EXIT", "Cancel")],
                }
            }
            Screen::Scope => match self.scope.listen {
                0 => &[("\x18\x19", "Marker"), ("SIDE1", "Listen"), ("MENU", "Go")],
                1 => &[("PTT", "Talk"), ("SIDE1", "Stop"), ("MENU", "Go")],
                2 => &[("PTT", "Talk"), ("SIDE2", "Stop"), ("MENU", "Go")],
                _ => &[("PTT", "Talk"), ("EXIT", "Stop"), ("MENU", "Go")],
            },
            Screen::Counter if self.counter.hold => &[("MENU", "To VFO"), ("#", "Release"), ("EXIT", "Back")],
            Screen::Counter => &[("MENU", "To VFO"), ("#", "Hold"), ("EXIT", "Back")],
            Screen::KeyTest => &[("Hold EXIT", "Back")],
            Screen::Tx => &[("PTT", "Release to stop")],
        }
    }

    pub(crate) fn cur(&self) -> Nav {
        self.nav[self.depth - 1]
    }

    pub(crate) fn go(&mut self, s: Screen) {
        if self.depth < DEPTH {
            self.depth += 1;
        }
        self.nav[self.depth - 1] = Nav { s, sel: 0, top: 0 };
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
        self.depth = 1;
        self.full = true;
    }

    pub(crate) fn move_sel(&mut self, n: usize, d: i32) {
        if n == 0 {
            return;
        }
        let nav = &mut self.nav[self.depth - 1];
        nav.sel = (nav.sel as i32 + d).rem_euclid(n as i32) as u16;
        nav.top = draw::keep_visible(nav.sel as usize, nav.top as usize) as u16;
        self.part = true;
    }

    pub(crate) fn set_sel(&mut self, i: usize) {
        let nav = &mut self.nav[self.depth - 1];
        nav.sel = i as u16;
        nav.top = draw::keep_visible(i, nav.top as usize) as u16;
        self.part = true;
    }

    pub(crate) fn push(&mut self, c: Cmd) {
        match self.cmds.iter_mut().find(|c| c.is_none()) {
            Some(slot) => *slot = Some(c),
            None => {
                // full (Console's knob turns 20 steps at once): the oldest goes that isn't PTT's
                let n = self.cmds.len();
                let i = self.cmds.iter().position(|c| matches!(c, Some(Cmd::Beep | Cmd::Tune { .. } | Cmd::Scan(_)))).unwrap_or(n - 1);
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
            _ => None,
        }
    }

    /// Whether `it` does nothing here, said.
    pub(crate) fn refused(&mut self, it: Item) -> bool {
        let why = self.greyed(it);
        if let Some(why) = why {
            self.note(it.name(), why);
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

    /// A popup in the middle of the screen (Ferrite's HOME-8).
    pub(crate) fn pop(&mut self, head: &str, body: &str) {
        self.popup = Some(Note { head: Buf::from(head.as_bytes()), body: Buf::from(body.as_bytes()), until: self.now.wrapping_add(POPUP_MS) });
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
            Item::Color => self.set.theme_color,
            Item::TxLight => self.set.tx_light as u8,
            Item::Dim => self.set.dim as u8,
            Item::DimOff => self.set.dim_off,
            Item::Clock => self.set.clock,
            Item::FmAgc => self.set.fm_agc,
            Item::FmMonitor => self.set.fm_monitor as u8,
            Item::AirFreq => self.set.air_freq as u8,
            Item::MeterDbm => self.set.smeter_dbm as u8,
            Item::ChShows => self.set.ch_display,
            Item::AprsMode => self.set.aprs_mode as u8,
            Item::CwId if self.set.cw_id < 3 => self.set.cw_id,
            Item::CwId => 0,
            Item::TxHpf => self.set.tx_hpf as u8,
            Item::Preemph => self.set.preemph as u8,
            Item::RxHpf => self.set.rx_hpf as u8,
            Item::PowerOn => self.set.pon,
            Item::BootScreen => self.set.boot_card as u8,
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
        if it == Item::Mode {
            let s = self.slots[a];
            self.push(Cmd::Tune { slot: a as u8, f: s.f, mode: s.mode });
        }
    }
}
