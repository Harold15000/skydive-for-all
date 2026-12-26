//! A place with nothing in it, such as a gap in a page. There is nothing to know it by, and what is around it can be of two things: the
//! page, which goes, and its window, the desktop and the rest, which stay. So what is looked at is what goes somewhere else between one
//! image and the next one: a place that is among it, or on the same sheet, goes with it.

use super::is_bare;
use super::print::{self, By, Edge, Place, Print, SURE, Seen, Skips, THROUGH};
use super::sheet::{ANOTHER, Around, Sheet, goes};
use crate::core::geometry::{Point, Rect};
use crate::core::screen::Bgra;

/// The edges that are looked at, of the ones that are not where they were. With fewer than a few, nothing has gone.
const EDGES: usize = 240;
const A_FEW: usize = 12;
/// This much of what has changed has to go to the same place, or to have come from the same one: a page also shows other things. If nobody
/// can say which place it is, these many are looked at closely.
const TOGETHER: f64 = 0.35;
const MAYBE: usize = 3;
/// A part of the screen has another thing if this much of what there was is not there.
const REPLACED: f64 = 0.6;
/// It is as it was if this much of it is, and these many of its points at least are seen.
const AS_IT_WAS: f64 = 0.7;
const FEW_POINTS: usize = 6;
/// What has changed is not only a thing if it is this many times bigger.
const AROUND: f64 = 4.0;
/// The points of a place that are looked at to know if anything has changed in it, about.
const LOOKED: f64 = 2_000.0;
/// What came out less than this before it went had been going from before. And with nothing new for this long, it has all come out.
const FRESH_MS: f64 = 200.0;
/// What it is on goes again if what stays of it is not this much more than the last time: it can have something that is always there. If
/// it is, it may be only a part of it that goes, or something else.
const A_PART: f64 = 0.2;
/// There is another page where it was if there is less than this of it.
const MOST: f64 = 0.5;
/// Something has a sheet of its own if less than this of where it is belongs to the other one.
const ITS_OWN: f64 = 0.05;
/// What little there is in a place is what a mark is about if it is this part of the place at least, as in a big one there are more things; if
/// it is not this many times longer than wide, as the cursor of a text goes on and off; and if there is this much around it, in points, as
/// what is at the border of the place is of something else.
const LITTLE: f64 = 0.125;
const THIN: f64 = 6.0;
const MARGIN: f64 = 3.0;

/// What has happened between two images of a monitor.
#[derive(Debug)]
pub struct Step {
    /// What has gone somewhere else: the page of each pane goes its own way.
    went: Vec<Went>,
    rest: Rest,
}

/// What has happened besides.
#[derive(Debug)]
enum Rest {
    /// Nothing, or almost: the edges that are not where they were. And where there is something new.
    Still { gone: Vec<Edge>, come: Option<Rect> },
    /// There is something else in this part.
    Other { area: Rect, come: Option<Rect> },
}

/// Something has gone somewhere else, all together.
#[derive(Debug)]
struct Went {
    way: By,
    /// Where it was: all of it, and some of its edges.
    was: Rect,
    edges: Vec<Edge>,
    /// How many are not where they were.
    gone: usize,
    /// The part of the image where it may be seen: until the furthest thing on its way that is not where it was.
    until: Rect,
}

impl Step {
    /// `guess`: how far it may have gone. `seen`: how much is seen of each pixel through what the app had painted, if it was the same in
    /// the two.
    pub fn between(before: &Bgra, image: &Bgra, guess: By, scale: f64, seen: Seen) -> Step {
        let (whole, reach) = (print::whole(image), print::reach(scale));
        // The page goes below the dark of a spotlight too.
        let skips: Skips = &|x, y| seen(x, y).is_none_or(|k| k < THROUGH);
        // What there is in one of them and not in the other one. First, where: there it is looked at closely.
        let counts = |e: &Edge| !e.is_of_the_app(skips);
        let pairs = [(before, image), (image, before)];
        let mut all = print::changed(pairs, &whole, EDGES, reach, counts);
        let around = |edges: &Vec<Edge>| box_of(&points(edges), 0).and_then(|area| area.inset(-0.1 * whole.h).intersection(&whole));
        let areas = all.each_ref().map(around);
        let is_almost = |all: Rect, area: Rect| 0.9 * all.w * all.h < area.w * area.h;
        match areas {
            // When a page goes, it is the same one.
            [Some(a), Some(b)] if is_almost(a.union(b), a) && is_almost(a.union(b), b) => {
                all = print::changed(pairs, &a.union(b), EDGES, reach, counts);
            }
            _ => {
                for ((pair, area), found) in pairs.into_iter().zip(areas).zip(&mut all) {
                    *found = area.map_or_else(Vec::new, |area| print::changed([pair], &area, EDGES, reach, counts).concat());
                }
            }
        }
        let [mut gone, mut come] = all.map(print::mixed);
        let mut went: Vec<Went> = Vec::new();
        while let Some(one) = Went::of(before, image, &gone, &come, guess) {
            let (all, until) = (gone.len(), one.leaves(&mut gone, before, image, one.way));
            one.leaves(&mut come, image, before, back(one.way));
            went.push(Went { gone: all - gone.len(), until, ..one });
        }
        // What looks the same both ways says nothing of where each one was.
        for i in 0..went.len() {
            let others: Vec<By> = went.iter().map(|w| w.way).filter(|way| *way != went[i].way).collect();
            let own = went[i].edges.iter().filter(|e| !others.iter().any(|way| e.is_exactly_at(before, image, *way)));
            let own: Vec<(i32, i32)> = own.map(|e| (e.x, e.y)).collect();
            went[i].was = box_of(&own, own.len() / 20).unwrap_or(went[i].was);
        }
        let come = box_of(&points(&come), 0).filter(|_| come.len() >= 2);
        if let Some(area) = box_of(&points(&gone), gone.len() / 20).filter(|_| gone.len() >= A_FEW) {
            let there = print::edges(before, &area, EDGES, reach, |e| !e.is_of_the_app(skips));
            let changed = there.iter().filter(|e| !e.is_exactly_at(before, image, (0, 0))).count();
            if changed as f64 >= REPLACED * there.len() as f64 {
                return Step { went, rest: Rest::Other { area, come } };
            }
        }
        Step { went, rest: Rest::Still { gone, come } }
    }

    /// Where each thing that has gone went.
    pub fn ways(&self) -> impl Iterator<Item = By> {
        self.went.iter().map(|went| went.way)
    }

    /// The part where there is something else, if nothing has gone.
    pub fn other(&self) -> Option<Rect> {
        match self.rest {
            Rest::Other { area, .. } => Some(area),
            Rest::Still { .. } => None,
        }
    }

    /// What was in a place is not there any more, and neither is a good part of what was around it.
    pub fn takes(&self, place: Rect) -> bool {
        let is_around = |area: Rect| area.contains(place.middle()) && area.w * area.h >= AROUND * place.w * place.h;
        self.went.iter().map(|went| went.was).chain(self.other()).any(is_around)
    }

    /// All that has gone went that way, and what there is around that place is not something else.
    pub fn is_the_way(&self, way: By, place: Rect) -> bool {
        self.went.iter().all(|went| went.way == way) && self.other().is_none_or(|area| !area.contains(place.middle()))
    }

