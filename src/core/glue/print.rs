//! How a piece of the screen is known again in another image: by its edges. An edge is two pixels close together and how much
//! brighter one is than the other. A few dozens of them, spread over the piece, are only together where the piece is, also if a
//! part of it is covered or the whole is darker, and to look at them somewhere costs less than a microsecond: the screen can be
//! searched between one image and the next.

use crate::core::geometry::{Point, Rect};
use crate::core::screen::Bgra;

/// How far something is from where it was, in pixels.
pub type By = (i32, i32);

/// How much of a pixel is seen through what the app draws, from 0 to 1. None: nobody can say.
pub type Seen<'a> = &'a dyn Fn(i32, i32) -> Option<f64>;

/// Which pixels are not of the screen, because of what the app draws.
pub type Skips<'a> = &'a dyn Fn(i32, i32) -> bool;

/// A brightness that changes less than this, of 255, may be noise.
const LEAST_STEP: i32 = 14;
/// The edges of what it is about, and the ones around it.
const CORE_EDGES: usize = 96;
const RING_EDGES: usize = 80;
/// With fewer, nobody can tell where it is, and with fewer than a few inside, there is nothing there.
const FEWEST_EDGES: usize = 20;
const A_FEW: usize = 8;
/// Pixels that are looked at for the edges of an area, about.
const SAMPLES: f64 = 60_000.0;
/// What is around it, in points: more if there is little to see. But with nothing up to here, a thing is known by itself: what is
/// further may stay when it goes, as the frame of a browser and the desktop do.
const RINGS: [f64; 5] = [60.0, 130.0, 280.0, 600.0, 20_000.0];
const NEAR: f64 = 130.0;
/// What is further, up to here, does not say where it is, but whether it can have gone so far: the rest of the page goes too.
const WIDE: f64 = 420.0;
const WIDE_EDGES: usize = 160;
/// How much of it there has to be there, less if the piece itself is as it was: the page can be a small list in a window that is
/// still. And how far is far, in points.
const AGREES: f64 = 0.30;
const AGREES_EXACT: f64 = 0.12;
const FAR: f64 = 60.0;
/// The whole image is searched this many times smaller.
const SHRINK: i32 = 4;
/// The places of the small image that are looked at in the big one.
const PEAKS: usize = 48;

/// How much of it there has to be in a place: where it was or where it was going, and anywhere else. In another page there is
/// almost always less than half, and where it really is, nine tenths, unless something covers it.
pub const ENOUGH: f64 = 0.40;
pub const SURE: f64 = 0.55;
/// With less, it is not even worth finishing to look.
const LEAST: f64 = 0.2;
/// Of what is behind something that lets less than this through, nothing is known.
pub const THROUGH: f64 = 0.25;

pub trait Light {
    fn size(&self) -> (i32, i32);
    /// The brightness of a pixel inside.
    fn at(&self, x: i32, y: i32) -> i32;
}

impl Light for Bgra {
    fn size(&self) -> (i32, i32) {
        (self.width as i32, self.height as i32)
    }

    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> i32 {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        let p = &self.data[i..i + 3];
        (i32::from(p[0]) + 2 * i32::from(p[1]) + i32::from(p[2])) >> 2
    }
}

/// An image `SHRINK` times smaller, only with its brightness.
struct Small {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

impl Small {
    fn of(image: &Bgra) -> Small {
        let (w, h) = (image.width as i32 / SHRINK, image.height as i32 / SHRINK);
        let (n, row) = (SHRINK as usize, image.width as usize * 4);
        let mut px = Vec::with_capacity((w * h) as usize);
        let mut sums = vec![0u32; w as usize];
        for y in 0..h as usize {
            sums.fill(0);
            for line in 0..n {
                let from = (y * n + line) * row;
                for (sum, block) in sums.iter_mut().zip(image.data[from..from + row].chunks_exact(4 * n)) {
                    *sum += block.chunks_exact(4).map(|p| u32::from(p[0]) + 2 * u32::from(p[1]) + u32::from(p[2])).sum::<u32>();
                }
            }
            px.extend(sums.iter().map(|s| (s / (4 * n * n) as u32) as u8));
        }
        Small { w, h, px }
    }
}

impl Light for Small {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> i32 {
        i32::from(self.px[(y * self.w + x) as usize])
    }
}

/// An edge that is as it was.
const ONE: i32 = 1 << 16;

#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub x: i32,
    pub y: i32,
    /// Where the other pixel is.
    dx: i32,
    dy: i32,
    /// How much brighter the other one is.
    step: i32,
    /// `ONE` divided by it, to go fast.
    part: i32,
    /// It is of what the mark is about, and not of what is around it.
    is_core: bool,
}

