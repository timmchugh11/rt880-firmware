//! The desktop simulator: the RT-880's UI drawn into ferrite-ui's own frame buffer, with a fake radio.
//!
//! - `rt880-sim` opens a window (keys below).
//! - `rt880-sim serve [port]` runs headless: no window, just the radio and its link.
//! - `rt880-sim shots [dir]` writes a scripted walkthrough as PNGs (default `shots/`).
//!
//! The window and `serve` put the radio's cable on TCP, 127.0.0.1:7300 by default, as Ferrite's simulator's
//! `--term-tcp` does: Ferrite Console reaches it through its development bridge
//! (`console/tools/bridge.py --tcp 127.0.0.1:7300`, then Console at http://localhost:1420/?bridge, Bridge).
//!
//! The window and `serve` keep the radio's SPI flash in a file, `rt880-spi.bin` (or the path in `RT880_SPI`), so
//! what is written survives a restart; delete the file for a fresh radio. The walkthrough uses a fresh one in
//! memory.
//!
//! The channel names' fonts and the large digits are read from that flash, as on the radio. Each start puts this build's
//! own there, as an install does; with `--no-fonts` added to any of these, what is there stays (a fresh flash has none:
//! the plain fonts), and `--fonts=FILE` puts that file's bytes there (another build's part, one cut short).
//! `rt880-sim fonts FILE` writes them to a file, the part tools/build.py puts after the slot image.
mod gps_shots;
mod system_shots;

use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::panel::{H, W};
use rt880_app::link::{Link, Port};
use rt880_app::store::{Done, Flash};
use rt880_app::{fonts, App, Cmd, Ev, Key, Live};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

mod aprs;

/// The RT-880's 4 MB SPI flash: in a file, written through on every erase and program, or in memory. A new one is
/// all 0xFF but for stand-in calibration sectors at 0x000000 and 0x001000 (a 0x9A marker and a pattern, not real
/// data), which the firmware must never touch: an erase or program there stops the simulator. One chip a process,
/// the store reads and writes it through [`Spi`].
struct Chip {
    mem: Vec<u8>,
    file: Option<std::fs::File>,
}

static CHIP: Mutex<Option<Chip>> = Mutex::new(None);
const SPI_SIZE: usize = 4 << 20;
const CAL_END: u32 = 0x2000;

impl Chip {
    fn blank() -> Chip {
        let mut mem = vec![0xFF; SPI_SIZE];
        for (k, b) in mem[..CAL_END as usize].iter_mut().enumerate() {
            *b = (k as u8).wrapping_mul(7) ^ 0x5A;
        }
        (mem[0], mem[1], mem[0x1000], mem[0x1001]) = (0x9A, 0x00, 0x9A, 0x01);
        Chip { mem, file: None }
    }

    fn open(path: &Path) -> std::io::Result<Chip> {
        use std::io::{Seek, SeekFrom};
        let mut c = Chip::blank();
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        if f.metadata()?.len() == SPI_SIZE as u64 {
            f.read_exact(&mut c.mem)?;
        } else {
            f.set_len(0)?;
            f.write_all(&c.mem)?;
            f.seek(SeekFrom::Start(0))?;
        }
        c.file = Some(f);
        Ok(c)
    }

    fn through(&mut self, a: u32, n: usize) {
        use std::io::{Seek, SeekFrom};
        if let Some(f) = self.file.as_mut() {
            let ok = f.seek(SeekFrom::Start(a as u64)).and_then(|_| f.write_all(&self.mem[a as usize..a as usize + n]));
            if let Err(e) = ok {
                eprintln!("spi: writing the file failed: {e}");
            }
        }
    }

    fn erase(&mut self, a: u32) {
        assert!(a >= CAL_END, "spi: erase of the calibration at {a:#08x}");
        self.mem[a as usize..a as usize + 0x1000].fill(0xFF);
        self.through(a, 0x1000);
    }

    fn program(&mut self, a: u32, d: &[u8]) {
        assert!(a >= CAL_END, "spi: program of the calibration at {a:#08x}");
        for (k, &x) in d.iter().enumerate() {
            self.mem[a as usize + k] &= x;
        }
        self.through(a, d.len());
    }
}

fn chip() -> std::sync::MutexGuard<'static, Option<Chip>> {
    CHIP.lock().unwrap_or_else(|e| e.into_inner())
}

/// The chip as the store's flash.
struct Spi;

impl Flash for Spi {
    fn read(&self, a: u32, b: &mut [u8]) {
        let c = chip();
        let m = &c.as_ref().expect("a chip").mem;
        b.copy_from_slice(&m[a as usize..a as usize + b.len()]);
    }

    fn erase(&mut self, a: u32) -> Done {
        chip().as_mut().expect("a chip").erase(a);
        Ok(())
    }

    fn program(&mut self, a: u32, d: &[u8]) -> Done {
        chip().as_mut().expect("a chip").program(a, d);
        Ok(())
    }
}

/// The fonts' part for this build: Ferrite's header, the names' pixels, the digits', the help texts.
fn font_part() -> Vec<u8> {
    let mut body = ferrite_ui::names::body();
    body.extend(rt880_app::digits::body());
    body.extend(rt880_app::helptext::body());
    let mut v = ferrite_core::part::header(&ferrite_core::part::NAMES, ferrite_core::BUILD, &body).to_vec();
    v.extend(body);
    v
}

/// The fonts' reader, as the radio's.
fn font_read(a: u32, b: &mut [u8]) -> bool {
    fonts::at(a, b.len()).map(|a| Spi.read(a, b)).is_some()
}

/// The fonts put on the chip, as an install leaves them (`--no-fonts`: not; `--fonts=FILE`: these), and checked.
fn mount_fonts() {
    if !std::env::args().any(|a| a == "--no-fonts") {
        let other = std::env::args().find_map(|a| Some(std::fs::read(a.strip_prefix("--fonts=")?).expect("the fonts' file")));
        let v = other.unwrap_or_else(font_part);
        let mut c = chip();
        let c = c.as_mut().expect("a chip");
        if c.mem[fonts::AREA as usize..][..v.len()] != v {
            (fonts::AREA..fonts::AREA + v.len() as u32).step_by(0x1000).for_each(|a| c.erase(a));
            c.program(fonts::AREA, &v);
        }
    }
    fonts::mount(font_read);
    let names = ferrite_core::part::ok(&ferrite_core::part::NAMES);
    eprintln!("fonts: {}", if fonts::digits() { "good" } else if names { "the names' alone: the digits in a plain one" } else { "none: the plain ones" });
}

/// A fresh chip in memory (the walkthrough).
fn spi_memory() -> &'static mut dyn Flash {
    *chip() = Some(Chip::blank());
    Box::leak(Box::new(Spi))
}

/// The chip in the file the window and `serve` keep it in.
fn spi_file() -> &'static mut dyn Flash {
    let path = std::env::var_os("RT880_SPI").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("rt880-spi.bin"));
    *chip() = Some(match Chip::open(&path) {
        Ok(c) => {
            eprintln!("spi: {}", path.display());
            c
        }
        Err(e) => {
            eprintln!("spi: {} not available ({e}): this run's writes are kept in memory only", path.display());
            Chip::blank()
        }
    });
    Box::leak(Box::new(Spi))
}

const CABLE_PORT: u16 = 7300;

/// The radio's cable on TCP: the bytes a client sends, and where the link's answers go. One client at a time (a new
/// one takes over, as a cable plugged into another PC).
struct Cable {
    rx: Receiver<u8>,
    out: Arc<Mutex<Option<TcpStream>>>,
    pending: VecDeque<u8>,
}

impl Cable {
    fn listen(port: u16) -> std::io::Result<Cable> {
        let l = TcpListener::bind(("127.0.0.1", port))?;
        let (tx, rx) = channel();
        let out = Arc::new(Mutex::new(None));
        let shared = out.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                eprintln!("cable: connected ({})", s.peer_addr().map(|a| a.to_string()).unwrap_or_default());
                let _ = s.set_nodelay(true);
                *shared.lock().unwrap() = s.try_clone().ok();
                let tx = tx.clone();
                let mut rd = s;
                std::thread::spawn(move || {
                    let mut b = [0u8; 512];
                    loop {
                        match rd.read(&mut b) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                for &x in &b[..n] {
                                    if tx.send(x).is_err() {
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    eprintln!("cable: disconnected");
                });
            }
        });
        Ok(Cable { rx, out, pending: VecDeque::new() })
    }
}

struct Wire<'a>(&'a Arc<Mutex<Option<TcpStream>>>, bool);

impl Port for Wire<'_> {
    fn write(&mut self, bytes: &[u8]) {
        if self.1 {
            trace("<-", bytes.strip_suffix(&[0]).unwrap_or(bytes), true);
        }
        if let Some(s) = self.0.lock().unwrap().as_mut() {
            let _ = s.write_all(bytes);
        }
    }
}

/// RT880_TRACE=1: each frame on the cable, its type and seq (and an answer's status), on stderr.
fn trace(dir: &str, wire: &[u8], answer: bool) {
    let mut f = wire.to_vec();
    match ferrite_core::link::parse(&mut f) {
        Ok(fr) if answer => eprintln!("link {dir} {:02X} seq {:3} status {} ({} B)", fr.ty, fr.seq, fr.payload.first().copied().unwrap_or(0xFF), fr.payload.len()),
        Ok(fr) => eprintln!("link {dir} {:02X} seq {:3} ({} B)", fr.ty, fr.seq, fr.payload.len()),
        Err(_) => eprintln!("link {dir} ?? ({} B on the wire)", wire.len()),
    }
}

/// The stand-in radio's broadcast stations: the frequency, the RDS station name and radio text (none: not sent).
const STATIONS: [(u32, &[u8; 8], &str); 4] = [
    (8_910_000, b"LOCAL FM", "Now playing: Harvest Moon by Neil Young, live at Massey Hall 71"),
    (9_350_000, b"NEWS    ", ""),
    (9_850_000, b"TALK FM ", "The phone-in, until ten"),
    (10_090_000, b"        ", ""),
];

/// A stand-in radio: what each slot is tuned to, and a signal on a few frequencies.
struct Fake {
    f: [u32; 3],
    /// The broadcast's seek: its number and when it lands, and the last landing.
    seek: (u8, u32),
    sought: (u8, u16),
    /// The SSB patch on its way in, percent.
    loading: u8,
}

impl Fake {
    fn new(app: &App) -> Self {
        Fake { f: [app.slot(0).f, app.slot(1).f, app.slot(2).f], seek: (0, 0), sought: (0, 0), loading: 0 }
    }

    fn apply(&mut self, c: Cmd) {
        if let Cmd::Tune { slot, f, .. } = c {
            self.f[slot as usize] = f;
        }
    }

    /// A seek lands after 1.5 s, on the next of the stations round the band (the one it began from: none other).
    fn seeks(&mut self, app: &App, ms: u32) {
        let Some(a) = app.seeking() else { return };
        if self.seek.0 != a.n {
            self.seek = (a.n, ms + 1500);
        } else if ms >= self.seek.1 {
            let (f, span) = (app.slot(app.active()).f / 1000, (a.hi - a.lo) as u32);
            let on = |s: u32| if a.up { s + span - f } else { f + span - s } % span;
            let next = STATIONS.iter().map(|s| s.0 / 1000).min_by_key(|&s| if s == f { span } else { on(s) });
            self.sought = (a.n, next.unwrap_or(0) as u16);
        }
    }

    fn live(&mut self, app: &App, ms: u32) -> Live {
        self.seeks(app, ms);
        let mut l = Live::new();
        for s in 0..3 {
            let wobble = ((ms / 170 + s as u32 * 7) % 9) as i16;
            let busy = [14_550_000u32, 14_562_500, 14_575_000, 14_570_000, 43_350_000];
            l.rssi[s] = if s == 2 {
                -68 + wobble
            } else if self.f[s] < 3_000_000 {
                -79 + wobble * 2
            } else if busy.contains(&self.f[s]) {
                -84 + wobble * 2
            } else {
                -124 + wobble / 3
            };
        }
        // the active slot on a broadcast station: its RDS, in at once
        let a = app.active();
        if app.slot(a).mode == 6 {
            if let Some((_, ps, rt)) = STATIONS.iter().find(|s| s.0 == app.slot(a).f) {
                l.ps[a] = **ps;
                l.rt[..rt.len()].copy_from_slice(rt.as_bytes());
                (l.stereo, l.snr) = (true, 24);
            }
        }
        l.sought = self.sought;
        l.minutes = (19 * 60 + 6 + ms / 60_000) as u16; // the simulator's own clock; the radio's comes from Console
        l.battery_pct = 82;
        l.loading = self.loading;
        l
    }
}

