//! The menus as data: Quick (MENU on home), More (MENU 0) and More's groups, with Ferrite's numbers and names
//! (its groups.rs, UI-RULES 2, 11 and 13): a number is the same item on every radio, and what the RT-880 lacks, or this
//! build does, keeps its place, greyed, saying why. linktest compares every row with Ferrite's own lists.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::{edit, helptext, App, Screen};
use ferrite_ui::text::Buf;

#[derive(Clone, Copy)]
pub(crate) enum Act {
    Set(Item),
    Open(Screen),
    Grey,
    SaveChan,
    /// The callsign, typed (0 8 6 1).
    Call,
}

impl Act {
    pub const fn is_grey(self) -> bool {
        matches!(self, Act::Grey)
    }
}

/// A row as it is written here; in the image it is an [`Ent`].
#[derive(Clone, Copy)]
pub(crate) struct Row {
    name: &'static str,
    pub act: Act,
    pub text: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) struct Ent {
    pub name: &'static str,
    pub act: Act,
    /// Its help, or why it is grey ([`crate::helptext`]).
    pub text: helptext::At,
}

const fn set(name: &'static str, it: Item) -> Row {
    Row { name, act: Act::Set(it), text: it.help() }
}
const fn open(name: &'static str, s: Screen, text: &'static str) -> Row {
    Row { name, act: Act::Open(s), text }
}
/// `why`: a few words after the name (the toast's room), and the help box's text.
const fn grey(name: &'static str, why: &'static str) -> Row {
    Row { name, act: Act::Grey, text: why }
}

const fn ents<const N: usize>(r: [Row; N]) -> [Ent; N] {
    let (mut e, mut k) = ([Ent { name: "", act: Act::Grey, text: helptext::at(true, "") }; N], 0);
    while k < N {
        e[k] = Ent { name: r[k].name, act: r[k].act, text: helptext::at(r[k].act.is_grey(), r[k].text) };
        k += 1;
    }
    e
}

