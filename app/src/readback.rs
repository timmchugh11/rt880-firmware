//! The screen readback (Ferrite's LINK-19, as its uistate.rs writes it and Console's `ui.rs` reads it): what the
//! screen shows, as text lines: `screen`, `state`, `bar`, then the screen's own (home's `card`s, a list's `row`s
//! and `help`, a value), any `toast` and `popup`, and the `hints`.
//!
//! With the screen as drawn (LINK-19.5, what Console's Live View asks for), every screen but home's default layout sends
//! no lines of its own: it is drawn again into a [`Listener`], which writes each text, coloured fill and icon into `t` lines.
//! The Listener follows ferrite-app's (uistate.rs): the same line format, rows and limits.
use crate::draw::{head_text, Draw};
use ferrite_ui::panel::Panel;
use crate::menu;
use crate::model::*;
use crate::{home, App, Screen};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// One line of the readback (a line longer than an answer is cut there anyway).
pub(crate) type Line = Buf<232>;

/// A string in double quotes: `"` and `\\` escaped, the font's arrows as `^ v > <`, other control bytes as `?`.
fn q(l: &mut Line, s: &[u8]) {
    l.push(b"\"");
    for &c in s {
        match c {
            b'"' | b'\\' => l.push(&[b'\\', c]),
            0x18 => l.push(b"^"),
            0x19 => l.push(b"v"),
            0x1A => l.push(b">"),
            0x1B => l.push(b"<"),
            c if c < 0x20 => l.push(b"?"),
            c => l.push(&[c]),
        }
    }
    l.push(b"\"");
}

/// The bytes [`q`] writes for `s`, quotes included.
fn quoted_len(s: &[u8]) -> u32 {
    2 + s.iter().map(|&c| if c == b'"' || c == b'\\' { 2 } else { 1 }).sum::<u32>()
}

fn kq(l: &mut Line, k: &str, v: &[u8]) {
    l.push(b" ");
    l.push(k.as_bytes());
    l.push(b"=");
    q(l, v);
}

fn kn(l: &mut Line, k: &str, v: i32) {
    let _ = ufmt::uwrite!(l, " {}={}", k, v);
}

/// MHz with five decimals, as the readback's `freq` ("146.52000").
fn mhz(l: &mut Line, f: Freq10) {
    let frac = f % 100_000;
    let _ = ufmt::uwrite!(l, "{}.", f / 100_000);
    for d in [10_000, 1_000, 100, 10, 1] {
        l.push(&[b'0' + (frac / d % 10) as u8]);
    }
}

/// A hint's key as text: the arrows as triangles.
fn key_text(k: &str) -> &str {
    match k {
        "\x18\x19" => "▲▼",
        k => k,
    }
}

fn screen_id(s: Screen) -> &'static str {
    match s {
        Screen::Home => "Home",
        Screen::Quick => "Quick",
        Screen::More => "More",
        Screen::Group(_) => "Group",
        Screen::Edit(_) => "Edit",
        Screen::Entry => "Entry",
        Screen::Zones => "Zones",
        Screen::Channels(_) => "Channels",
        Screen::Zone(_) => "Zone",
        Screen::Confirm => "Confirm",
        Screen::Dtmf => "Dtmf",
        Screen::DtmfMems => "DtmfMems",
        Screen::Events | Screen::Event => "Log",
        Screen::Msgs | Screen::Msg => "Msgs",
        Screen::Heard | Screen::Station => "Heard",
        Screen::Scan => "Scan",
        Screen::Status => "Status",
        Screen::About => "About",
        Screen::KeyTest => "KeyTest",
        Screen::Help => "Help",
        Screen::Tones => "Tones",
        Screen::Counter => "Counter",
        Screen::Emergency => "Emergency",
        Screen::Scope => "Scope",
        Screen::ToneSearch => "ToneSearch",
        Screen::ChEdit => "ChEdit",
        Screen::Text => "Text",
        Screen::Save => "Save",
        Screen::Tx => "Transmit",
    }
}

