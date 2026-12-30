//! The Console link: Ferrite's link protocol v1, the part this prototype answers so far.
//!
//! - **Answered:** `HELLO`, `INFO`, `READ` (settings, radio), `USED`, `READ_MANY` and `STREAM` of it (channels,
//!   zones, DTMF memories, positions, satellites), `MSGS` and what Console's Messages page does with one (APRS), `LOG_READ` and `STREAM` of it (the event log), `UI` and `STREAM` of it (the screen readback),
//!   `KEY` (Console's keypad and knob on the RT-880's keys), `BAUD` (115200 and 230400), `AUDIO` (what the radio
//!   receives, at 230400: listen.rs), `END`.
//! - **Writes:** `BEGIN`/`END`, `WRITE` (the settings and radio records, in parts), `WRITE_MANY` (channels, DTMF
//!   memories and zones, checked as Ferrite's editors check them, plus the RT-880's frequency range; satellites and their
//!   info, satstore.rs) and `DELETE`.
//! - **Also answered:** `STATE`, `TUNE`, `SLOT`, `CLOCK` and `REBOOT` (into the stock bootloader, for an install);
//!   `SUBSCRIBE` (sub.rs): events as they happen.
//! - **Raw flash:** `DATA_READ` anywhere (backups); `DATA_WRITE` in the name fonts' area alone (fonts.rs).
//! - **Refused for now:** raw writes anywhere else and restore, and `BAUD` to any other rate.
//! - **Unknown type:** the rest (the terminal, ACARS...), which Console meets by polling or by saying the
//!   firmware has no such page.
//!
//! The codec is Ferrite's (`ferrite_core::link`), and every record is written field by field through ferrite-app's
//! `Persist` in the order its own link session writes them, so Console decodes them as a Ferrite radio's.
use crate::keys::{Ev, Key};
use crate::model::*;
use crate::store::{channel_save, zone_save, Bytes as Rd, Store, Win as Window};
use crate::overlay::Work;
use crate::kiss::{self, Kiss};
use crate::packet::FRAME_MAX;
use crate::place::{From, Pos};
use crate::ranges::Job;
use crate::{fonts, heard, keep, msgs, wps, App, Screen};
use ferrite_app::chan::{Channel, MAX_CHANNELS};
use ferrite_app::data::{Src, ZoneCfg, DTMF_MEMS};
use ferrite_app::pager::{PagerName, NAMES, NAME_MAX};
use ferrite_app::persist::{Persist, Sink as PSink};
use ferrite_app::settings::Settings;
use ferrite_ui::text::Buf;
use ferrite_core::link::{self as wire, msg, what, Status, MAX_PAYLOAD, MAX_WIRE, PROTOCOL};

mod sub;

/// The model byte `HELLO` sends after the lists hash. Ferrite's are 1 (RT-950 Pro) and 2 (RM-08); this independent
/// firmware takes one from the top of the range, so no Console but its own takes it for a radio it knows (Ferrite's says
/// "newer than this Console" rather than offering RT-950 updates or SPI addresses).
pub const MODEL_ID: u8 = 0xF8;
/// The firmware version `HELLO` and `INFO` name.
#[cfg(all(feature = "transmit", not(feature = "tx-bench")))]
pub const VERSION: &str = concat!("rt880-ui v", crate::build!(), ".0");
#[cfg(not(feature = "transmit"))]
pub const VERSION: &str = concat!("rt880-ui v", crate::build!(), ".0-rx");
#[cfg(feature = "tx-bench")]
pub const VERSION: &str = concat!("rt880-ui v", crate::build!(), ".0-bench");
/// The SPI layout `HELLO` and `INFO` report: Ferrite's, as a placeholder until the RT-880 has its own (its chip
/// holds the stock data and the factory calibration where Ferrite's layout 3 puts other things). Nothing here
/// writes the SPI flash but the store (store.rs), in its own sectors.
const LAYOUT: u8 = ferrite_core::layout::LAYOUT_VERSION as u8;
/// The cable's resting rate, and the raised one (v0.59; LINK-11): the only two `BAUD` accepts.
pub const REST_BAUD: u32 = 115_200;
const FAST_BAUD: u32 = 230_400;
/// LINK-11: a raised rate with no `HELLO` this long goes back to the resting one.
const BAUD_FALLBACK_MS: u32 = 3_000;
/// LINK-13.5: listening ends when the session has been quiet this long (Console asks again every 3 s).
const LISTEN_QUIET_MS: u32 = 10_000;

/// An answer being written.
pub(crate) type Answer = [u8; MAX_PAYLOAD];

/// Where the link's answers go: the cable's UART.
pub trait Port {
    fn write(&mut self, bytes: &[u8]);
}

/// A `STREAM` (LINK-50): its seq, and for `READ_MANY` what, first and count, moved on frame by frame; for `LOG_READ`
/// before and the most a frame; for `UI` the next readback line; for `HEARD` and `MSGS` the next index.
#[derive(Clone, Copy)]
struct Stream {
    seq: u8,
    p: [u8; 5],
    /// What is streamed.
    ty: u8,
    ui: Option<usize>,
}

/// LINK-19.5: `UI`'s what 3 asks for the screen as drawn.
const UI_DRAWN: u8 = 3;

/// One port's link session: frames in, answers out.
pub struct Link {
    rx: [u8; MAX_WIRE],
    rn: usize,
    /// A whole frame waits for [`Link::poll`].
    have: bool,
    /// A 0x00 arrived: the port is the link's (Ferrite's TERM-2). Bytes before it (Console's Ctrl-C) are the terminal's.
    synced: bool,
    over: bool,
    stream: Option<Stream>,
    /// `UI` answered page by page with `MORE` (LINK-19): the next readback line.
    more: Option<(usize, bool)>,
    /// A key Console holds down (`KEY`'s `DOWN`), since when, and whether its long press has gone, until its `UP`.
    held: Option<(Key, u32, bool)>,
    /// A `WRITE`'s record being put together from its parts: (what, index, total), and how much has come.
    asm: [u8; RECORD_MAX],
    asm_key: (u8, u16, u16),
    asm_len: u16,
    /// When the last frame came.
    last: u32,
    /// A write session (`BEGIN` to `END`).
    session: bool,
    /// The cable's rate, a change the radio side hasn't made yet, and since when a raised one waits for its `HELLO`.
    rate: u32,
    rate_new: bool,
    proving: Option<u32>,
    /// LINK-13: Console listens.
    audio: bool,
    pub hellos: u16,
    kiss: Kiss,
    sub: sub::Sub,
}

impl Default for Link {
    fn default() -> Self {
        Link::new()
    }
}

impl Link {
    /// [`Link::new`] where it is to live (the radio's: a static).
    pub fn new_at(at: &mut core::mem::MaybeUninit<Link>) -> &mut Link {
        new_at!(at: Link { rate; none stream, more, held })
    }

    pub const fn new() -> Self {
        Link { rx: [0; MAX_WIRE], rn: 0, have: false, synced: false, over: false, stream: None, more: None, held: None, asm: [0; RECORD_MAX], asm_key: (0, 0, 0), asm_len: 0, last: 0, session: false, rate: REST_BAUD, rate_new: false, proving: None, audio: false, hellos: 0, kiss: Kiss::new(), sub: sub::Sub::NONE }
    }

    /// A frame waiting to be answered, or a stream being sent.
    pub fn busy(&self) -> bool {
        self.have || self.stream.is_some()
    }

    /// The cable's new rate, once, for the radio side to set when what was sent has gone out (the answer to `BAUD`
    /// goes at the old one).
    pub fn rate_asked(&mut self) -> Option<u32> {
        core::mem::take(&mut self.rate_new).then_some(self.rate)
    }

    /// Whether the receive audio goes to the cable now.
    pub fn listening(&self) -> bool {
        self.audio
    }

    /// LINK-11.1: bytes that don't fit the raised rate: the other end is at 115200 (a program that opened the cable
    /// afresh), so back to it. At 115200 they mean nothing.
    pub fn framing_error(&mut self) {
        if self.rate != REST_BAUD {
            self.rest();
        }
    }

    fn rest(&mut self) {
        (self.rate, self.rate_new, self.proving, self.audio) = (REST_BAUD, true, None, false);
        (self.rn, self.have, self.stream) = (0, false, None);
    }

    /// How long since the last frame.
    pub fn quiet_ms(&self, app: &App) -> u32 {
        app.now.wrapping_sub(self.last)
    }

    /// Whether the link takes another byte now: not while a whole frame waits (the UART's ring holds the rest).
    pub fn ready(&self) -> bool {
        !self.have && !self.kiss.full()
    }

    /// KISS has the cable (0 5 3) and it lost bytes (their count so far): what is in its ring now is to be thrown away.
    pub fn overrun(&mut self, app: &mut App, count: u32) -> bool {
        self.kiss.lost(app, count)
    }

    /// A packet the radio heard on the APRS slot (its check was right): the app's too, with KISS on.
    pub fn packet(&mut self, app: &mut App, frame: &[u8], port: &mut dyn Port) {
        if app.aprs_new() {
            return;
        }
        if self.kiss.on {
            kiss::heard(app, frame, port);
        }
        app.packet(frame);
        if app.digi_on() {
            // (a record that is coming in has the room: then the packet is only remembered against copies)
            let taken = self.asm_len != 0 && self.quiet_ms(app) < LISTEN_QUIET_MS;
            if app.job(crate::Screen::AprsDigi, frame, if taken { &mut [] } else { &mut self.asm }).is_some() {
                self.asm_len = 0;
            }
        }
    }

    /// [`App::packet_due`], or KISS's: the frame to send now, and how ([`App::packet_way`]).
    pub fn packet_due(&mut self, app: &mut App, out: &mut [u8; FRAME_MAX]) -> Option<(usize, (u16, u16))> {
        let (mut n, mut way) = (0, app.packet_way());
        if !app.kiss_set() {
            n = match app.digi_due() {
                Some(n) => {
                    out[..n].copy_from_slice(&self.asm[..n]);
                    n
                }
                None => app.packet_due(out)?,
            };
        } else if self.kiss.on {
            n = self.kiss.due(app)?;
            out[..n].copy_from_slice(&self.asm[1..1 + n]);
            way.0 = self.kiss.flags();
        }
        (n > 0).then_some((n, way))
    }

    /// It went out, `ms` on the air; or why the radio didn't send it.
    pub fn packet_sent(&mut self, app: &mut App, r: Result<u32, &'static str>) {
        if self.kiss.on { self.kiss.sent(app, r) } else { app.packet_sent(r) }
    }

    /// A byte from the cable. A 0x00 ends a frame; one too short to be a frame is only a sync.
    pub fn feed(&mut self, b: u8) {
        if self.have {
            return;
        }
        if self.kiss.on {
            self.kiss.take(b, &mut self.asm);
        }
        if b == 0 {
            let whole = self.synced && !self.over && self.rn >= 5;
            (self.synced, self.over) = (true, false);
            if whole {
                self.have = true;
            } else {
                self.rn = 0;
            }
            return;
        }
        if !self.synced {
            return;
        }
        if self.rn < MAX_WIRE {
            self.rx[self.rn] = b;
            self.rn += 1;
        } else {
            self.over = true;
        }
    }

