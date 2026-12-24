//! What the user draws: they go round something with the pointer while they talk («what does this mean?»), without pressing
//! anything. It is seen here in the positions of the pointer, with no more help, so it has to be a turn that nobody makes by
//! chance: in one go, closed, and with room inside.

use super::geometry::{Geometry, Point, Rect};

/// A pointer that rests this long has ended its stroke.
const REST_MS: f64 = 300.0;
/// Less than this, in points, is the hand trembling.
const TREMBLE: f64 = 3.0;
/// How long a turn takes, at least and at most.
const TURN_MS: (f64, f64) = (250.0, 6_000.0);
/// A turn is at least this big, in points: a short word.
const LEAST: (f64, f64) = (18.0, 12.0);
/// Its ends are at most this far, in parts of its bigger side; and always if they are closer than this, in points.
const GAP: f64 = 0.3;
const CLOSE: f64 = 12.0;
/// How much of the rectangle around it has to be inside. In a circle it is 0.79, and in a triangle, half.
const ROOM: f64 = 0.45;
/// How far it goes round its centre, in radians. A flat one with its ends in the middle of a long side does not see all of it.
const ROUND: f64 = 1.3 * std::f64::consts::PI;
/// Once closed, it still gets better for at least this long, or for as long as it took: the end goes over the start, or the line
/// that came from outside had closed a piece of it.
const SETTLE_MS: f64 = 300.0;
/// That piece is at least this much of it.
const PIECE: f64 = 0.2;
/// Another turn over the same is not another one.
const SAME: f64 = 0.4;
/// How many are counted in a sentence.
const MOST: usize = 4;

/// Something that the user has gone round.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// Where the pointer went, closed, on the desktop.
    pub pts: Vec<Point>,
    pub area: Rect,
}

/// A turn that is closed already.
struct Closing {
    turn: Turn,
    /// How far its ends are.
    gap: f64,
    since: f64,
    /// When it closed as it is now, and how long that took.
    until: f64,
    took: f64,
}

impl Closing {
    /// The whole one has more inside, and its ends meet.
    fn worth(&self) -> f64 {
        let area = &self.turn.area;
        area.w * area.h / (1.0 + 3.0 * self.gap / area.w.min(area.h))
    }

    /// Whether the other one is this same one, or has it inside.
    fn is_in(&self, new: &Closing) -> bool {
        let (a, b) = (self.turn.area, new.turn.area);
        let both = a.intersection(&b).map_or(0.0, |i| i.w * i.h);
        both >= 0.5 * (a.w * a.h).min(b.w * b.h) && both >= PIECE * (b.w * b.h)
    }
}

/// The positions of the pointer in a sentence.
#[derive(Default)]
pub struct Ink {
    /// The sentence they are of.
    ticket: u64,
    /// The stroke that is being made: when, and where.
    stroke: Vec<(f64, Point)>,
    /// Where it stopped trembling, to know if it rests.
    moved: Option<(f64, Point)>,
    closing: Option<Closing>,
    turns: Vec<Turn>,
}

impl Ink {
    /// A position of the pointer. `point`: how much of the desktop a point is there. Returns the turn that has just ended, if it
    /// is another one.
    pub fn add(&mut self, ticket: u64, at: f64, p: Point, point: f64) -> Option<Turn> {
        if self.ticket != ticket {
            *self = Ink { ticket, ..Ink::default() };
        }
        let is_still = self.moved.is_some_and(|(_, m)| far(m, p) < TREMBLE * point);
        if is_still {
            // It has stopped: the turn does not get any better.
            let rests = self.moved.map_or(0.0, |(since, _)| at - since);
            let ended = if rests >= REST_MS / 3.0 { self.closing.take() } else { None };
            if rests >= REST_MS || ended.is_some() {
                self.stroke.clear();
            }
            return self.keep(ended?.turn);
        }
        self.moved = Some((at, p));
        self.stroke.push((at, p));
        self.stroke.retain(|(t, _)| at - t <= TURN_MS.1);
        let mut done = None;
        if let Some(new) = closed(&self.stroke, point) {
            match &mut self.closing {
                None => self.closing = Some(new),
                Some(old) if !old.is_in(&new) => done = self.closing.replace(new),
                Some(old) if new.worth() > old.worth() => *old = Closing { since: old.since, ..new },
                Some(_) => {}
            }
        }
        if self.closing.as_ref().is_some_and(|c| at - c.since >= c.took.max(SETTLE_MS)) {
            done = self.closing.take();
        }
        let done = done?;
        // What comes after it may be going round something else already.
        self.stroke.retain(|(t, _)| *t > done.until);
        self.keep(done.turn)
    }

