//! The help box's words (a line or two for each setting and each menu): 3 KB that follow the digits in the part on the SPI
//! flash ([`crate::fonts`], [`crate::digits`]) instead of in the image. Each is written where it is used (`Item::help`,
//! menu.rs) and put together here as this is compiled; a menu row and a setting keep only where theirs is.
//!
//! Since v0.88 the other pages' explanations too ([`words`]) and the page of the keys (# on home).
//!
//! Without a good part (none, damaged, one being written, or the one of v0.72 to v0.84, which ends after the digits) the help
//! box shows the menu path alone, and the page of the keys is empty. Nothing else depends on them: names, values and why a
//! row is grey are in the image.
use crate::menu::{Act, TABLES};
use crate::model::{Item, ALL, ITEMS};
use crate::{digits, fonts, zones};
use ferrite_core::part::{self, HEADER, NAMES};
use ferrite_ui::assets::NAME_26;
use ferrite_ui::names;

/// Where a text is: from the start of its texts, and its length.
#[derive(Clone, Copy)]
pub(crate) struct At {
    at: u16,
    n: u8,
}

/// Room for the longest.
pub(crate) const MAX: usize = 124;
const CAP: usize = 6 * 1024;
type Pack = ([u8; CAP], usize);

/// The pages' explanations outside the menus.
pub(crate) mod words {
    use super::{at, At};
    pub(super) const ALL: [&str; 9] = [
        "MENU goes to it, EXIT deletes. For a frequency type all of it (145500), or * for the point (145*5).",
        "The repeater offset: 7*6 is 7.6. UP makes it +, DOWN -; MENU keeps it.",
        "Transmit here whatever RX is on. MENU keeps it, EXIT keeps the old shift.",
        "After three digits the point comes by itself; * types it sooner (98*5 is 98.5) or later (1296*). MENU tunes, EXIT deletes.",
        "MENU tunes the active slot to it; hold MENU edits it.",
        "Hold MENU: a zone's name and scan settings.",
        "MENU opens one; # names it; * clears it.",
        "Hold 1-4 for A-D. Hold MENU keeps it as a memory.",
        "RX and TX are set apart: any cross mode is a pair.",
    ];
    /// The entry of a channel's number, an offset, a TX frequency, a frequency.
    pub(crate) static ENTRY: [At; 4] = [at(false, ALL[0]), at(false, ALL[1]), at(false, ALL[2]), at(false, ALL[3])];
    pub(crate) const CHANNELS: At = at(false, ALL[4]);
    pub(crate) const ZONES: At = at(false, ALL[5]);
    pub(crate) const MEMORIES: At = at(false, ALL[6]);
    pub(crate) const DIALER: At = at(false, ALL[7]);
    pub(crate) const APART: At = at(false, ALL[8]);
}

/// HOME-10 (# on home): the keys, the RT-880's layout of Ferrite's (v0.31), and the digits held (KEY-11), Ferrite's names;
/// "HF" is a VFO below 30 MHz (home.rs's hf_key).
const KEYS: &str = "\
    EXIT|Next slot\
    |Hold EXIT|Zones\
    |MENU|Quick menu\
    |Hold MENU|More\
    |*|Mute; * * off\
    |Hold *|VFO / channel\
    |#|Keys; watch pause\
    |Hold #|Lock\
    |SIDE1|Monitor\
    |SIDE1 + UP/DN|Squelch\
    |SIDE2|Scan; seek on FM\
    |SIDE2 + UP/DN|Big steps\
    |Hold SIDE2|Counter\
    |ALARM|Antenna A1 / A2\
    |Hold ALARM|Reverse\
    |0-9|Channel, frequency\
    |Hold 0|Home channel\
    |Hold 1|Band scope\
    |Hold 2|TX power\
    |Hold 3|Squelch\
    |Hold 4|Watch on/off\
    |Hold 5|Tones\
    |Hold 6|Step\
    |Hold 7|Shift\
    |Hold 8|Offset\
    |Hold 9|Copy VFO/channel\
    |MENU 0 0|Status\
    |HF: SIDE1|Next band\
    |HF: hold SIDE1|Band before\
    |HF: SIDE1 + UP/DN|Step\
    |HF: SIDE2|Mode\
    |Scan: *|Skip once\
    |Scan: #|Skip for good\
";
pub(crate) const KEYS_N: usize = 33;

