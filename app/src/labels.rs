//! The screens' short words as the image has them: one text with every word in it once, and two bytes for each use (where
//! it starts and how long it is) in place of the eight of a `&str`. They are written where they are used, as before, and
//! put together here as this is compiled; a word that isn't in its list doesn't compile. In the image, not on the SPI
//! flash: names and choices never depend on that.
use crate::helptext::{add, cut, find, Pack, CAP, COUNT, EVERY};
use crate::menu::{GROUPS, TABLES};
use crate::model::{tone_text, Item, Opts, DEMO, TONE_IDS};
use crate::{posentry, ranges, text, zones};
use ferrite_ui::text::Buf;

/// Where a word is: its start (12 bits), its length (4 bits; one of `ENDED` letters or more ends at a 0).
#[derive(Clone, Copy)]
pub(crate) struct Label([u8; 2]);
const AT: u32 = 12;
const ENDED: usize = 15;
/// The longest word.
const LONG: usize = 23;

impl Label {
    const fn of(p: &Pack, t: &str) -> Label {
        let n = if t.len() < ENDED { t.len() } else { ENDED };
        match find(p, t.as_bytes(), n == ENDED) {
            Some(at) if at < 1 << AT && t.len() <= LONG => Label(((at | n << AT) as u16).to_le_bytes()),
            _ => panic!("a word that isn't in its list, or too long for one"),
        }
    }

    /// The word, one of [`WORDS`].
    pub(crate) fn get(self) -> &'static str {
        self.text(WORDS_TEXT)
    }

    /// The word, of the text it was made from.
    #[inline(never)]
    fn text(self, all: &'static str) -> &'static str {
        let w = u16::from_le_bytes(self.0) as usize;
        let at = w & ((1 << AT) - 1);
        let t = all.get(at..).unwrap_or("");
        let n = match w >> AT {
            ENDED => t.bytes().position(|b| b == 0).unwrap_or(0),
            n => n,
        };
        t.get(..n).unwrap_or("")
    }
}

/// Where a word of [`WORDS`] is, as this is compiled.
pub(crate) const fn word(t: &str) -> Label {
    Label::of(&WORDS, t)
}

/// The words of `l` that are `n` long, after `p`, unless they are in it.
const fn some(mut p: Pack, l: &[&str], n: usize) -> Pack {
    let mut i = 0;
    while i < l.len() {
        if l[i].len() == n {
            p = add(p, l[i], n >= ENDED);
        }
        i += 1;
    }
    p
}

const fn labels<const N: usize>(p: &Pack, l: &[&str; N]) -> [Label; N] {
    let (mut o, mut i) = ([Label([0; 2]); N], 0);
    while i < N {
        o[i] = Label::of(p, l[i]);
        i += 1;
    }
    o
}

/// The hint bar's keys, and what they do.
const KEYS: [&str; 18] = [
    "#", "*", "0", "0-9", "0-9*#", "1", "1-5", "2", "\x18\x19", "Any key", "EXIT", "Hold 9", "Hold EXIT", "Hold MENU",
    "MENU", "PTT", "SIDE1", "SIDE2",
];
const ACTS: [&str; 84] = [
    "Source", "Factory", "Insert", "Write",
    "E/W", "N/S", "+/-", "123", "ABC", "abc", "Alarm", "All", "Apply", "Back", "Cancel", "Case", "Change", "Channel", "Clear", "Close",
    "Delete", "Direction", "Done", "Edit", "Freq", "Go on", "Go", "Hear", "Hits", "Hold", "Inbox", "Keep", "Length", "List",
    "Listen", "Mark", "Marker", "Memory", "Mode", "More", "Move", "Msg", "Name", "New", "Next", "On/off", "Open", "Pause", "Peak",
    "Pick", "Plot", "Point", "Quick", "Release to stop", "Release", "Reply", "Reset", "RX only", "RX/TX", "Satellite",
    "Save", "Scan", "Seek", "Send", "Set", "Silence", "Skip always", "Skip", "Slot", "Start", "Step", "Stop", "Sym", "Talk",
    "To VFO", "Transmit", "Trim", "Tune", "TX too", "Type", "Undo", "Unskip", "Watch on", "Zones",
];
/// The screens' names, on the status bar (`App::name`) and in what Console reads back (readback.rs).
const SCREENS: [&str; 73] = [
    "Traffic", "Position", "PosEntry", "Contacts", "Sent",
    "Quick", "More", "Freq", "Zones", "Channels", "Zone", "Delete", "DTMF", "DTMF mem", "Messages", "Message", "Heard",
    "APRS", "Events", "Event", "Scan", "Status", "About", "Key test", "Keys", "Tones", "Counter", "Distress", "Scope",
    "Search", "Edit", "Text", "Repeater", "Save", "TX", "Home", "Group", "Entry", "Confirm", "Dtmf", "DtmfMems", "Log",
    "Hits", "Ranges", "Range", "Skips", "Msgs", "KeyTest", "Help", "Emergency", "ToneSearch", "ChEdit", "Transmit",
    "Fox hunt", "HF", "HF recent", "Crossband", "Passes", "SatList", "SatPass", "SatPoint", "SatOptions", "SatAlarm",
    "GPS", "Sky", "Waypoint", "Go to", "Options", "Receiver", "Permit", "Talk permit", "PIN", "Alert",
];
/// One of a hint's pairs has this many values, none among them.
const PAIR: usize = KEYS.len() * ACTS.len() + 1;
const _: () = assert!(PAIR <= 1625); // three in 32 bits