struct Sim {
    app: App,
    fb: FrameBuffer,
    fake: Fake,
    ms: u32,
    link: Link,
    cable: Option<Cable>,
    trace: bool,
    tin: Vec<u8>,
    /// v0.41: the stand-in radio's band scope sweep.
    scope: rt880_app::model::ScopeLive,
    /// What a scene has the radio hear, over the stand-in's own.
    script: Option<fn(u32, &mut Live)>,
    /// The callsign on its way out in CW, until then.
    cw_till: Option<u32>,
    /// The crossband repeater's two chips, made up.
    xb: rt880_app::xbfake::Pair,
}

impl Sim {
    fn new(spi: &'static mut dyn Flash) -> Self {
        let mut app = App::new();
        let how = app.mount(spi);
        eprintln!("spi: store {how:?}, {} channels, {} zones", app.store().count(), app.store().zones());
        mount_fonts();
        let fake = Fake::new(&app);
        let trace = std::env::var_os("RT880_TRACE").is_some();
        let mut s = Sim { app, fb: FrameBuffer::new(), fake, ms: 0, link: Link::new(), cable: None, trace, tin: Vec::new(), scope: rt880_app::model::ScopeLive::new(), script: None, cw_till: None, xb: rt880_app::xbfake::Pair::new() };
        s.run(50);
        s
    }

    /// The cable on TCP (see the top); without it the link just isn't reachable.
    fn with_cable(mut self, port: u16) -> Self {
        match Cable::listen(port) {
            Ok(c) => {
                eprintln!("cable: 127.0.0.1:{port} (Console: tools/bridge.py --tcp 127.0.0.1:{port})");
                self.cable = Some(c);
            }
            Err(e) => eprintln!("cable: 127.0.0.1:{port} not available: {e}"),
        }
        self
    }

    /// The cable's bytes into the link, its answers out (a stream's frames as they come).
    fn serve_link(&mut self) {
        let Sim { app, link, cable, trace: tr, tin, .. } = self;
        let Some(c) = cable.as_mut() else { return };
        while let Ok(b) = c.rx.try_recv() {
            c.pending.push_back(b);
        }
        for _ in 0..16 {
            while link.ready() {
                match c.pending.pop_front() {
                    Some(b) => {
                        if *tr {
                            if b == 0 {
                                if !tin.is_empty() {
                                    trace("->", tin, false);
                                }
                                tin.clear();
                            } else {
                                tin.push(b);
                            }
                        }
                        link.feed(b)
                    }
                    None => break,
                }
            }
            link.poll(app, &mut Wire(&c.out, *tr));
            if c.pending.is_empty() && link.ready() {
                link.poll(app, &mut Wire(&c.out, *tr)); // a stream's next frame
            }
        }
    }

    /// Time passes in 10 ms ticks, a render after each, as the radio's UI task would.
    fn run(&mut self, ms: u32) {
        let end = self.ms + ms;
        while self.ms < end {
            self.ms += 10;
            let mut live = self.fake.live(&self.app, self.ms);
            // the scan's verdict (v0.31): the stand-in radio "listens" on its busy frequencies at once
            let a = self.app.active();
            let sl = self.app.scan_look().unwrap_or(self.app.slot(a).air());
            let busy = live.rssi[a] > -100 && a != 2 && self.app.scan_look().is_none_or(|l| l.f == 43_350_000);
            live.rx[a] = busy;
            live.heard = Some((sl.f, sl.rx_tone, busy));
            // v0.41: a sweep every 60 ms: a noise floor with the demo's busy frequencies standing out
            // (home's strip: after 10 s of quiet, as Battery Save lets the radio)
            let quiet = self.ms.wrapping_sub(self.app.last_input()) > 10_000;
            if let Some(q) = self.app.scoping().or(self.app.strip().filter(|_| quiet)) {
                if q.listen.is_none() && self.ms % 60 == 0 {
                    let n = q.n as usize;
                    let sw = self.scope.sweeps as usize;
                    (self.scope.centre, self.scope.n) = (q.centre, q.n);
                    for i in 0..n {
                        let f = (q.centre as i64 + (i as i64 - n as i64 / 2) * q.step as i64) as u32;
                        let mut v = 38 + ((i * 7 + sw * 3) % 6) as u8;
                        for (bf, lv) in [(14_550_000u32, 96u8), (14_562_500, 78), (14_575_000, 64), (14_570_000, 70), (14_500_000, 58)] {
                            if f.abs_diff(bf) <= q.step / 2 {
                                v = lv - ((sw % 3) as u8) * 2;
                            }
                        }
                        self.scope.bars[i] = v;
                    }
                    self.scope.sweeps = self.scope.sweeps.wrapping_add(1);
                }
                self.scope.open = q.listen.is_some();
                live.scope = self.scope;
            }
            if let Some(f) = self.script {
                f(self.ms, &mut live);
            }
            self.app.xb_step(self.ms, &mut self.xb);
            assert_eq!(self.xb.bad, None, "the crossband repeater");
            self.app.tick(self.ms, &live);
            while let Some(c) = self.app.pop_cmd() {
                if c == Cmd::Tx(false) && !self.app.cw_id().is_empty() {
                    self.cw_till = Some(self.ms + 4_000);
                }
                self.fake.apply(c);
            }
            if self.cw_till.is_some_and(|t| self.ms >= t) {
                self.cw_till = None;
                self.app.cw_id_done(true);
            }
            self.serve_link();
            self.app.render(&mut self.fb);
        }
    }

    fn ev(&mut self, e: Ev) {
        self.app.key(e);
        self.run(20);
    }

    fn tap(&mut self, k: Key) {
        self.ev(Ev::Down(k));
        self.ev(Ev::Short(k));
        self.ev(Ev::Up(k));
    }

    fn hold(&mut self, k: Key) {
        self.ev(Ev::Down(k));
        self.run(500);
        self.ev(Ev::Long(k));
        self.ev(Ev::Up(k));
    }

    fn digits(&mut self, s: &str) {
        for c in s.bytes() {
            match c {
                b'0'..=b'9' => self.tap(Key::Digit(c - b'0')),
                b'*' => self.tap(Key::Star),
                b'#' => self.tap(Key::Hash),
                _ => {}
            }
        }
    }
}

fn save_png(fb: &FrameBuffer, path: &Path) {
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().expect("png header");
    wr.write_image_data(&fb.rgb()).expect("png data");
}

/// v0.50: the channel number typed, the menus as they are now.
fn menu_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        sim.run(200);
        let p = dir.join(format!("menu-{}.png", name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    sim.run(1500);
    sim.tap(Key::Exit); // B, on a channel
    sim.digits("2");
    shot(&mut sim, "1-number");
    sim.digits("999");
    shot(&mut sim, "2-empty");
    sim.digits("9");
    shot(&mut sim, "3-frequency");
    for (name, keys) in [("4-more", "0"), ("5-watch", "01"), ("6-system", "07"), ("7-light", "0741"), ("8-transmit", "08"), ("9-dtmf", "085"), ("10-status", "06"), ("17-mic-gain", "0831"), ("18-tail", "088")] {
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.hold(Key::Exit);
        }
        sim.tap(Key::Menu);
        sim.digits(keys);
        shot(&mut sim, name);
    }
    // v0.66: the zones and their channels, a zone's settings, and the question before one is deleted
    for (name, keys, down, k) in [("22-zones", "021", 0, None), ("23-channels", "0211", 1, Some(Key::Hash)), ("24-delete-channel", "0211", 1, Some(Key::Star)), ("25-delete-zone", "021", 0, Some(Key::Star))] {
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.hold(Key::Exit);
        }
        sim.tap(Key::Menu);
        sim.digits(keys);
        (0..down).for_each(|_| sim.tap(Key::Down));
        if let Some(k) = k {
            sim.tap(k);
        }
        shot(&mut sim, name);
    }
    sim.tap(Key::Exit);
    sim.hold(Key::Menu);
    shot(&mut sim, "26-zone");
    (0..4).for_each(|_| sim.tap(Key::Down));
    (0..5).for_each(|_| sim.tap(Key::Menu));
    (0..2).for_each(|_| sim.tap(Key::Down));
    sim.tap(Key::Menu);
    shot(&mut sim, "27-zone-scan");
    (0..5).for_each(|_| sim.tap(Key::Down));
    shot(&mut sim, "28-zone-grey");
    // v0.66: the DTMF memories
    for (i, d, n) in [(0u8, b"*79#A" as &[u8], b"Link on" as &[u8]), (1, b"0123456789ABCD*#", b"IRLP 3500"), (4, b"5", b"")] {
        sim.app.store_mut().put_dtmf(i, d, n).expect("stored");
    }
    for (name, keys) in [("19-dtmf-memories", "0852"), ("20-dtmf-memory", "08521"), ("21-dtmf-dialer", "0851")] {
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.hold(Key::Exit);
        }
        sim.tap(Key::Menu);
        sim.digits(keys);
        shot(&mut sim, name);
    }
    while sim.app.screen() != rt880_app::Screen::Home {
        sim.hold(Key::Exit);
    }
    sim.tap(Key::Side2);
    for name in ["11-scan", "12-scan", "13-scan"] {
        sim.run(700);
        shot(&mut sim, name);
    }
    sim.tap(Key::Exit); // home, the scan running on
    sim.run(700);
    shot(&mut sim, "14-scan-home");
    // v0.60: Watch on Zones
    sim.tap(Key::Side2);
    sim.hold(Key::Exit);
    while sim.app.screen() != rt880_app::Screen::Home {
        sim.hold(Key::Exit);
    }
    sim.tap(Key::Menu);
    sim.digits("011");
    sim.tap(Key::Up);
    shot(&mut sim, "15-watch-zones");
    sim.tap(Key::Menu);
    while sim.app.screen() != rt880_app::Screen::Home {
        sim.hold(Key::Exit);
    }
    sim.run(3000);
    shot(&mut sim, "16-zones-home");
}

/// MENU 0 4: the event log, empty, with DTMF heard, one event, and the question before it is cleared; in Dark and
/// Daylight.
fn log_shots(dir: PathBuf) {
    use ferrite_ui::text::Buf;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("log-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        sim.run(1500);
        sim.tap(Key::Menu);
        sim.digits("04");
        shot(&mut sim, "1-group");
        sim.digits("1");
        shot(&mut sim, "2-empty");
        for k in 0..21u32 {
            let text: &[u8] = [&b"*79#A"[..], b"101", b"0123456789ABCD*#0123456789ABCD*#", b"5"][k as usize % 4];
            let freq = [14_550_000, 44_600_625, 43_350_000][k as usize % 3];
            sim.app.log_event(rt880_app::events::Event { seq: 0, src: 5, slot: (k % 3) as u8, freq, utc: 0, at: sim.ms, text: Buf::from(text) });
            sim.run(if k % 5 == 0 { 400_000 } else { 9_000 });
        }
        shot(&mut sim, "3-list");
        (0..9).for_each(|_| sim.tap(Key::Down));
        shot(&mut sim, "4-list-down");
        sim.tap(Key::Menu);
        shot(&mut sim, "5-event");
        sim.tap(Key::Down);
        shot(&mut sim, "6-event-older");
        sim.tap(Key::Exit);
        sim.tap(Key::Star);
        shot(&mut sim, "7-clear");
        sim.tap(Key::Menu);
        shot(&mut sim, "8-cleared");
    }
}