    /// What was in a place has gone out of view with its page.
    pub fn takes_out(&self, place: Rect, before: &Bgra, image: &Bgra, seen: Seen) -> bool {
        self.went.iter().any(|went| went.takes_out(place, before, image, seen))
    }
}

impl Went {
    /// Where it is.
    fn now(&self) -> Rect {
        moved(self.was, self.way)
    }

    /// The part of the image where it is seen, at least.
    fn view(&self) -> Rect {
        self.was.union(self.now())
    }

    /// It may be of it: a page has the same columns all along, and a gap may be the nearest thing to where it ends.
    fn is_on_its_way(&self, e: &Edge) -> bool {
        let (view, p) = (self.view(), e.point());
        let near = view.inset(-0.1 * view.w.min(view.h));
        match self.way {
            (0, _) => near.x <= p.x && p.x < near.max_x(),
            (_, 0) => near.y <= p.y && p.y < near.max_y(),
            _ => near.contains(p),
        }
    }

    /// Of the edges that are not in the other image where they were in this one, leaves the ones that have not gone `by` with it. What may
    /// be out of view that far is not one of them. Returns the part of this image where it may be seen.
    fn leaves(&self, edges: &mut Vec<Edge>, this: &Bgra, other: &Bgra, by: By) -> Rect {
        let on_its_way = edges.iter().filter(|e| self.is_on_its_way(e)).map(Edge::point);
        let until = on_its_way.fold(self.view(), |until, p| until.union(Rect::new(p.x, p.y, 1.0, 1.0)));
        let is_out = |e: &Edge| self.is_on_its_way(e) && !until.contains(e.back(back(by)).point());
        edges.retain(|e| !e.is_exactly_at(this, other, by) && !is_out(e));
        until
    }

    /// What was in a place has gone out of view with it: what was further that way has gone too, and what is in the place now was behind
    /// it. If what was further is still there, it is only that one that is missing, and the rest takes its room.
    fn takes_out(&self, place: Rect, before: &Bgra, image: &Bgra, seen: Seen) -> bool {
        let (way, was) = (self.way, self.was);
        let (whole, to, is_across) = (print::whole(image), moved(place, way), way.0.abs() > way.1.abs());
        // As wide as what has gone.
        let path = place.union(to).union(match is_across {
            true => Rect::new(place.x, was.y, place.w, was.h),
            false => Rect::new(was.x, place.y, was.w, place.h),
        });
        let far = |e: &Edge| match is_across {
            true => (place.x - f64::from(e.x)).max(f64::from(e.x) - place.max_x()),
            false => (place.y - f64::from(e.y)).max(f64::from(e.y) - place.max_y()),
        };
        let skips: Skips = &|x, y| seen(x, y).is_none_or(|k| k < THROUGH);
        let there = print::edges(before, &path, EDGES, 2, |e| far(e) > 0.0 && !e.is_of_the_app(skips));
        // The nearest of it says more.
        let (size, mut goes, mut stays) = (if is_across { place.w } else { place.h }, 0.0, 0.0);
        for e in &there {
            let sum = if e.is_exactly_at(before, image, (0, 0)) { &mut stays } else { &mut goes };
            *sum += 1.0 / (far(e) + size).powi(2);
        }
        let is_new = |e: &Edge| !e.is_of_the_app(skips) && !e.is_exactly_at(image, before, (0, 0));
        let new = print::edges(image, &place, EDGES / 4, 2, is_new);
        let was_behind = new.iter().filter(|e| e.is_exactly_at(image, before, back(way))).count();
        2 * was_behind >= new.len() && if there.is_empty() { !whole.contains(to.middle()) } else { goes > stays }
    }

    /// `gone`: the edges that are not where they were. `come`: the ones that were not there.
    fn of(before: &Bgra, image: &Bgra, gone: &[Edge], come: &[Edge], guess: By) -> Option<Went> {
        let near = |edges: &[Edge], image: &Bgra, guess: By| match edges.len() {
            ..A_FEW => Vec::new(),
            _ => print::near(edges, &print::whole(image), image, (0, 0), guess),
        };
        // What goes out of view is nowhere, and neither is where what comes into view was: with one of the two it is enough.
        let there = near(gone, image, guess);
        let here: Vec<Place> = near(come, before, back(guess)).into_iter().map(|p| Place { by: back(p.by), ..p }).collect();
        let clear = [&there, &here].into_iter().filter(|all| all.len() == 1).flatten().max_by(|a, b| a.like.total_cmp(&b.like));
        let maybe = || [&there, &here].into_iter().flat_map(|all| all.iter().take(MAYBE)).filter(|p| p.like >= TOGETHER).copied().collect();
        let ways: Vec<Place> = clear.map_or_else(maybe, |place| vec![*place]);
        // To the pixel: there are many steps, one after another.
        let with = |by: By| {
            let went = gone.iter().filter(|e| is_further(e, before, image, by)).count();
            (went, come.iter().filter(|e| is_further(e, image, before, back(by))).count())
        };
        let beside = (-3..=3).flat_map(|y| (-3..=3).map(move |x: i32| (x, y)));
        let close = ways.iter().flat_map(|way| beside.clone().map(|(x, y): By| ((way.by.0 + x, way.by.1 + y), x.abs() + y.abs())));
        let (way, _, (went, came)) = close.map(|(by, far)| (by, far, with(by))).max_by_key(|(_, far, n)| (n.0 + n.1, -far))?;
        let is_most = |some: usize, all: &[Edge]| all.len() >= A_FEW && some as f64 >= TOGETHER * all.len() as f64;
        if way == (0, 0) || went + came < A_FEW || !is_most(went, gone) && !is_most(came, come) {
            return None;
        }
        let went = gone.iter().filter(|e| is_further(e, before, image, way)).copied();
        let came = come.iter().filter(|e| is_further(e, image, before, back(way))).map(|e| e.back(way));
        let edges: Vec<Edge> = went.chain(came).collect();
        // One that is alone may be there by chance.
        let was = box_of(&points(&edges), edges.len() / 20)?;
        Some(Went { way, was, edges, gone: gone.len(), until: was.union(moved(was, way)) })
    }

    /// A page goes up and down, and takes its margins. What goes to a side may be a strip of it, and only takes what is in its rows.
    fn is_along(&self, place: Rect) -> bool {
        let (x, y) = self.way;
        x == 0 || y == 0 && is_side_by_side((place.y, place.max_y()), (self.was.y, self.was.max_y()))
    }
}

fn back(by: By) -> By {
    (-by.0, -by.1)
}

/// It is further on in the other image. A straight line, such as the border of a window, looks like itself further on: what was already
/// there has not gone there.
fn is_further(e: &Edge, this: &Bgra, other: &Bgra, by: By) -> bool {
    e.is_exactly_at(this, other, by) && !e.is_exactly_at(this, this, by)
}

fn points(edges: &[Edge]) -> Vec<(i32, i32)> {
    edges.iter().map(|e| (e.x, e.y)).collect()
}

/// The part of the image where they are, without some of the furthest ones on each side.
fn box_of(points: &[(i32, i32)], spare: usize) -> Option<Rect> {
    let side = |of: &dyn Fn(&(i32, i32)) -> i32| {
        let mut all: Vec<i32> = points.iter().map(of).collect();
        all.sort_unstable();
        Some((f64::from(*all.get(spare)?), f64::from(*all.get(all.len().checked_sub(1 + spare)?)?)))
    };
    let ((x0, x1), (y0, y1)) = (side(&|p| p.0)?, side(&|p| p.1)?);
    Some(Rect::new(x0, y0, x1 - x0 + 1.0, y1 - y0 + 1.0))
}