/// Every word but the settings' choices and the hint bar's, the longest first (a short one may be inside a longer): the
/// screens' names, the menus' rows and groups, the settings, a zone's rows, the
/// typing keys' characters, the demo channels.
const WORDS: Pack = {
    let (mut p, mut n) = (([0; CAP], 0), LONG);
    while n > 0 {
        p = some(p, &SCREENS, n);
        p = some(p, GROUPS, n);
        let mut i = 0;
        while i < DEMO.len() {
            p = some(p, &[DEMO[i].name], n);
            let mut k = 0;
            while k < DEMO[i].chans.len() {
                p = some(p, &[DEMO[i].chans[k].name], n);
                k += 1;
            }
            i += 1;
        }
        i = 0;
        while i < text::LEGENDS.len() {
            p = some(p, &text::LEGENDS[i], n);
            i += 1;
        }
        i = 0;
        while i < TABLES.len() {
            let mut k = 0;
            while k < TABLES[i].len() {
                p = some(p, &[TABLES[i][k].name], n);
                k += 1;
            }
            i += 1;
        }
        i = 0;
        while i < COUNT {
            p = some(p, &[EVERY[i].name()], n);
            i += 1;
        }
        i = 0;
        while i < zones::ROW.len() {
            p = some(p, &[zones::ROW[i].0], n);
            i += 1;
        }
        i = 0;
        while i < ranges::ROW.len() {
            p = some(p, &[ranges::ROW[i].0], n);
            i += 1;
        }
        p = some(p, &posentry::NAMES, n);
        n -= 1;
    }
    p
};
static WORDS_TEXT: &str = match core::str::from_utf8(&{ const B: [u8; WORDS.1] = cut(&WORDS); B }) {
    Ok(s) => s,
    Err(_) => panic!("not text"),
};
/// The settings' names.
static NAMES: [Label; COUNT] = {
    let (mut o, mut i) = ([Label([0; 2]); COUNT], 0);
    while i < COUNT {
        o[EVERY[i] as usize] = word(EVERY[i].name());
        i += 1;
    }
    o
};

/// A setting's name ([`Item::name`], as the image has it).
pub(crate) fn name(it: Item) -> &'static str {
    NAMES[it as usize].get()
}

/// The settings' choices and the hint bar's words, each once, the longest first.
const CHOICES: Pack = {
    let (mut p, mut n) = (([0; CAP], 0), LONG);
    while n > 0 {
        p = some(p, &KEYS, n);
        p = some(p, &ACTS, n);
        let mut i = 0;
        while i < COUNT {
            if let (Opts::List(l), false) = (EVERY[i].opts(), i == Item::Tones as usize) {
                p = some(p, l, n);
            }
            i += 1;
        }
        n -= 1;
    }
    p
};
static CHOICES_TEXT: &str = match core::str::from_utf8(&{ const B: [u8; CHOICES.1] = cut(&CHOICES); B }) {
    Ok(s) => s,
    Err(_) => panic!("not text"),
};

/// A setting's choices: where its list starts in `LIST` and how many there are; or a range's first number and its last,
/// with `RANGE` set.
#[derive(Clone, Copy)]
struct Opt([u8; 2], u8);
const RANGE: u8 = 0x80;

/// The lists one after another (the same list once), and each setting's.
const LISTS: ([&str; 512], usize, [Opt; COUNT]) = {
    let (mut l, mut n, mut o, mut i) = ([""; 512], 0, [Opt([0; 2], 0); COUNT], 0);
    while i < COUNT {
        o[i] = match EVERY[i].opts() {
            Opts::List(w) if i == Item::Tones as usize => Opt([0; 2], w.len() as u8),
            Opts::Range(lo, hi) => {
                assert!(hi < RANGE);
                Opt([lo, 0], hi | RANGE)
            }
            Opts::List(w) => {
                assert!(w.len() < RANGE as usize);
                let mut at = 0;
                while at < n && !here(&l, at, n, w) {
                    at += 1;
                }
                let mut k = 0;
                while at == n && k < w.len() {
                    l[n + k] = w[k];
                    k += 1;
                }
                n += k;
                Opt((at as u16).to_le_bytes(), w.len() as u8)
            }
        };
        i += 1;
    }
    (l, n, o)
};

