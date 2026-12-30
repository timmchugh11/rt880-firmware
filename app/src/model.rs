//! The radio as the UI sees it: three slots, the settings and their choices, what the radio side reports and is
//! asked to do, and the demo channels the store starts with. Every slot is alike: one receiver (BK4819 A) is shared
//! between them, with the SI4732 for broadcast and HF. A slot holds Ferrite's own values (mode id, tone word, offset in 10 Hz), so a channel
//! Console writes shows as it is; the editors step through lists of common choices.
use crate::acfg;
use ferrite_app::aprs as up;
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
    /// And that one is walked in Local (0 2 5), not in its own zone. Not stored.
    pub local: bool,
    /// Of its record: its own step, by its place in Ferrite's `STEPS` (the low half), and [`APRS_MARK`]. Not stored.
    pub marks: u8,
}

/// [`Slot::marks`]: the channel's APRS mark (APRS-22).
pub const APRS_MARK: u8 = 0x80;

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

    /// VFO-23: off its channel with a copy of it, the channel's own step too, where its receiver has that.
    pub(crate) fn take_step(&mut self) {
        let s = STEP_OF[(self.marks & 15) as usize];
        if self.steps().contains(&s) {
            self.step = s;
        }
    }

    /// That step's place among its receiver's.
    pub(crate) fn step_place(&self) -> u8 {
        self.steps().iter().position(|&s| s == self.step_now()).unwrap_or(1) as u8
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
pub const OFFSETS: [&str; 12] = ["Simplex", "+600k", "-600k", "+1.6M", "-1.6M", "+5M", "-5M", "+7.6M", "-7.6M", "+9M", "-9M", "Split"];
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
/// Ferrite's steps (a channel's record has the place there) as places in these; 0xFF for one these haven't (50 Hz).
const STEP_OF: [u8; 16] = {
    let (mut of, mut i) = ([0xFF; 16], 0);
    while i < ferrite_app::slot::STEPS.len() {
        of[i] = place(&STEP_F, ferrite_app::slot::STEPS[i].0);
        i += 1;
    }
    of
};
/// And the other way, for a VFO saved as a channel (9 kHz, which Ferrite hasn't, as its 10 kHz).
pub(crate) const FERRITE_STEP: [u8; STEP_F.len()] = {
    let (mut of, mut i) = ([0; STEP_F.len()], 0);
    while i < STEP_F.len() {
        let (mut k, f) = (0, if STEP_F[i] == 900 { 1_000 } else { STEP_F[i] });
        while ferrite_app::slot::STEPS[k].0 != f {
            k += 1;
        }
        (of[i], i) = (k as u8, i + 1);
    }
    of
};
const fn place(l: &[u32], f: u32) -> u8 {
    let mut k = 0;
    while k < l.len() && l[k] != f {
        k += 1;
    }
    if k < l.len() { k as u8 } else { 0xFF }
}
const STEPS_BK: [u8; 9] = [0, 1, 2, 3, 9, 4, 5, 10, 6];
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
pub const LIGHT: [&str; 9] = ["Never", "5 s", "10 s", "15 s", "30 s", "1 min", "2 min", "5 min", "10 min"];
pub const DIM_OFF: [&str; 6] = ["Never", "1 min", "5 min", "15 min", "30 min", "1 h"];
pub const WAKE: [&str; 3] = ["Keys", "Keys and RX", "Keys, RX and TX"];
pub const MENU_TIME: [&str; 6] = ["Off", "10 s", "20 s", "30 s", "45 s", "60 s"];
/// Ferrite's (settings.rs UNITS).
pub const UNITS: [&str; 3] = ["Metric", "Imperial", "Nautical"];
/// Time-out as Ferrite stores it, in its 30 s steps. No longer than 3 min here (Ferrite's go to 10): what this radio's
/// transmitter has been held to, and what cuts it off if this doesn't (`TX_LIMIT_MS`) comes 5 s later.
pub const TOT_30S: [u8; 6] = [1, 2, 3, 4, 5, 6];
pub const TOT: [&str; 6] = ["30 s", "60 s", "90 s", "120 s", "150 s", "180 s"];
pub const TOT_S: [u32; 6] = [30, 60, 90, 120, 150, 180];
pub const DTMF_ID: [&str; 4] = ["Off", "Start", "End", "Both"];

/// A mode's name (Ferrite's list).
pub fn mode_name(m: u8) -> &'static str {
    /// Each id's place in `MODES`.
    static PLACE: [u8; 8] = {
        let (mut p, mut i) = ([0; 8], 0);
        while i < 8 {
            let m = MODE_IDS[i] as usize;
            assert!(crate::labels::same(MODES[i], ferrite_app::slot::MODES[m]));
            p[m] = i as u8;
            i += 1;
        }
        p
    };
    PLACE.get(m as usize).map_or("?", |&i| crate::labels::choice(Item::Mode, i))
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
    /// (appended) The SSID after the callsign in APRS (0 5 5 1, APRS-30), and a message's sound (0 7 5 5, APRS-6.1);
    /// Ferrite keeps them in another record.
    Ssid,
    MsgSound,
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
    /// Its Airband 8.33 (0 7 3 5, VFO-18.3).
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
    /// The GPS receiver (0 6 1), when it is off (0 6 8), and the beep at a waypoint (0 7 5 4), of Ferrite's settings.
    Gps,
    GpsRxTx,
    ArrivalTone,
    /// The decoders' (0 4 4 Popups, DEC-7; 0 4 6 CW decode, DEC-25).
    Popups,
    CwRx,
    /// Pager mode (0 4 2 2, DEC-20), and Named only (0 4 2 6, DEC-24.2).
    Pocsag,
    Named,
    /// Ferrite's Advanced of the scan (0 1 7): how long # pauses watch (WATCH-6), the scan's direction (SCAN-26), its inputs
    /// (SCAN-22) and where a stopped one returns (SCAN-6); and the Local zone's range (0 2 5, CHAN-34).
    PauseTime,
    ScanDown,
    ScanTx,
    ReturnTo,
    LocalRange,
    /// How positions, distances and heights are written (0 6 3, 0 6 4; GPS-15.5, GPS-16).
    CoordFmt,
    Units,
    /// APRS's own record (acfg.rs) from here on, but for PosSource and MutePackets, which are Ferrite's settings: MENU 0 5 5
    /// (APRS-31, APRS-47, APRS-51, APRS-52), 0 5 6 (APRS-10, APRS-27, APRS-50.1), 0 5 9 (APRS-26, APRS-48, APRS-49, APRS-2,
    /// APRS-57), and the messages' options (APRS-13.6).
    Symbol,
    PosSource,
    Ambiguity,
    MicE,
    Beacon,
    AfterVoice,
    Telemetry,
    TextEvery,
    AprsPath,
    TxDelay,
    Deviation,
    MutePackets,
    AutoReply,
    ReplyDelay,
    Retries,
    /// The digipeater (0 5 7; APRS-12, APRS-26).
    Digi,
    DigiAlias,
    DigiWait,
    /// The clock's offset from UTC (0 6 5).
    Tz,
    /// The key light (0 7 4 5), and what the LEDs show (0 7 6).
    KeyLight,
    Leds,
    /// The sounds (0 7 5): the beeps' volume, alert tones, a message's volume, talk permit's against the beeps'.
    BeepVol,
    AlertTones,
    MsgVol,
    PermitVol,
    /// How strong the sub-tone sent is (0 8 8 1), and the digits sent heard on the speaker (0 8 5 4).
    ToneLevel,
    Sidetone,
    /// When the PIN is asked for (0 9 3 1), and channel-only mode (0 9 3 2).
    PinMode,
    ChanOnly,
    /// Low Power Mode and the battery Auto turns it on below (0 7 7 2, 3), auto power off (0 7 8).
    Lpm,
    LpmBelow,
    AutoOff,
    /// DTMF decode (0 4 3, DEC-6), and a message to us on a card (0 4 8, APRS-6.7).
    DtmfRx,
    MsgCard,
    /// How long the boot picture shows (0 7 3 4, BOOT-20.3).
    PicTime,
}
pub const ITEMS: usize = 40;
/// How many settings there are, those past `ITEMS` too.
pub(crate) const COUNT: usize = Item::PicTime as usize + 1;