    /// Answers the frame that came in, or sends a stream's next frame.
    pub fn poll(&mut self, app: &mut App, port: &mut dyn Port) {
        if self.kiss.turn(app) {
            self.rest();
            // nor Console's events between the app's frames, nor the rest of a record it had begun, over the app's bytes in it
            (self.sub.mask, self.asm_len) = (0, 0);
        }
        if self.audio && self.quiet_ms(app) >= LISTEN_QUIET_MS {
            self.audio = false;
        }
        if self.proving.is_some_and(|at| app.now.wrapping_sub(at) >= BAUD_FALLBACK_MS) {
            self.rest();
        }
        app.cable = self.rate;
        if !self.have {
            if self.stream.is_some() {
                self.stream_frame(app, port);
            }
            if let Some((k, at, long)) = self.held {
                let ms = app.now.wrapping_sub(at);
                if ms >= HOLD_MAX_MS || self.quiet_ms(app) >= HELD_QUIET_MS {
                    // held when the cable was pulled, or forgotten: let go (as if used: its short press does nothing)
                    self.held = None;
                    press(app, Ev::Up(k));
                } else if ms >= LONG_MS && !long {
                    self.held = Some((k, at, true));
                    press(app, Ev::Long(k));
                }
            }
            if self.sub.mask != 0 && self.stream.is_none() {
                self.events(app, port);
            }
            return;
        }
        let n = self.rn;
        (self.rn, self.have) = (0, false);
        let frame = wire::parse(&mut self.rx[..n]);
        // KISS has the cable: Console's HELLO ends that, and nothing else is answered
        if self.kiss.on {
            if !matches!(&frame, Ok(f) if f.ty == msg::HELLO) {
                return;
            }
            self.kiss = Kiss::new();
            app.set_value(Item::AprsMode, 0);
            port.write(&[0]); // (KISS's last bytes to the PC are no part of the answer)
        }
        self.last = app.now;
        self.stream = None; // LINK-50: any new request ends a stream
        let mut ans = [0u8; MAX_PAYLOAD];
        let (ty, seq, len) = match frame {
            Err(e) => {
                ans[0] = Status::BadFrame as u8;
                (e.ty, e.seq, 1)
            }
            Ok(f) => {
                let (ty, seq) = (f.ty, f.seq);
                let mut p = [0u8; MAX_PAYLOAD];
                let pl = f.payload.len();
                p[..pl].copy_from_slice(f.payload);
                if ty == msg::STREAM {
                    let inner = p.first().copied().unwrap_or(0);
                    let refused = match inner {
                        _ if pl > 6 || pl < 2 => Some(Status::BadArg),
                        msg::LOG_READ if pl < 5 => Some(Status::BadArg),
                        msg::READ_MANY | msg::UI | msg::LOG_READ | msg::HEARD | msg::MSGS => None,
                        _ => Some(Status::UnknownType),
                    };
                    if let Some(r) = refused {
                        ans[0] = r as u8;
                        send(ty, seq, &ans[..1], port);
                        return;
                    }
                    let mut sp = [0u8; 5];
                    sp[..pl - 1].copy_from_slice(&p[1..pl]);
                    if inner == msg::READ_MANY {
                        sats_settled(app, &sp);
                    }
                    self.stream = Some(Stream { seq, p: sp, ty: inner, ui: (inner == msg::UI).then_some(0) });
                    self.stream_frame(app, port);
                    return;
                }
                (ty, seq, self.handle(app, ty, &p[..pl], &mut ans))
            }
        };
        send(ty, seq, &ans[..len], port);
    }

    fn handle(&mut self, app: &mut App, ty: u8, p: &[u8], a: &mut Answer) -> usize {
        let mut o = Out { a, n: 1 };
        // a change in the channel editor not saved yet: what is read or written next must see it
        if !app.keyed() {
            crate::chedit::flush(app);
        }
        let s = match ty {
            msg::CLOCK => clock(app, p, &mut o),
            // the prototype's own debug message (not Ferrite's; Console never sends it): the radio side's hook
            DEBUG => match DEBUG_HOOK.load(core::sync::atomic::Ordering::Relaxed) {
                0 => Status::UnknownType,
                h => {
                    // SAFETY: only set_debug stores here, a fn of this type
                    let h: DebugFn = unsafe { core::mem::transmute::<usize, DebugFn>(h) };
                    let mut buf = [0u8; 232];
                    let (st, n) = h(p, &mut buf);
                    o.put(&buf[..n.min(buf.len())]);
                    st
                }
            },
            msg::HELLO => {
                self.hellos = self.hellos.wrapping_add(1);
                (self.proving, self.audio) = (None, false); // LINK-13.5: listening ends with the session
                self.sub.mask = 0; // and the events (LINK-46)
                hello(app, &mut o)
            }
            msg::INFO => info(app, &mut o),
            msg::SUBSCRIBE => self.subscribe(app, p, &mut o),
            msg::READ => read(app, p, &mut o),
            msg::USED => used(app, p, &mut o),
            msg::READ_MANY => {
                sats_settled(app, p);
                read_many(app, p, &mut o)
            }
            msg::LOG_READ => log_read(app, p, &mut o).0,
            // LINK-44: the APRS messages; the stations heard
            msg::HEARD | msg::MSGS => {
                // (HEARD's index is one byte)
                lists(app, ty, u16::from_le_bytes([p.first().copied().unwrap_or(0), p.get(1).copied().unwrap_or(0)]), &mut o);
                Status::Ok
            }
            msg::BAUD => match p.get(..4) {
                Some(b) => match u32::from_le_bytes([b[0], b[1], b[2], b[3]]) {
                    r @ (REST_BAUD | FAST_BAUD) => {
                        if r != self.rate {
                            (self.rate, self.rate_new) = (r, true);
                            self.proving = (r != REST_BAUD).then_some(app.now);
                            self.audio &= r != REST_BAUD;
                        }
                        Status::Ok
                    }
                    _ => Status::Refused,
                },
                None => Status::BadArg,
            },
            // LINK-13.4: what the radio receives, 12 kHz; at 115200 it would leave the answers no room
            msg::AUDIO => match p.first() {
                Some(1) if self.rate == REST_BAUD => Status::Refused,
                Some(&on @ (0 | 1)) => {
                    self.audio = on == 1;
                    o.put(&(ferrite_core::rxaudio::RATE_HZ as u16).to_le_bytes());
                    o.put(&(ferrite_core::rxaudio::BLOCK as u16).to_le_bytes());
                    Status::Ok
                }
                Some(2 | 3) => Status::Refused, // a bench build's raw streams
                _ => Status::BadArg,
            },
            msg::BEGIN => match p.get(..2) {
                Some(_) => {
                    (self.session, app.gone) = (true, Default::default());
                    Status::Ok
                }
                None => Status::BadArg,
            },
            msg::END => {
                (self.session, self.asm_len) = (false, 0);
                if app.gone.iter().any(|g| g.0 != 0) {
                    let _ = app.work(Work::Found);
                    app.gone = Default::default();
                }
                Status::Ok
            }
            // v0.47: what writes the flash or moves a slot waits until PTT is let go (Ferrite's Busy: try again)
            msg::WRITE | msg::WRITE_MANY | msg::DELETE | msg::TUNE | msg::MSG_SEND | msg::MSG_STOP | msg::MSG_DELETE | msg::MSG_READ if app.keyed() => Status::Busy,
            msg::WRITE => return self.write(app, p, a),
            // (the satellites' records, the contacts, the channels' positions and the range presets have pages of their own: not
            // through the one for the rest)
            msg::WRITE_MANY if matches!(p.first(), Some(&(what::SAT | what::SAT_INFO | what::CONTACT | what::QUICK | what::POSITION | what::PRESET | what::PRESET_SKIPS))) => {
                return many(p, a, &mut |w, i, rec| match w {
                    what::CONTACT => contact(app, rec),
                    what::QUICK => phrase(app, i, rec),
                    what::SAT | what::SAT_INFO => crate::satstore::write(app, w, i, rec),
                    _ => app.serve(Screen::Lists, Job::Record(w, i, Some(rec))),
                })
            }
            // LINK-55, on a radio with a GPS receiver: a page of its own too
            msg::WRITE_MANY if app.store.wps && p.first() == Some(&what::WAYPOINT) => return many(p, a, &mut |_, i, rec| app.work(Work::WpPut(i, rec))),
            // (a scan's start has one too: after the checks; then the slot as it is with that)
            msg::TUNE if p.get(1) == Some(&wire::tune::SCAN) => {
                let n = app.by_cable(ty, p, a);
                if a[0] != Status::Ok as u8 {
                    return n;
                }
                tune_scan(app, p[0], p[2] == 1);
                let mut o = Out { a, n: 1 };
                slot_answer(app, p[0], &mut o);
                return o.n;
            }
            msg::DELETE if p.len() >= 3 && p[0] == what::PRESET => app.serve(Screen::Lists, Job::Record(p[0], le16(&p[1..]), None)).map_or_else(|e| e.0, |()| Status::Ok),
            msg::WRITE_MANY | msg::DELETE | msg::TUNE | msg::MSG_SEND | msg::MSG_STOP | msg::MSG_DELETE | msg::MSG_READ => return app.by_cable(ty, p, a),
            msg::KEY => key(app, &mut self.held, p, &mut o),
            // LINK-67: the radio state record; LINK-68: a slot tuned by command; LINK-33: a slot read, or set
            msg::STATE if !p.is_empty() => Status::BadArg,
            msg::STATE => {
                o.put(&state_record(app));
                Status::Ok
            }
            msg::FIXED_POS => fixed_pos(app, p, &mut o),
            // LINK-37: "Beacon now"
            msg::BEACON if !p.is_empty() => Status::BadArg,
            msg::BEACON => match msgs::beacon_now(app) {
                Ok(()) => Status::Ok,
                Err((head, body)) => {
                    o.put(head.as_bytes());
                    o.put(b": ");
                    o.put(body.as_bytes());
                    Status::Invalid
                }
            },
            msg::SLOT if p.len() == 1 => slot_answer(app, p[0], &mut o),
            msg::SLOT if app.keyed() => Status::Refused,
            // an editor open on the radio works on the active slot: not changed under it
            msg::SLOT if !matches!(app.screen(), Screen::Home | Screen::Scan) => Status::Busy,
            msg::SLOT => return app.by_cable(ty, p, a),
            // LINK-19: the readback, the first page; MORE the next (what 0-4: all the same here)
            msg::UI => match p.first().copied().unwrap_or(0) {
                w @ 0..=4 => {
                    let drawn = w == UI_DRAWN;
                    self.more = ui_page(app, 0, drawn, &mut o).map(|i| (i, drawn));
                    Status::Ok
                }
                _ => Status::BadArg,
            },
            msg::MORE => {
                match self.more.take() {
                    Some((i, drawn)) => self.more = ui_page(app, i, drawn, &mut o).map(|i| (i, drawn)),
                    None => o.put(&[0]),
                }
                Status::Ok
            }
            // Restore waits for the RT-880's own SPI layout.
            msg::DATA_READ if *p == [fonts::ASK] => {
                let (good, again) = fonts::good();
                app.full |= again; // names in the font they have now
                o.put(&[good as u8]);
                o.put(&fonts::AREA.to_le_bytes());
                o.put(&fonts::ROOM.to_le_bytes());
                o.put(fonts::want());
                Status::Ok
            }
            msg::DATA_READ if *p == [crate::overlay::ASK] && app.on_air() => Status::Busy, // (it loads each)
            msg::DATA_READ if *p == [crate::overlay::ASK] => {
                let (good, stamp) = crate::overlay::good(app);
                app.full = true; // a page that was missing is drawn again
                o.put(&[good, crate::overlay::PAGES + crate::overlay::FONTS]);
                o.put(&crate::overlay::PART.to_le_bytes());
                o.put(&crate::overlay::ROOM.to_le_bytes());
                o.put(&stamp.to_le_bytes());
                Status::Ok
            }
            // (a stored one is read whole for it: 0.35 s)
            msg::DATA_READ if *p == [crate::bootpic::ASK] => {
                if app.on_air() {
                    Status::Busy
                } else {
                    o.put(&[crate::bootpic::good(&app.store) as u8]);
                    o.put(&crate::bootpic::WHERE);
                    Status::Ok
                }
            }
            msg::DATA_READ => data_read(app, p, &mut o),
            msg::DATA_WRITE => data_write(app, p, &mut o),
            // v0.45, LINK-24: into the stock bootloader for an update; refused while transmitting. The answer goes
            // out first: the radio side saves and goes once it has (`reboot_asked`).
            msg::REBOOT if app.keyed() => Status::Busy,
            msg::REBOOT => {
                REBOOT_ASKED.store(true, core::sync::atomic::Ordering::Relaxed);
                Status::Ok
            }
            msg::STOCK_RESTORE | msg::SSB_WRITE => Status::Refused,
            _ => Status::UnknownType,
        };
        o.end(s)
    }

