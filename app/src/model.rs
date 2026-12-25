//! The radio as the UI sees it: three slots, the settings and their choices, what the radio side reports and is
//! asked to do, and the demo channels the store starts with. Every slot is alike: one receiver (BK4819 A) is shared
//! between them, with the SI4732 for broadcast and HF. A slot holds Ferrite's own values (mode id, tone word, offset in 10 Hz), so a channel
//! Console writes shows as it is; the editors step through lists of common choices.
use ferrite_ui::text::Buf;

pub const SLOTS: usize = 3;
/// Frequencies in 10 Hz units, as Ferrite's `Freq10`.
pub type Freq10 = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Slot {
    pub f: Freq10,
    /// Ferrite's mode id (`ferrite_app::slot::MODES`: FM NFM AM USB LSB CW WFM NAM).
    pub mode: u8,
    pub sq: u8,
    pub power: u8,
    /// Ferrite's tone word: CTCSS in 0.1 Hz, DCS with bit 15 (inverted bit 14) and the code in octal; 0 none.
    pub tone: u16,
    /// The receive tone (the same word; 0 none): a channel's own `rx_tone`, else the same as `tone`.
    pub rx_tone: u16,
    /// The repeater shift in 10 Hz, signed; 0 simplex. With `split`: the transmit frequency itself, as in Ferrite's
    /// record.
    pub offset: i32,
    pub split: bool,
    /// The channel's Reverse (VFO-7, v0.65): it listens where it would transmit and transmits where it would listen,
    /// the tones the other way round too. The values here stay the channel's own (or the VFO's: hold ALARM);
    /// [`Slot::air`] works it out.
    pub reverse: bool,
    pub step: u8,
    /// On a channel: its number (0-3999, shown from 1).
    pub chan: Option<u16>,
}

impl Slot {
    /// The frequency PTT transmits on: the split's own, else the receive frequency and shift. The one place it is
    /// worked out: the UI's checks, the screens and the radio side all take it from here.
    pub fn tx_f(&self) -> Freq10 {
        if self.reverse { self.f } else { self.other_f() }
    }

    /// The transmit side as the shift or split has it, whichever way reverse goes.
    fn other_f(&self) -> Freq10 {
        (if self.split { self.offset as i64 } else { self.f as i64 + self.offset as i64 }).max(0) as Freq10
    }

    /// The slot as the radio side has it, reverse worked out: `f` and `rx_tone` are what it listens for, `tx_f` and
    /// `tone` what it sends. Below 30 MHz, where there is nothing to send with, there is no other side.
    pub fn air(&self) -> Slot {
        if !self.reverse || self.hf() {
            return Slot { reverse: false, ..*self };
        }
        Slot { f: self.other_f(), tone: self.rx_tone, rx_tone: self.tone, offset: self.f as i32, split: true, reverse: false, ..*self }
    }

    /// On the SI4732 below 30 MHz, Ferrite's HF mode: no squelch, no tones, and nothing to transmit with.
    pub fn hf(&self) -> bool {
        self.mode != 6 && si_receives(self.f, self.mode)
    }

    /// The steps its receiver takes, as places in `STEPS`, the smallest first.
    pub fn steps(&self) -> &'static [u8] {
        match self.mode {
            _ if !self.hf() => &STEPS_BK,
            3..=5 => &STEPS_SSB,
            _ => &STEPS_AM,
        }
    }

    /// The step it starts with: 12.5 kHz, or on the SI4732 below 30 MHz the second of Ferrite's (AM 5 kHz, SSB 100 Hz).
    pub fn first_step(&self) -> u8 {
        if self.hf() { self.steps()[1] } else { Item::Step.default() }
    }

    /// The step it takes now: the one set, where its receiver has that.
    pub fn step_now(&self) -> u8 {
        if self.steps().contains(&self.step) { self.step } else { self.first_step() }
    }

    /// The modes to choose from where it is, as places in `MODES`: Ferrite's rules for HF (HF-10: FM from 18 MHz; USB,
    /// LSB and CW below 30 MHz, with `patch`), and WFM only in its band.
    pub fn modes(&self, patch: bool) -> &'static [u8] {
        const L: [u8; 7] = [0, 1, 2, 3, 5, 6, 7];
        let end = if patch && self.f < crate::ssb::TOP { 7 } else { 4 };
        match self.f {
            0..1_800_000 => &L[2..end],
            WFM_LO..=WFM_HI => &[0, 1, 2, 3, 4],
            _ => &L[..end],
        }
    }

    /// To `f` as a VFO, in its mode where a receiver takes that there; else, as Ferrite's HF mode, AM below 18 MHz and
    /// FM above.
    pub fn to(&mut self, f: Freq10) {
        self.f = f;
        if !bk_receives(f, self.mode) && !si_receives(f, self.mode) {
            self.mode = if f < 1_800_000 { 2 } else { 0 };
        }
    }

    /// The tone it sends.
    pub fn sent_tone(&self) -> u16 {
        if self.reverse { self.rx_tone } else { self.tone }
    }

    /// The tone it listens for.
    pub fn heard_tone(&self) -> u16 {
        if self.reverse { self.tone } else { self.rx_tone }
    }

    /// The shift as the lists show it (Ferrite's shift_text): "-600k", or a split's "TX 433.500"; reversed, as the chip.
    pub fn shift_text(&self) -> Buf<12> {
        if self.reverse { self.shift_chip() } else { shift_text(self.offset, self.split) }
    }

    /// The shift as the card's chip shows it (Ferrite's shift_chip, HOME-4): "-600k", or "SPLIT"; with "R" in front
    /// while reversed ("R-600k", "R SPLIT").
    pub fn shift_chip(&self) -> Buf<12> {
        shift_chip(self.offset, self.split, self.reverse)
    }
}