/// The decoders (docs/DECODERS.md): Pager mode, CW decode, ACARS with Ferrite's sample traffic. Everything heard is made up.
fn decoder_shots(dir: PathBuf) {
    use ferrite_app::acars::sample::FRAMES;
    use rt880_app::decoders::Kind;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("dec-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let menu = |sim: &mut Sim, path: &str| {
            sim.hold(Key::Exit);
            while sim.app.screen() != rt880_app::Screen::Home {
                sim.tap(Key::Exit);
            }
            sim.run(1500);
            sim.tap(Key::Menu);
            sim.digits(path);
        };
        fn quiet(_: u32, l: &mut Live) {
            l.rx = [false; 3];
        }
        sim.script = Some(quiet);
        menu(&mut sim, "04");
        shot(&mut sim, "01-group");
        sim.digits("2");
        shot(&mut sim, "02-pager");
        sim.app.set_value(rt880_app::Item::Pocsag, 1);
        sim.run(500);
        shot(&mut sim, "03-pager-on");
        sim.digits("4");
        sim.digits("1234");
        shot(&mut sim, "04-capcode");
        menu(&mut sim, "042");
        let page = |sim: &mut Sim, cap: u32, f: u8, baud: u8, text: &str| {
            let mut b = cap.to_le_bytes().to_vec();
            b.extend([f, baud]);
            b.extend(text.as_bytes());
            sim.app.decoded(Kind::Pages, &b);
            sim.run(20);
        };
        sim.tap(Key::Exit);
        menu(&mut sim, "");
        sim.tap(Key::Exit);
        sim.run(3000);
        shot(&mut sim, "05-home-none");
        page(&mut sim, 1_234_567, 3, 1, "Test page for the bench: call Q0ABC when you read this");
        shot(&mut sim, "06-home-page");
        sim.run(130_000);
        page(&mut sim, 460_292, 0, 0, "0123456789 24 U");
        sim.run(65_000);
        let long = "This one is long: 240 characters is as many as are kept of a page. It goes on over several lines, each as wide as the screen, until there is no more room for it and it ends with three dots, as Ferrite's own does, whatever else was in it...";
        page(&mut sim, 2_000_001, 1, 2, long);
        sim.run(4000);
        shot(&mut sim, "07-home-pages");
        menu(&mut sim, "0421");
        shot(&mut sim, "08-pages");
        sim.tap(Key::Menu);
        shot(&mut sim, "09-page-long");
        sim.tap(Key::Down);
        sim.tap(Key::Down);
        shot(&mut sim, "10-page");
        // the same with a name, and Named only
        sim.app.store_mut().put_pager_name(0, ferrite_app::pager::PagerName::check(1_234_567, b"Fire hall 3").ok()).unwrap();
        menu(&mut sim, "0421");
        shot(&mut sim, "10b-pages-named");
        (0..2).for_each(|_| sim.tap(Key::Down));
        sim.tap(Key::Menu);
        shot(&mut sim, "10c-page-named");
        menu(&mut sim, "0426");
        shot(&mut sim, "10d-named-only");
        menu(&mut sim, "");
        sim.tap(Key::Exit);
        page(&mut sim, 1_234_567, 3, 1, "Gate open");
        sim.run(4000);
        shot(&mut sim, "10e-home-named");
        // CW decode
        sim.app.set_value(rt880_app::Item::Pocsag, 0);
        sim.app.set_value(rt880_app::Item::CwRx, 1);
        menu(&mut sim, "");
        sim.tap(Key::Exit);
        fn open(_: u32, l: &mut Live) {
            (l.rx, l.rssi[0]) = ([true, false, false], -86);
        }
        sim.script = Some(open);
        for c in "DE Q0ABC".bytes() {
            sim.app.decoded(Kind::Cw, &[c]);
            sim.run(400);
        }
        shot(&mut sim, "11-cw");
        sim.script = Some(quiet);
        sim.run(12_000);
        menu(&mut sim, "041");
        shot(&mut sim, "12-log");
        sim.tap(Key::Menu);
        shot(&mut sim, "13-log-cw");
        sim.tap(Key::Exit);
        sim.tap(Key::Side2);
        shot(&mut sim, "14-log-pager");
        // ACARS
        menu(&mut sim, "03");
        shot(&mut sim, "20-tools");
        sim.digits("8");
        shot(&mut sim, "21-acars-none");
        let mut order: Vec<_> = FRAMES.iter().collect();
        order.sort_by_key(|f| std::cmp::Reverse(f.0));
        let t0 = sim.ms;
        for (ago, f, bad) in order {
            let at = t0 + (600 - *ago as u32) * 1000;
            sim.run(at - sim.ms);
            let mut b = [0u8; 256];
            let n = ferrite_core::acars::encode(f, &mut b);
            b[n - 3] ^= if *bad { 0x5A } else { 0 };
            sim.app.decoded(Kind::Acars, &b[..n - 1]);
        }
        sim.run(10_000);
        shot(&mut sim, "22-acars");
        sim.tap(Key::Down); // (only wakes the light)
        sim.tap(Key::Side2);
        shot(&mut sim, "23-acars-scan");
        fn signal(_: u32, l: &mut Live) {
            l.scope.open = true;
        }
        sim.script = Some(signal);
        (0..9).for_each(|_| sim.tap(Key::Down));
        shot(&mut sim, "23-acars-signal");
        sim.tap(Key::Menu);
        shot(&mut sim, "24-acars-message");
        sim.tap(Key::Down);
        shot(&mut sim, "25-acars-squitter");
        (0..3).for_each(|_| sim.tap(Key::Up));
        shot(&mut sim, "26-acars-blocks");
        (0..5).for_each(|_| sim.tap(Key::Up));
        shot(&mut sim, "27-acars-bad");
        sim.tap(Key::Exit);
        sim.tap(Key::Star);
        sim.script = Some(quiet);
        shot(&mut sim, "28-acars-text");
    }
}

/// APRS (MENU 0 5): the messages, one coming in, one written and sent, in Dark and Daylight.
fn aprs_shots(dir: PathBuf) {
    use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame};
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        let mut set = ferrite_app::settings::Settings::DEFAULT;
        set.theme = t as u8;
        set.region = 3;
        set.set_callsign(b"Q0TEST");
        sim.app.set_all(&set);
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("aprs-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let hear = |sim: &mut Sim, from: &str, info: &str| {
            let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
            let mut o = [0u8; rt880_app::packet::FRAME_MAX];
            let n = Frame::new(a(from), a("APRS"), &[], info.as_bytes()).unwrap().write(&mut o).unwrap();
            sim.app.packet(&o[..n]);
        };
        sim.run(1500);
        sim.tap(Key::Menu);
        sim.digits("05");
        shot(&mut sim, "01-group");
        sim.digits("2");
        shot(&mut sim, "02-off");
        sim.tap(Key::Exit);
        sim.digits("3");
        shot(&mut sim, "03-mode");
        sim.tap(Key::Up);
        sim.tap(Key::Menu);
        shot(&mut sim, "04-mode-on");
        sim.digits("5");
        shot(&mut sim, "05-station");
        for _ in 0..5 {
            sim.tap(Key::Exit);
        }
        sim.run(3000);
        shot(&mut sim, "06-home");
        // home's APRS card: small and large, nothing heard yet, stations heard, a message; slots that receive
        fn quiet(_: u32, l: &mut Live) {
            (l.rx, l.rssi) = ([false; 3], [-122, -119, -124]);
        }
        sim.script = Some(quiet);
        let to_c = |sim: &mut Sim| while sim.app.active() != 2 { sim.tap(Key::Exit) };
        to_c(&mut sim);
        shot(&mut sim, "20-home-none");
        for (from, ms) in [("Q0GATE-1", 1_500_000), ("Q0VAN-9", 400_000), ("Q0HILL", 90_000), ("Q0ABC-9", 20_000)] {
            hear(&mut sim, from, "!5046.12N/00118.40W>On the road");
            sim.run(ms);
        }
        shot(&mut sim, "21-home-heard");
        sim.script = Some(|_, l| (l.rx, l.rssi) = ([true, false, false], [-84, -119, -124]));
        shot(&mut sim, "22-home-a-receives");
        while sim.app.active() != 0 {
            sim.tap(Key::Exit);
        }
        sim.script = Some(|_, l| (l.rx, l.rssi) = ([false, true, true], [-122, -71, -80]));
        shot(&mut sim, "23-home-b-c-receive");
        sim.script = Some(quiet);
        shot(&mut sim, "24-home-quiet");
        hear(&mut sim, "Q0ABC-9", ":Q0TEST-7 :Hello there! We are parked by the lake, kettle is on. See you at 6?{12");
        shot(&mut sim, "07-comes-in");
        sim.tap(Key::Menu);
        shot(&mut sim, "08-reply");
        for d in ["66", "33", "0", "9999", "33", "0", "2", "777", "33"] {
            sim.digits(d);
            sim.run(1100);
        }
        shot(&mut sim, "09-reply-typed");
        sim.run(100);
        sim.tap(Key::Menu);
        shot(&mut sim, "10-queued");
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        while sim.app.packet_due(&mut f).is_some() {}
        hear(&mut sim, "Q0XYZ", ":QST      :Net tonight at eight on the usual frequency");
        hear(&mut sim, "Q0LONG-12", ":Q0TEST-7 :Second one{3");
        for k in 0..7 {
            hear(&mut sim, "Q0MORE-1", &format!(":Q0TEST-7 :Number {k}{{{k}"));
            sim.run(65_000);
        }
        for _ in 0..5 {
            sim.tap(Key::Exit);
        }
        to_c(&mut sim);
        shot(&mut sim, "25-home-new");
        sim.tap(Key::Menu);
        sim.digits("052");
        shot(&mut sim, "11-list");
        for _ in 0..9 {
            sim.tap(Key::Down);
        }
        shot(&mut sim, "12-list-down");
        sim.tap(Key::Menu);
        shot(&mut sim, "13-opened");
        sim.tap(Key::Exit);
        sim.tap(Key::Hash);
        shot(&mut sim, "14-to");
        heard_shots(&dir, &set, theme);
        chat_shots(&dir, &set, theme);
    }
}

/// The messages with several stations, a conversation and its options, the contacts, the settings' menus, a beacon sent and heard
/// back.
fn chat_shots(dir: &Path, set: &ferrite_app::settings::Settings, theme: &str) {
    let mut sim = Sim::new(spi_memory());
    sim.app.set_all(&ferrite_app::settings::Settings { fixed: ferrite_app::data::Pos { lat: 501_000_000, lon: -14_000_000 }, fixed_on: true, aprs_fixed: true, ..*set });
    sim.app.set_value(rt880_app::Item::AprsMode, 1);
    sim.app.set_value(rt880_app::Item::Theme, (theme == "daylight") as u8);
    sim.run(1500);
    let shot = |sim: &mut Sim, name: &str| {
        sim.run(200);
        let p = dir.join(format!("chat-{name}-{theme}.png"));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    let menu = |sim: &mut Sim, d: &str| {
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.tap(Key::Exit);
        }
        sim.tap(Key::Menu);
        sim.digits(d);
    };
    let typed = |sim: &mut Sim, l: &[&str]| {
        for d in l {
            sim.digits(d);
            sim.run(1100);
        }
        sim.tap(Key::Menu);
    };
    let out = |sim: &mut Sim| {
        let (mut f, mut last) = ([0u8; rt880_app::packet::FRAME_MAX], vec![]);
        for _ in 0..4 {
            if let Some(n) = sim.app.packet_due(&mut f) {
                last = f[..n].to_vec();
                sim.app.packet_sent(Ok(900));
            }
            sim.run(2500);
        }
        last
    };
    menu(&mut sim, "0528");
    menu(&mut sim, "052");
    sim.hold(Key::Menu);
    sim.digits("3");
    shot(&mut sim, "01-no-contacts");
    sim.tap(Key::Hash);
    typed(&mut sim, &["77", "*", "22", "222", "2222", "*"]);
    shot(&mut sim, "02-name");
    sim.tap(Key::Exit);
    menu(&mut sim, "052");
    hear(&mut sim, "Q2VAN-9", "APRS", &[], b"!5046.12N/00118.40W>088/036/A=000361On the road");
    for (from, text, wait) in [
        ("Q2VAN-9", "Hello, are you about today?{1", 3_600_000),
        ("Q2HOME", "Kettle is on{1", 1_200_000),
        ("Q2VAN-9", "We are parked by the lake, the one with the island. Bring the big flask if you have it{2", 300_000),
    ] {
        hear(&mut sim, from, "APRS", &[], format!(":Q0TEST-7 :{text}").as_bytes());
        sim.run(wait);
    }
    out(&mut sim);
    menu(&mut sim, "052");
    sim.tap(Key::Menu);
    sim.tap(Key::Menu);
    typed(&mut sim, &["9999", "33", "7777", "*", "666", "66", "*", "6", "999", "*", "9", "2", "999"]);
    out(&mut sim);
    hear(&mut sim, "Q2VAN-9", "APRS", &[], b":Q0TEST-7 :ack1");
    sim.run(120_000);
    hear(&mut sim, "Q2VAN-9", "APRS", &[], b":Q0TEST-7 :Good{3");
    sim.run(60_000);
    out(&mut sim);
    shot(&mut sim, "03-conversation");
    sim.tap(Key::Menu);
    typed(&mut sim, &["66", "666", "9"]);
    out(&mut sim);
    shot(&mut sim, "04-sending");
    sim.tap(Key::Up);
    sim.tap(Key::Up);
    shot(&mut sim, "05-older");
    sim.hold(Key::Menu);
    shot(&mut sim, "06-options");
    sim.tap(Key::Exit);
    // a contact from the station's page
    menu(&mut sim, "051");
    sim.tap(Key::Menu);
    sim.hold(Key::Menu);
    shot(&mut sim, "07-station-options");
    sim.digits("2");
    typed(&mut sim, &["7777", "2", "6"]);
    menu(&mut sim, "052");
    hear(&mut sim, "Q2NEW-5", "APRS", &[], b":Q0TEST-7 :Anyone on 145.500?{1");
    hear(&mut sim, "Q2NEW-5", "APRS", &[], b":Q0TEST-7 :Listening there now{2");
    sim.run(6000);
    shot(&mut sim, "08-list");
    sim.hold(Key::Menu);
    shot(&mut sim, "09-list-options");
    sim.digits("3");
    shot(&mut sim, "10-contacts");
    sim.hold(Key::Menu);
    shot(&mut sim, "11-contact-options");
    menu(&mut sim, "052");
    sim.tap(Key::Down);
    sim.tap(Key::Menu);
    shot(&mut sim, "12-by-name");
    // two beacons, the second repeated
    for k in 0..2 {
        menu(&mut sim, "051");
        sim.hold(Key::Menu);
        sim.digits("4");
        sim.run(3000);
        let f = out(&mut sim);
        if k == 1 {
            let i = f.iter().position(|&c| c == 0xF0).map_or(0, |i| i + 1);
            hear(&mut sim, "Q0TEST-7", "APZ880", &["Q2DIG*", "WIDE2-1"], &f[i..]);
        }
        sim.run(180_000);
    }
    menu(&mut sim, "051");
    sim.hold(Key::Menu);
    sim.digits("3");
    shot(&mut sim, "13-sent");
    for (d, name) in [("055", "14-my-station"), ("056", "15-beacon"), ("059", "16-advanced"), ("0599", "17-auto-reply"), ("053", "18-mode")] {
        menu(&mut sim, d);
        shot(&mut sim, name);
    }
    sim.tap(Key::Up);
    sim.tap(Key::Menu);
    menu(&mut sim, "");
    sim.tap(Key::Exit);
    while sim.app.active() != 2 {
        sim.tap(Key::Exit);
    }
    sim.run(5000);
    shot(&mut sim, "19-kiss");
}

