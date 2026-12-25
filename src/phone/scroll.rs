//! A scroll is a finger that goes up or down. It cannot always begin where it was asked for: by the edge that it goes to it has no room, on
//! the keyboard it would write a word, and a button that does not move with the page is pressed, or opens its menu, as soon as there is a
//! finger on it. So what there is where it goes down is looked at when its turn comes, and it begins where it only moves the page.

use super::link::{Element, Finger, Link, Order, Trouble, mark};
use crate::core::geometry::Point;

/// How long the finger waits before it goes, how long it takes, and how long it is still before it goes up. A scroll stops where the finger
/// does: without this last one, the page would go on by itself.
const SWEEP: [f64; 3] = [0.0, 220.0, 90.0];
/// How long the finger is up between two sweeps of the same scroll.
const LIFT_MS: f64 = 60.0;

/// How far a line of a scroll is.
const LINE: f64 = 28.0;
/// The most that a finger goes in one sweep.
const STRETCH: f64 = 420.0;
const MOST_SWEEPS: f64 = 10.0;
/// How close to the top and to the bottom it can be: beyond, the system takes the finger as one that calls its notices, or that goes to
/// the home screen.
const TOP: f64 = 60.0;
const BOTTOM: f64 = 40.0;
/// A finger that goes up this close to the button where it went down still presses it. Where nothing says that it moves, one that goes less
/// than this could be taken for a touch.
const SLIPS: f64 = 70.0;
/// What it gets to go if it cannot begin where it was asked for, at least and at most: with less, it does not get out of a row.
const ROOM: [f64; 2] = [130.0, 200.0];
/// Where it cannot begin, the next place is this far, towards the middle of the screen: what does not move with the page is by the edges.
const STEP: f64 = 48.0;
const MOST_PLACES: usize = 6;
/// What is left above the keyboard.
const GAP: f64 = 10.0;

/// So much of a page, up or down.
#[derive(Clone, Debug, PartialEq)]
pub struct Scroll {
    pub at: Point,
    /// More than zero: what is below comes, so that the finger goes up.
    pub lines: i32,
    /// What there was at that point, from the inside out, when it was asked for.
    pub there: Vec<Element>,
}

impl Scroll {
    /// What the finger has to do for it, on the phone as it is now.
    pub fn touch(&self, link: &Link) -> Result<Order, Trouble> {
        let look = link.look().map_or_else(|| link.state().map(|state| state.look), Ok)?;
        self.on(look.size.1, |p| link.at(p))
    }

    /// The same, on a screen this high. `at` says what there is at a point.
    fn on(&self, high: f64, at: impl Fn(Point) -> Result<Vec<Element>, Trouble>) -> Result<Order, Trouble> {
        let mut free = Free { top: TOP, bottom: high - BOTTOM, goes_up: self.lines > 0 };
        let mut y = self.begins(&free);
        let mut step = if y < (free.top + free.bottom) / 2.0 { STEP } else { -STEP };
        // Where nothing says that it moves: an app can draw all of it by itself.
        let mut bare = None;
        for _ in 0..MOST_PLACES {
            let p = Point::new(self.at.x, y);
            if free.room(y) < LINE {
                break;
            }
            let there = if p == self.at { self.there.clone() } else { at(p)? };
            if let Some(keys) = there.iter().filter(|e| is_keyboard(e)).map(|e| e.frame.y).reduce(f64::min) {
                (free.bottom, step) = (keys - GAP, -STEP);
                y = self.begins(&free);
                continue;
            }
            let is_bare = !there.iter().any(|e| moves(e) || e.is_control());
            if there.iter().any(moves) || (is_bare && p == self.at) {
                return Ok(self.sweeps(p, &there, free.room(y)));
            }
            if is_bare && free.room(y) >= SLIPS {
                bare.get_or_insert((p, there, free.room(y)));
            }
            let next = free.with(self.room(), y + step);
            if next == y {
                break;
            }
            y = next;
        }
        bare.map(|(p, there, room)| self.sweeps(p, &there, room)).ok_or_else(nowhere)
    }

    fn way(&self) -> f64 {
        f64::from(self.lines.unsigned_abs()) * LINE
    }

    /// What it needs, if it does not begin where it was asked for.
    fn room(&self) -> f64 {
        self.way().clamp(ROOM[0], ROOM[1])
    }