/// The modes by name, and their Ferrite ids; [`Slot::modes`] says which are offered where.
pub const MODES: [&str; 8] = ["FM", "NFM", "AM", "NAM", "WFM", "USB", "LSB", "CW"];
pub const MODE_IDS: [u8; 8] = [0, 1, 2, 7, 6, 3, 4, 5];
pub const POWER: [&str; 3] = ["Low", "Mid", "High"];
pub const POWER_CHIP: [&str; 3] = ["LOW", "MID", "HIGH"];
/// The tones the editor offers: none, Ferrite's 50 CTCSS tones, and D 023N.
pub const TONES: [&str; 52] = ["Off", "T 67.0", "T 69.3", "T 71.9", "T 74.4", "T 77.0", "T 79.7", "T 82.5", "T 85.4", "T 88.5", "T 91.5", "T 94.8", "T 97.4", "T 100.0", "T 103.5", "T 107.2", "T 110.9", "T 114.8", "T 118.8", "T 123.0", "T 127.3", "T 131.8", "T 136.5", "T 141.3", "T 146.2", "T 151.4", "T 156.7", "T 159.8", "T 162.2", "T 165.5", "T 167.9", "T 171.3", "T 173.8", "T 177.3", "T 179.9", "T 183.5", "T 186.2", "T 189.9", "T 192.8", "T 196.6", "T 199.5", "T 203.5", "T 206.5", "T 210.7", "T 218.1", "T 225.7", "T 229.1", "T 233.6", "T 241.8", "T 250.3", "T 254.1", "D 023N"];
pub const TONE_IDS: [u16; 52] = [0, 670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109, 1148, 1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679, 1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995, 2035, 2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541, 0x8000 | 0o23];
/// The shifts, and Split last, whose transmit frequency MENU types (VFO-16).
pub const OFFSETS: [&str; 12] = ["Off", "+600k", "-600k", "+1.6M", "-1.6M", "+5M", "-5M", "+7.6M", "-7.6M", "+9M", "-9M", "Split"];
pub(crate) const SPLIT: u8 = 11;
pub const OFFSET_IDS: [i32; 11] = [0, 60_000, -60_000, 160_000, -160_000, 500_000, -500_000, 760_000, -760_000, 900_000, -900_000];

/// The shift `d` on from `o` in that list.
pub(crate) fn next_offset(o: i32, d: i32) -> i32 {
    let i = OFFSET_IDS.iter().position(|&x| x == o).map_or(0, |i| i as i32);
    OFFSET_IDS[(i + d).rem_euclid(OFFSET_IDS.len() as i32) as usize]
}
/// Every step (a slot's is stored as its place here, so new ones go at the end), and which each receiver takes: BK-A
/// and FM broadcast, and AM and SSB on the SI4732 (Ferrite's HF-12.4).
pub const STEPS: [&str; 14] = ["2.5 kHz", "5 kHz", "6.25 kHz", "8.33 kHz", "12.5 kHz", "25 kHz", "100 kHz", "1 kHz", "9 kHz", "10 kHz", "50 kHz", "10 Hz", "100 Hz", "500 Hz"];
pub const STEP_F: [u32; 14] = [250, 500, 625, 833, 1250, 2500, 10_000, 100, 900, 1_000, 5_000, 1, 10, 50];
const STEPS_BK: [u8; 7] = [0, 1, 2, 3, 4, 5, 6];
/// How many of them there were up to v0.67.
pub(crate) const STEPS_BEFORE: u8 = 7;
const STEPS_AM: [u8; 6] = [7, 1, 8, 9, 10, 6];
const STEPS_SSB: [u8; 6] = [11, 12, 13, 7, 9, 6];
/// The 8.33 kHz step in `STEP_F`: a third of 25 kHz, so it goes by Ferrite's grid ([`stepped`]), never by adding.
pub const STEP_833: u32 = 833;

/// `f` moved `d` steps of `step` (one of `STEP_F`). 8.33 kHz lands on the airband's own channels (Ferrite's
/// step_833, v0.65): 8.330 added each time was nearly a channel out over the band.
pub fn stepped(f: Freq10, step: u32, d: i32) -> Freq10 {
    if step == STEP_833 { ferrite_app::slot::step_833(f, d) } else { (f as i32 + d * step as i32) as u32 }
}
pub const WATCH: [&str; 4] = ["Off", "A+B", "A+B+C", "Zones"];
/// v0.60: every channel in the zones the slots are on (zwatch.rs).
pub const WATCH_ZONES: u8 = 3;
pub const BATT_SAVE: [&str; 4] = ["Off", "Level 1", "Level 2", "Level 3"];
/// Ferrite's rules as its record has them (settings.scan_resume, a zone's own), from 1: seconds after the signal goes, the
/// 2 s of Carrier drop, or the end of the scan.
pub const RESUME: [&str; 12] = ["1 s", "2 s", "3 s", "4 s", "5 s", "6 s", "7 s", "8 s", "9 s", "10 s", "Carrier drop", "Stop on hit"];
pub const OFF_ON: [&str; 2] = ["Off", "On"];
/// SCAN-12: the look at a scan's priority channels (Ferrite's 0 1 3), the seconds as its record has them.
pub const PRIORITY: [&str; ferrite_app::settings::SCAN_PRIOS as usize] = ["Off", "Every 1 s", "Every 2 s", "Every 3 s", "Every 4 s", "Every 5 s"];
pub const THEMES: [&str; 5] = ["Dark", "Daylight", "Night red", "Cyberpunk", "Colour"];
/// What home shows (Ferrite's settings.rs LAYOUTS), stored as its index.
pub const LAYOUTS: [&str; 3] = ["Watch", "Single + scope", "Watch + activity"];
/// Ferrite's (settings.rs AUTO_LOCK_TIMES, BACKLIGHT_TIMES, DIM_OFF_TIMES, WAKE_ON, MENU_TIMEOUTS_S), stored as their index.
pub const AUTO_LOCK: [&str; 5] = ["Off", "30 s", "1 min", "2 min", "5 min"];
pub const LIGHT: [&str; 9] = ["Always on", "5 s", "10 s", "15 s", "30 s", "1 min", "2 min", "5 min", "10 min"];
pub const DIM_OFF: [&str; 6] = ["Never", "1 min", "5 min", "15 min", "30 min", "1 h"];
pub const WAKE: [&str; 3] = ["Keys", "Keys, RX", "Keys, RX, TX"];
pub const MENU_TIME: [&str; 6] = ["Off", "10 s", "20 s", "30 s", "45 s", "1 min"];
/// Time-out as Ferrite stores it (its 30 s steps).
pub const TOT_30S: [u8; 4] = [1, 2, 4, 6];
pub const TOT: [&str; 4] = ["30 s", "1 min", "2 min", "3 min"];
pub const TOT_S: [u32; 4] = [30, 60, 120, 180];
pub const DTMF_ID: [&str; 4] = ["Off", "Start", "End", "Both"];