impl Edge {
    /// The same one through something that lets this much through.
    fn through(self, seen: f64) -> Edge {
        let step = (f64::from(self.step) * seen).round() as i32;
        let step = if step == 0 { self.step.signum() } else { step };
        Edge { step, part: ONE / step.abs(), ..self }
    }

    /// It is there, more or less as it was.
    pub fn is_at(&self, image: &impl Light, by: By) -> bool {
        let ((w, h), (x, y)) = (image.size(), (self.x + by.0, self.y + by.1));
        let is_in = x >= 0 && y >= 0 && x + self.dx < w && y + self.dy < h;
        is_in && 2 * (image.at(x + self.dx, y + self.dy) - image.at(x, y) - self.step).abs() <= self.step.abs()
    }

    /// Not only it: each pixel from one of its two to the other one is in the other image as it is in this one. An edge that is not a
    /// thin line also looks like itself one pixel further.
    pub fn is_exactly_at(&self, image: &Bgra, other: &Bgra, by: By) -> bool {
        let (w, h) = Light::size(other);
        (0..=self.dx.max(self.dy)).all(|i| {
            let (x, y) = (self.x + i.min(self.dx), self.y + i.min(self.dy));
            let (tx, ty) = (x + by.0, y + by.1);
            tx >= 0 && ty >= 0 && tx < w && ty < h && (other.at(tx, ty) - image.at(x, y)).abs() < LEAST_STEP
        })
    }

    pub fn is_of_the_app(&self, skips: Skips) -> bool {
        skips(self.x, self.y) || skips(self.x + self.dx, self.y + self.dy)
    }

    /// Its two pixels.
    pub fn sides(&self) -> [(i32, i32); 2] {
        [(self.x, self.y), (self.x + self.dx, self.y + self.dy)]
    }

    /// The same one in an image where all is `by` further back.
    pub fn back(self, by: By) -> Edge {
        Edge { x: self.x - by.0, y: self.y - by.1, ..self }
    }
}

/// The brightness of a pixel of the image.
#[inline(always)]
pub fn light(image: &Bgra, x: i32, y: i32) -> i32 {
    image.at(x, y)
}

pub fn whole(image: &Bgra) -> Rect {
    Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height))
}

/// How far apart the two pixels of an edge are.
pub fn reach(scale: f64) -> i32 {
    (2.0 * scale).round().max(2.0) as i32
}

/// The strongest edges of `area`, about `count`, spread over it, among the ones that count.
pub fn edges(image: &impl Light, area: &Rect, count: usize, reach: i32, counts: impl Fn(&Edge) -> bool) -> Vec<Edge> {
    let (w, h) = image.size();
    let (x0, y0) = (area.x.floor().max(0.0) as i32, area.y.floor().max(0.0) as i32);
    let (x1, y1) = ((area.max_x().ceil() as i32).min(w - reach), (area.max_y().ceil() as i32).min(h - reach));
    if x1 - x0 < 2 || y1 - y0 < 2 {
        return Vec::new();
    }
    let (aw, ah) = (f64::from(x1 - x0), f64::from(y1 - y0));
    // One edge of each kind in each cell.
    let cells = (count as f64 / 2.0).max(1.0);
    let across = ((cells * aw / ah).sqrt().round().max(1.0)).min(cells);
    let (nx, ny) = (across as i32, (cells / across).ceil() as i32);
    let every = ((aw * ah / SAMPLES).sqrt().ceil() as i32).max(1);
    let mut best: Vec<Option<Edge>> = vec![None; (nx * ny * 2) as usize];
    for y in (y0..y1).step_by(every as usize) {
        let row = (y - y0) * ny / (y1 - y0);
        for x in (x0..x1).step_by(every as usize) {
            let here = image.at(x, y);
            let cell = ((row * nx + (x - x0) * nx / (x1 - x0)) * 2) as usize;
            for (kind, (dx, dy)) in [(reach, 0), (0, reach)].into_iter().enumerate() {
                let step = image.at(x + dx, y + dy) - here;
                let is_better = step.abs() >= LEAST_STEP && best[cell + kind].is_none_or(|b| b.step.abs() < step.abs());
                if is_better {
                    let edge = Edge { x, y, dx, dy, step, part: ONE / step.abs(), is_core: false };
                    if counts(&edge) {
                        best[cell + kind] = Some(edge);
                    }
                }
            }
        }
    }
    best.into_iter().flatten().collect()
}

