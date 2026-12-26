//! Text entry (Ferrite's, manual chapter 7, KEY-12, TEXT-12): multi-tap on the digits, # cycles upper case, lower
//! case, digits and symbols, * is a space, EXIT deletes (with nothing left it leaves), MENU keeps. A key tapped
//! again within a second steps through its letters. Ferrite's ◀▶ move the cursor: on the RT-880, ▼ and ▲.
//! A channel name takes the name set's symbols only (CHAN-31), 16 characters; a DTMF memory's name any, 10; a callsign
//! capitals, digits, "-" and "/" (SETUP-12), 10.
use crate::draw::*;
use crate::forms::{field_box, keypad};
use crate::keys::{Ev, Key};
use crate::labels::{word, Label};
use crate::{App, Screen};
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::gfx::*;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

/// Whose text it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum TextFor {
    /// The channel the editor has.
    ChannelName,
    /// The new channel in Save as channel (the form reads the buffer).
    SaveName,
    /// A DTMF memory's name (DTMF-12).
    DtmfName(u8),
    /// A zone's name (CHAN-12).
    ZoneName(u8),
    /// A range preset's (0 1 4).
    PresetName(u8),
    /// The callsign (0 8 6 1).
    Callsign,
    /// The startup screen's (0 7 3 2).
    PowerOn,
    /// Who an APRS message is to, and the message.
    MsgTo,
    MsgText,
    /// The fixed position's grid square (GPS-21).
    Grid,
    /// APRS's: the beacon's comment (0 5 5 3), the custom path (0 5 9 2), who the auto reply answers and what it says (0 5 9 9).
    Comment,
    Path,
    ReplyTo,
    ReplyText,
    /// A contact's callsign and name (APRS-37).
    ContactCall,
    ContactName,
    /// The date and time by hand, local, as 202610081430 (GPS-23).
    Clock,
    /// A quick message (TEXT-7).
    Quick(u8),
}

/// The most characters it takes.
#[inline(always)]
fn max(to: TextFor) -> usize {
    match to {
        TextFor::DtmfName(_) | TextFor::Callsign => 10,
        TextFor::PresetName(_) => 12,
        TextFor::MsgTo | TextFor::ReplyTo | TextFor::ContactCall => 9,
        TextFor::ContactName => crate::keep::NAME,
        TextFor::Clock => 12,
        TextFor::MsgText | TextFor::Quick(_) => TEXT_MAX,
        TextFor::Comment => ferrite_app::aprs::COMMENT_LEN,
        TextFor::ReplyText => ferrite_app::aprs::REPLY_TEXT_LEN,
        TextFor::Grid => 6,
        _ => 16,
    }
}

const TEXT_MAX: usize = crate::aprs::TEXT;

const UPPER: [&str; 10] = ["0", ".-/1", "ABC2", "DEF3", "GHI4", "JKL5", "MNO6", "PQRS7", "TUV8", "WXYZ9"];
const LOWER: [&str; 10] = ["0", ".-/1", "abc2", "def3", "ghi4", "jkl5", "mno6", "pqrs7", "tuv8", "wxyz9"];
const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
/// A channel name's symbols (CHAN-31): only those the name set has.
const NAME_SYMBOLS: [&str; 10] = ["0", ".!", "-/_'", "()&+", "#", "5", "6", "7", "8", "9"];
/// Any other text's.
const SYMBOLS: [&str; 10] = ["0", ".,?!", "-/_'", "()&+", "@#*=", ":;%\"", "<>[]", "$^~|", "{}\\`", "0123"];
pub(crate) const LEGENDS: [[&str; 10]; 5] = [UPPER, LOWER, DIGITS, NAME_SYMBOLS, SYMBOLS];
/// As the image has them.
static LEGEND: [[Label; 10]; 5] = {
    let (mut o, mut i) = ([[word(""); 10]; 5], 0);
    while i < 50 {
        o[i / 10][i % 10] = word(LEGENDS[i / 10][i % 10]);
        i += 1;
    }
    o
};
const MODES: [&str; 4] = ["ABC", "abc", "123", "Sym"];
const TAP_MS: u32 = 1000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Text {
    pub to: TextFor,
    pub mode: u8,
    /// The last digit key + 1 (0 none) and when it was tapped.
    pub last: u8,
    /// The cursor (TEXT-12): how many characters are after it.
    pub tail: u8,
    /// The quick message picked on an empty message, plus 1; 0: they aren't up ([`crate::phrases`]).
    pub pick: u8,
    pub at: u32,
}