macro_rules! tables {
    ($($(#[$a:meta])* $v:vis static $name:ident: [Ent; $n:literal] = $rows:expr;)*) => {
        $($(#[$a])* $v static $name: [Ent; $n] = ents($rows);)*
        /// Every table, for the texts to be put together.
        pub(crate) const TABLES: &[&[Row]] = &[$({ const R: [Row; $n] = $rows; &R }),*];
    };
}

const NOT_YET: &str = "not built yet";
const LEFT_OUT: &str = "not on the RT-880";
const NO_GPS: &str = "no GPS here";

tables! {

pub(crate) static QUICK: [Ent; 10] = [
    set("Squelch", Item::Squelch),
    set("TX power", Item::Power),
    set("Mode", Item::Mode),
    Row { name: "Tones", act: Act::Open(Screen::Tones), text: "RX and TX tones, set apart." },
    set("Offset", Item::Offset),
    set("Step", Item::Step),
    set("Watch", Item::Watch),
    Row { name: "Channel", act: Act::SaveChan, text: "Edit this channel, or save the VFO as one." },
    set("Battery Save", Item::BattSave),
    open("More", Screen::More, "Every setting, in groups."),
];

/// Quick on a broadcast's slot (BCR-28): the broadcast's own settings, those of 0 2 6.
static QUICK_FM: [Ent; 6] = [
    set("Step", Item::FmStep),
    set("AGC", Item::FmAgc),
    set("Radio monitor", Item::FmMonitor),
    set("Sleep timer", Item::FmSleep),
    grey("Saved stations", NOT_YET),
    open("More", Screen::More, "Every setting, in groups."),
];

pub(crate) static MORE: [Ent; 9] = [
    open("Watch and scan", Screen::Group(1), "Watch, resume, priority."),
    open("Channels", Screen::Group(2), "Zones and their channels, FM broadcast."),
    open("Tools", Screen::Group(3), "Scope, counter, tone search."),
    open("Decoders and alerts", Screen::Group(4), "The event log."),
    open("APRS", Screen::Group(5), "Messages over packet radio."),
    open("GPS and time", Screen::Group(6), "The clock. No GPS here."),
    open("Display, sound, power", Screen::Group(7), "Theme, layout, backlight, sounds, power."),
    open("Transmit", Screen::Group(8), "Timeout, mic gain, DTMF, callsign, ID."),
    open("System", Screen::Group(9), "Keys, region, SSB patch, About."),
];

static G1: [Ent; 6] = [
    set("Watch", Item::Watch),
    set("Resume", Item::Resume),
    set("Priority check", Item::Priority),
    grey("Range presets", NOT_YET),
    grey("Skip list", NOT_YET),
    grey("Advanced", NOT_YET),
];

/// Its first row is the zone list (hold EXIT on home).
static G2: [Ent; 6] = [
    open("Browse", Screen::Zones, "Zones and their channels."),
    open("Add repeater", Screen::Save, "Frequency, shift, tone, name."),
    open("Zones", Screen::Zones, "Hold MENU on one: its name and scan settings."),
    set("Channel shows", Item::ChShows),
    grey("Local zone", NO_GPS),
    open("FM broadcast", Screen::Group(26), "Step, AGC, radio monitor, sleep timer."),
];

/// MENU 0 2 6.
static G26: [Ent; 4] = [
    set("Step", Item::FmStep),
    set("AGC", Item::FmAgc),
    set("Radio monitor", Item::FmMonitor),
    set("Sleep timer", Item::FmSleep),
];

static G3: [Ent; 8] = [
    open("Band scope", Screen::Group(31), "Bars and waterfall around a frequency."),
    open("Frequency counter", Screen::Counter, "The strongest signal nearby."),
    grey("HF mode", "type it on home"),
    grey("Crossband repeater", NOT_YET),
    open("Tone search", Screen::ToneSearch, "Finds the CTCSS or DCS on a signal."),
    grey("Satellites", LEFT_OUT),
    grey("SSTV", LEFT_OUT),
    grey("ACARS", LEFT_OUT),
];

/// MENU 0 3 1: the band scope's options, then the scope.
static G31: [Ent; 6] = [
    set("Bars", Item::ScopeBars),
    set("Step", Item::ScopeStep),
    set("Sweep speed", Item::ScopeDwell),
    set("Trigger", Item::ScopeTrig),
    set("Waterfall row", Item::ScopeWf),
    open("Open band scope", Screen::Scope, "Hold 1 on home opens it too."),
];

static G4: [Ent; 8] = [
    open("Event log", Screen::Events, "Every decode and alert."),
    grey("POCSAG", LEFT_OUT),
    grey("DTMF decode", "always on"),
    grey("Popups", NOT_YET),
    grey("Weather alerts", LEFT_OUT),
    grey("CW decode", LEFT_OUT),
    grey("Fox hunt", NOT_YET),
    grey("Message card", LEFT_OUT),
];

static G5: [Ent; 9] = [
    open("Heard", Screen::Heard, "The stations heard since the start."),
    open("Messages", Screen::Msgs, "Messages sent to you and by you."),
    set("APRS mode", Item::AprsMode),
    grey("Frequency", "the region's"),
    open("My station", Screen::Group(55), "The SSID after your callsign."),
    grey("Beacon", NO_GPS),
    grey("Digipeat", LEFT_OUT),
    grey("KISS port", LEFT_OUT),
    grey("Advanced", NOT_YET),
];

/// MENU 0 5 5.
static G55: [Ent; 7] = [
    set("SSID", Item::Ssid),
    grey("Symbol", NO_GPS),
    grey("Comment", NO_GPS),
    grey("Position source", NO_GPS),
    grey("Fixed position", NO_GPS),
    grey("Ambiguity", NO_GPS),
    grey("Mic-E", NO_GPS),
];

static G6: [Ent; 9] = [
    grey("GPS", NO_GPS),
    grey("Position", NO_GPS),
    grey("Coordinates", NO_GPS),
    grey("Units", NO_GPS),
    grey("Time zone", "set in Console"),
    set("Clock", Item::Clock),
    grey("Waypoints", NO_GPS),
    grey("GPS off during", NO_GPS),
    grey("Fixed position", LEFT_OUT),
];

static G7: [Ent; 9] = [
    open("Theme", Screen::Group(71), "The theme, and the Colour theme's colour."),
    set("Layout", Item::Layout),
    open("Display", Screen::Group(73), "The S-meter, the startup screen, airband channels."),
    open("Backlight", Screen::Group(74), "Timeout, brightness, wake, dim."),
    open("Sounds", Screen::Group(75), "Key beep."),
    grey("LEDs", NOT_YET),
    open("Power saving", Screen::Group(77), "Battery Save."),
    grey("Auto power off", NOT_YET),
    set("Menu timeout", Item::MenuTime),
];

/// MENU 0 7 1.
static G71: [Ent; 2] = [set("Theme", Item::Theme), set("Colour", Item::Color)];

/// MENU 0 7 3.
static G73: [Ent; 4] = [set("S-meter", Item::MeterDbm), set("Power-on text", Item::PowerOn), set("Boot screen", Item::BootScreen), set("Airband 8.33", Item::AirFreq)];

/// MENU 0 7 4.
static G74: [Ent; 7] = [
    set("Timeout", Item::Light),
    set("Brightness", Item::Bright),
    set("On transmit", Item::TxLight),
    set("Wake on", Item::Wake),
    grey("Key light", NOT_YET),
    set("Dim", Item::Dim),
    set("Dark after", Item::DimOff),
];

/// MENU 0 7 5.
static G75: [Ent; 9] = [
    set("Key beep", Item::Beep),
    grey("Beep volume", NOT_YET),
    grey("Alert tones", NOT_YET),
    grey("Arrival tone", NO_GPS),
    grey("Message sound", LEFT_OUT),
    grey("Message volume", LEFT_OUT),
    grey("Talk permit", NOT_YET),
    grey("Permit volume", NOT_YET),
    grey("RX noise gate", "not proven here"),
];

/// MENU 0 7 7.
static G77: [Ent; 3] = [set("Battery Save", Item::BattSave), grey("Low Power Mode", NOT_YET), grey("Auto below", NOT_YET)];

static G8: [Ent; 8] = [
    set("Timeout", Item::Tot),
    grey("VOX", NOT_YET),
    open("Mic gain", Screen::Group(83), "How loud you are on air."),
    set("End tone", Item::EndTone),
    open("DTMF", Screen::Group(85), "Dialer, memories, timing."),
    open("Callsign and ID", Screen::Group(86), "Your callsign, and CW ID."),
    set("Busy lockout default", Item::BusyLock),
    open("Advanced", Screen::Group(88), "Tail, Extend TX, audio filters."),
];

/// MENU 0 8 3.
static G83: [Ent; 2] = [set("Radio mic", Item::MicGain), grey("Speaker mic", NOT_YET)];

/// MENU 0 8 5.
static G85: [Ent; 5] = [
    open("Dialer", Screen::Dtmf, "Type digits and send them as tones."),
    open("Memories", Screen::DtmfMems, "16 stored sequences."),
    set("Speed", Item::DtmfMs),
    grey("Sidetone", NOT_YET),
    set("Start delay", Item::DtmfDelay),
];

/// MENU 0 8 6.
static G86: [Ent; 2] = [Row { name: "Callsign", act: Act::Call, text: "The status bar shows it until the clock is set." }, set("CW ID", Item::CwId)];

/// MENU 0 8 8.
static G88: [Ent; 9] = [
    grey("Subtone level", NOT_YET),
    set("Tail removal", Item::TailMode),
    set("Phase", Item::TailPhase),
    set("Extend TX", Item::ExtendTx),
    grey("Dry TX", LEFT_OUT),
    set("TX high-pass", Item::TxHpf),
    set("Pre-emphasis", Item::Preemph),
    set("RX high-pass", Item::RxHpf),
    grey("De-emphasis", "off: it clips voices"),
];

static G9: [Ent; 9] = [
    open("Keys and lock", Screen::Group(91), "Auto lock, key test, shortcuts."),
    grey("Connections", "the cable only"),
    grey("PIN and lock", NOT_YET),
    set("Region", Item::Region),
    grey("Squelch", "the chip decides"),
    open("SSB patch", Screen::Status, "USB, LSB and CW below 30 MHz need it."),
    grey("Setup and reset", NOT_YET),
    open("About", Screen::About, "Version, hardware, licence."),
    grey("Advanced", NOT_YET),
];

/// MENU 0 9 1.
static G91: [Ent; 4] = [
    set("Auto lock", Item::AutoLock),
    open("Key test", Screen::KeyTest, "Shows each key as you press it."),
    open("Shortcuts", Screen::Help, "The keys on home, and what holding one does."),
    grey("PTT B", "one PTT here"),
];

}

/// A menu's rows as they are now: Quick's go with the slot.
pub(crate) fn list(app: &App, s: Screen) -> &'static [Ent] {
    let sl = app.slots[app.active as usize];
    if s == Screen::Quick && sl.mode == 6 && si_receives(sl.f, 6) {
        &QUICK_FM
    } else {
        entries(s)
    }
}

pub(crate) fn entries(s: Screen) -> &'static [Ent] {
    match s {
        Screen::Quick => &QUICK,
        Screen::More => &MORE,
        Screen::Group(g) => group(g).2,
        _ => &[],
    }
}

/// A group's title, its short name for the status bar, and its rows; `g` is its MENU 0 path, 74 for 0 7 4.
fn group(g: u8) -> (&'static str, &'static str, &'static [Ent]) {
    match g {
        1 => ("Watch and scan", "Scan", &G1),
        2 => ("Channels", "Channels", &G2),
        26 => ("FM broadcast", "FM", &G26),
        3 => ("Tools", "Tools", &G3),
        31 => ("Band scope", "Band scope", &G31),
        4 => ("Decoders and alerts", "Decoders", &G4),
        5 => ("APRS", "APRS", &G5),
        55 => ("My station", "Station", &G55),
        6 => ("GPS and time", "Time", &G6),
        7 => ("Display, sound, power", "Display", &G7),
        71 => ("Theme", "Theme", &G71),
        73 => ("Display", "Display", &G73),
        74 => ("Backlight", "Backlight", &G74),
        75 => ("Sounds", "Sounds", &G75),
        77 => ("Power saving", "Power", &G77),
        8 => ("Transmit", "Transmit", &G8),
        83 => ("Mic gain", "Mic gain", &G83),
        85 => ("DTMF", "DTMF", &G85),
        86 => ("Callsign and ID", "Callsign", &G86),
        88 => ("Advanced", "Advanced", &G88),
        9 => ("System", "System", &G9),
        91 => ("Keys and lock", "Keys", &G91),
        _ => ("", "Menu", &[]),
    }
}

pub(crate) fn group_title(g: u8) -> &'static str {
    group(g).0
}

pub(crate) fn group_short(g: u8) -> &'static str {
    group(g).1
}