/// A mode's name (Ferrite's list).
pub fn mode_name(m: u8) -> &'static str {
    ferrite_app::slot::MODES.get(m as usize).copied().unwrap_or("?")
}

/// "T 88.5", "D 023N", or empty for none.
pub fn tone_text(w: u16) -> Buf<8> {
    let mut b = Buf::new();
    if w == 0 {
    } else if w & 0x8000 == 0 {
        let _ = ufmt::uwrite!(b, "T {}.{}", w / 10, w % 10);
    } else {
        let c = w & 0x1FF;
        b.push(&[b'D', b'0' + (c >> 6 & 7) as u8, b'0' + (c >> 3 & 7) as u8, b'0' + (c & 7) as u8, if w & 0x4000 != 0 { b'I' } else { b'N' }]);
    }
    b
}

/// The tones as the cards show them (Ferrite's card_tone, HOME-4): the same both ways as [`tone_text`]; heard
/// only "R " and the tone ("R 88.5", "R D023N"); sent with another heard, the sent one marked "*" ("T100.0*",
/// "D023N*"); sent only, as it is.
pub fn card_tone(sent: u16, heard: u16) -> Buf<8> {
    let b = tone_text(if sent == 0 { heard } else { sent });
    if sent == heard || heard == 0 || b.is_empty() {
        return b;
    }
    let v = b.as_bytes().strip_prefix(b"T ").unwrap_or(b.as_bytes());
    let mut t = Buf::<8>::new();
    if sent == 0 {
        t.push(b"R ");
        t.push(v);
    } else {
        if sent & 0x8000 == 0 {
            t.push(b"T");
        }
        t.push(v);
        t.push(b"*");
    }
    t
}

/// "-600k", "+7.6M", or empty for simplex.
pub fn offset_text(o: i32) -> Buf<8> {
    let mut b = Buf::new();
    if o == 0 {
        return b;
    }
    b.push(if o < 0 { b"-" } else { b"+" });
    let a = o.unsigned_abs();
    if a < 100_000 {
        let _ = ufmt::uwrite!(b, "{}k", a / 100);
    } else if a % 100_000 == 0 {
        let _ = ufmt::uwrite!(b, "{}M", a / 100_000);
    } else {
        let _ = ufmt::uwrite!(b, "{}.{}M", a / 100_000, a / 10_000 % 10);
    }
    b
}

/// The shift in the chip's few characters: "-600k", "SPLIT", and "R" in front while reversed; empty for simplex.
pub fn shift_chip(o: i32, split: bool, reverse: bool) -> Buf<12> {
    let s = if split { Buf::<12>::from(b"SPLIT" as &[u8]) } else { shift_text(o, false) };
    if !reverse || s.is_empty() {
        return s;
    }
    let mut b = Buf::from(if split { b"R " as &[u8] } else { b"R" });
    b.push(s.as_bytes());
    b
}

/// A shift, or a split's transmit frequency ("TX 433.500"); empty for simplex.
pub fn shift_text(o: i32, split: bool) -> Buf<12> {
    if !split {
        return Buf::from(offset_text(o).as_bytes());
    }
    let mut b = Buf::from(b"TX " as &[u8]);
    b.push(ferrite_ui::widgets::freq3(o.max(0) as Freq10).as_bytes());
    b
}

/// A setting. The first six belong to the active slot, the rest to the radio.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Squelch,
    Power,
    Mode,
    Tones,
    Offset,
    Step,
    Watch,
    BattSave,
    Resume,
    Priority,
    Theme,
    Bright,
    Beep,
    AutoLock,
    /// Was a Transmit switch, which Ferrite hasn't: its place in a stored record stays, unused.
    Spare,
    Tot,
    BusyLock,
    DtmfId,
    /// v0.36 (appended: a stored record from before keeps its values): Ferrite's Region (MENU 0 9 4, TX-1) and
    /// Extend TX (0 8 8 4).
    Region,
    ExtendTx,
    /// v0.39 (appended): Ferrite's End tone (0 8 4), Tail removal and its phase (0 8 8 2, 0 8 8 3), DTMF speed
    /// and first digit delay (0 8 5 3, 0 8 5 5).
    EndTone,
    TailMode,
    TailPhase,
    DtmfMs,
    DtmfDelay,
    /// v0.41 (appended): Ferrite's band scope options (0 3 1 1 Bars, 2 Step, 3 Speed, 4 Trigger, 5 Waterfall) and
    /// its trigger line (held digits on the scope).
    ScopeBars,
    ScopeStep,
    ScopeDwell,
    ScopeTrig,
    ScopeWf,
    ScopeLine,
    /// v0.50 (appended): the screen's time (0 7 4 1 in Ferrite), what wakes it (0 7 4 4), an idle menu's time (0 7 9).
    Light,
    Wake,
    MenuTime,
    /// (appended) Ferrite's Mic gain (0 8 3 1, VOX-15).
    MicGain,
    /// (appended): Ferrite's FM step (0 2 6 1) and the broadcast's sleep timer (0 2 6 4).
    FmStep,
    FmSleep,
    /// (appended) Ferrite's Layout (0 7 2, HOME-3).
    Layout,
    /// (appended) The SSID after the callsign in APRS (0 5 5 1, APRS-30); Ferrite keeps it in another record.
    Ssid,
    /// From here on in Ferrite's settings record alone, with no place among the prototype's own values (`ITEMS`; so their
    /// order is free): its Colour (0 7 1 2, DISP-18.2).
    Color,
    /// Its On transmit (0 7 4 3), Dim (0 7 4 6) and Dark after (0 7 4 7; DISP-15.9, DISP-26), and Clock (0 6 6).
    TxLight,
    Dim,
    DimOff,
    Clock,
    /// Its AGC and Radio monitor of the broadcast (0 2 6 2, 0 2 6 3; BCR-32, BCR-4).
    FmAgc,
    FmMonitor,
    /// Its Airband 8.33 (0 7 3 4, VFO-18.3).
    AirFreq,
    /// Its S-meter (0 7 3 1, SQL-12.3).
    MeterDbm,
    /// Its Channel shows (0 2 4, CHAN-33).
    ChShows,
    /// CW ID (0 8 6 2, VOX-12).
    CwId,
    /// Ferrite's audio filters (0 8 8 6 to 0 8 8 8, SND-15).
    TxHpf,
    Preemph,
    RxHpf,
    /// The startup screen's line and what it is (0 7 3 2, 0 7 3 3; BOOT-9, SETUP-11).
    PowerOn,
    BootScreen,
    /// APRS mode (0 5 3, APRS-15): slot C for it.
    AprsMode,
}
pub const ITEMS: usize = 39;

