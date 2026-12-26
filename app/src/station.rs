//! One of the stations heard (Ferrite's C4: APRS-5, APRS-23): what it last said of itself. The page's top, how far off it is and
//! which way, is [`crate::heard::top`].
use crate::draw::*;
use crate::geo;
use crate::heard::{at, step, Station};
use crate::keys::{Ev, Key};
use crate::place::Pos;
use crate::App;
use ferrite_app::aprs;
use ferrite_app::aprs_live::uaprs::parse::mic_e_name;
use ferrite_ui::gfx::*;
use ferrite_ui::panel::W;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;
use ufmt::uwrite;

#[inline(never)]
pub(crate) fn key(app: &mut App, ev: Ev) {
    match ev {
        Ev::Down(Key::Up) | Ev::Repeat(Key::Up) => step(app, -1),
        Ev::Down(Key::Down) | Ev::Repeat(Key::Down) => step(app, 1),
        Ev::Short(Key::Exit) => app.back(),
        Ev::Long(Key::Exit) => app.home(),
        Ev::Short(Key::Menu) => {
            if let Some(call) = at(app).map(|s| s.call) {
                crate::msgs::compose(app, call.as_bytes());
            }
        }
        Ev::Long(Key::Menu) => app.go(crate::Screen::Group(crate::menu::OPT_STATION)),
        _ => {}
    }
}

/// What a row says.
type Say = Buf<72>;

/// A number, then its unit or what else follows.
#[inline(never)]
fn num(b: &mut Say, v: i32, then: &str) {
    let _ = uwrite!(b, "{}", v);
    b.push(then.as_bytes());
}

/// A speed: `v` in thousandths of a km/h, mph or knots.
#[inline(never)]
fn speed(b: &mut Say, v: u32, units: u8) {
    num(b, (v as i32 + 500) / 1000, [" km/h", " mph", " kn"][(units as usize).min(2)]);
}

/// APRS-23: a wind speed, sent in mph.
fn wind(b: &mut Say, mph: u16, units: u8) {
    speed(b, mph as u32 * [1609, 1000, 869][(units as usize).min(2)], units);
}

/// APRS-23: temperature, humidity, pressure and the last hour's rain, as they are sent, in 0 6 4's units.
#[inline(never)]
fn weather(b: &mut Say, x: &aprs::Wx, units: u8) {
    let f = x.temp_f.unwrap_or(0) as i32;
    let (t, deg) = if units == 1 { (f, "\u{b0}F") } else { (((f - 32) * 5 - if f < 32 { 4 } else { -4 }) / 9, "\u{b0}C") };
    for (has, v, unit) in [(x.temp_f.is_some(), t, deg), (x.hum.is_some(), x.hum.unwrap_or(0) as i32, "%"), (x.baro.is_some(), (x.baro.unwrap_or(0) as i32 + 5) / 10, " hPa")] {
        if has {
            b.push(if b.is_empty() { "" } else { DOT }.as_bytes());
            num(b, v, unit);
        }
    }
    if let Some(r) = x.rain.filter(|&r| r > 0).map(|r| r as i32) {
        b.push(if b.is_empty() { "rain " } else { " \u{b7} rain " }.as_bytes());
        if units == 1 {
            num(b, r / 100, ".");
            num(b, r % 100 / 10, "");
            num(b, r % 10, "\"");
        } else {
            num(b, (r * 254 + 500) / 1000, " mm");
        }
    }
}

const DOT: &str = " \u{b7} ";
/// Its page's rows.
const ROWS_N: u8 = 9;
const LABELS: [&str; ROWS_N as usize] = ["Position", "Status", "Course", "Weather", "Altitude", "Path", "Heard", "Message", "Comment"];