/// Line `i` of the readback into `l` (empty for a line this screen hasn't); false past the last. `drawn`: the
/// screen as drawn (LINK-19.5), for every screen but home's default layout (as Ferrite: its cards aren't text).
pub(crate) fn line(app: &App, i: usize, drawn: bool, l: &mut Line) -> bool {
    if !drawn || app.cur().s == Screen::Home && app.vals[Item::Layout as usize] == 0 {
        return structured(app, i, l);
    }
    match i {
        0..=2 => structured(app, i, l),
        3 => {
            l.clear();
            toast_line(app, l);
            true
        }
        4 => {
            l.clear();
            popup_line(app, l);
            true
        }
        5 => {
            l.clear();
            hints_line(app, l);
            true
        }
        6 => {
            l.clear();
            audio_line(l);
            true
        }
        _ => {
            l.clear();
            let bg = ferrite_ui::theme::map_bg(ferrite_ui::gfx::BG);
            let mut lis = Listener { want: i - 7, n: 0, out: l, got: false, k: 0, row: None, open: false, on: false, style: (0, 0, 0), win: (0, 0, 0, 0), bg };
            // what the radio's own screen shows is as it was
            let shown = app.scope_hash.clone();
            app.draw_screen(&mut crate::draw::AnyPanel(&mut lis), Draw::Full);
            app.scope_hash.iter().zip(&shown).for_each(|(c, was)| c.set(was.get()));
            lis.got
        }
    }
}

fn toast_line(app: &App, l: &mut Line) {
    if let Some(t) = app.toast {
        l.push(b"toast ");
        q(l, t.head.as_bytes());
        l.push(b" ");
        q(l, t.body.as_bytes());
    }
}

fn popup_line(app: &App, l: &mut Line) {
    if let Some(p) = app.popup {
        l.push(b"popup ");
        q(l, p.head.as_bytes());
        l.push(b" ");
        q(l, p.body.as_bytes());
    }
}

/// v0.59, Ferrite's `audio` line (LINK-13.4): what Console's dot by Listen reads.
fn audio_line(l: &mut Line) {
    use crate::listen as a;
    l.push(b"audio");
    for (k, v) in [("made", &a::MADE), ("dropped", &a::DROPPED), ("waits", &a::WAITS), ("clips", &a::CLIPS), ("peak", &a::PEAK), ("gain", &a::GAIN)] {
        kn(l, k, v.load(core::sync::atomic::Ordering::Relaxed) as i32);
    }
}

fn hints_line(app: &App, l: &mut Line) {
    l.push(b"hints");
    for (k, v) in app.hints() {
        l.push(b" ");
        q(l, key_text(k).as_bytes());
        l.push(b" ");
        q(l, v.as_bytes());
    }
}

fn structured(app: &App, i: usize, l: &mut Line) -> bool {
    l.clear();
    let s = app.cur().s;
    match i {
        0 => {
            l.push(b"screen ");
            l.push(screen_id(s).as_bytes());
            l.push(b" ");
            q(l, if app.name().is_empty() { b"Home" } else { app.name().as_bytes() });
            kq(l, "title", app.name().as_bytes());
            true
        }
        1 => {
            l.push(b"state");
            kn(l, "frame", (app.now / 10) as i32);
            kn(l, "dark", app.dark() as i32);
            kn(l, "locked", app.locked() as i32);
            kq(l, "active", &[b'A' + app.active]);
            let letter = [b'A' + app.active];
            kq(l, "keyed", if app.keyed() { &letter } else { b"-" });
            kn(l, "remote", 0);
            kn(l, "heat", app.over.heat());
            kn(l, "theme", app.vals[Item::Theme as usize] as i32);
            true
        }
        2 => {
            l.push(b"bar");
            kn(l, "lock", app.locked() as i32);
            kn(l, "scan", app.scan.on as i32);
            kn(l, "watch", match app.vals[Item::Watch as usize] {
                2 | WATCH_ZONES => 3,
                1 => 2,
                _ => 0,
            });
            kn(l, "battery", app.live.battery_pct as i32);
            kn(l, "low", app.live.battery_low as i32);
            let mut c = Buf::<8>::new();
            if let Some(m) = app.clock() {
                c.push(&[b'0' + (m / 600) as u8, b'0' + (m / 60 % 10) as u8, b':', b'0' + (m % 60 / 10) as u8, b'0' + (m % 10) as u8]);
            }
            kq(l, "clock", c.as_bytes());
            let call = app.set.callsign.as_bytes();
            kq(l, "call", if c.is_empty() { &call[..call.len().min(6)] } else { b"" });
            true
        }
        _ => {
            let k = i - 3;
            let n = body_len(app);
            if k < n {
                body(app, k, l);
                return true;
            }
            match k - n {
                0 => toast_line(app, l),
                1 => popup_line(app, l),
                2 => hints_line(app, l),
                3 => audio_line(l),
                _ => return false,
            }
            true
        }
    }
}

