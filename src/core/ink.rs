//! What the user draws: they go round something with the pointer while they talk («what does this mean?»), without pressing
//! anything. It is seen here in the positions of the pointer, with no more help, so it has to be a turn that nobody makes by
//! chance: in one go, closed, and with room inside.

use std::collections::VecDeque;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use super::geometry::{Geometry, Point, Rect};
use super::glue::known::{Known, Whereabouts};
use super::marks::Seen;
use super::screen::Frame;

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
/// In this long, what changes by itself has changed.
const LIVELY_MS: f64 = 500.0;

/// What goes with an area that is told where what was inside is now.
pub const MOVED: &str = "(What is inside has moved since then. That is where it is now: under the pointer there may be something else.)";
/// What goes with one where something else may be now, and nobody can tell.
pub const CHANGED: &str = "(What is inside has changed since then: make sure that it is still what they mean.)";
/// What is told of one that is nowhere.
pub const GONE: &str = "(Meanwhile, with the pointer, they went round something that is not where it was any more: what is in that place now is something else.)";

/// Something that the user has gone round.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// Where the pointer went, closed, on the desktop.
    pub pts: Vec<Point>,
    pub area: Rect,
}

impl Turn {
    /// Whether that place is nearer than this to the line.
    fn is_near(&self, p: Point, near: f64) -> bool {
        self.pts.iter().any(|q| far(*q, p) < near)
    }
}

/// A turn that is closed already.
struct Closing {
    turn: Turn,
    /// When it starts and when it ends.
    from: f64,
    until: f64,
    /// Until when the pointer has been on its line, since then.
    there: f64,
    /// How good it is, to choose between two that share some of the path.
    worth: f64,
    /// Two places that are nearer than this are the same one.
    near: f64,
    /// Its monitor as it was then, and a bit before.
    seen: Option<(Seen, Option<Seen>)>,
}

/// Where the pointer was once a turn was known to be whole.
struct Rest {
    /// Which one of the turns of the sentence.
    turn: usize,
    at: Point,
    near: f64,
    /// Until when it was there or on the line, and whether it is somewhere else now.
    until: f64,
    has_left: bool,
}

/// What is told of where the pointer is. The line that they draw goes over what is beside what they go round, and it ends there: where it
/// goes and where it ends are no places that they point at.
#[derive(Debug, PartialEq)]
pub enum Pointer {
    /// Where it has been, as when they go round nothing.
    Itself,
    /// Nothing: the model knows what they went round, and the pointer has not moved from there.
    Nothing,
    /// Where it has been since that time: before it, it was going round something that the model knows.
    After(f64),
    /// This: the pointer has not moved since they went round something, and these words are other ones.
    Still(String),
    /// Where it has been, and this: it has not moved, but the screen has.
    ButMoved(String),
}

/// One that is as good as it gets.
struct Kept {
    turn: Turn,
    /// What was inside.
    what: Option<Known>,
    /// Where that is in the last image of its monitor that has been looked at, and when that one is from.
    went: Whereabouts,
    looked: Option<f64>,
    /// Where the model was told that it is, in the task that is open, and how many things had been begun by then.
    told: Option<(Whereabouts, usize)>,
}

impl Kept {
    /// How far what was inside is from where they went round it. None if it is nowhere.
    fn by(went: Whereabouts) -> Option<Point> {
        match went {
            Whereabouts::There | Whereabouts::Changed => Some(Point::new(0.0, 0.0)),
            Whereabouts::Moved(by) => Some(by),
            Whereabouts::Gone => None,
        }
    }

    /// The turn round what was inside, wherever that is.
    fn now(&self) -> Option<Turn> {
        let by = Kept::by(self.went)?;
        let pts = self.turn.pts.iter().map(|p| Point::new(p.x + by.x, p.y + by.y)).collect();
        Some(Turn { pts, area: moved(self.turn.area, by) })
    }

    /// Its area as `x y w h` in the image of that monitor if it is there. Only what is seen of it.
    fn place(&self, went: Whereabouts, (number, g, _): &Shown) -> Option<String> {
        let a = moved(self.turn.area, Kept::by(went)?);
        let a = if matches!(went, Whereabouts::Moved(_)) { a.intersection(&g.display)? } else { a };
        let (from, to) = (g.to_image(Point::new(a.x, a.y)), g.to_image(Point::new(a.max_x(), a.max_y())));
        let screen = number.map(|k| format!(" on screen {k}")).unwrap_or_default();
        Some(format!("{} {} {} {}{screen}", from.x.round(), from.y.round(), (to.x - from.x).round(), (to.y - from.y).round()))
    }

