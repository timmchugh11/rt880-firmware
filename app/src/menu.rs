//! The menus as data: Quick (MENU on home), More (MENU 0) and More's groups, with Ferrite's numbers and names
//! (its groups.rs, UI-RULES 2, 11 and 13): a number is the same item on every radio, and what the RT-880 lacks, or this
//! build does, keeps its place, greyed, saying why. linktest compares every row with Ferrite's own lists.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::scope::{all_dirty, dirty, hash};
use crate::labels::{word, Label};
use crate::entry::For;
use crate::text::TextFor;
use crate::{edit, helptext, labels, App, Screen};
use ferrite_ui::text::Buf;

#[derive(Clone, Copy)]
pub(crate) enum Act {
    Set(Item),
    Open(Screen),
    Grey,
    SaveChan,
    /// A text, typed (the callsign 0 8 6 1, APRS's 0 5 5 3 and others).
    Type(TextFor),
    /// A page's own options (hold MENU on it): what one does.
    Do(Do),
    /// The event log's pages (0 4 2 1), and Pager mode's frequency and capcode, typed.
    Pages,
    Number(For),
}

/// See [Act::Do].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Do {
    ClearHeard,
    BeaconNow,
    WriteMsg,
    ReadAll,
    DeleteAll,
    Stop,
    Again,
    Delete,
    DeleteChat,
    /// Of the contact, or of the station.
    Rename,
    DeleteContact,
    Station,
    Message,
}

/// The lists of a page's own options (Ferrite's screens/opts.rs), which no number in the menu leads to: hold MENU on the stations.
pub(crate) const OPT_HEARD: u8 = 101;
pub(crate) const OPT_MSGS: u8 = 102;
pub(crate) const OPT_CHAT: u8 = 103;
pub(crate) const OPT_BOOK: u8 = 104;
pub(crate) const OPT_STATION: u8 = 105;
/// A page of settings one level deeper than a group: MENU 0 5 9 9.
pub(crate) const PAGE_REPLY: u8 = 110;

impl Act {
    pub const fn is_grey(self) -> bool {
        matches!(self, Act::Grey)
    }

    fn opens(self, at: Screen) -> bool {
        matches!(self, Act::Open(s) if s == at)
    }
}

/// A row as it is written here; in the image it is an [`Ent`].
#[derive(Clone, Copy)]
pub(crate) struct Row {
    pub name: &'static str,
    pub act: Act,
    pub text: &'static str,
}

#[derive(Clone, Copy)]
pub(crate) struct Ent {
    name: Label,
    pub act: Act,
    /// Its help, or why it is grey ([`crate::helptext`]).
    pub text: helptext::At,
}

impl Ent {
    pub(crate) fn name(&self) -> &'static str {
        self.name.get()
    }
}

const fn set(name: &'static str, it: Item) -> Row {
    Row { name, act: Act::Set(it), text: it.help() }
}
const fn open(name: &'static str, s: Screen, text: &'static str) -> Row {
    Row { name, act: Act::Open(s), text }
}
const fn typed(name: &'static str, t: TextFor, text: &'static str) -> Row {
    Row { name, act: Act::Type(t), text }
}
const fn does(name: &'static str, d: Do, text: &'static str) -> Row {
    Row { name, act: Act::Do(d), text }
}
/// `why`: a few words after the name (the toast's room), and the help box's text.
const fn grey(name: &'static str, why: &'static str) -> Row {
    Row { name, act: Act::Grey, text: why }
}

/// A menu's rows: where they start in `ENTS`, and how many.
#[derive(Clone, Copy)]
pub(crate) struct Rows(u8, u8);

impl Rows {
    pub(crate) fn get(self) -> &'static [Ent] {
        ENTS.get(self.0 as usize..self.0 as usize + self.1 as usize).unwrap_or(&[])
    }
}

/// The rows of `TABLES`' `t`th; past the last, where the next would start.
const fn rows(t: usize) -> Rows {
    let (mut at, mut i) = (0, 0);
    while i < t {
        at += TABLES[i].len();
        i += 1;
    }
    let n = if t < TABLES.len() { TABLES[t].len() } else { 0 };
    assert!(at + n <= u8::MAX as usize);
    Rows(at as u8, n as u8)
}