pub fn moved(area: Rect, by: By) -> Rect {
    Rect::new(area.x + f64::from(by.0), area.y + f64::from(by.1), area.w, area.h)
}

/// The two are the same part of the image, or almost: a few of its edges are not always seen.
fn is_about(a: Rect, b: Rect) -> bool {
    let size = |r: Rect| r.w * r.h;
    a.intersection(&b).is_some_and(|both| size(both) >= 0.7 * size(a.union(b)))
}

/// Half of the shorter one is in the other one, or more.
fn is_side_by_side(a: (f64, f64), b: (f64, f64)) -> bool {
    2.0 * (a.1.min(b.1) - a.0.max(b.0)) >= (a.1 - a.0).min(b.1 - b.0)
}

/// What goes that `way` in this area is the same as what went `last` in that `view`. A page shows more of itself, or less, and always in
/// the same columns.
fn is_of(view: Rect, last: By, area: Rect, way: By) -> bool {
    let columns = is_side_by_side((area.x, area.max_x()), (view.x, view.max_x()));
    let rows = is_side_by_side((area.y, area.max_y()), (view.y, view.max_y()));
    match way {
        (0, y) if y != 0 && last.0 == 0 => columns,
        (x, 0) if x != 0 && last.1 == 0 => rows,
        _ => columns && rows,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum With {
    /// Nothing that has gone took it.
    Nothing,
    /// It goes with what goes.
    It,
    /// With something that was already going when it came out: nobody knows how far.
    Who,
}

/// Something on the same sheet that has gone without taking the place: how far, where it has been, and how much there was that stayed.
#[derive(Clone, Copy, Debug)]
struct Other {
    gone: By,
    last: By,
    view: Rect,
    stays: f64,
}

impl Other {
    /// It goes further, or it comes back.
    fn and(self, was: Rect, way: By) -> Other {
        let gone = (self.gone.0 + way.0, self.gone.1 + way.1);
        Other { gone, last: way, view: self.view.union(was).union(moved(was, way)), ..self }
    }

    /// If it goes up and down, in its columns. If it goes to the sides, in its rows. All the page is not one of its parts.
    fn is_the_same(&self, was: Rect, way: By) -> bool {
        let of = |r: Rect| if way.0 == 0 { (r.x, r.max_x()) } else { (r.y, r.max_y()) };
        let (then, now) = (of(self.view), of(was));
        let both = then.1.min(now.1) - then.0.max(now.0);
        (self.last.0 == 0) == (way.0 == 0) && 2.0 * both >= (then.1 - then.0).max(now.1 - now.0)
    }
}

/// How a place was before something began to come out over it, and when it did it the first time and the last one.
#[derive(Clone, Debug)]
struct Open {
    /// Where all its sheet was, and what there was around it.
    sheet: Rect,
    print: Option<Print>,
    /// What came out does not cover it any more, but some of it may still be there.
    is_going: bool,
    since: f64,
    last: f64,
}

#[derive(Debug)]
pub struct Plain {
    /// Where it was in the image where it was chosen, and the scale of the letters there.
    core: Rect,
    scale: f64,
    with: With,
    /// What has gone near it. It may be what it is on, and it is not known yet.
    other: Option<Other>,
    /// How far what it goes with has gone, the part of the image where it has been, and how much of it was left. None: it has not been
    /// seen going, but it is that far.
    gone: By,
    last: By,
    view: Option<Rect>,
    left: usize,
    /// How much of what there is in that part stayed where it was the last time, from 0 to 1.
    stayed: f64,
    /// How far it had gone when the last of it went out of view, and which way it was going: nobody knows how much further it goes,
    /// but it comes back by the same place.
    out: Option<(By, By)>,
    is_in_view: bool,
    /// Something else is over it.
    is_covered: bool,
    /// How it was without what comes out over it now, or covers it.
    open: Option<Open>,
    /// Where something else came last, and how far it was then: also with something else in all of that part, that is only beside it.
    beside: Option<(By, Rect)>,
    /// Where the last window that has come to it is now. It is one all the way, even if once its border cannot be seen below a line of
    /// the app.
    window: Option<Rect>,
    /// What little there was in it, and since when it is not there. And if there was nothing yet when the place was chosen.
    little: Option<Little>,
    missing: Option<f64>,
    is_late: bool,
    /// The brightness of some of its points the last time that nothing moved, of the ones that have been seen.
    points: Vec<Option<i32>>,
    /// When something came out, and where.
    fresh: Option<(f64, Rect)>,
}

impl Plain {
    /// `seen`: how much is seen of each pixel of the image through what the app had painted.
    pub fn new(image: &Bgra, core: Rect, scale: f64, seen: Seen) -> Plain {
        let little = Little::of(image, core, scale, seen);
        Plain {
            is_late: little.is_none(),
            little,
            missing: None,
            core,
            scale,
            with: With::Nothing,
            other: None,
            gone: (0, 0),
            last: (0, 0),
            view: None,
            left: 0,
            stayed: 0.0,
            out: None,
            is_in_view: true,
            is_covered: false,
            open: None,
            beside: None,
            window: None,
            points: lights(image, core, seen).unwrap_or_default(),
            fresh: None,
        }
    }

    /// How far it is from where it was.
    pub fn by(&self) -> By {
        if self.with == With::It { self.gone } else { (0, 0) }
    }

    pub fn is_seen(&self) -> bool {
        self.is_in_view && !self.is_covered
    }

    pub fn is_in_view(&self) -> bool {
        self.is_in_view
    }

    /// It is known how far it is.
    pub fn is_sure(&self) -> bool {
        self.out.is_none() && self.with != With::Who
    }

    /// It is soon after it was chosen: if there was nothing, what little there is now is what it is about.
    pub fn comes_out(&mut self, image: &Bgra, seen: Seen) {
        if self.is_late {
            (self.little, self.missing) = (Little::of(image, self.core, self.scale, seen), None);
        }
    }

    /// Since when what little there was in the place is not there, nor anything else.
    pub fn missing(&self) -> Option<f64> {
        self.missing
    }

    /// While it is covered, or out of view, it is as it was before.
    pub fn look_for_little(&mut self, image: &Bgra, at: f64, seen: Seen) {
        let little = self.little.as_ref().filter(|_| self.is_seen() && self.is_sure());
        if let Some(is_gone) = little.and_then(|little| little.is_gone(image, self.by(), seen)) {
            self.missing = is_gone.then(|| self.missing.unwrap_or(at));
        }
    }

    /// It has been found there. `view`: the part of the image where what says it is.
    pub fn found(&mut self, by: By, view: Option<Rect>, image: &Bgra, at: f64, seen: Seen) {
        // What was over it may not have all gone yet.
        let way = (by.0 - self.by().0, by.1 - self.by().1);
        self.open = self.open.take().map(|open| Open { sheet: moved(open.sheet, way), since: at, last: at, ..open });
        self.with = if by == (0, 0) { With::Nothing } else { With::It };
        (self.gone, self.view, self.stayed, self.left, self.out) = (by, view.filter(|_| by != (0, 0)), 0.0, 0, None);
        (self.is_in_view, self.is_covered) = (true, self.open.is_some());
        self.uncovers(image, at, seen);
        self.look_for_little(image, at, seen);
    }

    /// What it was known by, if in the last image there was already something over it, or coming out. Otherwise, that image says it better.
    pub fn was_known_by(&self, at: f64) -> Option<Option<&Print>> {
        self.open.as_ref().filter(|open| open.since < at).map(|open| open.print.as_ref())
    }

    /// What has happened from the image `before` to this one. `seen`: how much is seen of each pixel through what the app had painted, if
    /// it was the same in the two. False if nobody knows where it is now.
    pub fn step(&mut self, step: &Step, before: &Bgra, image: &Bgra, at: f64, seen: Seen) -> bool {
        let place = moved(self.core, self.by());
        if self.is_seen() && self.open.as_ref().is_none_or(|open| at - open.last >= FRESH_MS) {
            // The last image says how it is with nothing over it.
            self.open = None;
            if let Some(points) = lights(before, place, seen) {
                self.points.resize(points.len(), None);
                self.points.iter_mut().zip(points).for_each(|(was, is)| *was = is.or(*was));
            }
        }
        for went in &step.went {
            self.window = self.window.map(|window| if is_about(window, went.was) { went.now() } else { window });
        }
        if self.its(step, before, image, seen).is_some_and(|went| self.go(went, step, before, image, at, seen)) {
            return true;
        }
        // What goes covers what it goes over, unless it goes below it.
        let is_below = step.went.iter().any(|went| went.now().intersection(&place).is_some());
        if is_below && self.is_seen() && !is_the_same(before, image, place, seen) {
            let was = self.open.take().unwrap_or_else(|| self.as_it_is(before, at, seen));
            (self.is_covered, self.open) = (true, Some(Open { last: at, ..was }));
        }
        match &step.rest {
            Rest::Still { gone, come } => {
                if let Some(come) = come {
                    let before = self.fresh.filter(|(when, _)| at - when < FRESH_MS);
                    self.fresh = Some((at, before.map_or(*come, |(_, area)| area.union(*come))));
                }
                // The last of what it was going with is gone.
                let own = |view: Rect| gone.iter().filter(|e| view.contains(e.point())).count();
                if self.left > 0 && self.view.is_some_and(|view| 2 * own(view) >= self.left) {
                    return self.is_out();
                }
                if !is_below {
                    self.uncovers(image, at, seen);
                }
                self.covers(*come, before, image, at, seen);
                true
            }
            Rest::Other { area, come } => {
                let stayed = |view: Rect| Around::within(before, image, &view, place, None, seen).stayed();
                let is_page_there = self.with == With::It && self.view.and_then(stayed).is_some_and(|stayed| stayed >= MOST);
                if self.with != With::Nothing && self.is_its(*area, (0, 0)) && !is_page_there {
                    return self.is_out();
                }
                let (was_seen, is_there) = (!self.is_covered, area.contains(place.middle()));
                if !is_below {
                    self.uncovers(image, at, seen);
                }
                self.covers(*come, before, image, at, seen);
                if was_seen && !self.is_covered {
                    // It is not there any more, unless there is something else only beside it. A video is always in the same part.
                    let known = self.beside.filter(|(by, _)| *by == self.by()).map(|(_, area)| area);
                    let is_beside = |area: &Rect| {
                        known == Some(*area) || {
                            let around = Around::without(&sheet_at(before, place, seen), image, *area, place);
                            around.stays >= around.goes
                        }
                    };
                    let is_gone = is_there && self.is_as_it_was(image, place, seen) != Some(true);
                    let areas = [known.map_or(*area, |known| known.union(*area)), *area];
                    if let Some(area) = areas.into_iter().filter(|_| !is_gone).find(is_beside) {
                        self.beside = Some((self.by(), area));
                    } else {
                        let was = self.open.take().unwrap_or_else(|| self.as_it_is(before, at, seen));
                        // What was over it may be going away little by little, and what there was around it, coming back.
                        let like = |image: &Bgra| was.print.as_ref().map_or(0.0, |print| print.like(image, self.by(), seen));
                        self.is_covered = like(image) < SURE || !was.is_going && like(image) <= like(before);
                        self.open = Some(Open { last: at, ..was });
                    }
                }
                // With its page still there, it is only covered.
                !self.is_covered || is_page_there
            }
        }
    }

    /// Which one of the things that have gone may take it: when they are several, or something else has happened at the same time, the one
    /// that what is written around it went with. None: it was with none of them.
    fn its<'s>(&self, step: &'s Step, before: &Bgra, image: &Bgra, seen: Seen) -> Option<&'s Went> {
        let all: Vec<&Went> = step.went.iter().filter(|went| self.is_its(went.was, went.way)).collect();
        if all.is_empty() || all.len() == 1 && step.other().is_none() {
            return all.first().copied();
        }
        let place = moved(self.core, self.by());
        let sheet = sheet_at(before, place, seen);
        // Its page is seen where it has been, and nobody knows if it is further on too.
        let is_in_view = |went: &Went, to: &Edge| {
            let is_in = match self.view {
                Some(view) => view.union(went.view()).contains(to.point()),
                None => went.until.contains(to.point()) || !went.is_on_its_way(to),
            };
            is_in && (!self.is_in_view || sheet.has(to))
        };
        // None: it is still there, or it may be that far but it would not be seen.
        let goes = |went: &Went, e: &Edge| match e.is_exactly_at(before, image, went.way) {
            _ if e.is_exactly_at(before, image, (0, 0)) => None,
            true => is_further(e, before, image, went.way).then_some(true),
            false => is_in_view(went, &e.back(back(went.way))).then_some(false),
        };
        let around = |went: &Went| match self.view.filter(|_| !self.is_in_view) {
            // It is out of view, and what is there now is not what it is on.
            Some(view) => Around::with_in(before, &view, place, went.way, seen, |e| goes(went, e)),
            None => Around::with_on(&sheet, &print::whole(before), place, went.way, |e| goes(went, e)),
        };
        let (went, around) = all.iter().map(|went| (*went, around(went))).max_by(|(_, a), (_, b)| a.goes.total_cmp(&b.goes))?;
        match around.all {
            // There is nothing written around it, or it is still there.
            (0, 0) => all.iter().find(|went| went.was.contains(place.middle())).copied(),
            _ => (around.goes >= TOGETHER * (around.goes + around.stays)).then_some(went),
        }
    }

    /// Something has come out in that part of the image, at once or little by little: it may be over the place.
    fn covers(&mut self, come: Option<Rect>, before: &Bgra, image: &Bgra, at: f64, seen: Seen) {
        let place = moved(self.core, self.by());
        if !self.is_seen() || !come.is_some_and(|area| area.contains(place.middle())) {
            return;
        }
        let was = self.open.take().unwrap_or_else(|| self.as_it_is(before, at, seen));
        self.is_covered = sheet_at(image, place, seen).is_another(was.sheet);
        self.open = Some(Open { last: at, ..was });
    }

    /// How it is in an image, before something else comes out in the next one.
    fn as_it_is(&self, image: &Bgra, next: f64, seen: Seen) -> Open {
        let sheet = sheet_at(image, moved(self.core, self.by()), seen).area();
        let print = Print::around(image, self.core, self.by(), self.scale, seen);
        Open { sheet, print, is_going: false, since: next, last: next }
    }

    /// What was over the place, or instead of it, may have gone: then it is all as it was.
    fn uncovers(&mut self, image: &Bgra, at: f64, seen: Seen) {
        let place = moved(self.core, self.by());
        // The mark itself may not have gone yet, and it could be over the border of what is there.
        let is_bare = || lights(image, place, seen).is_some_and(|all| all.iter().all(Option::is_some));
        if self.is_covered && is_bare() && self.is_as_it_was(image, place, seen) == Some(true) {
            self.is_covered = self.open.as_ref().is_some_and(|open| sheet_at(image, place, seen).is_another(open.sheet));
            if let Some(open) = self.open.as_mut().filter(|_| !self.is_covered) {
                (open.is_going, open.since, open.last) = (true, at, at);
            }
        }
    }

    /// What it was going with is out of view.
    fn is_out(&mut self) -> bool {
        self.left = 0;
        match self.with {
            With::Nothing => true,
            With::It => {
                self.out.get_or_insert((self.gone, self.last));
                self.is_in_view = false;
                false
            }
            With::Who => {
                let is_back = |gone: i32, last: i32| gone.abs() <= 2 * last.abs().max(4);
                if is_back(self.gone.0, self.last.0) && is_back(self.gone.1, self.last.1) {
                    (self.with, self.gone, self.view) = (With::Nothing, (0, 0), None);
                    (self.is_in_view, self.is_covered) = (true, false);
                }
                true
            }
        }
    }

    /// This part is of what it goes with.
    fn is_its(&self, area: Rect, way: By) -> bool {
        self.view.is_none_or(|view| is_of(view, self.last, area, way))
    }

    /// What goes takes it, which until now was with nothing: how far it had already gone, if it did not look like what it is on, and
    /// where. None: it is something else.
    fn takes(&mut self, went: &Went, before: &Bgra, image: &Bgra, seen: Seen) -> Option<(By, Option<Rect>)> {
        let (way, was, now, middle) = (went.way, went.was, moved(went.was, went.way), self.core.middle());
        let (is_along, is_seen) = (went.is_along(self.core), self.is_seen());
        if self.is_covered && self.goes_below(went, image, seen) {
            return Some(((0, 0), None));
        }
        let is_as_it_was = is_the_same(before, image, self.core, seen);
        let is_among = was.contains(middle);
        let is_by = is_among || now.intersection(&self.core).is_some();
        let mut other = self.other.take().filter(|o| is_along && o.is_the_same(was, way));
        // What has already gone without taking it only does if it goes by the place itself.
        if is_by || is_along && other.is_none() {
            // What stays above or below all of what goes, such as the header of a window, says nothing of what is beside it.
            let is_beside = way.0 == 0 && was.y <= self.core.max_y() && self.core.y <= was.max_y();
            let all = print::whole(before);
            let part = if is_beside { Rect::new(all.x, was.y, all.w, was.h) } else { all };
            let (around, is_window) = self.near(went, &part, before, image, seen);
            let is_page = is_seen && !is_window;
            // There is something else in the place, and what there was is further.
            let is_further = is_page && !is_as_it_was && self.is_as_it_was(image, moved(self.core, way), seen) == Some(true);
            let is_with = match is_among {
                true => is_seen && (around.all == (0, 0) || around.goes > around.stays),
                false => is_page && around.goes > around.stays,
            };
            // Wherever it is.
            let stays = |me: &mut Plain| if is_beside { me.near(went, &all, before, image, seen).0.stays } else { around.stays };
            if is_further || is_with {
                // If what stayed goes too now, it was with that.
                let other = other.filter(|o| 2.0 * stays(self) >= o.stays);
                return Some(other.map_or(((0, 0), None), |o| (o.gone, Some(o.view))));
            }
            if is_page {
                other = Some(Other { gone: (0, 0), last: way, view: was, stays: stays(self) });
            }
        }
        self.other = other.map(|o| o.and(was, way));
        None
    }

    /// What goes and what stays of what is written on the sheet of the place, in a part of the image. And if what goes has a sheet of its
    /// own, while most of what there is stays: it is a window, that is over it or will be.
    fn near(&mut self, went: &Went, part: &Rect, before: &Bgra, image: &Bgra, seen: Seen) -> (Around, bool) {
        let place = moved(self.core, self.by());
        let sheet = sheet_at(before, place, seen);
        let around = Around::on(&sheet, image, part, place, went.way);
        let now = moved(went.was, went.way);
        let is_window = self.window == Some(now) || around.all.0 < around.all.1 && sheet.share_in(&went.was) < ITS_OWN;
        if is_window {
            self.window = Some(now);
        }
        (around, is_window)
    }

    /// What goes is what it goes with, and how much of it stays. None: it is something else in the same part of the screen, or only a part
    /// of it, that takes what is nearer to it than to the rest.
    fn goes_again(&mut self, went: &Went, before: &Bgra, image: &Bgra, seen: Seen) -> Option<f64> {
        let place = moved(self.core, self.by());
        if !self.is_its(went.was, went.way) {
            return None;
        }
        let Some(view) = self.view.filter(|_| self.with != With::Who) else { return Some(0.0) };
        let around = Around::within(before, image, &view, place, Some(went.way), seen);
        match around.stayed() {
            None => return Some(self.stayed),
            Some(stayed) if stayed < self.stayed + A_PART => return Some(stayed),
            Some(_) if self.is_covered => return self.goes_below(went, image, seen).then_some(self.stayed),
            Some(_) => {}
        }
        // A part of a page that goes to a side is a strip of it.
        if !self.is_in_view || went.way.0 != 0 {
            return None;
        }
        let (around, is_window) = self.near(went, &view, before, image, seen);
        (!is_window && around.goes > around.stays).then_some(self.stayed)
    }

    /// Something is over the place, but not over all of what there was around it, and that goes.
    fn goes_below(&self, went: &Went, image: &Bgra, seen: Seen) -> bool {
        let (by, way) = (self.by(), went.way);
        let is_window = self.window.is_some_and(|window| window == moved(went.was, way));
        let goes = |print: &Print| print.like(image, (by.0 + way.0, by.1 + way.1), seen) > print.like(image, by, seen);
        !is_window && self.open.as_ref().and_then(|open| open.print.as_ref()).is_some_and(goes)
    }

    /// False if what goes does not take it.
    fn go(&mut self, went: &Went, step: &Step, before: &Bgra, image: &Bgra, at: f64, seen: Seen) -> bool {
        let (way, was, now) = (went.way, went.was, went.now());
        let is_new = self.with == With::Nothing;
        if is_new {
            let Some(until_now) = self.takes(went, before, image, seen) else { return false };
            // If all of it has just come out, it was going before anybody could see it. What is written in a page is not all of it.
            let is_in = |area: Rect| went.edges.iter().filter(|e| area.contains(e.point())).count();
            let is_fresh = |(when, area): (f64, Rect)| at - when < FRESH_MS && 2 * is_in(area) >= went.edges.len();
            self.with = if self.fresh.is_some_and(is_fresh) { With::Who } else { With::It };
            (self.gone, self.view) = until_now;
        }
        let view = self.view.map_or(was, |view| view.union(was)).union(now);
        self.stayed = if is_new {
            Around::within(before, image, &view, moved(self.core, self.gone), Some(way), seen).stayed().unwrap_or_default()
        } else if let Some(stayed) = self.goes_again(went, before, image, seen) {
            stayed
        } else {
            return false;
        };
        // Only below what stays can it go, and then there is something on its way.
        let from = self.gone;
        (self.gone, self.last) = ((from.0 + way.0, from.1 + way.1), way);
        let is_clear = || is_clear(image, moved(self.core, from).middle(), moved(self.core, self.gone).middle());
        let sheet = (self.is_seen() && self.stayed > 0.0 && !is_clear()).then(|| sheet_at(before, moved(self.core, from), seen).area());
        (self.view, self.left) = (Some(view), went.gone);
        let place = moved(self.core, self.gone);
        self.out = self.out.filter(|(out, to)| (self.gone.0 - out.0) * to.0 + (self.gone.1 - out.1) * to.1 >= 0);
        // What is over it does not go with it.
        self.open = self.open.take().map(|open| Open { sheet: moved(open.sheet, way), ..open });
        (self.is_in_view, self.is_covered) = match self.with {
            With::It if self.out.is_none() => {
                let is_as_it_was = self.is_as_it_was(image, place, seen);
                let is_below = || self.open.as_ref().is_some_and(|open| sheet_at(image, place, seen).is_another(open.sheet));
                let mut is_covered = self.is_covered && (is_as_it_was == Some(false) || is_below());
                if let Some(sheet) = sheet.map(|sheet| moved(sheet, way)).filter(|sheet| sheet_at(image, place, seen).is_another(*sheet)) {
                    let print = Print::around(before, self.core, from, self.scale, seen);
                    is_covered = true;
                    self.open = Some(Open { sheet, print, is_going: false, since: at, last: at });
                }
                // Further than anything that has gone: it may have nothing there either, or be out of view already, below what stays there
                // or goes its own way. What stays further on does not say it.
                let is_of_another = |e: &Edge| {
                    let from = |way: By| e.is_exactly_at(image, before, back(way));
                    !from(way) && step.ways().any(|other| other != way && from(other))
                };
                let goes_there = || {
                    let (all, until) = (print::whole(image), view.union(place));
                    let part = match way {
                        (0, _) => Rect::new(all.x, until.y, all.w, until.h),
                        (_, 0) => Rect::new(until.x, all.y, until.w, all.h),
                        _ => all,
                    };
                    let goes = |e: &Edge| goes(image, before, Some(back(way)))(e).map(|goes| goes && !is_of_another(e));
                    let around = Around::with_on(&sheet_at(image, place, seen), &part, place, back(way), goes);
                    around.goes > around.stays
                };
                let (Point { x, y }, is_in) = (place.middle(), |at: f64, from: f64, to: f64| from <= at && at < to);
                let (is_in_columns, is_in_rows) = (is_in(x, view.x, view.max_x()), is_in(y, view.y, view.max_y()));
                // The margins of a page are at its sides, further than anything that is written in it.
                let is_beside = self.is_in_view && (way.0 == 0 || is_in_columns) && (way.1 == 0 || is_in_rows);
                let is_in_view = is_in_columns && is_in_rows || is_beside;
                (is_in_view || is_as_it_was.map_or(self.is_in_view, |is| is && goes_there()), is_covered)
            }
            _ => (false, self.is_covered),
        };
        true
    }

    /// None: the app hides it.
    fn is_as_it_was(&self, image: &Bgra, place: Rect, seen: Seen) -> Option<bool> {
        let now = lights(image, place, seen).unwrap_or_default();
        if now.is_empty() || now.len() != self.points.len() {
            return Some(false);
        }
        let changes: Vec<i32> = now.iter().zip(&self.points).filter_map(|(is, was)| Some(((*is)? - (*was)?).abs())).collect();
        let same = changes.iter().filter(|c| **c < ANOTHER).count();
        (changes.len() >= FEW_POINTS).then_some(same as f64 >= AS_IT_WAS * changes.len() as f64)
    }
}