/// How many lines the screen's own part has.
fn body_len(app: &App) -> usize {
    match app.cur().s {
        Screen::Home => SLOTS + 1,
        Screen::Quick | Screen::More | Screen::Group(_) => menu::list(app, app.cur().s).len() + 1,
        Screen::Zones => app.store.zones() as usize + 1,
        Screen::DtmfMems => ferrite_app::data::DTMF_MEMS as usize,
        Screen::Channels(z) => app.store.zone_len(z as u16),
        Screen::Zone(_) => crate::zones::ROWS_N,
        Screen::Scan | Screen::Tx => 1,
        _ => 1,
    }
}

fn card(app: &App, s: u8, l: &mut Line) {
    let sl = app.slots[s as usize];
    let rssi = app.live.rssi[s as usize];
    l.push(b"card ");
    l.push(&[b'A' + s]);
    kn(l, "active", (s == app.active) as i32);
    let mut head = Buf::<28>::new();
    head_text(&app.store, &sl, &mut head);
    kq(l, "head", head.as_bytes());
    kq(l, "state", home::state(app, s).0.as_bytes());
    l.push(b" freq=");
    mhz(l, if app.scan.on && s == app.active { app.scan.f } else { sl.f });
    let name = home::chan_name(app, s).unwrap_or([0; 16]);
    kq(l, "name", crate::store::trim(&name));
    kq(l, "mode", mode_name(sl.mode).as_bytes());
    kq(l, "tone", tone_text(sl.sent_tone()).as_bytes());
    kq(l, "shift", sl.shift_chip().as_bytes());
    kq(l, "power", POWER[sl.power as usize].as_bytes());
    kq(l, "s", home::level(app, rssi).as_bytes());
    kn(l, "meter", w::meter_level(rssi) as i32);
    kn(l, "rx", (home::state(app, s).0 == "busy") as i32);
    kn(l, "scan", (app.scan.on && s == app.active) as i32);
    l.push(if sl.mode == 6 { b" kind=broadcast" as &[u8] } else { b" kind=slot" });
}

/// The broadcast the active slot plays (Ferrite's `bcast` line): its RDS text, "" for none, and how it is received.
fn bcast(app: &App, l: &mut Line) {
    let a = app.active;
    if app.slots[a as usize].mode != 6 {
        return;
    }
    l.push(b"bcast ");
    l.push(&[b'A' + a, b' ']);
    q(l, home::rds_text(app));
    kn(l, "stereo", app.live.stereo as i32);
    kn(l, "dbuv", (app.live.rssi[a as usize] as i32 + 107).max(0));
    kn(l, "snr", app.live.snr as i32);
}

fn row(l: &mut Line, num: Option<u8>, name: &[u8], value: &[u8], sel: bool, grey: bool) {
    l.push(b"row");
    if let Some(n) = num {
        let _ = ufmt::uwrite!(l, " {}", n);
    }
    l.push(b" ");
    q(l, name);
    l.push(b" ");
    q(l, value);
    if sel {
        l.push(b" sel");
    }
    if grey {
        l.push(b" grey");
    }
}