/// Ferrite's CTCSS tones (0.1 Hz) and DCS codes, for the radio side's tone search.
pub use ferrite_app::slot::{CTCSS, DCS};

/// The scope's bars a sweep at most (Ferrite's SCOPE_BARS).
pub const SCOPE_BARS: usize = 240;
/// The scope's steps (10 Hz), 5 kHz and up (SCOPE-9), and its speeds: the dwell a point in 0.1 ms (Ferrite's 0 3 1 3;
/// 10 ms stock's).
pub const SCOPE_STEP_LIST: [&str; 6] = ["5 kHz", "6.25 kHz", "8.33 kHz", "12.5 kHz", "25 kHz", "100 kHz"];
pub const SCOPE_STEPS: [u32; 6] = [500, 625, 833, 1250, 2500, 10_000];
/// Their places in Ferrite's list of steps, as its settings record has the scope's.
pub const SCOPE_STEP_SET: [u8; 6] = [6, 7, 8, 10, 11, 13];
pub const SCOPE_DWELL_LIST: [&str; 5] = ["0.5 ms", "1 ms", "2 ms", "5 ms", "10 ms"];
pub const SCOPE_DWELL: [u8; 5] = [5, 10, 20, 50, 100];
pub const SCOPE_BARS_LIST: [&str; 4] = ["30", "60", "120", "240"];
pub const SCOPE_TRIG_LIST: [&str; 3] = ["Off", "Monitor", "Log"];

/// The Colour theme's colours, Ferrite's names and order (settings.rs's COLORS).
pub const COLORS: [&str; 10] = ["Phosphor", "Amber", "Aurora", "Ice", "Plasma", "Neon", "Xenon", "Sodium", "Radium", "Ultraviolet"];

/// What the scope asks of the radio side (v0.41): the sweep's centre, step (10 Hz), bars and dwell (0.1 ms), and the
/// listening mode; while listening, the frequency and mode (no sweep).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScopeReq {
    pub centre: Freq10,
    pub step: u32,
    pub n: u8,
    pub dwell: u8,
    pub mode: u8,
    pub listen: Option<(Freq10, u8)>,
}

/// The scope's readings from the radio side: the sweep's centre and bars (levels dBm + 160; 0 a blank point), how
/// many points, sweeps counted, and a listen's squelch open.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScopeLive {
    pub centre: Freq10,
    pub bars: [u8; SCOPE_BARS],
    pub n: u8,
    pub sweeps: u8,
    pub open: bool,
}

impl ScopeLive {
    pub const fn new() -> Self {
        ScopeLive { centre: 0, bars: [0; SCOPE_BARS], n: 0, sweeps: 0, open: false }
    }
}

/// Ferrite's lists for them (settings.rs's END_TONE_NAMES, TAIL_MODES, TAIL_PHASES); DTMF speed and delay as
/// Ferrite stores them (ms each tone and gap; 10 ms units), a few of its values.
pub const END_TONE_LIST: [&str; 6] = ["Off", "Beep", "Two-tone up", "Two-tone down", "Chirp", "Quindar"];
pub const TAIL_LIST: [&str; 4] = ["Off", "Receive", "Transmit", "Both"];
pub const CW_ID_LIST: [&str; 3] = ["Off", "Every 10 min", "On unkey"];
pub const PHASE_LIST: [&str; 4] = ["55 Hz", "120\u{b0}", "180\u{b0}", "240\u{b0}"];
pub const DTMF_MS_LIST: [&str; 5] = ["50 ms", "70 ms", "100 ms", "150 ms", "200 ms"];
pub const DTMF_MS: [u8; 5] = [50, 70, 100, 150, 200];
pub const DTMF_DELAY_LIST: [&str; 5] = ["None", "100 ms", "300 ms", "500 ms", "1 s"];
pub const DTMF_DELAY: [u8; 5] = [0, 10, 30, 50, 100];

/// Mic gain 1-12 as the BK4819 has it (REG_7D's low 5 bits, 0.5 dB each; Ferrite's own values are the BK4829's, whose
/// field is wider): 8, the default, is what this radio has always sent (10, fagci's), and a step above it Ferrite's
/// 2.5 dB, up to the field's top. Below it there is little room: 0.5 dB a step down to 3, egzumer's lowest.
pub const MIC_REG: [u8; 12] = [3, 4, 5, 6, 7, 8, 9, 10, 15, 20, 25, 31];

/// The FM steps, as Ferrite's settings.rs has them (FM_STEPS).
pub const FM_STEP_LIST: [&str; 3] = ["50 kHz", "100 kHz", "200 kHz"];
/// And the sleep timer's times (SLEEP_TIMES).
pub const FM_SLEEP_LIST: [&str; 7] = ["Off", "15 min", "30 min", "45 min", "60 min", "90 min", "120 min"];

/// What a key-up's extras are (v0.39), for the radio side: the end tone (`tonegen::END_TONES` index; 0 none), tail
/// elimination sent and heard, its phase (0 55 Hz, 1-3 the CTCSS shifts), the DTMF timing, the microphone's gain (one of
/// [`MIC_REG`]), and the audio filters: REG_2B's transmit bits ([`TX_AF`]), the receive high-pass out where it may be.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TxExtras {
    pub end_tone: u8,
    pub tail_tx: bool,
    pub tail_rx: bool,
    pub tail_phase: u8,
    pub dtmf_ms: u16,
    pub dtmf_delay_ms: u16,
    pub mic: u8,
    pub tx_af: u16,
    pub rx_bass: bool,
}