/// How much of it is in a place, from 0 to 1, among the edges that are inside the image. None: less than `least`, which is known
/// by looking at a few, or almost nothing would be inside.
#[inline(always)]
fn likeness(edges: &[Edge], image: &impl Light, by: By, least: f64) -> Option<f64> {
    let (w, h) = image.size();
    let least = (least * 256.0) as i32;
    let (mut sum, mut inside) = (0, 0);
    for (i, e) in edges.iter().enumerate() {
        let part = match i {
            8 => 2,
            20 => 3,
            44 => 4,
            _ => 0,
        };
        if part > 0 && sum * 5 < inside * least * part {
            return None;
        }
        let (x, y) = (e.x + by.0, e.y + by.1);
        if x < 0 || y < 0 || x + e.dx >= w || y + e.dy >= h {
            continue;
        }
        inside += 1;
        let step = image.at(x + e.dx, y + e.dy) - image.at(x, y);
        sum += (ONE - (step - e.step).abs() * e.part).max(0) >> 8;
    }
    (inside > 0 && inside as usize * 3 >= edges.len() && sum >= inside * least).then(|| f64::from(sum) / (256.0 * f64::from(inside)))
}

/// Somewhere it could be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub by: By,
    /// How much of it is there, from 0 to 1.
    pub like: f64,
}

/// The best places found so far, each one far from the rest.
struct Best {
    places: Vec<Place>,
    most: usize,
    apart: i32,
}

impl Best {
    fn new(most: usize, apart: i32) -> Best {
        Best { places: Vec::with_capacity(most + 1), most, apart }
    }

    fn add(&mut self, place: Place) {
        let near = |p: &Place| (p.by.0 - place.by.0).abs() <= self.apart && (p.by.1 - place.by.1).abs() <= self.apart;
        if self.places.len() == self.most && self.places.last().is_some_and(|p| p.like >= place.like) {
            return;
        }
        if self.places.iter().any(|p| near(p) && p.like >= place.like) {
            return;
        }
        self.places.retain(|p| !near(p));
        let at = self.places.partition_point(|p| p.like >= place.like);
        self.places.insert(at, place);
        self.places.truncate(self.most);
    }

    fn top(&self) -> f64 {
        self.places.first().map_or(0.0, |p| p.like)
    }

    /// What it takes to be among them.
    fn bar(&self) -> f64 {
        if self.places.len() < self.most { 0.0 } else { self.places.last().map_or(0.0, |p| p.like) }
    }

    /// The best one. Among several that are as good, the closest to `near`; but if they are not good, it is none of them.
    fn choice(&self, near: By) -> Option<Place> {
        let first = self.places.first()?;
        if first.like < SURE && self.places.get(1).is_some_and(|p| p.like >= 0.75 * first.like) {
            return None;
        }
        let far = |p: &Place| (p.by.0 - near.0).pow(2) + (p.by.1 - near.1).pow(2);
        self.places.iter().filter(|p| p.like >= 0.92 * first.like).min_by_key(|p| far(p)).copied()
    }
}

/// The edges of a piece of an image.
#[derive(Clone, Debug)]
struct Edges {
    /// What it is about and what is around it.
    own: Vec<Edge>,
    /// The same, in an image `SHRINK` times smaller.
    small: Vec<Edge>,
    /// What is further.
    wide: Vec<Edge>,
}

/// What a piece of an image is known by.
#[derive(Clone, Debug)]
pub struct Print {
    /// As they are, and as they are seen now if the app is drawing over them.
    all: Edges,
    now: Edges,
    is_covered: bool,
    /// What it is about, in the image it comes from.
    core: Rect,
    scale: f64,
}

impl Print {
    /// The one of what is in `core` and around it. `scale`: how many pixels a point has. `skips`: which pixels are not of the
    /// screen, or will not be seen, because of what the app itself draws. None if there is nothing to know it by.
    pub fn take(image: &Bgra, core: Rect, scale: f64, skips: Skips) -> Option<Print> {
        let small = |e: &Edge| !skips(e.x * SHRINK, e.y * SHRINK) && !skips((e.x + e.dx) * SHRINK, (e.y + e.dy) * SHRINK);
        Print::of(image, core, scale, false, &|e| !e.is_of_the_app(skips), &small)
    }

