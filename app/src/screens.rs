//! What is fixed about each screen, in one place: its name in the readback (LINK-19: Console reads it, so it never changes), the
//! status bar's title and the hint bar (at most three key + label pairs: Ferrite's KEY-9, the RT-880's own key names). Where one
//! depends on more than the screen, that is asked first: [`App::name`](crate::App::name) and [`App::hints`](crate::App::hints).
use crate::labels::{word, Hints, Label};
use crate::Screen;

pub(crate) struct About {
    pub id: Label,
    pub title: Label,
    pub hints: Hints,
}

const UD: &str = "\x18\x19";

macro_rules! screens {
    ($($s:ident $(($p:tt))?: $id:literal, $title:literal, $hints:expr;)*) => {
        #[derive(Clone, Copy)]
        enum At {
            $($s,)*
        }
        const fn at(s: Screen) -> usize {
            match s {
                $(Screen::$s $(($p))? => At::$s as usize,)*
            }
        }
        static SCREENS: [About; [$(At::$s),*].len()] = [$(About { id: word($id), title: word($title), hints: Hints::of(&$hints) },)*];
    };
}

// (in the order of `Screen`: the place is then its own number. No title: another says it, or it is no screen of its own.)
screens! {
    Home: "Home", "", [("EXIT", "Slot"), ("MENU", "Quick"), (UD, "Tune")];
    Quick: "Quick", "Quick", [(UD, "Move"), ("MENU", "Open"), ("EXIT", "Back")];
    More: "More", "More", [(UD, "Move"), ("MENU", "Open"), ("EXIT", "Back")];
    Group(_): "Group", "", [(UD, "Move"), ("MENU", "Open"), ("EXIT", "Back")];
    Edit(_): "Edit", "", [(UD, "Change"), ("MENU", "Keep"), ("EXIT", "Undo")];
    Entry: "Entry", "Freq", [("*", "Point"), ("MENU", "Go"), ("EXIT", "Delete")];
    Zones: "Zones", "Zones", [("MENU", "Open"), ("Hold MENU", "Edit"), ("#", "New")];
    Channels(_): "Channels", "Channels", [("MENU", "Tune"), ("#", "Skip"), ("*", "Delete")];
    Zone(_): "Zone", "Zone", [(UD, "Move"), ("MENU", "Next"), ("#", "Reset")];
    Confirm: "Confirm", "Delete", [("MENU", "Delete"), ("EXIT", "Cancel")];
    Dtmf: "Dtmf", "DTMF", [("0-9*#", "Type"), ("MENU", "Send"), ("EXIT", "Delete")];
    DtmfMems: "DtmfMems", "DTMF mem", [("MENU", "Open"), ("#", "Name"), ("*", "Clear")];
    Events: "Log", "Events", [("MENU", "Open"), ("*", "Clear"), ("SIDE2", "Source")];
    Event: "Log", "Event", [(UD, "Next"), ("#", "Go"), ("EXIT", "List")];
    Msgs: "Msgs", "Messages", [("MENU", "Open"), ("#", "New"), ("Hold MENU", "More")];
    Msg: "Msgs", "Message", [("MENU", "Reply"), (UD, "Next"), ("EXIT", "List")];
    Heard: "Heard", "Heard", [(UD, "Move"), ("MENU", "Open"), ("Hold MENU", "More")];
    Station: "Heard", "APRS", [("MENU", "Msg"), (UD, "Next"), ("Hold MENU", "More")];
    Acars: "ACARS", "ACARS", [("MENU", "Open"), ("#", "Freq"), ("SIDE2", "Scan")];
    AcarsMsg: "ACARS", "ACARS", [(UD, "Next"), ("EXIT", "List")];
    Traffic: "Traffic", "Traffic", [(UD, "Move"), ("MENU", "Open"), ("EXIT", "Back")];
    Contacts: "Contacts", "Contacts", [("MENU", "Msg"), ("#", "New"), ("Hold MENU", "More")];
    Sent: "Sent", "Sent", [(UD, "Move"), ("EXIT", "Back")];
    Scan: "Scan", "Scan", [(UD, "Direction"), ("MENU", "Hits"), ("SIDE2", "Stop")];
    Hits: "Hits", "Hits", [("MENU", "Tune"), ("Hold 9", "Save"), ("EXIT", "Back")];
    Ranges: "Ranges", "Ranges", [("MENU", "Edit"), ("SIDE2", "Scan"), ("#", "New")];
    Range(_): "Range", "Range", [(UD, "Move"), ("MENU", "Next"), ("EXIT", "Done")];
    Skips: "Skips", "Skips", [("MENU", "Unskip"), ("#", "Clear"), ("EXIT", "Back")];
    Lists: "Local", "Local", [];
    Near: "Local", "Local", [];
    Status: "Status", "Status", [(UD, "Move"), ("EXIT", "Back")];
    About: "About", "About", [(UD, "Move"), ("EXIT", "Back")];
    KeyTest: "KeyTest", "Key test", [("Hold EXIT", "Back")];
    Help: "Help", "Keys", [(UD, "Move"), ("EXIT", "Back")];
    // TONE-2.1 on the RT-880's keys: * the mode (Ferrite's ◀▶), SIDE2 + ▲▼ the value (its knob)
    Tones: "Tones", "Tones", [(UD, "RX/TX"), ("*", "Mode"), ("MENU", "Keep")];
    Counter: "Counter", "Counter", [("MENU", "To VFO"), ("#", "Hold"), ("EXIT", "Back")];
    Emergency: "Emergency", "Distress", [("PTT", "Transmit"), ("EXIT", "Cancel")];
    Scope: "Scope", "Scope", [("PTT", "Talk"), ("EXIT", "Stop"), ("MENU", "Go")];
    ToneSearch: "ToneSearch", "Search", [("EXIT", "Cancel")];
    Fox: "Fox hunt", "Fox hunt", [(UD, "Length"), ("1", "Reset"), ("2", "Peak")];
    Hf: "HF", "HF", [("MENU", "Memory"), ("Hold MENU", "More")];
    HfRecent: "HF recent", "HF recent", [("MENU", "Tune"), ("#", "Clear"), ("EXIT", "Back")];
    ChEdit: "ChEdit", "Edit", [(UD, "Pick"), ("MENU", "Next"), ("EXIT", "Done")];
    Text: "Text", "Text", [("#", "ABC"), ("MENU", "Keep"), ("EXIT", "Back")];
    Save: "Save", "Save", [(UD, "Move"), ("MENU", "Save"), ("EXIT", "Cancel")];
    Tx: "Transmit", "TX", [("PTT", "Release to stop")];
    PosEntry: "PosEntry", "Position", [(UD, "Move"), ("MENU", "Type"), ("#", "Clear")];
    AprsIn: "PosEntry", "", [];
    AprsHeard: "PosEntry", "", [];
    AprsTraffic: "PosEntry", "", [];
    AprsOut: "PosEntry", "", [];
    AprsBeacon: "PosEntry", "", [];
    AprsTake: "PosEntry", "", [];
    AprsKeep: "PosEntry", "", [];
    AprsDo: "PosEntry", "", [];
    AprsAsk: "PosEntry", "", [];
    AprsDigi: "PosEntry", "", [];
    QuickMsgs: "Quick messages", "Quick", [("MENU", "Edit"), ("#", "Factory"), ("EXIT", "Back")];
    StationTop: "PosEntry", "", [];
    Crossband: "Crossband", "Repeater", [(UD, "Move"), ("MENU", "Change"), ("#", "Start")];
    Repeat: "Crossband", "Repeater", [("Any key", "Stop"), ("SIDE1", "Listen")];
    Sats: "SatList", "Passes", [("MENU", "Open"), ("#", "Alarm"), ("*", "Satellite")];
    SatPass: "SatPass", "Passes", [(UD, "Trim"), ("1-5", "Mode"), ("0", "Point")];
    SatPoint: "SatPoint", "Passes", [("0", "Plot"), ("#", "Alarm"), ("EXIT", "Back")];
    SatOpts: "SatOptions", "Passes", [("MENU", "Change"), ("EXIT", "Back")];
    SatAlarm: "SatAlarm", "Passes", [("MENU", "Set"), (UD, "Move"), ("EXIT", "Cancel")];
    GpsPos: "Position", "GPS", [("MENU", "Next"), ("#", "Mark"), ("EXIT", "Back")];
    GpsSky: "Satellites", "Sky", [("MENU", "Next"), ("#", "Mark"), ("EXIT", "Back")];
    Waypoints: "Waypoints", "Waypoint", [("MENU", "Go"), ("#", "Mark"), ("EXIT", "Back")];
    GoTo: "Go to", "Go to", [(UD, "Next"), ("#", "Mark"), ("EXIT", "List")];
    WpOpts: "Options", "Options", [(UD, "Move"), ("MENU", "Pick"), ("EXIT", "Back")];
    GpsRx: "Receiver", "Receiver", [("#", "Next"), ("EXIT", "Back")];
    Smart: "Smart beacon", "Smart", [(UD, "Move"), ("MENU", "Change"), ("EXIT", "Back")];
    Permit: "Talk permit", "Permit", [(UD, "Step"), ("MENU", "Hear"), ("#", "On/off")];
    Pin(_): "PIN", "PIN", [("MENU", "Done"), ("EXIT", "Delete")];
    Alert: "Alert", "Alert", [("MENU", "Silence"), ("EXIT", "Close")];
    Cable: "Home", "", [("Hold EXIT", "Back")];
}

pub(crate) fn about(s: Screen) -> &'static About {
    &SCREENS[at(s)]
}