/// An item's number: Quick's last is 0 (More), as on Ferrite.
pub(crate) fn num(s: Screen, i: usize, n: usize) -> u8 {
    if s == Screen::Quick && i + 1 == n {
        0
    } else {
        i as u8 + 1
    }
}

/// The item's MENU path for the help box: "MENU 3", "MENU 0 7 1".
pub(crate) fn path(s: Screen, n: u8, out: &mut Buf<16>) {
    let _ = match s {
        Screen::Quick => ufmt::uwrite!(out, "MENU {}", n),
        Screen::More => ufmt::uwrite!(out, "MENU 0 {}", n),
        Screen::Group(g) if g >= 10 => ufmt::uwrite!(out, "MENU 0 {} {} {}", g / 10, g % 10, n),
        Screen::Group(g) => ufmt::uwrite!(out, "MENU 0 {} {}", g, n),
        _ => Ok(()),
    };
}

/// Quick's Step on a broadcast's VFO is the FM step.
pub(crate) fn here(app: &App, it: Item) -> Item {
    if it == Item::Step && crate::fm::vfo(app) {
        Item::FmStep
    } else {
        it
    }
}

pub(crate) fn row_value(app: &App, e: &Ent) -> Buf<16> {
    let mut v = Buf::new();
    match e.act {
        // the slot's own values as they are (a channel's may be none of the editor's choices)
        Act::Set(Item::Mode) => v.push(mode_name(app.slots[app.active as usize].mode).as_bytes()),
        Act::Open(Screen::Tones) => {
            let sl = app.slots[app.active as usize];
            let t = card_tone(sl.sent_tone(), sl.heard_tone());
            v.push(if t.is_empty() { b"Off" as &[u8] } else { t.as_bytes() });
        }
        Act::Set(Item::Offset) => {
            let o = app.slots[app.active as usize].shift_text();
            v.push(if o.is_empty() { b"Off" as &[u8] } else { o.as_bytes() });
        }
        Act::Set(Item::FmAgc) if app.set.fm_agc == 0 => v.push(b"Auto"),
        Act::Set(it) => v = value_text(it, app.get(it)),
        Act::Open(Screen::Zones | Screen::Group(2)) => {
            let z = matches!(e.act, Act::Open(Screen::Zones));
            let _ = ufmt::uwrite!(v, "{} {}", if z { app.store.zones() } else { app.store.count() }, if z { "zones" } else { "used" });
        }
        Act::Open(Screen::Group(1)) => v.push(if app.scan.on { "Scanning" } else { WATCH[app.vals[Item::Watch as usize] as usize] }.as_bytes()),
        Act::Open(Screen::Group(8)) => v.push(b"Ready"),
        Act::Open(Screen::Status) => v.push(crate::ssb::text(app.ssb.state).as_bytes()),
        Act::Open(Screen::Group(91)) if app.vals[Item::AutoLock as usize] == 0 => v.push(b"Manual lock"),
        // a group's row shows its first setting, as Ferrite's (DTMF's its speed)
        Act::Open(Screen::Group(g @ (5 | 55 | 6 | 31 | 71 | 73..=75 | 77 | 83 | 85 | 91))) => {
            let it = match g {
                5 => Item::AprsMode,
                55 => Item::Ssid,
                6 => Item::Clock,
                31 => Item::ScopeBars,
                71 => Item::Theme,
                73 => Item::MeterDbm,
                74 => Item::Light,
                75 => Item::Beep,
                77 => Item::BattSave,
                83 => Item::MicGain,
                85 => Item::DtmfMs,
                _ => Item::AutoLock,
            };
            v = value_text(it, app.get(it))
        }
        Act::Call | Act::Open(Screen::Group(86)) => {
            let c = app.set.callsign.as_bytes();
            v.push(if c.is_empty() { b"Empty" } else { c });
        }
        Act::Open(Screen::Group(9)) => v.push(concat!("v", crate::build!()).as_bytes()),
        Act::SaveChan => v.push(if app.slots[app.active as usize].chan.is_some() { b"Edit" as &[u8] } else { b"Save as channel" }),
        _ => {}
    }
    v
}