/// The satellites (MENU 0 3 6) with Ferrite's four sample ones, from its sample's place, around a high pass: the same as its own
/// simulator's pictures of them (sim/src/shots_sat.rs there).
fn sat_shots(dir: PathBuf) {
    use ferrite_core::link::{build, msg, what, ADD, MAX_WIRE};
    use ferrite_core::sat::{look::Observer, pass::Plan, wire, List};
    std::fs::create_dir_all(&dir).expect("shots dir");
    struct Quiet;
    impl rt880_app::link::Port for Quiet {
        fn write(&mut self, _: &[u8]) {}
    }
    fn ask(sim: &mut Sim, ty: u8, p: &[u8]) {
        let mut w = [0u8; MAX_WIRE];
        let n = build(ty, 1, p, &mut w).unwrap();
        let mut l = rt880_app::link::Link::new();
        for &b in [0].iter().chain(&w[..n]) {
            l.feed(b);
        }
        (0..8).for_each(|_| l.poll(&mut sim.app, &mut Quiet));
    }
    let list = ferrite_app::sat::sample();
    let p = ferrite_app::sample::HERE;
    let here = (p.lat, p.lon, 70i16);
    let mut plan = Plan::new();
    plan.restart(ferrite_app::sat::SIM_T0, 1, Some(Observer::new(here.0, here.1, here.2 as i32)));
    while !plan.step(&List(&list), 1_000) {}
    let high = *plan.list().iter().find(|p| p.max_el > 40).expect("a high pass in 24 h");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        let mut set = ferrite_app::settings::Settings::DEFAULT;
        (set.theme, set.region, set.tz) = (t as u8, 1, 14);
        (set.fixed_on, set.fixed, set.fixed_alt) = (true, ferrite_app::data::Pos { lat: here.0, lon: here.1 }, here.2);
        sim.app.set_all(&set);
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        sim.script = Some(|_, l| (l.rx, l.rssi) = ([true, false, false], [-89, -119, -124]));
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("sat-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        sim.run(1500);
        let open = |sim: &mut Sim| {
            sim.tap(Key::Menu);
            sim.digits("036");
        };
        open(&mut sim);
        shot(&mut sim, "01-none");
        for (k, s) in list.iter().enumerate() {
            ask(&mut sim, msg::WRITE_MANY, &[&[what::SAT][..], &(k as u16).to_le_bytes(), &[wire::REC_LEN as u8], &wire::encode(s)].concat());
        }
        let info = wire::Info { decl: Some(-119), stamp: high.aos, written: high.aos }.encode();
        ask(&mut sim, msg::WRITE_MANY, &[&[what::SAT_INFO, 0, 0, 16][..], &info].concat());
        shot(&mut sim, "02-no-clock");
        let base = high.aos - 600;
        ask(&mut sim, msg::CLOCK, &base.to_le_bytes());
        sim.run(1100);
        shot(&mut sim, "03-passes");
        let rows = plan.list().iter().filter(|p| p.los() > base && p.aos < high.aos && p.max_el >= 10).count();
        (0..rows + 2).for_each(|_| sim.tap(Key::Down));
        shot(&mut sim, "04-passes-down");
        (0..2).for_each(|_| sim.tap(Key::Up));
        sim.tap(Key::Menu);
        sim.run(400);
        shot(&mut sim, "05-pass-before");
        sim.tap(Key::Hash);
        shot(&mut sim, "06-alarm");
        sim.tap(Key::Menu);
        ask(&mut sim, msg::CLOCK, &(high.aos - 300).to_le_bytes());
        sim.run(2200);
        shot(&mut sim, "07-toast");
        ask(&mut sim, msg::CLOCK, &(high.aos + high.tmax as u32 - 40).to_le_bytes());
        sim.run(9000);
        shot(&mut sim, "08-pass");
        sim.tap(Key::Digit(0));
        shot(&mut sim, "09-point");
        sim.app.key(rt880_app::Ev::Long(Key::Menu));
        shot(&mut sim, "10-options");
        (0..2).for_each(|_| sim.tap(Key::Down));
        sim.tap(Key::Menu);
        shot(&mut sim, "11-options-duplex");
        sim.tap(Key::Exit);
        sim.tap(Key::Digit(0));
        sim.tap(Key::Digit(2));
        sim.run(300);
        shot(&mut sim, "12-receive-only");
        sim.tap(Key::Digit(1));
        sim.run(300);
        sim.app.key(rt880_app::Ev::Down(Key::Ptt));
        shot(&mut sim, "13-ptt-off");
        sim.app.key(rt880_app::Ev::Up(Key::Ptt));
        sim.run(9000);
        sim.app.set_sat_tx(true);
        sim.app.key(rt880_app::Ev::Down(Key::Ptt));
        sim.run(1500);
        shot(&mut sim, "14-keyed");
        sim.app.key(rt880_app::Ev::Up(Key::Ptt));
        sim.run(1500);
        sim.tap(Key::Exit);
        sim.tap(Key::Star);
        shot(&mut sim, "15-one-satellite");
        sim.app.key(rt880_app::Ev::Long(Key::Exit));
        sim.run(500);
        shot(&mut sim, "16-home-with-alarm");
        ask(&mut sim, msg::WRITE_MANY, &[&[what::SAT][..], &ADD.to_le_bytes(), &[0]].concat());
        (set.fixed_on, set.sat_min_el) = (false, 2);
        sim.app.set_all(&set);
        for (k, s) in list.iter().enumerate() {
            ask(&mut sim, msg::WRITE_MANY, &[&[what::SAT][..], &(k as u16).to_le_bytes(), &[wire::REC_LEN as u8], &wire::encode(s)].concat());
        }
        sim.run(2500);
        open(&mut sim);
        sim.run(1100);
        shot(&mut sim, "17-no-position");
    }
}

/// Stations to hear (made up): from, to, the path, the packet, and how long after it the next one comes, in ms.
type Said = (&'static str, &'static str, &'static [&'static str], &'static [u8], u32);
const FAR: [Said; 12] = [
    ("Q3FAR", "APRS", &["Q2DIG*"], b">Testing a new antenna", 3_700_000),
    ("Q2WX", "APRS", &[], b"!4052.80N/03008.10W_220/004g005t052r000p000P000h81b10132", 1_500_000),
    ("Q2SEA-8", "APRS", &["Q2DIG*"], b"!4047.10N/03006.90Ws212/006/A=000003Heading home", 900_000),
    ("Q2VAN-9", "APRS", &[], b"!4046.12N/03018.40W>088/036/A=000361On the road", 400_000),
    ("Q2ABC-9", "APRS", &[], b"!4046.30N/03015.00W>274/031Monitoring 144.800", 300_000),
    ("Q2GATE-10", "APRS", &[], b"!4055.10NI03024.30W&RF to internet gateway", 240_000),
    ("Q2TRK-14", "APRS", &["Q2DIG*"], b"!4049.77N/03013.02Wk181/056Deliveries", 130_000),
    ("Q2DIG", "APRS", &[], b"!4051.33N/03019.85W#PHG5360/Digipeater on the hill", 95_000),
    ("Q2ABC-9", "APRS", &[], b"!4046.12N/03016.40W>281/029Monitoring 144.800", 61_000),
    ("Q2HOME", "APRS", &["Q2DIG*"], b"=/4Yb-O]4)-  !Bob, usually on after six", 45_000),
    ("Q2GATE-10", "APRS", &[], b"}Q7WEB-5>APRS,TCPIP,Q2GATE-10*:!4043.90N/03021.10W[By way of the internet", 21_000),
    ("Q2HT-7", "T0TV9P", &[], b"`:+0l?z[/`\"5/}Walking the dog_%", 12_000),
];

fn hear(sim: &mut Sim, from: &str, dest: &str, via: &[&str], info: &[u8]) {
    use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame};
    let a = |t: &str| Address::from_text(t.as_bytes()).unwrap();
    let (mut o, path): (_, Vec<Address>) = ([0u8; rt880_app::packet::FRAME_MAX], via.iter().map(|v| a(v)).collect());
    let n = Frame::new(a(from), a(dest), &path, info).unwrap().write(&mut o).unwrap();
    sim.app.packet(&o[..n]);
}

