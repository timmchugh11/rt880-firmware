//! Console's records of what the store keeps in more.rs: the channels' positions (LINK-53), the range presets and their
//! skipped frequencies (LINK-58), in Ferrite's records, with Ferrite's checks and words. Reading them is in the program flash,
//! writing on the range presets' page ([`App::serve`]).
use crate::store::{le32, preset_load, Store, PRESET_CAP};
use crate::App;
use ferrite_app::data::Pos;
use ferrite_app::persist::Sink;
use ferrite_core::link::{what, Status, PRESET_SKIPS_MAX};

pub(crate) fn indexes(st: &Store, w: u8) -> Option<u16> {
    matches!(w, what::PRESET | what::PRESET_SKIPS).then(|| st.presets() as u16)
}

pub(crate) fn held(st: &Store, w: u8, i: u16) -> bool {
    match w {
        what::POSITION => st.position(i).is_some(),
        what::PRESET => i < st.presets() as u16,
        what::PRESET_SKIPS => st.skips(&mut |k, _| k as u16 == i),
        _ => false,
    }
}

pub(crate) fn record(st: &Store, w: u8, i: u16, win: &mut dyn Sink) -> Status {
    let there = held(st, w, i);
    match w {
        what::POSITION => {
            if let Some(p) = st.position(i) {
                win.put(&p.lat.to_le_bytes());
                win.put(&p.lon.to_le_bytes());
            }
        }
        what::PRESET => {
            if let Some(b) = st.preset_raw(i as u8) {
                win.put(&b);
            }
        }
        what::PRESET_SKIPS => {
            st.skips(&mut |k, f| {
                if k as u16 == i {
                    win.put(&f.to_le_bytes());
                }
                false
            });
        }
        _ => return Status::BadArg,
    }
    if there { Status::Ok } else { Status::NotFound }
}

pub(crate) type Refused = (Status, &'static str);

fn le(b: &[u8], i: usize) -> u32 {
    le32(b, 4 * i)
}

pub(crate) fn apply(app: &mut App, w: u8, idx: u16, rec: &[u8]) -> Result<(), Refused> {
    let invalid = |why| Err((Status::Invalid, why));
    let st = &mut app.store;
    let r = match w {
        what::POSITION if idx < crate::store::CH_CAP => {
            let pos = match rec.len() {
                0 => None,
                8 => {
                    let p = Pos { lat: le(rec, 0) as i32, lon: le(rec, 1) as i32 };
                    if p.lat.unsigned_abs() > 900_000_000 || p.lon.unsigned_abs() > 1_800_000_000 {
                        return invalid("position: latitude -90 to 90, longitude -180 to 180");
                    }
                    Some(p)
                }
                _ => return Err((Status::BadArg, "")),
            };
            if !st.has(idx) { Ok(()) } else { st.put_position(idx, pos) }
        }
        what::PRESET if idx <= st.presets() as u16 && idx < PRESET_CAP as u16 => {
            let Some(p) = preset_load(rec) else { return Err((Status::BadArg, "")) };
            if !p.name.as_bytes().iter().all(|c| (0x20..0x7F).contains(c)) {
                return invalid("name: printable ASCII only");
            }
            if p.resume > 12 {
                return invalid("resume out of range");
            }
            if p.start < 1_800_000 || p.end <= p.start || p.end > 130_000_000 {
                return invalid("start and end: 18 to 1300 MHz, end above start");
            }
            if p.step as usize >= ferrite_app::slot::STEPS.len() || !ferrite_app::slot::slot_mode_ok(p.mode) {
                return invalid("step or mode out of range");
            }
            st.put_preset(idx as u8, &p)
        }
        what::PRESET_SKIPS if idx < st.presets() as u16 => {
            let n = rec.len() / 4;
            if rec.len() % 4 != 0 {
                return Err((Status::BadArg, ""));
            }
            if n > PRESET_SKIPS_MAX {
                return invalid("48 skipped frequencies at most");
            }
            let Some(p) = st.preset(idx as u8) else { return Err((Status::NotFound, "")) };
            for j in 0..n {
                let f = le(rec, j);
                if f < p.start || f > p.end {
                    return invalid("skip: within the range's start and end");
                }
                if (0..j).any(|k| le(rec, k) == f) {
                    return invalid("skip: each frequency once");
                }
            }
            st.put_preset_skips(idx as u8, rec)
        }
        _ => return Err((Status::NotFound, "")),
    };
    app.full = true;
    r.map_err(|why| (Status::Invalid, why))
}
