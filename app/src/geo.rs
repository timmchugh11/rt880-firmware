//! Positions as Ferrite works them out and writes them (its screens/lists.rs and gps.rs, integers only): the grid square, a
//! distance and a bearing, a position in 0 6 3's format, a distance, a height and a speed in 0 6 4's units.
use crate::place::Pos;
use ferrite_ui::text::Buf;
use ufmt::uwrite;

/// `v` in at least `n` digits.
fn zero<const N: usize>(b: &mut Buf<N>, v: u32, n: u32) {
    for k in (0..n).rev() {
        b.push(&[b'0' + (v / 10u32.pow(k) % 10) as u8]);
    }
}

/// The Maidenhead grid square, six characters ("FN25dk"). GPS-3.2: a position off the globe is taken at its edge, and the
/// poles and the date line themselves fall in the last square, not past it.
#[inline(never)]
pub fn grid(p: Pos) -> [u8; 6] {
    // seconds of arc would do, but the subsquare is 5' by 2.5': in 1e-7 degree both fit a u32
    let lon = (p.lon as i64 + 1_800_000_000).clamp(0, 3_599_999_999) as u32;
    let lat = (p.lat as i64 + 900_000_000).clamp(0, 1_799_999_999) as u32;
    let d = 10_000_000;
    [
        b'A' + (lon / (20 * d)) as u8,
        b'A' + (lat / (10 * d)) as u8,
        b'0' + (lon % (20 * d) / (2 * d)) as u8,
        b'0' + (lat % (10 * d) / d) as u8,
        b'a' + (lon % (2 * d) * 24 / (2 * d)) as u8,
        b'a' + (lat % d * 24 / d) as u8,
    ]
}

/// A typed grid square, 4 or 6 characters in either case ("FN31", "fn31pr"), as the centre of the square (GPS-21); None if
/// it isn't one.
#[inline(never)]
pub fn grid_pos(g: &[u8]) -> Option<Pos> {
    if g.len() != 4 && g.len() != 6 {
        return None;
    }
    let part = |i: usize, first: u8, n: u8| g[i].to_ascii_uppercase().checked_sub(first).filter(|&v| v < n).map(|v| v as u32);
    let d = 10_000_000u32;
    // from the south-west corner (-180, -90)
    let mut lon = part(0, b'A', 18)? * 20 * d + part(2, b'0', 10)? * 2 * d;
    let mut lat = part(1, b'A', 18)? * 10 * d + part(3, b'0', 10)? * d;
    if g.len() == 6 {
        // subsquares: 5' of longitude, 2.5' of latitude; to their centre
        lon += part(4, b'A', 24)? * (2 * d) / 24 + d / 24;
        lat += part(5, b'A', 24)? * d / 24 + d / 48;
    } else {
        lon += d;
        lat += d / 2;
    }
    Some(Pos { lat: (lat as i64 - 900_000_000) as i32, lon: (lon as i64 - 1_800_000_000) as i32 })
}

/// A coordinate in 0 6 3's format (0 decimal, 1 degrees and minutes, 2 with seconds), its letter after it: "45.42150°N",
/// "45°25.290'N", "45°25'17"N".
fn coord<const N: usize>(b: &mut Buf<N>, v: i32, ends: [&[u8]; 2], fmt: u8) {
    let a = v.unsigned_abs();
    let (deg, rest) = (a / 10_000_000, a % 10_000_000);
    let _ = uwrite!(b, "{}", deg);
    match fmt {
        0 => {
            b.push(b".");
            zero(b, rest / 100, 5);
            b.push("°".as_bytes());
        }
        2 => {
            let s = (rest as u64 * 3600 / 10_000_000) as u32;
            b.push("°".as_bytes());
            zero(b, s / 60, 2);
            b.push(b"'");
            zero(b, s % 60, 2);
            b.push(b"\"");
        }
        _ => {
            let mm = (rest as u64 * 60_000 / 10_000_000) as u32;
            b.push("°".as_bytes());
            zero(b, mm / 1000, 2);
            b.push(b".");
            zero(b, mm % 1000, 3);
            b.push(b"'");
        }
    }
    b.push(ends[(v < 0) as usize]);
}

/// A position on one line in 0 6 3's format (GPS-15.5): "45°25.290'N 75°41.832'W", or its grid square.
#[inline(never)]
pub fn pos_text(p: Pos, fmt: u8) -> Buf<40> {
    let mut b = Buf::new();
    if fmt == 3 {
        b.push(&grid(p));
    } else {
        coord(&mut b, p.lat, [b"N", b"S"], fmt);
        b.push(b" ");
        coord(&mut b, p.lon, [b"E", b"W"], fmt);
    }
    b
}

