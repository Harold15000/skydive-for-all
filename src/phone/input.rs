//! The commands of the model as gestures of a finger. Nothing waits here, since the gate is closed meanwhile: what there is to do is put in
//! the hands, one thing after another, and what they could not do is told the next time.

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::json;

use super::desktop::{PhoneDesktop, is_same, takes_text};
use super::hands::{Failed, Hands};
use super::link::{Element, Finger, Order, Trouble, mark};
use super::scroll::Scroll;
use crate::core::clock::now_ms;
use crate::core::commands::{KeyChord, Modifier, PUNCTUATION};
use crate::core::gate::{InputAction, InputSink};
use crate::core::geometry::Point;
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
    pub(super) hands: Arc<Hands>,
    desktop: Arc<PhoneDesktop>,
    log: Log,
    doing: Mutex<Doing>,
}

#[derive(Default)]
struct Doing {
    drag: Option<Drag>,
    /// The last thing that was asked for can bring another page.
    can_turn_the_page: bool,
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
        let [waits, moves, rests] = if self.carries { CARRY } else { SWIPE };
        let steps = self.way.len().saturating_sub(1).max(1) as f64;
        let mut finger: Finger = self.way.iter().enumerate().map(|(n, p)| (*p, waits + moves * n as f64 / steps)).collect();
        if let (Some(first), Some(last)) = (self.way.first(), self.way.last()) {
            finger.insert(0, (*first, 0.0));
            finger.push((*last, waits + moves + rests));
        }
        // Where it does not wait it would be twice at the same time.
        finger.dedup();
        Order::Touch { fingers: vec![finger], on: self.on }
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
        if let Some(failed) = self.hands.take_trouble() {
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
        let is_on_focus = self.desktop.seen_focus().is_some_and(|field| there.iter().any(|e| is_same(e, &field)));
        let touch = |fingers| Order::Touch { fingers, on: mark(&there).cloned() };
        let once = touch(vec![vec![(p, 0.0), (p, TAP_MS)]]);
        if is_again {
            self.hands.tap_again(once, touch(TWICE.map(|[down, up]| vec![(p, down), (p, up)]).to_vec()), is_on_focus);
        } else {
            self.hands.tap(once, is_on_focus);
        }
        Ok(())
    }

    fn hold(&self, p: Point) -> Result<(), Rejection> {
        let on = mark(&self.desktop.seen_at(p)?).cloned();
        self.move_on(Order::Touch { fingers: vec![vec![(p, 0.0), (p, HOLD_MS)]], on });
        Ok(())
    }

    fn scroll(&self, at: Point, lines: i32) -> Result<(), Rejection> {
        let there = self.desktop.seen_at(at)?;
        if lines != 0 {
            self.move_on(Order::Scroll(Scroll { at, lines, there }));
        }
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
        self.hands.put(Order::Key { key: key.into(), modifiers, into: self.desktop.seen_focus() });
        Ok(())
    }