/// Something too little to say where it goes, such as an icon: its pixels, where they were, and how bright what it is on is.
#[derive(Debug)]
struct Little {
    written: Vec<(i32, i32)>,
    area: Rect,
    paper: i32,
}

impl Little {
    /// What there is in the middle of a place, if there is nothing else.
    fn of(image: &Bgra, core: Rect, scale: f64, seen: Seen) -> Option<Little> {
        let paper = paper(&lights(image, core, seen)?)?;
        let is_written = |(x, y): &(i32, i32)| is_bare(seen(*x, *y)) && (print::light(image, *x, *y) - paper).abs() >= ANOTHER;
        let written: Vec<_> = spread(image, core).filter(is_written).collect();
        let area = box_of(&written, 0)?;
        let (short, long) = (area.w.min(area.h), area.w.max(area.h));
        let is_it = long >= LITTLE * core.w.max(core.h) && long <= THIN * short;
        (is_it && core.inset(MARGIN * scale).intersection(&area) == Some(area)).then_some(Little { written, area, paper })
    }

    /// There is nothing now where it was, that far from there. None if the app would hide most of it.
    fn is_gone(&self, image: &Bgra, by: By, seen: Seen) -> Option<bool> {
        let shown = self.written.iter().filter(|(x, y)| is_bare(seen(x + by.0, y + by.1))).count();
        let is_paper = |(x, y): (i32, i32)| (print::light(image, x, y) - self.paper).abs() < ANOTHER || !is_bare(seen(x, y));
        (2 * shown >= self.written.len()).then(|| spread(image, moved(self.area, by)).all(is_paper))
    }
}