/// BK-A's REG_2B, its audio filters, a bit set for each that is out (docs/HARDWARE.md): on transmit 2 the 300 Hz high-pass
/// and 0 the pre-emphasis; on receive 10 the 300 Hz high-pass and 8 the de-emphasis, which is always out for FM and NFM
/// (it clips voices).
pub const TX_AF: u16 = 1 << 2 | 1 << 0;
pub const FM_AF: u16 = 1 << 8;

/// SND-15, 0 8 8 8: REG_2B for a slot heard. `bass` takes the high-pass out, on FM and NFM, unless it is what keeps a tone or
/// a 55 Hz tail out of the speaker (Ferrite's rx_af). None for AM, which keeps its own.
pub fn rx_af(sl: &Slot, tail: bool, bass: bool) -> Option<u16> {
    (!matches!(sl.mode, 2 | 7)).then_some(if bass && sl.rx_tone == 0 && !tail { FM_AF | 1 << 10 } else { FM_AF })
}

/// Ferrite's regions in their stored order (settings.region: 1 + the index in `txplan::Region::ALL`; 0 not set).
pub const REGIONS: [&str; 12] = ["Not set", "US", "Canada", "UK", "Europe", "Australia", "New Zealand", "Japan", "Other", "China", "Latin America", "Philippines"];

/// v0.40: transmit through the A2 connector (HF, 18-32 MHz, through the HF gate; 800 MHz through the UHF PA), built
/// and OFF: there is no antenna on A2, and a key-up into nothing there risks the PA. Turning it on is this line and
/// a rebuild; its first key-ups are then Low for at most 10 s (TX_A2_FIRST), as 2 m's were (v0.37).
pub const TX_A2_ENABLED: bool = false;
/// While A2's transmit is new: Low power only, and the radio side's limit 10 s.
pub const TX_A2_FIRST: bool = true;

/// Whether `f` (10 Hz) goes out through A2: HF below 32 MHz, or 840-1300 MHz.
pub fn tx_a2(f: Freq10) -> bool {
    f < 3_200_000 || f >= 84_000_000
}

/// What the radio side read for a transmission from the RT-880's calibration (v0.36, a dry run: nothing keyed).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TxCal {
    /// 1 HF gates (18-32 MHz), 3 the VHF PA (32-260), 4 the UHF PA (260-660), 5 800 MHz (840-1300).
    pub route: u8,
    /// The calibration band and its 5 MHz point.
    pub band: u8,
    pub point: u8,
    /// The PA's drive code (REG_36 bits 15-10) for the slot's power level.
    pub code: u8,
    /// The deviation word (REG_40) and the TX filter word (REG_74).
    pub dev: u16,
    pub filter: u16,
    /// The antenna relay set to A2 for it.
    pub a2: bool,
}

pub enum Opts {
    List(&'static [&'static str]),
    Range(u8, u8),
}