    /// Asks for something after which there can be another page.
    fn move_on(&self, order: Order) {
        self.doing().can_turn_the_page = true;
        self.hands.put(order);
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
                let on = mark(&self.desktop.seen_at(*p)?).cloned();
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

    fn unwritten(&self) -> Option<usize> {
        self.hands.unwritten()
    }

    /// The core asks for it just before each input, and once before each request, with the image for the model in its hands. What the phone
    /// did not do is seen in that one, so it is no news for what the model says next. `keys_held` tells one from the other.
    fn check_listening(&self) -> Result<(), Rejection> {
        self.hands.see_trouble();
        Ok(())
    }

    /// The core asks for it before each command, and waits. On a phone nobody holds a key, but there is something to wait for: the next
    /// touch is decided with the image that there is then, and it has to show what the last one did.
    fn keys_held(&self) -> bool {
        self.hands.forget_seen_trouble();
        let mut doing = self.doing();
        if let Some(drag) = &mut doing.drag {
            // A drag goes on by itself. If another command begins with the finger down, and it has not moved, it was to pick something up.
            drag.carries |= drag.way.len() == 1;
            return false;
        }
        doing.can_turn_the_page && self.hands.is_settling()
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
        Trouble::Refused { status: 422, .. } => Rejection::Unavailable,
        _ => Rejection::InputFailed,
    }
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
    use super::super::bench::{DONE, LONG, ROWS, TITLE, bench, bench_with, center};
    use super::super::fake::{self, HOME, Item, SAFARI, What};
    use super::super::link::Link;
    use super::*;
    use crate::core::clock::sleep_ms;
    use crate::core::commands::{Command, Step};
    use crate::core::desktop::Desktop;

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

    /// Only there can it bring the menu of the field.
    #[test]
    fn it_is_known_whether_a_tap_falls_where_the_keyboard_is() {
        let mut bench = bench();
        let mut touches = |line: &str| {
            bench.does(line);
            let last = bench.phone.sink.hands.last().unwrap();
            bench.looks();
            last.is_on_focus
        };
        assert_eq!(["click 200 142", "click 200 142", "click 340 82", "click 200 142 double"].map(&mut touches), [false, true, false, true]);
    }

    /// Their pictures have no name, and are the same for whoever looks only at them.
    #[test]
    fn a_button_that_comes_in_the_place_of_another_is_not_touched() {
        fn shows(phone: &mut fake::Phone, name: &str) {
            phone.show(vec![Item::button(name, DONE), Item::new("Image", "", DONE).within(name)]);
        }
        let mut bench = bench_with(|phone| shows(phone, "Reply"));
        bench.fake.phone().before_the_next_order(|phone| shows(phone, "Delete"));
        bench.does("click 340 82");
        assert_eq!(bench.done(), [""; 0]);
        bench.looks();
        bench.does("click 340 82");
        assert_eq!(bench.done(), ["tap Delete"]);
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
        for keys in ["f5", "end", "pagedown", "insert", "printscreen", "menu"] {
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

    /// One that rubs out would do it in what is written somewhere else.
    #[test]
    fn a_key_is_for_the_field_that_had_the_keyboard_when_it_was_pressed() {
        for line in ["type x", "key backspace"] {
            let mut bench = bench_with(|phone| {
                let other = Item::field("Message", [16.0, 180.0, 370.0, 44.0]).with("See you at nine");
                phone.show(vec![Item::field("Title", TITLE).with("Milkk"), other, Item::button("Done", DONE)]);
                phone.keyboard_to("Title");
            });
            bench.fake.phone().before_the_next_order(|phone| phone.keyboard_to("Message"));
            bench.does(line);
            assert!(bench.done().is_empty(), "{line}");
            assert_eq!(bench.run("click 340 82").reason(), Some(Rejection::FocusChanged), "{line}");
            assert_eq!(bench.fake.phone().item("Message").value, "See you at nine");
        }
    }

    /// The keyboard of a form has the button that sends it, and nobody says which one of the page that is.
    #[test]
    fn return_is_only_for_the_person_where_something_pays() {
        const PAY: [f64; 4] = [16.0, 240.0, 370.0, 50.0];
        const UNDER_THE_KEYBOARD: [f64; 4] = [16.0, 700.0, 370.0, 50.0];
        const OUT_OF_THE_SCREEN: [f64; 4] = [16.0, 1_200.0, 370.0, 50.0];
        for (line, done) in [("key return", &[][..]), ("type 123\\n", &["type 123"]), ("click 335 843", &[])] {
            for place in [PAY, UNDER_THE_KEYBOARD, OUT_OF_THE_SCREEN] {
                let mut bench = bench_with(|phone| {
                    phone.open(SAFARI);
                    phone.show(vec![
                        Item::new("Document", "Checkout", [0.0, 100.0, 402.0, 774.0]),
                        Item::field("Security code", TITLE).within("Checkout"),
                        Item::button("Pay $20.00", place).within("Checkout"),
                    ]);
                    phone.keyboard_to("Security code");
                    phone.when_returned("Security code", |phone| phone.show(vec![Item::text("It is paid", TITLE)]));
                });
                bench.does(line);
                assert_eq!(bench.done(), done, "{line}");
                assert!(bench.fake.phone().find("It is paid").is_none(), "{line} {place:?}");
                assert_eq!(bench.run("click 200 142").reason(), Some(Rejection::SecureField), "{line}");
            }
        }
    }

    #[test]
    fn return_is_pressed_where_it_pays_nothing() {
        let pay = || Item::button("Pay $20.00", [16.0, 240.0, 370.0, 50.0]);
        // The page is drawn by another process than the address over it.
        let of_the_page = |item: Item, n: u32| Item { id: format!("5000.1.{n}"), ..item };
        for (what, page) in [
            ("nothing pays", vec![Item::field("Field", TITLE), Item::button("Sign in", DONE)]),
            ("it searches", vec![Item::search("Field", TITLE), pay()]),
            ("it is another line", vec![Item::field("Field", TITLE).with_lines(), pay()]),
            ("it is the address of a page", vec![Item::field("Field", TITLE), of_the_page(pay(), 1)]),
        ] {
            let mut bench = bench_with(|phone| {
                phone.open(SAFARI);
                phone.show(page.clone());
                phone.keyboard_to("Field");
            });
            bench.does("key return");
            bench.does("type lamps\\n");
            assert_eq!(bench.done(), ["key return", "type lamps", "key return"], "{what}");
        }
        // A field of the page can be of what pays there, and so can the page if no field has the keyboard.
        for has_field in [true, false] {
            let mut bench = bench_with(|phone| {
                phone.open(SAFARI);
                phone.show(vec![of_the_page(Item::field("Field", TITLE), 1), of_the_page(pay(), 2)]);
                if has_field {
                    phone.keyboard_to("Field");
                }
            });
            bench.does("key return");
            assert!(bench.done().is_empty(), "{has_field}");
        }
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

    /// It would take away the screen where the model can see that it was not done, and it would never know.
    #[test]
    fn an_app_does_not_open_over_what_was_not_done() {
        for is_shown in [false, true] {
            let mut bench = bench_with(|phone| phone.confirms_ms = 200.0);
            bench.fake.phone().refuse_next(409, "moved");
            bench.does("click 340 82");
            let from = now_ms();
            // The model has not seen it, though the image is there: it is still saying the same reply.
            while is_shown && bench.phone.sink.hands.unsettled().is_some() {
                assert!(now_ms() - from < LONG);
                sleep_ms(5.0);
            }
            assert_eq!(bench.run("open_app Settings").code(), Some("open_failed"), "{is_shown}");
            assert!(bench.done().is_empty());
            // Now it has.
            bench.looks();
            bench.does("open_app Settings");
            assert_eq!(bench.done(), ["open com.apple.Preferences"]);
        }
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
        bench.changes(|phone| phone.show(vec![Item::field("Title", TITLE)]));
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
            assert!(now_ms() - from < LONG);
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

    /// What the core has sent is only in a queue: how much of it is written, the phone says later.
    #[test]
    fn only_what_the_phone_has_written_is_said_to_be_typed() {
        let text = "one two three four five six seven ".repeat(6);
        let total = text.chars().count();
        // It refuses the first letters, or those that come after some, since the keyboard is somewhere else.
        for before in [0, 1] {
            let mut bench = bench_with(|phone| {
                phone.keyboard_to("Title");
                phone.confirms_ms = 60.0;
            });
            let fake = bench.fake.clone();
            let refuses = move || {
                assert!(before == 0 || fake.wait_for_orders(before));
                fake.phone().refuse_next(409, "moved");
            };
            let outcome = std::thread::scope(|scope| {
                if before == 0 {
                    refuses();
                } else {
                    scope.spawn(refuses);
                }
                bench.run(&format!("type {text}"))
            });
            bench.done();
            let written = bench.fake.phone().item("Title").value.chars().count();
            let said = outcome.for_model();
            assert_eq!(written > 0, before > 0, "{written}");
            assert_eq!(said.contains(&format!("only the first {written} of {total} characters were typed")), written > 0, "{said}");
            assert_eq!(said.contains("none of it was typed"), written == 0, "{said}");
        }
        // Nobody knows how much of it is there.
        let mut bench = bench_with(|phone| phone.keyboard_to("Title"));
        bench.fake.phone().refuse_next(504, "timeout");
        let said = bench.run(&format!("type {text}")).for_model();
        assert!(said.contains("look at the field") && !said.contains("characters were typed"), "{said}");
    }
}