    /// The one of a place that was `by` further in the image `before`, only of what is not where it was in the next one: what stays
    /// in the screen when a page goes away is not of the page.
    pub fn left(before: &Bgra, image: &Bgra, core: Rect, by: By, scale: f64, skips: Skips) -> Option<Print> {
        let small = Small::of(image);
        let is_small = |e: &Edge| !skips(e.x * SHRINK, e.y * SHRINK) && !e.is_at(&small, (0, 0));
        let place = Rect::new(core.x + f64::from(by.0), core.y + f64::from(by.1), core.w, core.h);
        let mut print = Print::of(before, place, scale, true, &|e| !e.is_of_the_app(skips) && !e.is_at(image, (0, 0)), &is_small)?;
        let back = |edges: &mut Vec<Edge>, by: By| edges.iter_mut().for_each(|e| *e = e.back(by));
        back(&mut print.all.own, by);
        back(&mut print.all.small, (by.0 / SHRINK, by.1 / SHRINK));
        back(&mut print.all.wide, by);
        (print.now, print.core) = (print.all.clone(), core);
        Some(print)
    }

    /// Only of the edges that count, in the image and in the small one. `all_go`: they are all known to go together.
    fn of(
        image: &Bgra,
        core: Rect,
        scale: f64,
        all_go: bool,
        counts: &dyn Fn(&Edge) -> bool,
        small: &dyn Fn(&Edge) -> bool,
    ) -> Option<Print> {
        let (whole, reach) = (whole(image), reach(scale));
        let core = core.intersection(&whole)?;
        let is_in = |r: &Rect, e: &Edge| r.contains(Point::new(f64::from(e.x), f64::from(e.y)));
        let mut own = edges(image, &core, CORE_EDGES, reach, counts);
        own.iter_mut().for_each(|e| e.is_core = true);
        let (mut around, mut is_alone) = (core, false);
        for far in RINGS {
            let Some(area) = core.inset(-far * scale).intersection(&whole) else { break };
            around = area;
            let ring = edges(image, &area, RING_EDGES, reach, |e| !is_in(&core, e) && counts(e));
            let is_enough = own.len() + ring.len() >= 2 * FEWEST_EDGES || area == whole;
            is_alone = !is_enough && !all_go && own.len() >= A_FEW && far >= NEAR;
            if is_enough || is_alone {
                own.extend(ring);
                break;
            }
        }
        if own.len() < FEWEST_EDGES {
            return None;
        }
        let n = f64::from(SHRINK);
        let area = Rect::new(around.x / n, around.y / n, around.w / n, around.h / n);
        let small = edges(&Small::of(image), &area, CORE_EDGES, 1, small);
        let far = core.inset(-WIDE * scale).intersection(&whole).unwrap_or(whole);
        let wide = edges(image, &far, WIDE_EDGES, reach, |e| !is_alone && !is_in(&around, e) && counts(e));
        let all = Edges { own: mixed(own), small: mixed(small), wide };
        Some(Print { now: all.clone(), all, is_covered: false, core, scale })
    }

    /// There is something in the place itself, and not only around it.
    pub fn has_core(&self) -> bool {
        self.all.own.iter().filter(|e| e.is_core).count() >= A_FEW
    }

    /// What the app draws over it has changed. In pixels of the image that it comes from.
    pub fn cover(&mut self, seen: Seen) {
        self.is_covered = self.all.own.iter().chain(&self.all.wide).any(|e| seen(e.x, e.y) != Some(1.0));
        let through = |edges: &[Edge], n: i32| -> Vec<Edge> {
            let of = |e: &Edge| {
                let (here, there) = (seen(e.x * n, e.y * n)?, seen((e.x + e.dx) * n, (e.y + e.dy) * n)?);
                let is_even = here >= THROUGH && (here - there).abs() < 0.03;
                is_even.then(|| if here < 1.0 { e.through(here) } else { *e })
            };
            edges.iter().filter_map(of).collect()
        };
        self.now = Edges { own: through(&self.all.own, 1), small: through(&self.all.small, SHRINK), wide: through(&self.all.wide, 1) };
    }

    /// The app itself covers so much of it that nobody can tell where it is.
    pub fn is_blind(&self) -> bool {
        self.now.own.len() < FEWEST_EDGES
    }

    /// How much of what it is about is at `by`, without what is around it. None if there is too little to say.
    pub fn core_at(&self, image: &Bgra, by: By) -> Option<f64> {
        let inside = |e: &&Edge| (0..image.width as i32).contains(&(e.x + by.0)) && (0..image.height as i32).contains(&(e.y + by.1));
        let of = |edges: &Edges| {
            let core: Vec<Edge> = edges.own.iter().filter(|e| e.is_core).copied().collect();
            // What is out of the image is not seen.
            let part = core.iter().filter(inside).count() as f64 / core.len().max(1) as f64;
            (core.len() >= A_FEW).then(|| part * likeness(&core, image, by, 0.0).unwrap_or(0.0))
        };
        let now = of(&self.now)?;
        Some(if self.is_covered { of(&self.all).map_or(now, |all| now.max(all)) } else { now })
    }