/// How bright what a place is on is: there is always less of what is written there.
fn paper(lights: &[Option<i32>]) -> Option<i32> {
    let mut all: Vec<i32> = lights.iter().flatten().copied().collect();
    all.sort_unstable();
    all.get(all.len() / 2).copied()
}

/// The sheet that a place is on.
fn sheet_at<'a>(image: &'a Bgra, place: Rect, seen: Seen<'a>) -> Sheet<'a> {
    let middle = place.middle();
    let far = |(x, y): (i32, i32)| (f64::from(x) - middle.x).hypot(f64::from(y) - middle.y);
    let lights = lights(image, place, seen).unwrap_or_default();
    let paper = paper(&lights);
    let is_of_it = |light: Option<i32>| light.zip(paper).is_some_and(|(light, paper)| (light - paper).abs() < ANOTHER);
    let of_it = dots(place).zip(lights).filter(|(_, light)| is_of_it(*light)).map(|(dot, _)| dot);
    Sheet::of(image, of_it.min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or((middle.x as i32, middle.y as i32)), seen)
}

/// A few points of a place.
fn dots(place: Rect) -> impl Iterator<Item = (i32, i32)> {
    const SIDE: i32 = 6;
    let at = |i: i32, from: f64, long: f64| (from + long * (f64::from(i) + 0.5) / f64::from(SIDE)).floor() as i32;
    (0..SIDE * SIDE).map(move |i| (at(i % SIDE, place.x, place.w), at(i / SIDE, place.y, place.h)))
}