/// Ferrite's lists for them (settings.rs's KEYPAD_LIGHTS, LED_MODES, TIME_ZONES; permit.rs's volumes).
pub const KEY_LIGHTS: [&str; 4] = ["Off", "With screen", "On key press", "Always"];
pub const LEDS: [&str; 3] = ["Off", "RX and TX", "RX, TX, heartbeat"];
pub const PERMIT_VOLS: [&str; 11] = ["-5", "-4", "-3", "-2", "-1", "+0", "+1", "+2", "+3", "+4", "+5"];
use ferrite_app::settings::{Settings, TIME_ZONES};

/// Where Ferrite's settings record has a setting kept there as this radio's choices have it (a byte or a bool): the field's
/// place in it, and in the top bit that it counts from 1. 0: not so (the slots' own, or in other units: `App::to_set`).
pub(crate) static FIELD: [u16; COUNT] = {
    use core::mem::offset_of;
    let mut t = [0; COUNT];
    macro_rules! at {
        ($($it:ident $f:ident $($one:literal)?),* $(,)?) => {
            $(t[Item::$it as usize] = offset_of!(Settings, $f) as u16 $(| $one << 15)?;
            assert!(offset_of!(Settings, $f) != 0 && offset_of!(Settings, $f) < 1 << 15);)*
        };
    }
    at! {
        Theme theme, ExtendTx extend_tx, ScopeBars scope_bars, ScopeTrig scope_trig, ScopeWf scope_wf, ScopeLine scope_line,
        EndTone end_tone, TailMode tail_mode, TailPhase tail_phase, Bright brightness, Beep key_beep, BusyLock busy_default,
        Priority scan_prio, AutoLock auto_lock, Light backlight, Wake wake_on, MenuTime menu_timeout, MicGain mic_gain,
        FmStep fm_step, FmSleep fm_sleep, Layout layout, Color theme_color, TxLight tx_light, Dim dim, DimOff dim_off,
        GpsRxTx gps_rxtx, ArrivalTone arrival_tone, FmAgc fm_agc, FmMonitor fm_monitor, AirFreq air_freq, MeterDbm smeter_dbm, ChShows ch_display, CwId cw_id,
        TxHpf tx_hpf, Preemph preemph, RxHpf rx_hpf, PowerOn pon, BootScreen boot_card, CoordFmt coord_fmt, Units units, PosSource aprs_fixed, MutePackets aprs_mute,
        Popups popups, CwRx cw_rx, Named pocsag_named, Tz tz,
        KeyLight keypad_light, Leds leds, BeepVol beep_vol 1, AlertTones alert_tones, MsgVol msg_vol, PermitVol permit_vol,
        ToneLevel tone_level, Sidetone dtmf_sidetone, PinMode pin_mode, ChanOnly chan_only, Lpm lpm, AutoOff auto_off, DtmfRx dtmf_rx, MsgCard msg_card, PicTime picture_time,
        PauseTime pause_time, ScanDown scan_down, ScanTx scan_tx, ReturnTo scan_return_hit, LocalRange local,
    }
    t
};

