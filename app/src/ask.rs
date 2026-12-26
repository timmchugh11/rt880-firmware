//! The questions other stations' programs ask over APRS, and our answers (Ferrite's APRS-33 and APRS-35). To us, in a message:
//! `?APRSP` where we are, `?APRSS` what we are, `?APRSD` whom we heard direct, `?APRSH CALL` whether we heard that station, `?APRST` the
//! way the question came, `?VER` the version. To everyone: `?APRS?`, where we are, perhaps only for those near a place. They are answered
//! with automatic beacons on (0 5 6 1), and go where those do, 30 s from anything else automatic ([App::packet_due]).
use crate::aprs::{call_of, fresh, message, Ask, Foot, What, TEXT, TOCALL};
use crate::{heard, App};
use ferrite_app::aprs_live::uaprs::ax25::{Frame, Tnc2};
use ferrite_app::data::AGO_UNKNOWN;
use ferrite_core::liveview::{fnv, FNV0};
use ferrite_ui::text::Buf;

/// One to everyone is answered once in this long, 5 s after it at the soonest and up to 55 s later.
const GAP_S: u32 = 300;
const WAIT_S: u32 = 5;
const SPREAD_S: u32 = 56;

/// Beacons go by themselves, and there is what they go by: Smart ones send nothing without a GPS receiver, and then nothing is answered either
/// (with the fixed position, which no beacon would have sent).
fn on(app: &App) -> bool {
    app.acfg.beacons_on() && (app.gps.seen || !app.acfg.smart())
}

/// A question heard (`frame`): its answer, kept until it may go. Or the answer whose time has come, into `out` as a beacon is made; 0: our
/// position, which the beacons' page makes.
#[inline(never)]
pub(crate) fn job(app: &mut App, frame: &[u8], out: &mut [u8]) -> Option<usize> {
    if frame.is_empty() {
        return answer(app, out);
    }
    let f = Frame::parse(frame)?;
    match f.info.strip_prefix(b"?APRS?") {
        Some(rest) => everyone(app, &f, rest),
        None if app.aprs.asked.one.is_none() && on(app) => {
            // (from inside a gateway's packet too, as [crate::aprs::Aprs::receive] has read it)
            let inner = f.info.strip_prefix(b"}").and_then(Tnc2::split);
            let (to, info) = inner.map_or_else(|| (call_of(&f.src), f.info), |t| (Buf::from(t.src), t.info));
            let (what, text) = one(app, &f, message(info)?.text)?;
            app.aprs.asked.one = Some(Ask { to, at: app.msgs.s, what, text });
        }
        None => {}
    }
    Some(0)
}

/// What `q` gets. None: nothing (`?APRSM`, `?WX?` and the like).
fn one(app: &App, f: &Frame, q: &[u8]) -> Option<(What, Buf<TEXT>)> {
    let q = q.trim_ascii();
    let is = |t: &[u8]| q.eq_ignore_ascii_case(t);
    let mut b = Buf::<TEXT>::new();
    if is(b"?APRSP") || is(b"?APRS?") {
        return Some((What::Position, b));
    }
    if is(b"?APRSS") {
        return Some((What::Status, b));
    }
    if is(b"?APRSD") {
        b.push(b"Directs=");
        for s in (0..heard::count(app)).filter_map(|i| heard::get(app, i)).filter(|s| s.via.is_empty()) {
            if b.len() + 1 + s.call.len() > TEXT {
                break;
            }
            b.push(b" ");
            b.push(s.call.as_bytes());
        }
    } else if q.get(..6).is_some_and(|t| t.eq_ignore_ascii_case(b"?APRSH")) {
        let mut call = Buf::<10>::new();
        q[6..].trim_ascii().iter().for_each(|c| call.push(&[c.to_ascii_uppercase()]));
        if call.is_empty() {
            return None;
        }
        b.push(call.as_bytes());
        match heard::find(app, call.as_bytes()).and_then(|i| heard::get(app, i)) {
            Some(s) => {
                let ago = app.msgs.s.wrapping_sub(s.at);
                let _ = ufmt::uwrite!(b, " heard {}x", s.times);
                if ago != AGO_UNKNOWN {
                    let _ = ufmt::uwrite!(b, ", last {} min ago", ago / 60);
                }
            }
            None => b.push(b" not heard"),
        }
    } else if is(b"?APRST") || is(b"?PING?") {
        b.push(call_of(&f.src).as_bytes());
        b.push(b">");
        b.push(call_of(&f.dest).as_bytes());
        let last = f.digis().iter().rposition(|d| d.repeated);
        for (i, d) in f.digis().iter().enumerate() {
            b.push(b",");
            b.push(call_of(d).as_bytes());
            if Some(i) == last {
                b.push(b"*");
            }
        }
    } else if is(b"?VER") || is(b"?VER?") {
        b.push(crate::link::VERSION.as_bytes());
    } else {
        return None;
    }
    Some((What::Text, b))
}