    /// Looks for it in the last image of its monitor that the model has.
    fn look(&mut self, (_, g, image): &Shown) {
        let (Some(what), Some((image, is_new))) = (&self.what, image) else { return };
        if self.looked.replace(image.captured_at) == Some(image.captured_at) {
            return;
        }
        self.went = match what.place_in(image) {
            // In an image from before, that is where it was.
            Whereabouts::Moved(_) | Whereabouts::Gone if !is_new => Whereabouts::Changed,
            Whereabouts::Moved(by) if moved(self.turn.area, by).intersection(&g.display).is_none() => Whereabouts::Gone,
            place => place,
        };
    }

    /// The monitor where they went round it.
    fn on<'a>(&self, screens: &'a [Shown]) -> Option<&'a Shown> {
        screens.iter().find(|(_, g, _)| g.display.contains(self.turn.area.middle()))
    }
}

fn moved(area: Rect, by: Point) -> Rect {
    Rect { x: area.x + by.x, y: area.y + by.y, ..area }
}

/// A monitor of which the model has something to be told: its number if there are several, how its points are converted, and the last
/// image of it that the model has once it reads the words. True if it comes with them.
pub type Shown = (Option<usize>, Geometry, Option<(Arc<Frame>, bool)>);

/// What the user goes round in each sentence. The words of one can come when they are already saying the next one.
#[derive(Default)]
pub struct Ink {
    sentences: VecDeque<Sentence>,
    /// The task that is open.
    task: usize,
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

    /// A position of the pointer while that is said. `point`: how much of the desktop a point is there. `seen`: what there is on that
    /// monitor.
    pub fn add(&mut self, ticket: u64, at: f64, p: Point, point: f64, seen: &dyn Fn() -> Option<Seen>) {
        let sentence = self.begin(ticket);
        sentence.add(at, p, point, seen);
        if let Some(rest) = sentence.rest.as_mut().filter(|rest| !rest.has_left) {
            if far(rest.at, p) < rest.near {
                rest.until = at;
            } else {
                rest.has_left = true;
            }
        }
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
        let new = sentence.turns[sentence.painted..].iter().filter_map(Kept::now).collect();
        sentence.painted = sentence.turns.len();
        Some((sentence.first, new))
    }

