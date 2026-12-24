//! The commands of the model as gestures of a finger. Nothing waits here, since the gate is closed meanwhile: what there is to do is put in
//! the hands, one thing after another, and what they could not do is told the next time.

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::json;

use super::desktop::{PhoneDesktop, takes_text};
use super::hands::{Failed, Hands};
use super::link::{Element, Finger, Order, Trouble};
use crate::core::clock::now_ms;
use crate::core::commands::{KeyChord, Modifier, PUNCTUATION};
use crate::core::desktop::Desktop;
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::{Point, Rect};
use crate::core::log::Log;
use crate::core::rejection::Rejection;

/// How long the finger is down in a tap.
const TAP_MS: f64 = 50.0;
/// When it goes down and up in a double one.
const TWICE: [[f64; 2]; 2] = [[0.0, 40.0], [120.0, 160.0]];
/// What brings up the menu of something. iOS takes a finger for one that holds after half a second.
const HOLD_MS: f64 = 700.0;
/// A finger that goes from one place to another: how long it waits there first, how long it moves and how long it is still before it goes
/// up. Fast, what it leaves behind goes on by itself, as when a page is passed. To take something to another place it has to be picked up
/// first, and let go once it is there.
const SWIPE: [f64; 3] = [0.0, 220.0, 0.0];
const CARRY: [f64; 3] = [650.0, 400.0, 120.0];
/// A scroll stops where the finger stops: with it still for this long before it goes up, nothing goes on by itself.
const SCROLL: [f64; 3] = [0.0, 220.0, 90.0];
/// How long the finger is up between two sweeps of the same scroll.
const LIFT_MS: f64 = 60.0;

/// How far a line of a scroll is.
const LINE: f64 = 28.0;
/// The most that a finger goes in one sweep, and what it gets to move in even if what it has to start from is by the edge.
const STRETCH: f64 = 420.0;
const ROOM: f64 = 200.0;
const MOST_SWEEPS: f64 = 10.0;
/// How close to the top and to the bottom a scroll can be: beyond, the system takes the finger as one that calls its notices, or that goes
/// to the home screen.
const TOP: f64 = 60.0;
const BOTTOM: f64 = 40.0;
/// A finger that goes up this close to the button where it went down still presses it.
const SLIPS: f64 = 70.0;

/// From when the phone has done something, the most that the capture takes to say that the screen is still. It gives up a bit before.
const SETTLES_MS: f64 = 1_500.0;
/// What the phone gets to do it. Less than what the core waits for a key to be up.
const DONE_MS: f64 = 4_000.0;

/// The keys that a phone calls as the core does.
const SAME: [&str; 10] = ["return", "tab", "space", "backspace", "delete", "escape", "left", "right", "up", "down"];
/// With another one held, iOS does nothing with them.
const ERASE: [&str; 2] = ["backspace", "delete"];
/// What others of a computer write.
const WRITES: [(&str, &str); 7] = [
    ("numpadenter", "return"),
    ("plus", "+"),
    ("numpadplus", "+"),
    ("numpadminus", "-"),
    ("numpadmultiply", "*"),
    ("numpaddivide", "/"),
    ("numpaddecimal", "."),
];

pub struct PhoneInput {
    hands: Arc<Hands>,
    desktop: Arc<PhoneDesktop>,
    log: Log,
    doing: Mutex<Doing>,
}

#[derive(Default)]
struct Doing {
    drag: Option<Drag>,
    /// The last thing that was asked for can bring another page.
    can_turn_the_page: bool,
    /// What was not done, and could be seen when the core asked whether it can go on.
    seen: Option<Failed>,
}

/// A finger that goes from one place to another. The phone takes a gesture whole, so none of it is asked for until it is known where the
/// finger goes up.
struct Drag {
    /// What was where it goes down.
    on: Option<Element>,
    way: Vec<Point>,
    /// It is to pick something up, and to take it to another place.
    carries: bool,
}

impl Drag {
    fn through(mut self, p: Point) -> Drag {
        if self.way.last() != Some(&p) {
            self.way.push(p);
        }
        self
    }

