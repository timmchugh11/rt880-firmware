//! What the radio says with a tone (MENU 0 7 5), by Ferrite's rules, notes and volumes (its tonegen.rs, permit.rs): the key
//! beep, the refusal beep (SND-4), the alert tone (SND-6), a message's sound (APRS-6.1) and talk permit (TONE-21). The radio
//! side plays them on the speaker's own tone line, which goes nowhere near the transmitter's audio, and never while it is
//! keyed; talk permit alone sounds while it is, and then with the microphone off.
//!
//! **Volume.** Ferrite's levels are its DAC's: 11 the most, about 6 dB each. The RT-880's tone line is a pin, so its tone is a
//! square wave, and a quieter one has narrower pulses ([PULSE]). How loud each is was not heard on the radio yet: Max is what
//! the key beep always was, and what a radio starts with.
use crate::model::Item;
use crate::{App, Cmd};
use ferrite_core::permit;
use ferrite_core::tonegen::{beep_level, CHIMES, CHIME_PACKET, PACKET, PACKET_REPEAT};

/// The sounds, for [`Cmd::Sound`] and [`App::sound`].
pub const KEY: u8 = 0;
pub const REFUSED: u8 = 1;
pub const ALERT: u8 = 2;
pub const MESSAGE: u8 = 3;
pub const PERMIT: u8 = 4;

/// The first three, one note each: Hz, ms.
const ONE: [(u16, u16); 3] = [(1000, 30), (440, 80), (1050, 500)];

/// A pulse's part of the tone's period, thousandths, for Ferrite's levels 1 to 11.
pub const PULSE: [u16; 12] = [0, 3, 4, 6, 8, 12, 19, 32, 55, 100, 200, 500];

impl App {
    /// The `i`th note of a sound: Hz (0 a silence), how long (us), its pulse. None: it has ended.
    #[inline(never)]
    pub fn sound(&self, s: u8, i: usize) -> Option<(u16, u32, u16)> {
        let set = &self.set;
        let mut level = beep_level(set.beep_vol);
        let (hz, us) = match s {
            MESSAGE => {
                level = set.msg_level();
                let kind = self.vals[Item::MsgSound as usize];
                if kind == CHIME_PACKET {
                    // (its notes are bits of 1200 baud)
                    let &(hz, bits) = PACKET.get(i % PACKET.len()).filter(|_| i < PACKET.len() * PACKET_REPEAT as usize)?;
                    (hz, bits as u32 * 10_000 / 12)
                } else {
                    let &(hz, ms) = CHIMES.get(kind as usize)?.get(i)?;
                    (hz, ms as u32 * 1000)
                }
            }
            // (Ferrite's permit::steps and level)
            PERMIT => {
                level = (level as i32 + set.permit_steps() as i32).clamp(1, 11) as u8;
                let (mut left, mut ms) = (permit::MAX_MS, 0);
                for &m in set.permit_ms.get(..=i)? {
                    ms = m.min(left);
                    if ms == 0 {
                        return None;
                    }
                    left -= ms;
                }
                (permit::pitch(set.permit_hz[i]), ms as u32 * 1000)
            }
            _ if i != 0 => return None,
            _ => {
                let (hz, ms) = ONE[s as usize % 3];
                (hz, ms as u32 * 1000)
            }
        };
        Some((hz, us, PULSE[level as usize % 12]))
    }

    /// SND-6: the alert tone, unless alert tones are off (0 7 5 3).
    pub(crate) fn alert_tone(&mut self) {
        if self.set.alert_tones {
            self.push(Cmd::Sound(ALERT));
        }
    }

    /// TONE-21: talk permit's tones at a key-up by PTT.
    pub fn permit(&self) -> bool {
        self.set.permit_on && !crate::DRY
    }
}