pub(crate) fn key(app: &mut App, ev: Ev) {
    let s = app.cur().s;
    let n = list(app, s).len();
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(n, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(n, 1),
        Ev::Short(Key::Digit(d)) => {
            let i = match (s, d) {
                (Screen::More, 0) => return app.go(Screen::Status), // Ferrite's MENU 0 0
                (Screen::Quick, 0) => n - 1,                         // More
                _ => (d as usize).wrapping_sub(1),
            };
            // (on a broadcast's slot 6 to 9 are nothing: More is 0 alone)
            if i < n && num(s, i, n) == d {
                app.set_sel(i);
                activate(app, i);
            }
        }
        Ev::Short(Key::Menu) => activate(app, place(app, n).1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

/// The first row shown and the row selected, of `n`: Quick gets shorter under them when Console tunes the slot to a
/// broadcast meanwhile (v0.80: that had been a restart).
fn place(app: &App, n: usize) -> (usize, usize) {
    let (top, sel) = (app.cur().top as usize, app.cur().sel as usize);
    if sel < n { (top, sel) } else { (keep_visible(n - 1, 0), n - 1) }
}

/// Why the row does nothing: this radio lacks it, or its slot does now (MENU-14).
pub(crate) fn greyed(app: &App, e: &Ent) -> Option<&'static str> {
    match e.act {
        Act::Grey => Some(helptext::why(e.text)),
        Act::Set(it) => app.greyed(it),
        Act::Open(Screen::Tones) => app.greyed(Item::Tones),
        _ => None,
    }
}

/// The help box's words for a row: why it does nothing, or its help.
pub(crate) fn words<'a>(app: &App, e: &Ent, b: &'a mut [u8; helptext::MAX]) -> &'a [u8] {
    match greyed(app, e) {
        Some(why) => why.as_bytes(),
        None => helptext::read(e.text, b),
    }
}