/// Every menu's rows, one after another.
static ENTS: [Ent; rows(TABLES.len()).0 as usize] = {
    let (mut e, mut n, mut i) = ([Ent { name: word(""), act: Act::Grey, text: helptext::at(true, "") }; rows(TABLES.len()).0 as usize], 0, 0);
    while i < TABLES.len() {
        let mut k = 0;
        while k < TABLES[i].len() {
            let r = TABLES[i][k];
            e[n] = Ent { name: word(r.name), act: r.act, text: helptext::at(r.act.is_grey(), r.text) };
            n += 1;
            k += 1;
        }
        i += 1;
    }
    e
};

macro_rules! tables {
    ($($(#[$a:meta])* $v:vis static $name:ident: [Ent; $n:literal] = $rows:expr;)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        enum Table { $($name),* }
        $($(#[$a])* $v const $name: Rows = rows(Table::$name as usize);)*
        /// Every table, for the texts to be put together.
        pub(crate) const TABLES: &[&[Row]] = &[$({ const R: [Row; $n] = $rows; &R }),*];
    };
}

const NOT_YET: &str = "not built yet";
const LEFT_OUT: &str = "not on the RT-880";
pub(crate) const NO_GPS: &str = "no GPS here";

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
    open("Saved stations", Screen::Channels(crate::chans::STATIONS), "FM stations saved as channels."),
    open("More", Screen::More, "Every setting, in groups."),
];

pub(crate) static MORE: [Ent; 9] = [
    open("Watch and scan", Screen::Group(1), "Watch, resume, priority."),
    open("Channels", Screen::Group(2), "Zones and their channels, FM broadcast."),
    open("Tools", Screen::Group(3), "Scope, counter, tone search."),
    open("Decoders and alerts", Screen::Group(4), "The event log."),
    open("APRS", Screen::Group(5), "Messages over packet radio."),
    open("GPS and time", Screen::Group(6), "Where you are, units, the clock. No GPS here."),
    open("Display, sound, power", Screen::Group(7), "Theme, layout, backlight, sounds, power."),
    open("Transmit", Screen::Group(8), "Timeout, mic gain, DTMF, callsign, ID."),
    open("System", Screen::Group(9), "Keys, region, SSB patch, About."),
];

static G1: [Ent; 7] = [
    set("Watch", Item::Watch),
    set("Resume", Item::Resume),
    set("Priority check", Item::Priority),
    open("Range presets", Screen::Ranges, "Named ranges to scan."),
    open("Skip list", Screen::Skips, "Frequencies * skipped in this scan."),
    grey("Dual scan", "one receiver here"),
    open("Advanced", Screen::Group(17), "Pause time, direction, scan inputs, return to."),
];

/// MENU 0 1 7.
static G17: [Ent; 4] = [
    set("Pause time", Item::PauseTime),
    set("Direction", Item::ScanDown),
    set("Scan inputs", Item::ScanTx),
    set("Return to", Item::ReturnTo),
];

/// Its first row is the zone list (hold EXIT on home).
static G2: [Ent; 6] = [
    open("Browse", Screen::Zones, "Zones and their channels."),
    open("Add repeater", Screen::Save, "Frequency, shift, tone, name."),
    open("Zones", Screen::Zones, "Hold MENU on one: its name and scan settings."),
    set("Channel shows", Item::ChShows),
    set("Local zone", Item::LocalRange),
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
    open("HF mode", Screen::Hf, "LW to 64 MHz: AM, USB, LSB, CW and FM."),
    open("Crossband repeater", Screen::Crossband, "Sends on one band what it hears on another."),
    open("Tone search", Screen::ToneSearch, "Finds the CTCSS or DCS on a signal."),
    open("Satellites", Screen::Sats, "The next day's passes, Doppler and where to point."),
    grey("SSTV", LEFT_OUT),
    open("ACARS", Screen::Acars, "Aircraft data messages (on trial)."),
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
    open("POCSAG", Screen::Group(42), "Pager frequency and capcode filter."),
    set("DTMF decode", Item::DtmfRx),
    set("Popups", Item::Popups),
    grey("Weather alerts", "US/CA only"),
    set("CW decode", Item::CwRx),
    open("Fox hunt", Screen::Fox, "Signal strength for finding a transmitter."),
    set("Message card", Item::MsgCard),
];

/// MENU 0 4 2.
pub(crate) static G42: [Ent; 6] = [
    Row { name: "Pages", act: Act::Pages, text: "Pages heard, newest first." },
    set("Decode", Item::Pocsag),
    Row { name: "Frequency", act: Act::Number(For::Pager), text: "The pager channel, any baud; MENU types it." },
    Row { name: "Capcode filter", act: Act::Number(For::Capcode), text: "Only this capcode: MENU types it, none clears it." },
    grey("Speed", "every speed at once"),
    set("Named only", Item::Named),
];

static G5: [Ent; 9] = [
    open("Heard", Screen::Heard, "The stations heard, the newest first."),
    open("Messages", Screen::Msgs, "Messages sent to you and by you."),
    set("APRS mode", Item::AprsMode),
    grey("Frequency", "the region's"),
    open("My station", Screen::Group(55), "SSID, symbol, comment, position."),
    open("Beacon", Screen::Group(56), "When to beacon: manual or timed."),
    open("Digipeat", Screen::Group(57), "Relay others' packets."),
    grey("KISS port", "the cable only"),
    open("Advanced", Screen::Group(59), "Path, TX delay and level, auto reply."),
];

/// MENU 0 5 5.
static G55: [Ent; 7] = [
    set("SSID", Item::Ssid),
    set("Symbol", Item::Symbol),
    typed("Comment", TextFor::Comment, "Up to 40 characters."),
    set("Position source", Item::PosSource),
    open("Fixed position", Screen::PosEntry, "Used without GPS."),
    set("Ambiguity", Item::Ambiguity),
    set("Mic-E", Item::MicE),
];

/// MENU 0 5 6.
static G56: [Ent; 6] = [
    set("Mode", Item::Beacon),
    set("After voice TX", Item::AfterVoice),
    grey("Power", "always Low here"),
    set("Telemetry", Item::Telemetry),
    set("Text rate", Item::TextEvery),
    open("Smart beacon", Screen::Smart, "When Smart beacons go: walking, cycling, driving."),
];

/// MENU 0 5 7.
static G57: [Ent; 3] = [
    set("Digipeat", Item::Digi),
    set("Aliases", Item::DigiAlias),
    set("Wait", Item::DigiWait),
];

/// MENU 0 5 9.
static G59: [Ent; 9] = [
    set("Path", Item::AprsPath),
    typed("Custom path", TextFor::Path, "Your own path, like WIDE2-2: MENU types it."),
    set("TX delay", Item::TxDelay),
    set("Deviation", Item::Deviation),
    grey("FX.25 on TX", NOT_YET),
    set("Mute speaker", Item::MutePackets),
    grey("Shared VHF", "one receiver here"),
    grey("Decode log", NOT_YET),
    open("Auto reply", Screen::Group(PAGE_REPLY), "Answers messages while you're away."),
];

/// MENU 0 5 9 9: Ferrite's page of the auto reply.
static REPLY: [Ent; 4] = [
    set("Auto reply", Item::AutoReply),
    typed("Reply to", TextFor::ReplyTo, "* is everyone, Q0ABC* every SSID of it."),
    set("Delay", Item::ReplyDelay),
    typed("Message", TextFor::ReplyText, "With none, nothing is sent."),
];

static G6: [Ent; 9] = [
    set("GPS", Item::Gps),
    open("Position", Screen::GpsPos, "Fix, satellites, position, grid."),
    set("Coordinates", Item::CoordFmt),
    set("Units", Item::Units),
    set("Time zone", Item::Tz),
    set("Clock", Item::Clock),
    open("Waypoints", Screen::Waypoints, "Marked places; go to one."),
    set("GPS off during", Item::GpsRxTx),
    open("Fixed position", Screen::PosEntry, "Used when there is no fix."),
];

static G7: [Ent; 9] = [
    open("Theme", Screen::Group(71), "The theme, and the Colour theme's colour."),
    set("Layout", Item::Layout),
    open("Display", Screen::Group(73), "The S-meter, the startup screen, airband channels."),
    open("Backlight", Screen::Group(74), "Timeout, brightness, wake, dim."),
    open("Sounds", Screen::Group(75), "Beeps, alerts, a message's sound, talk permit."),
    set("LEDs", Item::Leds),
    open("Power saving", Screen::Group(77), "Battery Save, Low Power Mode."),
    set("Auto power off", Item::AutoOff),
    set("Menu timeout", Item::MenuTime),
];

/// MENU 0 7 1.
static G71: [Ent; 2] = [set("Theme", Item::Theme), set("Colour", Item::Color)];

/// MENU 0 7 3.
static G73: [Ent; 5] = [set("S-meter", Item::MeterDbm), set("Power-on text", Item::PowerOn), set("Boot screen", Item::BootScreen), set("Picture time", Item::PicTime), set("Airband 8.33", Item::AirFreq)];

/// MENU 0 7 4.
static G74: [Ent; 7] = [
    set("Timeout", Item::Light),
    set("Brightness", Item::Bright),
    set("On transmit", Item::TxLight),
    set("Wake on", Item::Wake),
    set("Key light", Item::KeyLight),
    set("Dim", Item::Dim),
    set("Dark after", Item::DimOff),
];

/// MENU 0 7 5.
static G75: [Ent; 9] = [
    set("Key beep", Item::Beep),
    set("Beep volume", Item::BeepVol),
    set("Alert tones", Item::AlertTones),
    set("Arrival tone", Item::ArrivalTone),
    set("Message sound", Item::MsgSound),
    set("Message volume", Item::MsgVol),
    open("Talk permit", Screen::Permit, "Tones on your speaker as you key up; never sent."),
    set("Permit volume", Item::PermitVol),
    grey("RX noise gate", "not proven here"),
];

/// MENU 0 7 7.
static G77: [Ent; 3] = [set("Battery Save", Item::BattSave), set("Low Power Mode", Item::Lpm), set("Auto below", Item::LpmBelow)];

static G8: [Ent; 8] = [
    set("Timeout", Item::Tot),
    grey("VOX", "not proven here"),
    open("Mic gain", Screen::Group(83), "How loud you are on air."),
    set("End tone", Item::EndTone),
    open("DTMF", Screen::Group(85), "Dialer, memories, timing."),
    open("Callsign and ID", Screen::Group(86), "Your callsign, and CW ID."),
    set("Busy lockout default", Item::BusyLock),
    open("Advanced", Screen::Group(88), "Tail, Extend TX, audio filters."),
];

/// MENU 0 8 3.
static G83: [Ent; 2] = [set("Radio mic", Item::MicGain), grey("Speaker mic", "same input here")];

/// MENU 0 8 5.
static G85: [Ent; 5] = [
    open("Dialer", Screen::Dtmf, "Type digits and send them as tones."),
    open("Memories", Screen::DtmfMems, "16 stored sequences."),
    set("Speed", Item::DtmfMs),
    set("Sidetone", Item::Sidetone),
    set("Start delay", Item::DtmfDelay),
];

/// MENU 0 8 6.
static G86: [Ent; 2] = [typed("Callsign", TextFor::Callsign, "The status bar shows it until the clock is set."), set("CW ID", Item::CwId)];

/// MENU 0 8 8.
static G88: [Ent; 9] = [
    set("Subtone level", Item::ToneLevel),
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
    open("PIN and lock", Screen::Group(93), "PIN lock, channel-only mode."),
    set("Region", Item::Region),
    grey("Squelch", "the chip decides"),
    open("SSB patch", Screen::Status, "USB, LSB and CW below 30 MHz need it."),
    open("Setup and reset", Screen::Group(97), "Everything as new but the calibration."),
    open("About", Screen::About, "Version, hardware, licence."),
    grey("Advanced", LEFT_OUT),
];

/// MENU 0 9 1.
static G91: [Ent; 4] = [
    set("Auto lock", Item::AutoLock),
    open("Key test", Screen::KeyTest, "Shows each key as you press it."),
    open("Shortcuts", Screen::Help, "The keys on home, and what holding one does."),
    grey("PTT B", "one PTT here"),
];

static OHEARD: [Ent; 8] = [
    open("Messages", Screen::Msgs, "Messages sent to you and by you."),
    open("Heard", Screen::Heard, "The stations heard, the newest first."),
    open("Sent", Screen::Sent, "Your beacons since power-on, and who repeated them."),
    does("Beacon now", Do::BeaconNow, "Sends your position once (needs a callsign)."),
    open("Event log", Screen::Events, "Every decode and alert."),
    does("Clear the heard list", Do::ClearHeard, "Stations return when heard."),
    open("APRS settings", Screen::Group(5), "Beacon, path, symbol, frequency."),
    open("Traffic", Screen::Traffic, "Every packet heard lately, newest first."),
];

static OMSGS: [Ent; 8] = [
    does("Write a message", Do::WriteMsg, "To a callsign: # in the list too."),
    open("Quick messages", Screen::QuickMsgs, "Nine short texts, shown on an empty message."),
    open("Contacts", Screen::Contacts, "The stations you saved, by name."),
    does("Mark all read", Do::ReadAll, "No message counts as new then."),
    does("Delete chat", Do::DeleteChat, "Every message with this station."),
    does("Delete all messages", Do::DeleteAll, "Those to you and by you. Asks first."),
    open("APRS settings", Screen::Group(5), "Beacon, path, symbol, frequency."),
    set("Message retries", Item::Retries),
];

static OCHAT: [Ent; 7] = [
    does("Stop sending", Do::Stop, "No more tries of your message."),
    does("Send again", Do::Again, "Your message once more, as new."),
    does("Delete message", Do::Delete, "The one selected."),
    does("Delete chat", Do::DeleteChat, "Every message with this station."),
    open("Quick messages", Screen::QuickMsgs, "Nine short texts, shown on an empty message."),
    open("Contacts", Screen::Contacts, "The stations you saved, by name."),
    open("APRS settings", Screen::Group(5), "Beacon, path, symbol, frequency."),
];

static OBOOK: [Ent; 3] = [
    does("Edit name", Do::Rename, "The callsign stays."),
    does("Delete", Do::DeleteContact, "Its messages stay."),
    does("Station", Do::Station, "What it last said of itself."),
];

static OSTATION: [Ent; 2] = [does("Message", Do::Message, "MENU on the page too."), does("Save contact", Do::Rename, "With a name of your choice.")];

/// MENU 0 9 3.
static G93: [Ent; 3] = [set("PIN lock", Item::PinMode), set("Channel-only mode", Item::ChanOnly), open("Change PIN", Screen::Pin(0), "Type a new PIN; the old one first.")];

/// MENU 0 9 7.
static G97: [Ent; 2] = [grey("Run setup again", NOT_YET), open("Reset", Screen::Confirm, "Everything but calibration.")];

}

/// A menu's rows as they are now: Quick's go with the slot.
pub(crate) fn list(app: &App, s: Screen) -> &'static [Ent] {
    let sl = app.slots[app.active as usize];
    if s == Screen::Quick && sl.mode == 6 && si_receives(sl.f, 6) {
        QUICK_FM.get()
    } else {
        entries(s)
    }
}

pub(crate) fn entries(s: Screen) -> &'static [Ent] {
    match s {
        Screen::Quick => QUICK.get(),
        Screen::More => MORE.get(),
        Screen::Group(g) => group(g).2.get(),
        _ => &[],
    }
}

