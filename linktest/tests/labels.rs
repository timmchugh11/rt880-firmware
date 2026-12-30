//! The words the image has packed (rt880-app's labels.rs) are the ones they are written as: every setting's name and
//! choices against `Item::name` and `Item::opts`, a channel's own against Ferrite's lists, the modes by their ids.
use rt880_app::item_text;
use rt880_app::model::{mode_name, tone_text, Item, Opts, TONES, TONE_IDS};

const ITEMS: [Item; 106] = [
    Item::Squelch, Item::Power, Item::Mode, Item::Tones, Item::Offset, Item::Step, Item::Watch, Item::BattSave,
    Item::Resume, Item::Priority, Item::Theme, Item::Bright, Item::Beep, Item::AutoLock, Item::Spare, Item::Tot,
    Item::BusyLock, Item::DtmfId, Item::Region, Item::ExtendTx, Item::EndTone, Item::TailMode, Item::TailPhase,
    Item::DtmfMs, Item::DtmfDelay, Item::ScopeBars, Item::ScopeStep, Item::ScopeDwell, Item::ScopeTrig, Item::ScopeWf,
    Item::ScopeLine, Item::Light, Item::Wake, Item::MenuTime, Item::MicGain, Item::FmStep, Item::FmSleep, Item::Layout,
    Item::Ssid, Item::MsgSound, Item::Color, Item::TxLight, Item::Dim, Item::DimOff, Item::Clock, Item::FmAgc, Item::FmMonitor,
    Item::AirFreq, Item::MeterDbm, Item::ChShows, Item::CwId, Item::TxHpf, Item::Preemph, Item::RxHpf, Item::PowerOn,
    Item::BootScreen, Item::AprsMode, Item::Gps, Item::GpsRxTx, Item::ArrivalTone, Item::Popups, Item::CwRx, Item::Pocsag, Item::Named,
    Item::PauseTime, Item::ScanDown, Item::ScanTx, Item::ReturnTo, Item::LocalRange, Item::CoordFmt, Item::Units, Item::Symbol,
    Item::PosSource, Item::Ambiguity, Item::MicE, Item::Beacon, Item::AfterVoice, Item::Telemetry, Item::TextEvery, Item::AprsPath,
    Item::TxDelay, Item::Deviation, Item::MutePackets, Item::AutoReply, Item::ReplyDelay, Item::Retries, Item::Digi, Item::DigiAlias, Item::DigiWait, Item::Tz, Item::KeyLight, Item::Leds, Item::BeepVol, Item::AlertTones, Item::MsgVol,
    Item::PermitVol, Item::ToneLevel, Item::Sidetone, Item::PinMode, Item::ChanOnly, Item::Lpm,
    Item::LpmBelow, Item::AutoOff, Item::DtmfRx, Item::MsgCard, Item::PicTime,
];

fn value(it: Item, v: u8) -> String {
    String::from_utf8(item_text(it, v).1.as_bytes().to_vec()).unwrap()
}

#[test]
fn every_settings_name_and_choices() {
    let mut words = 0;
    for (k, it) in ITEMS.into_iter().enumerate() {
        assert_eq!(it as usize, k, "every one, in order");
        assert_eq!(item_text(it, 0).0, it.name());
        match it.opts() {
            Opts::List(l) => {
                for (v, s) in l.iter().enumerate() {
                    assert_eq!(value(it, v as u8), *s, "{it:?} {v}");
                    words += 1;
                }
                // (past the end: the last, as it always was)
                assert_eq!(value(it, l.len() as u8), l[l.len() - 1]);
                assert_eq!(value(it, 255), l[l.len() - 1]);
            }
            Opts::Range(lo, hi) => {
                for v in lo..=hi {
                    // (a time zone's as Ferrite writes it)
                    let mut tz = ferrite_ui_c::text::Buf::<16>::new();
                    ferrite_app_c::settings::tz_text(ferrite_app_c::settings::TIME_ZONES[v as usize % ferrite_app_c::settings::TIME_ZONES.len()], &mut tz);
                    let text = if it == Item::Tz { String::from_utf8(tz.as_bytes().to_vec()).unwrap() } else { v.to_string() };
                    assert_eq!(value(it, v), text, "{it:?}");
                }
            }
        }
    }
    assert_eq!(words, 493, "every word of every list");
}

/// Where Ferrite has a list of a setting's choices the words are its own, and the ones it writes for none.
#[test]
fn the_choices_are_ferrites_words() {
    use ferrite_app_c::settings as ferrite;
    use rt880_app::model::{DIM_OFF, LIGHT, MENU_TIME, OFFSETS, REGIONS, WAKE};
    assert_eq!(REGIONS[1..], ferrite::REGION_LIST);
    assert!(ferrite::WAKE_ON.iter().eq(WAKE), "{WAKE:?}");
    assert!(ferrite::MENU_TIMEOUT_NAMES.iter().eq(MENU_TIME), "{MENU_TIME:?}");
    assert_eq!((LIGHT[0], DIM_OFF[0], OFFSETS[0]), ("Never", "Never", "Simplex"));
}

/// The editor's tones are made from their numbers: Ferrite's 50, Off, and D 023N with its space, which the cards' has not.
#[test]
fn the_tones() {
    assert_eq!(TONES.len(), TONE_IDS.len());
    assert_eq!((TONES[0], TONES[51]), ("Off", "D 023N"));
    for (v, (t, id)) in TONES.iter().zip(TONE_IDS).enumerate() {
        assert_eq!(value(Item::Tones, v as u8), *t);
        assert_eq!(std::str::from_utf8(tone_text(id).as_bytes()).unwrap(), if v == 0 { "" } else if v == 51 { "D023N" } else { t });
    }
}

#[test]
fn the_modes() {
    for m in 0..=255u8 {
        assert_eq!(mode_name(m), ferrite_app_c::slot::MODES.get(m as usize).copied().unwrap_or("?"));
    }
}