fn body(app: &App, k: usize, l: &mut Line) {
    let nav = app.cur();
    let sel = nav.sel as usize;
    match nav.s {
        Screen::Home if k == SLOTS => bcast(app, l),
        Screen::Home => card(app, k as u8, l),
        Screen::Scan | Screen::Tx => card(app, app.active, l),
        Screen::Quick | Screen::More | Screen::Group(_) => {
            let ents = menu::list(app, nav.s);
            match ents.get(k) {
                Some(e) => row(l, Some(menu::num(nav.s, k, ents.len())), e.name.as_bytes(), menu::row_value(app, e).as_bytes(), k == sel, menu::greyed(app, e).is_some()),
                None => {
                    let e = &ents[sel];
                    l.push(b"help ");
                    q(l, e.name.as_bytes());
                    l.push(b" ");
                    q(l, menu::words(app, e, &mut [0; crate::helptext::MAX]));
                }
            }
        }
        Screen::Zones => {
            let mut v = Buf::<8>::new();
            let _ = ufmt::uwrite!(v, "{}", app.store.zone_len(k as u16));
            row(l, None, crate::chans::zone_name(app, k as u16).as_bytes(), v.as_bytes(), k == sel, false);
        }
        Screen::Channels(z) => {
            if let Some(c) = app.store.nth(z as u16, k) {
                row(l, None, crate::store::trim(&c.name), w::freq3(c.rx).as_bytes(), k == sel, false);
            }
        }
        Screen::Zone(z) => {
            let (n, v) = crate::zones::row_text(app, z, k);
            row(l, None, n.as_bytes(), v.as_bytes(), k == sel, crate::zones::grey(k));
        }
        Screen::Confirm => {
            let (title, what, _) = crate::zones::words(app);
            l.push(b"value ");
            q(l, title.as_bytes());
            kq(l, "text", what.as_bytes());
        }
        Screen::Edit(it) => {
            l.push(b"value ");
            q(l, it.name().as_bytes());
            kq(l, "text", crate::draw::value_text(it, app.edit_val).as_bytes());
        }
        Screen::Entry => {
            l.push(b"value \"Frequency, MHz\"");
            kq(l, "text", app.entry.as_bytes());
        }
        Screen::Dtmf => {
            l.push(b"value ");
            q(l, crate::dtmf::head(app).as_bytes());
            kq(l, "text", app.dtmf.as_bytes());
        }
        Screen::DtmfMems => {
            let (n, v) = crate::dtmf::row_text(app, k as u8);
            row(l, None, n.as_bytes(), v.as_bytes(), k == sel, false);
        }
        Screen::Events | Screen::Event => {
            l.push(b"value \"Event log\"");
            kq(l, "text", crate::log::at(app).map_or(Buf::new(), |e| e.text).as_bytes());
        }
        Screen::Msgs | Screen::Msg => {
            l.push(b"value \"Messages\"");
            kq(l, "text", crate::msgs::shown(app).as_bytes());
        }
        Screen::Heard | Screen::Station => {
            l.push(b"value \"Heard\"");
            kq(l, "text", crate::heard::at(app).map_or(&[][..], |s| s.call.as_bytes()));
        }
        Screen::Emergency => {
            l.push(b"value \"Emergency frequency\"");
        }
        Screen::ChEdit | Screen::Save => {
            l.push(b"value \"Channel\"");
        }
        Screen::Text => {
            l.push(b"value \"Text\"");
            kq(l, "text", app.text.as_bytes());
        }
        Screen::ToneSearch => {
            l.push(b"value \"Tone search\"");
            kq(l, "text", tone_text(app.tsearch.hits[0].tone).as_bytes());
        }
        Screen::Scope => {
            l.push(b"value \"Band scope\"");
            kq(l, "text", ferrite_ui::widgets::freq3(app.scope_centre).as_bytes());
        }
        Screen::Counter => {
            l.push(b"value \"Counter\"");
            kq(l, "text", ferrite_ui::widgets::freq3(app.counter.hits[0].f).as_bytes());
        }
        Screen::Tones => {
            l.push(b"value \"Tones\"");
            let sl = app.slots[app.active as usize];
            kq(l, "text", card_tone(sl.sent_tone(), sl.heard_tone()).as_bytes());
        }
        Screen::KeyTest => {
            l.push(b"value \"Key test\"");
            kq(l, "text", app.keylog[0].map(|e| e.key().name()).unwrap_or("").as_bytes());
        }
        Screen::Status | Screen::About | Screen::Help => {
            let mut sb = Buf::<24>::new();
            sb.push(match app.cur().s {
                Screen::Status => "Status",
                Screen::Help => "Keys",
                _ => "About",
            }.as_bytes());
            l.push(b"value ");
            q(l, sb.as_bytes());
        }
    }
}

// ---- LINK-19.5: the screen as drawn ----

/// A `t` line holds one screen row (items whose top is within [`ROW_PX`] of its first full-height item's line box)
/// and thin items wherever they are, up to about [`LINE_BYTES`]; a fill under [`RECT_MIN_PX`] pixels isn't sent.
const ROW_PX: i32 = 8;
const LINE_BYTES: u32 = 225;
const THIN_PX: i32 = 3;
const RECT_MIN_PX: u32 = 64;

/// The panel a screen is drawn again into: nothing is drawn; each text (`x,y,w,h,font,fg,bg,"text"`, `bg` `-` on the
/// screen's own), coloured fill (`x,y,w,h,colour`) and icon (`x,y,w,h,colour,o`) goes into `t` lines, in drawing
/// order. Only line `want` is written; the others are counted.
struct Listener<'a> {
    want: usize,
    n: usize,
    out: &'a mut Line,
    got: bool,
    k: u32,
    row: Option<(i32, i32)>,
    open: bool,
    on: bool,
    style: (u8, u16, u16),
    win: (i32, i32, i32, i32),
    bg: u16,
}

