//! A radio whose pages can't be had, as after an update until they are written, which it does while running: what needs one is
//! refused, and nothing kept is lost over it. A program of its own: [GONE] is for all of it.
mod rig;
use ferrite_core_c::link::{build, msg, parse, what, Status, MAX_WIRE};
use rig::Rig;
use rt880_app::link::{Link, Port};
use rt880_app::model::Item;
use rt880_app::overlay::GONE;
use std::sync::atomic::Ordering::Relaxed;

struct Wire(Vec<u8>);

impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

fn ask(r: &mut Rig, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
    let (mut l, mut w, mut out) = (Link::new(), [0u8; MAX_WIRE], Wire(vec![]));
    let n = build(ty, 1, p, &mut w).unwrap();
    [0].iter().chain(&w[..n]).for_each(|&b| l.feed(b));
    l.poll(&mut r.app, &mut out);
    let n = out.0.iter().position(|&b| b == 0).expect("an answer");
    let f = parse(&mut out.0[..n]).unwrap();
    (f.payload[0], f.payload[1..].to_vec())
}

fn put(r: &mut Rig, call: &[u8]) -> u8 {
    let mut c = [0u8; 23];
    c[..call.len()].copy_from_slice(call);
    ask(r, msg::WRITE_MANY, &[&[what::CONTACT, 0, 0, c.len() as u8][..], &c].concat()).0
}

fn contacts(r: &mut Rig) -> u8 {
    ask(r, msg::USED, &[what::CONTACT]).1[0]
}

#[test]
fn an_update_before_its_pages() {
    let mut r = Rig::aprs("Q0AAA");
    assert_eq!(put(&mut r, b"Q1TST"), 0);
    r.app.set_value(Item::Symbol, 4);
    r.run(500);
    GONE.store(true, Relaxed);
    let mut r = r.restart();
    r.run(5_000);
    assert_eq!(put(&mut r, b"Q2TST"), Status::Invalid as u8, "a contact: not written");
    // Refused: Busy would say ask again, and Console does for 20 s
    let refused = Status::Refused as u8;
    assert_eq!(ask(&mut r, msg::WRITE_MANY, &[what::SAT, 0, 0, 0]).0, refused, "a satellite");
    assert_eq!(ask(&mut r, msg::READ, &[what::APRS, 0, 0, 0, 0, 200]).0, refused, "APRS's settings");
    assert_eq!(ask(&mut r, msg::WRITE_MANY, &[what::PRESET, 0, 0, 0]).0, refused, "a range preset");
    assert_eq!(ask(&mut r, msg::READ_MANY, &[what::QUICK, 0, 0, 9, 0]).0, refused, "the quick messages");
    assert_eq!(ask(&mut r, msg::WRITE_MANY, &[what::QUICK, 0, 0, 1, 0]).0, Status::Invalid as u8, "one of them: not written");
    let rec = [0u8; 138];
    assert_eq!(ask(&mut r, msg::WRITE, &[&[what::APRS, 0, 0, 0, 0, 138, 0][..], &rec].concat()).0, refused, "and written");
    // they come, and the radio goes on as it is: it isn't started again
    GONE.store(false, Relaxed);
    r.run(500);
    assert_eq!((contacts(&mut r), r.app.value(Item::Symbol)), (1, 4), "what was kept is read now");
    // each save is in the other one of the two sectors: after these nothing is left of what was there before
    for c in [b"Q2TST", b"Q3TST", b"Q4TST"] {
        assert_eq!(put(&mut r, c), 0);
    }
    let mut r = r.restart();
    assert_eq!((contacts(&mut r), r.app.value(Item::Symbol)), (4, 4));
    // Low Power Mode's own home is on a page too: without it home is as always, and it comes with the page
    let amber = |r: &mut Rig| {
        let mut fb = ferrite_ui_c::fb::FrameBuffer::new();
        r.app.redraw();
        r.app.render(&mut fb);
        fb.px[0] == ferrite_ui_c::gfx::rgb565(0xFF, 0xB0, 0)
    };
    GONE.store(true, Relaxed);
    r.app.set_value(Item::Lpm, 1);
    r.run(5_000);
    assert!(r.app.low_power() && !amber(&mut r));
    GONE.store(false, Relaxed);
    assert!(amber(&mut r));
}