impl Item {
    pub const fn name(self) -> &'static str {
        match self {
            Item::Squelch => "Squelch",
            Item::Power => "TX power",
            Item::Mode => "Mode",
            Item::Tones => "Tones",
            Item::Offset => "Offset",
            Item::Step => "Step",
            Item::Watch => "Watch",
            Item::BattSave => "Battery Save",
            Item::Resume => "Resume",
            Item::Priority => "Priority check",
            Item::Theme => "Theme",
            Item::Bright => "Brightness",
            Item::Beep => "Key beep",
            Item::AutoLock => "Auto lock",
            Item::Spare => "",
            Item::Tot => "Timeout",
            Item::BusyLock => "Busy lockout default",
            Item::DtmfId => "DTMF ID",
            Item::Region => "Region",
            Item::ExtendTx => "Extend TX",
            Item::EndTone => "End tone",
            Item::TailMode => "Tail removal",
            Item::TailPhase => "Phase",
            Item::DtmfMs => "Speed",
            Item::DtmfDelay => "Start delay",
            Item::ScopeBars => "Bars",
            Item::ScopeStep => "Step",
            Item::ScopeDwell => "Sweep speed",
            Item::ScopeTrig => "Trigger",
            Item::ScopeWf => "Waterfall row",
            Item::ScopeLine => "Trigger line",
            Item::Light => "Timeout",
            Item::Wake => "Wake on",
            Item::MenuTime => "Menu timeout",
            Item::MicGain => "Radio mic",
            Item::FmStep => "Step",
            Item::FmSleep => "Sleep timer",
            Item::Layout => "Layout",
            Item::Color => "Colour",
            Item::TxLight => "On transmit",
            Item::Dim => "Dim",
            Item::DimOff => "Dark after",
            Item::Clock => "Clock",
            Item::FmAgc => "AGC",
            Item::FmMonitor => "Radio monitor",
            Item::AirFreq => "Airband 8.33",
            Item::MeterDbm => "S-meter",
            Item::ChShows => "Channel shows",
            Item::CwId => "CW ID",
            Item::TxHpf => "TX high-pass",
            Item::Preemph => "Pre-emphasis",
            Item::RxHpf => "RX high-pass",
            Item::PowerOn => "Power-on",
            Item::BootScreen => "Boot screen",
            Item::Ssid => "SSID",
            Item::AprsMode => "APRS mode",
        }
    }

    pub const fn opts(self) -> Opts {
        match self {
            Item::Squelch => Opts::Range(0, 9),
            Item::Power => Opts::List(&POWER),
            Item::Mode => Opts::List(&MODES),
            Item::Tones => Opts::List(&TONES),
            Item::Offset => Opts::List(&OFFSETS),
            Item::Step => Opts::List(&STEPS),
            Item::Watch => Opts::List(&WATCH),
            Item::BattSave => Opts::List(&BATT_SAVE),
            Item::Resume => Opts::List(&RESUME),
            Item::Priority => Opts::List(&PRIORITY),
            Item::Beep | Item::Spare | Item::BusyLock | Item::TxLight | Item::Dim | Item::FmMonitor | Item::AprsMode => Opts::List(&OFF_ON),
            Item::Ssid => Opts::Range(0, 15),
            Item::Theme => Opts::List(&THEMES),
            Item::Bright => Opts::Range(1, 10),
            Item::AutoLock => Opts::List(&AUTO_LOCK),
            Item::Tot => Opts::List(&TOT),
            Item::DtmfId => Opts::List(&DTMF_ID),
            Item::Region => Opts::List(&REGIONS),
            Item::ExtendTx => Opts::List(&OFF_ON),
            Item::EndTone => Opts::List(&END_TONE_LIST),
            Item::TailMode => Opts::List(&TAIL_LIST),
            Item::TailPhase => Opts::List(&PHASE_LIST),
            Item::DtmfMs => Opts::List(&DTMF_MS_LIST),
            Item::DtmfDelay => Opts::List(&DTMF_DELAY_LIST),
            Item::ScopeBars => Opts::List(&SCOPE_BARS_LIST),
            Item::ScopeStep => Opts::List(&SCOPE_STEP_LIST),
            Item::ScopeDwell => Opts::List(&SCOPE_DWELL_LIST),
            Item::ScopeTrig => Opts::List(&SCOPE_TRIG_LIST),
            Item::ScopeWf => Opts::List(&OFF_ON),
            Item::ScopeLine => Opts::Range(0, 9),
            Item::Light => Opts::List(&LIGHT),
            Item::Wake => Opts::List(&WAKE),
            Item::MenuTime => Opts::List(&MENU_TIME),
            Item::MicGain => Opts::Range(1, MIC_REG.len() as u8),
            Item::FmStep => Opts::List(&FM_STEP_LIST),
            Item::FmSleep => Opts::List(&FM_SLEEP_LIST),
            Item::Layout => Opts::List(&LAYOUTS),
            Item::Color => Opts::List(&COLORS),
            Item::DimOff => Opts::List(&DIM_OFF),
            Item::FmAgc => Opts::Range(0, ferrite_app::settings::AGC_MAX),
            Item::AirFreq => Opts::List(&ferrite_app::settings::AIR_833),
            Item::MeterDbm => Opts::List(&["Bars", "dBm"]),
            Item::ChShows => Opts::List(&["Name", "Number", "Frequency"]),
            Item::Clock => Opts::List(&ferrite_app::settings::CLOCKS),
            Item::CwId => Opts::List(&CW_ID_LIST),
            Item::TxHpf | Item::Preemph | Item::RxHpf => Opts::List(&OFF_ON),
            Item::PowerOn => Opts::List(&["Off", "Callsign", "Text"]),
            Item::BootScreen => Opts::List(&ferrite_app::settings::BOOT_SCREENS),
        }
    }

    pub const fn help(self) -> &'static str {
        match self {
            Item::Squelch => "Audio opens above this level.",
            Item::Power => "Transmit power on this slot.",
            Item::Mode => "How this slot demodulates.",
            Item::Tones => "The tone sent with a transmission and waited for on receive.",
            Item::Offset => "Repeater shift. Split: MENU types the TX frequency.",
            Item::Step => "How far UP and DOWN tune.",
            Item::Watch => "Zones: every channel in the slots' zones.",
            Item::BattSave => "Sleep between checks to save the battery.",
            Item::Resume => "A stopped scan moves on this long after the signal goes. A zone's own rule counts first.",
            Item::Priority => "A scan looks at the zone's priority channels, in a call too (a short gap).",
            Item::Theme => "The colours of every screen.",
            Item::Bright => "Backlight brightness.",
            Item::Beep => "A beep on each key.",
            Item::AutoLock => "The keys lock after this long with none pressed.",
            Item::Spare => "",
            Item::Tot => "A transmission stops after this long.",
            Item::BusyLock => "Not while it is busy: the VFO and new channels.",
            Item::DtmfId => "Your DTMF ID at the start or end of a call.",
            Item::Region => "Transmit only in this region's amateur bands.",
            Item::ExtendTx => "On: any band the radio is calibrated for.",
            Item::EndTone => "Sent as you let go of PTT; a channel's own first.",
            Item::TailMode => "Cuts the squelch tail: 55 Hz or a phase shift.",
            Item::TailPhase => "The tail sent on CTCSS: 55 Hz, or a phase shift.",
            Item::DtmfMs => "Each DTMF tone, and each gap.",
            Item::DtmfDelay => "Keyed this long before the first digit.",
            Item::ScopeBars => "Points a sweep (1 on the scope).",
            Item::ScopeStep => "Between points (3 on the scope).",
            Item::ScopeDwell => "Time on each point: slower is steadier.",
            Item::ScopeTrig => "Over the line 3 sweeps: listen, or log it.",
            Item::ScopeWf => "A row a sweep under the bars.",
            Item::ScopeLine => "Hold 1-9 on the scope; 0 off.",
            Item::Light => "Dark after this long; a key then only wakes it.",
            Item::Wake => "What lights the screen again.",
            Item::MenuTime => "A menu left alone goes home.",
            Item::MicGain => "Higher is louder on air: 1-12. 8 is as it always was.",
            Item::FmStep => "Tuning step, and a seek's.",
            Item::FmSleep => "End the broadcast after a time.",
            Item::Layout => "What home shows.",
            Item::Color => "The Colour theme's colour.",
            Item::TxLight => "Light up while transmitting.",
            Item::Dim => "At the timeout the screen dims instead of going dark.",
            Item::DimOff => "How long dimmed before the screen goes dark.",
            Item::Clock => "12 or 24 h. Console sets the time.",
            Item::FmAgc => "0 automatic, or a fixed gain: 1 the most, 10 the least.",
            Item::FmMonitor => "A slot opening interrupts the broadcast.",
            Item::AirFreq => "8.33 kHz channels as 118.010, or as 118.00833.",
            Item::MeterDbm => "dBm: not checked on this radio, it can be 10 dB out.",
            Item::ChShows => "What home shows large for a channel.",
            Item::CwId => "Send your callsign in CW as you let go of PTT.",
            Item::TxHpf => "300 Hz cut on transmit. Off: more bass (not with a tone).",
            Item::Preemph => "Treble lift on transmit, as FM expects. Off: flatter.",
            Item::RxHpf => "Off: more bass. Not with a tone or RX tail removal.",
            Item::PowerOn => "Off, callsign or text.",
            Item::BootScreen => "Logo, or the owner card.",
            Item::Ssid => "0-15 after your callsign.",
            Item::AprsMode => "Slot C takes APRS messages, and sends yours.",
        }
    }

    pub const fn per_slot(self) -> bool {
        matches!(self, Item::Squelch | Item::Power | Item::Mode | Item::Tones | Item::Offset | Item::Step)
    }

    pub const fn default(self) -> u8 {
        match self {
            Item::Squelch => 4,
            Item::Resume => 4,
            Item::Priority => 2,
            Item::Step => 4,
            Item::Watch => 2,
            Item::BattSave => 1,
            Item::Bright => 7,
            Item::Beep | Item::TxHpf | Item::Preemph | Item::RxHpf | Item::PowerOn => 1,
            Item::Tot => 1,
            Item::DtmfMs => 2,
            Item::DtmfDelay => 2,
            Item::ScopeBars => 1,
            Item::ScopeStep => 4,
            Item::ScopeDwell => 4,
            Item::ScopeWf => 1,
            Item::Light => 5,
            Item::Wake => 1,
            Item::MenuTime => 3,
            Item::MicGain => 8,
            Item::FmStep => 1,
            Item::TxLight | Item::FmMonitor => 1,
            Item::Ssid => 7,
            _ => 0,
        }
    }
}