    /// Where it was asked for, if it has room to go from there. Otherwise, as close as it can.
    fn begins(&self, free: &Free) -> f64 {
        let y = self.at.y;
        let needs = self.way().max(least(&self.there, y, free.goes_up)).min(ROOM[1]);
        if (free.top..=free.bottom).contains(&y) && free.room(y) >= needs { y } else { free.with(self.room(), y) }
    }

    /// All of them from this place: the finger leaves the screen so that what is beyond comes.
    fn sweeps(&self, p: Point, there: &[Element], room: f64) -> Order {
        let least = least(there, p.y, self.lines > 0).min(room);
        let way = self.way().max(least);
        let times = (way / room.min(STRETCH)).ceil().min(MOST_SWEEPS);
        // Each of them gets out of the button that it begins on.
        let far = (way / times).max(least).min(room);
        let to = Point::new(p.x, if self.lines > 0 { p.y - far } else { p.y + far });
        let every = SWEEP.iter().sum::<f64>() + LIFT_MS;
        let fingers = (0..times as usize).map(|n| along(&[p, to], n as f64 * every, SWEEP)).collect();
        Order::Touch { fingers, on: mark(there).cloned() }
    }
}

/// The part of the screen where the finger can be, and which way it goes.
struct Free {
    top: f64,
    bottom: f64,
    goes_up: bool,
}

impl Free {
    /// How far it can go from here.
    fn room(&self, y: f64) -> f64 {
        if self.goes_up { y.min(self.bottom) - self.top } else { self.bottom - y.max(self.top) }
    }

    /// The closest place to this one from which it can go this far, if there is any.
    fn with(&self, room: f64, y: f64) -> f64 {
        if self.goes_up { y.max(self.top + room).min(self.bottom) } else { y.min(self.bottom - room).max(self.top) }
    }
}

/// What it has inside goes with the finger.
fn moves(e: &Element) -> bool {
    matches!(e.role.as_str(), "List" | "Pane" | "Document") || e.takes_lines
}

fn is_keyboard(e: &Element) -> bool {
    matches!(e.role.as_str(), "Key" | "Keyboard")
}

/// The least that a finger that goes down here has to go for nothing to be pressed.
fn least(there: &[Element], y: f64, goes_up: bool) -> f64 {
    const PRESSED: [&str; 7] = ["Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem", "ComboBox"];
    let out = |e: &Element| SLIPS + if goes_up { y - e.frame.y } else { e.frame.max_y() - y };
    let any = if there.iter().any(moves) { LINE } else { SLIPS };
    there.iter().filter(|e| PRESSED.contains(&e.role.as_str())).map(out).fold(any, f64::max)
}

/// Wherever it could begin there are keys, or buttons that do not move.
fn nowhere() -> Trouble {
    Trouble::Refused { status: 422, code: "nowhere".into(), message: "there is nothing to scroll there".into() }
}