    /// `WRITE` (LINK-21): a record bigger than a frame, in parts in order (what, index, offset, total, bytes); applied
    /// when the last part is in.
    fn write(&mut self, app: &mut App, p: &[u8], a: &mut Answer) -> usize {
        a[0] = Status::BadArg as u8;
        if p.len() < 7 {
            return 1;
        }
        let (w, idx, off, total) = (p[0], le16(&p[1..]), le16(&p[3..]), le16(&p[5..]));
        let data = &p[7..];
        if total as usize > RECORD_MAX || off as usize + data.len() > total as usize {
            return 1;
        }
        if off == 0 {
            (self.asm_key, self.asm_len) = ((w, idx, total), 0);
        } else if self.asm_key != (w, idx, total) || off != self.asm_len {
            return 1; // parts in order, of one record
        }
        app.aprs.digi.n = 0; // (its room)
        self.asm[off as usize..off as usize + data.len()].copy_from_slice(data);
        self.asm_len = off + data.len() as u16;
        if self.asm_len < total {
            a[0] = Status::Ok as u8;
            return 1;
        }
        self.asm_len = 0;
        let rec = &self.asm[..total as usize];
        // (APRS's settings have a page of their own: not through the ones for the rest)
        if w == what::APRS && idx == 0 && !rec.is_empty() {
            return aprs_apply(app, rec, a);
        }
        if idx != 0 || !matches!(w, what::SETTINGS | what::RADIO) {
            a[0] = Status::Refused as u8;
            return 1;
        }
        app.by_cable(w | WHOLE, &self.asm[..total as usize], a)
    }

    /// LINK-50: the stream's next answer, `STREAM_MORE` while more follow, `STREAM` for the last.
    fn stream_frame(&mut self, app: &mut App, port: &mut dyn Port) {
        let Some(mut s) = self.stream.take() else { return };
        let mut ans = [0u8; MAX_PAYLOAD];
        let mut o = Out { a: &mut ans, n: 1 };
        if let Some(i) = s.ui {
            let next = ui_page(app, i, s.p[0] == UI_DRAWN, &mut o);
            let len = o.n;
            send(if next.is_some() { msg::STREAM_MORE } else { msg::STREAM }, s.seq, &ans[..len], port);
            s.seq = s.seq.wrapping_add(1);
            s.ui = next;
            self.stream = next.is_some().then_some(s);
            return;
        }
        if matches!(s.ty, msg::HEARD | msg::MSGS) {
            let next = lists(app, s.ty, le16(&s.p), &mut o);
            let len = o.n;
            send(if next.is_some() { msg::STREAM_MORE } else { msg::STREAM }, s.seq, &ans[..len], port);
            if let Some(i) = next {
                s.seq = s.seq.wrapping_add(1);
                s.p[..2].copy_from_slice(&i.to_le_bytes());
                self.stream = Some(s);
            }
            return;
        }
        if s.ty == msg::LOG_READ {
            let (_, older) = log_read(app, &s.p, &mut o);
            let len = o.n;
            send(if older.is_some() { msg::STREAM_MORE } else { msg::STREAM }, s.seq, &ans[..len], port);
            if let Some(b) = older {
                s.seq = s.seq.wrapping_add(1);
                s.p[..4].copy_from_slice(&b.to_le_bytes());
                self.stream = Some(s);
            }
            return;
        }
        let status = read_many(app, &s.p, &mut o);
        let (first, end) = (le16(&s.p[1..]) as u32, le16(&s.p[1..]) as u32 + le16(&s.p[3..]) as u32);
        let n = indexes(app, s.p[0]).unwrap_or(0) as u32;
        let next = if status == Status::Ok { le16(&o.a[1..]) as u32 } else { first };
        s.p[1..3].copy_from_slice(&(next as u16).to_le_bytes());
        s.p[3..5].copy_from_slice(&(end.saturating_sub(next).min(u16::MAX as u32) as u16).to_le_bytes());
        let more = status == Status::Ok && next > first && next < end.min(n);
        o.a[0] = status as u8;
        if status != Status::Ok {
            o.n = 1;
        }
        let len = o.n;
        send(if more { msg::STREAM_MORE } else { msg::STREAM }, s.seq, &ans[..len], port);
        s.seq = s.seq.wrapping_add(1);
        self.stream = more.then_some(s);
    }
}

/// One page of the readback from line `from`: the more flag, then whole lines, each ended by a newline; the line to go
/// on from when more follow.
fn ui_page(app: &App, from: usize, drawn: bool, o: &mut Out) -> Option<usize> {
    let flag = o.n;
    o.put(&[0]);
    let more = crate::readback::lines(app, from, drawn, &mut |l| {
        let room = MAX_PAYLOAD - o.n;
        if l.len() + 1 > room && o.n > flag + 1 {
            return false;
        }
        o.put(&l.as_bytes()[..l.len().min(room - 1)]);
        o.put(b"\n");
        true
    });
    o.a[flag] = more.is_some() as u8;
    more
}

/// Ferrite's key (by its stock code, `ferrite_core::keys::MAP`) as the RT-880's: the knob and ◀▶ are UP and DOWN;
/// A/B/C and V/M their own jobs (v0.31: on the RT-880's keys EXIT and hold \*).
fn rt880_key(k: ferrite_core::keys::Key) -> Option<Key> {
    use ferrite_core::keys::Key as F;
    Some(match k {
        F::Menu => Key::Menu,
        F::Exit => Key::Exit,
        F::Up | F::Right => Key::Up,
        F::Down | F::Left => Key::Down,
        F::Slot => Key::Slot,
        F::VfoMem => Key::VfoMem,
        F::Star => Key::Star,
        F::Side(2) => Key::Side2,
        F::Side(1) => Key::Side1,
        F::Hash => Key::Hash,
        F::Digit(d) => Key::Digit(d),
        _ => return None,
    })
}

/// A key from the cable: as if pressed, but what it does never transmits (LINK-20: that is for whoever holds the radio; the
/// dialler's MENU keyed it, until v0.80).
fn press(app: &mut App, ev: Ev) {
    app.from_cable = true;
    app.key(ev);
    app.from_cable = false;
}

/// `KEY` (LINK-19): a keypad or side key with its action, or knob steps; remote PTT (LINK-20) is refused here.
fn key(app: &mut App, held: &mut Option<(Key, u32, bool)>, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::keys::Key as F;
    use ferrite_core::link::key as k;
    #[cfg(not(feature = "tx-bench"))]
    use ferrite_core::link::Ptt;
    match (p.first().copied(), p.get(1).copied(), p.len()) {
        (Some(c), Some(a), 2) if c <= k::LAST_CODE => {
            let Some(key) = ferrite_core::keys::MAP.get(c as usize).copied().flatten().and_then(rt880_key) else {
                o.put(b"The RT-880 has no such key.");
                return Status::Invalid;
            };
            app.wake(); // it acts on a dark screen too: Console's own shows what it does
            // BCR-25: Console's ◀▶ seek on a broadcast's VFO, as on Ferrite
            if let (Some(k @ (F::Left | F::Right)), k::SHORT | k::DOWN) = (ferrite_core::keys::MAP[c as usize], a) {
                if app.screen() == Screen::Home && crate::fm::vfo(app) && !app.locked() {
                    crate::fm::start(app, k == F::Right);
                    return Status::Ok;
                }
            }
            match a {
                k::SHORT => {
                    press(app, Ev::Down(key));
                    press(app, Ev::Short(key));
                    press(app, Ev::Up(key));
                }
                k::LONG => {
                    press(app, Ev::Down(key));
                    press(app, Ev::Long(key));
                    press(app, Ev::Up(key));
                }
                k::DOWN => {
                    if let Some((h, ..)) = held.take() {
                        press(app, Ev::Up(h)); // one at a time
                    }
                    press(app, Ev::Down(key));
                    *held = Some((key, app.now, false));
                }
                k::UP => {
                    if let Some((h, at, long)) = held.take() {
                        if !long {
                            press(app, if app.now.wrapping_sub(at) >= LONG_MS { Ev::Long(h) } else { Ev::Short(h) });
                        }
                        press(app, Ev::Up(h));
                    }
                }
                _ => return Status::BadArg,
            }
            Status::Ok
        }
        (Some(k::KNOB), Some(n), 2) => {
            let n = n as i8;
            let key = if n > 0 { Key::Up } else { Key::Down };
            for _ in 0..n.unsigned_abs().min(k::KNOB_MAX as u8) {
                press(app, Ev::Down(key));
                press(app, Ev::Up(key));
            }
            Status::Ok
        }
        #[cfg(feature = "tx-bench")]
        (Some(k::PTT), ..) => match crate::bench::ptt(app, p) {
            Ok(()) => Status::Ok,
            Err(why) => {
                o.put(why.as_bytes());
                Status::Invalid
            }
        },
        #[cfg(not(feature = "tx-bench"))]
        (Some(k::PTT), ..) => match Ptt::decode(p) {
            Some(Ptt::Off) => Status::Ok, // unkey: always ok (nothing was keyed)
            Some(_) => {
                o.put(b"Remote PTT isn't on the RT-880.");
                Status::Invalid
            }
            None => Status::BadArg,
        },
        _ => Status::BadArg,
    }
}