/// The stations heard and one of them, from packets of every kind, with callsigns that are nobody's.
fn heard_shots(dir: &Path, set: &ferrite_app::settings::Settings, theme: &str) {
    let mut sim = Sim::new(spi_memory());
    // (where the radio is: made up, at sea)
    sim.app.set_all(&ferrite_app::settings::Settings { fixed: ferrite_app::data::Pos { lat: 501_000_000, lon: -14_000_000 }, fixed_on: true, ..*set });
    sim.app.set_value(rt880_app::Item::AprsMode, 1);
    sim.app.set_value(rt880_app::Item::Theme, (theme == "daylight") as u8);
    sim.run(1500);
    let shot = |sim: &mut Sim, name: &str| {
        sim.run(200);
        let p = dir.join(format!("heard-{name}-{theme}.png"));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    sim.tap(Key::Menu);
    sim.digits("051");
    shot(&mut sim, "01-none");
    for (from, dest, via, info, ms) in FAR {
        hear(&mut sim, from, dest, via, info);
        sim.run(ms);
    }
    while sim.app.screen() != rt880_app::Screen::Home {
        sim.tap(Key::Exit);
    }
    sim.tap(Key::Menu);
    sim.digits("051");
    shot(&mut sim, "02-list");
    for _ in 0..8 {
        sim.tap(Key::Down);
    }
    shot(&mut sim, "03-list-down");
    let on = |sim: &Sim, call: &str| sim.app.heard_at().is_some_and(|c| c.as_bytes() == call.as_bytes());
    for (call, name) in [("Q2SEA-8", "04-boat"), ("Q2WX", "05-weather"), ("Q3FAR", "06-status"), ("Q2HT-7", "07-walker"), ("Q2VAN-9", "08-car")] {
        while !on(&sim, call) {
            sim.tap(Key::Down);
        }
        sim.tap(Key::Menu);
        shot(&mut sim, name);
        sim.tap(Key::Exit);
    }
    sim.tap(Key::Menu);
    sim.tap(Key::Menu);
    shot(&mut sim, "09-write");
    // the options, and every packet heard
    while sim.app.screen() != rt880_app::Screen::Home {
        sim.tap(Key::Exit);
    }
    sim.tap(Key::Menu);
    sim.digits("051");
    sim.hold(Key::Menu);
    shot(&mut sim, "10-options");
    sim.digits("8");
    sim.tap(Key::Down);
    shot(&mut sim, "11-traffic");
}

/// Add repeater, in Dark and Daylight.
fn repeater_shots(dir: PathBuf) {
    use rt880_app::Item;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(Item::Theme, t as u8);
        sim.app.set_value(Item::Region, 3);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("rep-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        sim.run(1500);
        sim.tap(Key::Menu);
        sim.digits("02");
        shot(&mut sim, "02");
        sim.digits("2");
        sim.tap(Key::Menu);
        sim.digits("430825");
        shot(&mut sim, "typed");
        sim.tap(Key::Menu);
        shot(&mut sim, "form");
        for k in 1..7 {
            sim.tap(Key::Down);
            if k == 2 {
                sim.ev(Ev::Down(Key::Side2));
                sim.tap(Key::Up);
                sim.ev(Ev::Up(Key::Side2));
            }
            if k == 3 {
                sim.tap(Key::Menu);
                sim.digits("4#22#3");
                shot(&mut sim, "name");
                sim.tap(Key::Menu);
            }
            shot(&mut sim, &format!("row{k}"));
        }
        sim.tap(Key::Menu);
        shot(&mut sim, "saved");
        // a split: on the channel in the editor, then on the VFO by MENU 5
        for _ in 0..6 {
            sim.tap(Key::Down);
        }
        sim.run(3000);
        shot(&mut sim, "ch-offset");
        sim.tap(Key::Menu);
        sim.digits("4334");
        shot(&mut sim, "ch-split");
        sim.tap(Key::Menu);
        shot(&mut sim, "ch-kept");
        sim.hold(Key::Exit);
        sim.tap(Key::Exit);
        sim.tap(Key::Menu);
        sim.digits("5");
        for _ in sim.app.value(Item::Offset)..11 {
            sim.tap(Key::Up);
        }
        shot(&mut sim, "5-split");
        sim.tap(Key::Menu);
        sim.digits("4335");
        shot(&mut sim, "5-typed");
        sim.tap(Key::Menu);
        sim.run(3000);
        shot(&mut sim, "5-quick");
        sim.digits("5");
        shot(&mut sim, "5-again");
        sim.hold(Key::Exit);
        shot(&mut sim, "home-split");
        sim.ev(Ev::Down(Key::Ptt));
        shot(&mut sim, "tx-split");
        sim.ev(Ev::Up(Key::Ptt));
    }
}

/// The startup screen and its settings, in Dark and Daylight.
fn hello_shots(dir: PathBuf, picture: Option<PathBuf>) {
    use rt880_app::Item;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("hello-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        for name in ["callsign", "none", "text", "card", "card-short", "cut"] {
            let mut sim = Sim::new(spi_memory());
            let mut set = ferrite_app::settings::Settings::DEFAULT;
            set.theme = t as u8;
            set.set_callsign(if name == "none" { b"N0CALL" } else { b"Q0TEST" });
            set.pon_text.set(b"Shed radio, no. 2");
            set.pon = 1 + (name == "text") as u8;
            set.boot_card = name.starts_with("card") as _;
            if name == "card" {
                set.set_owner_line(0, b"A. Person");
                set.set_owner_line(2, b"a.person.with.a.long@name.example.org");
            }
            set.set_owner_line(1, b"01632 960000");
            sim.app.set_all(&set);
            sim.app.set_value(Item::Theme, t as u8);
            sim.app.cut = name == "cut";
            sim.app.hello(sim.ms);
            // (nothing heard: the sim's calls would end it)
            sim.app.tick(sim.ms + 100, &rt880_app::model::Live::new());
            sim.app.render(&mut sim.fb);
            let p = dir.join(format!("hello-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
            sim.run(9_000);
            if name == "card" {
                shot(&mut sim, "after");
                sim.tap(Key::Menu);
                sim.digits("073");
                shot(&mut sim, "073");
                sim.digits("2");
                sim.tap(Key::Up);
                shot(&mut sim, "0732");
                sim.tap(Key::Menu);
                shot(&mut sim, "0732-text");
                sim.tap(Key::Menu);
                sim.digits("3");
                shot(&mut sim, "0733");
            }
        }
        // the owner's picture (tools/rt880_picture.py --save): half drawn, whole, home after it, and its two rows
        if let Some(v) = picture.as_ref().map(|p| std::fs::read(p).expect("the picture")) {
            let mut sim = Sim::new(spi_memory());
            chip().as_mut().expect("a chip").program(rt880_app::bootpic::AT, &v);
            let mut set = ferrite_app::settings::Settings::DEFAULT;
            (set.theme, set.boot_card) = (t as u8, ferrite_app::settings::BOOT_PICTURE);
            sim.app.set_all(&set);
            sim.app.set_value(Item::Theme, t as u8);
            sim.app.hello(sim.ms);
            for n in 1..=45 {
                sim.app.tick(sim.ms + 10 * n, &rt880_app::model::Live::new());
                sim.app.render(&mut sim.fb);
                if n == 16 || n == 45 {
                    let p = dir.join(format!("hello-picture{}-{theme}.png", if n == 16 { "-half" } else { "" }));
                    save_png(&sim.fb, &p);
                    println!("{}", p.display());
                }
            }
            sim.run(9_000);
            shot(&mut sim, "picture-after");
            sim.tap(Key::Menu);
            sim.digits("0733");
            shot(&mut sim, "picture-0733");
            sim.tap(Key::Menu);
            sim.digits("4");
            shot(&mut sim, "picture-0734");
            sim.tap(Key::Menu);
            shot(&mut sim, "picture-073");
        }
    }
}

/// Ferrite's everyday settings: their rows and editors, in Dark and Daylight.
fn everyday_shots(dir: PathBuf) {
    use rt880_app::Item;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(Item::Theme, t as u8);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("day-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let menu = |sim: &mut Sim, path: &str| {
            sim.run(3000);
            while sim.app.screen() != rt880_app::Screen::Home {
                // (text entry isn't left by a hold)
                if sim.app.screen() == rt880_app::Screen::Text { sim.tap(Key::Exit) } else { sim.hold(Key::Exit) }
            }
            sim.tap(Key::Menu);
            sim.digits(path);
        };
        sim.run(1500);
        for path in ["0", "01", "024", "026", "0262", "0263", "03", "06", "066", "07", "071", "0712", "073", "0731", "0734", "074", "0743", "0747", "075", "077", "08", "083", "085", "086", "088", "09", "0913", "091", "096"] {
            menu(&mut sim, path);
            shot(&mut sim, path);
        }
        menu(&mut sim, "0861");
        sim.digits("7772#7");
        shot(&mut sim, "0861");
        // the key lock, and its popup's * and 0
        sim.tap(Key::Exit);
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.tap(Key::Exit);
        }
        for (name, k) in [("lock", Key::Exit), ("lock-0", Key::Digit(0)), ("lock-all", Key::Star)] {
            sim.hold(Key::Hash);
            if k != Key::Exit {
                sim.tap(k);
            }
            shot(&mut sim, name);
            sim.run(3000);
            sim.ev(Ev::Down(Key::Ptt));
            shot(&mut sim, &format!("{name}-ptt"));
            sim.ev(Ev::Up(Key::Ptt));
            sim.hold(Key::Hash);
            sim.run(3000);
        }
        // a channel by its number and by its frequency; large, and small
        for (v, what) in [(1, "number"), (2, "freq")] {
            sim.app.set_value(Item::ChShows, v);
            for s in [1, 0] {
                while sim.app.active() != s {
                    sim.tap(Key::Slot);
                }
                for l in 0..3 {
                    sim.app.set_value(Item::Layout, l);
                    sim.app.set_value(Item::Theme, t as u8);
                    shot(&mut sim, &format!("chan-{what}-{s}-{l}"));
                }
            }
        }
        sim.app.set_value(Item::ChShows, 0);
        sim.app.set_value(Item::Layout, 0);
        // the airband on the 8.33 kHz step: channel names, then frequencies; A large, B small
        for (s, f) in [(1, 11_801_667), (0, 11_800_833)] {
            while sim.app.active() != s {
                sim.tap(Key::Slot);
            }
            sim.app.set_mode(s, 2);
            sim.app.set_freq(s, f);
            sim.app.set_value(Item::Step, 3);
        }
        for (v, what) in ["names", "freqs"].into_iter().enumerate() {
            sim.app.set_value(Item::AirFreq, v as u8);
            for l in 0..3 {
                sim.app.set_value(Item::Layout, l);
                sim.app.set_value(Item::Theme, t as u8);
                shot(&mut sim, &format!("air-{what}-{l}"));
            }
        }
        sim.app.set_value(Item::MeterDbm, 1);
        for l in 0..3 {
            sim.app.set_value(Item::Layout, l);
            sim.app.set_value(Item::Theme, t as u8);
            shot(&mut sim, &format!("dbm-{l}"));
        }
        sim.app.set_value(Item::MeterDbm, 0);
        sim.app.set_value(Item::Layout, 0);
        if t == 0 {
            sim.app.set_value(Item::Theme, 4);
            for c in [1, 5, 9] {
                sim.app.set_value(Item::Color, c);
                menu(&mut sim, "0712");
                shot(&mut sim, &format!("0712-{c}"));
            }
        }
    }
}

/// MENU 0 8 6: the CW ID, without and with a callsign; the callsign going out, and an over too long
/// for it; the heat limit.
fn tx_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        sim.run(1500);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("tx-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let home = |sim: &mut Sim| {
            while sim.app.screen() != rt880_app::Screen::Home {
                sim.hold(Key::Exit);
            }
            sim.run(3000);
        };
        let menu = |sim: &mut Sim, keys: &str| {
            home(sim);
            sim.tap(Key::Menu);
            sim.digits(keys);
        };
        menu(&mut sim, "08");
        (0..8).for_each(|_| sim.tap(Key::Down));
        shot(&mut sim, "1-transmit");
        menu(&mut sim, "0862");
        shot(&mut sim, "2-no-callsign");
        sim.run(3000);
        shot(&mut sim, "3-no-callsign");
        let mut set = ferrite_app::settings::Settings::DEFAULT;
        set.set_callsign(b"Q0TEST");
        (set.cw_id, set.region, set.theme) = (2, 3, t as u8);
        sim.app.set_all(&set);
        sim.app.set_value(rt880_app::Item::Tot, 0);
        menu(&mut sim, "086");
        shot(&mut sim, "4-callsign-and-id");
        sim.digits("2");
        shot(&mut sim, "5-cw-id");
        home(&mut sim);
        let over = |sim: &mut Sim, ms: u32| {
            sim.ev(Ev::Down(Key::Ptt));
            sim.run(ms);
            sim.ev(Ev::Up(Key::Ptt));
        };
        sim.app.set_freq(0, 14_550_000);
        over(&mut sim, 2_000);
        shot(&mut sim, "6-sending-cw-id");
        sim.run(6_000);
        over(&mut sim, 27_000);
        shot(&mut sim, "7-too-near");
        // TX-38: overs of 3 minutes at High until it is hot
        sim.app.set_value(rt880_app::Item::Tot, 5);
        sim.app.set_value(rt880_app::Item::Power, 2);
        sim.script = Some(|_, l| l.tx_state = 1);
        over(&mut sim, 170_000);
        sim.ev(Ev::Down(Key::Ptt));
        sim.run(100_500);
        shot(&mut sim, "8-hot-soon");
        sim.run(30_000);
        sim.script = None;
        shot(&mut sim, "9-hot");
        sim.ev(Ev::Up(Key::Ptt));
        sim.run(3_000);
        sim.ev(Ev::Down(Key::Ptt));
        sim.ev(Ev::Up(Key::Ptt));
        shot(&mut sim, "10-cooling");
        // SND-15: the audio filters
        for (d, name) in ["11-tx-high-pass", "12-pre-emphasis", "13-rx-high-pass", "14-de-emphasis"].into_iter().enumerate() {
            menu(&mut sim, "088");
            sim.digits(["6", "7", "8", "9"][d]);
            shot(&mut sim, name);
        }
        sim.run(3_000);
        for (d, name) in ["15-gate", "16-dry", "17-filters"].into_iter().enumerate() {
            menu(&mut sim, ["075", "088", "088"][d]);
            (0..[8, 4, 7][d]).for_each(|_| sim.tap(Key::Down));
            shot(&mut sim, name);
        }
    }
}

/// What does nothing on the slot, greyed with its reason: Quick, More's groups, a held digit and the channel editor.
fn grey_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            let p = dir.join(format!("grey-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        sim.run(1500);
        sim.app.set_freq(0, 710_000);
        sim.app.set_mode(0, 2);
        sim.tap(Key::Menu);
        shot(&mut sim, "1-quick-hf");
        sim.digits("4");
        shot(&mut sim, "2-quick-hf-tones");
        sim.digits("3");
        shot(&mut sim, "3-mode-hf");
        sim.tap(Key::Exit);
        sim.digits("0882");
        sim.tap(Key::Exit);
        shot(&mut sim, "4-group-hf");
        sim.app.key(Ev::Long(Key::Exit));
        sim.run(3000);
        sim.app.key(Ev::Long(Key::Digit(5)));
        shot(&mut sim, "5-held-hf");
        sim.run(3000);
        sim.tap(Key::Exit); // B, on a channel
        let b = sim.app.active() as usize;
        let mut c = sim.app.slot(b).chan.and_then(|n| sim.app.store().get(n)).expect("on a channel");
        (c.rx, c.cfg.mode) = (710_000, 2);
        let n = c.num;
        sim.app.store_mut().put(c).expect("stored");
        sim.tap(Key::Down);
        sim.tap(Key::Up);
        assert_eq!(sim.app.slot(b).chan, Some(n));
        sim.tap(Key::Menu);
        sim.digits("8");
        (0..8).for_each(|_| sim.tap(Key::Down));
        shot(&mut sim, "6-channel-hf");
        sim.tap(Key::Menu);
        shot(&mut sim, "7-channel-hf-menu");
        sim.app.key(Ev::Long(Key::Exit));
        sim.run(3000);
        sim.tap(Key::Exit); // C, a broadcast
        sim.tap(Key::Menu);
        sim.tap(Key::Down);
        shot(&mut sim, "8-quick-fm");
    }
}