/// A finger that goes down at `from` ms at the first of these points, passes by the others and goes up at the last one.
pub fn along(way: &[Point], from: f64, [waits, moves, rests]: [f64; 3]) -> Finger {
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::bench::{self, ROWS, bench, bench_with};
    use super::super::fake::Item;
    use super::*;
    use crate::core::rejection::Rejection;

    const HIGH: f64 = 874.0;

    /// As wide as the screen, from one height to another.
    fn element(role: &str, from: f64, to: f64) -> Element {
        bench::element(role, "Pay", [0.0, from, 402.0, to - from])
    }

    fn list() -> Element {
        element("List", 0.0, HIGH)
    }

    /// Something that does not move, over a page that does.
    fn over(role: &'static str, from: f64, to: f64) -> impl Fn(f64) -> Vec<Element> {
        move |y| if (from..to).contains(&y) { vec![element(role, from, to)] } else { vec![list()] }
    }

    /// Where the finger goes down and up each time, on a screen where there is this, and at which points it was looked at.
    type Went = (Result<Vec<(f64, f64)>, Trouble>, Vec<f64>);

    fn goes_on(high: f64, y: f64, lines: i32, there: impl Fn(f64) -> Vec<Element>) -> Went {
        let looked = RefCell::new(Vec::new());
        let at = |p: Point| {
            looked.borrow_mut().push(p.y);
            Ok(there(p.y))
        };
        let scroll = Scroll { at: Point::new(200.0, y), lines, there: there(y) };
        let went = scroll.on(high, at).map(|order| {
            let Order::Touch { fingers, .. } = order else { panic!("{order:?}") };
            for (n, finger) in fingers.iter().enumerate() {
                assert_eq!((finger.len(), finger[0].1, finger[2].1), (3, n as f64 * 370.0, n as f64 * 370.0 + 310.0));
                assert_eq!((finger[1].0, finger[0].0.x), (finger[2].0, 200.0), "it is still at the end");
            }
            fingers.iter().map(|finger| (finger[0].0.y, finger[2].0.y)).collect()
        });
        (went, looked.into_inner())
    }

    fn goes(y: f64, lines: i32, there: impl Fn(f64) -> Vec<Element>) -> Vec<(f64, f64)> {
        goes_on(HIGH, y, lines, there).0.unwrap()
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
        let all = |y: f64, lines: i32| goes(y, lines, |_| vec![list()]);
        // The one by default, and the most that can be asked for.
        assert_eq!(all(437.0, 5), [(437.0, 297.0)]);
        assert_eq!(all(480.0, 30), [(480.0, 60.0); 2]);
        assert_eq!(all(437.0, -15), [(437.0, 647.0); 2]);
        // By the edge that the finger goes to, it begins with room to go.
        assert_eq!(all(20.0, 3), [(190.0, 106.0)]);
        assert_eq!(all(870.0, -30), [(634.0, 802.0); 5]);
        assert_eq!(all(870.0, 1), [(834.0, 806.0)], "and it never goes down where the home screen is called");
        // On its side there is less than half of it.
        assert_eq!(goes_on(402.0, 200.0, 30, |_| vec![list()]).0, Ok(vec![(260.0, 92.0); 5]));
    }

    /// What is there was looked at when it was asked for.
    #[test]
    fn a_scroll_that_begins_where_it_was_asked_for_asks_nothing_else() {
        assert_eq!(goes_on(HIGH, 437.0, 5, |_| vec![list()]).1, [0.0; 0]);
        assert_eq!(goes_on(HIGH, 437.0, 5, |_| vec![]), (Ok(vec![(437.0, 297.0)]), vec![]), "an app can draw all that it has by itself");
        assert_eq!(goes_on(HIGH, 800.0, -3, |_| vec![list()]).1, [704.0], "from any other place, once");
    }

    /// iOS presses a button though the finger has left it, if it goes up near it.
    #[test]
    fn a_short_scroll_does_not_press_the_button_that_it_begins_on() {
        let end = |lines: i32, role: &str| goes(725.0, lines, |_| vec![element(role, 700.0, 750.0), list()])[0].1;
        assert_eq!((end(1, "ListItem"), end(-1, "ListItem")), (697.0, 753.0), "a row goes with its list");
        assert_eq!((end(1, "Button"), end(-1, "Button")), (630.0, 820.0));
        assert_eq!(end(10, "Button"), 725.0 - 280.0, "one that goes farther is as it was asked for");
        // Where nothing says that it moves, it could be a touch.
        assert_eq!(goes(437.0, 1, |_| vec![]), [(437.0, 367.0)]);
        // Each of the sweeps gets out of it.
        assert_eq!(goes(480.0, 16, |_| vec![list()]), [(480.0, 256.0); 2]);
        assert_eq!(goes(480.0, 16, |_| vec![element("Button", 300.0, 500.0), list()]), [(480.0, 230.0); 2]);
    }

    /// It would open its menu as soon as it is touched.
    #[test]
    fn a_scroll_does_not_begin_on_what_does_not_move_with_the_page() {
        assert_eq!(goes(800.0, -3, over("Button", 690.0, 740.0)), [(656.0, 740.0)]);
        assert_eq!(goes(870.0, 1, over("TabItem", 791.0, 874.0)), [(786.0, 758.0)]);
        // Also if it was asked for there.
        assert_eq!(goes(820.0, 5, over("TabItem", 791.0, 874.0)), [(772.0, 632.0)]);
        assert_eq!(goes(820.0, -5, over("TabItem", 791.0, 874.0)), [(694.0, 834.0)], "with room to go");
        assert_eq!(goes(82.0, 1, over("Button", 60.0, 104.0)), [(190.0, 162.0)]);
        // The title of a page is no button, and does not move either.
        assert_eq!(goes(20.0, 1, over("Text", 60.0, 200.0)), [(238.0, 210.0)]);
    }

    #[test]
    fn a_scroll_does_not_begin_on_the_keyboard() {
        let keys = |y: f64| if y < 568.0 { vec![list()] } else { vec![element("Key", 690.0, 752.0), element("Keyboard", 568.0, HIGH)] };
        assert_eq!(goes(700.0, 5, keys), [(558.0, 418.0)]);
        assert_eq!(goes(700.0, -5, keys), [(418.0, 558.0)]);
        assert_eq!(goes(560.0, -5, keys), [(560.0, 700.0)], "a finger that is down already writes nothing");
        // What the app puts above it does not move.
        let field = |y: f64| if (508.0..568.0).contains(&y) { vec![element("Edit", 508.0, 568.0)] } else { keys(y) };
        assert_eq!(goes(700.0, 5, field), [(462.0, 322.0)]);
    }

    #[test]
    fn where_there_is_nothing_to_scroll_nothing_is_touched() {
        for (high, there) in [(HIGH, element("Button", 0.0, HIGH)), (402.0, element("Keyboard", 40.0, 402.0))] {
            let (went, looked) = goes_on(high, 300.0, 5, |_| vec![there.clone()]);
            assert!(matches!(went, Err(Trouble::Refused { status: 422, .. })), "{went:?}");
            assert!(looked.len() < MOST_PLACES, "{looked:?}");
        }
        // Nor on a phone that does not say what there is.
        let gone = Trouble::Gone("the connection was cut off".into());
        let scroll = Scroll { at: Point::new(200.0, 870.0), lines: 5, there: vec![] };
        assert_eq!(scroll.on(HIGH, |_| Err(gone.clone())), Err(gone));
    }

    /// With the phone, that presses what the finger goes up near of.
    #[test]
    fn a_scroll_moves_the_page_and_presses_nothing() {
        let mut bench = bench_with(|phone| {
            phone.put(Item::button("Send", [16.0, 725.0, 370.0, 50.0]));
            for (n, tab) in ["Home", "Search"].iter().enumerate() {
                phone.put(Item::new("TabItem", tab, [201.0 * n as f64, 791.0, 201.0, 83.0]));
            }
            for name in ["Send", "Home", "Search", "Done"] {
                phone.when_touched(name, move |phone| phone.notice(&format!("{name} was pressed"), &["OK"]));
            }
        });
        for (line, offset) in [
            ("scroll 200 500 down 10", 280.0),
            ("scroll 200 800 up 3", 196.0),
            ("scroll 200 870 down 1", 224.0),
            ("scroll 200 750 down 1", 252.0),
            ("scroll 200 750 up 1", 224.0),
            ("scroll 340 82 down 1", 252.0),
        ] {
            bench.does(line);
            bench.looks();
            let phone = bench.fake.phone();
            assert_eq!((phone.item("Rows").offset, phone.over.len()), (offset, 0), "{line}");
        }
    }

    #[test]
    fn a_scroll_that_is_asked_for_on_the_keyboard_writes_nothing() {
        let mut bench = bench_with(|phone| phone.keyboard_to("Title"));
        bench.does("scroll 200 700 down 5");
        assert_eq!(bench.done(), ["swipe Rows"]);
        let phone = bench.fake.phone();
        assert_eq!((phone.item("Rows").offset, phone.item("Title").value.as_str()), (140.0, ""));
    }

    #[test]
    fn a_scroll_that_cannot_begin_anywhere_is_told_with_the_next_command() {
        let mut bench = bench_with(|phone| phone.show(vec![Item::button("7", [0.0, 0.0, 402.0, 874.0])]));
        bench.does("scroll 200 500 down 5");
        assert!(bench.done().is_empty() && bench.fake.orders().is_empty());
        assert_eq!(bench.run("scroll 200 500 down 5").reason(), Some(Rejection::Unavailable));
    }

    /// There was only a list without rows, and it is still there.
    #[test]
    fn what_comes_at_the_last_moment_is_not_touched() {
        for line in ["scroll 200 500 down 5", "click 200 500", "click 200 500 right", "drag 200 500 200 300"] {
            let mut bench = bench();
            bench.fake.phone().before_the_next_order(|phone| _ = phone.put(Item::button("Pay", ROWS).within("Rows")));
            bench.does(line);
            assert!(bench.done().is_empty(), "{line}: {:?}", bench.done());
            assert_eq!(bench.run("click 340 82").reason(), Some(Rejection::WindowChanged), "{line}");
        }
    }
}
