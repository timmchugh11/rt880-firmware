//! What Console asks over the cable, and the radio's answer, for the tests on a [`Rig`].
use super::Rig;
use ferrite_core_c::link::{build, msg, parse};
use rt880_app::link::{Link, Port};

struct Wire(Vec<u8>);
impl Port for Wire {
    fn write(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// The answer's status and what follows it.
pub fn ask(r: &mut Rig, ty: u8, p: &[u8]) -> (u8, Vec<u8>) {
    let (mut link, mut out, mut w) = (Link::new(), Wire(Vec::new()), [0u8; 600]);
    let n = build(ty, 7, p, &mut w).expect("a frame");
    for &b in std::iter::once(&0).chain(&w[..n]) {
        while !link.ready() {
            link.poll(&mut r.app, &mut out);
        }
        link.feed(b);
    }
    for _ in 0..4 {
        link.poll(&mut r.app, &mut out);
    }
    let mut body = out.0.strip_suffix(&[0]).expect("one whole answer").to_vec();
    let f = parse(&mut body).expect("a frame back");
    let a = (f.payload[0], f.payload[1..].to_vec());
    r.run(100);
    a
}

/// Console's Messages: one to `to`; what the radio said when it wouldn't.
pub fn message(r: &mut Rig, to: &str, text: &str) -> Result<(), String> {
    let p = [&[to.len() as u8][..], to.as_bytes(), &[text.len() as u8], text.as_bytes()].concat();
    match ask(r, msg::MSG_SEND, &p) {
        (0, _) => Ok(()),
        (_, why) => Err(String::from_utf8_lossy(&why).into_owned()),
    }
}