    fn order(self) -> Order {
        Order::Touch { fingers: vec![along(&self.way, 0.0, if self.carries { CARRY } else { SWIPE })], on: self.on }
    }
}

impl PhoneInput {
    pub fn new(hands: Arc<Hands>, desktop: Arc<PhoneDesktop>, log: Log) -> PhoneInput {
        PhoneInput { hands, desktop, log, doing: Mutex::default() }
    }

    fn doing(&self) -> MutexGuard<'_, Doing> {
        self.doing.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether more can be asked for. What came of the last thing was not known when it was asked for: if the phone did not do it, it is
    /// told now, and what was going to come behind it does not.
    fn check(&self) -> Result<(), Rejection> {
        let seen = self.doing().seen.take();
        if let Some(failed) = seen.or_else(|| self.hands.take_trouble()) {
            let why = reason(&failed);
            self.log.write("phone_not_done", json!({"code": why.code(), "ago_ms": (now_ms() - failed.at).round()}));
            return Err(why);
        }
        if self.desktop.is_locked() { Err(Rejection::SessionLocked) } else { Ok(()) }
    }

    fn tap(&self, p: Point, is_again: bool) -> Result<(), Rejection> {
        let there = self.desktop.seen_at(p)?;
        // The keyboard comes up, and what comes next is to write. The desktop waits for it.
        self.doing().can_turn_the_page = !there.iter().any(takes_text);
        let touch = |fingers| Order::Touch { fingers, on: there.first().cloned() };
        let once = touch(vec![vec![(p, 0.0), (p, TAP_MS)]]);
        if is_again {
            self.hands.tap_again(once, touch(TWICE.map(|[down, up]| vec![(p, down), (p, up)]).to_vec()));
        } else {
            self.hands.tap(once);
        }
        Ok(())
    }

    fn hold(&self, p: Point) -> Result<(), Rejection> {
        let on = self.desktop.seen_at(p)?.first().cloned();
        self.move_on(Order::Touch { fingers: vec![vec![(p, 0.0), (p, HOLD_MS)]], on });
        Ok(())
    }

    fn scroll(&self, p: Point, lines: i32) -> Result<(), Rejection> {
        let there = self.desktop.seen_at(p)?;
        let fingers = sweeps(p, lines, self.desktop.display(), &there);
        let Some((from, _)) = fingers.first().map(|finger| finger[0]) else { return Ok(()) };
        // Away from the edge there can be something else.
        let on = there.first().filter(|_| from == p).cloned();
        self.move_on(Order::Touch { fingers, on });
        Ok(())
    }

    fn write(&self, text: &str) -> Result<(), Rejection> {
        let into = self.desktop.seen_focus().ok_or(Rejection::FocusChanged)?;
        if into.is_secure {
            return Err(Rejection::SecureField);
        }
        self.doing().can_turn_the_page = false;
        self.hands.put(Order::Type { text: text.into(), into: Some(into) });
        Ok(())
    }

    fn press(&self, chord: &KeyChord) -> Result<(), Rejection> {
        let modifiers = modifiers(chord);
        if chord.key == "home" && modifiers.is_empty() {
            self.move_on(Order::Home);
            return Ok(());
        }
        let key = key(&chord.key).filter(|key| modifiers.is_empty() || !ERASE.contains(key)).ok_or(Rejection::Unavailable)?;
        self.doing().can_turn_the_page = false;
        self.hands.put(Order::Key { key: key.into(), modifiers });
        Ok(())
    }

    /// Asks for something after which there can be another page.
    fn move_on(&self, order: Order) {
        self.doing().can_turn_the_page = true;
        self.hands.put(order);
    }

    /// The screen can still change with what was asked for last.
    fn is_settling(&self) -> bool {
        let is_in_time = |until: f64| now_ms() < until && !self.hands.has_failed();
        self.hands.unsettled().is_some_and(|last| is_in_time(last.done.map_or(last.at + DONE_MS, |done| done + SETTLES_MS)))
    }
}