/// What this radio starts with, and has for what an older firmware of ours left in Ferrite's record unused, where that isn't
/// Ferrite's own: the beeps as loud as they always were, nothing on that was not tried on it, but the red LED (HARDWARE.md).
pub const fn ours(mut s: Settings) -> Settings {
    s.beep_vol = 4;
    s.keypad_light = 0;
    s.leds = 1;
    s.dtmf_sidetone = false;
    s.lpm = 0;
    s.tx_timeout = 2; // (1 min)
    s
}
/// The fields this radio ignored before v0.90, as it starts with them.
pub(crate) fn unused(s: &mut Settings) {
    let f = &FRESH;
    (s.beep_vol, s.alert_tones, s.msg_vol, s.permit_on, s.permit_hz, s.permit_ms, s.permit_vol) = (f.beep_vol, f.alert_tones, f.msg_vol, f.permit_on, f.permit_hz, f.permit_ms, f.permit_vol);
    (s.keypad_light, s.leds, s.tone_level, s.dtmf_sidetone, s.pin_mode, s.chan_only) = (f.keypad_light, f.leds, f.tone_level, f.dtmf_sidetone, 0, false);
    (s.lpm, s.lpm_below, s.auto_off) = (f.lpm, f.lpm_below, f.auto_off);
    (s.gps, s.gps_rxtx, s.arrival, s.arrival_tone, s.clock_gps) = (f.gps, f.gps_rxtx, f.arrival, f.arrival_tone, f.clock_gps);
    (s.popups, s.cw_rx, s.pocsag_on, s.pocsag_named, s.pocsag_freq, s.pocsag_cap) = (f.popups, f.cw_rx, false, false, f.pocsag_freq, f.pocsag_cap);
    (s.pause_time, s.scan_down, s.scan_tx, s.scan_return_hit, s.local) = (f.pause_time, f.scan_down, f.scan_tx, f.scan_return_hit, f.local);
}
/// And before v0.97: DTMF was always decoded, and a message on home always had its card; and the time-out counted was the
/// values' own `tot`, one of four.
pub(crate) fn before_97(s: &mut Settings, tot: u8) {
    (s.dtmf_rx, s.msg_card, s.tx_timeout) = (true, true, *[1, 2, 4, 6].get(tot as usize).unwrap_or(&FRESH.tx_timeout));
}
/// The settings of a radio that has none.
pub const FRESH: Settings = ours(Settings::DEFAULT);

