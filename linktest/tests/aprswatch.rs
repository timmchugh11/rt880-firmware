//! APRS beside Watch, on the one receiver (docs/APRS.md): how many packets the looks at the other slots cost, and how soon a
//! call there is found. The radio's own constants and decoder; packets made here, as real ones are long; noise between them.
//! The loop is the radio side's (`Rx::pass`), written out again: radio/src/main.rs isn't built for the PC.
//!
//! The table: `cargo test --release --test aprswatch -- --ignored --nocapture`.
mod rig;
use rig::frame;
use rt880_app::listen::{CHUNK, SAMPLE_HZ};
use rt880_app::packet::{Modem, APRS_DWELL_MS, SCAN_LISTEN_MS, WATCH_LISTEN_MS};

/// Before a level is read after a retune, and the chip's own sound back after one.
const SETTLE: u32 = 40;
const SOUND: u32 = 25;
/// How long a held slot is stayed on after it closes.
const HANG: u32 = 2000;
/// A chunk of samples, ms.
const MS: u32 = 1000 * CHUNK as u32 / SAMPLE_HZ;

struct Rnd(u64);
impl Rnd {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// `a` to `b` - 1.
    fn of(&mut self, a: u32, b: u32) -> u32 {
        a + (self.next() >> 20) as u32 % (b - a)
    }
}

/// How the receiver is shared: on APRS this long before a look, a look's time, and how soon the squelch opens on a carrier.
#[derive(Clone, Copy)]
struct Way {
    dwell: u32,
    listen: u32,
    opens: (u32, u32),
}

/// The chip's squelch as it comes, and as a scan sets it (measured on the radio, v0.52).
const SLOW: (u32, u32) = (63, 106);
const FAST: (u32, u32) = (36, 46);

/// What real ones say: Mic-E, positions with a comment, messages and acks, weather, a gateway's.
fn packet(r: &mut Rnd, id: u32) -> Vec<u8> {
    let via: &[&str] = [&["WIDE1-1", "WIDE2-1"][..], &["Q1DIG*", "WIDE2-1"], &["Q1DIG*", "Q2DIG*", "WIDE2*"], &["WIDE2-2"], &[]][r.of(0, 5) as usize];
    let info = match r.of(0, 6) {
        0 => format!("`(_fn\"Oj/]\"4T}}={id:05}"),
        1 => format!("!4903.50N/07201.75W-Test {id:05}, a home station's comment"),
        2 => format!(":Q0AAA-7  :on my way, back about six {{{:05}", id % 100_000),
        3 => format!(":Q0AAA-7  :ack{:05}", id % 100_000),
        4 => format!("@092345z4903.50N/07201.75W_220/004g005t077r000p000P000h50b09900wRSW{id:05}"),
        _ => format!("}}Q3FAR>APRS,TCPIP,Q1GATE*:=4903.50N/07201.75W#PHG5130 a digipeater on a hill, {id:05} fill-in for the valley"),
    };
    frame("Q1BBB-9", "APRS", via, info.as_bytes())
}

/// The packet's sound, 24 kHz: `flags` ms of flags, the frame, three flags.
fn sound(f: &[u8], flags: u32, out: &mut Vec<u16>) {
    let mut crc = 0xFFFFu16;
    for &b in f {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { crc >> 1 ^ 0x8408 } else { crc >> 1 };
        }
    }
    let mut bits = vec![];
    let flag = |bits: &mut Vec<bool>, n| (0..n).for_each(|_| bits.extend([false, true, true, true, true, true, true, false]));
    flag(&mut bits, (flags * 3 / 20).max(1));
    let mut ones = 0;
    for b in f.iter().copied().chain((!crc).to_le_bytes()) {
        for i in 0..8 {
            let one = b >> i & 1 != 0;
            bits.push(one);
            ones = if one { ones + 1 } else { 0 };
            if ones == 5 {
                bits.push(false);
                ones = 0;
            }
        }
    }
    flag(&mut bits, 3);
    let (mut mark, mut phase) = (true, 0.0f64);
    for one in bits {
        mark ^= !one;
        for _ in 0..SAMPLE_HZ / 1200 {
            phase += std::f64::consts::TAU * if mark { 1200.0 } else { 2200.0 } / SAMPLE_HZ as f64;
            out.push((2048.0 + 500.0 * phase.sin()) as u16);
        }
    }
}

