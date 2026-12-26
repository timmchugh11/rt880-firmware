//! Talk permit (MENU 0 7 5 7, TONE-21), Ferrite's editor (its screens/permit.rs) on the RT-880's keys: the six steps of the
//! sequence played on the speaker at a PTT key-up, each a pitch and a length. ▲▼ pick the step, * pitch or length, SIDE2 + ▲▼
//! (Ferrite's knob) change it; MENU plays it, even while it is off; # turns it on or off.
//!
//! - **Pitch:** Silence, then 300-3000 Hz in 10 Hz steps; down from 300 is Silence.
//! - **Length:** 0-500 ms in 10 ms steps; 0 ends the sequence there. The whole of it stays within 500 ms.
//!
//! What plays, and when, is the radio side's (`Rx::permit`): a voice key-up by PTT, with the microphone off until it has ended.
use crate::draw::*;
use crate::keys::{Ev, Key};
use crate::{sounds, App, Cmd};
use ferrite_core::permit::{self, HZ_MAX, HZ_MIN, HZ_STEP, MAX_MS, MS_STEP, SLOTS};
use ferrite_ui::fonts::{BODY, BODY_B};
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// Ferrite's step_hz.
fn step_hz(hz: u16, d: i32) -> u16 {
    let h = permit::pitch(hz) as i32 + d * HZ_STEP as i32;
    match (permit::pitch(hz), h < HZ_MIN as i32) {
        (0, _) if d > 0 => HZ_MIN,
        (_, true) => 0,
        _ => h.min(HZ_MAX as i32) as u16,
    }
}

/// Ferrite's step_ms: a length that would take the sequence past 500 ms stops at what is left.
fn step_ms(ms: &[u16; SLOTS], row: usize, d: i32) -> u16 {
    let want = (ms[row] as i32 + d * MS_STEP as i32).clamp(0, MAX_MS as i32) as u16;
    let mut next = *ms;
    next[row] = want;
    let run: u16 = next.iter().take_while(|&&m| m != 0).sum();
    if next[..row].iter().any(|&m| m == 0) { want } else { want - run.saturating_sub(MAX_MS).min(want) }
}

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    let (r, col) = (app.cur().sel as usize % SLOTS, app.cur().top);
    match ev {
        Ev::Down(k @ (Key::Up | Key::Down)) | Ev::Repeat(k @ (Key::Up | Key::Down)) => {
            let d = if k == Key::Up { 1 } else { -1 };
            if !app.side_down[1] {
                app.set_sel((r as i32 - d).rem_euclid(SLOTS as i32) as usize);
            } else {
                app.side_used[1] = true;
                let s = &mut app.set;
                if col == 0 {
                    s.permit_hz[r] = step_hz(s.permit_hz[r], d);
                } else {
                    s.permit_ms[r] = step_ms(&s.permit_ms, r, d);
                }
                app.dirty = true;
            }
        }
        Ev::Short(Key::Star) => {
            let d = app.depth - 1;
            app.nav[d].top ^= 1;
        }
        Ev::Short(Key::Menu) => app.push(Cmd::Sound(sounds::PERMIT)),
        Ev::Short(Key::Hash) => {
            app.set.permit_on = !app.set.permit_on;
            app.dirty = true;
        }
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        _ => {}
    }
    app.part = true;
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    if d == Draw::Live {
        return;
    }
    let (sel, col, s) = (app.cur().sel as usize, app.cur().top, &app.set);
    let mut line = |y: i32, x: i32, wd: i32, t: &[u8], st: &w::Style| w::field(lcd, x, wd, y, y + 22, y + 16, t, st);
    let quiet = w::st(&BODY, SUB, BG, Align::Left);
    line(27, 8, W - 16, if s.permit_on { b"On: plays at each PTT key-up" } else { b"Off: # turns it on" }, &quiet);
    let dim = w::st(&BODY, DIM, BG, Align::Left);
    for (x, wd, t) in [(8, 40, "Step"), (56, 96, "Pitch"), (160, 72, "Length")] {
        line(51, x, wd, t.as_bytes(), &w::st(&BODY, DIM, BG, if x == 160 { Align::Right } else { Align::Left }));
    }
    let end = s.permit_ms.iter().position(|&m| m == 0).unwrap_or(SLOTS);
    for i in 0..SLOTS {
        let y = 78 + 26 * i as i32;
        // (greyed: past the step that ends the sequence)
        let ink = if i > end { DIM } else { TEXT };
        line(y, 8, 40, &[b'1' + i as u8], &w::st(&BODY_B, if i == sel { BLUE } else { SUB }, BG, Align::Left));
        let (mut hz, mut ms) = (Buf::<12>::new(), Buf::<12>::new());
        match permit::pitch(s.permit_hz[i]) {
            0 => hz.push(b"Silence"),
            h => {
                let _ = ufmt::uwrite!(hz, "{} Hz", h);
            }
        }
        match s.permit_ms[i] {
            0 => ms.push(b"End"),
            m => {
                let _ = ufmt::uwrite!(ms, "{} ms", m);
            }
        }
        for (c, x, wd, t, a) in [(0, 52, 104, hz, Align::Left), (1, 160, 72, ms, Align::Right)] {
            let (fg, bg) = if i == sel && c == col { (BLUE_FG, BLUE) } else { (ink, BG) };
            line(y, x, wd, t.as_bytes(), &w::st(&BODY_B, fg, bg, a));
        }
    }
    let mut t = Buf::<40>::new();
    let run: u16 = s.permit_ms.iter().take_while(|&&m| m != 0).sum();
    let _ = ufmt::uwrite!(t, "{} ms of {}, then the mic", run.min(MAX_MS), MAX_MS);
    line(236, 8, W - 16, t.as_bytes(), &quiet);
    line(256, 8, W - 16, b"* pitch/length, SIDE2+keys sets", &quiet);
    line(276, 8, W - 16, b"Never sent on air.", &dim);
}