struct Group(Label, Label, Rows);

fn group(g: u8) -> &'static Group {
    PLACE.get(g as usize).and_then(|&p| GROUP.get(p as usize)).unwrap_or(&GROUP[0])
}

macro_rules! groups {
    ($($g:literal => $title:literal, $short:literal, $rows:ident;)*) => {
        /// Their words, to be put together with the others ([`crate::labels`]).
        pub(crate) const GROUPS: &[&str] = &["Menu", $($title, $short),*];
        /// No group's, then theirs.
        static GROUP: [Group; GROUPS.len() / 2 + 1] = [Group(word(""), word("Menu"), Rows(0, 0)), $(Group(word($title), word($short), $rows)),*];
        /// Each one's place there, by its number.
        static PLACE: [u8; 111] = {
            let (n, mut p, mut i) = ([$($g as usize),*], [0; 111], 0);
            while i < n.len() {
                p[n[i]] = i as u8 + 1;
                i += 1;
            }
            p
        };
    };
}

// A group's title, its short name for the status bar, and its rows; the number is its MENU 0 path, 74 for 0 7 4.
groups! {
    1 => "Watch and scan", "Scan", G1;
    17 => "Advanced", "Scan", G17;
    2 => "Channels", "Channels", G2;
    26 => "FM broadcast", "FM", G26;
    3 => "Tools", "Tools", G3;
    31 => "Band scope", "Band scope", G31;
    4 => "Decoders and alerts", "Decoders", G4;
    42 => "POCSAG", "POCSAG", G42;
    5 => "APRS", "APRS", G5;
    55 => "My station", "Station", G55;
    56 => "Beacon", "Beacon", G56;
    57 => "Digipeat", "Digipeat", G57;
    59 => "Advanced", "Advanced", G59;
    6 => "GPS and time", "Time", G6;
    7 => "Display, sound, power", "Display", G7;
    71 => "Theme", "Theme", G71;
    73 => "Display", "Display", G73;
    74 => "Backlight", "Backlight", G74;
    75 => "Sounds", "Sounds", G75;
    77 => "Power saving", "Power", G77;
    8 => "Transmit", "Transmit", G8;
    83 => "Mic gain", "Mic gain", G83;
    85 => "DTMF", "DTMF", G85;
    86 => "Callsign and ID", "Callsign", G86;
    88 => "Advanced", "Advanced", G88;
    9 => "System", "System", G9;
    91 => "Keys and lock", "Keys", G91;
    101 => "APRS heard", "APRS", OHEARD;
    102 => "Messages", "APRS", OMSGS;
    103 => "Message", "APRS", OCHAT;
    104 => "Contact", "APRS", OBOOK;
    105 => "Station", "APRS", OSTATION;
    110 => "Auto reply", "Reply", REPLY;
    93 => "PIN and lock", "PIN", G93;
    97 => "Setup and reset", "Setup", G97;
}