/// Ferrite's CTCSS tones (0.1 Hz) and DCS codes, for the radio side's tone search.
pub use ferrite_app::slot::{CTCSS, DCS};

/// The scope's bars a sweep at most (Ferrite's SCOPE_BARS).
pub const SCOPE_BARS: usize = 240;
/// The scope's steps (10 Hz), 5 kHz and up (SCOPE-9), and its speeds: the dwell a point in 0.1 ms (Ferrite's 0 3 1 3;
/// 10 ms stock's).
pub const SCOPE_STEP_LIST: [&str; 8] = ["5 kHz", "6.25 kHz", "8.33 kHz", "12.5 kHz", "25 kHz", "100 kHz", "10 kHz", "50 kHz"];
pub const SCOPE_STEPS: [u32; 8] = [500, 625, 833, 1250, 2500, 10_000, 1_000, 5_000];
/// Their places in Ferrite's list of steps, as its settings record has the scope's.
pub const SCOPE_STEP_SET: [u8; 8] = [6, 7, 8, 10, 11, 13, 9, 12];
/// And the order they are chosen in, the smallest first (a setting is stored as its place in the lists above, so new ones
/// go at their end).
pub(crate) const SCOPE_STEP_ORDER: [u8; 8] = [0, 1, 2, 6, 3, 4, 7, 5];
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
/// Ferrite's steps (0 8 5 3, 0 8 5 5): 10 ms, and 50 ms kept in units of 10.
pub const DTMF_MS_LIST: [&str; 16] = ["50 ms", "60 ms", "70 ms", "80 ms", "90 ms", "100 ms", "110 ms", "120 ms", "130 ms", "140 ms", "150 ms", "160 ms", "170 ms", "180 ms", "190 ms", "200 ms"];
pub const DTMF_MS: [u8; 16] = [50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160, 170, 180, 190, 200];
pub const DTMF_DELAY_LIST: [&str; 21] = [
    "0 ms", "50 ms", "100 ms", "150 ms", "200 ms", "250 ms", "300 ms", "350 ms", "400 ms", "450 ms", "500 ms",
    "550 ms", "600 ms", "650 ms", "700 ms", "750 ms", "800 ms", "850 ms", "900 ms", "950 ms", "1000 ms",
];
pub const DTMF_DELAY: [u8; 21] = [0, 5, 10, 15, 20, 25, 30, 35, 40, 45, 50, 55, 60, 65, 70, 75, 80, 85, 90, 95, 100];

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
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
    /// The sub-tone's strength (0 8 8 1): 0 low, 1 normal, 2 high ([`SUB_GAIN`]).
    pub sub: u8,
    /// The digits sent are heard (0 8 5 4), talk permit plays first (0 7 5 7), the red LED shows it (0 7 6).
    pub sidetone: bool,
    pub permit: bool,
    pub led: bool,
}

impl Default for TxExtras {
    /// Nothing added, and a sub-tone as strong as it always was (a derived one would be the weak one).
    fn default() -> TxExtras {
        TxExtras { end_tone: 0, tail_tx: false, tail_rx: false, tail_phase: 0, dtmf_ms: 0, dtmf_delay_ms: 0, mic: 0, tx_af: 0, rx_bass: false, sub: 1, sidetone: false, permit: false, led: false }
    }
}