const fn find(p: &Pack, t: &[u8]) -> Option<usize> {
    let (mut i, n) = (0, t.len());
    while i + n <= p.1 {
        let mut k = 0;
        while k < n && p.0[i + k] == t[k] {
            k += 1;
        }
        if k == n {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// `t` at the end, unless it is there already.
const fn add(mut p: Pack, t: &str) -> Pack {
    assert!(t.len() <= MAX);
    if find(&p, t.as_bytes()).is_none() {
        p = join(p, t.as_bytes());
    }
    p
}

const fn join(mut p: Pack, t: &[u8]) -> Pack {
    let mut k = 0;
    while k < t.len() {
        p.0[p.1] = t[k];
        p.1 += 1;
        k += 1;
    }
    p
}

/// The menu rows' texts after `p`: the grey ones' reasons, or the others' help.
const fn rows(mut p: Pack, grey: bool) -> Pack {
    let mut i = 0;
    while i < TABLES.len() {
        let mut k = 0;
        while k < TABLES[i].len() {
            if TABLES[i][k].act.is_grey() == grey {
                p = add(p, TABLES[i][k].text);
            }
            k += 1;
        }
        i += 1;
    }
    p
}

const HELP: Pack = {
    let (mut p, mut i) = (([0; CAP], 0), 0);
    while i < ITEMS {
        p = add(p, ALL[i].help());
        i += 1;
    }
    i = 0;
    while i < words::ALL.len() {
        p = add(p, words::ALL[i]);
        i += 1;
    }
    i = 0;
    while i < zones::ROW.len() {
        p = add(p, zones::ROW[i].1);
        i += 1;
    }
    join(rows(p, false), KEYS.as_bytes())
};
const GREY: Pack = rows(([0; CAP], 0), true);

const fn cut<const N: usize>(p: &Pack) -> [u8; N] {
    let (mut b, mut k) = ([0; N], 0);
    while k < N {
        b[k] = p.0[k];
        k += 1;
    }
    b
}

/// The help, only where the fonts' pixels are built in too (the simulator, the tests).
static HELP_TEXT: [u8; HELP.1] = cut(&HELP);
/// Why a row is grey: a toast has it too, so it is in the image.
static GREY_TEXT: &str = match core::str::from_utf8(&{ const B: [u8; GREY.1] = cut(&GREY); B }) {
    Ok(s) => s,
    Err(_) => panic!("not text"),
};

/// Where a row's text is, as this is compiled.
pub(crate) const fn at(grey: bool, t: &str) -> At {
    match find(if grey { &GREY } else { &HELP }, t.as_bytes()) {
        Some(at) => At { at: at as u16, n: t.len() as u8 },
        None => panic!("a text that isn't in its table"),
    }
}

/// How many settings there are, those past `ITEMS` too.
const COUNT: usize = Item::AprsMode as usize + 1;

/// Each setting's: those of `ALL`, and the later ones from their menu rows. One left out, or one more setting than `COUNT`,
/// doesn't compile.
static OF: [At; COUNT] = {
    const NONE: At = At { at: u16::MAX, n: 0 };
    let (mut o, mut i) = ([NONE; COUNT], 0);
    while i < ITEMS {
        o[ALL[i] as usize] = at(false, ALL[i].help());
        i += 1;
    }
    i = 0;
    while i < TABLES.len() {
        let mut k = 0;
        while k < TABLES[i].len() {
            if let Act::Set(it) = TABLES[i][k].act {
                o[it as usize] = at(false, it.help());
            }
            k += 1;
        }
        i += 1;
    }
    i = 0;
    while i < COUNT {
        assert!(o[i].at != u16::MAX);
        i += 1;
    }
    o
};

/// In the part's body: the texts after the digits' stamp, then their own.
const TEXT_AT: u32 = digits::STAMP_AT + 4;
pub(crate) const STAMP_AT: u32 = TEXT_AT + HELP.1 as u32;
/// Their mark (FNV-1a, as the digits'): another version's part, with other words, isn't read.
pub(crate) const STAMP: [u8; 4] = {
    let (mut h, mut k) = (0x811C_9DC5u32, 0);
    while k < HELP.1 {
        h = (h ^ HELP.0[k] as u32).wrapping_mul(0x0100_0193);
        k += 1;
    }
    h.to_le_bytes()
};
const _: () = assert!(HEADER as u32 + STAMP_AT + 4 <= fonts::ROOM);

pub(crate) fn why(t: At) -> &'static str {
    GREY_TEXT.get(t.at as usize..t.at as usize + t.n as usize).unwrap_or("")
}

/// The text, read into `b`; empty when the radio hasn't this firmware's.
#[inline(never)]
pub(crate) fn read(t: At, b: &mut [u8; MAX]) -> &[u8] {
    load(t.at, &mut b[..(t.n as usize).min(MAX)])
}

fn load(at: u16, b: &mut [u8]) -> &[u8] {
    if !NAME_26.bits.is_empty() && !names::from_part(&NAME_26) {
        b.copy_from_slice(&HELP_TEXT[at as usize..][..b.len()]);
    } else if !(fonts::texts() && part::read_body(&NAMES, TEXT_AT + at as u32, b)) {
        return &[];
    }
    b
}

/// The page of the keys (they come last), a name and what it does in turn, `|` between.
pub(crate) fn keys(b: &mut [u8; KEYS.len()]) -> &[u8] {
    load((HELP.1 - KEYS.len()) as u16, b)
}

pub(crate) fn of(it: Item) -> At {
    OF[it as usize]
}

/// The part's body after the digits' (the simulator writes the part, and the tests).
#[cfg(not(target_os = "none"))]
pub fn body() -> impl Iterator<Item = u8> {
    HELP.0[..HELP.1].iter().chain(&STAMP).copied()
}
