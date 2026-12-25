//! A scroll is a finger that goes up or down. It cannot always begin where it was asked for: by the edge that it goes to it has no room, on
//! the keyboard it would write a word, and a button that does not move with the page is pressed, or opens its menu, as soon as there is a
//! finger on it. So what there is where it goes down is looked at when its turn comes, and it begins where it only moves the page. Nor does
//! it end on the keyboard: many apps take it away from a finger that goes down to it, and then there is nothing to write in.

use super::link::{Element, Finger, Link, Order, Trouble, mark};
use crate::core::geometry::Point;

/// What a finger goes before iOS knows that it moves the page, if it begins slowly. The page goes that much less, each time.
const LOST: f64 = 12.0;
/// When the finger has gone that far, when it gets to the end, when it has gone back a point from there and when it is there again, in ms.
const SWEEP: [f64; 4] = [34.0, 200.0, 220.0, 240.0];
/// How long the finger is up between two sweeps of the same scroll.
const LIFT_MS: f64 = 60.0;

/// How far a line of a scroll is.
const LINE: f64 = 28.0;
/// The most that the page goes in one sweep.
const STRETCH: f64 = 420.0;
const MOST_SWEEPS: f64 = 10.0;
/// How close to the top and to the bottom it can be: beyond, the system takes the finger as one that calls its notices, or that goes to
/// the home screen.
const TOP: f64 = 60.0;
const BOTTOM: f64 = 40.0;
/// A finger that goes up 70 points from the button where it went down, or less, still presses it. Where nothing says that it moves, one
/// that goes less than that could be taken for a touch. This is what the page goes with one that gets away.
const AWAY: f64 = 70.0 - LOST;
/// What the page gets to go if it cannot begin where it was asked for, at least and at most: with less, it does not get out of a row.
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
        let bottom = look.size.1 - BOTTOM;
        self.above(link.keyboard().map_or(bottom, |keys| bottom.min(keys.y - GAP)), |p| link.at(p))
    }

    /// The same, with a finger that does not go lower than this. `at` says what there is at a point.
    fn above(&self, bottom: f64, at: impl Fn(Point) -> Result<Vec<Element>, Trouble>) -> Result<Order, Trouble> {
        let mut free = Free { top: TOP, bottom, goes_up: self.lines > 0 };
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
            // It has come out since the last picture.
            if let Some(keys) = there.iter().filter(|e| is_keyboard(e)).map(|e| e.frame.y).reduce(f64::min) {
                (free.bottom, step) = (keys - GAP, -STEP);
                y = self.begins(&free);
                continue;
            }
            let is_bare = !there.iter().any(|e| moves(e) || e.is_control());
            if there.iter().any(moves) || (is_bare && p == self.at) {
                return Ok(self.sweeps(p, &there, free.room(y)));
            }
            if is_bare && free.room(y) >= AWAY {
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
        let by = if self.lines > 0 { -far } else { far };
        let fingers = (0..times as usize).map(|n| sweep(p, by, n as f64 * (SWEEP[3] + LIFT_MS))).collect();
        Order::Touch { fingers, on: mark(there).cloned() }
    }
}

/// A finger that goes down here at `from` ms and moves the page this far, up if it is less than zero.
///
/// It trembles before it goes up, and that is what stops the page there. To be still would not: iOS hears nothing of a finger that is
/// still, and the page would go on by itself as fast as it went.
fn sweep(p: Point, by: f64, from: f64) -> Finger {
    let at = |far: f64, ms: f64| (Point::new(p.x, p.y + far.copysign(by)), from + ms);
    let end = LOST + by.abs();
    let [slow, there, back, again] = SWEEP;
    vec![at(0.0, 0.0), at(LOST, slow), at(end, there), at(end - 1.0, back), at(end, again)]
}

/// The part of the screen where the finger can be, and which way it goes.
struct Free {
    top: f64,
    bottom: f64,
    goes_up: bool,
}

impl Free {
    /// How far the page can go with a finger that goes down here.
    fn room(&self, y: f64) -> f64 {
        let way = if self.goes_up { y.min(self.bottom) - self.top } else { self.bottom - y.max(self.top) };
        way - LOST
    }

