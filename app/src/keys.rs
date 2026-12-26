//! The RT-880's keys (fagci rt880-fw `keyboard.h`): a 4 x 4 matrix, PTT on its own pin, SIDE1, SIDE2 and ALARM
//! on the ADC ladder. Unlike the RT-950 Pro that Ferrite is drawn for, there is no knob, no left/right, no SLOT,
//! no V/M and only one PTT.

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Digit(u8),
    Menu,
    Exit,
    Up,
    Down,
    Star,
    Hash,
    Ptt,
    Side1,
    Side2,
    Alarm,
    /// Ferrite's SLOT and V/M keys, as Console sends them (v0.31; the RT-880 has neither: EXIT and hold \* do their
    /// jobs on its own keys).
    Slot,
    VfoMem,
}

/// What a key did. The keypad driver (or the simulator) sends `Down` at once, `Repeat` while an arrow is held,
/// `Long` once after a hold, `Short` on a release before that, and `Up` on every release.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ev {
    Down(Key),
    Short(Key),
    Long(Key),
    Repeat(Key),
    Up(Key),
}

impl Ev {
    pub fn key(self) -> Key {
        match self {
            Ev::Down(k) | Ev::Short(k) | Ev::Long(k) | Ev::Repeat(k) | Ev::Up(k) => k,
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Ev::Down(_) => "down",
            Ev::Short(_) => "short press",
            Ev::Long(_) => "held",
            Ev::Repeat(_) => "repeat",
            Ev::Up(_) => "released",
        }
    }
}

/// How many keys `Key::index` numbers.
pub(crate) const KEYS: usize = 22;

impl Key {
    pub(crate) fn index(self) -> usize {
        match self {
            Key::Digit(d) => (d % 10) as usize,
            Key::Menu => 10,
            Key::Exit => 11,
            Key::Up => 12,
            Key::Down => 13,
            Key::Star => 14,
            Key::Hash => 15,
            Key::Ptt => 16,
            Key::Side1 => 17,
            Key::Side2 => 18,
            Key::Alarm => 19,
            Key::Slot => 20,
            Key::VfoMem => 21,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Key::Digit(d) => "0123456789".get((d % 10) as usize..(d % 10) as usize + 1).unwrap_or(""),
            Key::Menu => "MENU",
            Key::Exit => "EXIT",
            Key::Up => "UP",
            Key::Down => "DOWN",
            Key::Star => "*",
            Key::Hash => "#",
            Key::Ptt => "PTT",
            Key::Side1 => "SIDE1",
            Key::Side2 => "SIDE2",
            Key::Alarm => "ALARM",
            Key::Slot => "SLOT",
            Key::VfoMem => "V/M",
        }
    }
}
