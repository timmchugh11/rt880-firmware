//! What a packet says of its station: where, which symbol, how it moves, a word about it. Ferrite's parser (uaprs) reads all of
//! APRS in 8 KB, more than this radio has left; this reads the reports stations send in under 2: plain and compressed
//! positions, Mic-E, objects, items and status, to the same values (linktest's tests/heard.rs holds the two together). Not
//! read: the weather (it stays in the text), and the few metres more that `!DAO!` gives.
use ferrite_app::aprs::mic_e_code;
use ferrite_app::aprs_live::uaprs::parse::mic_e_device;
use ferrite_app::data::Sym;
use ferrite_ui::text::Buf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    /// Millionths of a degree, north and east.
    pub lat: i32,
    pub lon: i32,
    pub sym: Sym,
    /// Degrees (1 to 360) and km/h.
    pub course: Option<(u16, u16)>,
    /// Metres.
    pub alt: Option<i32>,
    /// A Mic-E station's status, as Ferrite numbers it (APRS-5.3; 0: none), and which radio it said it is (uaprs::parse's
    /// number and 1; 0: it didn't).
    pub mic_e: u8,
    pub device: u8,
}

impl Place {
    pub(crate) const NONE: Place = Place { lat: 0, lon: 0, sym: Sym { table: 0, code: 0 }, course: None, alt: None, mic_e: 0, device: 0 };
}

/// A comment, as far as it is kept.
pub type Text = Buf<40>;

/// The place, if the packet gives one; its text into `text`. `dest` is the packet's destination, which has half of a Mic-E
/// report.
#[inline(never)]
pub fn read(dest: &[u8], info: &[u8], text: &mut Text) -> Option<Place> {
    let mut info = info;
    while let [r @ .., b'\r' | b'\n' | b' '] = info {
        info = r;
    }
    let from = |n: usize| info.get(n..).unwrap_or(&[]);
    let b = match *info.first()? {
        b'!' | b'=' => from(1),
        // after the time; an object's after its name too
        b'/' | b'@' => from(8),
        b';' => from(18),
        b'`' | b'\'' | 0x1C | 0x1D => return mic_e(dest, from(1), text),
        b'>' => {
            say(text, from(if info.get(7) == Some(&b'z') { 8 } else { 1 }));
            return None;
        }
        b':' | b'}' | b'<' | b'_' => return None,
        // an item, or an old tracker with something before its position
        _ => from(info.iter().take(40).position(|&c| c == b'!')? + 1),
    };
    if b.first()?.is_ascii_digit() { plain(b, text) } else { compressed(b, text) }
}

/// Without the slash or spaces it begins with.
fn say(text: &mut Text, t: &[u8]) {
    for &c in t {
        if !(text.is_empty() && matches!(c, b' ' | b'/')) {
            text.push(&[c]);
        }
    }
}

fn number(b: &[u8]) -> Option<i32> {
    b.iter().try_fold(0, |v, &c| c.is_ascii_digit().then(|| v * 10 + (c - b'0') as i32))
}

/// Degrees, then `min`'s four digits (hundredths of a minute), as millionths of a degree. Blanks at the end were left out on
/// purpose: the middle of what they leave.
fn angle(deg: i32, min: [u8; 4], neg: bool) -> Option<i32> {
    let (mut m, mut blank) = (0, false);
    for (i, c) in min.into_iter().enumerate() {
        m = m * 10 + match c {
            b'0'..=b'9' if !blank => (c - b'0') as i32,
            b' ' if blank => 0,
            b' ' => {
                blank = true;
                if i == 0 { 3 } else { 5 }
            }
            _ => return None,
        };
    }
    let v = deg * 1_000_000 + (m * 1000 + 3) / 6;
    (m < 6000).then_some(if neg { -v } else { v })
}

/// The place, when it is one and has a symbol.
fn at(lat: i32, lon: i32, table: u8, code: u8) -> Option<Place> {
    let ok = lat.abs() <= 90_000_000 && lon.abs() <= 180_000_000 && matches!(table, b'/' | b'\\' | b'A'..=b'Z' | b'0'..=b'9') && (b'!'..=b'~').contains(&code);
    ok.then(|| Place { lat, lon, sym: Sym::new(table, code), ..Place::NONE })
}

/// Course, and knots.
#[inline(never)]
fn way(c: i32, kn: i32) -> Option<(u16, u16)> {
    (1..=360).contains(&c).then_some((c as u16, (kn * 1852 / 1000) as u16))
}

/// `DDMM.hhN/DDDMM.hhW>`, then `CSE/SPD` or another seven characters, then the text.
#[inline(never)]
fn plain(b: &[u8], text: &mut Text) -> Option<Place> {
    let (p, mut rest) = b.split_at_checked(19)?;
    let part = |i: usize, n: usize, plus: u8, minus: u8| {
        let (m, end) = (&p[i + n..], p[i + n + 5] & !32);
        let v = angle(number(&p[i..i + n])?, [m[0], m[1], m[3], m[4]], end == minus)?;
        (m[2] == b'.' && (end == plus || end == minus)).then_some(v)
    };
    let mut o = at(part(0, 2, b'N', b'S')?, part(9, 3, b'E', b'W')?, p[8], p[18])?;
    // (a weather station's are the wind, the start of its report)
    if let Some((x, r)) = rest.split_at_checked(7).filter(|_| p[18] != b'_') {
        let moves = number(&x[..3]).zip(number(&x[4..])).filter(|_| x[3] == b'/');
        if let Some((c, kn)) = moves {
            o.course = way(c, kn);
        }
        if moves.is_some() || matches!(&x[..4], b".../" | b"   /") || matches!(&x[..3], b"PHG" | b"RNG") {
            rest = r;
        }
    }
    tail(&mut o, rest, text);
    Some(o)
}