pub(crate) fn group_title(g: u8) -> &'static str {
    group(g).0.get()
}

pub(crate) fn group_short(g: u8) -> &'static str {
    group(g).1.get()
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
        Screen::Group(PAGE_REPLY) => ufmt::uwrite!(out, "MENU 0 5 9 9 {}", n),
        Screen::Group(100..) => ufmt::uwrite!(out, "MENU {}", n),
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

/// A setting's value in a row; a custom path itself, and a TX delay as it is (Console's may be between two of the list's).
fn value(app: &App, it: Item) -> Val {
    match it {
        Item::AprsPath => Buf::from(app.acfg.path_name()),
        Item::TxDelay => {
            let mut b = Buf::new();
            let _ = ufmt::uwrite!(b, "{} ms", app.acfg.txdelay_10ms() as u16 * 10);
            b
        }
        _ => value_text(it, app.get(it)),
    }
}

/// A typed one's, its start when it is long (APRS-50).
fn typed_text(app: &App, t: TextFor) -> Val {
    match crate::acfg::text(app, t) {
        b"" => Buf::from(if matches!(t, TextFor::Path | TextFor::ReplyText) { b"None" as &[u8] } else { b"Empty" }),
        b"*" => Buf::from(b"Everyone (*)" as &[u8]),
        s if s.len() <= 16 => Buf::from(s),
        s => {
            let mut b = Buf::from(&s[..13]);
            b.push(b"...");
            b
        }
    }
}

