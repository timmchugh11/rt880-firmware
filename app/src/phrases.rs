//! The quick messages (Ferrite's TEXT-6 and TEXT-7): nine short texts, the radio's own words until one is written over. On an empty
//! message they are up in the keypad's place ([App::picks]): MENU puts the one picked in, * or anything typed puts them away, ▲▼ on an
//! empty message brings them back. Hold MENU on the messages, 2: the list of them (its A16a), where MENU edits one and # puts the
//! radio's words back. One's own are kept with APRS's settings ([`crate::keep`]).
use crate::draw::*;
use crate::keep::{self, Phrase, QUICKS};
use crate::keys::{Ev, Key};
use crate::text::{self, TextFor};
use crate::{App, Screen};
use ferrite_core::link::QUICK_OWN;
use ferrite_ui::assets::{UI_12, UI_12B};
use ferrite_ui::canvas;
use ferrite_ui::fonts::BODY;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Ferrite's rows on an empty message, and the box they are in.
const ROW: i32 = 19;
const TOP: i32 = 44;
const TALL: i32 = QUICKS as i32 * ROW + 4;

impl App {
    /// The quick messages are up on an empty message: their page has the keys and the drawing then.
    pub(crate) fn picks(&self) -> bool {
        self.cur().s == Screen::Text && self.text_st.pick > 0
    }
}

/// The radio's own words (Ferrite's, compared in linktest: its table would be in the program).
#[inline(always)]
pub(crate) const fn factory(i: usize) -> &'static [u8] {
    match i {
        0 => b"73",
        1 => b"QSL, thanks",
        2 => b"On my way",
        3 => b"Call me",
        4 => b"Where are you?",
        5 => b"QRT for now",
        6 => b"Yes",
        7 => b"No",
        _ => b"Are you on the repeater?",
    }
}

/// Quick message `i`, and whether it is one's own.
fn quick(app: &App, i: usize) -> (bool, Phrase) {
    keep::phrase(app, i).map_or_else(|| (false, Buf::from(factory(i))), |t| (true, t))
}

/// LINK-54: the records a `READ_MANY` asks for, as link.rs's own has them: the index to go on with, then each one's index, length,
/// flags (one's own or not) and text.
#[inline(never)]
pub(crate) fn records(app: &mut App, from: &[u8], to: &mut [u8]) -> Option<usize> {
    let half = |i: usize| u16::from_le_bytes([from[i], from[i + 1]]) as usize;
    let (first, mut n) = (half(1), 2);
    let mut i = first;
    while i < QUICKS.min(first + half(3)) {
        let (own, t) = quick(app, i);
        let Some(b) = to.get_mut(n..n + 4 + t.len()) else { break };
        b[..4].copy_from_slice(&[i as u8, 0, 1 + t.len() as u8, if own { QUICK_OWN } else { 0 }]);
        b[4..].copy_from_slice(t.as_bytes());
        n += b.len();
        i += 1;
    }
    to[..2].copy_from_slice(&(i as u16).to_le_bytes());
    Some(n)
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let turned = |i: usize, k: Key| (i as i32 + if k == Key::Up { -1 } else { 1 }).rem_euclid(QUICKS as i32) as usize;
    if app.picks() {
        let i = app.text_st.pick as usize - 1;
        match ev {
            Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
                app.text_st.pick = turned(i, k) as u8 + 1;
                app.part = true;
                return;
            }
            Ev::Short(Key::Menu) => app.text = quick(app, i).1,
            // (its press puts them away; what it types comes with its release, the editor's then)
            Ev::Down(Key::Digit(_) | Key::Hash) | Ev::Short(Key::Star) => {}
            Ev::Short(Key::Exit) => app.back(),
            _ => return,
        }
        (app.text_st.pick, app.full) = (0, true);
        return;
    }
    let i = app.cur().sel as usize;
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let l = &mut app.nav[app.depth - 1];
            l.sel = turned(i, k) as u16;
            l.top = l.top.clamp((l.sel + 1).saturating_sub(ROWS2 as u16), l.sel);
            app.part = true;
        }
        Ev::Short(Key::Menu) => {
            let t = quick(app, i).1;
            text::open(app, TextFor::Quick(i as u8), t.as_bytes());
        }
        // (written by keep.rs: a page can't load the one that does)
        Ev::Short(Key::Hash) => (app.text_st.to, app.keep.ask) = (TextFor::Quick(i as u8), keep::FACTORY),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let num = |i: usize| [b'1' + i as u8];
    if app.picks() {
        let mut head = Buf::<24>::from(b"Message to ");
        head.push(app.msgs.to.as_bytes());
        w::field(lcd, 8, 224, 24, 41, 37, head.as_bytes(), &w::st(&UI_12B, TEXT, BG, Align::Left));
        canvas::banded(lcd, 8, TOP, 224, TALL, BG, |b| {
            b.fill_r(8, TOP, 224, TALL, 2, FOCUS);
            for i in 0..QUICKS {
                let (y, on) = (TOP + 2 + i as i32 * ROW, i + 1 == app.text_st.pick as usize);
                let (fg, sub, bg) = if on { (BLUE_FG, BLUE_FG, BLUE) } else { (TEXT, SUB, FOCUS) };
                if on {
                    b.fill_r(10, y, W - 20, ROW, 1, BLUE);
                }
                b.text4(16, y + 14, &num(i), &BODY, sub, bg);
                b.text4(32, y + 14, w::fit_name(quick(app, i).1.as_bytes(), &BODY, W - 48), &BODY, fg, bg);
            }
            b.frame_r(8, TOP, 224, TALL, 2, BLUE);
        });
        w::field(lcd, 8, 224, TOP + TALL + 2, TOP + TALL + 19, TOP + TALL + 15, b"Quick messages", &w::st(&UI_12, SUB, BG, Align::Left));
        return;
    }
    let (nav, top) = (app.cur(), app.cur().top as usize);
    header(lcd, b"Shown on an empty message", b"");
    let mut y = LIST_Y;
    for i in top..QUICKS.min(top + ROWS2) {
        let (own, t) = quick(app, i);
        row2(lcd, y, &Row2 { tag: &num(i), title: t.as_bytes(), sub: if own { b"yours" } else { b"factory" }, selected: i == nav.sel as usize, ..Row2::default() }, cue2(top, QUICKS));
        y += ROW2_H;
    }
    end2(lcd, y, b"");
}