/// Whether `w` is in `l`'s first `n`, from `at`.
const fn here(l: &[&str; 512], at: usize, n: usize, w: &[&str]) -> bool {
    let mut k = 0;
    while k < w.len() && at + k < n && same(l[at + k], w[k]) {
        k += 1;
    }
    k == w.len()
}

static OPTS: [Opt; COUNT] = LISTS.2;
static LIST: [Label; LISTS.1] = {
    let (mut o, mut i) = ([Label([0; 2]); LISTS.1], 0);
    while i < LISTS.1 {
        o[i] = Label::of(&CHOICES, LISTS.0[i]);
        i += 1;
    }
    o
};

/// A setting's choices ([`Item::opts`], as the image has it): how many a list has, or a range's numbers.
pub(crate) enum Pick {
    List(u8),
    Range(u8, u8),
}

pub(crate) fn opts(it: Item) -> Pick {
    let Opt(a, n) = OPTS[it as usize];
    if n & RANGE != 0 { Pick::Range(a[0], n & !RANGE) } else { Pick::List(n) }
}

/// A list setting's word for `v`, its last one past the end. The tones have none here: [`tone`].
pub(crate) fn choice(it: Item, v: u8) -> &'static str {
    let Opt(a, n) = OPTS[it as usize];
    LIST.get(u16::from_le_bytes(a) as usize + v.min(n.wrapping_sub(1)) as usize).map_or("", |l| l.text(CHOICES_TEXT))
}

/// `TONES` from its numbers: "Off", "T 88.5", "D 023N" (the cards' own have no space there).
pub(crate) fn tone(v: u8) -> Buf<20> {
    let w = TONE_IDS[(v as usize).min(TONE_IDS.len() - 1)];
    let t = tone_text(w);
    let (a, b): (&[u8], &[u8]) = match t.as_bytes() {
        [] => (b"Off", b""),
        [b'D', c @ ..] => (b"D ", c),
        c => (b"", c),
    };
    let mut o = Buf::from(a);
    o.push(b);
    o
}

static KEY: [Label; KEYS.len()] = labels(&CHOICES, &KEYS);
static ACT: [Label; ACTS.len()] = labels(&CHOICES, &ACTS);

/// The hint bar's pairs, at most three, as the digits of a number in base [PAIR]: from 1, the key's place in `KEYS` by `ACTS`'
/// length and its word's place there.
#[derive(Clone, Copy)]
pub(crate) struct Hints(u32);
/// Three of them, and how many there are.
pub(crate) struct Pairs([(&'static str, &'static str); 3], usize);

const fn place(l: &[&str], t: &str) -> usize {
    let mut i = 0;
    while i < l.len() {
        if same(l[i], t) {
            return i;
        }
        i += 1;
    }
    panic!("a hint's word that isn't in its list")
}

pub(crate) const fn same(a: &str, b: &str) -> bool {
    let (a, b, mut k) = (a.as_bytes(), b.as_bytes(), 0);
    while k < a.len() && k < b.len() && a[k] == b[k] {
        k += 1;
    }
    a.len() == b.len() && k == a.len()
}

impl Hints {
    pub(crate) const fn of(l: &[(&str, &str)]) -> Hints {
        assert!(l.len() <= 3);
        let (mut v, mut i) = (0, l.len());
        while i > 0 {
            i -= 1;
            v = v * PAIR as u32 + (place(&KEYS, l[i].0) * ACTS.len() + place(&ACTS, l[i].1)) as u32 + 1;
        }
        Hints(v)
    }

    pub(crate) fn pairs(self) -> Pairs {
        let (mut p, mut v) = (Pairs([("", ""); 3], 0), self.0);
        while let (Some(o), Some(i)) = (p.0.get_mut(p.1), (v as usize % PAIR).checked_sub(1)) {
            let of = |l: Option<&Label>| l.map_or("", |k| k.text(CHOICES_TEXT));
            *o = (of(KEY.get(i / ACTS.len())), of(ACT.get(i % ACTS.len())));
            p.1 += 1;
            v /= PAIR as u32;
        }
        p
    }
}

impl Pairs {
    pub(crate) fn all(&self) -> &[(&'static str, &'static str)] {
        self.0.get(..self.1).unwrap_or(&[])
    }
}