pub(crate) fn row_value(app: &App, e: &Ent) -> Val {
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
            v.push(if o.is_empty() { b"Simplex" as &[u8] } else { o.as_bytes() });
        }
        Act::Set(Item::FmAgc) if app.set.fm_agc == 0 => v.push(b"Auto"),
        // (a radio without a receiver: a grey row and no more, as Ferrite's)
        Act::Set(Item::Gps | Item::GpsRxTx | Item::ArrivalTone) if greyed(app, e).is_some() => {}
        Act::Set(it) => v = value(app, it),
        Act::Open(Screen::Zones | Screen::Group(2)) => {
            let z = matches!(e.act, Act::Open(Screen::Zones));
            let _ = ufmt::uwrite!(v, "{} {}", if z { app.store.zones() } else { app.store.count() }, if z { "zones" } else { "used" });
        }
        Act::Open(Screen::Group(1)) => v.push(if app.scan.on { "Scanning" } else { labels::choice(Item::Watch, app.vals[Item::Watch as usize]) }.as_bytes()),
        Act::Open(Screen::Group(8)) => v.push(b"Ready"),
        Act::Open(s @ (Screen::Ranges | Screen::Skips)) => {
            let skips = s == Screen::Skips;
            let n = if skips { app.scan.kept() } else { app.store.presets() as usize };
            let _ = match (n, skips) {
                (0, _) => ufmt::uwrite!(v, "{}", if skips { "Empty" } else { "None" }),
                (1, false) => ufmt::uwrite!(v, "1 preset"),
                _ => ufmt::uwrite!(v, "{} {}", n, if skips { "skipped" } else { "presets" }),
            };
        }
        // Quick's More, and a broadcast's Saved stations
        Act::Open(Screen::More | Screen::Channels(_)) => v.push(b">"),
        Act::Open(Screen::Status) => v.push(crate::ssb::text(app.ssb.state).as_bytes()),
        Act::Open(Screen::Permit) => v.push(if app.set.permit_on { b"On" as &[u8] } else { b"Off" }),
        Act::Open(Screen::Group(91)) if app.vals[Item::AutoLock as usize] == 0 => v.push(b"Manual lock"),
        // a group's row shows its first setting, as Ferrite's (DTMF's its speed)
        Act::Open(Screen::Group(g @ (5 | 17 | 55..=57 | 59 | 6 | 31 | 71 | 73..=75 | 77 | 83 | 85 | 91 | PAGE_REPLY | 93))) => {
            let it = match g {
                17 => Item::PauseTime,
                5 => Item::AprsMode,
                55 => Item::Ssid,
                56 => Item::Beacon,
                57 => Item::Digi,
                59 => Item::AprsPath,
                PAGE_REPLY => Item::AutoReply,
                6 if app.gps.seen => Item::Gps,
                6 => Item::Clock,
                31 => Item::ScopeBars,
                71 => Item::Theme,
                73 => Item::MeterDbm,
                74 => Item::Light,
                75 => Item::Beep,
                77 => Item::BattSave,
                83 => Item::MicGain,
                85 => Item::DtmfMs,
                93 => Item::PinMode,
                _ => Item::AutoLock,
            };
            v = value(app, it);
        }
        Act::Pages if app.pager.unread > 0 => _ = ufmt::uwrite!(v, "{} new", app.pager.unread),
        Act::Open(Screen::Group(42)) if !app.set.pocsag_on => v.push(b"Off"),
        Act::Number(For::Pager) | Act::Open(Screen::Group(42)) => v.push(ferrite_ui::widgets::freq3(app.set.pocsag_freq).as_bytes()),
        Act::Number(_) if app.set.pocsag_cap == 0 => v.push(b"None"),
        Act::Number(_) => _ = ufmt::uwrite!(v, "{}", app.set.pocsag_cap),
        Act::Open(Screen::Group(86)) => v = typed_text(app, TextFor::Callsign),
        Act::Type(t) => v = typed_text(app, t),
        Act::Open(Screen::Group(9)) => v.push(concat!("v", crate::build!()).as_bytes()),
        Act::Open(Screen::PosEntry) if app.set.fixed_on => v.push(&crate::geo::grid(app.set.fixed)),
        Act::Open(Screen::PosEntry) => v.push(b"None"),
        Act::Open(Screen::Smart) if app.gps.seen => v.push(crate::smart::preset(app).as_bytes()),
        Act::SaveChan => v.push(if app.slots[app.active as usize].chan.is_some() { b"Edit" as &[u8] } else { b"Save as channel" }),
        _ => {}
    }
    v
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let s = app.cur().s;
    let n = list(app, s).len();
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => app.move_sel(n, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => app.move_sel(n, 1),
        Ev::Short(Key::Digit(d)) => {
            let i = match (s, d) {
                (Screen::More, 0) => return app.go(Screen::Status), // Ferrite's MENU 0 0
                (Screen::Group(100..PAGE_REPLY), 0) => return app.go(Screen::More),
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
        // the GPS receiver's own page, on any radio: is there one, and what does it say (docs/GPS.md)
        Ev::Long(Key::Menu) if s == Screen::Group(6) => app.go(Screen::GpsRx),
        _ => {}
    }
}

/// The first row shown and the row selected, of `n`: Quick gets shorter under them when Console tunes the slot to a
/// broadcast meanwhile (v0.80: that had been a restart).
fn place(app: &App, n: usize) -> (usize, usize) {
    let (top, sel) = (app.cur().top as usize, app.cur().sel as usize);
    if sel < n { (top, sel) } else { (keep_visible(n - 1, 0, ROWS), n - 1) }
}

/// Why the row does nothing: this radio lacks it, or its slot does now (MENU-14).
pub(crate) fn greyed(app: &App, e: &Ent) -> Option<&'static str> {
    match e.act {
        Act::Grey => Some(helptext::why(e.text)),
        Act::Set(it) => app.greyed(it),
        Act::Open(Screen::Tones) => app.greyed(Item::Tones),
        Act::Open(Screen::GpsPos | Screen::Waypoints | Screen::Smart) if !app.gps.seen => Some(NO_GPS),
        _ => None,
    }
}

