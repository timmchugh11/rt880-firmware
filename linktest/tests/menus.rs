//! The menus draw only what a key changed (menu.rs): whatever is pressed, the screen is the one a full redraw gives, pixel for
//! pixel, and a move inside the window costs two rows and the help box.
mod rig;
use ferrite_ui_c::fb::FrameBuffer;
use ferrite_ui_c::panel::Panel;
use rig::Rig;
use rt880_app::model::Item;
use rt880_app::{Key, Screen};

/// The display's memory, and how many pixels were sent to it.
struct Screenful {
    fb: FrameBuffer,
    sent: usize,
}

impl Panel for Screenful {
    fn window(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.fb.window(x0, y0, x1, y1);
    }
    fn push(&mut self, c: u16, n: u32) {
        self.sent += n as usize;
        self.fb.push(c, n);
    }
    fn push_buf(&mut self, px: &[u16]) {
        self.sent += px.len();
        self.fb.push_buf(px);
    }
}

/// The same radio twice: one draws what changed, the other everything each time.
struct Two {
    a: Rig,
    b: Rig,
    pa: Screenful,
    pb: Screenful,
    log: Vec<String>,
}

impl Two {
    fn new() -> Two {
        let p = || Screenful { fb: FrameBuffer::new(), sent: 0 };
        let mut t = Two { a: Rig::new(), b: Rig::new(), pa: p(), pb: p(), log: Vec::new() };
        t.both("start", |r| r.app.set_value(Item::Light, 0));
        t
    }

    /// Something done to both, then the screens compared. How many pixels the first one sent.
    fn both(&mut self, what: &str, f: impl Fn(&mut Rig)) -> usize {
        self.log.push(what.into());
        f(&mut self.a);
        f(&mut self.b);
        self.pa.sent = 0;
        self.a.app.render(&mut self.pa);
        // the theme set again: everything drawn
        let th = self.b.app.value(Item::Theme);
        self.b.app.set_value(Item::Theme, th);
        self.pb.fb.px.iter_mut().for_each(|p| *p = 0xF81F);
        self.b.app.render(&mut self.pb);
        assert_eq!(self.a.app.screen(), self.b.app.screen());
        let bad: Vec<usize> = (0..self.pa.fb.px.len()).filter(|&i| self.pa.fb.px[i] != self.pb.fb.px[i]).collect();
        assert!(bad.is_empty(), "{:?}: {} pixels are not a full redraw's, rows {} to {}, after {:?}", self.a.app.screen(), bad.len(), bad[0] / 240, bad[bad.len() - 1] / 240, &self.log[self.log.len().saturating_sub(12)..]);
        self.pa.sent
    }

    fn tap(&mut self, k: Key) -> usize {
        self.both(&format!("{k:?}"), |r| r.tap(k))
    }

    /// Home, then these keys (0 to 9, m for MENU).
    fn go(&mut self, keys: &str) {
        for _ in 0..12 {
            if self.a.app.screen() == Screen::Home {
                break;
            }
            self.tap(Key::Exit);
        }
        for c in keys.chars() {
            self.tap(if c == 'm' { Key::Menu } else { Key::Digit(c as u8 - b'0') });
        }
    }
}

/// (The theme is the process's own.)
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn alone() -> std::sync::MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

const ROW: usize = 240 * 23;
const HELP: usize = 240 * 44;
/// Quick, More and every group of it (each one's own number is how it is opened).
const MENUS: [&str; 36] = [
    "m", "m0", "m01", "m02", "m03", "m04", "m05", "m06", "m07", "m08", "m09", "m016", "m026", "m031", "m042", "m055", "m056", "m057", "m059", "m0599", "m071", "m073", "m074", "m075", "m077", "m083", "m085",
    "m086", "m088", "m091", "m093", "m097", "m095", "m096", "m099", "m098",
];

#[test]
fn every_menu_as_drawn_whole() {
    let _one = alone();
    let mut t = Two::new();
    let (mut menus, mut moves, mut cheap) = (0, 0, 0);
    for keys in MENUS {
        t.go(keys);
        if !matches!(t.a.app.screen(), Screen::Quick | Screen::More | Screen::Group(_)) {
            continue; // (a page, not a list)
        }
        menus += 1;
        // round it both ways, over the ends, and a few back and forth
        for k in [Key::Down; 13].into_iter().chain([Key::Up; 15]).chain([Key::Down, Key::Up, Key::Up, Key::Down]) {
            let n = t.tap(k);
            moves += 1;
            assert!(n <= 9 * ROW + HELP, "{keys}: {n} pixels");
            cheap += (n <= 2 * ROW + HELP) as usize;
        }
    }
    assert!(menus >= 24, "{menus} menus");
    // (the rest scrolled, or ended a grey row's message)
    assert!(cheap * 10 >= moves * 8, "{cheap} of {moves} moves drew two rows and the help alone");
    // one step in Quick, exactly
    t.go("m");
    let n = t.tap(Key::Down);
    assert_eq!(n, 2 * ROW + HELP);
}

/// What a row shows changes while it is on the screen: another slot, a setting from Console, a row greyed, a longer or shorter
/// list, a message over the hints, the theme.
#[test]
fn what_changes_under_a_menu_is_drawn() {
    let _one = alone();
    let mut t = Two::new();
    t.go("m");
    t.tap(Key::Down);
    for (it, v) in [(Item::Squelch, 7), (Item::Squelch, 2), (Item::Watch, 1), (Item::Theme, 1), (Item::Theme, 0), (Item::Power, 1), (Item::Power, 0)] {
        // (nothing but a key asks for a drawing here: Console's own writes redraw the whole screen)
        t.both(&format!("{it:?} {v}"), |r| {
            r.app.set_value(it, v);
            r.tap(Key::Down);
        });
        t.tap(Key::Up);
    }
    // the active slot's own rows, and the ones it greys
    for k in [Key::Exit, Key::Exit, Key::Menu, Key::Down, Key::Exit, Key::Exit, Key::Menu, Key::Down, Key::Down] {
        t.tap(k);
    }
    // a grey row's message comes and goes by itself, with moves under it
    for menu in ["m04", "m06", "m09"] {
        t.go(menu);
        for _ in 0..6 {
            t.tap(Key::Down);
            t.tap(Key::Menu);
            if !matches!(t.a.app.screen(), Screen::Group(_)) {
                t.tap(Key::Exit);
            }
            t.tap(Key::Down);
            t.both("5 s", |r| r.run(5_000));
        }
    }
}

/// Any keys at all, on any screen they lead to.
#[test]
fn random_keys_draw_what_a_full_redraw_does() {
    let _one = alone();
    let mut t = Two::new();
    let mut x: u32 = 0x1234_5678;
    let mut n = |m: usize| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as usize % m
    };
    let mut lists = 0;
    for step in 0..1500 {
        if step % 25 == 0 {
            t.go(MENUS[n(MENUS.len())]);
        }
        let k = [Key::Up, Key::Down, Key::Down, Key::Up, Key::Menu, Key::Exit, Key::Digit(n(10) as u8), Key::Down][n(8)];
        // (the screens with a clock or a sweep of their own aren't this test's)
        if !matches!(t.a.app.screen(), Screen::Quick | Screen::More | Screen::Group(_)) {
            t.go("m0");
        }
        lists += 1;
        if n(20) == 0 {
            t.both("7 s", |r| r.run(7_000));
        }
        t.tap(k);
    }
    assert_eq!(lists, 1500);
}