// ---- DATA_READ (LINK-59): raw reads for backups ----

/// `DATA_READ`'s `READ`: address (u32), length (u8, 1 to 232); the answer is the bytes. Read only, anywhere on
/// the SPI flash (0x000000-0x3FFFFF; the calibration too, which is only read). The RT-880's own addition: an
/// address in the MCU's flash (0x08000000-0x0803FFFF: the stock bootloader is its first 10 KB) reads that, on the
/// radio, so the bootloader can be backed up.
///
/// `CRC`: address, length (u32 each); the answer is the CRC-32 (u32). Of the SPI flash alone, 128 KB at the most (0.13 s of
/// the main loop's time, so not on the air): an installer sees by it that a place is blank, without reading it all.
fn data_read(app: &App, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::link::data;
    if let [data::CRC, a0, a1, a2, a3, n0, n1, n2, n3] = *p {
        let (addr, n) = (u32::from_le_bytes([a0, a1, a2, a3]), u32::from_le_bytes([n0, n1, n2, n3]));
        // up to the flash's end, as Ferrite's. (To v0.108 128 KB at most: Console sums a boot picture at once, which is more. 1 MB takes 2.4 s)
        if n == 0 || n > 0x40_0000 || addr > 0x40_0000 - n {
            return Status::BadArg;
        }
        if app.on_air() {
            return Status::Busy;
        }
        o.put(&crate::bootpic::sum(&app.store, addr, n).to_le_bytes());
        return Status::Ok;
    }
    let [op, a0, a1, a2, a3, n] = *p else { return Status::BadArg };
    if op != data::READ {
        return Status::Refused;
    }
    let (addr, n) = (u32::from_le_bytes([a0, a1, a2, a3]), n as usize);
    if n == 0 || n > data::READ_MAX {
        return Status::BadArg;
    }
    let mut buf = [0u8; data::READ_MAX];
    let b = &mut buf[..n];
    let end = addr as u64 + n as u64;
    let ok = if end <= 0x40_0000 { app.store.read_raw(addr, b) } else { mcu_read(addr, b) };
    if !ok {
        return Status::BadArg;
    }
    o.put(b);
    Status::Ok
}

/// `DATA_WRITE` (LINK-60) for the name fonts' area alone (fonts.rs): `ERASE` (a 4 KB sector's address) and `PROGRAM`
/// (an address, 1 to 64 bytes inside one 256-byte page), with Ferrite's own answers. Every other address is refused, its
/// other ops too, and nothing is written while transmitting. Each is read back before it is answered.
fn data_write(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::{link::data, part};
    let [op @ (data::ERASE | data::PROGRAM), ref p @ ..] = *p else { return Status::Refused };
    let [a0, a1, a2, a3, ref d @ ..] = *p else { return Status::BadArg };
    let addr = u32::from_le_bytes([a0, a1, a2, a3]);
    let erase = op == data::ERASE;
    let ok = if erase { d.is_empty() && addr % data::SECTOR == 0 } else { (1..=data::PROGRAM_MAX).contains(&d.len()) && (addr % data::PAGE) as usize + d.len() <= data::PAGE as usize };
    if !ok {
        return Status::BadArg;
    }
    let n = if erase { data::SECTOR } else { d.len() as u32 };
    let pic = crate::bootpic::ours(addr, n);
    let page = crate::overlay::ours(addr, n) || pic;
    if !page && !fonts::ours(addr, n) {
        return Status::Refused;
    }
    if app.on_air() {
        return Status::Busy;
    }
    if pic {
        crate::hello::end(app); // (it may be on the screen)
    }
    app.full |= !page && part::ok(&part::NAMES); // from the first write on none count: all of the screen in the plain ones
    match app.store.fonts_write(addr, (!erase).then_some(d)) {
        Ok(()) => Status::Ok,
        Err(_) => {
            o.put(b"flash: a write failed"); // Ferrite's words: Console tries again on them
            Status::Invalid
        }
    }
}

/// The MCU's own flash, on the radio (read only).
#[cfg(target_os = "none")]
fn mcu_read(addr: u32, b: &mut [u8]) -> bool {
    if addr < 0x0800_0000 || addr as u64 + b.len() as u64 > 0x0804_0000 {
        return false;
    }
    for (k, x) in b.iter_mut().enumerate() {
        // SAFETY: inside the MCU's flash, which is always mapped and readable
        *x = unsafe { core::ptr::read_volatile((addr as usize + k) as *const u8) };
    }
    true
}

#[cfg(not(target_os = "none"))]
fn mcu_read(_: u32, _: &mut [u8]) -> bool {
    false
}

// ---- The radio state (LINK-67), TUNE (LINK-68) and SLOT's answer (LINK-33), in Ferrite's layouts ----

use ferrite_core::link::state as sm;

/// `STATE`'s record: the radio's part, then slots A to C.
fn state_record(app: &App) -> [u8; sm::LEN] {
    let mut b = [0u8; sm::LEN];
    let flags = if app.keyed() { sm::TX } else { 0 } | if crate::DRY { sm::DRY } else { 0 } | if app.locked() { sm::LOCKED } else { 0 } | if app.live.battery_low { sm::BATTERY_LOW } else { 0 };
    b[..4].copy_from_slice(&[sm::VERSION, app.active, flags, app.live.battery_pct]);
    // the battery's mV (v0.32)
    b[4..6].copy_from_slice(&app.live.battery_mv.to_le_bytes());
    // the receiver, the satellites used, the position: a fix or the fixed one, as Ferrite's
    let gps = app.gps_state();
    (b[6], b[7]) = (gps.0 as u8, gps.1);
    let (lat, lon) = app.place().map_or((sm::NO_POS, sm::NO_POS), |p| (p.0.lat, p.0.lon));
    b[8..12].copy_from_slice(&lat.to_le_bytes());
    b[12..16].copy_from_slice(&lon.to_le_bytes());
    for s in 0..SLOTS {
        let at = sm::RADIO_LEN + s * sm::SLOT_LEN;
        slot_state(app, s as u8, &mut b[at..at + sm::SLOT_LEN]);
    }
    b
}

/// The prototype's debug message (0x7E: no Ferrite message uses it). Its payload and answer are the radio side's.
pub const DEBUG: u8 = 0x7E;
/// The radio side's handler: the request's payload, room for the answer; the status and the answer's length.
/// v0.45, LINK-24: REBOOT answered; the radio side goes into the bootloader once it has sent the answer.
static REBOOT_ASKED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether REBOOT was asked (and answered) since the last call.
pub fn reboot_asked() -> bool {
    REBOOT_ASKED.swap(false, core::sync::atomic::Ordering::Relaxed)
}

pub type DebugFn = fn(&[u8], &mut [u8]) -> (Status, usize);
static DEBUG_HOOK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The radio side's DEBUG handler (none: DEBUG is unknown).
pub fn set_debug(h: DebugFn) {
    DEBUG_HOOK.store(h as usize, core::sync::atomic::Ordering::Relaxed);
}

fn slot_state(app: &App, s: u8, b: &mut [u8]) {
    let sl = app.slots[s as usize];
    let bcast = sl.mode == 6; // FM broadcast: the SI4732's, on any slot
    let scanning = app.scan.on && app.active == s;
    let open = !bcast && crate::home::state(app, s).0 == "RX";
    let ch = sl.chan.and_then(|n| app.store.get(n));
    let flags = if ch.is_some() { sm::ON_CHANNEL } else { 0 }
        | if scanning { sm::SCANNING } else { 0 }
        | if open { sm::OPEN } else { 0 }
        | if app.keyed() && app.sent_slot() == s { sm::TRANSMITTING } else { 0 }
        | if bcast { sm::BROADCAST } else { 0 }
        | if app.quiet() >> s & 1 != 0 { sm::MUTED } else { 0 }
        | if app.off >> s & 1 != 0 { sm::OFF } else { 0 };
    let zone = match ch {
        Some(c) if c.zone < app.store.zones() => c.zone,
        _ => sm::NONE,
    };
    let signal = if open || bcast || sl.hf() { app.live.rssi[s as usize] } else { sm::NO_SIGNAL };
    b[0] = flags;
    b[1..3].copy_from_slice(&ch.map_or(sm::NONE, |c| c.num).to_le_bytes());
    b[3..5].copy_from_slice(&zone.to_le_bytes());
    b[5..9].copy_from_slice(&(if scanning { app.scan.f } else { sl.f }).to_le_bytes());
    b[9..11].copy_from_slice(&[sl.mode, sl.power]);
    b[11..13].copy_from_slice(&signal.to_le_bytes());
    if let Some(c) = ch {
        b[13..13 + sm::NAME_LEN].copy_from_slice(&c.name[..sm::NAME_LEN]);
    } else if bcast {
        // the broadcast's RDS station name (LINK-67)
        let ps = app.live.ps[s as usize];
        b[13..13 + ps.len().min(sm::NAME_LEN)].copy_from_slice(&ps[..ps.len().min(sm::NAME_LEN)]);
    }
}

/// `LOG_READ` (LINK-42): the event log newest first, the records numbered below `before`, at most `most` (0: as many as
/// fit). The next number, how many are held, how many follow, then each as Ferrite's `log_record` writes it. With it the
/// `before` a stream goes on from, when older ones are left. Only a page is ever marked unread. A long page's text is in two
/// (DEC-4.5): the second, a number higher, comes first.
fn log_read(app: &App, p: &[u8], o: &mut Out) -> (Status, Option<u32>) {
    let Some(b) = p.get(..4) else { return (Status::BadArg, None) };
    let before = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let most = p.get(4).copied().filter(|&m| m > 0).unwrap_or(u8::MAX);
    let (top, held) = app.store.events_top();
    o.put(&top.to_le_bytes());
    o.put(&held.to_le_bytes());
    let count = o.n;
    o.put(&[0]);
    let (mut n, mut last) = (0u8, None);
    for e in app.store.events().filter(|e| e.seq < before) {
        for second in [true, false] {
            let seq = e.seq + second as u32;
            if second && !e.parts() || seq >= before {
                continue;
            }
            if n == most || !event_record(app, &e, second, o) {
                o.a[count] = n;
                return (Status::Ok, last);
            }
            (n, last) = (n + 1, Some(seq));
        }
    }
    o.a[count] = n;
    (Status::Ok, None)
}