impl Text {
    pub(crate) const fn new(to: TextFor) -> Self {
        Text { to, mode: 0, last: 0, tail: 0, pick: 0, at: 0 }
    }

    /// The layout the keys type in.
    pub(crate) fn keys(self) -> u8 {
        match (self.mode, self.to) {
            (3, TextFor::DtmfName(_) | TextFor::ZoneName(_) | TextFor::PresetName(_) | TextFor::PowerOn) => 4,
            (3, t) if t.long() => 4,
            (0, TextFor::Callsign | TextFor::MsgTo | TextFor::ReplyTo | TextFor::ContactCall) => 5,
            (0, TextFor::Path) => 35,
            (0, TextFor::Grid) => 20,
            (m @ 0..=1, t) if t.long() => m | MARKS,
            (m, _) => m,
        }
    }

    /// The mode # goes to.
    pub(crate) fn next(self) -> u8 {
        match self.to {
            TextFor::Clock => 2,
            to if to.call() => 2 - self.mode,
            _ => (self.mode + 1) % 4,
        }
    }
}

/// A layout's bit: 1 has a message's punctuation.
const MARKS: u8 = 8;

impl TextFor {
    /// A callsign: capitals and digits, no space.
    fn call(self) -> bool {
        matches!(self, TextFor::Callsign | TextFor::MsgTo | TextFor::Grid | TextFor::Path | TextFor::ReplyTo | TextFor::ContactCall)
    }

    /// A text for the air: four lines of it, with a message's punctuation.
    fn long(self) -> bool {
        matches!(self, TextFor::MsgText | TextFor::Comment | TextFor::ReplyText | TextFor::Quick(_))
    }
}

fn label(to: TextFor) -> &'static [u8] {
    match to {
        TextFor::MsgTo => b"Message to",
        TextFor::ContactCall => b"Contact's callsign",
        TextFor::ContactName => b"Contact's name",
        TextFor::MsgText => b"Message",
        TextFor::ChannelName | TextFor::SaveName => b"Channel name",
        TextFor::DtmfName(_) => b"DTMF memory name",
        TextFor::ZoneName(_) => b"Zone name",
        TextFor::PresetName(_) => b"Range name",
        TextFor::Callsign => b"Callsign",
        TextFor::PowerOn => b"Power-on text",
        TextFor::Grid => b"Grid square",
        TextFor::Comment => b"Comment",
        TextFor::Path => b"Custom path",
        TextFor::ReplyTo => b"Reply to",
        TextFor::ReplyText => b"Auto reply",
        TextFor::Clock => b"Date and time",
        TextFor::Quick(_) => b"Quick message",
    }
}

/// Opens text entry starting from `start`.
pub(crate) fn open(app: &mut App, to: TextFor, start: &[u8]) {
    app.text = Buf::from(start);
    app.text_st = Text::new(to);
    app.text_st.mode = match to {
        TextFor::MsgText | TextFor::Quick(_) => 1, // (lower case)
        TextFor::Clock => 2,
        _ => 0,
    };
    app.text_st.pick = (to == TextFor::MsgText) as u8;
    app.go(Screen::Text);
}

/// (Layout 5: a callsign's capitals, with no point; 35: a path's, with a comma; 20: a grid square's, the 1 alone. The drawing's page and the
/// keys' have each their own.)
fn legend<const KEY: bool>(mode: u8, d: u8) -> &'static [u8] {
    core::hint::black_box(KEY);
    match (mode, d) {
        (5, 1) => return b"-/1",
        (35, 1) => return b"-,1",
        (20, 1) => return b"1",
        _ => {}
    }
    if mode & MARKS != 0 && d == 1 {
        return b".,?!'-/1";
    }
    LEGEND[(mode & !MARKS) as usize % LEGEND.len()][d as usize % 10].get().as_bytes()
}

