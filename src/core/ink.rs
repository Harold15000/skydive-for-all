//! What the user draws: they go round something with the pointer while they talk («what does this mean?»), without pressing
//! anything. It is seen here in the positions of the pointer, with no more help, so it has to be a turn that nobody makes by
//! chance: in one go, closed, and with room inside.

use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};

use super::geometry::{Geometry, Point, Rect};

/// A pointer that rests this long has ended its stroke.
const REST_MS: f64 = 200.0;
/// Less than this, in points, is the hand trembling.
const TREMBLE: f64 = 3.0;
/// How long a turn takes, at least and at most.
const TURN_MS: (f64, f64) = (250.0, 6_000.0);
/// A turn is at least this big, in points: a short word.
const LEAST: (f64, f64) = (18.0, 12.0);
/// Its ends are at most this far, in parts of its bigger side; and always if they are closer than this, in points.
const GAP: f64 = 0.3;
const CLOSE: f64 = 12.0;
/// How much of the rectangle around it has to be inside. In a circle it is 0.79. In a triangle, half: going from one thing to
/// another and to a third one is not going round anything.
const ROOM: f64 = 0.6;
/// How far it goes round its centre, in radians. A flat one with its ends in the middle of a long side does not see all of it.
const ROUND: f64 = 1.3 * PI;
/// Once closed, and if the hand goes on, it can still get better for this long: what had closed may be a piece of it. Halfway
/// round a line of text the ends are as near as the line is high, and the line that came from outside can cross the one that is
/// being drawn.
const SETTLE_MS: f64 = 3_000.0;
/// By less than this, one is not better than another.
const BETTER: f64 = 1.02;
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
    /// When it starts and when it ends.
    from: f64,
    until: f64,
    /// How good it is, to choose between two that share some of the path.
    worth: f64,
}

/// What the user goes round in each sentence. The words of one can come when they are already saying the next one.
#[derive(Default)]
pub struct Ink {
    sentences: VecDeque<Sentence>,
}

/// How many sentences are remembered.
const SENTENCES: usize = 4;

impl Ink {
    fn of(&mut self, ticket: u64) -> Option<&mut Sentence> {
        self.sentences.iter_mut().find(|s| s.ticket == ticket)
    }

    /// The same, and it begins now if there was none.
    fn begin(&mut self, ticket: u64) -> &mut Sentence {
        let known = self.sentences.iter().position(|s| s.ticket == ticket);
        let i = known.unwrap_or_else(|| {
            if self.sentences.len() == SENTENCES {
                self.sentences.pop_front();
            }
            self.sentences.push_back(Sentence { ticket, first: ticket, ..Sentence::default() });
            self.sentences.len() - 1
        });
        &mut self.sentences[i]
    }

    /// A position of the pointer while that is said. `point`: how much of the desktop a point is there.
    pub fn add(&mut self, ticket: u64, at: f64, p: Point, point: f64) {
        self.begin(ticket).add(at, p, point);
    }

    /// Those words are over, and nothing gets any better.
    pub fn end(&mut self, ticket: u64) {
        if let Some(sentence) = self.of(ticket) {
            sentence.keep();
        }
    }

    /// The words of that sentence go on with another number.
    pub fn rename(&mut self, from: u64, to: u64) {
        if let Some(sentence) = self.of(from) {
            sentence.ticket = to;
        }
    }

    /// The turns that have ended and nobody has painted, with the first number of their sentence. They are painted now. If there are
    /// none in this one, those of the last one before it that the model was told of.
    pub fn take_unpainted(&mut self, ticket: u64) -> Option<(u64, Vec<Turn>)> {
        let own = self.sentences.iter().position(|s| s.ticket == ticket)?;
        let with_some = self.sentences.iter().take(own + 1).rposition(|s| !s.turns.is_empty())?;
        let sentence = &mut self.sentences[with_some];
        let is_known = with_some == own || sentence.told == sentence.turns.len();
        if !is_known || sentence.turns.len() == sentence.painted {
            return None;
        }
        let new = sentence.turns[sentence.painted..].to_vec();
        sentence.painted = sentence.turns.len();
        Some((sentence.first, new))
    }

    /// What was gone round while that was said, to tell the model: only what is new if these are `more` words of a sentence that it
    /// has begun to get. Not what is still being gone round: a line that comes from outside closes a piece of it before the rest.
    /// `begun`: how many things have been begun for the user.
    pub fn tell(&mut self, ticket: u64, begun: usize, more: bool) -> Vec<Turn> {
        let is_over = self.sentences.back().is_some_and(|last| last.ticket != ticket);
        // The words can come before the first position of the pointer.
        let sentence = self.begin(ticket);
        if is_over {
            sentence.keep();
        }
        let from = if more { sentence.told } else { 0 };
        sentence.told = sentence.turns.len();
        sentence.begun.get_or_insert(begun);
        sentence.turns[from..].to_vec()
    }