/// An event as Ferrite's `log_record` writes it; `second`: a long page's later part (DEC-4.5), whose number is the next. False,
/// and nothing put, when it doesn't fit.
fn event_record(app: &App, e: &crate::store::Logged, second: bool, o: &mut Out) -> bool {
    let mut whole = Buf::<{ crate::store::PAGE_MAX }>::new();
    app.store.page_text(e, &mut whole);
    let (head, more) = whole.as_bytes().split_at(whole.len().min(crate::store::PART));
    // (nothing of it for DTMF)
    let (name, id, x, y) = match e.src {
        s if s == Src::Pocsag as u8 => (&b""[..], e.capcode(), e.baud(), e.function() as u16),
        s if s == Src::Cw as u8 => (ferrite_core::cwrx::callsign(e.text.as_bytes()).unwrap_or(b""), 0, 0, 0),
        _ => (&b""[..], 0, 0, 0),
    };
    let (t, flags) = if second {
        (more, wire::LOG_PART | 1 << wire::LOG_PART_SHIFT)
    } else {
        (head, (e.parts() as u8 * wire::LOG_LONG) | (e.unread() as u8 * wire::LOG_UNREAD))
    };
    if o.n + wire::LOG_FIXED + 2 + name.len() + t.len() > MAX_PAYLOAD {
        return false;
    }
    o.put(&(e.seq + second as u32).to_le_bytes());
    o.put(&app.event_ago(e).to_le_bytes());
    o.put(&[e.src, e.slot, flags]);
    o.put(&e.freq.to_le_bytes());
    o.put(&id.to_le_bytes());
    o.put(&x.to_le_bytes());
    o.put(&y.to_le_bytes());
    o.text(name);
    o.text(t);
    true
}

/// A message: to us (1), the state, the tries, its age (u32 s), the station and the text.
fn message_record(app: &App, m: &msgs::Msg, o: &mut Out) {
    let (st, tries) = msgs::state(app, m);
    o.put(&[m.flags & msgs::IN, st, tries]);
    o.put(&msgs::ago(app, m).to_le_bytes());
    o.text(m.peer.as_bytes());
    o.text(m.text.as_bytes());
}

/// `MSGS` (LINK-44): how many (u16), then as many as fit from the `from`th, newest first; the next one's index when some are
/// left. `HEARD`: how
/// many (u8), then the stations ([`heard::record`]) from the `from`th (u8).
fn lists(app: &App, ty: u8, from: u16, o: &mut Out) -> Option<u16> {
    if ty == msg::HEARD {
        o.put(&[heard::count(app) as u8]);
        for i in from as u8 as usize..heard::count(app) {
            let Some(s) = heard::get(app, i) else { break };
            let mut b = Buf::new();
            heard::record(app, &s, &mut b);
            if o.n + b.len() > MAX_PAYLOAD {
                return Some(i as u16);
            }
            o.put(b.as_bytes());
        }
        return None;
    }
    o.put(&msgs::held(app).to_le_bytes());
    let (mut back, mut i) = (0, 0);
    while let Some(m) = msgs::next(app, &mut back) {
        if i >= from {
            if o.n + 9 + m.peer.len() + m.text.len() > MAX_PAYLOAD {
                return Some(i);
            }
            message_record(app, &m, o);
        }
        i += 1;
    }
    None
}

/// A length and its bytes, and what follows.
fn cut(p: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&n, rest) = p.split_first()?;
    rest.split_at_checked(n as usize)
}

/// Console's Messages (LINK-45, LINK-49, LINK-52): one sent, by the rules the radio's own are (it transmits, with APRS mode
/// on); one of ours stopped; one deleted; those from a station (or all) read. Named as `MSGS` gives them: the newest that
/// fits.
fn message(app: &mut App, ty: u8, p: &[u8], o: &mut Out) -> Status {
    let (inbound, p) = if ty == msg::MSG_DELETE { (p.first().copied().unwrap_or(0) & msgs::IN, p.get(1..).unwrap_or(&[])) } else { (0, p) };
    let Some((call, rest)) = cut(p) else { return Status::BadArg };
    if ty == msg::MSG_READ {
        o.put(&[msgs::read_all(app, call)]);
        return Status::Ok;
    }
    let Some((text, [])) = cut(rest) else { return Status::BadArg };
    let why: &[u8] = match ty {
        msg::MSG_SEND => {
            let mut to = Buf::new();
            call.iter().for_each(|c| to.push(&[c.to_ascii_uppercase()]));
            if call.len() > 9 || !crate::aprs::addressee(to.as_bytes()) {
                b"to: 1-9 capitals, digits and -"
            } else if text.len() > crate::aprs::TEXT {
                b"message: up to 67 characters"
            } else if let Err((head, body)) = msgs::queue(app, &to, text) {
                o.put(head.as_bytes());
                o.put(b": ");
                o.put(body.as_bytes());
                b""
            } else {
                o.put(&[1]);
                return Status::Ok;
            }
        }
        msg::MSG_STOP if msgs::stop(app, call, text) => return Status::Ok,
        msg::MSG_STOP => b"not being sent",
        _ => {
            if let Some(m) = msgs::find(app, &mut |m| m.flags & msgs::IN == inbound && m.peer.as_bytes().eq_ignore_ascii_case(call) && m.text.as_bytes() == text) {
                msgs::delete(app, &m);
                return Status::Ok;
            }
            b"no such message"
        }
    };
    o.put(why);
    Status::Invalid
}

/// `CLOCK` (LINK-65): UTC seconds set the time, empty reads it; answered with it and its source (0 none, 2 set).
fn clock(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    match *p {
        [] => {}
        [a, b, c, d] => {
            let t = u32::from_le_bytes([a, b, c, d]);
            if !(1_577_836_800..4_102_444_800).contains(&t) {
                return Status::BadArg; // Ferrite's range: 2020 to 2099
            }
            app.set_clock(t);
        }
        _ => return Status::BadArg,
    }
    let t = app.utc();
    o.put(&t.unwrap_or(0).to_le_bytes());
    o.put(&[if t.is_none() { 0 } else if app.gps.clock { 1 } else { 2 }]);
    Status::Ok
}

/// `TUNE` (LINK-68): a slot tuned as the keypad tunes it on home with that slot active; the active slot stays as it
/// was, except that a scan started makes its slot the active one (the prototype scans the active slot). Answered
/// as `SLOT` answers.
fn tune(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::link::tune as t;
    let (s, op, arg) = match p {
        [s, op, arg @ ..] if (*s as usize) < SLOTS => (*s, *op, arg),
        _ => return Status::BadArg,
    };
    let u16_arg = <[u8; 2]>::try_from(arg).ok().map(u16::from_le_bytes);
    let refused = |o: &mut Out, why: &[u8]| {
        o.put(why);
        Status::Invalid
    };
    // what Ferrite's slot_tune refuses, before anything changes
    if app.set.chan_only && s != app.active {
        return refused(o, CHAN_ONLY.as_bytes());
    }
    if let Some(why) = held_c(app).filter(|_| s as usize == msgs::C) {
        return refused(o, why.as_bytes());
    }
    if op != t::SCAN && app.scan.on && app.active == s {
        return refused(o, SCANNING.as_bytes());
    }
    match (op, arg) {
        // (they have the active slot, and the places a scan keeps things in)
        (t::SCAN, [1]) if app.hunting() => return refused(o, b"not in HF mode or a fox hunt"),
        (t::SCAN, [0 | 1]) => {} // (what starts and ends one is on other pages: [tune_scan], after this one)
        (t::CHANNEL, _) => match u16_arg.map(|n| app.store.get(n).map(|c| (c.num, c.rx))) {
            None => return Status::BadArg,
            Some(None) => return refused(o, b"no channel at that number"),
            Some(Some((_, rx))) if !in_range(s, rx) => return refused(o, b"not on this slot"),
            Some(Some((num, _))) => crate::chans::tune(app, s, num),
        },
        (t::STEP, &[v]) if v as i8 != 0 && (v as i8).unsigned_abs() <= 100 => {
            let was = app.active;
            app.active = s;
            for _ in 0..(v as i8).unsigned_abs() {
                crate::home::step(app, (v as i8).signum() as i32, false);
            }
            app.active = was;
        }
        (t::ZONE | t::GROUP, _) => {
            if op == t::ZONE {
                match u16_arg {
                    None => return Status::BadArg,
                    Some(z) if z >= app.store.zones() => return refused(o, b"no such zone"),
                    Some(z) => {
                        let num = app.store.in_zone(z).find(|c| in_range(s, c.rx)).map(|c| c.num);
                        let Some(num) = num else { return refused(o, b"no channel in that zone for this slot") };
                        crate::chans::tune(app, s, num);
                    }
                }
            } else {
                // ◀▶ on a channel: home's keys for the zones, a press at a time
                let &[v] = arg else { return Status::BadArg };
                let v = v as i8 as i32;
                if v == 0 || v.abs() > 100 {
                    return Status::BadArg;
                }
                if app.slots[s as usize].chan.is_none() {
                    return refused(o, b"no bands to step through on the RT-880");
                }
                (0..v.abs()).for_each(|_| crate::chans::group::<0>(app, s, v.signum()));
            }
        }
        _ => return Status::BadArg,
    }
    app.full = true;
    slot_answer(app, s, o)
}

/// TUNE's scan (LINK-68), once `tune` has found nothing against it: on slot `s`, or its end there.
fn tune_scan(app: &mut App, s: u8, on: bool) {
    if !on {
        if app.scan.on && app.active == s {
            crate::scan::stop(app);
        }
        return;
    }
    if app.active != s {
        crate::home::to_slot(app, s); // (another slot's scan ends, and it goes back where it was)
    }
    if !app.scan.on {
        // the scan's screen opens over home alone (Ferrite's too): not over the PIN, nor an editor
        let home = app.cur().s == Screen::Home;
        crate::scan::start(app);
        if !home && app.cur().s == Screen::Scan {
            app.back();
        }
    }
}

/// Why `TUNE` and `SLOT` leave a slot as it is (Ferrite's words, or near them).
const CHAN_ONLY: &str = "channel-only mode: only the active slot can change (PIN-5)";
/// Slot C's, while a mode has it.
fn held_c(app: &App) -> Option<&'static str> {
    app.holder().map(|by| if by == msgs::Holder::Aprs { "APRS mode has slot C" } else { "Pager mode has slot C" })
}
const SCANNING: &str = "the slot is scanning: SIDE2 stops it";