impl InputSink for PhoneInput {
    fn perform(&self, action: &InputAction) -> Result<(), Rejection> {
        // Whatever happens, there is no drag after this one but the one that goes on.
        let drag = self.doing().drag.take();
        self.check()?;
        match action {
            InputAction::Click(p, times) => self.tap(*p, *times > 1),
            InputAction::RightClick(p) => self.hold(*p),
            // No finger is over a phone without touching it.
            InputAction::Move(_) => Ok(()),
            InputAction::DragDown(p) => {
                let on = self.desktop.seen_at(*p)?.first().cloned();
                self.doing().drag = Some(Drag { on, way: vec![*p], carries: false });
                Ok(())
            }
            InputAction::DragMove(p) => {
                self.doing().drag = drag.map(|drag| drag.through(*p));
                Ok(())
            }
            InputAction::DragUp(p) => {
                // Without one, it was forgotten: the finger has not gone down.
                if let Some(drag) = drag {
                    self.move_on(drag.through(*p).order());
                }
                Ok(())
            }
            InputAction::Scroll(p, lines) => self.scroll(*p, *lines),
            InputAction::Key(chord) => self.press(chord),
            InputAction::Text(text) => self.write(text),
        }
    }

    /// The core asks for it just before each input, and once before each request, with the image for the model in its hands. What the phone
    /// did not do is seen in that one, so it is no news for what the model says next. `keys_held` tells one from the other.
    fn check_listening(&self) -> Result<(), Rejection> {
        if let Some(failed) = self.hands.take_shown_trouble() {
            self.doing().seen = Some(failed);
        }
        Ok(())
    }

    /// The core asks for it before each command, and waits. On a phone nobody holds a key, but there is something to wait for: the next
    /// touch is decided with the image that there is then, and it has to show what the last one did.
    fn keys_held(&self) -> bool {
        let mut doing = self.doing();
        doing.seen = None;
        if let Some(drag) = &mut doing.drag {
            // A drag goes on by itself. If another command begins with the finger down, and it has not moved, it was to pick something up.
            drag.carries |= drag.way.len() == 1;
            return false;
        }
        doing.can_turn_the_page && self.is_settling()
    }

    fn forget(&self) {
        *self.doing() = Doing::default();
        self.hands.forget();
    }
}

/// What the core calls it when the phone does not do something.
fn reason(failed: &Failed) -> Rejection {
    match &failed.trouble {
        trouble if trouble.is_locked() => Rejection::SessionLocked,
        Trouble::Refused { status: 403, .. } => Rejection::SecureField,
        Trouble::Refused { status: 409, .. } if failed.writes => Rejection::FocusChanged,
        Trouble::Refused { status: 409, .. } => Rejection::WindowChanged,
        _ => Rejection::InputFailed,
    }
}

/// A finger that goes down at `from` ms at the first of these points, passes by the others and goes up at the last one.
fn along(way: &[Point], from: f64, [waits, moves, rests]: [f64; 3]) -> Finger {
    let steps = way.len().saturating_sub(1).max(1) as f64;
    let at = |n: usize| from + waits + moves * n as f64 / steps;
    let mut finger: Finger = way.iter().enumerate().map(|(n, p)| (*p, at(n))).collect();
    if let (Some(first), Some(last)) = (way.first(), way.last()) {
        finger.insert(0, (*first, from));
        finger.push((*last, from + waits + moves + rests));
    }
    // Where it does not wait it would be twice at the same time.
    finger.dedup();
    finger
}

/// The sweeps of a scroll at this point, all from the same place: the finger goes up so that what is below comes. If the point is by the
/// edge that it goes to, they begin farther from it.
fn sweeps(p: Point, lines: i32, screen: Rect, there: &[Element]) -> Vec<Finger> {
    if lines == 0 {
        return Vec::new();
    }
    let goes_up = lines > 0;
    let way = (f64::from(lines.unsigned_abs()) * LINE).max(way_out(p, goes_up, there));
    let (top, bottom, least) = (screen.y + TOP, screen.max_y() - BOTTOM, way.min(ROOM));
    let (from, room) = if goes_up {
        let from = p.y.max(top + least).min(bottom);
        (from, from - top)
    } else {
        let from = p.y.min(bottom - least).max(top);
        (from, bottom - from)
    };
    let times = (way / room.min(STRETCH)).ceil().min(MOST_SWEEPS);
    let far = (way / times).min(room);
    let ends = [from, if goes_up { from - far } else { from + far }].map(|y| Point::new(p.x, y));
    let every = SCROLL.iter().sum::<f64>() + LIFT_MS;
    (0..times as usize).map(|n| along(&ends, n as f64 * every, SCROLL)).collect()
}