fn activate(app: &mut App, i: usize) {
    let e = &list(app, app.cur().s)[i];
    match e.act {
        Act::Set(it) => edit::open(app, it),
        Act::Open(Screen::Save) => crate::save::open(app, true),
        Act::Open(Screen::Tones) => crate::tones::open(app),
        Act::Open(Screen::Dtmf) => crate::dtmf::open(app, crate::dtmf::PLAIN),
        Act::Open(Screen::Counter) => crate::counter::open(app),
        Act::Open(Screen::Scope) => crate::scope::open(app),
        Act::Open(Screen::ToneSearch) => crate::tsearch::open(app),
        // 0 9 6: Status, at the patch's row
        Act::Open(Screen::Status) => {
            app.go(Screen::Status);
            app.set_sel(crate::info::SSB_ROW);
        }
        Act::Open(s) => app.go(s),
        Act::Grey => app.note(e.name, helptext::why(e.text)),
        Act::Call => {
            let c = Buf::<10>::from(app.set.callsign.as_bytes());
            crate::text::open(app, crate::text::TextFor::Callsign, c.as_bytes())
        }
        // v0.43, MENU 8: the channel editor on a channel (EDIT-2), save as a channel on a VFO (VFO-9)
        Act::SaveChan if app.slots[app.active as usize].chan.is_some() => crate::chedit::open(app),
        Act::SaveChan => crate::save::open(app, false),
    }
}

pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let ents = list(app, nav.s);
    let n = ents.len();
    if d == Draw::Full {
        match nav.s {
            Screen::Quick => slot_line(app, lcd),
            Screen::More => header(lcd, b"Settings", b"MENU 0"),
            Screen::Group(g) => {
                let mut p = Buf::<16>::new();
                let _ = if g >= 10 { ufmt::uwrite!(p, "MENU 0 {} {}", g / 10, g % 10) } else { ufmt::uwrite!(p, "MENU 0 {}", g) };
                header(lcd, group_title(g).as_bytes(), p.as_bytes());
            }
            _ => {}
        }
    }
    let (top, sel) = place(app, n);
    for vi in 0..ROWS {
        let i = top + vi;
        if i >= n {
            clear_rows(lcd, vi);
            break;
        }
        let e = &ents[i];
        let v = row_value(app, e);
        row(lcd, vi, Some(num(nav.s, i, n)), e.name.as_bytes(), v.as_bytes(), i == sel, greyed(app, e).is_some(), cue(top, n));
    }
    let mut p = Buf::<16>::new();
    path(nav.s, num(nav.s, sel, n), &mut p);
    help(lcd, words(app, &ents[sel], &mut [0; helptext::MAX]), p.as_bytes());
}