/// Ferrite's multi-tap step: a new character, or the next on the same key within TAP_MS.
fn tap(b: &mut Buf<TEXT_MAX>, max: usize, mode: u8, d: u8, last: u8, at: u32, now: u32) -> (u8, u32) {
    let keys = legend::<true>(mode, d);
    let again = last == d + 1 && now.wrapping_sub(at) < TAP_MS && !b.is_empty() && keys.len() > 1;
    if again {
        let cur = b.as_bytes()[b.len() - 1];
        let i = keys.iter().position(|&c| c == cur).map_or(0, |i| i + 1) % keys.len();
        delete(b);
        b.push(&[keys[i]]);
    } else if b.len() < max {
        b.push(&keys[..1]);
    }
    (d + 1, now)
}

fn delete(b: &mut Buf<TEXT_MAX>) {
    let n = b.len().saturating_sub(1);
    *b = Buf::from(&b.as_bytes()[..n]);
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let mut s = app.text_st;
    let n = app.text.len();
    let k = (s.tail as usize).min(n);
    let after = Buf::<TEXT_MAX>::from(&app.text.as_bytes()[n - k..]);
    app.text = Buf::from(&app.text.as_bytes()[..n - k]);
    let max = max(s.to) - k;
    match ev {
        // TEXT-6.1: the quick messages again
        Ev::Down(Key::Up | Key::Down) if s.to == TextFor::MsgText && n == 0 => {
            (app.text_st.pick, app.full) = (1, true);
            return;
        }
        // TEXT-12: the cursor (Ferrite's ◀▶)
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => {
            s.tail = (k + !app.text.is_empty() as usize) as u8;
            s.last = 0;
        }
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => {
            s.tail = k.saturating_sub(1) as u8;
            s.last = 0;
        }
        Ev::Short(Key::Digit(d)) => {
            (s.last, s.at) = tap(&mut app.text, max, s.keys(), d, s.last, s.at, app.now);
        }
        // KEY-12: # the case and symbols, * the space
        Ev::Short(Key::Hash) => {
            s.mode = s.next();
            s.last = 0;
        }
        Ev::Short(Key::Star) => {
            // (a callsign has no space; \* for everyone is in who the auto reply answers)
            if app.text.len() < max && (!s.to.call() || s.to == TextFor::ReplyTo) {
                app.text.push(if s.to.call() { b"*" } else { b" " });
            }
            s.last = 0;
        }
        Ev::Short(Key::Exit) if app.text.is_empty() && after.is_empty() => {
            return app.back();
        }
        Ev::Short(Key::Exit) => {
            delete(&mut app.text);
            s.last = 0;
        }
        Ev::Short(Key::Menu) => {
            app.text.push(after.as_bytes());
            return match s.to {
                TextFor::MsgText => crate::msgs::send(app),
                TextFor::Grid => crate::posentry::typed_grid(app),
                _ => keep(app, s.to),
            };
        }
        _ => {}
    }
    app.text.push(after.as_bytes());
    app.text_st = s;
    app.part = true;
    app.hints_dirty = true;
}