/// How far a finger that goes down here has to go so as not to press the button that is under it.
fn way_out(p: Point, goes_up: bool, there: &[Element]) -> f64 {
    let is_pressed = |e: &&Element| ["Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem"].contains(&e.role.as_str());
    let out = |e: &Element| SLIPS + if goes_up { p.y - e.frame.y } else { e.frame.max_y() - p.y };
    there.iter().filter(is_pressed).map(out).fold(0.0, f64::max).min(STRETCH)
}

/// How the phone calls this key, or what it writes. None: a phone has nothing like it.
fn key(name: &str) -> Option<&str> {
    let written = PUNCTUATION.iter().map(|(character, name)| (*name, *character)).chain(WRITES);
    let written = written.into_iter().find(|(known, _)| *known == name).map(|(_, writes)| writes);
    let digit = name.strip_prefix("numpad").filter(|digit| digit.len() == 1);
    written.or(digit).or_else(|| Some(name).filter(|name| SAME.contains(name) || name.chars().count() == 1))
}

/// The model writes the shortcuts of a Mac, and outside of one the core reads its Cmd as Ctrl: both are the Cmd of the phone.
fn modifiers(chord: &KeyChord) -> Vec<&'static str> {
    let is_held = |any: &[Modifier]| any.iter().any(|modifier| chord.modifiers.contains(modifier));
    let all = [("cmd", &[Modifier::Ctrl, Modifier::Win][..]), ("option", &[Modifier::Alt]), ("shift", &[Modifier::Shift])];
    all.into_iter().filter(|(_, any)| is_held(any)).map(|(name, _)| name).collect()
}

#[cfg(test)]
mod tests {
    use super::super::fake::{self, Fake, HOME, Item, NOTES, What};
    use super::super::link::{Address, Link, Place};
    use super::super::{Phone, SETTLE_MS, connect};
    use super::*;
    use crate::core::clock::sleep_ms;
    use crate::core::commands::{Command, Step};
    use crate::core::desktop::Outcome;
    use crate::core::executor::{Around, Executor, StepContext};
    use crate::core::gate::Gate;
    use crate::core::os::Os;
    use crate::core::screen::settled;

    const TITLE: [f64; 4] = [16.0, 120.0, 370.0, 44.0];
    const DONE: [f64; 4] = [300.0, 60.0, 80.0, 44.0];
    const ROWS: [f64; 4] = [0.0, 200.0, 402.0, 600.0];
    const LONG: f64 = 8_000.0;

    /// The phone, and the core with what a model says.
    struct Bench {
        fake: Arc<Fake>,
        phone: Phone,
        gate: Arc<Gate>,
        exec: Executor,
        ctx: StepContext,
    }

    /// Notes in front, with a field, a button and a long list, and a model that has just seen it.
    fn bench() -> Bench {
        bench_with(|_| {})
    }

    fn bench_with(also: impl FnOnce(&mut fake::Phone)) -> Bench {
        let fake = Fake::start();
        {
            let mut phone = fake.phone();
            phone.open(NOTES);
            phone.show(vec![Item::field("Title", TITLE), Item::button("Done", DONE), Item::list("Rows", ROWS, 3_000.0)]);
            also(&mut phone);
        }
        let address = Address { place: Place::Local(fake.port()), token: fake.token().into(), apps: Vec::new(), file: None };
        let phone = connect(address, &Log::none()).unwrap();
        let gate = Arc::new(Gate::new());
        let run = gate.advance(false, false);
        gate.accept(run);
        let exec = Executor::new(phone.sink.clone(), gate.clone(), phone.desktop.clone(), phone.frames.clone(), Os::Mac);
        let ctx = seen(&phone, run, 1, now_ms());
        Bench { fake, phone, gate, exec, ctx }
    }