    /// The brightness of a few of its pixels, to know if what is there now keeps on changing.
    pub fn glimpse(&self, image: &Bgra, by: By) -> Vec<u8> {
        let (w, h) = Light::size(image);
        let inside = |e: &&Edge| (0..w).contains(&(e.x + by.0)) && (0..h).contains(&(e.y + by.1));
        self.now.own.iter().take(48).filter(inside).map(|e| Light::at(image, e.x + by.0, e.y + by.1) as u8).collect()
    }

    /// The best place at most `reach` away from `by`.
    pub fn close(&self, image: &Bgra, by: By, reach: i32) -> Option<Place> {
        let mut best: Option<Place> = None;
        // While what covers it appears or goes away, it is half way between how it is and how it will be seen.
        for edges in std::iter::once(&self.now.own).chain(self.is_covered.then_some(&self.all.own)) {
            for y in by.1 - reach..=by.1 + reach {
                for x in by.0 - reach..=by.0 + reach {
                    if let Some(like) = likeness(edges, image, (x, y), best.map_or(LEAST, |b| b.like))
                        && best.is_none_or(|b| like > b.like)
                    {
                        best = Some(Place { by: (x, y), like });
                    }
                }
            }
        }
        best
    }

    /// Where it has gone.
    pub fn near(&self, image: &Bgra, last: By, guess: By) -> Option<Place> {
        near(&self.now.own, &self.core, image, last, guess).filter(|p| self.is_likely(image, p, last, guess))
    }

    /// What is further from it has gone there too, if it is far: the same line can be somewhere else in the page.
    fn is_likely(&self, image: &Bgra, place: &Place, last: By, guess: By) -> bool {
        let is_far = |from: By| f64::from((place.by.0 - from.0).abs().max((place.by.1 - from.1).abs())) > FAR * self.scale;
        if !is_far(last) || !is_far(guess) || self.now.wide.len() < FEWEST_EDGES {
            return true;
        }
        let least = if place.like >= 0.9 { AGREES_EXACT } else { AGREES };
        likeness(&self.now.wide, image, place.by, 0.0).is_none_or(|like| like >= least)
    }

    /// Where it is in the whole image: slower.
    pub fn anywhere(&self, image: &Bgra, last: By, guess: By) -> Option<Place> {
        let small = Small::of(image);
        let n = f64::from(SHRINK);
        let mut peaks = Best::new(PEAKS, 1);
        let (left, top) = ((self.core.x / n) as i32, (self.core.y / n) as i32);
        let (right, bottom) = ((self.core.max_x() / n) as i32, (self.core.max_y() / n) as i32);
        for y in -bottom..=small.h - top {
            for x in -right..=small.w - left {
                if let Some(like) = likeness(&self.now.small, &small, (x, y), peaks.bar().max(LEAST)) {
                    peaks.add(Place { by: (x, y), like });
                }
            }
        }
        let mut best = Best::new(8, 3);
        for peak in &peaks.places {
            if let Some(place) = self.close(image, (peak.by.0 * SHRINK, peak.by.1 * SHRINK), SHRINK + 1) {
                best.add(place);
            }
        }
        best.choice(guess).filter(|p| self.is_likely(image, p, last, guess))
    }
}

/// From `from` to both sides, as far as `least` and `most`.
fn outwards(from: i32, least: i32, most: i32) -> impl Iterator<Item = i32> {
    let far = (from - least).max(most - from).max(0);
    let sides = move |d: i32| [from - d, from + d].into_iter().take(if d == 0 { 1 } else { 2 });
    (0..=far).flat_map(sides).filter(move |v| (least..=most).contains(v))
}

/// Where the edges of a place have gone: along the page first, to the sides, and then as a window does, a bit in any direction.
pub fn near(own: &[Edge], core: &Rect, image: &Bgra, last: By, guess: By) -> Option<Place> {
    let (w, h) = Light::size(image);
    let mut best = Best::new(8, 3);
    let (left, top) = (core.x as i32, core.y as i32);
    let (right, bottom) = (core.max_x() as i32, core.max_y() as i32);
    let mut look = |by: By| {
        if let Some(like) = likeness(own, image, by, LEAST.max(0.7 * best.top())) {
            best.add(Place { by, like });
        }
    };
    // The closest ones first: among several that are the same, those stay.
    outwards(last.1, -bottom, h - top).for_each(|y| look((last.0, y)));
    outwards(last.0, -right, w - left).for_each(|x| look((x, last.1)));
    for center in std::iter::once(last).chain((guess != last).then_some(guess)) {
        for y in center.1 - 24..=center.1 + 24 {
            (center.0 - 24..=center.0 + 24).for_each(|x| look((x, y)));
        }
    }
    best.choice(guess)
}