    fn keep(&mut self, turn: Turn) -> Option<Turn> {
        let is_known = self.turns.iter().any(|t| shared(&t.area, &turn.area) >= SAME);
        if is_known || self.turns.len() >= MOST {
            return None;
        }
        self.turns.push(turn.clone());
        Some(turn)
    }

    /// Those words are over: the turn that was still ending is as good as it gets. Returns it if it is another one.
    pub fn end(&mut self, ticket: u64) -> Option<Turn> {
        let last = self.closing.take_if(|_| self.ticket == ticket)?;
        self.keep(last.turn)
    }

    /// What was gone round while that was said.
    pub fn of(&self, ticket: u64) -> Vec<Turn> {
        if self.ticket == ticket { self.turns.clone() } else { Vec::new() }
    }
}

/// What goes with the spoken words: each area as `x y w h` in its image. With several monitors, each has its number.
pub fn told(turns: &[Turn], screens: &[(Option<usize>, Geometry)]) -> Option<String> {
    let areas: Vec<String> = turns
        .iter()
        .filter_map(|turn| {
            let (a, middle) = (&turn.area, Point::new(turn.area.x + turn.area.w / 2.0, turn.area.y + turn.area.h / 2.0));
            let (number, g) = screens.iter().find(|(_, g)| g.display.contains(middle))?;
            let (from, to) = (g.to_image(Point::new(a.x, a.y)), g.to_image(Point::new(a.max_x(), a.max_y())));
            let screen = number.map(|k| format!(" on screen {k}")).unwrap_or_default();
            Some(format!("{} {} {} {}{screen}", from.x.round(), from.y.round(), (to.x - from.x).round(), (to.y - from.y).round()))
        })
        .collect();
    let these = if areas.len() == 1 { "this area" } else { "these areas" };
    (!areas.is_empty()).then(|| format!("(Meanwhile they went round {these} with it: {}.)", areas.join("; ")))
}

fn far(a: Point, b: Point) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// How much two areas share, in parts of the bigger one.
fn shared(a: &Rect, b: &Rect) -> f64 {
    a.intersection(b).map_or(0.0, |i| i.w * i.h / (a.w * a.h).max(b.w * b.h).max(1.0))
}

/// The turn that ends where the stroke does, wherever it started: the one that is worth most of all that could be.
fn closed(stroke: &[(f64, Point)], point: f64) -> Option<Closing> {
    let (end, last) = *stroke.last()?;
    let mut best: Option<(usize, Closing)> = None;
    // From the shortest stretch to the longest, with what is inside of each one: twice the area between it and the origin.
    let (mut area, mut inside) = (Rect::new(last.x, last.y, 0.0, 0.0), 0.0);
    for i in (0..stroke.len() - 1).rev() {
        let ((at, p), next) = (stroke[i], stroke[i + 1].1);
        area = area.union(Rect::new(p.x, p.y, 0.0, 0.0));
        inside += cross(p, next);
        let (long, short, gap) = (area.w.max(area.h), area.w.min(area.h), far(p, last));
        let is_big = end - at >= TURN_MS.0 && long >= LEAST.0 * point && short >= LEAST.1 * point;
        if !is_big || gap > (GAP * long).max(CLOSE * point) || (inside + cross(last, p)).abs() < 2.0 * ROOM * area.w * area.h {
            continue;
        }
        let new = Closing { turn: Turn { pts: Vec::new(), area }, gap, since: end, until: end, took: end - at };
        // Two things one after the other have their middle outside of both.
        if best.as_ref().is_none_or(|(_, b)| new.worth() > 1.02 * b.worth()) && goes_round(&stroke[i..], &area) {
            best = Some((i, new));
        }
    }
    let (from, mut best) = best?;
    let path: Vec<Point> = stroke[from..].iter().map(|(_, p)| *p).collect();
    best.turn.pts = simpler(&path, 6.0 * point);
    best.turn.pts.push(best.turn.pts[0]);
    Some(best)
}

fn cross(a: Point, b: Point) -> f64 {
    a.x * b.y - b.x * a.y
}

/// Whether the path goes round the middle of its area.
fn goes_round(path: &[(f64, Point)], area: &Rect) -> bool {
    let c = Point::new(area.x + area.w / 2.0, area.y + area.h / 2.0);
    let angle = |p: &Point| (p.y - c.y).atan2(p.x - c.x);
    path.windows(2).map(|w| turn(angle(&w[1].1) - angle(&w[0].1))).sum::<f64>().abs() >= ROUND
}