    /// What a model knows when it gets an image of after this time.
    fn seen(phone: &Phone, run: u64, turn: usize, after: f64) -> StepContext {
        let desktop = &phone.desktop;
        StepContext {
            run,
            turn,
            frame: settled(&*phone.frames, after, None, LONG, &|| false).unwrap(),
            windows: Arc::new(desktop.windows()),
            front: desktop.front_app().map(|app| app.pid),
            focus: desktop.focused_element(),
            around: Around { in_front: desktop.front_window(), ..Around::default() },
        }
    }

    impl Bench {
        /// A line of the reply of the model.
        fn run(&mut self, line: &str) -> Outcome {
            self.exec.perform(&Step::parse(line).unwrap(), &self.ctx)
        }

        /// A line that has to go out, or why it does not.
        fn does(&mut self, line: &str) {
            let outcome = self.run(line);
            assert!(outcome.ran(), "{line}: {outcome:?}");
        }

        /// The reply is over, and the model gets another image.
        fn looks(&mut self) {
            let after = self.phone.sink.hands.last().map_or(0.0, |last| last.at) + SETTLE_MS;
            self.ctx = seen(&self.phone, self.ctx.run, self.ctx.turn + 1, after.max(now_ms()));
            self.phone.sink.check_listening().unwrap();
        }

        /// All that the phone has done, once it has nothing else to do.
        fn done(&self) -> Vec<String> {
            assert!(self.phone.sink.hands.rest(false, LONG));
            self.fake.done()
        }

        /// The fingers of the last touch.
        fn fingers(&self) -> Vec<Vec<[f64; 3]>> {
            assert!(self.phone.sink.hands.rest(false, LONG));
            let What::Touch { fingers, .. } = self.fake.orders().pop().unwrap().what else { panic!("it is not a touch") };
            fingers
        }
    }

    fn center([x, y, w, h]: [f64; 4]) -> Point {
        Point::new(x + w / 2.0, y + h / 2.0)
    }

    #[test]
    fn a_click_is_a_tap_and_a_double_one_is_one_gesture() {
        let mut bench = bench();
        bench.does("click 340 82");
        bench.looks();
        bench.does("click 340 82 double");
        bench.looks();
        bench.does("click 340 82 right");
        assert_eq!(bench.done(), ["tap Done", "double Done", "hold Done"]);
        assert!(bench.fake.orders().iter().all(|order| matches!(&order.what, What::Touch { on: Some(on), .. } if on["label"] == "Done")));
    }

    /// Both come to the hands in the same way: only what the core asks in between tells one from the other.
    #[test]
    fn to_hold_and_let_go_somewhere_else_is_not_to_swipe() {
        let mut bench = bench();
        bench.does("drag 340 82 100 90");
        bench.looks();
        let swipe = bench.fingers();
        bench.does("hold 340 82");
        bench.does("release 100 90");
        let carry = bench.fingers();
        assert_eq!(bench.done(), ["swipe Done", "drag Done"]);
        let ends = |finger: &[[f64; 3]]| (finger[0], finger[finger.len() - 1]);
        assert_eq!((swipe.len(), ends(&swipe[0])), (1, ([340.0, 82.0, 0.0], [100.0, 90.0, 220.0])));
        assert_eq!((carry.len(), ends(&carry[0])), (1, ([340.0, 82.0, 0.0], [100.0, 90.0, 1_170.0])));
        assert!(swipe[0].len() > 5, "it goes through the points that it is given: {swipe:?}");
    }

    #[test]
    fn what_is_held_and_let_go_in_the_same_place_is_a_long_touch() {
        let mut bench = bench();
        bench.does("hold 340 82");
        bench.does("release 340 82");
        assert_eq!(bench.done(), ["hold Done"]);
    }

    #[test]
    fn a_scroll_stops_where_the_finger_does() {
        let mut bench = bench();
        bench.does("scroll 200 500 down 10");
        assert_eq!(bench.done(), ["swipe Rows"]);
        bench.looks();
        assert_eq!(bench.fake.phone().item("Rows").offset, 280.0);
        bench.does("scroll 200 500 up 5");
        bench.looks();
        assert_eq!(bench.fake.phone().item("Rows").offset, 140.0);
    }