/// APRS-35: one to everyone, perhaps with the place it is for (`lat,lon,miles`); one that can't be read isn't for us.
fn everyone(app: &mut App, f: &Frame, rest: &[u8]) {
    let (on, now, a) = (on(app), app.msgs.s, &mut app.aprs.asked);
    if a.all.is_some() || a.last.is_some_and(|l| now.wrapping_sub(l) < GAP_S) || !on {
        return;
    }
    let rest = rest.trim_ascii();
    let foot = footprint(rest);
    if foot.is_some() || rest.is_empty() {
        let h = fnv(fnv(FNV0, f.src.call()), f.info) ^ now;
        a.all = Some((now + WAIT_S + h % SPREAD_S, foot));
    }
}

fn answer(app: &mut App, out: &mut [u8]) -> Option<usize> {
    let (now, c) = (app.msgs.s, app.acfg);
    let at = app.beacon_fix().filter(|f| fresh(f, &c)).map(|f| (f.pos.lat / 10, f.pos.lon / 10));
    if let Some(q) = app.aprs.asked.one.take() {
        let mut b = Buf::<{ 6 + 11 + TEXT }>::from(TOCALL);
        match q.what {
            What::Position if at.is_some() => return Some(0),
            What::Status => {
                b.push(b">");
                b.push(crate::link::VERSION.as_bytes());
            }
            What::Text => {
                b.push(b":");
                b.push(q.to.as_bytes());
                (q.to.len()..9).for_each(|_| b.push(b" "));
                b.push(b":");
                b.push(q.text.as_bytes());
            }
            What::Position => {}
        }
        if b.len() > TOCALL.len() {
            app.aprs.auto = Some(now);
            out.get_mut(..b.len())?.copy_from_slice(b.as_bytes());
            return Some(b.len());
        }
    }
    let (_, foot) = app.aprs.asked.all.filter(|g| now.wrapping_sub(g.0) as i32 >= 0)?;
    app.aprs.asked.all = None;
    at.filter(|&p| foot.is_none_or(|f| within(f, p)))?;
    app.aprs.asked.last = Some(now);
    Some(0)
}

fn footprint(t: &[u8]) -> Option<Foot> {
    let mut it = t.split(|&c| c == b',').map(<[u8]>::trim_ascii);
    let (lat, lon, r) = (degrees(it.next()?)?, degrees(it.next()?)?, it.next()?);
    if it.next().is_some() || !(1..=5).contains(&r.len()) || !r.iter().all(u8::is_ascii_digit) || lat.abs() > 90_000_000 || lon.abs() > 180_000_000 {
        return None;
    }
    Some(((lat, lon), r.iter().fold(0, |v, &c| v * 10 + (c - b'0') as u32) * 1609))
}

/// Decimal degrees in millionths.
fn degrees(t: &[u8]) -> Option<i32> {
    let (neg, t) = t.strip_prefix(b"-").map_or((false, t), |t| (true, t));
    let i = t.iter().position(|&c| c == b'.').unwrap_or(t.len());
    let (whole, frac) = (&t[..i], t.get(i + 1..).unwrap_or(&[]));
    if !(1..=3).contains(&whole.len()) || frac.len() > 6 || !whole.iter().chain(frac).all(u8::is_ascii_digit) {
        return None;
    }
    let digits = whole.iter().chain(frac).chain(core::iter::repeat_n(&b'0', 6 - frac.len()));
    let v = digits.fold(0, |v, &c| v * 10 + (c - b'0') as i32);
    Some(if neg { -v } else { v })
}

/// Whether `p` is in it, as Ferrite works it out: flat round the middle, the cosine by Bhaskara's formula.
fn within((c, r_m): Foot, p: (i32, i32)) -> bool {
    let x = (c.0 / 1_000_000) as i64;
    let cos = (32_400 - 4 * x * x) * 65_536 / (32_400 + x * x);
    let mut dlon = (p.1 as i64 - c.1 as i64) % 360_000_000;
    if dlon.abs() > 180_000_000 {
        dlon -= dlon.signum() * 360_000_000;
    }
    // 0.111195 m to a millionth of a degree of latitude
    let ny = (p.0 as i64 - c.0 as i64) * 111_195 / 1_000_000;
    let nx = dlon * 111_195 / 1_000_000 * cos / 65_536;
    ny * ny + nx * nx <= (r_m as i64) * (r_m as i64)
}