#[derive(Default)]
struct Seen {
    packets: u32,
    missed: u32,
    /// How long after its start each call was found, ms.
    calls: Vec<u32>,
    /// The share of the time away from APRS, per mille.
    away: u32,
}

/// `n` packets with `flags` (0: a mixture) and `gap` ms of quiet between two on average; with `calls`, a call on one of the
/// two other slots every 12 s or so (while one is held packets are missed, and not counted). `None`: no looks at all.
fn run(way: Option<Way>, flags: u32, gap: u32, n: u32, calls: bool) -> Seen {
    let mut r = Rnd(0x9E37_79B9_7F4A_7C15 ^ (flags as u64) << 32 ^ gap as u64);
    let (mut m, mut seen, mut raw) = (Modem::new(), Seen::default(), [0u16; CHUNK]);
    let (mut now, mut next_pass, mut away) = (0u32, 0, 0u32);
    // the packets: this one's sound from `at`, chunk for chunk; who heard them
    let (mut wave, mut at, mut id) = (vec![], 500, 0);
    let mut got = vec![false; n as usize];
    // the receiver: where it is and since when, the look's or the hold's slot
    let (mut on, mut tuned, mut quiet, mut held, mut last, mut looked) = (0usize, 0u32, 0u32, false, 0u32, 1usize);
    let mut look: Option<usize> = None;
    // the call: its slot, its start and end; how soon the squelch opens this time
    let (mut call, mut found, mut lag) = ((1usize, u32::MAX, 0u32), true, 0);
    if calls {
        call = (1, 5000, 9000);
        found = false;
    }
    let mut spoilt = false;
    loop {
        if wave.is_empty() {
            if id == n {
                break;
            }
            let f = packet(&mut r, id);
            let fl = if flags != 0 { flags } else { [100, 150, 200, 250, 300, 300, 300, 350, 400, 500][r.of(0, 10) as usize] };
            sound(&f, fl, &mut wave);
            spoilt = false;
        }
        // 2 ms of the line
        let k = (now.wrapping_sub(at) / MS) as usize * CHUNK;
        let on_air = now >= at && k < wave.len();
        let there = now.wrapping_sub(tuned) >= SOUND;
        for (i, x) in raw.iter_mut().enumerate() {
            *x = match wave.get(k + i) {
                Some(&w) if on_air && there => (w as i32 + r.of(0, 121) as i32 - 60) as u16,
                _ if on_air || !there => 2048,
                // an open receiver's noise
                _ => (2048 + r.of(0, 1601) as i32 - 800) as u16,
            };
        }
        if on == 0 {
            m.chunk(&raw, &mut |f| {
                let t = String::from_utf8_lossy(f).into_owned();
                for w in t.as_bytes().windows(5).filter(|w| w.iter().all(u8::is_ascii_digit)) {
                    let i: usize = std::str::from_utf8(w).unwrap().parse().unwrap();
                    if i == id as usize {
                        got[i] = true;
                    }
                }
            });
        } else {
            away += 1;
        }
        spoilt |= held && on_air;
        now += MS;
        if now >= at && (now - at) / MS * CHUNK as u32 >= wave.len() as u32 {
            // it has gone
            if !spoilt {
                seen.packets += 1;
                seen.missed += !got[id as usize] as u32;
            }
            (id, at) = (id + 1, now + r.of(gap / 4, gap * 7 / 4));
            wave.clear();
        }
        // the main loop's pass, every 10 to 30 ms
        let Some(w) = way.filter(|_| now >= next_pass) else { continue };
        next_pass = now + r.of(10, 31);
        let s = look.unwrap_or(0);
        if s != on {
            (on, tuned) = (s, now);
            lag = r.of(w.opens.0, w.opens.1);
        }
        let settling = now - tuned < SETTLE;
        let there = on == call.0 && (call.1..call.2).contains(&now);
        let open = there && !settling && now - tuned.max(call.1) >= lag;
        if on == 0 && m.busy() {
            quiet = now;
        }
        look = match look {
            None if now - quiet >= w.dwell => {
                looked = 3 - looked;
                Some(looked)
            }
            None => None,
            Some(s) if open => {
                if !found {
                    found = true;
                    seen.calls.push(now - call.1);
                }
                (held, last) = (true, now);
                Some(s)
            }
            Some(s) if held && now - last < HANG => Some(s),
            Some(s) if !held && (settling || now - tuned < w.listen) => Some(s),
            Some(_) => {
                (held, quiet) = (false, now);
                None
            }
        };
        if calls && now >= call.2 {
            if !found {
                seen.calls.push(now - call.1);
            }
            let start = now + r.of(6000, 14000);
            (call, found) = ((r.of(1, 3) as usize, start, start + 4000), false);
        }
    }
    seen.away = (away as u64 * MS as u64 * 1000 / now as u64) as u32;
    seen
}