/// `SLOT` written (LINK-33: Ferrite's slotctl.rs): the slot, a mask and the fields it names, as the keypad would set them: on
/// its VFO, or into the channel it is on (EDIT-4). Refused as a whole, with the reason, before anything changes. Then as it is.
fn slot_write(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    use ferrite_core::link::slot as m;
    let &[s @ 0..=2, mask, ref rest @ ..] = p else { return Status::BadArg };
    // the fields the mask names, in this order (its bit, its bytes); the offset is two
    const FIELDS: [(u8, usize); 7] = [(m::FREQ, 4), (m::MODE, 1), (m::POWER, 1), (m::RX_TONE, 2), (m::TX_TONE, 2), (m::OFFSET, 4), (m::OFFSET, 1)];
    let (mut v, mut f) = ([None; 7], rest);
    for (v, &(bit, n)) in v.iter_mut().zip(&FIELDS) {
        if mask & bit != 0 {
            let Some(b) = f.get(..n) else { return Status::BadArg };
            *v = Some(b.iter().rev().fold(0u32, |v, &x| v << 8 | x as u32));
            f = &f[n..];
        }
    }
    if !f.is_empty() || v[6].is_some_and(|split| split > 1) {
        return Status::BadArg;
    }
    let a = s as usize;
    let was = app.slots[a];
    let on = was.chan.and_then(|n| app.store.get(n)).filter(|_| mask & m::VFO == 0);
    let at = Slot { f: v[0].unwrap_or(was.f), ..was };
    let has = |mode: u32| at.modes(app.ssb_patch() == crate::ssb::State::Verified).iter().any(|&i| MODE_IDS[i as usize] as u32 == mode);
    let shift = |o: u32| if v[6] == Some(1) { in_range(s, o) } else { (o as i32).unsigned_abs() < 10_000_000 };
    let edits = mask & !m::ACTIVE != 0;
    let why = if edits && app.set.chan_only {
        CHAN_ONLY
    } else if let Some(why) = held_c(app).filter(|_| edits && a == msgs::C) {
        why
    } else if edits && app.scan.on && app.active == s {
        SCANNING
    } else if v[0].is_some() && on.is_some() {
        "the slot is on a channel: add vfo to tune its VFO"
    } else if !in_range(s, at.f) {
        "frequency: the RT-880 tunes 0.153-1300 MHz"
    } else if v[1].is_some_and(|x| !has(x)) {
        "mode: not on this frequency"
    } else if v[2].is_some_and(|x| x > 2) {
        "power: 0 to 2"
    } else if v[3..5].iter().flatten().any(|&t| !tone_word_ok(t as u16)) {
        "tone: CTCSS 60.0-260.0 Hz or DCS D000-D777"
    } else if v[5].is_some_and(|x| !shift(x)) {
        "offset: under 100 MHz"
    } else {
        ""
    };
    if !why.is_empty() {
        o.put(why.as_bytes());
        return Status::Invalid;
    }
    if let Some(old) = on {
        let mut c = old;
        let g = &mut c.cfg;
        if let Some(x) = v[1] {
            (g.mode, g.narrow) = (x as u8, matches!(x, 1 | 7));
        }
        g.power = v[2].map_or(g.power, |x| x as u8);
        (g.rx_tone, g.tx_tone) = (v[3].map_or(g.rx_tone, |x| x as u16), v[4].map_or(g.tx_tone, |x| x as u16));
        (g.offset, g.split) = v[5].map_or((g.offset, g.split), |x| (x as i32, v[6] == Some(1)));
        if c != old && !crate::chans::put(app, c) {
            o.put(b"not saved into the channel");
            return Status::Invalid;
        }
    } else if edits {
        if let Some(f) = v[0] {
            let _ = crate::chans::to_vfo(app, s, f); // (refused above in channel-only mode)
        } else if was.chan.is_some() {
            crate::chans::leaving(app, a);
            crate::chans::off(&mut app.slots[a], app.own_sq[a]);
        }
        let sl = &mut app.slots[a];
        if let Some(x) = v[1] {
            sl.mode = x as u8;
            if crate::hf::is_ssb(sl.mode) && !crate::hf::is_ssb(was.mode) {
                sl.step = sl.first_step();
            }
        }
        sl.power = v[2].map_or(sl.power, |x| x as u8);
        (sl.rx_tone, sl.tone) = (v[3].map_or(sl.rx_tone, |x| x as u16), v[4].map_or(sl.tone, |x| x as u16));
        (sl.offset, sl.split) = v[5].map_or((sl.offset, sl.split), |x| (x as i32, v[6] == Some(1)));
        let (f, mode) = (sl.f, sl.mode);
        app.push(crate::Cmd::Tune { slot: s, f, mode });
    }
    if mask & m::ACTIVE != 0 {
        crate::home::to_slot(app, s);
    }
    app.full = true;
    slot_answer(app, s, o)
}

/// `SLOT`'s answer: the slot, whether active, its channel (0xFFFF on the VFO), frequency, mode, power, the tones
/// decoded and sent, the shift, and its flags.
fn slot_answer(app: &App, s: u8, o: &mut Out) -> Status {
    use ferrite_core::link::slot as m;
    if s as usize >= SLOTS {
        return Status::BadArg;
    }
    let sl = app.slots[s as usize];
    let ch = sl.chan.and_then(|n| app.store.get(n));
    let scanning = app.scan.on && app.active == s;
    o.put(&[s, (app.active == s) as u8]);
    o.put(&ch.map_or(0xFFFF, |c| c.num).to_le_bytes());
    o.put(&(if scanning { app.scan.f } else { sl.f }).to_le_bytes());
    o.put(&[sl.mode, sl.power]);
    o.put(&sl.rx_tone.to_le_bytes());
    o.put(&sl.tone.to_le_bytes());
    o.put(&sl.offset.to_le_bytes());
    o.put(&[if sl.split { m::SPLIT } else { 0 } | if scanning { m::SCANNING } else { 0 }]);
    Status::Ok
}

/// Not a message: a `WRITE`'s whole record of what, for [`writes`].
const WHOLE: u8 = 0x80;

const TY_SETTINGS: u8 = what::SETTINGS | WHOLE;
const TY_RADIO: u8 = what::RADIO | WHOLE;

/// Whether [`writes`] has it, not [`asks`].
pub(crate) const fn is_write(ty: u8) -> bool {
    ty & WHOLE != 0 || matches!(ty, msg::WRITE_MANY | msg::DELETE)
}

/// What the cable asks for that an install doesn't need, its code on two pages (overlay.rs) that `App::by_cable` alone calls:
/// the records written, here; the answer into `a`, and how long it is.
#[inline(never)]
pub(crate) fn writes(app: &mut App, ty: u8, p: &[u8], a: &mut Answer) -> usize {
    if ty == msg::WRITE_MANY {
        return many(p, a, &mut |w, i, rec| apply(app, w, i, rec));
    }
    let mut o = Out { a, n: 1 };
    let s = match ty {
        TY_SETTINGS => apply_settings(app, p, &mut o),
        TY_RADIO => radio_apply(app, p, &mut o),
        _ => delete(app, p),
    };
    o.end(s)
}

/// And a slot tuned or set, a message sent or deleted.
#[inline(never)]
pub(crate) fn asks(app: &mut App, ty: u8, p: &[u8], a: &mut Answer) -> usize {
    let mut o = Out { a, n: 1 };
    let s = match ty {
        msg::TUNE => tune(app, p, &mut o),
        msg::SLOT => slot_write(app, p, &mut o),
        _ => message(app, ty, p, &mut o),
    };
    o.end(s)
}

// ---- Writes: the records Console writes, checked as Ferrite's link session checks them ----

/// A held key's long press, as this radio's own keys have it (radio: LONG_MS). It is let go once the link has been
/// silent this long, or after Ferrite's 30 s (key::HOLD_MAX_MS).
const LONG_MS: u32 = 500;
const HELD_QUIET_MS: u32 = 5000;
const HOLD_MAX_MS: u32 = ferrite_core::link::key::HOLD_MAX_MS;

/// The largest record a `WRITE` puts together (Ferrite's RECORD_MAX).
const RECORD_MAX: usize = 512;


/// A fixed name field: up to its first 0, printable ASCII only.
fn name_ok(n: &[u8]) -> bool {
    crate::store::trim(n).iter().all(|c| (0x20..0x7F).contains(c))
}

/// The settings record written: Ferrite's own load and sanitize; the protected ones keep the radio's (LINK-5).
fn apply_settings(app: &mut App, rec: &[u8], o: &mut Out) -> Status {
    let old = app.set;
    let mut new = old;
    new.load(&mut Rd { b: rec, n: 0 });
    new.sanitize();
    let call = new.callsign;
    new.set_callsign(call.as_bytes());
    new.region = old.region;
    (new.extend_tx, new.extend_warned) = (old.extend_tx, old.extend_warned);
    (new.pin_mode, new.pin, new.pin_len, new.pin_misses, new.pin_wait) = (old.pin_mode, old.pin, old.pin_len, old.pin_misses, old.pin_wait);
    (new.setup_done, new.cable_port, new.kiss_port) = (old.setup_done, old.cable_port, old.kiss_port);
    (new.spare_tokens, new.spare_temp, new.spare_lock) = ([0; 30], 0, 0);
    if crate::settings_damaged(&new) {
        // the next start would take it for a damaged one: every setting at its default, and the PIN gone
        o.put(b"a setting is out of range");
        return Status::Invalid;
    }
    app.set = new;
    // what this prototype shows and uses of it (v0.48: the end tone, tail and DTMF timing too, not only after a restart)
    app.vals_from_console();
    app.show_theme();
    match app.save_settings() {
        Ok(()) => Status::Ok,
        Err(why) => {
            o.put(why.as_bytes());
            Status::Invalid
        }
    }
}

/// LINK-66: Watch and Battery Save written (the rest of the record is the radio's to say).
fn radio_apply(app: &mut App, rec: &[u8], o: &mut Out) -> Status {
    let [watch, bsave, ref rest @ ..] = *rec else { return Status::BadArg };
    // (a shorter one leaves the message sound)
    let sound = rest.get(1).map_or(app.vals[Item::MsgSound as usize], |&s| s);
    if watch > WATCH_ZONES || bsave > 3 || sound as usize >= ferrite_core::tonegen::CHIME_NAMES.len() {
        o.put(b"watch: 0 to 3, battery save: 0 to 3, message sound: 0 to 5");
        return Status::Invalid;
    }
    for (it, v) in [(Item::Watch, watch), (Item::BattSave, bsave), (Item::MsgSound, sound)] {
        app.vals[it as usize] = v;
    }
    app.full = true;
    match app.save_settings() {
        Ok(()) => Status::Ok,
        Err(why) => {
            o.put(why.as_bytes());
            Status::Invalid
        }
    }
}

/// A tone word as the editors write it: none, CTCSS 60.0-260.0 Hz, or DCS D000-D777.
#[inline(always)]
fn tone_word_ok(t: u16) -> bool {
    match t {
        0 => true,
        _ if t & 0x8000 == 0 => (600..=2600).contains(&t),
        _ => t & !0xC000 <= 0o777,
    }
}