/// The radio-wide settings at their defaults (the per-slot ones live in the slots).
pub const fn defaults() -> [u8; ITEMS] {
    let mut v = [0u8; ITEMS];
    let mut i = 0;
    while i < ITEMS {
        v[i] = ALL[i].default();
        i += 1;
    }
    v
}

pub(crate) const ALL: [Item; ITEMS] = [
    Item::Squelch,
    Item::Power,
    Item::Mode,
    Item::Tones,
    Item::Offset,
    Item::Step,
    Item::Watch,
    Item::BattSave,
    Item::Resume,
    Item::Priority,
    Item::Theme,
    Item::Bright,
    Item::Beep,
    Item::AutoLock,
    Item::Spare,
    Item::Tot,
    Item::BusyLock,
    Item::DtmfId,
    Item::Region,
    Item::ExtendTx,
    Item::EndTone,
    Item::TailMode,
    Item::TailPhase,
    Item::DtmfMs,
    Item::DtmfDelay,
    Item::ScopeBars,
    Item::ScopeStep,
    Item::ScopeDwell,
    Item::ScopeTrig,
    Item::ScopeWf,
    Item::ScopeLine,
    Item::Light,
    Item::Wake,
    Item::MenuTime,
    Item::MicGain,
    Item::FmStep,
    Item::FmSleep,
    Item::Layout,
    Item::Ssid,
];

/// What the radio side reports each tick.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Live {
    /// The radio's own bootloader is the one this firmware was tried beside ([`crate::BOOTLOADER_CRC`]).
    pub known: bool,
    pub rssi: [i16; SLOTS],
    /// The slot's squelch open (receiving), as the radio side decides it (carrier, and the tone if it has one).
    pub rx: [bool; SLOTS],
    /// DTMF heard on the slot (DEC-6, Ferrite's dtmfrx): shown as its card's state word.
    pub dtmf: [ferrite_core::dtmfrx::Heard; SLOTS],
    /// A broadcast slot's RDS station name (PS), once all of it is in; 0s none.
    pub ps: [[u8; 8]; SLOTS],
    /// The radio text of the station playing (the active slot's), once all of it is in (0s none); whether it is in stereo,
    /// and its SNR in dB.
    pub rt: [u8; 64],
    pub stereo: bool,
    pub snr: u8,
    /// The last seek that ended by itself: its number (`fm::Ask`) and the station it landed on (10 kHz; 0 none).
    pub sought: (u8, u16),
    /// The SSB patch on its way into the SI4732 for the active slot, percent; 0 when it isn't.
    pub loading: u8,
    /// The scan's verdict (v0.31): (frequency, receive tone, a signal there) for the active slot, once the radio has
    /// listened there long enough; None while it settles.
    pub heard: Option<(Freq10, u16, bool)>,
    /// v0.60: the zone watch receiving: the slot, and the channel in its zone.
    pub zone_heard: Option<(u8, u16)>,
    /// The frequency counter's newest reading (v0.34): (frequency, dBm) the loop it came in.
    pub counted: Option<(Freq10, i16)>,
    /// v0.36: the transmission PTT asked for, as the calibration has it (None: not asked, or not calibrated there).
    pub tx_cal: Option<TxCal>,
    /// v0.37: 0 not transmitting, 1 on the air, 2 stopped or refused by the radio side (`tx_why` says why).
    pub tx_state: u8,
    pub tx_why: &'static str,
    /// v0.39: the dialler's last send, counted (a new count: a result), whether it went, and why not.
    pub dtmf_seq: u8,
    pub dtmf_ok: bool,
    pub dtmf_why: &'static str,
    /// v0.41: the band scope's sweep.
    pub scope: ScopeLive,
    /// v0.42: tone search's finding on the active slot (CHAN-3's tone word; 0 none yet).
    pub tone_found: u16,
    /// v0.44: the stack's high-water mark and its whole room, bytes (0: not measured: the simulator).
    pub stack_peak: u16,
    pub stack_room: u16,
    pub battery_pct: u8,
    /// v0.32: the battery in mV, and Ferrite's gauge's state: below the warning level, at the transmit cut-off, and
    /// still settling after power-up (SBAR-9.3: -- in place of the number).
    pub battery_mv: u16,
    pub battery_low: bool,
    pub battery_cutoff: bool,
    pub battery_settling: bool,
    /// Minutes since midnight, for a radio side with a clock of its own (the simulator); 0xFFFF none. The RT-880 has
    /// none: its time is what Console sets ([`crate::App::clock`]).
    pub minutes: u16,
    pub charging: bool,
    /// Somebody listens at the other end of the cable (Console's Listen, or a recorder): the receiver never rests.
    pub listening: bool,
}

impl Live {
    pub const fn new() -> Self {
        Live { known: true, rssi: [-127; SLOTS], rx: [false; SLOTS], dtmf: [ferrite_core::dtmfrx::Heard::NONE; SLOTS], ps: [[0; 8]; SLOTS], rt: [0; 64], stereo: false, snr: 0, sought: (0, 0), loading: 0, heard: None, zone_heard: None, counted: None, tx_cal: None, tx_state: 0, tx_why: "", dtmf_seq: 0, dtmf_ok: false, dtmf_why: "", scope: ScopeLive::new(), tone_found: 0, stack_peak: 0, stack_room: 0, battery_pct: 82, battery_mv: 0, battery_low: false, battery_cutoff: false, battery_settling: false, minutes: 0xFFFF, charging: false, listening: false }
    }
}

