//! Pager mode (POCSAG, MENU 0 4 2; Ferrite's DEC-4, DEC-20 and DEC-22): slot C on the pager channel, in APRS mode's place. What
//! it hears goes into the event log, unread until opened; Pages (0 4 2 1) is the log's own list of them (log.rs). The decoder
//! is `upocsag`, out of the receive audio with the chip's high-pass and de-emphasis out (docs/DECODERS.md). Off until switched on.
use crate::decoders::PAGE_HEAD;
use crate::App;
use ferrite_app::data::Src;
use ferrite_app::pager::NAME_MAX;
use ferrite_ui::text::Buf;

/// DEC-4.3: the same page again within this long isn't shown (ms), and how many are looked back at.
const REPEAT_MS: u32 = 600_000;
const SEEN: usize = 16;
/// A page's sound waits for the transmission to end, but no longer than this (ms). The line the decoder listens on is the one the
/// sound is made on: the page that followed in the same transmission was cut in two (Ferrite's DEC-7.2).
const CHIME_MS: u32 = 10_000;

pub(crate) struct Pager {
    /// Pages not opened yet, and whether that is counted.
    pub unread: u16,
    pub counted: bool,
    /// Since the start: the pages shown, and the ones that weren't (empty, or repeats).
    pub boot: u16,
    pub hidden: u16,
    /// The newest one's capcode, and when it came (ms).
    pub last: (u32, u32),
    /// That capcode's name as it came in (DEC-24.1); empty: none.
    pub name: Buf<NAME_MAX>,
    /// APRS mode was on when this took slot C from it: on again when it ends (DEC-20).
    pub took: bool,
    /// The first page came then (ms) that has had no sound yet.
    chime: Option<u32>,
}

impl Pager {
    pub const fn new() -> Pager {
        Pager { unread: 0, counted: false, boot: 0, hidden: 0, last: (0, 0), name: Buf::new(), took: false, chime: None }
    }
}

pub(crate) fn tick(app: &mut App) {
    if !app.pager.counted {
        app.pager.counted = true;
        app.pager.unread = app.store.events().filter(|e| e.unread()).count() as u16;
    }
    if app.pager.chime.is_some_and(|at| !app.on_air() && (!app.live.rx[crate::msgs::C] || app.now.wrapping_sub(at) >= CHIME_MS)) {
        app.pager.chime = None;
        app.push(crate::model::Cmd::Sound(crate::sounds::MESSAGE)); // DEC-7.1: as a message to us
    }
}

/// 0 4 2 2: Pager mode on or off. It and APRS mode never both have slot C: the one it replaced comes back. KISS ends for good
/// (its app would find the cable taken again with no word).
pub(crate) fn set(app: &mut App, on: bool) {
    if on != app.set.pocsag_on {
        app.set.pocsag_on = on;
        if on {
            app.pager.took = app.set.aprs_mode;
            (app.set.aprs_mode, app.set.kiss_port) = (false, 0);
        } else if core::mem::take(&mut app.pager.took) {
            app.set.aprs_mode = true;
        }
    }
}

/// A page the decoder read ([`crate::decoders`]' bytes): through the filter, past the empty ones and the repeats, into the
/// log. Never while keyed: the radio side leaves it waiting. (On a page of the SPI flash, `App::frame`.)
#[inline(never)]
pub(crate) fn heard(app: &mut App, b: &[u8]) {
    let Some((&[c0, c1, c2, c3, function, baud], text)) = b.split_first_chunk::<PAGE_HEAD>() else { return };
    let (cap, only) = (u32::from_le_bytes([c0, c1, c2, c3]), app.set.pocsag_cap);
    if !app.set.pocsag_on || only != 0 && cap != only {
        return;
    }
    // DEC-24.2: Named only keeps the named capcodes' pages (the capcode filter, when set, goes first)
    let name = app.store.pager_name_of(cap);
    if only == 0 && app.set.pocsag_named && name.is_empty() {
        return;
    }
    // DEC-4.2: a page with nothing to read is shown only for the capcode the filter names or a named one
    let empty = !text.iter().any(u8::is_ascii_alphanumeric);
    let text = if text.is_empty() { b"(tone only)" } else { text };
    app.part |= app.cur().s == crate::Screen::Home;
    if only == 0 && name.is_empty() && empty || repeat(app, cap, function, text) {
        app.pager.hidden = app.pager.hidden.saturating_add(1);
        return;
    }
    let mut head = Buf::<20>::new();
    head.push(b"Pager ");
    if name.is_empty() {
        let _ = ufmt::uwrite!(head, "{}", cap);
    }
    head.push(name.as_bytes());
    app.notify_decode(head.as_bytes(), text);
    let p = &mut app.pager;
    p.chime.get_or_insert(app.now);
    p.boot = p.boot.saturating_add(1);
    (p.last, p.name) = ((cap, app.now), name);
    p.counted = false;
    let e = crate::events::Event { seq: 0, src: Src::Pocsag as u8, slot: crate::msgs::C as u8, freq: app.set.pocsag_freq, utc: app.utc().unwrap_or(0), at: app.now, text: Buf::from(text) };
    if app.store.log_page(&e, cap, function, baud, text).is_ok() {
        crate::log::logged(app, e.src);
    }
}

/// DEC-4.3: whether one like it is among the last pages kept.
fn repeat(app: &App, cap: u32, function: u8, text: &[u8]) -> bool {
    let mut b = Buf::new();
    app.store.events().filter(|e| e.src == Src::Pocsag as u8).take(SEEN).any(|e| {
        app.store.log_new(crate::store::EVENTS, e.seq) && app.now.wrapping_sub(e.at) <= REPEAT_MS && e.capcode() == cap && e.function() == function && {
            app.store.page_text(&e, &mut b);
            b.as_bytes() == text
        }
    })
}