/// A channel record (as `READ_MANY` gives it) checked: the channel, or the refusal and its reason.
fn channel_of(st: &Store, idx: u16, rec: &[u8]) -> Result<Channel, (Status, &'static str)> {
    let Some(c) = crate::store::channel_load(idx, rec) else { return Err((Status::BadArg, "")) };
    let n = crate::store::trim(&c.name).len();
    let g = &c.cfg;
    let hf_mode = c.rx < 6_400_000 && matches!(g.mode, 3..=5);
    let bad = if !name_ok(&c.name) {
        Some("name: printable ASCII only")
    } else if c.name[..n].last() == Some(&b' ') {
        Some("name: no trailing space")
    } else if c.zone != ferrite_app::chan::NO_ZONE && c.zone >= st.zones() {
        Some("zone: no such zone")
    } else if !(ferrite_app::slot::slot_mode_ok(g.mode) || hf_mode) || g.step as usize >= ferrite_app::slot::STEPS.len() {
        Some("mode or step out of range")
    } else if g.power > 2 {
        Some("power: 0 to 2")
    } else if g.busy > 1 {
        Some("busy: 0 or 1")
    } else if g.squelch > ferrite_app::slot::SQ_GLOBAL {
        Some("squelch: 0 to 9, or 10 for the slot's own")
    } else if !tone_word_ok(g.rx_tone) || !tone_word_ok(g.tx_tone) {
        Some("tone: CTCSS 60.0-260.0 Hz or DCS D000-D777")
    } else if !any_range(c.rx) || !any_range(g.rx_of(c.rx)) {
        Some("frequency: the RT-880 tunes 0.153-1300 MHz")
    } else {
        None
    };
    match bad {
        Some(why) => Err((Status::Invalid, why)),
        None => Ok(c),
    }
}

/// A zone record checked: its name and settings, or the refusal and its reason.
fn zone_of(rec: &[u8]) -> Result<([u8; 16], ZoneCfg), (Status, &'static str)> {
    let Some((name, c)) = crate::store::zone_load(rec) else { return Err((Status::BadArg, "")) };
    if !name_ok(&name) || crate::store::trim(&name).is_empty() {
        return Err((Status::Invalid, "name: 1 to 16 printable characters"));
    }
    if c.resume > 12 {
        return Err((Status::Invalid, "resume out of range"));
    }
    if c.pri.iter().flatten().any(|&n| n >= MAX_CHANNELS) {
        return Err((Status::Invalid, "priority channel out of range"));
    }
    Ok((name, c))
}

/// One record of a `WRITE_MANY` applied.
fn apply(app: &mut App, w: u8, idx: u16, rec: &[u8]) -> Result<(), (Status, &'static str)> {
    match w {
        what::CHANNEL if idx < MAX_CHANNELS && rec.is_empty() => {
            app.store.delete(idx).map_err(|why| (Status::Invalid, why))?; // LINK-41.2: length 0 deletes (none there: nothing to do)
            crate::chans::follow(app, idx);
            Ok(())
        }
        what::CHANNEL if idx < MAX_CHANNELS => {
            let c = channel_of(&app.store, idx, rec)?;
            app.store.put(c).map_err(|why| (Status::Invalid, why))?;
            crate::chans::follow(app, idx);
            Ok(())
        }
        what::ZONE if idx <= app.store.zones() => {
            let (name, cfg) = zone_of(rec)?;
            app.store.put_zone(idx, crate::store::trim(&name), cfg).map_err(|why| (Status::Invalid, why))?;
            app.full = true;
            Ok(())
        }
        what::CHANNEL | what::ZONE => Err((Status::BadArg, "")),
        // LINK-56: an empty record clears the memory and its name
        what::DTMF if idx < DTMF_MEMS as u16 => {
            let (d, name) = if rec.is_empty() { Default::default() } else { crate::dtmf::parse(rec)? };
            app.store.put_dtmf(idx as u8, d.as_bytes(), name.as_bytes()).map_err(|why| (Status::Invalid, why))?;
            app.full = true;
            Ok(())
        }
        what::DTMF => Err((Status::NotFound, "")),
        // LINK-75, DEC-24: an empty record clears the name; one capcode has one
        what::PAGER_NAME if idx < NAMES as u16 => {
            let i = idx as u8;
            let n = if rec.is_empty() {
                None
            } else {
                let Some((cap, name)) = rec.split_first_chunk::<4>().filter(|r| r.1.len() >= NAME_MAX) else { return Err((Status::BadArg, "")) };
                let n = PagerName::check(u32::from_le_bytes(*cap), crate::store::trim(&name[..NAME_MAX])).map_err(|why| (Status::Invalid, why))?;
                if (0..NAMES).any(|j| j != i && app.store.pager_name(j).is_some_and(|m| m.capcode == n.capcode)) {
                    return Err((Status::Invalid, "capcode: named already"));
                }
                Some(n)
            };
            app.store.put_pager_name(i, n).map_err(|why| (Status::Invalid, why))?;
            app.full = true;
            Ok(())
        }
        what::PAGER_NAME => Err((Status::NotFound, "")),
        _ => Err((Status::Refused, "")),
    }
}

/// A contact written (APRS-42): added or renamed by its callsign (the index is ignored), or deleted.
fn contact(app: &mut App, rec: &[u8]) -> Result<(), (Status, &'static str)> {
    match keep::put(app, rec) {
        keep::DONE => Ok(()),
        keep::NONE => Err((Status::NotFound, "")),
        keep::FULL => Err((Status::Invalid, "24 contacts")),
        keep::BAD => Err((Status::Invalid, "callsign: capitals, digits and -, 3 to 9")),
        _ => Err((Status::Invalid, "not written")),
    }
}

/// A quick message written (LINK-54): the radio's own words back without the flag, the text left out then.
fn phrase(app: &mut App, i: u16, rec: &[u8]) -> Result<(), (Status, &'static str)> {
    let mut b = [0u8; keep::QUICK];
    b[0] = i.min(255) as u8;
    let put = match b.get_mut(1..1 + rec.len()) {
        _ if rec.is_empty() => return Err((Status::BadArg, "")),
        Some(to) => {
            to.copy_from_slice(rec);
            keep::put(app, &b)
        }
        None => keep::BAD,
    };
    match put {
        keep::DONE => Ok(()),
        keep::NONE => Err((Status::NotFound, "")),
        keep::BAD => Err((Status::Invalid, "quick message: up to 67 printable characters, no | ~ {")),
        _ => Err((Status::Invalid, "not written")),
    }
}

/// APRS's own record written (LINK-43).
fn aprs_apply(app: &mut App, rec: &[u8], a: &mut Answer) -> usize {
    let (mut o, mut why) = (Out { a, n: 1 }, [0u8; 64]);
    let s = match app.job(Screen::AprsTake, rec, &mut why) {
        Some(0) => Status::Ok,
        Some(n) => {
            o.put(&why[..n]);
            Status::Invalid
        }
        None => app.no_page(),
    };
    o.end(s)
}

/// `WRITE_MANY` (LINK-41): what, then records as `READ_MANY` gives them. A malformed frame changes nothing; then
/// each record in turn until one is refused. The answer: the status, how many were applied, a refusal's reason.
/// `apply` takes each: its kind, its index, its bytes (its reason is copied into the answer before anything else is loaded).
#[inline(never)]
fn many(p: &[u8], a: &mut Answer, apply: &mut dyn FnMut(u8, u16, &[u8]) -> Result<(), (Status, &'static str)>) -> usize {
    let Some((&w, recs)) = p.split_first() else {
        a[0] = Status::BadArg as u8;
        return 1;
    };
    let mut r = recs;
    while let Some(&l) = r.get(2) {
        match r.get(3 + l as usize..) {
            Some(rest) => r = rest,
            None => break,
        }
    }
    if !r.is_empty() || recs.is_empty() {
        a[0] = Status::BadArg as u8;
        return 1;
    }
    let mut done = 0u8;
    let mut r = recs;
    let mut status = (Status::Ok, "");
    while let Some(&l) = r.get(2) {
        let (idx, rec) = (le16(r), &r[3..3 + l as usize]);
        match apply(w, idx, rec) {
            Ok(()) => done += 1,
            Err(e) => {
                status = e;
                break;
            }
        }
        r = &r[3 + l as usize..];
    }
    (a[0], a[1]) = (status.0 as u8, done);
    let why = status.1.as_bytes();
    a[2..2 + why.len()].copy_from_slice(why);
    if status.0 == Status::Invalid { 2 + why.len() } else { 2 }
}

/// `DELETE`: a channel, or a zone (its channels then have none).
fn delete(app: &mut App, p: &[u8]) -> Status {
    if p.len() < 3 {
        return Status::BadArg;
    }
    let (w, idx) = (p[0], le16(&p[1..]));
    match w {
        what::CHANNEL if idx < MAX_CHANNELS => {
            if !app.store.has(idx) {
                return Status::NotFound;
            }
            if app.store.delete(idx).is_err() {
                return Status::Refused;
            }
            crate::chans::follow(app, idx);
            Status::Ok
        }
        what::ZONE => {
            if idx >= app.store.zones() {
                return Status::NotFound;
            }
            let r = app.store.delete_zone(idx);
            app.full = true;
            if r.is_ok() { Status::Ok } else { Status::Refused }
        }
        _ => Status::BadArg,
    }
}

fn send(ty: u8, seq: u8, ans: &[u8], port: &mut dyn Port) {
    let mut w = [0u8; MAX_WIRE];
    if let Some(k) = wire::build(ty | wire::ANSWER, seq, ans, &mut w) {
        port.write(&w[..k]);
    }
}

/// An answer's payload being written, after the status byte.
struct Out<'a> {
    a: &'a mut [u8; MAX_PAYLOAD],
    n: usize,
}

impl Out<'_> {
    /// The answer's status, and its length: a refusal carries no partial answer.
    fn end(self, s: Status) -> usize {
        self.a[0] = s as u8;
        if s == Status::Ok || s == Status::Invalid { self.n } else { 1 }
    }

    fn put(&mut self, b: &[u8]) {
        let k = b.len().min(MAX_PAYLOAD - self.n);
        self.a[self.n..self.n + k].copy_from_slice(&b[..k]);
        self.n += k;
    }

    /// A length byte, then the text.
    fn text(&mut self, t: &[u8]) {
        self.put(&[t.len().min(255) as u8]);
        self.put(t);
    }
}

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}

/// LINK-35: whether this build transmits, and never official.
fn build_byte() -> u8 {
    use ferrite_core::link::build;
    build::sent(build::of(crate::TRANSMITS, crate::DRY, crate::DRY), false)
}

fn layouts(o: &mut Out) {
    o.put(&[LAYOUT, LAYOUT]);
}

/// LINK-71: the lists' versions folded as Ferrite folds them (FNV-1a).
fn lists_gen(st: &Store) -> u32 {
    st.versions().iter().fold(0x811C_9DC5u32, |a, &v| v.to_le_bytes().iter().fold(a, |h, &b| (h ^ b as u32).wrapping_mul(0x0100_0193)))
}