    /// Whether some of it has ended since the model was told.
    pub fn is_untold(&mut self, ticket: u64) -> bool {
        self.of(ticket).is_some_and(|s| s.turns.len() > s.told)
    }

    /// Whether something has been begun with those words since the model got the first of them.
    pub fn is_used(&mut self, ticket: u64, begun: usize) -> bool {
        self.of(ticket).and_then(|s| s.begun).is_some_and(|before| before != begun)
    }
}

/// The positions of the pointer in a sentence.
#[derive(Default)]
struct Sentence {
    ticket: u64,
    /// The number it began with.
    first: u64,
    /// The stroke that is being made: when, and where.
    stroke: Vec<(f64, Point)>,
    /// Where it stopped trembling, to know if it rests.
    moved: Option<(f64, Point)>,
    /// What has closed in that stroke, one after the other, while a better one can still come.
    closing: Vec<Closing>,
    turns: Vec<Turn>,
    /// How many of them are painted, and how many the model has been told.
    painted: usize,
    told: usize,
    /// What had been begun for the user when the model got the first words.
    begun: Option<usize>,
}

impl Sentence {
    fn add(&mut self, at: f64, p: Point, point: f64) {
        if let Some((since, still)) = self.moved
            && far(still, p) < TREMBLE * point
        {
            // It has stopped: what has closed does not get any better.
            if at - since >= REST_MS || (at - since >= REST_MS / 2.0 && !self.closing.is_empty()) {
                self.stroke.clear();
                self.keep();
            }
            return;
        }
        self.moved = Some((at, p));
        self.stroke.push((at, p));
        self.stroke.retain(|(t, _)| at - t <= TURN_MS.1);
        if let Some(new) = closed(&self.stroke, point) {
            // With some of the path of others, it takes their place if it is better than them: they were a piece of it.
            let apart = self.closing.partition_point(|old| old.until <= new.from);
            if self.closing[apart..].iter().all(|old| new.worth > BETTER * old.worth) {
                self.closing.truncate(apart);
                self.closing.push(new);
            }
        }
        if let Some(last) = self.closing.last().map(|c| c.until).filter(|until| at - until >= SETTLE_MS) {
            // What comes after it may be going round something else already.
            self.stroke.retain(|(t, _)| *t > last);
            self.keep();
        }
    }