/// The scan's settings and the screens that show them.
fn scan_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        sim.run(200);
        let p = dir.join(format!("scan-{}.png", name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    let home = |sim: &mut Sim| {
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.hold(Key::Exit);
        }
    };
    sim.run(1500);
    sim.tap(Key::Exit); // B, on a channel
    sim.tap(Key::Menu);
    sim.digits("01");
    shot(&mut sim, "1-group");
    sim.digits("3");
    shot(&mut sim, "2-priority");
    sim.tap(Key::Exit);
    sim.digits("2");
    shot(&mut sim, "4-resume");
    for _ in 0..6 {
        sim.ev(Ev::Down(Key::Up));
    }
    shot(&mut sim, "5-resume-carrier");
    sim.tap(Key::Menu);
    home(&mut sim);
    sim.tap(Key::Side2);
    sim.run(1500);
    shot(&mut sim, "6-scan");
    sim.tap(Key::Side2);
    home(&mut sim);
    sim.tap(Key::Menu);
    sim.digits("8");
    for _ in 0..10 {
        sim.ev(Ev::Down(Key::Down));
    }
    sim.tap(Key::Menu);
    sim.tap(Key::Menu);
    shot(&mut sim, "3-channel");
    for _ in 0..6 {
        sim.ev(Ev::Down(Key::Down));
    }
    sim.tap(Key::Menu);
    shot(&mut sim, "7-home-cell");
    home(&mut sim);
    // the digits held on home
    for (d, name) in [(0, "8-hold-0"), (2, "9-hold-2"), (3, "10-hold-3"), (4, "11-hold-4"), (6, "12-hold-6"), (7, "13-hold-7"), (8, "14-hold-8")] {
        sim.hold(Key::Digit(d));
        shot(&mut sim, name);
        if d == 8 {
            sim.digits("7");
            sim.tap(Key::Star);
            sim.digits("6");
            shot(&mut sim, "15-offset-typed");
        }
        home(&mut sim);
        sim.run(3000);
    }
    sim.tap(Key::Hash);
    shot(&mut sim, "16-keys");
    for _ in 0..32 {
        sim.ev(Ev::Down(Key::Down));
    }
    shot(&mut sim, "17-keys-end");
    home(&mut sim);
}