impl Default for Live {
    fn default() -> Self {
        Live::new()
    }
}

/// What the UI asks the radio side to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    Tune { slot: u8, f: Freq10, mode: u8 },
    Tx(bool),
    /// The transmitter off at once, with none of a release's own sounds (TONE-11: the time-out).
    TxCut,
    Dtmf(Buf<16>),
    Scan(bool),
    /// SND-3: the key beep (Ferrite's 1000 Hz for 30 ms).
    Beep,
    /// v0.39, TX-3: a key-up a person confirmed with a second PTT on an emergency frequency.
    TxEmergency,
    /// v0.39, DTMF-7, DTMF-11, TONE-13: while keyed, a key held sends its DTMF symbol (the byte), or 1 the 1750 Hz
    /// tone burst; 0 back to the microphone.
    Keyed(u8),
}

/// A demo channel: what the store starts with (Ferrite's mode id, tone word and offset).
pub struct Chan {
    pub name: &'static str,
    pub f: Freq10,
    pub mode: u8,
    pub tone: u16,
    pub offset: i32,
}

pub struct Zone {
    pub name: &'static str,
    pub chans: &'static [Chan],
}

const fn ch(name: &'static str, f: Freq10, mode: u8, tone: u16, offset: i32) -> Chan {
    Chan { name, f, mode, tone, offset }
}

/// The demo zones and channels, numbered in order from 0: the store's starting state.
pub const DEMO: [Zone; 6] = [
    Zone {
        name: "Simplex",
        chans: &[
            ch("2 m calling", 14_550_000, 0, 0, 0),
            ch("2 m simplex", 14_555_000, 0, 0, 0),
            ch("70 cm calling", 43_350_000, 0, 0, 0),
            ch("70 cm simplex", 43_345_000, 0, 0, 0),
        ],
    },
    Zone {
        name: "Repeaters",
        chans: &[
            ch("Club repeater", 14_570_000, 1, 885, -60_000),
            ch("Hill repeater", 14_566_250, 1, 770, -60_000),
            ch("Town repeater", 43_907_500, 1, 770, -900_000),
            ch("Coast repeater", 43_925_000, 1, 885, -900_000),
        ],
    },
    Zone {
        name: "Air",
        chans: &[ch("Tower", 11_870_000, 2, 0, 0), ch("Approach", 12_040_000, 2, 0, 0), ch("Guard", 12_150_000, 2, 0, 0)],
    },
    Zone {
        name: "Marine",
        chans: &[ch("Ch 16", 15_680_000, 0, 0, 0), ch("Ch 6", 15_630_000, 0, 0, 0), ch("Ch 67", 15_637_500, 0, 0, 0)],
    },
    Zone {
        name: "PMR446",
        chans: &[
            ch("PMR 1", 44_600_625, 1, 0, 0),
            ch("PMR 2", 44_601_875, 1, 0, 0),
            ch("PMR 3", 44_603_125, 1, 0, 0),
            ch("PMR 4", 44_604_375, 1, 0, 0),
            ch("PMR 5", 44_605_625, 1, 0, 0),
            ch("PMR 6", 44_606_875, 1, 0, 0),
            ch("PMR 7", 44_608_125, 1, 0, 0),
            ch("PMR 8", 44_609_375, 1, 0, 0),
        ],
    },
    Zone {
        name: "Broadcast",
        chans: &[ch("Local FM", 8_910_000, 6, 0, 0), ch("News", 9_350_000, 6, 0, 0), ch("Classic", 10_090_000, 6, 0, 0), ch("Talk", 9_850_000, 6, 0, 0)],
    },
];

pub fn band(f: Freq10) -> &'static str {
    match f / 100_000 {
        0..=29 => crate::hf::band_name(f),
        30..=49 => "VHF low",
        50..=53 => "6 m",
        54..=87 => "VHF low",
        88..=107 => "Broadcast",
        108..=136 => "Airband",
        144..=145 => "2 m",
        137..=173 => "VHF",
        174..=399 => "VHF high",
        430..=439 => "70 cm",
        400..=469 => "UHF",
        470..=1239 => "UHF high",
        _ => "23 cm",
    }
}

/// Whether slot `s` can tune `f`. On the RT-880 every slot is alike (v0.21, as nicFW): one VHF/UHF receiver
/// (BK-A, about 18-1300 MHz) and the SI4732 (LW to SW, FM broadcast) are shared by the slots, the receiver picked
/// by frequency, not by slot (Ferrite's RT-950 layout, slot C the broadcast chip, doesn't fit this radio).
pub fn in_range(_s: u8, f: Freq10) -> bool {
    (15_300..=130_000_000).contains(&f)
}

/// Whether BK-A receives (f, mode): FM, NFM, AM and NAM in its range.
pub fn bk_receives(f: Freq10, mode: u8) -> bool {
    ((1_800_000..=66_000_000).contains(&f) || (84_000_000..=130_000_000).contains(&f)) && matches!(mode, 0 | 1 | 2 | 7)
}

/// The SI4732's FM band.
const WFM_LO: Freq10 = 6_400_000;
const WFM_HI: Freq10 = 10_800_000;

/// Whether `f` in `mode` is heard by the SI4732: broadcast FM, and AM, USB, LSB and CW below 30 MHz (the last three
/// with its patch in: `App::ssb_patch`). It has no sub-tone detectors.
pub fn si_receives(f: Freq10, mode: u8) -> bool {
    mode == 6 && (WFM_LO..=WFM_HI).contains(&f) || matches!(mode, 2..=5 | 7) && (14_900..3_000_000).contains(&f)
}

/// Whether any slot of the RT-880 can tune `f` (a channel written from Console).
pub fn any_range(f: Freq10) -> bool {
    in_range(0, f) || in_range(2, f)
}

pub fn range_text(_s: u8) -> &'static str {
    "0.153 to 1300 MHz"
}