/// REG_51's gain for a CTCSS tone and for a DCS code sent, for Subtone level's Low, Normal and High. Normal is what this
/// radio always sent; measured there (NFM): CTCSS 398 Hz of deviation, DCS 226 (docs/VALIDATION.md). The deviation follows the gain,
/// so High is worked out as about 500 and 340 Hz, Low as 280 and 160.
pub const SUB_GAIN: [(u16, u16); 3] = [(52, 36), (74, 51), (93, 76)];

/// BK-A's REG_2B, its audio filters, a bit set for each that is out (docs/HARDWARE.md): on transmit 2 the 300 Hz high-pass
/// and 0 the pre-emphasis; on receive 10 the 300 Hz high-pass and 8 the de-emphasis, which is always out for FM and NFM
/// (it clips voices).
pub const TX_AF: u16 = 1 << 2 | 1 << 0;
pub const FM_AF: u16 = 1 << 8;
/// AM's.
pub const AM_AF: u16 = 1 << 10;
/// The pagers', while the decoder has the audio and no longer: the high-pass and the de-emphasis out (Ferrite's AM). The 3 kHz
/// low-pass, bit 9, makes no difference to them (docs/DECODERS.md).
pub const FLAT_AF: u16 = AM_AF | FM_AF;
/// ACARS's, the same way: only the de-emphasis out (docs/DECODERS.md: with it in, as AM has it, hardly a frame is read).
pub const ACARS_AF: u16 = FM_AF;

/// SND-15, 0 8 8 8: REG_2B for a slot heard. `bass` takes the high-pass out, on FM and NFM, unless it is what keeps a tone or
/// a 55 Hz tail out of the speaker (Ferrite's rx_af). None for AM, which keeps its own.
pub fn rx_af(sl: &Slot, tail: bool, bass: bool) -> Option<u16> {
    (!matches!(sl.mode, 2 | 7)).then_some(if bass && sl.rx_tone == 0 && !tail { FM_AF | 1 << 10 } else { FM_AF })
}

/// Ferrite's regions in their stored order (settings.region: 1 + the index in `txplan::Region::ALL`; 0 not set).
pub const REGIONS: [&str; 12] = ["Not set", "United States", "Canada", "United Kingdom", "Europe", "Australia", "New Zealand", "Japan", "Other", "China", "Latin America", "Philippines"];

/// v0.40: transmit through the A2 connector (HF, 18-32 MHz, through the HF gate; 800 MHz through the UHF PA), built
/// and OFF: there is no antenna on A2, and a key-up into nothing there risks the PA. Turning it on is this line and
/// a rebuild; its first key-ups are then Low for at most 10 s (TX_A2_FIRST), as 2 m's were (v0.37).
pub const TX_A2_ENABLED: bool = false;
/// A satellite's uplink by PTT, on its corrected frequency: off until it has been tried on the radio.
pub const SAT_TX_ENABLED: bool = false;
/// While A2's transmit is new: Low power only, and the radio side's limit 10 s.
pub const TX_A2_FIRST: bool = true;