fn hello(app: &App, o: &mut Out) -> Status {
    o.put(&[PROTOCOL, MAX_PAYLOAD as u8, 1]); // the cable needs no AUTH (LINK-30)
    o.text(VERSION.as_bytes());
    o.put(&[build_byte()]);
    o.put(&[ferrite_core::link::caps::AUDIO]); // no compression, no line commands
    layouts(o);
    o.put(&lists_gen(&app.store).to_le_bytes());
    o.put(&[MODEL_ID]);
    Status::Ok
}

fn info(app: &App, o: &mut Out) -> Status {
    o.text(VERSION.as_bytes());
    o.put(&app.store.count().to_le_bytes());
    o.put(&app.store.zones().to_le_bytes());
    o.put(&[app.store.presets()]);
    o.put(&(settings_record(app, &mut Window { b: &mut [], from: 0, n: 0 }) as u16).to_le_bytes());
    o.put(&[app.set.region]);
    o.text(app.set.callsign.as_bytes());
    o.put(&[build_byte()]);
    o.put(&[0; 12]); // LINK-35.1: the unique ID, zeros until read (the AT32F423's isn't read yet)
    layouts(o);
    Status::Ok
}

// ---- Records: the same bytes, in the same order, as Ferrite's link session writes them ----

/// A record's bytes `from..from + b.len()` into `b` as it is written out, counting all of it.

/// The settings record as the link reads it: the PIN as zeros (LINK-7). Its whole length.
fn settings_record(app: &App, w: &mut Window) -> usize {
    let m = Settings { pin: 0, pin_misses: 0, pin_wait: 0, ..app.set };
    m.save(w);
    w.n
}

/// LINK-66: Watch, Battery Save, the fix (3 is 3D, 2 is 2D, 0 none), the message sound, the fix's position or the one set by hand
/// (zeros with none), the fix's age.
fn radio_record(app: &App, w: &mut Window) {
    w.put(&[app.vals[Item::Watch as usize], app.vals[Item::BattSave as usize], app.fix().map_or(0, |f| f.fix.clamp(2, 3)), app.vals[Item::MsgSound as usize]]);
    let (p, age) = match app.place() {
        Some((p, From::Gps(age))) => (p, age),
        p => (p.map_or(Pos { lat: 0, lon: 0 }, |p| p.0), 0xFFFF),
    };
    w.put(&p.lat.to_le_bytes());
    w.put(&p.lon.to_le_bytes());
    w.put(&age.to_le_bytes());
}

/// FIXED_POS (LINK-76): the fixed position as MENU 0 6 9 sets it: [1, latitude, longitude, altitude (0x7FFF keeps it)], or [0]
/// for none.
fn fixed_pos(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    match *p {
        [0] => app.set.fixed_on = false,
        [1, a, b, c, d, e, f, g, h, i, j] => {
            let pos = crate::place::Pos { lat: i32::from_le_bytes([a, b, c, d]), lon: i32::from_le_bytes([e, f, g, h]) };
            if pos != pos.on_globe() {
                o.put(b"position out of range");
                return Status::Invalid;
            }
            app.set.fixed = pos;
            app.set.fixed_on = true;
            let alt = i16::from_le_bytes([i, j]);
            if alt != i16::MAX {
                app.set.fixed_alt = alt;
            }
        }
        _ => return Status::BadArg,
    }
    app.dirty = true;
    app.full = true;
    Status::Ok
}



fn read(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    if p.len() < 6 {
        return Status::BadArg;
    }
    let (w, idx, off, len) = (p[0], le16(&p[1..]), le16(&p[3..]) as usize, (p[5] as usize).min(MAX_PAYLOAD - 3));
    let mut buf = [0u8; MAX_PAYLOAD];
    let mut win = Window { b: &mut buf[..len], from: off, n: 0 };
    match w {
        what::SETTINGS if idx == 0 => _ = settings_record(app, &mut win),
        what::RADIO if idx == 0 => radio_record(app, &mut win),
        what::APRS if idx == 0 => {
            let mut r = [0u8; crate::acfg::REC];
            if app.job(Screen::AprsKeep, &[], &mut r).is_none() {
                return app.no_page();
            }
            win.put(&r);
        }
        _ => return Status::BadArg,
    }
    let total = win.n;
    if off > total {
        return Status::BadArg;
    }
    let got = len.min(total - off);
    o.put(&(total as u16).to_le_bytes());
    o.put(&buf[..got]);
    Status::Ok
}

/// How many indexes `w` has.
fn indexes(app: &App, w: u8) -> Option<u16> {
    let st = &app.store;
    match w {
        what::CONTACT => Some(app.keep.contacts as u16),
        what::QUICK => Some(keep::QUICKS as u16),
        what::CHANNEL | what::POSITION => Some(MAX_CHANNELS),
        what::ZONE => Some(st.zones()),
        what::DTMF => Some(DTMF_MEMS as u16),
        what::PAGER_NAME => Some(NAMES as u16),
        what::SAT => Some(wire::SATS_MAX),
        what::SAT_INFO => Some(1),
        what::WAYPOINT if st.wps => Some(st.waypoints(&mut [0; wps::MANY]) as u16),
        _ => crate::lists::indexes(st, w),
    }
}

/// Whether index `i` of `w` holds a record.
fn held(app: &App, w: u8, i: u16) -> bool {
    let st = &app.store;
    match w {
        what::CONTACT => i < app.keep.contacts as u16,
        what::CHANNEL => st.has(i),
        what::ZONE => i < st.zones(),
        what::DTMF => st.dtmf(i as u8).is_some(),
        what::PAGER_NAME => st.pager_name(i as u8).is_some(),
        what::SAT => st.sats.held & 1 << i != 0,
        what::SAT_INFO => st.sats.info,
        what::WAYPOINT => true, // (every index there is)
        _ => crate::lists::held(st, w, i),
    }
}

fn record(app: &App, w: u8, i: u16, win: &mut Window) -> Status {
    let st = &app.store;
    match w {
        // APRS-42: callsign (10) and name (12), padded with zeros, then the flags (0)
        what::CONTACT => match keep::contact(app, i as usize) {
            Some((call, name)) => {
                let mut b = [0u8; keep::CONTACT];
                b[..call.len()].copy_from_slice(call.as_bytes());
                b[10..10 + name.len()].copy_from_slice(name.as_bytes());
                win.put(&b);
            }
            None => return Status::NotFound,
        },
        what::CHANNEL => match st.get(i) {
            Some(c) => channel_save(&c, win),
            None => return Status::NotFound,
        },
        what::ZONE if i < st.zones() => zone_save(&st.zone_name(i), &st.zone_cfg(i), win),
        what::ZONE => return Status::NotFound,
        what::DTMF => match st.dtmf(i as u8) {
            Some((d, name)) => crate::dtmf::save(d.as_bytes(), name.as_bytes(), win),
            None => return Status::NotFound,
        },
        // LINK-75: the capcode, then the name, 0-padded
        what::PAGER_NAME => match st.pager_name(i as u8) {
            Some(n) => {
                let mut b = [0; 4 + NAME_MAX];
                b[..4].copy_from_slice(&n.capcode.to_le_bytes());
                b[4..4 + n.name.len()].copy_from_slice(n.name.as_bytes());
                win.put(&b);
            }
            None => return Status::NotFound,
        },
        // LINK-63, LINK-64
        what::SAT => {
            let mut b = [0; wire::SAT_LEN];
            st.sat_rec(i as u8, &mut b);
            win.put(&b);
        }
        what::SAT_INFO => win.put(&st.sat_info().unwrap_or_default()),
        what::WAYPOINT => {
            let mut l = [0; wps::MANY];
            st.waypoints(&mut l);
            match l.get(i as usize).and_then(|&s| st.waypoint(s)) {
                Some(p) => win.put(&wps::record(&p)),
                None => return Status::NotFound,
            }
        }
        _ => return crate::lists::record(st, w, i, win),
    }
    Status::Ok
}

/// LINK-39: the index count, the first index answered, then the bitmap of the ones holding a record.
fn used(app: &App, p: &[u8], o: &mut Out) -> Status {
    let Some(w) = p.first().copied().filter(|&w| w < what::POSITION) else { return Status::BadArg };
    let Some(n) = indexes(app, w) else { return Status::BadArg };
    let first = if p.len() >= 3 { le16(&p[1..]) } else { 0 };
    if first > n {
        return Status::BadArg;
    }
    let end = (first as u32 + USED_MAX as u32).min(n as u32) as u16;
    o.put(&n.to_le_bytes());
    o.put(&first.to_le_bytes());
    let mut byte = 0u8;
    for i in first..end {
        let k = i - first;
        if held(app, w, i) {
            byte |= 1 << (k % 8);
        }
        if k % 8 == 7 || i + 1 == end {
            o.put(&[byte]);
            byte = 0;
        }
    }
    Status::Ok
}

/// LINK-39: the most indexes one `USED` answer maps.
const USED_MAX: u16 = ((MAX_PAYLOAD - 5) * 8) as u16;

/// The satellites are about to be read: what was sent of them is the list now.
fn sats_settled(app: &mut App, p: &[u8]) {
    if matches!(p.first(), Some(&(what::SAT | what::SAT_INFO))) && app.store.sats.stale() {
        let _ = app.work(Work::SatKeep(true));
        crate::sats::follow(app);
    }
}

/// LINK-40: from `first`, `count` indexes on, each record held, whole, as many as fit; then where to go on from.
fn read_many(app: &mut App, p: &[u8], o: &mut Out) -> Status {
    if p.len() < 5 {
        return Status::BadArg;
    }
    // (the quick messages have a page of their own)
    if p[0] == what::QUICK {
        let n = o.n;
        return match app.job(Screen::QuickMsgs, p, &mut o.a[n..]) {
            Some(k) => {
                o.n += k;
                Status::Ok
            }
            None => app.no_page(),
        };
    }
    let (w, first, count) = (p[0], le16(&p[1..]), le16(&p[3..]));
    let Some(n) = indexes(app, w) else { return Status::BadArg };
    let end = (first as u32 + count as u32).min(n as u32) as u16;
    let next = o.n;
    o.put(&[0, 0]);
    let mut i = first;
    let mut buf = [0u8; MAX_PAYLOAD];
    while i < end {
        if held(app, w, i) {
            let mut win = Window { b: &mut buf, from: 0, n: 0 };
            if record(app, w, i, &mut win) == Status::Ok {
                let k = win.n;
                if o.n + 3 + k > MAX_PAYLOAD {
                    break;
                }
                o.put(&i.to_le_bytes());
                o.put(&[k as u8]);
                o.put(&buf[..k]);
            }
        }
        i += 1;
    }
    o.a[next..next + 2].copy_from_slice(&i.max(first).to_le_bytes());
    Status::Ok
}