/// v0.90, receiving: a card that receives, the scan's ranges, skip list, options and hits, Local and the browser's views,
/// the saved stations, fox hunt and HF mode, in Dark and Daylight. The place and the channels' positions are made up.
fn radio_shots(dir: PathBuf) {
    use ferrite_app::data::{Pos, RangePreset};
    use rt880_app::Screen;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        let (lat, lon) = (471_000_000, 82_000_000);
        let mut set = ferrite_app::settings::Settings::DEFAULT;
        (set.fixed, set.fixed_on) = (Pos { lat, lon }, true);
        sim.app.set_all(&set);
        sim.app.set_value(rt880_app::Item::Theme, t as u8);
        sim.app.set_value(rt880_app::Item::Light, 0);
        for (i, (name, start, end, step, skips)) in [("2 m", 14_400_000, 14_600_000, 10, 2), ("PMR446", 44_600_000, 44_620_000, 7, 0), ("70 cm", 43_000_000, 44_000_000, 10, 0), ("Airband", 11_800_000, 13_700_000, 8, 0)].into_iter().enumerate() {
            let p = RangePreset { name: ferrite_ui::text::Buf::from(name.as_bytes()), start, end, step, mode: if i == 3 { 2 } else { 1 }, narrow: i != 3, skips, resume: 0 };
            let _ = sim.app.store_mut().put_preset(i as u8, &p);
        }
        for f in [14_480_000, 14_562_500] {
            let _ = sim.app.store_mut().add_preset_skip(0, f);
        }
        let nums: Vec<u16> = sim.app.store().nums().collect();
        for (k, &n) in nums.iter().enumerate().take(9) {
            let k = k as i32;
            let p = Pos { lat: lat + (k * 7 % 5 - 2) * 400_000 + 70_000, lon: lon + (k * 3 % 7 - 3) * 500_000 };
            let _ = sim.app.store_mut().put_position(n, Some(p));
        }
        for (k, (f, name)) in [(8_910_000u32, "Local FM"), (9_350_000, "News"), (9_850_000, "Talk FM"), (607_500, "49 m"), (90_900, "Medium wave"), (710_000, "40 m")].into_iter().enumerate() {
            let mut c = sim.app.store().get(nums[0]).expect("a channel");
            (c.num, c.rx, c.flags) = (900 + k as u16, f, 0);
            (c.cfg.mode, c.cfg.offset, c.cfg.tx_tone, c.cfg.rx_tone) = ([6, 6, 6, 2, 2, 4][k], 0, 0, 0);
            c.set_name(name.as_bytes());
            let _ = sim.app.store_mut().put(c);
        }
        sim.app.store_mut().more_find();
        let shot = |sim: &mut Sim, name: &str| {
            sim.run(300);
            let p = dir.join(format!("radio-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let home = |sim: &mut Sim| {
            for _ in 0..8 {
                if sim.app.screen() != Screen::Home {
                    sim.hold(Key::Exit);
                }
            }
        };
        let menu = |sim: &mut Sim, keys: &str| {
            home(sim);
            sim.tap(Key::Menu);
            sim.digits(keys);
        };
        sim.run(1500);
        shot(&mut sim, "01-receiving");
        menu(&mut sim, "014");
        shot(&mut sim, "02-presets");
        sim.tap(Key::Menu);
        shot(&mut sim, "03-preset");
        menu(&mut sim, "014");
        sim.tap(Key::Side2);
        sim.run(1500);
        shot(&mut sim, "04-range-scan");
        sim.tap(Key::Menu);
        shot(&mut sim, "05-hits");
        sim.tap(Key::Exit);
        sim.tap(Key::Star);
        sim.run(1000);
        menu(&mut sim, "015");
        shot(&mut sim, "06-skips");
        menu(&mut sim, "016");
        shot(&mut sim, "07-advanced");
        menu(&mut sim, "025");
        shot(&mut sim, "08-local-setting");
        home(&mut sim);
        sim.run(3000);
        menu(&mut sim, "021");
        shot(&mut sim, "09-zones");
        // Local's preview, and the zone's page (CHAN-34, A12)
        for _ in 0..sim.app.store().zones() {
            sim.tap(Key::Down);
        }
        shot(&mut sim, "09b-zones-local");
        for _ in 0..sim.app.store().zones() {
            sim.tap(Key::Up);
        }
        sim.hold(Key::Menu);
        shot(&mut sim, "09c-zone");
        sim.tap(Key::Exit);
        for _ in 0..7 {
            sim.tap(Key::Up);
        }
        shot(&mut sim, "10-views");
        sim.tap(Key::Up);
        sim.tap(Key::Menu);
        shot(&mut sim, "11-local");
        sim.tap(Key::Menu);
        home(&mut sim);
        shot(&mut sim, "12-home-on-local");
        while sim.app.active() != 2 {
            sim.run(3000);
            sim.tap(Key::Exit); // to C, on a broadcast
        }
        sim.run(500);
        sim.tap(Key::Menu);
        shot(&mut sim, "13-quick-broadcast");
        sim.digits("5");
        shot(&mut sim, "14-stations");
        home(&mut sim);
        sim.tap(Key::Exit); // A
        sim.digits("433*5");
        sim.tap(Key::Menu);
        sim.run(500);
        sim.script = Some(|ms, l| {
            l.rssi = [-124 + (ms / 60 % 1600 / 25) as i16; 3];
            l.rx = [true; 3];
        });
        menu(&mut sim, "047");
        sim.run(4000);
        shot(&mut sim, "15-fox");
        sim.script = None;
        sim.app.set_ssb_known(made_up_patch());
        menu(&mut sim, "033");
        sim.run(1000);
        shot(&mut sim, "16-hf");
        sim.digits("6*075");
        sim.tap(Key::Menu);
        sim.run(11_000);
        sim.digits("7*1");
        sim.tap(Key::Menu);
        sim.run(11_000);
        shot(&mut sim, "17-hf-40m");
        sim.hold(Key::Digit(7));
        shot(&mut sim, "18-hf-recent");
        sim.tap(Key::Exit);
        sim.tap(Key::Menu);
        shot(&mut sim, "19-hf-memories");
        home(&mut sim);
    }
}

/// FM broadcast: the card by what RDS sends, on a VFO and on channels.
fn fm_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        let p = dir.join(format!("fm-{}.png", name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    let entry = |sim: &mut Sim, digits: &str| {
        for c in digits.bytes() {
            sim.tap(if c == b'*' { Key::Star } else { Key::Digit(c - b'0') });
        }
        sim.tap(Key::Menu);
        sim.run(300);
    };
    sim.run(1500);
    sim.tap(Key::Exit);
    sim.run(1200);
    sim.tap(Key::Exit); // C, the broadcast slot
    sim.run(300);
    shot(&mut sim, "1-short-text");
    for (name, f) in [("2-long-text", "89*1"), ("3-name-only", "93*5"), ("4-no-rds", "100*9")] {
        entry(&mut sim, f);
        shot(&mut sim, name);
    }
    // the seek: running, landed, down from there round the band's end, stopped
    sim.tap(Key::Side2);
    sim.run(300);
    shot(&mut sim, "9-seeking");
    sim.run(2_000);
    shot(&mut sim, "10-sought");
    sim.tap(Key::Down);
    sim.run(2_000);
    shot(&mut sim, "11-sought-down");
    sim.run(5_000);
    shot(&mut sim, "12-tunes-again");
    for (name, keys) in [("13-menu-channels", "02"), ("14-menu-fm", "6"), ("15-step", "1")] {
        if name == "13-menu-channels" {
            sim.tap(Key::Menu);
        }
        sim.digits(keys);
        sim.run(200);
        shot(&mut sim, name);
    }
    sim.tap(Key::Exit);
    sim.digits("4");
    sim.tap(Key::Up);
    sim.run(200);
    shot(&mut sim, "17-sleep-timer");
    sim.tap(Key::Menu);
    sim.run(200);
    shot(&mut sim, "18-menu-fm-set");
    sim.hold(Key::Exit);
    // the sleep timer's last minute, and its end
    sim.run(14 * 60_000 + 500);
    shot(&mut sim, "19-sleep-warning");
    sim.run(60_000);
    sim.tap(Key::Star); // the screen went dark with it: this only lights it
    shot(&mut sim, "20-sleep-muted");
    sim.tap(Key::Star);
    sim.run(3_000);
    sim.tap(Key::Menu);
    sim.run(200);
    shot(&mut sim, "16-quick");
    sim.hold(Key::Exit);
    // saved stations: the channel's name in the place of the station's, a long one with two lines for the text
    sim.hold(Key::Star);
    let mut c = sim.app.store().get(22).expect("the demo's Local FM");
    c.name = *b"My local station";
    sim.app.store_mut().put(c).expect("stored");
    for (name, n) in [("5-channel-long-name", "23"), ("6-channel-name-only", "24"), ("7-channel-text", "26"), ("8-channel-no-rds", "25")] {
        entry(&mut sim, n);
        shot(&mut sim, name);
    }
}

/// An SSB patch made up for the simulator, in the framing Ferrite checks, on its chip. Its hash.
fn made_up_patch() -> &'static [u8; 32] {
    use rt880_app::ssb::{AT, LEN};
    let patch: Vec<u8> = (0..LEN).map(|k| if k % 512 == 0 { 0x15 } else if k % 8 == 0 { 0x16 } else { k as u8 }).collect();
    chip().as_mut().expect("a chip").mem[AT as usize..][..LEN].copy_from_slice(&patch);
    let mut h = ferrite_core::ssb::hasher();
    h.update(&patch);
    Box::leak(Box::new(h.finish()))
}

/// Below 30 MHz: AM and its lists without the SSB patch, then USB, LSB and CW with one.
fn hf_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        let p = dir.join(format!("hf-{}.png", name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    let home = |sim: &mut Sim| {
        while sim.app.screen() != rt880_app::Screen::Home {
            sim.hold(Key::Exit);
        }
        sim.run(200);
    };
    sim.run(1500);
    sim.digits("0*909");
    sim.tap(Key::Menu);
    sim.run(200);
    shot(&mut sim, "1-am");
    sim.tap(Key::Menu);
    sim.digits("6");
    sim.run(200);
    shot(&mut sim, "2-am-step");
    home(&mut sim);
    sim.tap(Key::Menu);
    sim.digits("3");
    sim.run(200);
    shot(&mut sim, "3-am-mode");
    home(&mut sim);
    sim.tap(Key::Menu);
    sim.digits("00");
    sim.run(500);
    shot(&mut sim, "4-status");

    let mut sim = Sim::new(spi_memory());
    sim.app.set_ssb_known(made_up_patch());
    sim.run(1500);
    sim.digits("7*1");
    sim.tap(Key::Menu);
    sim.run(500);
    sim.tap(Key::Menu);
    sim.digits("3");
    for _ in 0..3 {
        sim.tap(Key::Up);
    }
    sim.run(200);
    shot(&mut sim, "5-lsb-mode");
    sim.tap(Key::Menu);
    home(&mut sim);
    sim.fake.loading = 40;
    sim.run(300);
    shot(&mut sim, "6-lsb-loading");
    sim.fake.loading = 0;
    sim.tap(Key::Up);
    sim.run(300);
    shot(&mut sim, "7-lsb");
    sim.tap(Key::Menu);
    sim.digits("6");
    sim.run(200);
    shot(&mut sim, "8-lsb-step");
    home(&mut sim);
    sim.tap(Key::Side1);
    sim.run(300);
    shot(&mut sim, "11-next-band");
    sim.ev(Ev::Down(Key::Side1));
    sim.tap(Key::Up);
    sim.ev(Ev::Up(Key::Side1));
    sim.run(100);
    shot(&mut sim, "12-step");
    sim.tap(Key::Hash);
    for _ in 0..32 {
        sim.ev(Ev::Down(Key::Down));
    }
    sim.run(200);
    shot(&mut sim, "13-keys");
    home(&mut sim);
    sim.digits("24*89");
    sim.tap(Key::Menu);
    sim.tap(Key::Menu);
    sim.digits("3");
    sim.run(200);
    shot(&mut sim, "9-mode-above-18");
    home(&mut sim);
    sim.tap(Key::Menu);
    sim.digits("00");
    sim.run(500);
    shot(&mut sim, "10-status");
}

/// v0.43: the channel editor, text entry and the save form.
fn edit_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        let p = dir.join(format!("edit-{}.png", name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    sim.run(1500);
    sim.tap(Key::Exit);
    sim.run(200);
    sim.tap(Key::Menu);
    sim.tap(Key::Digit(8));
    sim.run(200);
    shot(&mut sim, "1-editor");
    for _ in 0..7 {
        sim.ev(Ev::Down(Key::Down));
    }
    sim.run(200);
    shot(&mut sim, "2-editor-power");
    for _ in 0..6 {
        sim.ev(Ev::Down(Key::Up));
    }
    sim.tap(Key::Menu);
    sim.run(200);
    shot(&mut sim, "3-text");
    sim.tap(Key::Menu); // keep the name as it was
    sim.run(200);
    sim.hold(Key::Exit);
    sim.run(1500);
    sim.tap(Key::Exit);
    sim.run(1200);
    sim.tap(Key::Exit);
    sim.run(200);
    sim.tap(Key::Menu);
    sim.tap(Key::Digit(8));
    sim.run(200);
    shot(&mut sim, "4-save");
    // hold ALARM: reverse, on home, in the editor and among the keys
    sim.hold(Key::Exit);
    sim.run(1500);
    sim.tap(Key::Exit);
    sim.run(1500);
    sim.tap(Key::Exit); // B, on a channel
    sim.hold(Key::Alarm);
    sim.run(200);
    shot(&mut sim, "5-reverse");
    sim.tap(Key::Menu);
    sim.tap(Key::Digit(8));
    for _ in 0..15 {
        sim.ev(Ev::Down(Key::Down));
    }
    sim.run(200);
    shot(&mut sim, "6-editor-reverse");
    sim.hold(Key::Exit);
    sim.tap(Key::Hash);
    sim.run(3000);
    shot(&mut sim, "7-keys");
}

/// v0.41: the band scope's screens: swept, the marker moved, listening, the waterfall off, its options.
fn scope_shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let shot = |sim: &mut Sim, name: &str| {
        let p = dir.join(format!("scope-{}.png", name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
    };
    sim.run(500);
    sim.ev(Ev::Down(Key::Digit(1)));
    sim.ev(Ev::Long(Key::Digit(1)));
    sim.ev(Ev::Up(Key::Digit(1)));
    sim.run(3000);
    shot(&mut sim, "1-swept");
    for _ in 0..6 {
        sim.ev(Ev::Down(Key::Up));
    }
    sim.run(300);
    shot(&mut sim, "2-marker");
    sim.tap(Key::Side1);
    sim.run(300);
    shot(&mut sim, "3-listening");
    sim.tap(Key::Side1);
    sim.ev(Ev::Long(Key::Digit(6)));
    sim.run(1500);
    shot(&mut sim, "4-trigger-line");
    sim.hold(Key::Menu);
    sim.run(200);
    shot(&mut sim, "5-options");
}

/// The crossband repeater (MENU 0 3 4): as this firmware has it, then with the made-up second chip.
fn xb_shots(dir: PathBuf) {
    use rt880_app::xbfake::Signal;
    use rt880_app::Item;
    std::fs::create_dir_all(&dir).expect("shots dir");
    for (t, theme) in ["dark", "daylight"].into_iter().enumerate() {
        let mut sim = Sim::new(spi_memory());
        sim.app.set_value(Item::Theme, t as u8);
        sim.app.set_value(Item::Region, 3);
        for (s, f) in [(0, 14_550_000), (1, 43_350_000), (2, 14_500_000)] {
            sim.app.set_freq(s, f);
            sim.app.set_mode(s, 0);
        }
        let mut n = 0;
        let mut shot = |sim: &mut Sim, name: &str| {
            sim.run(200);
            n += 1;
            let p = dir.join(format!("xb-{n:02}-{name}-{theme}.png"));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        };
        let hears = |sim: &mut Sim, f: u32, dbm: i16| sim.xb.world[0] = (f != 0).then_some(Signal { f, tone: 885, dbm });
        sim.run(1500);
        sim.tap(Key::Menu);
        sim.digits("03");
        shot(&mut sim, "menu");
        sim.digits("4");
        shot(&mut sim, "off");
        sim.tap(Key::Hash);
        shot(&mut sim, "off-start");
        // from here on it may, there being nothing real to send with
        sim.app.xb_allow();
        sim.run(5000);
        for _ in 0..3 {
            sim.ev(Ev::Down(Key::Down));
        }
        shot(&mut sim, "start");
        for _ in 0..5 {
            sim.ev(Ev::Down(Key::Down));
        }
        sim.tap(Key::Menu);
        shot(&mut sim, "one-way");
        sim.tap(Key::Menu);
        sim.tap(Key::Menu);
        sim.ev(Ev::Down(Key::Down));
        sim.ev(Ev::Down(Key::Down));
        sim.tap(Key::Menu);
        shot(&mut sim, "one-band");
        sim.tap(Key::Menu);
        sim.tap(Key::Hash);
        sim.run(1000);
        shot(&mut sim, "ready");
        let mut strip = [0i8; 60];
        for (i, v) in [(3, 12), (4, 30), (9, -22), (10, -8), (17, 30), (18, 30), (19, 14), (28, -30), (29, -11), (40, 25), (47, -28), (48, -30)] {
            strip[i] = v;
        }
        sim.app.xb_past(strip, 72 * 60, 14, 390);
        hears(&mut sim, 14_550_000, -74);
        sim.run(12_000);
        shot(&mut sim, "passing");
        hears(&mut sim, 0, 0);
        sim.run(700);
        shot(&mut sim, "hang");
        sim.run(30_000);
        hears(&mut sim, 43_350_000, -96);
        sim.run(5_000);
        shot(&mut sim, "back");
        hears(&mut sim, 0, 0);
        sim.run(48_000);
        shot(&mut sim, "last");
        hears(&mut sim, 14_550_000, -60);
        sim.run(182_000);
        shot(&mut sim, "timed-out");
        sim.ev(Ev::Down(Key::Exit));
        shot(&mut sim, "stopped");
    }
}

/// Home's other layouts (MENU 0 7 2): what the slots do there, the longest names, both themes.
fn layout_shots(dir: PathBuf) {
    use rt880_app::Item;
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let mut n = 0;
    // each scene in the dark theme and in daylight
    let mut shot = |sim: &mut Sim, name: &str| {
        for (theme, end) in [(1, "-daylight"), (0, "")] {
            sim.app.set_value(Item::Theme, theme);
            sim.app.render(&mut sim.fb);
            let p = dir.join(format!("layout-{:02}-{}{}.png", n, name, end));
            save_png(&sim.fb, &p);
            println!("{}", p.display());
        }
        n += 1;
    };
    // names as long as they go, with letters below the line, in a zone the same
    let (zone, cfg) = (sim.app.store().zones(), sim.app.store().zone_cfg(0));
    sim.app.store_mut().put_zone(zone, b"Graphy & Quijpqy", cfg).expect("stored");
    for (num, name) in [(30u16, b"Longmouth  GPQ7G"), (31, b"Jiggery \"Pigq\" 7"), (32, b"WWWW MMMM WWWW M")] {
        let mut c = sim.app.store().get(4).expect("a channel");
        (c.num, c.zone, c.name) = (num, zone, *name);
        sim.app.store_mut().put(c).expect("stored");
    }
    // the last minute: A a call now and then, B busy now, C (not a broadcast here) once
    fn talk(ms: u32, l: &mut Live) {
        let s = ms / 1000 % 60;
        l.rx = [matches!(s, 5..=9 | 22..=23 | 40..=47), matches!(s, 12..=20 | 31 | 52..=59), s == 27];
        l.rssi = [if l.rx[0] { -84 } else { -122 }, if l.rx[1] { -63 } else { -119 }, if l.rx[2] { -101 } else { -124 }];
    }
    sim.script = Some(talk);
    sim.app.set_freq(2, 44_600_625);
    sim.app.set_mode(2, 1);
    sim.hold(Key::Menu);
    sim.digits("72");
    sim.ev(Ev::Down(Key::Down));
    shot(&mut sim, "setting");
    sim.hold(Key::Exit);
    for (layout, name) in [(2u8, "activity"), (1, "single")] {
        let mut shot = |sim: &mut Sim, what: &str| shot(sim, &format!("{name}{what}"));
        sim.app.set_value(Item::Layout, layout);
        while sim.app.active() != 0 {
            sim.tap(Key::Exit);
        }
        sim.app.set_freq(0, 14_550_000);
        sim.app.set_freq(2, 44_600_625);
        sim.app.set_mode(2, 1);
        sim.script = Some(talk);
        let left = 118_000 - sim.ms % 60_000;
        sim.run(left);
        shot(&mut sim, "");
        if layout == 1 {
            sim.script = None;
            sim.app.set_freq(1, 43_350_000);
            sim.run(12_000);
            shot(&mut sim, "-strip");
        }
        // the longest names, on every slot; muted and receiving, DTMF heard, off
        sim.script = Some(|_, l| {
            (l.rx, l.rssi) = ([true, true, false], [-70, -91, -127]);
            b"\x01\x02\x03\x04\x05\x06\x07\x08".iter().for_each(|&c| l.dtmf[1].push(c));
        });
        for (k, ch) in [30u16, 31, 32].into_iter().enumerate() {
            while sim.app.active() != k {
                sim.run(1100);
                sim.tap(Key::Exit);
            }
            if sim.app.slot(k).chan.is_none() {
                sim.hold(Key::Star);
            }
            sim.digits(&format!("{}", ch + 1));
            sim.tap(Key::Menu);
            (0..[1, 0, 2][k]).for_each(|_| sim.tap(Key::Star));
        }
        sim.run(3000);
        shot(&mut sim, "-names");
        // a scan with hits behind it, home
        sim.script = None;
        sim.tap(Key::Star);
        sim.run(1100);
        sim.tap(Key::Exit);
        sim.tap(Key::Star);
        sim.app.set_freq(0, 14_500_000);
        sim.tap(Key::Side2);
        sim.run(14_000);
        sim.tap(Key::Exit);
        sim.run(1000);
        shot(&mut sim, "-scan");
        sim.tap(Key::Side2);
        sim.run(1100);
        (0..2).for_each(|_| sim.tap(Key::Exit));
        // the broadcast playing, its text in; then AM below 30 MHz
        sim.app.set_freq(2, 8_910_000);
        sim.app.set_mode(2, 6);
        sim.run(3000);
        shot(&mut sim, "-broadcast");
        sim.app.set_freq(2, 1_409_500);
        sim.app.set_mode(2, 2);
        sim.run(300);
        shot(&mut sim, "-hf");
        // a note, and Watch on Zones
        sim.app.set_freq(2, 14_555_000);
        sim.app.set_mode(2, 0);
        sim.app.set_value(Item::Watch, 3);
        sim.run(3000);
        sim.hold(Key::Digit(2));
        shot(&mut sim, "-zones-note");
        sim.app.set_value(Item::Watch, 2);
        sim.run(3000);
    }
}

/// The walkthrough: every screen, through the RT-880's own keys.
fn shots(dir: PathBuf) {
    std::fs::create_dir_all(&dir).expect("shots dir");
    let mut sim = Sim::new(spi_memory());
    let mut n = 0;
    let mut shot = |sim: &mut Sim, name: &str| {
        let p = dir.join(format!("{:02}-{}.png", n, name));
        save_png(&sim.fb, &p);
        println!("{}", p.display());
        n += 1;
    };
    sim.run(1000);
    shot(&mut sim, "home");
    sim.tap(Key::Star);
    sim.run(300);
    shot(&mut sim, "home-slot-b");
    sim.tap(Key::Star);
    sim.run(300);
    shot(&mut sim, "home-slot-c");
    sim.tap(Key::Star);
    sim.tap(Key::Menu);
    shot(&mut sim, "quick");
    sim.tap(Key::Menu);
    sim.ev(Ev::Down(Key::Up));
    sim.ev(Ev::Down(Key::Up));
    shot(&mut sim, "edit-squelch");
    sim.tap(Key::Menu);
    sim.tap(Key::Digit(4));
    shot(&mut sim, "edit-tones");
    sim.tap(Key::Exit);
    sim.tap(Key::Digit(0));
    shot(&mut sim, "more");
    sim.tap(Key::Digit(7));
    shot(&mut sim, "display");
    sim.digits("11");
    sim.ev(Ev::Down(Key::Up));
    shot(&mut sim, "theme-daylight");
    sim.tap(Key::Menu);
    sim.hold(Key::Exit);
    sim.run(200);
    shot(&mut sim, "home-daylight");
    sim.hold(Key::Menu);
    sim.digits("711");
    sim.ev(Ev::Down(Key::Up));
    sim.ev(Ev::Down(Key::Up));
    sim.tap(Key::Menu);
    sim.hold(Key::Exit);
    sim.run(200);
    shot(&mut sim, "home-cyberpunk");
    sim.hold(Key::Menu);
    sim.digits("711");
    sim.ev(Ev::Down(Key::Down));
    sim.ev(Ev::Down(Key::Down));
    sim.ev(Ev::Down(Key::Down));
    sim.tap(Key::Menu);
    sim.hold(Key::Exit);
    sim.digits("43395");
    shot(&mut sim, "entry");
    sim.tap(Key::Menu);
    sim.run(300);
    shot(&mut sim, "home-tuned");
    sim.tap(Key::Side2);
    shot(&mut sim, "zones");
    sim.ev(Ev::Down(Key::Down));
    sim.tap(Key::Menu);
    shot(&mut sim, "channels");
    sim.tap(Key::Menu);
    sim.run(300);
    shot(&mut sim, "home-channel");
    sim.hold(Key::Menu);
    sim.digits("851");
    sim.digits("123");
    sim.hold(Key::Digit(1));
    sim.digits("#");
    shot(&mut sim, "dtmf");
    sim.tap(Key::Menu);
    shot(&mut sim, "dtmf-tx-off");
    sim.hold(Key::Exit);
    sim.hold(Key::Exit);
    sim.tap(Key::Side2);
    sim.hold(Key::Star);
    sim.run(2500);
    shot(&mut sim, "scan");
    sim.tap(Key::Exit);
    sim.hold(Key::Menu);
    sim.digits("8");
    shot(&mut sim, "transmit-group");
    sim.hold(Key::Exit);
    sim.ev(Ev::Down(Key::Ptt));
    sim.run(3200);
    shot(&mut sim, "transmit");
    sim.ev(Ev::Up(Key::Ptt));
    sim.hold(Key::Menu);
    sim.digits("0");
    shot(&mut sim, "status");
    sim.tap(Key::Exit);
    sim.digits("98");
    shot(&mut sim, "about");
    sim.hold(Key::Exit);
    sim.hold(Key::Menu);
    sim.digits("912");
    sim.tap(Key::Side1);
    shot(&mut sim, "key-test");
    sim.hold(Key::Exit);
    sim.hold(Key::Exit);
    sim.hold(Key::Hash);
    shot(&mut sim, "locked");
    sim.run(2000);
    sim.tap(Key::Menu);
    shot(&mut sim, "locked-toast");
}

/// The window: the PC keyboard as the RT-880's keys.
fn window() {
    use minifb::{Key as K, Scale, Window, WindowOptions};
    use std::collections::HashMap;
    use std::time::Instant;

    println!("rt880-ui simulator. Keys:");
    println!("  0-9 digits    Enter or M  MENU      Esc or Backspace  EXIT");
    println!("  Up / Down     arrows      S  *      H  #");
    println!("  Space  PTT    F1  SIDE1   F2  SIDE2   A  ALARM");
    println!("  Hold a key for its long press (0.5 s).");

    fn map(k: K) -> Option<Key> {
        Some(match k {
            K::Key0 | K::NumPad0 => Key::Digit(0),
            K::Key1 | K::NumPad1 => Key::Digit(1),
            K::Key2 | K::NumPad2 => Key::Digit(2),
            K::Key3 | K::NumPad3 => Key::Digit(3),
            K::Key4 | K::NumPad4 => Key::Digit(4),
            K::Key5 | K::NumPad5 => Key::Digit(5),
            K::Key6 | K::NumPad6 => Key::Digit(6),
            K::Key7 | K::NumPad7 => Key::Digit(7),
            K::Key8 | K::NumPad8 => Key::Digit(8),
            K::Key9 | K::NumPad9 => Key::Digit(9),
            K::Enter | K::NumPadEnter | K::M => Key::Menu,
            K::Escape | K::Backspace | K::E => Key::Exit,
            K::Up => Key::Up,
            K::Down => Key::Down,
            K::S | K::NumPadAsterisk => Key::Star,
            K::H => Key::Hash,
            K::Space => Key::Ptt,
            K::F1 => Key::Side1,
            K::F2 => Key::Side2,
            K::A => Key::Alarm,
            _ => return None,
        })
    }

    let mut win = Window::new("rt880-ui simulator", W as usize, H as usize, WindowOptions { scale: Scale::X2, ..WindowOptions::default() })
        .expect("window");
    win.set_target_fps(60);
    let mut sim = Sim::new(spi_file()).with_cable(CABLE_PORT);
    sim.app.hello(sim.ms);
    let start = Instant::now();
    // key -> (down at, long sent, last repeat)
    let mut held: HashMap<Key, (u32, bool, u32)> = HashMap::new();
    let mut buf = vec![0u32; (W * H) as usize];
    while win.is_open() {
        let now = start.elapsed().as_millis() as u32;
        let down: Vec<Key> = win.get_keys().into_iter().filter_map(map).collect();
        for k in &down {
            if !held.contains_key(k) {
                sim.app.key(Ev::Down(*k));
                held.insert(*k, (now, false, now));
            }
        }
        let gone: Vec<Key> = held.keys().copied().filter(|k| !down.contains(k)).collect();
        for k in gone {
            let (_, long, _) = held.remove(&k).unwrap();
            if !long {
                sim.app.key(Ev::Short(k));
            }
            sim.app.key(Ev::Up(k));
        }
        for (k, st) in held.iter_mut() {
            if !st.1 && now - st.0 >= 500 {
                st.1 = true;
                sim.app.key(Ev::Long(*k));
            }
            if matches!(k, Key::Up | Key::Down) && now - st.0 >= 400 && now - st.2 >= 120 {
                st.2 = now;
                sim.app.key(Ev::Repeat(*k));
            }
        }
        if now > sim.ms {
            sim.run(now - sim.ms);
        }
        let rgb = sim.fb.rgb();
        for (i, px) in buf.iter_mut().enumerate() {
            *px = (rgb[i * 3] as u32) << 16 | (rgb[i * 3 + 1] as u32) << 8 | rgb[i * 3 + 2] as u32;
        }
        win.update_with_buffer(&buf, W as usize, H as usize).expect("update");
    }
}

/// Headless: the radio and its cable, in real time, until stopped.
/// A station on the APRS channel (`serve` with `RT880_APRS` set to our callsign, which turns APRS mode on): it acknowledges
/// what we send it, answers a question, and says where it is after half a minute. The [`FAR`] ones were heard before.
struct Station {
    said: u8,
    /// Its next frames, and when.
    due: VecDeque<(u32, String)>,
}

impl Station {
    fn turn(&mut self, sim: &mut Sim) {
        use ferrite_app::aprs_live::uaprs::ax25::{Address, Frame};
        let mut f = [0u8; rt880_app::packet::FRAME_MAX];
        if let Some(n) = sim.app.packet_due(&mut f) {
            sim.app.packet_sent(Ok(900));
            let p = Frame::parse(&f[..n]).expect("a frame");
            let (from, info) = (p.src.to_string(), String::from_utf8_lossy(p.info).into_owned());
            println!("on the air: {from}: {info}");
            if let Some((text, id)) = info.split_once('{') {
                self.due.push_back((sim.ms + 4000, format!(":{from:<9}:ack{id}")));
                if text.ends_with('?') {
                    self.said += 1;
                    self.due.push_back((sim.ms + 7000, format!(":{from:<9}:Yes, see you there{{{}", self.said)));
                }
            }
        }
        if self.due.front().is_some_and(|d| d.0 <= sim.ms) {
            let (_, info) = self.due.pop_front().expect("due");
            let a = |t: &str| Address::from_text(t.as_bytes()).expect("a callsign");
            let n = Frame::new(a("Q0ABC-9"), a("APRS"), &[], info.as_bytes()).and_then(|p| p.write(&mut f)).expect("fits");
            sim.app.packet(&f[..n]);
        }
    }
}

fn serve(port: u16) {
    let mut sim = Sim::new(spi_file()).with_cable(port);
    let mut station = std::env::var("RT880_APRS").ok().map(|call| {
        let mut set = ferrite_app::settings::Settings::DEFAULT;
        (set.region, set.aprs_mode) = (3, !call.is_empty()); // "": off, for a test that turns it on over the cable
        set.set_callsign(call.as_bytes());
        sim.app.set_all(&set);
        // a receive-only radio never asks: one message to it, and once more as nobody acknowledged it
        let hello = format!(":{call:<9}:Are you on this channel?{{1");
        FAR.iter().for_each(|&(from, dest, via, info, _)| hear(&mut sim, from, dest, via, info));
        let mut due = if rt880_app::TRANSMITS { VecDeque::new() } else { VecDeque::from([(4000, hello.clone()), (20_000, hello)]) };
        due.push_back((30_000, "!4047.80N/03005.40W>Just switched on".to_string()));
        Station { said: 0, due }
    });
    let start = std::time::Instant::now();
    loop {
        let now = start.elapsed().as_millis() as u32;
        if now > sim.ms {
            sim.run(now - sim.ms);
        }
        if let Some(s) = station.as_mut() {
            s.turn(&mut sim);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().filter(|a| a != "--no-fonts" && !a.starts_with("--fonts=")).collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("shots") => shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("tx-shots") => tx_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("gps-shots") => gps_shots::gps_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("system-shots") => system_shots::system_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("menu-shots") => menu_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("position-shots") => aprs::position_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("edit-shots") => edit_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("grey-shots") => grey_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("repeater-shots") => repeater_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("hello-shots") => hello_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots")), args.get(3).map(PathBuf::from)),
        Some("everyday-shots") => everyday_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("aprs-shots") => aprs_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("decoder-shots") => decoder_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("sat-shots") => sat_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("log-shots") => log_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("radio-shots") => radio_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("scan-shots") => scan_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("fm-shots") => fm_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("hf-shots") => hf_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("layout-shots") => layout_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("scope-shots") => scope_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("xb-shots") => xb_shots(PathBuf::from(args.get(2).map(|s| s.as_str()).unwrap_or("shots"))),
        Some("fonts") => std::fs::write(args.get(2).expect("rt880-sim fonts FILE"), font_part()).expect("the part's file"),
        Some("serve") => serve(args.get(2).and_then(|p| p.parse().ok()).unwrap_or(CABLE_PORT)),
        _ => window(),
    }
}