fn per_mille(s: &Seen) -> u32 {
    s.missed * 1000 / s.packets.max(1)
}

/// As the radio has it: squelch 4 and up, and below.
const NOW: Way = Way { dwell: APRS_DWELL_MS, listen: SCAN_LISTEN_MS, opens: FAST };
const LOW_SQ: Way = Way { listen: WATCH_LISTEN_MS, opens: SLOW, ..NOW };

/// With no looks at all every packet is read: what is missed below is the looks' doing.
#[test]
fn alone() {
    for flags in [100, 300] {
        let s = run(None, flags, 1500, 150, false);
        assert_eq!((s.packets, s.missed, s.away), (150, 0, 0));
    }
}

/// The settings as they are: with a tracker's usual 300 ms of flags next to nothing is missed; a call on another slot is found.
#[test]
fn as_set() {
    for w in [NOW, LOW_SQ] {
        let s = run(Some(w), 300, 3000, 300, false);
        assert!(per_mille(&s) <= 20, "{} of {}", s.missed, s.packets);
        let mut s = run(Some(w), 0, 8000, 100, true);
        s.calls.sort();
        let (n, worst) = (s.calls.len(), s.calls[s.calls.len() * 95 / 100]);
        assert!(n > 40 && worst < 2500, "{n}: {:?}", s.calls);
    }
}

#[test]
#[ignore]
fn table() {
    let ways: Vec<(u32, u32)> = [WATCH_LISTEN_MS, SCAN_LISTEN_MS].iter().flat_map(|&l| [200, 300, 400, 600, 800, 1200].map(|d| (d, l))).collect();
    let rows: Vec<_> = ways
        .chunks(6)
        .flat_map(|ways| {
            let t: Vec<_> = ways
                .iter()
                .map(|&(dwell, listen)| {
                    std::thread::spawn(move || {
                        let w = Some(Way { dwell, listen, opens: if listen < 100 { FAST } else { SLOW } });
                        let miss = [100, 150, 200, 300, 500, 0].map(|f| {
                            let s = run(w, f, 3000, 1000, false);
                            (per_mille(&s), s.away)
                        });
                        let mut c = run(w, 0, 8000, 700, true).calls;
                        c.sort();
                        (dwell, listen, miss, c.iter().sum::<u32>() / c.len() as u32, c[c.len() / 2], c[c.len() * 95 / 100], c.len())
                    })
                })
                .collect();
            t.into_iter().map(|t| t.join().unwrap()).collect::<Vec<_>>()
        })
        .collect();
    println!("| On APRS | A look | Missed, flags 100 ms | 150 | 200 | 300 | 500 | A mixture | Away | A call found: mean | half | 19 of 20 |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|");
    for (d, l, m, mean, half, most, _) in rows {
        let p = |x: u32| format!("{}.{} %", x / 10, x % 10);
        println!("| {d} ms | {l} ms | {} | {} | {} | {} | {} | {} | {} | {mean} ms | {half} | {most} |", p(m[0].0), p(m[1].0), p(m[2].0), p(m[3].0), p(m[4].0), p(m[5].0), p(m[5].1));
    }
}