/// The crossband repeater (MENU 0 3 4): BK-B transmitting on one band while BK-A receives on the other. Built and OFF: stock
/// does it and the schematic agrees, but nothing of it has been measured on this radio, and BK-B has never been keyed by this
/// firmware (docs/CROSSBAND.md, with the bench test that comes first). False, nothing that writes to BK-B but its sleep is
/// in the radio's image.
pub const XB_TX_ENABLED: bool = false;
/// While it is new: Low power only, and the radio side's limit 10 s a pass.
pub const XB_TX_FIRST: bool = true;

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
            Item::Gps => "GPS",
            Item::GpsRxTx => "GPS off during",
            Item::ArrivalTone => "Arrival tone",
            Item::Popups => "Popups",
            Item::CwRx => "CW decode",
            Item::Pocsag => "Decode",
            Item::Named => "Named only",
            Item::PauseTime => "Pause time",
            Item::ScanDown => "Direction",
            Item::ScanTx => "Scan inputs",
            Item::ReturnTo => "Return to",
            Item::LocalRange => "Local zone",
            Item::CoordFmt => "Coordinates",
            Item::Units => "Units",
            Item::Symbol => "Symbol",
            Item::PosSource => "Position source",
            Item::Ambiguity => "Ambiguity",
            Item::MicE => "Mic-E",
            Item::Beacon => "Mode",
            Item::AfterVoice => "After voice TX",
            Item::Telemetry => "Telemetry",
            Item::TextEvery => "Text rate",
            Item::AprsPath => "Path",
            Item::TxDelay => "TX delay",
            Item::Deviation => "Deviation",
            Item::MutePackets => "Mute speaker",
            Item::AutoReply => "Auto reply",
            Item::Digi => "Digipeat",
            Item::DigiAlias => "Aliases",
            Item::DigiWait => "Wait",
            Item::ReplyDelay => "Delay",
            Item::Retries => "Message retries",
            Item::Tz => "Time zone",
            Item::KeyLight => "Key light",
            Item::Leds => "LEDs",
            Item::BeepVol => "Beep volume",
            Item::AlertTones => "Alert tones",
            Item::MsgSound => "Message sound",
            Item::MsgVol => "Message volume",
            Item::PermitVol => "Permit volume",
            Item::ToneLevel => "Subtone level",
            Item::Sidetone => "Sidetone",
            Item::PinMode => "PIN lock",
            Item::ChanOnly => "Channel-only mode",
            Item::Lpm => "Low Power Mode",
            Item::LpmBelow => "Auto below",
            Item::AutoOff => "Auto power off",
            Item::DtmfRx => "DTMF decode",
            Item::MsgCard => "Message card",
            Item::PicTime => "Picture time",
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
            Item::Beep | Item::Spare | Item::BusyLock | Item::TxLight | Item::Dim | Item::FmMonitor | Item::Popups | Item::CwRx | Item::Pocsag | Item::Named | Item::ScanTx | Item::AlertTones | Item::Sidetone | Item::ChanOnly | Item::DtmfRx | Item::MsgCard => Opts::List(&OFF_ON),
            Item::PauseTime => Opts::List(&["30 s", "1 min", "5 min"]),
            Item::ScanDown => Opts::List(&["Up", "Down"]),
            Item::ReturnTo => Opts::List(&["Start", "Last hit"]),
            Item::LocalRange => Opts::List(&["Off", "10 km", "20 km", "30 km", "50 km", "80 km"]),
            Item::AprsMode => Opts::List(&["Off", "On", "KISS"]),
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
            Item::Clock => Opts::List(&["24 h", "12 h", "24 h, GPS", "12 h, GPS"]),
            Item::CwId => Opts::List(&CW_ID_LIST),
            Item::TxHpf | Item::Preemph | Item::RxHpf => Opts::List(&OFF_ON),
            Item::PowerOn => Opts::List(&["Off", "Callsign", "Text"]),
            Item::BootScreen => Opts::List(&["Logo", "Owner card", "Picture"]),
            Item::Gps => Opts::List(&["Off", "Auto", "On"]),
            Item::GpsRxTx => Opts::List(&["Never", "Receive", "Transmit", "Both"]),
            Item::ArrivalTone => Opts::List(&OFF_ON),
            Item::CoordFmt => Opts::List(&ferrite_app::settings::COORD_FORMATS),
            Item::Units => Opts::List(&UNITS),
            Item::Symbol => Opts::List(&acfg::SYMBOLS),
            Item::PosSource => Opts::List(&acfg::SOURCES),
            Item::PicTime => Opts::List(&["2.5 s", "5 s", "10 s"]),
            Item::Ambiguity => Opts::List(&up::AMBIGUITY_NAMES),
            Item::MicE => Opts::List(&up::MIC_E_NAMES),
            Item::Beacon => Opts::List(&acfg::BEACONS),
            Item::TextEvery => Opts::List(&up::TEXT_EVERY),
            Item::AprsPath => Opts::List(&acfg::PATHS),
            Item::TxDelay => Opts::List(&acfg::TX_DELAYS),
            Item::Deviation => Opts::List(&up::TX_LEVELS),
            Item::AfterVoice | Item::Telemetry | Item::MutePackets | Item::AutoReply | Item::Digi => Opts::List(&OFF_ON),
            Item::DigiAlias => Opts::List(&up::DIGI_ALIASES),
            Item::DigiWait => Opts::List(&acfg::DIGI_WAITS),
            Item::ReplyDelay => Opts::List(&up::REPLY_DELAY_NAMES),
            Item::Retries => Opts::Range(0, up::RETRIES_DEFAULT),
            Item::Tz => Opts::Range(0, TIME_ZONES.len() as u8 - 1),
            Item::KeyLight => Opts::List(&KEY_LIGHTS),
            Item::Leds => Opts::List(&LEDS),
            Item::BeepVol | Item::MsgVol => Opts::List(&["Low", "Mid", "High", "Max"]),
            Item::MsgSound => Opts::List(&ferrite_core::tonegen::CHIME_NAMES),
            Item::PermitVol => Opts::List(&PERMIT_VOLS),
            Item::ToneLevel => Opts::List(&["Low", "Normal", "High"]),
            Item::PinMode => Opts::List(&["Off", "At power on", "Power on + unlock"]),
            Item::Lpm => Opts::List(&ferrite_app::settings::LPM_MODES),
            Item::LpmBelow => Opts::List(&["10 %", "20 %", "30 %", "40 %"]),
            Item::AutoOff => Opts::List(&["Off", "30 min", "1 h", "2 h", "4 h"]),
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
            Item::Clock => "12 or 24 h. # sets date and time; so does Console.",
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
            Item::BootScreen => "Logo, the owner card, or your picture: Console sends one.",
            Item::Ssid => "0-15 after your callsign.",
            Item::Gps => "Off, Auto (when something needs it) or On.",
            Item::GpsRxTx => "Turn the GPS off while receiving, transmitting or both.",
            Item::ArrivalTone => "Beep on reaching the waypoint you go to.",
            Item::PauseTime => "# on home pauses watch this long.",
            Item::ScanDown => "Scan up or down.",
            Item::ScanTx => "Also a channel's TX frequency.",
            Item::ReturnTo => "Where a stopped scan returns.",
            Item::LocalRange => "The channels within this range, nearest first. Needs a position (0 6 9).",
            Item::AprsMode => "Slot C on APRS. KISS: an app on the cable.",
            Item::CoordFmt => "Decimal, DDM, DMS or grid square.",
            Item::Units => "Distance, altitude and speed units.",
            Item::Symbol => "Your map symbol.",
            Item::PosSource => "GPS, or always the fixed position.",
            Item::Ambiguity => "Digits dropped from your position.",
            Item::MicE => "Short beacons with a status.",
            Item::Beacon => "By itself, or Manual: only by Beacon now.",
            Item::AfterVoice => "Beacon after you talk.",
            Item::Telemetry => "The battery's voltage after the comment.",
            Item::TextEvery => "How often timed beacons carry your comment.",
            Item::AprsPath => "The digipeater path; most use WIDE1-1,WIDE2-1.",
            Item::TxDelay => "Carrier before data.",
            Item::Deviation => "How wide your packets swing.",
            Item::MutePackets => "Mute packets on the speaker.",
            Item::AutoReply => "One each, then none for 30 min.",
            Item::Digi => "Relay others' packets.",
            Item::DigiAlias => "WIDE1-1, and your call if chosen.",
            Item::DigiWait => "Delay before relaying, 0-5 s.",
            Item::ReplyDelay => "How long before the reply is sent.",
            Item::Retries => "Tries after the first while no ack comes.",
            Item::Popups => "A 3 s toast for each decode.",
            Item::CwRx => "A repeater's Morse ID, on the slot's card. Uses more battery.",
            Item::Pocsag => "Pager mode: takes slot C from APRS.",
            Item::Named => "Only pages from capcodes with a name.",
            Item::Tz => "The clock's offset from UTC.",
            Item::KeyLight => "Not tried on this radio yet. Off while transmitting.",
            Item::Leds => "Green receives, red transmits. Heartbeat: a flash while the screen is dark.",
            Item::BeepVol => "Low, mid, high or max: as it always was.",
            Item::AlertTones => "Tones for alerts.",
            Item::MsgSound => "Sound for a message to you.",
            Item::MsgVol => "How loud the message sound is.",
            Item::PermitVol => "Talk permit louder or quieter than Beep volume.",
            Item::ToneLevel => "CTCSS/DCS strength: raise for a deaf repeater.",
            Item::Sidetone => "Hear the digits you send. Not tried on this radio yet.",
            Item::PinMode => "Ask for the PIN at power on, or unlock too.",
            Item::ChanOnly => "Hide VFO and editing. Hold # leaves it.",
            Item::Lpm => "One VFO, everything else off. SIDE1+SIDE2 hold: leave.",
            Item::LpmBelow => "Auto turns it on below this battery.",
            Item::AutoOff => "Nothing heard or pressed this long: off until a key.",
            Item::DtmfRx => "DTMF digits heard, on the slot's card.",
            Item::MsgCard => "APRS messages to you: a card over home, or a 3 s toast.",
            Item::PicTime => "How long your picture shows; any key ends it.",
        }
    }

    pub const fn per_slot(self) -> bool {
        matches!(self, Item::Squelch | Item::Power | Item::Mode | Item::Tones | Item::Offset | Item::Step)
    }

    /// The settings that do more on the way through their choices than EXIT puts back: APRS mode, KISS and the pager end one another
    /// (slot C is one's at a time) and drop what waits to be sent, the watch has hold 4's memory, Low Power Mode comes on, a GPS
    /// receiver switched off loses its fix. (And the PIN's two: nothing here is off without it.)
    pub(crate) const fn at_menu(self) -> bool {
        matches!(self, Item::PinMode | Item::ChanOnly | Item::AprsMode | Item::Pocsag | Item::Watch | Item::Lpm | Item::LpmBelow | Item::Gps)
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
            Item::DtmfMs => 5,
            Item::DtmfDelay => 6,
            Item::ScopeBars => 1,
            Item::ScopeStep => 4,
            Item::ScopeDwell => 4,
            Item::ScopeWf => 1,
            Item::Light => 5,
            Item::Wake => 1,
            Item::MenuTime => 3,
            Item::MicGain => 8,
            Item::FmStep => 1,
            Item::TxLight | Item::FmMonitor | Item::Popups | Item::AlertTones | Item::Leds | Item::ToneLevel | Item::LpmBelow | Item::DtmfRx | Item::MsgCard => 1,
            Item::Ssid => 7,
            Item::Gps | Item::ArrivalTone | Item::PauseTime | Item::ReturnTo => 1,
            Item::LocalRange => 4,
            Item::AprsPath | Item::TxDelay => 2,
            Item::Deviation | Item::MutePackets => 1,
            Item::Retries => up::RETRIES_DEFAULT,
            Item::Tz => ferrite_app::settings::TZ_DEFAULT,
            Item::BeepVol | Item::MsgVol | Item::MsgSound => 3,
            Item::PermitVol => 5,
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
    Item::MsgSound,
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
    /// Another of the sounds ([`crate::sounds`]).
    Sound(u8),
    /// The radio started again (after the reset, 0 9 7 2).
    Restart,
    /// Everything off until a key (auto power off, 0 7 8), then started again.
    Off,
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

/// What no receiver takes above 18 MHz: past it, to its other end.
const GAP: (Freq10, Freq10) = (66_000_000, 84_000_000);

/// `f` reached by a step up or down: out of 660-840 MHz, where nothing is heard, to its far end (VFO-21, ferrite's over_gap).
pub(crate) fn over_gap(f: Freq10, up: bool) -> Freq10 {
    if f > GAP.0 && f < GAP.1 { if up { GAP.1 } else { GAP.0 } } else { f }
}

/// Whether BK-A receives (f, mode): FM, NFM, AM and NAM in its range.
pub fn bk_receives(f: Freq10, mode: u8) -> bool {
    ((1_800_000..=GAP.0).contains(&f) || (GAP.1..=130_000_000).contains(&f)) && matches!(mode, 0 | 1 | 2 | 7)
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

/// SIDE1 (bit 0), SIDE2 (bit 1) and ALARM (bit 2) by the reading of their resistor ladder (12 bits; docs/HARDWARE.md): each key puts
/// its own resistor to ground under one 10 k pull-up, 15 k, 4.7 k and 27 k, so SIDE1 and SIDE2 together (Low Power Mode's way out)
/// read 1079, clear of all else: SIDE2 with ALARM is 1171, all three 983, each taken for SIDE2 alone.
pub const fn side_keys(adc: u16) -> u32 {
    match adc {
        1030..=1124 => 0b011,
        700..=1999 => 0b010,  // SIDE2 (1307 on the radio tried)
        2000..=2700 => 0b001, // SIDE1 (2453)
        2701..=3500 => 0b100, // ALARM (2988); at rest about 4087
        _ => 0,
    }
}