impl Listener<'_> {
    fn ln(&mut self) -> bool {
        let me = self.n == self.want;
        self.n += 1;
        self.got |= me;
        me
    }

    /// The next item's place: a new line for another row, or when this one is full. True if it goes into the line
    /// being written (a space written before it).
    fn item(&mut self, y: i32, h: i32, n: u32) -> bool {
        let thin = h <= THIN_PX;
        let same = match self.row {
            _ if !self.open => false,
            _ if thin => true,
            None => true,
            Some((t, b)) => y >= t - ROW_PX && y <= b.max(t + ROW_PX),
        };
        if !same || self.k + n > LINE_BYTES {
            (self.row, self.k, self.open) = (None, 0, true);
            self.on = self.ln();
            if self.on {
                self.out.push(b"t");
            }
        }
        if !thin && self.row.is_none() {
            self.row = Some((y, y + h));
        }
        self.k += n;
        if self.on {
            self.out.push(b" ");
        }
        self.on
    }

    fn fill_item(&mut self, color: u16, count: u32) {
        let (x0, y0, x1, y1) = self.win;
        let (w, h) = ((x1 - x0 + 1).max(0) as u32, (y1 - y0 + 1).max(0) as u32);
        if color == self.bg || count != w * h || count < RECT_MIN_PX {
            return;
        }
        let n = 1 + digits(x0) + digits(y0) + digits(w as i32) + digits(h as i32) + 3 + 5;
        if self.item(y0, h as i32, n) {
            let _ = ufmt::uwrite!(self.out, "{},{},{},{},", x0, y0, w, h);
            hex4(self.out, color);
        }
    }

    fn icon_item(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u16) {
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        let n = 1 + digits(x0) + digits(y0) + digits(w) + digits(h) + 3 + 5 + 2;
        if self.item(y0, h, n) {
            let _ = ufmt::uwrite!(self.out, "{},{},{},{},", x0, y0, w, h);
            hex4(self.out, c);
            self.out.push(b",o");
        }
    }

    fn text_item(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, s: &[u8]) {
        let (f, fg, bg) = self.style;
        let own = bg == self.bg;
        let n = 1 + digits(x0) + digits(y0) + digits(x1 - x0 + 1) + digits(y1 - y0 + 1) + digits(f as i32) + 5 + 4 + 1 + if own { 1 } else { 4 } + 1 + quoted_len(s);
        if self.item(y0, y1 - y0 + 1, n) {
            let _ = ufmt::uwrite!(self.out, "{},{},{},{},{},", x0, y0, x1 - x0 + 1, y1 - y0 + 1, f);
            hex4(self.out, fg);
            self.out.push(b",");
            if own {
                self.out.push(b"-");
            } else {
                hex4(self.out, bg);
            }
            self.out.push(b",");
            q(self.out, s);
        }
    }
}

impl Panel for Listener<'_> {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.win = (x0, y0, x1, y1);
    }

    fn push(&mut self, color: u16, count: u32) {
        self.fill_item(color, count);
    }

    fn push_buf(&mut self, _px: &[u16]) {}

    fn mask_hint(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: u16) {
        self.icon_item(x0, y0, x1, y1, c);
    }

    fn text_style(&mut self, f: &'static ferrite_ui::font4::Font4, fg: u16, bg: u16) {
        self.style = (font_id(f), fg, bg);
    }

    fn text_hint(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, s: &[u8]) {
        self.text_item(x0, y0, x1, y1, s);
    }

    fn offscreen(&self) -> bool {
        true // drawn straight through: no bands
    }

    fn text_only(&self) -> bool {
        true
    }
}

fn digits(n: i32) -> u32 {
    let (mut d, mut v) = (if n < 0 { 2 } else { 1 }, n.unsigned_abs() / 10);
    while v > 0 {
        (d, v) = (d + 1, v / 10);
    }
    d
}

fn hex4(l: &mut Line, c: u16) {
    const H: &[u8; 16] = b"0123456789abcdef";
    l.push(&[H[(c >> 12) as usize], H[(c >> 8 & 15) as usize], H[(c >> 4 & 15) as usize], H[(c & 15) as usize]]);
}

/// A font as the readback names it (Ferrite's): 0 UI 12, 1 UI 12 bold, 2 UI 15 bold, 3 name 22, 4 name 26, 5 digits
/// 17, 6 digits 26, 7 digits 28, 8 digits 46; 15 another (its 9, the wordmark's, isn't drawn here: naming it kept it in the image).
fn font_id(f: &'static ferrite_ui::font4::Font4) -> u8 {
    use crate::digits::{DIG_26, DIG_28, DIG_46};
    use ferrite_ui::assets::*;
    use ferrite_ui::fonts::*;
    let all: [&ferrite_ui::font4::Font4; 9] = [&BODY, &BODY_B, &TITLE, &NAME_22, &NAME_26, &DIG_17, &DIG_26, &DIG_28, &DIG_46];
    all.iter().position(|a| core::ptr::eq(*a, f)).map_or(15, |i| i as u8)
}