/// In an order in which the first ones are already from everywhere.
pub fn mixed(mut edges: Vec<Edge>) -> Vec<Edge> {
    edges.sort_by_key(|e| (e.x as u32).wrapping_mul(2_654_435_761).wrapping_add(e.y as u32).wrapping_mul(2_246_822_519) >> 7);
    edges
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Paper with nothing on it.
    pub(crate) fn blank(w: u32, h: u32) -> Bgra {
        let mut image = Bgra::new(w, h, vec![255; (w * h * 4) as usize]);
        let all = whole(&image);
        fill(&mut image, all, [250; 3]);
        image
    }

    /// As `fill_rect`, by rows: the tests make many pages, and they are not optimized.
    pub(crate) fn fill(image: &mut Bgra, area: Rect, [b, g, r]: [u8; 3]) {
        let Some(area) = area.intersection(&whole(image)) else { return };
        let (from, to, width) = (area.x as usize, area.max_x() as usize, image.width as usize);
        let row = [b, g, r, 255].repeat(to - from);
        for y in area.y as usize..area.max_y() as usize {
            image.data[4 * (y * width + from)..][..row.len()].copy_from_slice(&row);
        }
    }

    /// A page of lines of words, like any other but not the same as any other. `from`: how far it is scrolled.
    pub(crate) fn page(w: u32, h: u32, from: i32, seed: u32) -> Bgra {
        let mut image = blank(w, h);
        let all = whole(&image);
        paint(&mut image, all, (0, -from), seed);
        image
    }

    /// The same page in a part of an image: its corner is at `by`.
    pub(crate) fn paint(image: &mut Bgra, window: Rect, by: By, seed: u32) {
        let noise = |a: u32, b: u32| {
            let mut v = a.wrapping_mul(374_761_393).wrapping_add(b.wrapping_mul(668_265_263)).wrapping_add(seed.wrapping_mul(97));
            v = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
            v ^ (v >> 16)
        };
        fill(image, window, [250; 3]);
        for line in 0..400u32 {
            let y = by.1 + 24 * line as i32 + 8;
            if f64::from(y + 13) < window.y || f64::from(y) > window.max_y() {
                continue;
            }
            let mut x = by.0 + 40;
            for word in 0..60u32 {
                let r = noise(line, word);
                let long = 12 + (r % 60) as i32;
                let dark = 20 + (r >> 8) as u8 % 70;
                // Letters: each one with some of the strokes of the numbers of a clock.
                let (mut at, mut i) = (0, 0);
                while at < long {
                    let (l, tall) = (noise(r, i), 9.0 + 4.0 * f64::from(noise(r, i + 90) % 2));
                    let wide = 4 + (l >> 8) as i32 % 5;
                    let (left, top) = (f64::from(x + at), f64::from(y + 13) - tall);
                    let (side, bar) = (f64::from(wide) - 1.0, tall / 2.0);
                    let strokes = [
                        Rect::new(left, top, 2.0, tall),
                        Rect::new(left + side, top, 2.0, bar),
                        Rect::new(left + side, top + bar, 2.0, bar),
                        Rect::new(left, top, side, 1.0),
                        Rect::new(left, top + bar, side, 1.0),
                        Rect::new(left, top + tall - 1.0, side, 1.0),
                    ];
                    for (_, stroke) in strokes.iter().enumerate().filter(|(k, _)| l >> k & 1 == 1) {
                        if let Some(r) = stroke.intersection(&window) {
                            image.fill_rect(r, dark, dark, dark);
                        }
                    }
                    (at, i) = (at + wide + 3, i + 1);
                }
                x += long + 7;
                if x > by.0 + 1500 {
                    break;
                }
            }
        }
    }

    fn print(image: &Bgra, core: Rect) -> Print {
        Print::take(image, core, 1.0, &|_, _| false).unwrap()
    }

    /// How much of it is at `by` from where it was.
    fn like(print: &Print, image: &Bgra, by: By) -> f64 {
        likeness(&print.now.own, image, by, 0.0).unwrap_or(0.0)
    }

    #[test]
    fn it_is_known_again_after_scrolling_and_nowhere_else() {
        let before = page(1280, 720, 0, 1);
        let print = print(&before, Rect::new(400.0, 300.0, 120.0, 30.0));
        assert!(like(&print, &before, (0, 0)) > 0.99);
        for from in [1, 7, 40, 133, 290] {
            let after = page(1280, 720, from, 1);
            let place = print.near(&after, (0, 0), (0, 0)).unwrap();
            assert_eq!(place.by, (0, -from));
            assert!(place.like > 0.95, "{place:?}");
        }
        // What it is about, apart from what is around it.
        let mut gone = before.clone();
        gone.fill_rect(Rect::new(380.0, 280.0, 160.0, 70.0), 250, 250, 250);
        assert!(print.core_at(&before, (0, 0)) > Some(0.99) && print.core_at(&gone, (0, 0)) < Some(0.05));
        assert!(print.core_at(&before, (0, -315)) < Some(0.6), "half of it is out");
        // Another page, and an empty one.
        for other in [page(1280, 720, 0, 2), Bgra::filled(1280, 720, 250, 250, 250)] {
            let like = |place: Option<Place>| place.map_or(0.0, |p| p.like);
            assert!(like(print.near(&other, (0, 0), (0, 0))) < ENOUGH, "{:?}", print.near(&other, (0, 0), (0, 0)));
            assert!(like(print.anywhere(&other, (0, 0), (0, 0))) < SURE, "{:?}", print.anywhere(&other, (0, 0), (0, 0)));
        }
    }

    #[test]
    fn a_window_is_found_wherever_it_goes() {
        let desk = |x: f64, y: f64| {
            let mut image = page(1600, 900, 0, 9);
            let window = Rect::new(x, y, 700.0, 500.0);
            image.fill_rect(window.inset(-2.0), 40, 40, 40);
            paint(&mut image, window, (x as i32, y as i32), 3);
            image
        };
        let print = print(&desk(100.0, 80.0), Rect::new(300.0, 200.0, 80.0, 24.0));
        for (x, y) in [(117.0, 91.0), (100.0, 300.0), (640.0, 80.0)] {
            let place = print.near(&desk(x, y), (0, 0), (0, 0)).unwrap();
            assert_eq!((place.by, place.like > 0.95), ((x as i32 - 100, y as i32 - 80), true), "{x} {y}");
        }
        for (x, y) in [(803.0, 377.0), (0.0, 399.0), (555.0, 222.0)] {
            let place = print.anywhere(&desk(x, y), (0, 0), (0, 0)).unwrap();
            assert_eq!((place.by, place.like > 0.95), ((x as i32 - 100, y as i32 - 80), true), "{x} {y}");
        }
    }

    #[test]
    fn covered_in_part_or_darker_it_is_still_known() {
        let before = page(1280, 720, 0, 1);
        let print = print(&before, Rect::new(400.0, 300.0, 120.0, 30.0));
        // The marks of the app over it, and a pointer.
        let mut after = page(1280, 720, 55, 1);
        for r in [Rect::new(395.0, 240.0, 130.0, 6.0), Rect::new(395.0, 240.0, 6.0, 40.0), Rect::new(515.0, 240.0, 6.0, 40.0)] {
            after.fill_rect(r, 40, 40, 230);
        }
        after.fill_rect(Rect::new(440.0, 250.0, 20.0, 28.0), 0, 0, 0);
        let place = print.near(&after, (0, 0), (0, 0)).unwrap();
        assert_eq!(place.by, (0, -55));
        assert!(place.like > SURE && place.like < 0.9, "{place:?}");
        // If it is known what the app covers, the rest is as it was.
        let is_covered = |x: i32, y: i32| {
            (393..523).contains(&x) && (293..303).contains(&y) || [393, 513, 438].iter().any(|l| (*l..l + 24).contains(&x) && (290..340).contains(&y))
        };
        let mut bare = print.clone();
        bare.cover(&|x, y| (!is_covered(x, y)).then_some(1.0));
        assert!(like(&bare, &after, (0, -55)) > 0.97, "{}", like(&bare, &after, (0, -55)));
        // Behind a shade.
        let mut dark = page(1280, 720, 90, 1);
        dark.data.iter_mut().for_each(|v| *v = (f32::from(*v) * 0.5) as u8);
        assert_eq!(print.near(&dark, (0, 0), (0, 0)).map(|p| p.by), Some((0, -90)));
        // And if the shade is of the app, it is as if it was not there.
        assert!(like(&print, &dark, (0, -90)) < 0.6);
        bare.cover(&|_, _| Some(0.4));
        // Half way too, as it appears.
        for shade in [0.4f32, 0.55, 0.7, 0.85, 1.0] {
            let mut dark = page(1280, 720, 90, 1);
            dark.data.iter_mut().for_each(|v| *v = (f32::from(*v) * shade) as u8);
            let place = bare.close(&dark, (0, -90), 1).unwrap();
            assert!(place.by == (0, -90) && place.like > SURE, "{shade}: {place:?}");
            assert!(bare.core_at(&dark, (0, -90)) > Some(SURE), "{shade}: {:?}", bare.core_at(&dark, (0, -90)));
        }
        assert!(!bare.is_blind());
        bare.cover(&|_, _| Some(0.1));
        assert!(bare.is_blind());
        bare.cover(&|_, _| Some(1.0));
        assert!(like(&bare, &before, (0, 0)) > 0.99);
    }

    #[test]
    fn among_lines_that_are_the_same_it_stays_with_the_closest() {
        // A table: the same row again and again.
        let table = |from: i32| {
            let mut image = Bgra::filled(900, 700, 255, 255, 255);
            for row in 0..60 {
                let y = f64::from(row * 30 - from);
                image.fill_rect(Rect::new(50.0, y, 800.0, 1.0), 180, 180, 180);
                for col in 0..8 {
                    image.fill_rect(Rect::new(60.0 + 100.0 * f64::from(col), y + 9.0, 40.0, 12.0), 60, 60, 60);
                }
            }
            image
        };
        let print = print(&table(0), Rect::new(260.0, 300.0, 60.0, 30.0));
        assert_eq!(print.near(&table(4), (0, 0), (0, 0)).map(|p| p.by), Some((0, -4)));
        // It was moving: it goes on.
        assert_eq!(print.near(&table(64), (0, -40), (0, -60)).map(|p| p.by), Some((0, -64)));
    }

    #[test]
    fn where_there_is_nothing_to_see_there_is_no_print() {
        let empty = Bgra::filled(1280, 720, 250, 250, 250);
        assert!(Print::take(&empty, Rect::new(400.0, 300.0, 120.0, 30.0), 1.0, &|_, _| false).is_none());
        // What is there is of the app.
        let page = page(1280, 720, 0, 1);
        assert!(Print::take(&page, Rect::new(400.0, 300.0, 120.0, 30.0), 1.0, &|_, _| true).is_none());
        assert!(Print::take(&page, Rect::new(5000.0, 300.0, 120.0, 30.0), 1.0, &|_, _| false).is_none());
        // On a blank part, what is a bit further says where it is.
        let mut blank = page.clone();
        blank.fill_rect(Rect::new(300.0, 200.0, 400.0, 300.0), 250, 250, 250);
        let print = print(&blank, Rect::new(480.0, 340.0, 40.0, 20.0));
        assert!(like(&print, &blank, (0, 0)) > 0.99 && print.core_at(&blank, (0, 0)).is_none());
    }

    /// `cargo test --release what_it_costs_to_find_it -- --ignored --nocapture`
    #[test]
    #[ignore = "it measures, it does not check"]
    fn what_it_costs_to_find_it() {
        for (w, h, scale) in [(1920u32, 1080u32, 1.0), (3840, 2160, 2.0)] {
            let before = page(w, h, 0, 1);
            let after = page(w, h, 120, 1);
            let other = page(w, h, 0, 2);
            let core = Rect::new(400.0, 500.0, 120.0 * scale, 40.0 * scale);
            let ms = |name: &str, run: &dyn Fn() -> bool| {
                let start = std::time::Instant::now();
                let n = 20;
                let ok = (0..n).all(|_| run());
                println!("{w}x{h} {name}: {:.3} ms {ok}", start.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
            };
            let print = Print::take(&before, core, scale, &|_, _| false).unwrap();
            ms("to take it", &|| Print::take(&before, core, scale, &|_, _| false).is_some());
            ms("still there", &|| like(&print, &before, (0, 0)) > 0.9);
            ms("close", &|| print.close(&after, (0, -118), 3).is_some_and(|p| p.by == (0, -120)));
            ms("near", &|| print.near(&after, (0, 0), (0, 0)).is_some_and(|p| p.by == (0, -120)));
            ms("anywhere", &|| print.anywhere(&after, (0, 0), (0, 0)).is_some_and(|p| p.by == (0, -120)));
            ms("nowhere", &|| print.anywhere(&other, (0, 0), (0, 0)).is_none_or(|p| p.like < SURE));
        }
    }
}