/// The brightness of the ones where the app has not painted. None if it is not all in the image.
fn lights(image: &Bgra, place: Rect, seen: Seen) -> Option<Vec<Option<i32>>> {
    let light = |(x, y): (i32, i32)| {
        let is_in = x >= 0 && y >= 0 && x < image.width as i32 && y < image.height as i32;
        is_in.then(|| is_bare(seen(x, y)).then(|| print::light(image, x, y)))
    };
    dots(place).map(light).collect()
}

/// There is nothing on the way from one point of the image to another one, not even of the app.
fn is_clear(image: &Bgra, from: Point, to: Point) -> bool {
    let long = (to.x - from.x).abs().max((to.y - from.y).abs()).max(1.0) as i32;
    let at = |i: i32, from: f64, to: f64| (from + (to - from) * f64::from(i) / f64::from(long)) as i32;
    let is_in = |(x, y): &(i32, i32)| *x >= 0 && *y >= 0 && *x < image.width as i32 && *y < image.height as i32;
    let mut lights = (0..=long).map(|i| (at(i, from.x, to.x), at(i, from.y, to.y))).filter(is_in).map(|(x, y)| print::light(image, x, y));
    lights.next().is_none_or(|first| lights.all(|light| (light - first).abs() < ANOTHER))
}