    #[test]
    fn a_long_scroll_is_several_sweeps_away_from_the_edges() {
        let screen = Rect::new(0.0, 0.0, 402.0, 874.0);
        let all = |y: f64, lines: i32| -> Vec<(f64, f64)> {
            let fingers = sweeps(Point::new(200.0, y), lines, screen, &[]);
            for (n, finger) in fingers.iter().enumerate() {
                assert_eq!((finger.len(), finger[0].1, finger[2].1), (3, n as f64 * 370.0, n as f64 * 370.0 + 310.0));
                assert_eq!((finger[1].0, finger[0].0.x), (finger[2].0, 200.0), "it is still at the end");
            }
            fingers.iter().map(|finger| (finger[0].0.y, finger[2].0.y)).collect()
        };
        // The one by default, and the most that can be asked for.
        assert_eq!(all(437.0, 5), [(437.0, 297.0)]);
        assert_eq!(all(480.0, 30), [(480.0, 60.0); 2]);
        assert_eq!(all(437.0, -15), [(437.0, 647.0); 2]);
        // By the edge that the finger goes to, it begins with room to move.
        assert_eq!(all(20.0, 3), [(144.0, 60.0)]);
        assert_eq!(all(870.0, -30), [(634.0, 802.0); 5]);
        assert_eq!(all(870.0, 1), [(834.0, 806.0)], "and it never goes down where the home screen is called");
        assert_eq!(all(437.0, 0), []);
        // On its side there is less than half of it.
        let short = sweeps(Point::new(400.0, 200.0), 30, Rect::new(0.0, 0.0, 874.0, 402.0), &[]);
        assert!(short.len() == 5 && short.iter().flatten().all(|(p, _)| (60.0..=362.0).contains(&p.y)), "{short:?}");
    }

    /// iOS presses a button though the finger has left it, if it goes up near it.
    #[test]
    fn a_short_scroll_does_not_press_the_button_that_it_begins_on() {
        let screen = Rect::new(0.0, 0.0, 402.0, 874.0);
        let end = |lines: i32, role: &str| {
            let there = Element {
                id: "1".into(),
                role: role.into(),
                label: "Pay".into(),
                frame: Rect::new(16.0, 700.0, 370.0, 50.0),
                is_enabled: true,
                is_selected: false,
                is_secure: false,
                takes_lines: false,
            };
            sweeps(Point::new(200.0, 725.0), lines, screen, &[there])[0][2].0.y
        };
        assert_eq!((end(1, "Text"), end(-1, "Text")), (697.0, 753.0));
        assert_eq!((end(1, "Button"), end(-1, "Button")), (630.0, 820.0));
        assert_eq!(end(10, "Button"), 725.0 - 280.0, "one that goes farther is as it was asked for");
    }

    #[test]
    fn the_keys_of_a_computer_are_told_as_the_phone_calls_them() {
        let told = |keys: &str| {
            let Command::Key(chord) = Step::parse(&format!("key {keys}")).unwrap().command else { panic!("{keys}") };
            key(&chord.key).map(|key| [modifiers(&chord), vec![key]].concat().join("+"))
        };
        let same = ["return", "backspace", "left", "a", "7"].map(|name| told(name).is_some_and(|key| key == name));
        assert_eq!(same, [true; 5]);
        for (keys, key) in [("comma", ","), ("numpad5", "5"), ("plus", "+"), ("numpadenter", "return"), ("numpaddivide", "/")] {
            assert_eq!(told(keys).as_deref(), Some(key), "{keys}");
        }
        // As the model writes the shortcuts of a Mac, and as the core reads them where there is no Cmd.
        for keys in ["cmd+a", "command+a", "ctrl+a", "control+a", "meta+a"] {
            assert_eq!(told(keys).as_deref(), Some("cmd+a"), "{keys}");
        }
        assert_eq!(told("cmd+shift+z").as_deref(), Some("cmd+shift+z"));
        assert_eq!(told("alt+left").as_deref(), Some("option+left"));
        assert_eq!(told("shift+numpadenter").as_deref(), Some("shift+return"));
        for keys in ["f5", "end", "pagedown", "insert", "printscreen", "menu", "win"] {
            assert_eq!(told(keys), None, "{keys}");
        }
    }