fn base91(b: &[u8]) -> Option<u32> {
    b.iter().try_fold(0, |v, &c| (33..=123).contains(&c).then(|| v * 91 + (c - 33) as u32))
}

/// The symbol's table, four characters each way, its code, the course and speed (or the altitude), how they were made.
#[inline(never)]
fn compressed(b: &[u8], text: &mut Text) -> Option<Place> {
    let (p, rest) = b.split_at_checked(13)?;
    // a step is 1/380926 of a degree north, 1/190463 east
    let deg = |i: usize, by: u64| Some((base91(&p[i..i + 4])? as u64 * by >> 24) as i32);
    let table = if (b'a'..=b'j').contains(&p[0]) { p[0] - b'a' + b'0' } else { p[0] };
    let mut o = at(90_000_000 - deg(1, 44_043_241)?, deg(5, 88_086_483)? - 180_000_000, table, p[9])?;
    if let Some(cs) = base91(&p[10..12]).filter(|_| p[12] >= 33) {
        let pow = |by: f32, n: u32| (0..n).fold(1f32, |v, _| v * by);
        if (p[12] - 33) & 24 == 16 {
            o.alt = Some(metres(pow(1.002, cs) as i32));
        } else if cs < 90 * 91 {
            o.course = way(cs as i32 / 91 * 4, (pow(1.08, cs % 91) - 0.5) as i32);
        }
    }
    tail(&mut o, rest, text);
    Some(o)
}

/// (A compressed report can give 15 million feet: too many to multiply first.)
#[inline(never)]
fn metres(ft: i32) -> i32 {
    ft / 1250 * 381 + ft % 1250 * 381 / 1250
}

/// The altitude out of the text (`/A=` and six characters, feet), and `!DAO!` from its end.
fn tail(o: &mut Place, text: &[u8], out: &mut Text) {
    let text = match text {
        [t @ .., b'!', _, _, _, b'!'] => t,
        t => t,
    };
    for i in 0..text.len().saturating_sub(8) {
        if let ([b'/', b'A', b'=', v @ ..], rest) = text[i..].split_at(9) {
            let ft = if v[0] == b'-' { number(&v[1..]).map(|n| -n) } else { number(v) };
            if ft.is_some() {
                o.alt = ft.map(metres);
                say(out, &text[..i]);
                return say(out, rest);
            }
        }
    }
    say(out, text);
}

/// Mic-E (APRS 1.0.1, chapter 10): the latitude and three signs in the destination's six characters; the longitude, speed,
/// course and symbol in eight; the radio's mark, the altitude and the text.
#[inline(never)]
fn mic_e(dest: &[u8], b: &[u8], text: &mut Text) -> Option<Place> {
    let (p, rest) = b.split_at_checked(8)?;
    let (mut d, mut high) = ([0; 6], [false; 6]);
    for (i, &c) in dest.get(..6)?.iter().enumerate() {
        d[i] = match c {
            b'0'..=b'9' | b'P'..=b'Y' => c & 15 | b'0',
            b'A'..=b'J' => c - b'A' + b'0',
            b'K' | b'L' | b'Z' => b' ',
            _ => return None,
        };
        high[i] = c >= b'P';
    }
    let n = |i: usize| (p[i] as i32 - 28).max(-1000);
    let deg = match n(0) + if high[4] { 100 } else { 0 } {
        v @ 180..=189 => v - 80,
        v @ 190..=199 => v - 190,
        v => v,
    };
    let (min, hun) = (n(1) % 60, n(2));
    if !(0..180).contains(&deg) || min < 0 || !(0..100).contains(&hun) || p[3..6].iter().any(|&c| c < 28) {
        return None;
    }
    let lat = angle(number(&d[..2])?, [d[2], d[3], d[4], d[5]], !high[3])?;
    let lon = deg * 1_000_000 + ((min * 100 + hun) * 1000 + 3) / 6;
    let mut o = at(lat, if high[5] { -lon } else { lon }, p[7], p[6])?;
    let c = n(4) % 10 * 100 + n(5);
    o.course = way(if c < 400 { c } else { c - 400 }, (n(3) * 10 + n(4) / 10) % 800);
    // the radio's mark: a character before the text, for the newer ones two after it
    let (mut t, device) = mic_e_device(rest);
    o.device = device.map_or(0, |d| d + 1);
    // the first three characters are the status's bits: a digit or L is 0; capitals A to K are the custom ones
    let bits = (0..3).fold(0, |b, i| b << 1 | (dest[i] >= b'A' && dest[i] != b'L') as u8);
    o.mic_e = mic_e_code(bits, dest[..3].iter().any(|c| (b'A'..=b'K').contains(c)));
    if let Some((m, r)) = t.split_at_checked(4).filter(|(m, _)| m[3] == b'}') {
        if let Some(m) = base91(&m[..3]) {
            (o.alt, t) = (Some(m as i32 - 10_000), r);
        }
    }
    say(text, t);
    Some(o)
}
