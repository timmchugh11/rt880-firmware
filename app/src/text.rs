//! Text entry (Ferrite's, manual chapter 7, KEY-12, TEXT-12): multi-tap on the digits, # cycles upper case, lower
//! case, digits and symbols, * is a space, EXIT deletes (with nothing left it leaves), MENU keeps. A key tapped
//! again within a second steps through its letters. Ferrite's ◀▶ move the cursor: on the RT-880, ▼ and ▲.
//! A channel name takes the name set's symbols only (CHAN-31), 16 characters; a DTMF memory's name any, 10; a callsign
//! capitals, digits, "-" and "/" (SETUP-12), 10.
use crate::draw::*;
use crate::forms::{field_box, keypad};
use crate::keys::{Ev, Key};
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
    /// The callsign (0 8 6 1).
    Callsign,
    /// The startup screen's (0 7 3 2).
    PowerOn,
    /// Who an APRS message is to, and the message.
    MsgTo,
    MsgText,
}

/// The most characters it takes.
fn max(to: TextFor) -> usize {
    match to {
        TextFor::DtmfName(_) | TextFor::Callsign => 10,
        TextFor::MsgTo => 9,
        TextFor::MsgText => TEXT_MAX,
        _ => 16,
    }
}

const TEXT_MAX: usize = crate::aprs::TEXT;

const UPPER: [&[u8]; 10] = [b"0", b".-/1", b"ABC2", b"DEF3", b"GHI4", b"JKL5", b"MNO6", b"PQRS7", b"TUV8", b"WXYZ9"];
const LOWER: [&[u8]; 10] = [b"0", b".-/1", b"abc2", b"def3", b"ghi4", b"jkl5", b"mno6", b"pqrs7", b"tuv8", b"wxyz9"];
const DIGITS: [&[u8]; 10] = [b"0", b"1", b"2", b"3", b"4", b"5", b"6", b"7", b"8", b"9"];
/// A channel name's symbols (CHAN-31): only those the name set has.
const NAME_SYMBOLS: [&[u8]; 10] = [b"0", b".!", b"-/_'", b"()&+", b"#", b"5", b"6", b"7", b"8", b"9"];
/// Any other text's.
const SYMBOLS: [&[u8]; 10] = [b"0", b".,?!", b"-/_'", b"()&+", b"@#*=", b":;%\"", b"<>[]", b"$^~|", b"{}\\`", b"0123"];
const LEGENDS: [[&[u8]; 10]; 5] = [UPPER, LOWER, DIGITS, NAME_SYMBOLS, SYMBOLS];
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
    pub at: u32,
}

impl Text {
    pub(crate) const fn new(to: TextFor) -> Self {
        Text { to, mode: 0, last: 0, tail: 0, at: 0 }
    }

    /// The layout the keys type in.
    fn keys(self) -> u8 {
        match (self.mode, self.to) {
            (3, TextFor::DtmfName(_) | TextFor::ZoneName(_) | TextFor::PowerOn | TextFor::MsgText) => 4,
            (0, TextFor::Callsign | TextFor::MsgTo) => 5,
            (m @ 0..=1, TextFor::MsgText) => m | MARKS,
            (m, _) => m,
        }
    }

    /// The mode # goes to.
    pub(crate) fn next(self) -> u8 {
        if self.to.call() { 2 - self.mode } else { (self.mode + 1) % 4 }
    }
}

/// A layout's bit: 1 has a message's punctuation.
const MARKS: u8 = 8;

impl TextFor {
    /// A callsign: capitals and digits, no space.
    fn call(self) -> bool {
        matches!(self, TextFor::Callsign | TextFor::MsgTo)
    }
}

fn label(to: TextFor) -> &'static [u8] {
    match to {
        TextFor::MsgTo => b"Message to",
        TextFor::MsgText => b"Message",
        TextFor::ChannelName | TextFor::SaveName => b"Channel name",
        TextFor::DtmfName(_) => b"DTMF memory name",
        TextFor::ZoneName(_) => b"Zone name",
        TextFor::Callsign => b"Callsign",
        TextFor::PowerOn => b"Power-on text",
    }
}

/// Opens text entry starting from `start`.
pub(crate) fn open(app: &mut App, to: TextFor, start: &[u8]) {
    app.text = Buf::from(start);
    app.text_st = Text::new(to);
    app.text_st.mode = (to == TextFor::MsgText) as u8; // (lower case)
    app.go(Screen::Text);
}

/// (Layout 5: a callsign's capitals, with no point.)
fn legend(mode: u8, d: u8) -> &'static [u8] {
    if (mode, d) == (5, 1) {
        return b"-/1";
    }
    if mode & MARKS != 0 && d == 1 {
        return b".,?!'-/1";
    }
    LEGENDS[(mode & !MARKS) as usize % LEGENDS.len()][d as usize % 10]
}

/// Ferrite's multi-tap step: a new character, or the next on the same key within TAP_MS.
fn tap(b: &mut Buf<TEXT_MAX>, max: usize, mode: u8, d: u8, last: u8, at: u32, now: u32) -> (u8, u32) {
    let keys = legend(mode, d);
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

pub(crate) fn key(app: &mut App, ev: Ev) {
    let mut s = app.text_st;
    let n = app.text.len();
    let k = (s.tail as usize).min(n);
    let after = Buf::<TEXT_MAX>::from(&app.text.as_bytes()[n - k..]);
    app.text = Buf::from(&app.text.as_bytes()[..n - k]);
    let max = max(s.to) - k;
    match ev {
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
            if app.text.len() < max && !s.to.call() {
                app.text.push(b" ");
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
            return if s.to == TextFor::MsgText { crate::msgs::send(app) } else { keep(app, s.to) };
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
    app.back();
    match to {
        TextFor::MsgTo => crate::msgs::addressed(app, t.as_bytes()),
        TextFor::MsgText => {}
        TextFor::ChannelName => crate::chedit::set_name(app, t.as_bytes()),
        TextFor::SaveName => app.part = true,
        TextFor::DtmfName(i) => crate::dtmf::rename(app, i, t.as_bytes()),
        TextFor::ZoneName(z) => crate::zones::rename(app, z, t.as_bytes()),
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
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let s = app.text_st;
    let t = app.text;
    // a message's box has four lines, the rest that much lower
    let msg = s.to == TextFor::MsgText;
    let y = if msg { 46 } else { 0 };
    let mut head = Buf::<24>::from(label(s.to));
    let k = t.len() - (s.tail as usize).min(t.len());
    if msg {
        head.push(b" to ");
        head.push(app.msgs.to.as_bytes());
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
        keypad(lcd, 104 + y, |dg| legend(s.keys(), dg), if call { b"" } else { b"space" }, MODES[s.next() as usize].as_bytes());
        w::field(lcd, 8, 224, 206 + y, 222 + y, 218 + y, b"Tap a key again: its next letter.", &w::st(&UI_12, SUB, BG, Align::Left));
        w::field(lcd, 8, 224, 223 + y, 239 + y, 235 + y, if call { b"#: letters, digits." } else { b"#: case, symbols. *: a space." }, &w::st(&UI_12, SUB, BG, Align::Left));
    }
}