    #[test]
    fn keys_and_text_go_to_the_field_that_has_the_keyboard() {
        let mut bench = bench_with(|phone| phone.keyboard_to("Title"));
        bench.does("type Buy milk");
        bench.does("key cmd+a");
        bench.does("type Bread");
        bench.does("key return");
        // It is told now what a phone does not have, or does nothing with.
        for line in ["key f5", "key cmd+backspace", "key shift+delete"] {
            assert_eq!(bench.run(line).reason(), Some(Rejection::Unavailable), "{line}");
        }
        bench.does("key home");
        assert_eq!(bench.done(), ["type Buy milk", "key cmd+a", "type Bread", "key return", "home"]);
        assert!(bench.fake.wait_for(|phone| phone.app().id == HOME));
        let orders = bench.fake.orders();
        assert!(matches!(&orders[0].what, What::Type { into: Some(into), .. } if into["label"] == "Title"));
    }

    #[test]
    fn nothing_is_written_if_nothing_has_the_keyboard() {
        let mut bench = bench();
        assert_eq!(bench.run("type Buy milk").reason(), Some(Rejection::FocusChanged));
        assert_eq!(bench.done(), [""; 0]);
    }

    #[test]
    fn what_the_phone_did_not_do_is_told_with_the_next_command() {
        let bench = bench_with(|phone| phone.keyboard_to("Title"));
        let writes = |text: &str| InputAction::Text(text.into());
        let done = center(DONE);
        for (status, first, why) in [
            (409, InputAction::Click(done, 1), Rejection::WindowChanged),
            (409, writes("Milk"), Rejection::FocusChanged),
            (403, writes("Milk"), Rejection::SecureField),
            (423, InputAction::Click(done, 1), Rejection::SessionLocked),
            (500, InputAction::Click(done, 1), Rejection::InputFailed),
        ] {
            bench.fake.phone().refuse_next(status, "odd");
            // What the core asks before each one.
            bench.phone.desktop.target(done);
            bench.phone.desktop.focus();
            let sink = &bench.phone.sink;
            sink.perform(&first).unwrap();
            assert!(sink.hands.rest(false, LONG));
            assert_eq!(sink.perform(&writes("Bread")), Err(why), "{status}");
            // Only once: from there on the model knows it.
            bench.phone.desktop.windows();
            assert_eq!(sink.perform(&InputAction::Move(done)), Ok(()), "{status}");
        }
        assert_eq!(bench.done(), [""; 0]);
    }

    /// The model has seen it in the image, and what it says now is for what there is there.
    #[test]
    fn what_was_not_done_before_an_image_is_no_news_after_it() {
        let mut bench = bench();
        bench.fake.phone().before_the_next_order(|phone| phone.notice("Notes would like to use your location", &["Allow", "Don't Allow"]));
        bench.does("click 340 82");
        bench.looks();
        bench.does("click 200 502");
        bench.looks();
        // Nor if nothing has changed on the screen, or if something else is done first.
        bench.fake.phone().refuse_next(409, "moved");
        bench.does("click 340 82");
        bench.looks();
        bench.does("open_app Settings");
        bench.looks();
        bench.does("key home");
        assert_eq!(bench.done(), ["tap Don't Allow", "open com.apple.Preferences", "home"]);
    }

    /// However long it takes, and though there has been an image since.
    #[test]
    fn what_was_not_done_is_told_to_what_comes_behind_it_in_the_same_reply() {
        let mut bench = bench();
        // The phone is doing something else for two seconds, and it does not get to this.
        let busy = Order::Touch { fingers: vec![vec![(center(ROWS), 0.0), (center(ROWS), 2_000.0)]], on: None };
        let link = Link::with(&bench.fake);
        let other = std::thread::spawn(move || link.order(&busy));
        assert!(bench.fake.wait_for_orders(1));
        bench.fake.phone().later(200.0, |phone| phone.refuse_next(504, "timeout"));
        let from = now_ms();
        bench.does("click 340 82");
        while bench.phone.sink.hands.unsettled().is_some() {
            assert!(now_ms() - from < LONG);
            sleep_ms(5.0);
        }
        assert!(now_ms() - from > 1_500.0);
        assert_eq!(bench.run("click 200 142").reason(), Some(Rejection::InputFailed));
        // Whatever comes after that knows it.
        bench.does("click 200 142");
        other.join().unwrap().unwrap();
        assert_eq!(bench.done(), ["hold Rows", "tap Title"]);
    }