    /// The closest place to this one from which the page can go this far, if there is any.
    fn with(&self, room: f64, y: f64) -> f64 {
        let way = room + LOST;
        if self.goes_up { y.max(self.top + way).min(self.bottom) } else { y.min(self.bottom - way).max(self.top) }
    }
}

/// What it has inside goes with the finger.
fn moves(e: &Element) -> bool {
    matches!(e.role.as_str(), "List" | "Pane" | "Document") || e.takes_lines
}

fn is_keyboard(e: &Element) -> bool {
    matches!(e.role.as_str(), "Key" | "Keyboard")
}

/// The least that the page has to go for a finger that goes down here to press nothing.
fn least(there: &[Element], y: f64, goes_up: bool) -> f64 {
    const PRESSED: [&str; 7] = ["Button", "Hyperlink", "MenuItem", "CheckBox", "RadioButton", "TabItem", "ComboBox"];
    let out = |e: &Element| AWAY + if goes_up { y - e.frame.y } else { e.frame.max_y() - y };
    let any = if there.iter().any(moves) { LINE } else { AWAY };
    there.iter().filter(|e| PRESSED.contains(&e.role.as_str())).map(out).fold(any, f64::max)
}

/// Wherever it could begin there are keys, or buttons that do not move.
fn nowhere() -> Trouble {
    Trouble::Refused { status: 422, code: "nowhere".into(), message: "there is nothing to scroll there".into() }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::bench::{self, ROWS, bench, bench_with};
    use super::super::fake::Item;
    use super::*;
    use crate::core::clock::sleep_ms;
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
        let went = scroll.above(high - BOTTOM, at).map(|order| {
            let Order::Touch { fingers, .. } = order else { panic!("{order:?}") };
            let way = if lines > 0 { -1.0 } else { 1.0 };
            for (n, finger) in fingers.iter().enumerate() {
                let (from, to) = (finger[0].0.y, finger[4].0.y);
                let went: Vec<_> = finger.iter().map(|(p, ms)| (p.x, p.y, ms - n as f64 * 300.0)).collect();
                let is_slow_and_trembles = [(from, 0.0), (from + way * 12.0, 34.0), (to, 200.0), (to - way, 220.0), (to, 240.0)];
                assert_eq!(went, is_slow_and_trembles.map(|(y, ms)| (200.0, y, ms)));
            }
            fingers.iter().map(|finger| (finger[0].0.y, finger[4].0.y)).collect()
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
        // The one by default, and the most that can be asked for. A finger goes 12 points more than the page, each time.
        assert_eq!(all(437.0, 5), [(437.0, 285.0)]);
        assert_eq!(all(492.0, 30), [(492.0, 60.0); 2]);
        assert_eq!(all(491.0, 30), [(491.0, 199.0); 3]);
        assert_eq!(all(437.0, -15), [(437.0, 659.0); 2]);
        // By the edge that the finger goes to, it begins with room to go.
        assert_eq!(all(20.0, 3), [(202.0, 106.0)]);
        assert_eq!(all(870.0, -30), [(622.0, 802.0); 5]);
        assert_eq!(all(870.0, 1), [(834.0, 794.0)], "and it never goes down where the home screen is called");
        // On its side there is less than half of it.
        assert_eq!(goes_on(402.0, 200.0, 30, |_| vec![list()]).0, Ok(vec![(272.0, 92.0); 5]));
    }

    /// What is there was looked at when it was asked for.
    #[test]
    fn a_scroll_that_begins_where_it_was_asked_for_asks_nothing_else() {
        assert_eq!(goes_on(HIGH, 437.0, 5, |_| vec![list()]).1, [0.0; 0]);
        assert_eq!(goes_on(HIGH, 437.0, 5, |_| vec![]), (Ok(vec![(437.0, 285.0)]), vec![]), "an app can draw all that it has by itself");
        assert_eq!(goes_on(HIGH, 800.0, -3, |_| vec![list()]).1, [692.0], "from any other place, once");
    }

    /// iOS presses a button though the finger has left it, if it goes up near it.
    #[test]
    fn a_short_scroll_does_not_press_the_button_that_it_begins_on() {
        let end = |lines: i32, role: &str| goes(725.0, lines, |_| vec![element(role, 700.0, 750.0), list()])[0].1;
        assert_eq!((end(1, "ListItem"), end(-1, "ListItem")), (685.0, 765.0), "a row goes with its list");
        assert_eq!((end(1, "Button"), end(-1, "Button")), (630.0, 820.0));
        assert_eq!(end(10, "Button"), 725.0 - 292.0, "one that goes farther is as it was asked for");
        // Where nothing says that it moves, it could be a touch.
        assert_eq!(goes(437.0, 1, |_| vec![]), [(437.0, 367.0)]);
        // Each of the sweeps gets out of it.
        assert_eq!(goes(480.0, 16, |_| vec![list()]), [(480.0, 244.0); 2]);
        assert_eq!(goes(480.0, 16, |_| vec![element("Button", 300.0, 500.0), list()]), [(480.0, 230.0); 2]);
    }

    /// It would open its menu as soon as it is touched.
    #[test]
    fn a_scroll_does_not_begin_on_what_does_not_move_with_the_page() {
        assert_eq!(goes(800.0, -3, over("Button", 690.0, 740.0)), [(644.0, 740.0)]);
        assert_eq!(goes(870.0, 1, over("TabItem", 791.0, 874.0)), [(786.0, 746.0)]);
        // Also if it was asked for there.
        assert_eq!(goes(820.0, 5, over("TabItem", 791.0, 874.0)), [(772.0, 620.0)]);
        assert_eq!(goes(820.0, -5, over("TabItem", 791.0, 874.0)), [(682.0, 834.0)], "with room to go");
        assert_eq!(goes(82.0, 1, over("Button", 60.0, 104.0)), [(202.0, 162.0)]);
        // The title of a page is no button, and does not move either.
        assert_eq!(goes(20.0, 1, over("Text", 60.0, 220.0)), [(250.0, 210.0)]);
    }

    #[test]
    fn a_scroll_does_not_begin_on_the_keyboard() {
        let keys = |y: f64| if y < 568.0 { vec![list()] } else { vec![element("Key", 690.0, 752.0), element("Keyboard", 568.0, HIGH)] };
        assert_eq!(goes(700.0, 5, keys), [(558.0, 406.0)]);
        assert_eq!(goes(700.0, -5, keys), [(406.0, 558.0)]);
        assert_eq!(goes(560.0, -5, keys), [(560.0, 712.0)], "a finger that is down already writes nothing");
        // What the app puts above it does not move.
        let field = |y: f64| if (508.0..568.0).contains(&y) { vec![element("Edit", 508.0, 568.0)] } else { keys(y) };
        assert_eq!(goes(700.0, 5, field), [(462.0, 310.0)]);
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
        assert_eq!(scroll.above(HIGH - BOTTOM, |_| Err(gone.clone())), Err(gone));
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
    fn a_scroll_does_not_end_on_the_keyboard_either() {
        let mut bench = bench_with(|phone| phone.keyboard_to("Title"));
        for (line, from, to) in [
            ("scroll 200 500 up 5", 406.0, 558.0),
            ("scroll 200 400 up 3", 400.0, 496.0),
            ("scroll 200 500 down 3", 500.0, 404.0),
        ] {
            bench.does(line);
            let finger = &bench.fingers()[0];
            assert_eq!((finger[0][1], finger[4][1]), (from, to), "{line}");
            bench.looks();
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

    /// Where it can is asked of the phone before, and that can take a while.
    #[test]
    fn a_scroll_that_is_stopped_while_it_looks_for_where_to_begin_does_not() {
        let mut bench = bench_with(|phone| {
            phone.show((0..4).map(|n| Item::button(&format!("Button {n}"), [0.0, 480.0 - 48.0 * f64::from(n), 402.0, 48.0])).collect());
            phone.answers_ms = 150.0;
        });
        bench.does("scroll 200 500 down 5");
        sleep_ms(60.0);
        bench.gate.advance(false, true);
        assert!(bench.done().is_empty() && bench.fake.orders().is_empty());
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