/// The help box's words for a row: why it does nothing, or its help.
pub(crate) fn words<'a>(app: &App, e: &Ent, b: &'a mut [u8; helptext::MAX]) -> &'a [u8] {
    match greyed(app, e) {
        Some(why) => why.as_bytes(),
        None if app.gps.seen && matches!(e.act, Act::Open(Screen::Group(6))) => b"The receiver, position, waypoints, clock.",
        None => helptext::read(e.text, b),
    }
}

fn activate(app: &mut App, i: usize) {
    let e = &list(app, app.cur().s)[i];
    // a page's options go as one is chosen, back to the page
    if matches!(app.cur().s, Screen::Group(100..PAGE_REPLY)) && !e.act.is_grey() {
        app.back();
        if e.act.opens(app.cur().s) {
            return;
        }
    }
    match e.act {
        Act::Do(d) => {
            if app.job(Screen::AprsDo, &[d as u8], &mut []).is_none() {
                app.note(e.name(), "not now");
            }
        }
        Act::Set(it) => edit::open(app, it),
        Act::Open(Screen::Pin(_)) => crate::pin::change(app),
        Act::Open(Screen::Confirm) => crate::zones::ask(app, crate::zones::Ask::Reset(false)),
        Act::Open(Screen::Save) => crate::save::open(app, true),
        Act::Open(Screen::Tones) => crate::tones::open(app),
        Act::Open(Screen::Dtmf) => crate::dtmf::open(app, crate::dtmf::PLAIN),
        Act::Open(Screen::Counter) => crate::counter::open(app),
        Act::Open(Screen::Scope) => crate::scope::open(app),
        Act::Open(Screen::ToneSearch) => crate::tsearch::open(app),
        Act::Open(Screen::Fox) => crate::fox::open(app),
        Act::Open(Screen::Hf) => {
            if app.serve(Screen::Hf, crate::ranges::Job::Start).is_err() {
                app.note("HF mode", "Page missing: install again");
            }
        }
        Act::Open(Screen::PosEntry) => crate::posentry::open(app),
        // 0 9 6: Status, at the patch's row
        Act::Open(Screen::Status) => {
            app.go(Screen::Status);
            app.set_sel(crate::info::SSB_ROW);
        }
        // HF mode's slot isn't theirs to take
        Act::Open(Screen::Crossband | Screen::Sats | Screen::Acars) if app.hf.on => app.note("Not in HF mode", "EXIT leaves"),
        Act::Open(s) => match greyed(app, e) {
            Some(why) => app.note(e.name(), why),
            None => app.go(s),
        },
        Act::Pages => crate::log::pages(app),
        Act::Number(what) => crate::entry::open(app, what, None),
        Act::Grey => app.note(e.name(), helptext::why(e.text)),
        Act::Type(t) => {
            let c = Buf::<{ crate::aprs::TEXT }>::from(crate::acfg::text(app, t));
            crate::text::open(app, t, c.as_bytes())
        }
        // v0.43, MENU 8: the channel editor on a channel (EDIT-2), save as a channel on a VFO (VFO-9)
        Act::SaveChan if app.slots[app.active as usize].chan.is_some() => crate::chedit::open(app),
        Act::SaveChan => crate::save::open(app, false),
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let nav = app.cur();
    let ents = list(app, nav.s);
    let n = ents.len();
    if d == Draw::Full {
        all_dirty(app);
        match nav.s {
            Screen::Quick => slot_line(app, lcd),
            Screen::More => header(lcd, b"Settings", b"MENU 0"),
            Screen::Group(g) => {
                let mut p = Buf::<16>::new();
                let _ = match g {
                    PAGE_REPLY => ufmt::uwrite!(p, "MENU 0 5 9 9"),
                    100.. => ufmt::uwrite!(p, "0 More"),
                    10.. => ufmt::uwrite!(p, "MENU 0 {} {}", g / 10, g % 10),
                    _ => ufmt::uwrite!(p, "MENU 0 {}", g),
                };
                header(lcd, group_title(g).as_bytes(), p.as_bytes());
            }
            _ => {}
        }
    }
    let (top, sel) = place(app, n);
    for vi in 0..ROWS {
        let i = top + vi;
        if i >= n {
            // (cleared together, and each to be drawn again when the list is longer)
            if (vi..ROWS).fold(false, |c, r| dirty(app, r, 1) | c) {
                clear_rows(lcd, vi);
            }
            break;
        }
        let e = &ents[i];
        let v = row_value(app, e);
        let (k, on, grey) = (num(nav.s, i, n), i == sel, greyed(app, e).is_some());
        // a move draws the row it left and the one it came to (all of them when the list scrolled: `top`)
        if dirty(app, vi, hash(&[e.name().as_bytes(), v.as_bytes(), &[k, on as u8, grey as u8, top as u8, n as u8]])) {
            row(lcd, vi, Some(k), e.name().as_bytes(), v.as_bytes(), on, grey, cue(top, n));
        }
    }
    let mut p = Buf::<16>::new();
    path(nav.s, num(nav.s, sel, n), &mut p);
    let mut b = [0; helptext::MAX];
    let t = words(app, &ents[sel], &mut b);
    if dirty(app, ROWS, hash(&[t, p.as_bytes()])) {
        help(lcd, t, p.as_bytes());
    }
}