/// A distance in 0 6 4's units (GPS-16): metric "850 m", "4.2 km"; imperial "300 ft", "2.6 mi"; nautical "1.84 nmi".
#[inline(never)]
pub fn dist_text(m: u32, units: u8) -> Buf<12> {
    let mut b = Buf::new();
    let _ = match units {
        1 => {
            let tenths = m * 10 / 1609;
            match tenths {
                0 => uwrite!(b, "{} ft", m * 3281 / 1000),
                1..=99 => uwrite!(b, "{}.{} mi", tenths / 10, tenths % 10),
                _ => uwrite!(b, "{} mi", (tenths + 5) / 10),
            }
        }
        2 => {
            let h = m * 100 / 1852;
            if h < 1000 { uwrite!(b, "{}.{}{} nmi", h / 100, h / 10 % 10, h % 10) } else { uwrite!(b, "{} nmi", (h + 50) / 100) }
        }
        _ => match m {
            0..=999 => uwrite!(b, "{} m", m),
            1000..=9_949 => uwrite!(b, "{}.{} km", (m + 50) / 1000, (m + 50) % 1000 / 100),
            _ => uwrite!(b, "{} km", (m + 500) / 1000),
        },
    };
    b
}

/// A speed from km/h: km/h, mph or kn.
pub fn speed_text<const N: usize>(b: &mut Buf<N>, kmh: u16, units: u8) {
    let (per_mille, unit) = [(1000, "km/h"), (621, "mph"), (540, "kn")][(units as usize).min(2)];
    let _ = uwrite!(b, "{} {}", (kmh as u32 * per_mille + 500) / 1000, unit);
}

/// A height from metres: feet with imperial units, metres otherwise.
pub fn alt_text<const N: usize>(b: &mut Buf<N>, m: i32, units: u8) {
    let _ = if units == 1 { uwrite!(b, "{} ft", m * 3281 / 1000) } else { uwrite!(b, "{} m", m) };
}

/// "N", "NE" ... for a bearing: eight sectors of 45 degrees centred on the points.
pub fn compass_name(deg: u16) -> &'static str {
    let k = (deg as usize * 2 + 45) / 90 % 8;
    "N NEE SES SWW NW".get(k * 2..k * 2 + 2).unwrap_or("").trim_ascii_end()
}

/// Distance in metres and bearing in degrees from `a` to `b` (flat earth: within 0.5 % to a few hundred km), the short way
/// round in longitude.
#[inline(never)]
pub fn dist_bearing(a: Pos, b: Pos) -> (u32, u16) {
    const TURN: i64 = 3_600_000_000;
    const TOP: i64 = 2_000_000_000;
    let mid = a.lat.saturating_add(b.lat) / 2_000_000; // tenths of a degree
    let y = (b.lat as i64 - a.lat as i64).clamp(-TOP, TOP);
    let mut lon = b.lon as i64 - a.lon as i64;
    if lon > TURN / 2 {
        lon -= TURN;
    } else if lon < -TURN / 2 {
        lon += TURN;
    }
    let x = ((lon * cos10(mid) as i64) >> 12).clamp(-TOP, TOP);
    let d = isqrt((x * x + y * y) as u64);
    ((d as u64 * 111_195 / 10_000_000) as u32, atan2_deg(x as i32, y as i32))
}

/// The sine of tenths of a degree, x 4096 (Bhaskara's approximation, within 0.2 %).
pub fn sin10(t: i32) -> i32 {
    let a = t.rem_euclid(3600);
    let (a, neg) = if a >= 1800 { (a - 1800, true) } else { (a, false) };
    let p = (a * (1800 - a)) as u32;
    let s = (p as u64 * 4 * 4096 / (4_050_000 - p) as u64) as i32;
    if neg { -s } else { s }
}

pub fn cos10(t: i32) -> i32 {
    sin10(t + 900)
}

/// The whole square root, a bit at a time (no 64-bit division).
pub(crate) fn isqrt(v: u64) -> u32 {
    let (mut r, mut bit) = (0u32, 1u32 << 31);
    while bit != 0 {
        let t = r | bit;
        if t as u64 * t as u64 <= v {
            r = t;
        }
        bit >>= 1;
    }
    r
}

/// Degrees clockwise from north of the vector (east, north).
fn atan2_deg(x: i32, y: i32) -> u16 {
    // atan(k/8) in hundredths of a degree, between them in a line
    const T: [u16; 9] = [0, 713, 1404, 2056, 2657, 3201, 3687, 4119, 4500];
    let (ax, ay) = (x.unsigned_abs(), y.unsigned_abs());
    let (lo, hi) = if ax < ay { (ax, ay) } else { (ay, ax) };
    if hi == 0 {
        return 0;
    }
    let r = (lo as u64 * 2048 / hi as u64) as u32;
    let (k, f) = ((r / 256) as usize, r % 256);
    let at = |k: usize| T.get(k).copied().unwrap_or(4500) as u32;
    let a = at(k) + (at(k + 1) - at(k)) * f / 256;
    let north = if ax < ay { a } else { 9000 - a };
    let deg = match (x >= 0, y >= 0) {
        (true, true) => north,
        (true, false) => 18000 - north,
        (false, false) => 18000 + north,
        (false, true) => 36000 - north,
    };
    ((deg + 50) / 100 % 360) as u16
}