    /// What goes with the spoken words: each area as `x y w h` in its image. With several monitors, each has its number. If the
    /// screen has moved since they went round something, it is told where that is in the image that goes with the words: what is in
    /// that place now is not what they mean. Nor is what the model has there in an image from before. The rest, as in `news`.
    pub fn told(&mut self, ticket: u64, begun: usize, more: bool, screens: &[Shown]) -> Option<String> {
        let (mut areas, mut has_moved, mut has_changed, mut is_gone) = (Vec::new(), false, false, false);
        for kept in self.news(ticket, begun, more) {
            let Some(screen) = kept.on(screens) else { continue };
            kept.look(screen);
            kept.told = Some((kept.went, begun));
            let Some(place) = kept.place(kept.went, screen) else {
                is_gone = true;
                continue;
            };
            has_moved |= matches!(kept.went, Whereabouts::Moved(_));
            has_changed |= kept.went == Whereabouts::Changed;
            areas.push(place);
        }
        let these = if areas.len() == 1 { "this area" } else { "these areas" };
        let all = (!areas.is_empty()).then(|| format!("(Meanwhile they went round {these} with the pointer: {}.)", areas.join("; ")));
        let notes = [has_moved.then_some(MOVED), has_changed.then_some(CHANGED), is_gone.then_some(GONE)];
        let said: Vec<&str> = all.as_deref().into_iter().chain(notes.into_iter().flatten()).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    /// What is told of the pointer with the same words, once what they went round is `told`. `points`: where it has been while they said
    /// them.
    pub fn pointer(&mut self, ticket: u64, points: &[Point], begun: usize, more: bool, screens: &[Shown]) -> Pointer {
        let own = self.sentences.iter().position(|s| s.ticket == ticket);
        let last = own.and_then(|own| (0..=own).rev().find(|i| self.sentences[*i].rest.is_some()));
        let Some(sentence) = last.map(|i| &mut self.sentences[i]) else { return Pointer::Itself };
        let is_own = last == own;
        let Some(rest) = &sentence.rest else { return Pointer::Itself };
        let kept = &mut sentence.turns[rest.turn];
        // Of a monitor that is not for the model, only `points` knows that it is there.
        let new = if is_own { points.last().map_or(&[][..], std::slice::from_ref) } else { points };
        if rest.has_left || new.iter().any(|p| far(*p, rest.at) >= rest.near) {
            return if is_own && kept.told.is_some() { Pointer::After(rest.until) } else { Pointer::Itself };
        }
        if kept.told.is_some() && (is_own || more) {
            return Pointer::Nothing;
        }
        let Some(screen) = kept.on(screens) else { return Pointer::Itself };
        kept.look(screen);
        // If it is nowhere, they mean what is there now.
        let Some(place) = kept.place(kept.went, screen) else { return Pointer::Itself };
        kept.told = Some((kept.went, begun));
        if matches!(kept.went, Whereabouts::Moved(_)) {
            // A list that something pushes, or they turn the wheel to point at something else: nobody can tell.
            return Pointer::ButMoved(format!(
                "(It has not moved since they went round what is at {place} now, but the screen has: they may mean that, or what is under \
                 the pointer now.)"
            ));
        }
        Pointer::Still(format!("(The user's pointer is still where they went round this area: {place}.)"))
    }

    /// The next words are for that task. What the model was told in the one before is over, unless this is the same one, which
    /// `goes_on`.
    pub fn begin_task(&mut self, task: usize, goes_on: bool) {
        if self.task != task && !goes_on {
            self.sentences.iter_mut().flat_map(|s| &mut s.turns).for_each(|kept| kept.told = None);
        }
        self.task = task;
    }

    /// What goes with each of the next images about what they went round, if it is not where the model was told: their words can come
    /// in pieces, or its click too late, and the page moves meanwhile. Once something has been done, it may have changed or gone
    /// because of that, and it is not said; but if they went round two things, the second one moves when the first one goes. Each
    /// one is a sentence, after a space.
    pub fn since(&mut self, begun: usize, screens: &[Shown]) -> String {
        let mut said = String::new();
        for kept in self.sentences.iter_mut().flat_map(|s| &mut s.turns) {
            let Some((then, by)) = kept.told else { continue };
            let Some(screen @ (.., Some((_, true)))) = kept.on(screens) else { continue };
            kept.look(screen);
            let (was, is) = (kept.place(then, screen), kept.place(kept.went, screen));
            let note = match is {
                None if was.is_some() && by == begun => "is not there any more: what is in that place now is something else.".into(),
                Some(_) if kept.went == Whereabouts::Changed => match then {
                    Whereabouts::There | Whereabouts::Moved(_) if by == begun => {
                        "has changed since then: make sure that it is still what they mean.".into()
                    }
                    _ => continue,
                },
                Some(place) if was.as_ref() != Some(&place) => format!(
                    "is at {place} now: the screen has moved since then, and where it was or under the pointer there may be something else."
                ),
                _ => continue,
            };
            let first = was.map(|place| format!(" at {place}")).unwrap_or_default();
            said += &format!(" What they went round{first} {note}");
        }
        said
    }

    /// What was gone round while that was said and the model has not been told: only what is new if these are `more` words of a
    /// sentence that it has begun to get. Not what is still being gone round: a line that comes from outside closes a piece of it
    /// before the rest. `begun`: how many things have been begun for the user.
    fn news(&mut self, ticket: u64, begun: usize, more: bool) -> &mut [Kept] {
        let is_over = self.sentences.back().is_some_and(|last| last.ticket != ticket);
        // The words can come before the first position of the pointer.
        let sentence = self.begin(ticket);
        if is_over {
            sentence.keep();
        }
        let from = if more { sentence.told } else { 0 };
        sentence.told = sentence.turns.len();
        sentence.begun.get_or_insert(begun);
        &mut sentence.turns[from..]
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
    /// The monitor as it was at one and at two times of the stroke, the last ones, to know what was changing by itself.
    looks: VecDeque<(f64, Option<Seen>)>,
    turns: Vec<Kept>,
    /// Where the pointer was after the last one.
    rest: Option<Rest>,
    /// How many of them are painted, and how many the model has been told.
    painted: usize,
    told: usize,
    /// What had been begun for the user when the model got the first words.
    begun: Option<usize>,
}

impl Sentence {
    fn add(&mut self, at: f64, p: Point, point: f64, seen: &dyn Fn() -> Option<Seen>) {
        if let Some(last) = self.closing.last_mut().filter(|last| last.turn.is_near(p, last.near)) {
            last.there = at;
        }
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
        if self.looks.back().is_none_or(|(t, _)| at - t >= LIVELY_MS) {
            if self.looks.len() == 2 {
                self.looks.pop_front();
            }
            self.looks.push_back((at, seen()));
        }
        if let Some(mut new) = closed(&self.stroke, point) {
            // With some of the path of others, it takes their place if it is better than them: they were a piece of it.
            let apart = self.closing.partition_point(|old| old.until <= new.from);
            if self.closing[apart..].iter().all(|old| new.worth > BETTER * old.worth) {
                new.seen = seen().map(|now| (now, self.looks.front().and_then(|(_, before)| before.clone())));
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
        self.looks.clear();
        for Closing { turn, seen, there, near, .. } in std::mem::take(&mut self.closing) {
            // The page may have moved in between, and then it is another thing in the same place.
            let is_same_thing = |k: &Kept| k.what.as_ref().zip(seen.as_ref()).is_none_or(|(what, (now, _))| what.is_still_in(now));
            let same = self.turns.iter().rposition(|k| shared(&k.turn.area, &turn.area) >= SAME && is_same_thing(k));
            if same.is_none() && self.turns.len() == MOST {
                continue;
            }
            let at = self.moved.map_or(turn.pts[0], |(_, p)| p);
            let has_left = !turn.is_near(at, near);
            self.rest = Some(Rest { turn: same.unwrap_or(self.turns.len()), at, near, until: there, has_left });
            if same.is_none() {
                let what = seen.map(|(now, before)| Known::of(turn.area, &now, before.as_ref()));
                self.turns.push(Kept { turn, what, went: Whereabouts::There, looked: None, told: None });
            }
        }
    }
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
            let turn = Turn { pts: Vec::new(), area };
            best = Some((i, Closing { turn, from, until, there: until, worth, near: CLOSE * point, seen: None }));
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
    use crate::core::glue::known::seen;
    use crate::core::glue::print::tests::{page, paint};
    use crate::core::screen::Bgra;

    impl Ink {
        /// The areas of the ones that there are for the model.
        fn tell(&mut self, ticket: u64, begun: usize, more: bool) -> Vec<Turn> {
            self.news(ticket, begun, more).iter().filter_map(Kept::now).collect()
        }
    }

    /// The pointer goes through these places at this speed (points per second), looked at every 20 ms, from a hand that trembles.
    struct Hand {
        ink: Ink,
        now: f64,
        at: Point,
        seen: Vec<Turn>,
        /// What there is on the monitor, once so many milliseconds have gone by.
        screen: Option<Box<dyn Fn(f64) -> Bgra>>,
    }

    impl Hand {
        fn at(x: f64, y: f64) -> Hand {
            Hand { ink: Ink::default(), now: 1000.0, at: Point::new(x, y), seen: Vec::new(), screen: None }
        }

        /// The monitor as it is now.
        fn frame(&self) -> Option<Frame> {
            self.screen.as_ref().map(|image| Frame::from_capture(image(self.now), DISPLAY, self.now))
        }

        fn look(&mut self) {
            self.now += 20.0;
            let k = self.now / 20.0;
            let p = Point::new(self.at.x + (k * 1.7).sin(), self.at.y + (k * 2.3).cos());
            let (ink, now) = (&mut self.ink, self.now);
            let screen = &self.screen;
            ink.add(1, now, p, 1.0, &|| screen.as_ref().map(|image| seen(&Frame::from_capture(image(now), DISPLAY, now), None)));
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
        hand.ink.add(2, hand.now + 20.0, hand.at, 1.0, &|| None);
        assert!(hand.ink.tell(2, 0, false).is_empty() && hand.ink.take_unpainted(2).is_none());
    }

    #[test]
    fn each_sentence_has_its_own_until_its_words_come() {
        let mut hand = Hand::at(100.0, 100.0);
        // They go on talking just after closing it: nothing says yet that it is whole.
        hand.round(Rect::new(300.0, 300.0, 100.0, 70.0), 0.0, 1.0, 800.0);
        assert!(hand.seen.is_empty());
        assert!(hand.ink.tell(1, 0, false).is_empty(), "nor for the model");
        hand.ink.add(2, hand.now + 20.0, hand.at, 1.0, &|| None);
        // Its words come later, and with another number.
        hand.ink.rename(1, 7);
        assert_eq!((hand.ink.tell(7, 0, false).len(), hand.ink.tell(2, 0, false).len()), (1, 0));
        // What is painted goes with the number it began with.
        assert!(hand.ink.take_unpainted(7).is_some_and(|(first, turns)| first == 1 && turns.len() == 1));
        assert!(hand.ink.take_unpainted(7).is_none(), "once");
        // Only the last ones are remembered.
        (10..20).for_each(|ticket| hand.ink.add(ticket, hand.now, hand.at, 1.0, &|| None));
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

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);

    /// What is told and what is painted of a line that is gone round in a monitor that is like that, by milliseconds since it was
    /// closed.
    fn told_after(ms: f64, screen: impl Fn(f64) -> Bgra + 'static) -> (Option<String>, Vec<Rect>) {
        // The turn takes a second, and it is known to be whole a bit after it.
        const CLOSED: f64 = 2_300.0;
        let line = Rect::new(60.0, 292.0, 400.0, 28.0);
        let mut hand = Hand::at(line.max_x(), line.middle().y);
        hand.screen = Some(Box::new(move |now| screen(now - CLOSED)));
        hand.round(line, 0.0, 1.0, 1_000.0);
        hand.rest(200.0);
        // Where the marks come out in the captures, it is painted with the reply.
        hand.ink.sentences[0].painted = 0;
        hand.now = CLOSED + ms;
        let shown = hand.frame().map(|f| (None, f.geometry, Some((Arc::new(f), true))));
        let told = hand.ink.told(1, 0, false, shown.as_slice());
        (told, hand.ink.take_unpainted(1).unwrap().1.iter().map(|turn| turn.area).collect())
    }

    #[test]
    fn what_has_moved_since_it_was_gone_round_is_told_and_painted_where_it_is() {
        let at = |told: &str| -> Vec<f64> {
            let area = told.split_once("this area with the pointer: ").unwrap().1.split_once(".)").unwrap().0;
            area.split(' ').map(|n| n.parse().unwrap()).collect()
        };
        let still = told_after(900.0, |_| page(1280, 720, 0, 1));
        let first = at(still.0.as_ref().unwrap());
        assert!((first[1] - 292.0).abs() < 14.0 && !still.0.unwrap().contains(MOVED), "{first:?}");
        // The page goes up, or down, once it is closed.
        for by in [-120, 48, 230] {
            let (told, painted) = told_after(900.0, move |ms| page(1280, 720, if ms < 0.0 { 0 } else { by }, 1));
            let told = told.unwrap();
            assert!(told.ends_with(MOVED), "{told}");
            assert_eq!(at(&told), [first[0], first[1] - f64::from(by), first[2], first[3]], "{by}");
            assert!(painted.len() == 1 && (painted[0].y - still.1[0].y + f64::from(by)).abs() < 0.5, "{painted:?}");
        }
    }

    /// With several monitors, a request may not have an image of the one where that is. What they went round is in the one that the
    /// model has, or not.
    #[test]
    fn in_an_image_from_before_it_is_where_it_was_or_nobody_knows() {
        let line = Rect::new(60.0, 292.0, 400.0, 28.0);
        for (up, note) in [(0, None), (96, Some(CHANGED)), (2_400, Some(CHANGED))] {
            let mut hand = Hand::at(line.max_x(), line.middle().y);
            hand.screen = Some(Box::new(|_| page(1280, 720, 0, 1)));
            hand.round(line, 0.0, 1.0, 1_000.0);
            hand.rest(200.0);
            let before = Frame::from_capture(page(1280, 720, up, 1), DISPLAY, 10.0);
            let before = [(Some(2), before.geometry, Some((Arc::new(before), false)))];
            let told = hand.ink.told(1, 0, false, &before).unwrap();
            assert!(told.contains("this area") && told.contains(" on screen 2.)"), "{told}");
            assert_eq!([MOVED, CHANGED, GONE].into_iter().find(|note| told.contains(note)), note, "{up}: {told}");
            // And the next request may not have it either.
            assert_eq!(hand.ink.since(0, &before), "");
        }
    }

    /// The image of a request, a bit later than the one before.
    fn next(image: Bgra, at: &mut f64) -> [Shown; 1] {
        *at += 100.0;
        let frame = Frame::from_capture(image, DISPLAY, *at);
        [(None, frame.geometry, Some((Arc::new(frame), true)))]
    }

    /// What is told of it, that much further up.
    fn higher(area: &str, up: i32) -> String {
        let mut n: Vec<i32> = area.split(' ').map(|n| n.parse().unwrap()).collect();
        n[1] -= up;
        n.iter().map(i32::to_string).collect::<Vec<_>>().join(" ")
    }

    /// The model was told of it with the words, and what it gets next are other images.
    #[test]
    fn where_it_is_now_goes_with_the_next_images() {
        const LINE: Rect = Rect::new(60.0, 292.0, 400.0, 28.0);
        let mut hand = Hand::at(LINE.max_x(), LINE.middle().y);
        hand.screen = Some(Box::new(|_| page(1280, 720, 0, 1)));
        hand.round(LINE, 0.0, 1.0, 1_000.0);
        hand.rest(200.0);
        let mut at = 9_000.0;
        let mut image = |up: i32, kind: u32| next(page(1280, 720, up, kind), &mut at);
        hand.ink.begin_task(1, false);
        assert_eq!(hand.ink.since(0, &image(48, 1)), "", "nobody has told it anything yet");
        let told = hand.ink.told(1, 0, false, &image(0, 1)).unwrap();
        let first = told.split_once("this area with the pointer: ").unwrap().1.split_once(".)").unwrap().0.to_string();
        let went = |place: &str| format!(" What they went round at {place} is ");
        // Once something has been done, it may have gone because of that.
        for begun in [0, 1] {
            for (up, kind) in [(0, 1), (48, 1), (48, 1), (-120, 1), (0, 1), (0, 2), (96, 1)] {
                let said = hand.ink.since(begun, &image(up, kind));
                let is_right = match (up, kind) {
                    (0, 1) => said.is_empty(),
                    (_, 1) => said.starts_with(&format!("{}at {} now: ", went(&first), higher(&first, up))),
                    _ if begun == 0 => said.starts_with(&format!("{}not there any more: ", went(&first))),
                    _ => said.is_empty(),
                };
                assert!(is_right, "{up}, page {kind}, {begun} done: {said:?}");
                // Where it is painted if that comes with the reply.
                assert_eq!(hand.ink.sentences[0].turns[0].now().is_some(), kind == 1);
            }
        }
        // It is told again with all the words: from then on, that is where the model knows that it was.
        assert!(hand.ink.told(1, 1, false, &image(48, 1)).unwrap().contains(&higher(&first, 48)));
        assert_eq!(hand.ink.since(1, &image(48, 1)), "");
        let back = hand.ink.since(1, &image(0, 1));
        assert!(back.starts_with(&format!("{}at {first} now: ", went(&higher(&first, 48)))), "{back:?}");
        // It was not anywhere when it was told, and it is there again: the page was loading.
        assert_eq!(hand.ink.told(1, 1, false, &image(0, 2)).as_deref(), Some(GONE));
        let there = hand.ink.since(1, &image(0, 1));
        assert!(there.starts_with(&format!(" What they went round is at {first} now: ")), "{there:?}");
        // The task was interrupted and goes on with another number. After it, another one.
        for (task, goes_on) in [(1, false), (2, true), (2, false)] {
            hand.ink.begin_task(task, goes_on);
            assert_ne!(hand.ink.since(1, &image(0, 1)), "", "{task}");
        }
        hand.ink.begin_task(3, false);
        assert_eq!(hand.ink.since(1, &image(0, 1)), "");
    }

    /// A line that has been gone round, with the pointer resting where that ended, and what is told of it.
    fn gone_round(turns: f64) -> (Hand, String) {
        const LINE: Rect = Rect::new(60.0, 292.0, 400.0, 28.0);
        let mut hand = Hand::at(LINE.max_x(), LINE.middle().y);
        hand.screen = Some(Box::new(|_| page(1280, 720, 0, 1)));
        hand.round(LINE, 0.0, turns, 1_000.0 * turns);
        hand.rest(300.0);
        let told = hand.ink.told(1, 0, false, &next(page(1280, 720, 0, 1), &mut 9_000.0)).unwrap();
        let place = told.split_once("this area with the pointer: ").unwrap().1.split_once(".)").unwrap().0.to_string();
        (hand, place)
    }

    #[test]
    fn where_the_line_ends_is_told_only_if_they_go_somewhere_else() {
        // Also twice round it: the second time is not another one, and the pointer is where that one ended.
        for turns in [1.0, 2.0] {
            let (mut hand, _) = gone_round(turns);
            let image = next(page(1280, 720, 0, 1), &mut 9_000.0);
            let end = hand.at;
            let is_nothing = |hand: &mut Hand, more: bool| hand.ink.pointer(1, &[hand.at], 0, more, &image) == Pointer::Nothing;
            assert!(is_nothing(&mut hand, false) && is_nothing(&mut hand, true), "{turns}");
            // A hand that rests goes a bit to one side.
            hand.go(end.x + 6.0, end.y + 5.0, 50.0);
            assert!(is_nothing(&mut hand, true), "{turns}");
            let there = hand.now;
            hand.go(end.x + 300.0, end.y + 90.0, 900.0);
            hand.rest(300.0);
            // And it does not matter if it comes back.
            for _ in 0..2 {
                let Pointer::After(time) = hand.ink.pointer(1, &[hand.at], 0, true, &image) else { panic!("{turns}") };
                assert!((there..there + 40.0).contains(&time), "{turns}: {time}, and it left at {there}");
                hand.go(end.x, end.y, 900.0);
            }
        }
        // It goes on without stopping, a bit more round the line and then somewhere else, or it is there when the sentence ends.
        for (turns, stays, goes) in [(1.0, 60.0, true), (1.12, 0.0, true), (1.0, 60.0, false)] {
            let mut hand = Hand::at(460.0, 306.0);
            hand.round(Rect::new(60.0, 292.0, 400.0, 28.0), 0.0, turns, 1_000.0);
            hand.rest(stays);
            let (there, image) = (hand.now, next(page(1280, 720, 0, 1), &mut 9_000.0));
            if goes {
                hand.go(hand.at.x + 40.0, hand.at.y + 400.0, 1_200.0);
            }
            hand.ink.end(1);
            assert!(hand.ink.told(1, 0, false, &image).is_some());
            let away = Point::new(900.0, 600.0);
            let Pointer::After(time) = hand.ink.pointer(1, &[away], 0, false, &image) else { panic!("{turns}, {stays}") };
            assert!((there..there + 25.0).contains(&time), "{turns}, {stays}: {time}, and it left at {there}");
        }
        // Of the monitors that are not for the model, nobody follows the hand.
        let (mut hand, _) = gone_round(1.0);
        let image = next(page(1280, 720, 0, 1), &mut 9_000.0);
        let there = hand.now;
        assert_eq!(hand.ink.pointer(1, &[hand.at, Point::new(3_000.0, 300.0)], 0, true, &image), Pointer::After(there));
        // Nor has the model been told of what they went round there.
        let mut hand = Hand::at(2_100.0, 300.0);
        hand.round(Rect::new(1_700.0, 280.0, 400.0, 40.0), 0.0, 1.0, 1_000.0);
        hand.rest(300.0);
        assert_eq!(hand.ink.told(1, 0, false, &image), None);
        assert_eq!(hand.ink.pointer(1, &[hand.at], 0, false, &image), Pointer::Itself);
    }

    /// «Delete this… no, this one»: they turn the wheel between one and the other, and both are in the same place of the screen.
    #[test]
    fn what_is_gone_round_once_the_page_has_moved_is_another_thing_in_the_same_place() {
        const LINE: Rect = Rect::new(60.0, 292.0, 400.0, 28.0);
        for up in [0, 48, 240, 480] {
            let mut hand = Hand::at(LINE.max_x(), LINE.middle().y);
            hand.screen = Some(Box::new(|_| page(1280, 720, 0, 1)));
            hand.round(LINE, 0.0, 1.0, 1_000.0);
            hand.go(900.0, 600.0, 900.0);
            hand.screen = Some(Box::new(move |_| page(1280, 720, up, 1)));
            hand.round(LINE, 0.0, 1.0, 1_000.0);
            hand.rest(300.0);
            let told = hand.ink.told(1, 0, false, &next(page(1280, 720, up, 1), &mut 9_000.0)).unwrap();
            let all = told.split_once("with the pointer: ").unwrap().1.split_once(".)").unwrap().0;
            let areas: Vec<f64> = all.split("; ").map(|area| area.split(' ').nth(1).unwrap().parse().unwrap()).collect();
            // The first one, wherever it is now if it is in view, and the last one, where they have just gone round it.
            let expected: Vec<f64> = [292.0 - f64::from(up), 292.0].into_iter().filter(|y| *y > 0.0).skip(usize::from(up == 0)).collect();
            let is_right = areas.len() == expected.len() && areas.iter().zip(&expected).all(|(a, b)| (a - b).abs() < 14.0);
            assert!(is_right, "{up} up: {told}");
        }
    }

    #[test]
    fn the_next_sentence_is_told_that_the_pointer_has_not_moved_since() {
        let still = |place: &str| Pointer::Still(format!("(The user's pointer is still where they went round this area: {place}.)"));
        // In the task that is open, or in the next one.
        for task in [1, 2] {
            let mut at = 9_000.0;
            let mut image = |up: i32, kind: u32| next(page(1280, 720, up, kind), &mut at);
            let (mut hand, place) = gone_round(1.0);
            hand.ink.begin_task(1, true);
            let (here, elsewhere) = (hand.at, Point::new(hand.at.x + 40.0, hand.at.y));
            let near = Point::new(here.x - 5.0, here.y + 6.0);
            hand.ink.add(2, hand.now + 5_000.0, near, 1.0, &|| None);
            hand.ink.begin_task(task, false);
            let mut said = |points: &[Point], more: bool, image: [Shown; 1]| {
                assert_eq!(hand.ink.told(2, 0, more, &image), None, "that is of the sentence before");
                hand.ink.pointer(2, points, 0, more, &image)
            };
            assert_eq!(said(&[here, near], false, image(0, 1)), still(&place));
            assert_eq!(said(&[here, near], true, image(0, 1)), Pointer::Nothing, "it was told with the first words");
            assert_eq!(said(&[here, near], false, image(0, 1)), still(&place), "all of them again");
            // They have gone somewhere else, or they come from there.
            assert_eq!(said(&[here, elsewhere], false, image(0, 1)), Pointer::Itself);
            assert_eq!(said(&[elsewhere, here], false, image(0, 1)), Pointer::Itself);
            // The screen has moved, and what is under the pointer is something else: they can mean one or the other.
            let Pointer::ButMoved(note) = said(&[here], false, image(48, 1)) else { panic!("task {task}") };
            assert!(note.contains(&format!("went round what is at {} now, but the screen has: they may", higher(&place, 48))), "{note}");
            assert_eq!(said(&[here], false, image(0, 2)), Pointer::Itself, "it is another page");
            // From then on, the model knows where it is.
            said(&[here], false, image(0, 1));
            assert!(hand.ink.since(0, &image(48, 1)).contains(&higher(&place, 48)));
        }
    }

    /// The last thing that they went round is the one that they are at.
    #[test]
    fn the_pointer_is_where_they_went_round_the_last_one() {
        let image = next(page(1280, 720, 0, 1), &mut 9_000.0);
        let (mut hand, first) = gone_round(1.0);
        hand.round(Rect::new(600.0, 388.0, 300.0, 28.0), 0.0, 1.0, 1_000.0);
        hand.rest(300.0);
        let told = hand.ink.told(1, 0, true, &image).unwrap();
        let second = told.split_once("this area with the pointer: ").unwrap().1.split_once(".)").unwrap().0;
        assert_ne!(first, second);
        assert_eq!(hand.ink.pointer(1, &[hand.at], 0, true, &image), Pointer::Nothing);
        for ticket in [2, 3] {
            hand.ink.add(ticket, hand.now + 5_000.0, hand.at, 1.0, &|| None);
            let Pointer::Still(told) = hand.ink.pointer(ticket, &[hand.at], 0, false, &image) else { panic!("{ticket}") };
            assert!(told.contains(second) && !told.contains(&first), "{ticket}: {told}");
        }
        // And back to the first one.
        hand.round(Rect::new(60.0, 292.0, 400.0, 28.0), 0.0, 1.0, 1_000.0);
        hand.rest(300.0);
        hand.ink.add(2, hand.now + 5_000.0, hand.at, 1.0, &|| None);
        let Pointer::Still(told) = hand.ink.pointer(2, &[hand.at], 0, false, &image) else { panic!() };
        assert!(told.contains(&first), "{told}");
    }

    /// «Delete this one and this one»: what is below the first one goes up when it goes.
    #[test]
    fn when_the_first_of_two_goes_the_model_knows_where_the_second_one_is() {
        const LINE: Rect = Rect::new(60.0, 292.0, 400.0, 28.0);
        const OTHER: Rect = Rect::new(60.0, 388.0, 400.0, 28.0);
        let mut hand = Hand::at(LINE.max_x(), LINE.middle().y);
        hand.screen = Some(Box::new(|_| page(1280, 720, 0, 1)));
        for line in [LINE, OTHER] {
            hand.round(line, 0.0, 1.0, 1_000.0);
            hand.rest(300.0);
        }
        let mut at = 9_000.0;
        let told = hand.ink.told(1, 0, false, &next(page(1280, 720, 0, 1), &mut at)).unwrap();
        let areas = told.split_once("these areas with the pointer: ").unwrap().1.split_once(".)").unwrap().0;
        let (first, second) = areas.split_once("; ").unwrap();
        // The line that they went round first is not there, and what is above it has not moved.
        let mut left = page(1280, 720, 24, 1);
        paint(&mut left, Rect::new(0.0, 0.0, 1280.0, 288.0), (0, 0), 1);
        let left = next(left, &mut at);
        let moved = format!(" What they went round at {second} is at {} now: ", higher(second, 24));
        let said = hand.ink.since(1, &left);
        assert!(said.starts_with(&moved) && said.matches("What they went round").count() == 1, "{said:?}");
        // If nobody has done anything, the first one is not there either.
        let said = hand.ink.since(0, &left);
        assert!(said.starts_with(&format!(" What they went round at {first} is not there any more: ")) && said.contains(&moved), "{said:?}");
    }

    #[test]
    fn what_is_not_on_the_screen_any_more_is_not_told_where_it_was() {
        let (told, painted) = told_after(900.0, |ms| page(1280, 720, 0, if ms < 0.0 { 1 } else { 2 }));
        assert_eq!((told.as_deref(), painted.len()), (Some(GONE), 0));
        // If only that place changes, it may still be it.
        let lit = |ms: f64| {
            let mut image = page(1280, 720, 0, 1);
            if ms >= 0.0 {
                image.fill_rect(Rect::new(60.0, 292.0, 400.0, 28.0), 200, 120, 40);
            }
            image
        };
        let (told, painted) = told_after(900.0, lit);
        assert!(told.is_some_and(|told| told.contains("this area") && told.ends_with(CHANGED)) && painted.len() == 1);
        // Of what moves by itself they mean the place, whatever there is in it: a film that never stops.
        let film = |ms: f64| page(1280, 720, 0, 100 + ((ms + 5_000.0) / 40.0) as u32);
        let (told, painted) = told_after(900.0, film);
        assert!(told.is_some_and(|told| told.contains("this area") && !told.contains(MOVED)) && painted.len() == 1);
    }

    #[test]
    fn on_a_sharper_screen_everything_is_as_much_bigger() {
        let mut ink = Ink::default();
        let small = |k: f64| Point::new(500.0 + 11.0 * k.cos(), 500.0 + 11.0 * k.sin());
        for i in 0..60 {
            ink.add(1, f64::from(i) * 20.0, small(f64::from(i) / 8.0), 2.0, &|| None);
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