/// An angle as a turn to one side or the other, whichever is shorter.
fn turn(angle: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    (angle + PI).rem_euclid(TAU) - PI
}

/// The same line with one point each `step`: the hand trembles, and what is painted goes through all of them.
fn simpler(pts: &[Point], step: f64) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::new();
    for p in pts {
        if out.last().is_none_or(|o| far(*o, *p) >= step) {
            out.push(*p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pointer goes through these places at this speed (points per second), looked at every 20 ms, from a hand that trembles.
    struct Hand {
        ink: Ink,
        now: f64,
        at: Point,
        seen: Vec<Turn>,
    }

    impl Hand {
        fn at(x: f64, y: f64) -> Hand {
            Hand { ink: Ink::default(), now: 1000.0, at: Point::new(x, y), seen: Vec::new() }
        }

        fn look(&mut self) {
            self.now += 20.0;
            let k = self.now / 20.0;
            let p = Point::new(self.at.x + (k * 1.7).sin(), self.at.y + (k * 2.3).cos());
            self.seen.extend(self.ink.add(1, self.now, p, 1.0));
        }

        fn rest(&mut self, ms: f64) {
            (0..(ms / 20.0) as usize).for_each(|_| self.look());
        }

        fn go(&mut self, x: f64, y: f64, speed: f64) {
            let to = Point::new(x, y);
            let steps = (far(self.at, to) / speed * 50.0).ceil().max(1.0);
            let from = self.at;
            for i in 1..=steps as usize {
                let k = i as f64 / steps;
                self.at = Point::new(from.x + (to.x - from.x) * k, from.y + (to.y - from.y) * k);
                self.look();
            }
        }

        /// Around `area`, from this angle and this far, in turns.
        fn round(&mut self, area: Rect, from: f64, turns: f64, ms: f64) {
            let on = |a: f64| {
                let a = a * std::f64::consts::TAU;
                Point::new(area.x + area.w / 2.0 * (1.0 + a.cos()), area.y + area.h / 2.0 * (1.0 + a.sin()))
            };
            let start = on(from);
            self.go(start.x, start.y, 900.0);
            let steps = (ms / 20.0) as usize;
            for i in 1..=steps {
                self.at = on(from + turns * i as f64 / steps as f64);
                self.look();
            }
        }

        fn turns(&mut self) -> Vec<Rect> {
            self.seen.extend(self.ink.end(1));
            self.ink.of(1).iter().map(|t| t.area).collect()
        }
    }

    fn is_like(a: &Rect, b: Rect, by: f64) -> bool {
        (a.x - b.x).abs() < by && (a.y - b.y).abs() < by && (a.max_x() - b.max_x()).abs() < by && (a.max_y() - b.max_y()).abs() < by
    }

    #[test]
    fn what_is_gone_round_is_seen() {
        let areas = [
            // A button, a word, a picture and a column.
            Rect::new(400.0, 300.0, 90.0, 80.0),
            Rect::new(400.0, 300.0, 130.0, 26.0),
            Rect::new(300.0, 200.0, 700.0, 450.0),
            Rect::new(600.0, 100.0, 60.0, 500.0),
        ];
        for area in areas {
            for (from, turns, ms) in [(0.0, 1.0, 900.0), (0.3, -1.0, 700.0), (0.7, 1.15, 1500.0), (0.5, -0.93, 600.0), (0.25, 0.92, 2500.0)] {
                let mut hand = Hand::at(100.0, 700.0);
                hand.rest(400.0);
                hand.round(area, from, turns, ms);
                hand.rest(200.0);
                let seen = hand.turns();
                // Where the ends do not meet, a bit of the way there can be taken for the turn.
                let by = if turns.abs() < 1.0 { area.w.max(area.h) * 0.1 } else { 0.0 };
                assert!(seen.len() == 1 && is_like(&seen[0], area, by.max(14.0)), "{area:?} from {from}, {turns} turns: {seen:?}");
                // It is told as soon as the hand stops, to be painted.
                assert_eq!(hand.seen.len(), 1, "{area:?} from {from}, {turns} turns");
                assert_eq!(hand.seen[0].pts.first(), hand.seen[0].pts.last());
            }
        }
    }

    #[test]
    fn going_on_after_the_turn_does_not_lose_it() {
        let area = Rect::new(400.0, 300.0, 120.0, 90.0);
        let mut hand = Hand::at(420.0, 700.0);
        hand.round(area, 0.4, 1.02, 800.0);
        hand.go(1200.0, 600.0, 1500.0);
        let seen = hand.turns();
        assert!(seen.len() == 1 && is_like(&seen[0], area, 14.0), "{seen:?}");
    }

    #[test]
    fn twice_round_the_same_is_once_and_two_things_are_two() {
        let (one, two) = (Rect::new(300.0, 300.0, 100.0, 70.0), Rect::new(800.0, 280.0, 140.0, 40.0));
        let mut hand = Hand::at(100.0, 100.0);
        hand.round(one, 0.0, 3.0, 2400.0);
        hand.go(700.0, 300.0, 1200.0);
        hand.round(two, 0.5, 1.0, 900.0);
        hand.rest(200.0);
        let seen = hand.turns();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(is_like(&seen[0], one, 14.0) && is_like(&seen[1], two, 14.0), "{seen:?}");
        // The next sentence starts with nothing.
        assert!(hand.ink.of(2).is_empty());
        assert_eq!(hand.ink.add(2, hand.now + 20.0, hand.at, 1.0), None);
        assert!(hand.ink.of(1).is_empty() && hand.ink.of(2).is_empty());
    }

    #[test]
    fn two_words_one_after_the_other_are_two() {
        let (one, two) = (Rect::new(300.0, 300.0, 120.0, 26.0), Rect::new(434.0, 300.0, 90.0, 26.0));
        let mut hand = Hand::at(300.0, 420.0);
        hand.round(one, 0.3, 1.05, 700.0);
        hand.round(two, 0.4, 1.05, 700.0);
        hand.rest(200.0);
        let seen = hand.turns();
        assert!(seen.len() == 2 && is_like(&seen[0], one, 14.0) && is_like(&seen[1], two, 14.0), "{seen:?}");
    }

    #[test]
    fn on_a_sharper_screen_everything_is_as_much_bigger() {
        let mut ink = Ink::default();
        let small = |k: f64| Point::new(500.0 + 11.0 * k.cos(), 500.0 + 11.0 * k.sin());
        for i in 0..60 {
            ink.add(1, f64::from(i) * 20.0, small(f64::from(i) / 8.0), 2.0);
        }
        assert!(ink.end(1).is_none() && ink.of(1).is_empty(), "eleven points across are not a word");
    }

    #[test]
    fn what_a_hand_does_while_talking_is_not_a_turn() {
        let is_nothing = |name: &str, hand: &mut Hand| {
            let seen = hand.turns();
            assert!(seen.is_empty() && hand.seen.is_empty(), "{name}: {seen:?}");
        };
        let mut hand = Hand::at(200.0, 200.0);
        hand.go(900.0, 500.0, 900.0);
        hand.rest(500.0);
        is_nothing("it goes to a place", &mut hand);

        // «This and this», and back to the first, resting on each one.
        let mut hand = Hand::at(200.0, 200.0);
        for (x, y) in [(700.0, 220.0), (500.0, 600.0), (200.0, 200.0)] {
            hand.go(x, y, 1200.0);
            hand.rest(450.0);
        }
        is_nothing("it points at three things", &mut hand);

        // Underlining a word, there and back again.
        let mut hand = Hand::at(300.0, 300.0);
        for i in 0..6 {
            hand.go(if i % 2 == 0 { 460.0 } else { 300.0 }, 300.0 + f64::from(i), 700.0);
        }
        hand.rest(400.0);
        is_nothing("it underlines", &mut hand);

        // A tick, a zigzag, and half a circle.
        let mut hand = Hand::at(300.0, 300.0);
        hand.go(330.0, 340.0, 600.0);
        hand.go(420.0, 240.0, 900.0);
        hand.rest(400.0);
        is_nothing("a tick", &mut hand);
        let mut hand = Hand::at(300.0, 300.0);
        for i in 0..8 {
            hand.go(300.0 + 30.0 * f64::from(i), if i % 2 == 0 { 300.0 } else { 360.0 }, 800.0);
        }
        hand.rest(400.0);
        is_nothing("a zigzag", &mut hand);
        let mut hand = Hand::at(500.0, 500.0);
        hand.round(Rect::new(400.0, 300.0, 200.0, 160.0), 0.0, 0.6, 700.0);
        hand.rest(400.0);
        is_nothing("half a circle", &mut hand);

        // A hand that never stops trembling, for a while.
        let mut hand = Hand::at(500.0, 500.0);
        hand.rest(6000.0);
        is_nothing("it stays", &mut hand);
    }
}