/// MENU: the text to its owner.
fn keep(app: &mut App, to: TextFor) {
    let mut t = app.text;
    while t.as_bytes().last() == Some(&b' ') {
        delete(&mut t); // the link refuses a name that ends in a space
    }
    if to == TextFor::Clock {
        let Some(local) = ferrite_app::gpsdata::parse_clock(t.as_bytes()) else {
            return app.note("Date and time", "like 202610081430");
        };
        app.set_clock(ferrite_app::gpsdata::local_to_utc(local, app.set.tz));
        app.back();
        return app.note("Clock", "set");
    }
    app.back();
    match to {
        TextFor::MsgTo => crate::msgs::addressed(app, t.as_bytes()),
        TextFor::ContactCall => crate::book::named(app, t.as_bytes()),
        // (they are taken by [crate::keep::tick]: a page can't load the one that writes)
        TextFor::ContactName => app.keep.ask = crate::keep::ADD,
        TextFor::MsgText | TextFor::Grid | TextFor::Clock => {}
        TextFor::Comment | TextFor::Path | TextFor::ReplyTo | TextFor::ReplyText => app.keep.ask = crate::keep::TYPED,
        TextFor::Quick(_) => app.keep.ask = crate::keep::OWN,
        TextFor::ChannelName => crate::chedit::set_name(app, t.as_bytes()),
        TextFor::SaveName => app.part = true,
        TextFor::DtmfName(i) => crate::dtmf::rename(app, i, t.as_bytes()),
        TextFor::ZoneName(z) => crate::zones::rename(app, z, t.as_bytes()),
        TextFor::PresetName(i) => crate::ranges::rename(app, i, t.as_bytes()),
        TextFor::Callsign => {
            app.set.set_callsign(t.as_bytes());
            app.dirty = true;
        }
        TextFor::PowerOn => {
            app.set.pon_text.set(t.as_bytes());
            app.dirty = true;
        }
    }
}

/// Ferrite's drawing (ui/rt950/text.rs render).
#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let s = app.text_st;
    let t = app.text;
    // a message's box has four lines, the rest that much lower
    let msg = s.to.long();
    let y = if msg { 46 } else { 0 };
    let mut head = Buf::<24>::from(label(s.to));
    let k = t.len() - (s.tail as usize).min(t.len());
    if msg {
        if s.to == TextFor::MsgText {
            head.push(b" to ");
            head.push(app.msgs.to.as_bytes());
        }
        let mut all = Buf::<{ TEXT_MAX + 1 }>::from(&t.as_bytes()[..k]);
        all.push(b"_");
        all.push(&t.as_bytes()[k..]);
        canvas::banded(lcd, 8, 44, 224, 30 + y, BG, |lcd| {
            lcd.fill_r(8, 44, 224, 30 + y, 2, FOCUS);
            w::wrap(lcd, 14, 212, 47, 71 + y, 60, 17, all.as_bytes(), &ferrite_ui::fonts::BODY_B, TEXT, FOCUS);
            lcd.frame_r(8, 44, 224, 30 + y, 2, BLUE);
        });
    } else {
        field_box(lcd, 8, 44, 224, 30, b"", t.as_bytes(), true, s.tail == 0);
        if s.tail > 0 {
            let x = 16 + text4_width(&t.as_bytes()[..k], &ferrite_ui::fonts::BODY_B);
            lcd.fill(x, 64 - 12, 2, 15, TEXT);
        }
    }
    w::field(lcd, 8, 224, 24, 41, 37, head.as_bytes(), &w::st(&UI_12B, TEXT, BG, Align::Left));
    let mut c = Buf::<16>::new();
    let _ = uwrite!(c, "{}/{}", t.len(), max(s.to));
    w::field(lcd, 8, 100, 78 + y, 95 + y, 91 + y, c.as_bytes(), &w::st(&UI_12, SUB, BG, Align::Left));
    canvas::banded(lcd, 108, 78 + y, 132, 17, BG, |lcd| {
        w::tag(lcd, 232, 78 + y, MODES[s.mode as usize % 4].as_bytes(), BLUE, BG);
    });
    if d == Draw::Full || s.mode != app.text_drawn_mode.get() {
        app.text_drawn_mode.set(s.mode);
        let call = s.to.call();
        keypad(lcd, 104 + y, |dg| legend::<false>(s.keys(), dg), if s.to == TextFor::ReplyTo { b"*" } else if call { b"" } else { b"space" }, MODES[s.next() as usize].as_bytes());
        let (a, b): (&[u8], &[u8]) = match s.to {
            TextFor::Clock => (b"Local: year, month, day, hour,", b"minute, as 202610081430."),
            _ => (b"Tap a key again: its next letter.", if call { b"#: letters, digits." } else { b"#: case, symbols. *: a space." }),
        };
        for (at, t) in [(y, a), (y + 17, b)] {
            w::field(lcd, 8, 224, 206 + at, 222 + at, 218 + at, t, &w::st(&UI_12, SUB, BG, Align::Left));
        }
    }
}