    /// What has closed is as good as it gets.
    fn keep(&mut self) {
        for Closing { turn, .. } in std::mem::take(&mut self.closing) {
            if self.turns.len() < MOST && !self.turns.iter().any(|t| shared(&t.area, &turn.area) >= SAME) {
                self.turns.push(turn);
            }
        }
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

/// The turn that ends where the stroke does, wherever it started: the best of all that could be.
fn closed(stroke: &[(f64, Point)], point: f64) -> Option<Closing> {
    let (until, last) = *stroke.last()?;
    let mut best: Option<(usize, Closing)> = None;
    // From the shortest stretch to the longest, with the area between it and the origin, twice.
    let (mut area, mut inside) = (Rect::new(last.x, last.y, 0.0, 0.0), 0.0);
    for i in (0..stroke.len() - 1).rev() {
        let ((from, p), next) = (stroke[i], stroke[i + 1].1);
        area = area.union(Rect::new(p.x, p.y, 0.0, 0.0));
        inside += cross(p, next);
        let (long, short, gap) = (area.w.max(area.h), area.w.min(area.h), far(p, last));
        let is_big = until - from >= TURN_MS.0 && long >= LEAST.0 * point && short >= LEAST.1 * point;
        if !is_big || gap > (GAP * long).max(CLOSE * point) {
            continue;
        }
        let room = ((inside + cross(last, p)).abs() / (2.0 * area.w * area.h)).min(1.0);
        // The line that came from outside leaves a corner of the rectangle empty.
        let worth = area.w * area.h * room * room / (1.0 + 3.0 * gap / long);
        // Two things one after the other have their middle outside of both.
        if room >= ROOM && best.as_ref().is_none_or(|(_, b)| worth > BETTER * b.worth) && goes_round(&stroke[i..], &area) {
            best = Some((i, Closing { turn: Turn { pts: Vec::new(), area }, from, until, worth }));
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
            self.ink.add(1, self.now, p, 1.0);
            self.see();
        }

        fn see(&mut self) {
            self.seen.extend(self.ink.take_unpainted(1).into_iter().flat_map(|(_, turns)| turns));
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
            self.ink.end(1);
            self.see();
            self.ink.tell(1, 0, false).iter().map(|t| t.area).collect()
        }
    }

    /// Any number between two, always the same ones.
    fn dice(mut seed: u64) -> impl FnMut(f64, f64) -> f64 {
        move |from, to| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            from + (to - from) * (seed >> 33) as f64 / f64::from(1_u32 << 31)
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
    fn half_a_flat_turn_is_not_a_turn_yet() {
        // A line of text from the middle of its long side: halfway, the ends are as near as the line is high.
        let area = Rect::new(300.0, 300.0, 390.0, 52.0);
        for (from, way) in [(0.25, 0.5), (0.75, 0.5), (0.25, -0.5), (0.75, -0.5)] {
            for slower in [1.0, 1.3, 1.8] {
                let mut hand = Hand::at(700.0, 700.0);
                hand.round(area, from, way, 600.0);
                hand.round(area, from + way, 1.08 * way, 600.0 * slower);
                hand.rest(200.0);
                let seen = hand.turns();
                assert!(seen.len() == 1 && is_like(&seen[0], area, 14.0), "from {from}, {way}, {slower} times slower: {seen:?}");
            }
        }
    }

    #[test]
    fn however_it_is_gone_round_it_is_one_turn() {
        let mut any = dice(7);
        let (mut good, mut bad) = (0, Vec::new());
        for i in 0..2_000 {
            let area = Rect::new(any(200.0, 900.0), any(200.0, 600.0), any(40.0, 700.0), any(24.0, 400.0));
            let (from, turns, ms) = (any(0.0, 1.0), any(0.93, 1.15) * if i % 2 == 0 { 1.0 } else { -1.0 }, any(500.0, 2_500.0));
            // Not at the same pace, nor quite on the line.
            let (haste, when, wobble, phase) = (any(0.0, 0.6), any(0.0, 6.3), any(0.0, 0.07), any(0.0, 6.3));
            let on = |t: f64| {
                let t = t + haste * ((t * std::f64::consts::TAU + when).sin() - when.sin()) / std::f64::consts::TAU;
                let a = (from + turns * t) * std::f64::consts::TAU;
                let r = 1.0 + wobble * (3.0 * a + phase).sin();
                Point::new(area.x + area.w / 2.0 * (1.0 + r * a.cos()), area.y + area.h / 2.0 * (1.0 + r * a.sin()))
            };
            let (start, way, speed) = (on(0.0), any(0.0, 6.3), any(500.0, 1_500.0));
            let far = any(60.0, 500.0);
            let mut hand = Hand::at(start.x + far * way.cos(), start.y + far * way.sin());
            hand.go(start.x, start.y, speed);
            let steps = (ms / 20.0) as usize;
            for k in 1..=steps {
                hand.at = on(k as f64 / steps as f64);
                hand.look();
            }
            if i % 3 == 0 {
                hand.go(any(0.0, 1_900.0), any(0.0, 1_000.0), any(700.0, 1_500.0));
            }
            hand.rest(200.0);
            let seen = hand.turns();
            let by = (0.16 * area.w.max(area.h)).max(16.0);
            if seen.len() == 1 && is_like(&seen[0], area, by) {
                good += 1;
            } else {
                bad.push((i, area, from, turns, ms, seen));
            }
        }
        assert!(good >= 1_980, "{good} of 2000, and not {:?}", bad.first());
    }

    #[test]
    fn going_from_one_thing_to_another_is_no_turn() {
        let mut any = dice(11);
        let mut bad = Vec::new();
        for i in 0..2_000 {
            let mut hand = Hand::at(any(100.0, 1_800.0), any(100.0, 1_000.0));
            for _ in 0..any(2.0, 6.0) as usize {
                let (to, bend, ms) = (Point::new(any(100.0, 1_800.0), any(100.0, 1_000.0)), any(-0.25, 0.25), any(250.0, 900.0));
                let (from, steps) = (hand.at, (ms / 20.0) as usize);
                for k in 1..=steps {
                    let t = k as f64 / steps as f64;
                    let side = 4.0 * bend * t * (1.0 - t);
                    hand.at = Point::new(from.x + (to.x - from.x) * t - (to.y - from.y) * side, from.y + (to.y - from.y) * t + (to.x - from.x) * side);
                    hand.look();
                }
                hand.rest(any(100.0, 700.0));
            }
            let seen = hand.turns();
            if !seen.is_empty() {
                bad.push((i, seen));
            }
        }
        // Without stopping, and back to where they were or across their own way, it can look like one.
        assert!(bad.len() <= 60, "{} of 2000, such as {:?}", bad.len(), bad.first());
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
        assert!(hand.ink.tell(2, 0, false).is_empty());
        hand.ink.add(2, hand.now + 20.0, hand.at, 1.0);
        assert!(hand.ink.tell(2, 0, false).is_empty() && hand.ink.take_unpainted(2).is_none());
    }

    #[test]
    fn each_sentence_has_its_own_until_its_words_come() {
        let mut hand = Hand::at(100.0, 100.0);
        // They go on talking just after closing it: nothing says yet that it is whole.
        hand.round(Rect::new(300.0, 300.0, 100.0, 70.0), 0.0, 1.0, 800.0);
        assert!(hand.seen.is_empty());
        assert!(hand.ink.tell(1, 0, false).is_empty(), "nor for the model");
        hand.ink.add(2, hand.now + 20.0, hand.at, 1.0);
        // Its words come later, and with another number.
        hand.ink.rename(1, 7);
        assert_eq!((hand.ink.tell(7, 0, false).len(), hand.ink.tell(2, 0, false).len()), (1, 0));
        // What is painted goes with the number it began with.
        assert!(hand.ink.take_unpainted(7).is_some_and(|(first, turns)| first == 1 && turns.len() == 1));
        assert!(hand.ink.take_unpainted(7).is_none(), "once");
        // Only the last ones are remembered.
        (10..20).for_each(|ticket| hand.ink.add(ticket, hand.now, hand.at, 1.0));
        assert_eq!((hand.ink.tell(7, 0, false).len(), hand.ink.sentences.len()), (0, SENTENCES));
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
    fn a_turn_is_told_when_it_is_whole_wherever_the_words_are_taken() {
        let area = Rect::new(400.0, 300.0, 300.0, 40.0);
        for part in [0.5, 0.6, 0.85, 0.95] {
            // The hand comes from below, through where it is going round, and halfway the words are taken.
            let mut hand = Hand::at(560.0, 700.0);
            hand.round(area, 0.75, part, 800.0 * part);
            assert!(hand.ink.tell(1, 0, false).is_empty() && hand.seen.is_empty(), "{part}: {:?}", hand.seen);
            hand.round(area, 0.75 + part, 1.05 - part, 800.0 * (1.05 - part));
            hand.rest(200.0);
            let seen = hand.turns();
            assert!(seen.len() == 1 && is_like(&seen[0], area, 14.0), "{part}: {seen:?}");
            // Nothing of the way there: no point is well inside.
            let inside = area.inset(12.0);
            assert!(!hand.seen[0].pts.iter().any(|p| inside.contains(*p)), "{part}: {:?}", hand.seen[0].pts);
        }
    }

    #[test]
    fn what_is_gone_round_after_the_words_is_still_to_be_told() {
        let (one, two) = (Rect::new(300.0, 300.0, 100.0, 70.0), Rect::new(800.0, 280.0, 140.0, 40.0));
        let mut hand = Hand::at(100.0, 100.0);
        hand.go(320.0, 300.0, 900.0);
        assert!(!hand.ink.is_used(1, 5), "the model has no words yet");
        assert!(hand.ink.tell(1, 0, false).is_empty() && !hand.ink.is_untold(1));
        hand.round(one, 0.0, 1.0, 800.0);
        hand.rest(200.0);
        assert!(hand.ink.is_untold(1));
        assert_eq!(hand.ink.tell(1, 0, false).len(), 1);
        assert!(!hand.ink.is_untold(1) && !hand.ink.is_used(1, 0));
        // More words come once the first ones have been obeyed: they still are the same sentence.
        assert_eq!(hand.ink.tell(1, 1, false).len(), 1);
        hand.round(two, 0.5, 1.0, 900.0);
        hand.rest(200.0);
        assert!(hand.ink.is_untold(1) && hand.ink.is_used(1, 1));
        // The first one has been told already with the words before, unless all of them are told again.
        let areas = |turns: Vec<Turn>| turns.iter().map(|t| t.area.x.round()).collect::<Vec<_>>();
        assert!(matches!(areas(hand.ink.tell(1, 1, true))[..], [x] if (x - two.x).abs() < 10.0));
        assert_eq!(hand.ink.tell(1, 1, true), []);
        assert_eq!(hand.ink.tell(1, 1, false).len(), 2);
        // Of other words there is nothing.
        assert!(!hand.ink.is_untold(2) && !hand.ink.is_used(2, 1));
        // What had been begun is known also if the words come before the pointer has been looked at.
        assert!(hand.ink.tell(3, 4, false).is_empty() && hand.ink.is_used(3, 5));
    }

    #[test]
    fn on_a_sharper_screen_everything_is_as_much_bigger() {
        let mut ink = Ink::default();
        let small = |k: f64| Point::new(500.0 + 11.0 * k.cos(), 500.0 + 11.0 * k.sin());
        for i in 0..60 {
            ink.add(1, f64::from(i) * 20.0, small(f64::from(i) / 8.0), 2.0);
        }
        ink.end(1);
        assert!(ink.tell(1, 0, false).is_empty(), "eleven points across are not a word");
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