    #[test]
    fn nothing_is_asked_of_a_locked_phone() {
        let mut bench = bench();
        bench.fake.phone().is_locked = true;
        assert_eq!(bench.phone.desktop.target(center(DONE)).element, None);
        assert_eq!(bench.phone.sink.perform(&InputAction::Click(center(DONE), 1)), Err(Rejection::SessionLocked));
        assert!(!bench.run("click 340 82").ran());
        assert!(bench.fake.orders().is_empty());
    }

    #[test]
    fn a_drag_that_is_stopped_half_way_never_begins() {
        let bench = bench();
        let sink: Arc<dyn InputSink> = bench.phone.sink.clone();
        bench.phone.desktop.target(center(DONE));
        let run = bench.ctx.run;
        bench.gate.post(&InputAction::DragDown(center(DONE)), run, &sink).unwrap();
        bench.gate.post(&InputAction::DragMove(Point::new(200.0, 82.0)), run, &sink).unwrap();
        bench.gate.advance(false, true);
        assert_eq!(bench.gate.post(&InputAction::DragMove(Point::new(100.0, 82.0)), run, &sink), Err(Rejection::Superseded));
        sleep_ms(100.0);
        assert!(bench.fake.orders().is_empty());
        assert!(!sink.keys_held());
    }

    /// The core decides by looking at the last image, and a phone takes its time to change it.
    #[test]
    fn a_second_touch_is_decided_with_what_the_first_one_did() {
        let mut bench = bench_with(|phone| {
            phone.confirms_ms = 100.0;
            // The page that comes has something else in the place of the field.
            let another = |phone: &mut fake::Phone| phone.show(vec![Item::button("Delete all", TITLE)]);
            phone.when_touched("Done", move |phone| phone.later(200.0, another));
        });
        bench.does("click 340 82");
        assert_eq!(bench.run("click 200 142").code(), Some("stale"));
        assert_eq!(bench.done(), ["tap Done"]);
        // And with the field, nothing waits: it is to write there.
        bench.looks();
        bench.fake.phone().show(vec![Item::field("Title", TITLE)]);
        bench.looks();
        bench.does("click 200 142");
        assert!(!bench.phone.sink.keys_held());
    }

    #[test]
    fn a_phone_that_says_nothing_does_not_hold_the_core_for_ever() {
        let bench = bench();
        bench.phone.desktop.target(center(DONE));
        bench.fake.mute(true);
        let sink = &bench.phone.sink;
        sink.perform(&InputAction::Click(center(DONE), 1)).unwrap();
        let from = now_ms();
        while sink.keys_held() {
            assert!(now_ms() - from < DONE_MS + 500.0);
            sleep_ms(10.0);
        }
        assert!(now_ms() - from > 200.0, "it does wait");
        bench.fake.mute(false);
    }

    /// The keyboard covers a third of what the model saw, and what is over it is still as it was.
    #[test]
    fn a_form_is_filled_in_one_reply_with_the_keyboard_coming_up_in_the_middle() {
        const AMOUNT: [f64; 4] = [16.0, 180.0, 370.0, 44.0];
        let mut bench = bench_with(|phone| {
            phone.slow_as_a_real_one();
            phone.show(vec![Item::field("Title", TITLE), Item::field("Amount", AMOUNT), Item::button("Done", DONE)]);
            phone.when_touched("Title", |phone| phone.later(100.0, |phone| phone.keyboard_to("Title")));
        });
        for line in ["click 200 142", "type Milk", "click 200 202", "type 2 litres", "click 340 82"] {
            bench.does(line);
        }
        assert_eq!(bench.done(), ["tap Title", "type Milk", "tap Amount", "type 2 litres", "tap Done"]);
    }
}