/// Row `k` of its page into `b`, and the colour; None: it hasn't one.
#[inline(never)]
fn row(app: &App, s: &Station, k: u8, b: &mut Say) -> Option<u16> {
    let (p, units, wx) = (s.place(), app.set.units, aprs::wx(s.comment.as_bytes()));
    b.clear();
    match k {
        0 => b.push(match p {
            Some(p) => geo::pos_text(Pos { lat: p.lat * 10, lon: p.lon * 10 }, app.set.coord_fmt),
            None => Buf::from(b"none"),
        }.as_bytes()),
        // APRS-5.3: a Mic-E station's, Emergency in red
        1 => {
            let code = p.map_or(0, |p| p.mic_e);
            let mut t = Buf::new();
            aprs::mic_e_name(code, &mut t);
            b.push(t.as_bytes());
            if code == 0 || code == aprs::MIC_E_EMERGENCY {
                return (code != 0).then_some(RED);
            }
        }
        2 => {
            if let Some(x) = &wx {
                // APRS-23: a weather station's course and speed are its wind
                b.push(b"wind ");
                if let Some(d) = x.dir {
                    num(b, d as i32, "\u{b0}");
                }
                for (v, sep) in [(x.wind, DOT), (x.gust, ", gust ")] {
                    if let Some(v) = v {
                        b.push(sep.as_bytes());
                        wind(b, v, units);
                    }
                }
            } else if let Some((d, v)) = p.and_then(|p| p.course) {
                num(b, d as i32, "\u{b0} \u{b7} ");
                speed(b, v as u32 * [1000, 621, 540][(units as usize).min(2)], units);
            }
        }
        3 => {
            if let Some(x) = &wx {
                weather(b, x, units);
            }
        }
        4 => {
            if let Some(m) = p.and_then(|p| p.alt) {
                if units == 1 { num(b, m * 3281 / 1000, " ft") } else { num(b, m, " m") }
            }
        }
        5 => b.push(if s.via.is_empty() { b"direct" } else { s.via.as_bytes() }),
        6 => {
            b.push(ago_text(app.msgs.s.wrapping_sub(s.at)).as_bytes());
            b.push(DOT.as_bytes());
            num(b, s.times as i32, if s.times == 1 { " time" } else { " times" });
        }
        // APRS-28: the newest one it was heard sending, to anyone
        7 => {
            let r = app.msgs.traffic.last_message(s.call.as_bytes())?;
            for t in [b"to ", r.to.as_bytes(), b": \"", r.text.as_bytes(), b"\" ", ago_text(r.ago_s).as_bytes()] {
                b.push(t);
            }
        }
        _ => {
            // a weather station's is what follows its weather; APRS-5.2: the radio its Mic-E codes named
            let t = s.comment.as_bytes();
            b.push(t.get(wx.map_or(0, |x| x.rest)..).unwrap_or(b"").trim_ascii());
            if let Some(name) = p.and_then(|p| p.device.checked_sub(1).and_then(mic_e_name)) {
                b.push(if b.is_empty() { "" } else { DOT }.as_bytes());
                b.push(name.as_bytes());
            }
        }
    }
    if b.is_empty() {
        b.push(b"-");
    }
    Some(TEXT)
}

#[inline(never)]
pub(crate) fn draw(app: &App, lcd: &mut AnyPanel<'_>, d: Draw) {
    let Some(s) = at(app).filter(|_| d != Draw::Live) else { return };
    // they come to more than the page with a long position, a status and a long comment: then those with nothing to say go
    let (mut b, mut all, mut y) = (Say::new(), 122, 122);
    for k in 0..ROWS_N {
        if row(app, &s, k, &mut b).is_some() {
            all += w::kv_h(&w::KV_DETAIL, b.as_bytes(), 0);
        }
    }
    for (k, label) in LABELS.iter().enumerate() {
        let Some(c) = row(app, &s, k as u8, &mut b) else { continue };
        let h = w::kv_h(&w::KV_DETAIL, b.as_bytes(), 0);
        if y + h <= w::HINT_Y && (all <= w::HINT_Y || b.as_bytes() != b"-") {
            w::kv(lcd, y, h, &w::KV_DETAIL, label.as_bytes(), b.as_bytes(), c, false, w::Cue::default());
            y += h;
        }
    }
    lcd.fill(0, y, W, w::HINT_Y - y, BG);
}