/// Nothing of what is seen of a place has changed between the two images.
fn is_the_same(before: &Bgra, image: &Bgra, place: Rect, seen: Seen) -> bool {
    let has_changed = |(x, y): (i32, i32)| (print::light(before, x, y) - print::light(image, x, y)).abs() >= ANOTHER;
    let (mut all, mut changed) = (0, 0);
    let bare = spread(image, place).filter(|(x, y)| is_bare(seen(*x, *y)));
    bare.for_each(|dot| (all, changed) = (all + 1, changed + u32::from(has_changed(dot))));
    50 * changed <= all
}

/// Some pixels of a place, all over what there is of it in the image.
fn spread(image: &Bgra, place: Rect) -> impl Iterator<Item = (i32, i32)> {
    let area = place.intersection(&print::whole(image)).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
    let every = ((area.w * area.h / LOOKED).sqrt() as usize).max(1);
    let (across, down) = (area.x as i32..area.max_x() as i32, area.y as i32..area.max_y() as i32);
    down.step_by(every).flat_map(move |y| across.clone().step_by(every).map(move |x| (x, y)))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::print::tests::{page, paint};
    use super::super::tests::{all_bare, hold, see_after};
    use super::super::{Held, Look};
    use super::*;
    use crate::core::marks::{Seen, Stuck};
    use crate::core::style::Stick;

    const DISPLAY: Rect = Rect::new(0.0, 0.0, 1280.0, 720.0);
    /// Where the page is seen, and the part of it with nothing, from its top.
    const VIEW: Rect = Rect::new(80.0, 60.0, 1100.0, 600.0);
    const GAP: (f64, f64) = (200.0, 420.0);
    /// A place in the middle of that part, when the page is at its top.
    const PLACE: Rect = Rect::new(500.0, 340.0, 90.0, 50.0);

    /// A browser, and more things behind it that never move. The page starts `top` below its place.
    fn browser(top: i32, what: u32) -> Bgra {
        let mut image = page(1280, 720, 0, 9);
        image.fill_rect(VIEW.inset(-8.0), 90, 90, 95);
        paint(&mut image, VIEW, (VIEW.x as i32, VIEW.y as i32 + top), what);
        image
    }

    /// The page, scrolled that far.
    fn scrolled(from: i32) -> Bgra {
        let mut image = browser(-from, 3);
        if let Some(gap) = Rect::new(VIEW.x, VIEW.y + GAP.0 - f64::from(from), VIEW.w, GAP.1 - GAP.0).intersection(&VIEW) {
            image.fill_rect(gap, 250, 250, 250);
        }
        image
    }

    /// The same browser, with nothing in it.
    fn empty() -> Bgra {
        browser(10_000, 3)
    }

    /// The images of a screen one after another, and the marks that there are on it.
    struct Screen {
        held: Vec<Held>,
        last: Look,
    }

    impl Screen {
        fn new(image: Bgra) -> Screen {
            Screen { held: Vec::new(), last: Look { display: DISPLAY, image: Arc::new(image), at: 0.0 } }
        }

        /// A mark drawn now, on what was seen then.
        fn draw(&mut self, subject: Rect, seen: (&Arc<Bgra>, f64)) {
            let seen = Seen { image: seen.0.clone(), at: seen.1, display: DISPLAY, cover: None };
            let id = self.held.len() as u64 + 1;
            let (anchor, stick) = (subject.middle(), Stick::Page);
            let mark = Stuck { id, drawn_at: self.last.at, subject, anchor, stick, is_outside: false, seen: Some(seen) };
            let held = hold(mark, &self.last, &self.held);
            self.held.push(held);
        }

        fn draw_here(&mut self, subject: Rect) {
            let (image, at) = (self.last.image.clone(), self.last.at);
            self.draw(subject, (&image, at));
        }

        fn show(&mut self, image: Bgra, after: f64) {
            let look = Look { display: DISPLAY, image: Arc::new(image), at: self.last.at + after };
            see_after(&mut self.held, &look, Some(&self.last));
            self.last = look;
            self.wait(8.0);
        }

        /// Nothing changes for a while.
        fn wait(&mut self, ms: f64) {
            self.last.at += ms;
            self.held.iter_mut().for_each(|h| h.decide(self.last.at, 8.0));
        }

        fn is_seen_at(&self, i: usize, y: i32) -> bool {
            !self.held[i].is_away && self.held[i].by == (0, y)
        }
    }

    /// Whoever draws may do it before the page is there.
    #[test]
    fn what_comes_out_a_moment_later_is_what_it_is_about() {
        // At once, and little by little.
        for parts in [&[1.0][..], &[0.2, 0.5, 0.8, 1.0]] {
            // On some lines, and on nothing at all.
            for place in [Rect::new(140.0, 480.0, 300.0, 60.0), PLACE] {
                let mut screen = Screen::new(empty());
                screen.draw_here(place);
                screen.wait(120.0);
                for part in parts {
                    let mut image = scrolled(0);
                    image.data.iter_mut().zip(&empty().data).for_each(|(a, b)| *a = (f64::from(*b) + (f64::from(*a) - f64::from(*b)) * part) as u8);
                    screen.show(image, 42.0);
                }
                screen.wait(600.0);
                for from in [12, 60, 130, 90] {
                    screen.show(scrolled(from), 25.0);
                    assert!(screen.is_seen_at(0, -from), "{from} {place:?}: {:?} {}", screen.held[0].by, screen.held[0].is_away);
                }
            }
        }
    }

    #[test]
    fn in_a_gap_it_goes_with_the_page_and_not_with_its_window() {
        // Wherever it is in it: in the middle, in a corner, and at its end.
        for place in [PLACE, Rect::new(90.0, 290.0, 40.0, 30.0), Rect::new(900.0, 420.0, 200.0, 40.0)] {
            let mut screen = Screen::new(scrolled(0));
            screen.draw_here(place);
            screen.wait(4_000.0);
            // One pixel each time too.
            for from in (1..=12).chain([30, 75, 140, 60, 0, 90, 180]) {
                screen.show(scrolled(from), 25.0);
                assert!(screen.is_seen_at(0, -from), "{from} {place:?}: {:?} {}", screen.held[0].by, screen.held[0].is_away);
            }
            // Out of view, and back.
            for from in [260, 340, 420, 500, 580] {
                screen.show(scrolled(from), 25.0);
            }
            assert!(screen.held[0].is_away);
            for from in [500, 420, 340, 260, 180, 100] {
                screen.show(scrolled(from), 25.0);
            }
            assert!(screen.is_seen_at(0, -100), "{place:?}: {:?} {}", screen.held[0].by, screen.held[0].is_away);
        }
    }

    /// The page moved while the model answered.
    #[test]
    fn in_a_gap_it_is_drawn_where_the_page_is_now() {
        let seen = Arc::new(scrolled(0));
        let mut screen = Screen::new(scrolled(110));
        screen.last.at = 900.0;
        screen.draw(PLACE, (&seen, 0.0));
        assert!(screen.is_seen_at(0, -110), "{:?} {}", screen.held[0].by, screen.held[0].is_away);
        screen.show(scrolled(150), 25.0);
        assert!(screen.is_seen_at(0, -150), "{:?} {}", screen.held[0].by, screen.held[0].is_away);
    }

    /// Nobody can say how far an empty page has gone, but what comes over the place is not what was marked.
    #[test]
    fn what_passes_over_a_blank_place_does_not_have_its_mark() {
        let mut screen = Screen::new(browser(700, 3));
        screen.draw_here(PLACE);
        screen.wait(4_000.0);
        for top in (0..700).rev().step_by(50) {
            screen.show(browser(top, 3), 25.0);
            let is_over = VIEW.y + f64::from(top) < PLACE.y;
            assert!(!is_over || screen.held[0].is_away, "{top}: {:?}", screen.held[0].by);
        }
    }

    #[test]
    fn a_window_that_is_dragged_over_it_covers_it_and_does_not_take_it() {
        let mut screen = Screen::new(scrolled(0));
        screen.draw_here(PLACE);
        screen.wait(4_000.0);
        let over = |x: i32| {
            let mut image = scrolled(0);
            let window = Rect::new(f64::from(x), 280.0, 260.0, 170.0);
            image.fill_rect(window.inset(-2.0), 40, 40, 40);
            paint(&mut image, window, (x, 280), 7);
            image
        };
        for x in (0..36).map(|i| 90 + 30 * i).filter(|x| *x < 1_100) {
            screen.show(over(x), 25.0);
            let is_covered = f64::from(x) < PLACE.middle().x && f64::from(x) + 260.0 > PLACE.middle().x;
            assert!(screen.held[0].by == (0, 0) && screen.held[0].is_away == is_covered || !is_covered && screen.held[0].by == (0, 0), "{x}");
        }
        screen.show(scrolled(0), 25.0);
        assert!(screen.is_seen_at(0, 0));
    }

    #[test]
    fn what_is_written_in_a_gap_later_does_not_hide_its_mark() {
        let mut screen = Screen::new(scrolled(0));
        screen.draw_here(PLACE);
        screen.wait(4_000.0);
        let written = |letters: i32, from: i32, left: i32| {
            let mut image = scrolled(from);
            paint(&mut image, Rect::new(480.0, 350.0 - f64::from(from), 8.0 * f64::from(letters), 24.0), (440 - left, 350 - from), 5);
            image
        };
        for letters in 1..=20 {
            screen.show(written(letters, 0, 0), 90.0);
            assert!(screen.is_seen_at(0, 0), "{letters}");
        }
        for from in [20, 80, 150] {
            screen.show(written(20, from, 0), 25.0);
            assert!(screen.is_seen_at(0, -from), "{from}: {:?} {}", screen.held[0].by, screen.held[0].is_away);
        }
        // All at once, with any part of a letter just in the middle.
        for left in 1..8 {
            let mut screen = Screen::new(scrolled(0));
            screen.draw_here(PLACE);
            screen.wait(4_000.0);
            screen.show(written(20, 0, left), 90.0);
            assert!(screen.is_seen_at(0, 0), "{left}");
        }
    }

    /// The page jumps so far that nothing says how far, but there is another mark on something of it.
    #[test]
    fn if_nobody_knows_how_far_the_one_next_to_it_says_it() {
        let words = Rect::new(140.0, 490.0, 300.0, 60.0);
        let low = Rect::new(500.0, 420.0, 90.0, 50.0);
        for is_late in [false, true] {
            let mut screen = Screen::new(scrolled(0));
            if is_late {
                // They are drawn once it has jumped, on what there was before.
                let seen = screen.last.image.clone();
                screen.last = Look { display: DISPLAY, image: Arc::new(scrolled(330)), at: 900.0 };
                screen.draw(words, (&seen, 0.0));
                screen.draw(low, (&seen, 0.0));
            } else {
                screen.draw_here(words);
                screen.draw_here(low);
                screen.wait(4_000.0);
                screen.show(scrolled(330), 25.0);
            }
            assert!(screen.is_seen_at(0, -330) && screen.is_seen_at(1, -330), "{is_late}: {:?} {:?}", screen.held[0].by, screen.held[1].by);
            screen.show(scrolled(300), 25.0);
            assert!(screen.is_seen_at(0, -300) && screen.is_seen_at(1, -300), "{is_late}: {:?} {:?}", screen.held[0].by, screen.held[1].by);
        }
    }

    #[test]
    fn what_the_others_did_before_it_was_drawn_does_not_count() {
        let mut screen = Screen::new(scrolled(0));
        screen.draw_here(Rect::new(140.0, 490.0, 300.0, 60.0));
        screen.show(scrolled(70), 3_000.0);
        screen.draw_here(Rect::new(500.0, 290.0, 90.0, 50.0));
        assert!(screen.is_seen_at(0, -70) && screen.is_seen_at(1, 0));
        screen.show(scrolled(100), 25.0);
        assert!(screen.is_seen_at(0, -100) && screen.is_seen_at(1, -30), "{:?} {:?}", screen.held[0].by, screen.held[1].by);
    }

    #[test]
    fn it_does_not_come_out_over_another_page() {
        let mut screen = Screen::new(scrolled(0));
        screen.draw_here(Rect::new(140.0, 490.0, 300.0, 60.0));
        screen.draw_here(PLACE);
        screen.wait(4_000.0);
        screen.show(browser(0, 5), 25.0);
        screen.wait(700.0);
        assert!(screen.held.iter().all(|h| h.is_away));
        for top in [-30, -90, -10] {
            screen.show(browser(top, 5), 25.0);
            screen.wait(700.0);
            assert!(screen.held.iter().all(|h| h.is_away), "{top}");
        }
        // The page is back.
        screen.show(scrolled(40), 25.0);
        screen.wait(700.0);
        assert!(screen.is_seen_at(0, -40) && screen.is_seen_at(1, -40), "{:?} {:?}", screen.held[0].by, screen.held[1].by);
    }

    /// `cargo test --release what_a_step_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_a_step_costs() {
        for (w, h, scale) in [(1920u32, 1080u32, 1.0), (3840, 2160, 2.0)] {
            let before = page(w, h, 0, 1);
            let mut cursor = before.clone();
            cursor.fill_rect(Rect::new(700.0, 500.0, 2.0, 24.0), 0, 0, 0);
            for (name, image) in [("nothing", &before), ("a text cursor", &cursor), ("it goes", &page(w, h, 60, 1)), ("another one", &page(w, h, 0, 2))] {
                let (start, times) = (std::time::Instant::now(), 20);
                let steps: Vec<Step> = (0..times).map(|_| Step::between(&before, image, (0, 0), scale, &all_bare)).collect();
                let ms = start.elapsed().as_secs_f64() * 1000.0 / f64::from(times);
                println!("{w}x{h} {name}: {ms:.2} ms, went {:?}, another one {:?}", steps[0].ways().collect::<Vec<By>>(), steps[0].other());
            }
        }
    }
}
